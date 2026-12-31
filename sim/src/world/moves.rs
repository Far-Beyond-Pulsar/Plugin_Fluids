//! Moving fluid on purpose: buckets, pumps, springs and drains, and asking
//! what is at a point.
//!
//! Everything is [`World::transfer`]: take from one [`End`], give to another,
//! and hand back what the other end had no room for. It returns what moved.

use super::World;
use crate::body::Body;
use crate::contents::Contents;
use crate::fluid::FluidId;
use crate::grid::{Cell, Spot};
use crate::kernel::{N, STRIDE, at};
use crate::terrain::{Span, Terrain};
use crate::tile::TileKey;
use crate::units::{AMOUNT_PER_M3, Amount, SOLID, depth, metres};

/// A container of a world.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContainerId(u32);

/// A port of a world.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PortId(u32);

/// An amount carried outside the ground: a bucket, a tank, an inventory slot.
pub(super) struct Container {
    pub capacity: Amount,
    pub contents: Contents,
    /// The fluids it takes, in order. None: every one.
    pub takes: Option<Vec<FluidId>>,
}

impl Container {
    fn refuses(&self, fluid: FluidId) -> bool {
        let takes = self.takes.as_ref();
        takes.is_some_and(|takes| takes.binary_search(&fluid).is_err())
    }
}

pub(super) struct Port {
    from: End,
    to: End,
    /// Cubic metres a second.
    rate: f64,
    /// Amount units due and not moved yet.
    owed: f64,
}

/// A round patch of ground: the columns within `radius` of a point, at least
/// the one under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub at: Spot,
    pub radius: f64,
}

/// Where a transfer takes from or gives to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    Place(Place),
    /// The air within a radius of a point: gas goes there and comes from
    /// there, any or only this one. Nothing that lies on the ground does.
    Air(Place, Option<FluidId>),
    Container(ContainerId),
    /// Outside the world: a spring gives this fluid without end, and a drain
    /// takes any.
    Outside(FluidId),
}

/// What is in the column at a point.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    /// The fluid there is most of.
    pub fluid: FluidId,
    /// Metres.
    pub floor: f64,
    pub surface: f64,
    pub depth: f64,
    /// Metres a second along the axes of the ground there.
    pub velocity: [f32; 2],
    /// How far the point is under the surface, in metres. Negative above it.
    pub under: f64,
}

/// A column a place covers.
#[derive(Clone, Copy)]
struct Column {
    key: TileKey,
    i: usize,
    j: usize,
}

impl Column {
    fn of(cell: Cell) -> Self {
        let (key, [i, j]) = TileKey::holding(cell);
        Self { key, i, j }
    }
}

impl World {
    pub fn add_container(&mut self, capacity: Amount) -> ContainerId {
        let container = Container {
            capacity,
            contents: Contents::default(),
            takes: None,
        };
        ContainerId(put(&mut self.containers, container))
    }

    /// Takes a container out of the world with what it holds. Its id may be
    /// another's afterwards, so ports that name it go first.
    pub fn remove_container(&mut self, id: ContainerId) -> Contents {
        let contents = self
            .containers
            .get_mut(id.0 as usize)
            .and_then(Option::take)
            .map(|c| c.contents);
        let contents = contents.unwrap_or_default();
        for (fluid, amount) in contents.parts() {
            self.ledger.given.add(fluid, -amount);
        }
        contents
    }

    pub fn container(&self, id: ContainerId) -> Option<&Contents> {
        self.containers
            .get(id.0 as usize)?
            .as_ref()
            .map(|container| &container.contents)
    }

    pub fn capacity(&self, id: ContainerId) -> Option<Amount> {
        self.containers
            .get(id.0 as usize)?
            .as_ref()
            .map(|container| container.capacity)
    }

    /// Makes a container hold something else, given from outside.
    pub fn fill_container(&mut self, id: ContainerId, contents: Contents) {
        let Some(container) = self.containers.get_mut(id.0 as usize).and_then(Option::as_mut) else {
            return;
        };
        let old = std::mem::replace(&mut container.contents, contents.clone());
        self.ledger.given.add_all(&contents);
        for (fluid, amount) in old.parts() {
            self.ledger.given.add(fluid, -amount);
        }
        contents.parts().for_each(|part| self.meet(part.0));
    }

    /// Changes how much a container can hold. One that holds more keeps it,
    /// and takes nothing until it has room again.
    pub fn set_capacity(&mut self, id: ContainerId, capacity: Amount) {
        if let Some(container) = self.containers.get_mut(id.0 as usize).and_then(Option::as_mut) {
            container.capacity = capacity;
        }
    }

    /// Makes a container take these fluids alone, or with `None` any. What it
    /// holds of others stays.
    pub fn set_takes(&mut self, id: ContainerId, takes: Option<Vec<FluidId>>) {
        if let Some(container) = self.containers.get_mut(id.0 as usize).and_then(Option::as_mut) {
            container.takes = takes.map(|mut takes| {
                takes.sort_unstable();
                takes
            });
        }
    }

    /// Whether a container takes nothing of what an end has: most of that is
    /// a fluid it refuses.
    fn is_refused(&self, from: End, by: &Container) -> bool {
        let main = match from {
            _ if by.takes.is_none() => None,
            End::Outside(fluid) => Some(fluid),
            End::Container(id) => self.container(id).and_then(Contents::main),
            End::Place(place) => self.sample(place.at).map(|sample| sample.fluid),
            End::Air(_, only) => only,
        };
        main.is_some_and(|main| by.refuses(main))
    }

    /// Adds a port that moves `rate` cubic metres a second between two ends,
    /// as far as one has it and the other has room.
    pub fn add_port(&mut self, from: End, to: End, rate: f64) -> PortId {
        PortId(put(
            &mut self.ports,
            Port {
                from,
                to,
                rate,
                owed: 0.0,
            },
        ))
    }

    /// Changes a port. A rate of zero shuts it.
    pub fn set_port(&mut self, id: PortId, from: End, to: End, rate: f64) {
        if let Some(port) = self.ports.get_mut(id.0 as usize).and_then(Option::as_mut) {
            // What is due stays due: a pump on a moving object keeps its pace.
            *port = Port {
                from,
                to,
                rate,
                ..*port
            };
        }
    }

    pub fn remove_port(&mut self, id: PortId) {
        if let Some(port) = self.ports.get_mut(id.0 as usize) {
            *port = None;
        }
    }

    pub(super) fn run_ports(&mut self, terrain: &dyn Terrain) {
        let dt = 1.0 / f64::from(self.settings.steps_per_second.max(1));
        for index in 0..self.ports.len() {
            let Some(port) = &mut self.ports[index] else { continue };
            port.owed += port.rate.max(0.0) * dt * AMOUNT_PER_M3;
            let due = Amount(port.owed as i64);
            let (from, to) = (port.from, port.to);
            // Whole depth units cross the ground: what is due builds up until
            // it is worth one over the place.
            if due.0 < self.limits.amount_per_depth {
                continue;
            }
            let moved = self.transfer(from, to, due, terrain).total();
            if let Some(port) = &mut self.ports[index] {
                // An end that is empty or full does not build up a debt.
                port.owed = (port.owed - moved.0 as f64).min(self.limits.amount_per_depth as f64);
            }
        }
    }

    /// Moves up to `amount` from one end to the other, and returns what moved:
    /// less when there is less, or less room, and only what the other end takes.
    pub fn transfer(&mut self, from: End, to: End, amount: Amount, terrain: &dyn Terrain) -> Contents {
        let room = match to {
            End::Container(id) => match self.containers.get(id.0 as usize).and_then(Option::as_ref) {
                Some(container) if self.is_refused(from, container) => Amount::ZERO,
                Some(container) => container.capacity - container.contents.total(),
                None => Amount::ZERO,
            },
            End::Place(_) | End::Air(..) | End::Outside(_) => Amount::MAX,
        };
        let amount = amount.min(room);
        if amount <= Amount::ZERO {
            return Contents::default();
        }
        self.touch();
        let mut moved = self.take(from, amount, terrain);
        // What comes from outside comes as warm as its fluid says.
        let warmth = match from {
            End::Outside(fluid) => self.fluids.get(fluid).map_or(0.0, |fluid| fluid.warmth),
            _ => 0.0,
        };
        let left = self.give(to, moved.clone(), warmth, terrain);
        for (fluid, amount) in left.parts() {
            moved.add(fluid, -amount);
        }
        let lost = self.give(from, left, 0.0, terrain);
        // Only ground that vanished in between refuses its own fluid back.
        self.ledger.buried.add_all(&lost);
        moved
    }

    fn take(&mut self, from: End, amount: Amount, terrain: &dyn Terrain) -> Contents {
        match from {
            End::Outside(fluid) => {
                self.ledger.given.add(fluid, amount);
                Contents::of(fluid, amount)
            }
            End::Container(id) => match self.containers.get_mut(id.0 as usize).and_then(Option::as_mut) {
                Some(container) => container.contents.take(amount),
                None => Contents::default(),
            },
            End::Place(place) => self.take_at(place, amount, terrain),
            End::Air(place, only) => self.air.take(place.at, place.radius, only, amount),
        }
    }

    /// Gives fluid to an end, and returns what it did not take.
    fn give(&mut self, to: End, mut contents: Contents, warmth: f32, terrain: &dyn Terrain) -> Contents {
        match to {
            _ if contents.is_empty() => contents,
            End::Outside(_) => {
                for (fluid, amount) in contents.parts() {
                    self.ledger.given.add(fluid, -amount);
                }
                Contents::default()
            }
            End::Container(id) => {
                if let Some(container) = self.containers.get_mut(id.0 as usize).and_then(Option::as_mut) {
                    let mut refused = Contents::default();
                    for (fluid, amount) in contents.clone().parts() {
                        if container.refuses(fluid) {
                            refused.add(fluid, amount);
                            contents.add(fluid, -amount);
                        }
                    }
                    let taken = contents.take(container.capacity - container.contents.total());
                    container.contents.add_all(&taken);
                    contents.add_all(&refused);
                }
                contents
            }
            End::Place(place) => {
                let gases = self.part_off(&mut contents, true);
                let mut left = self.give_at(place, contents, terrain);
                left.add_all(&gases);
                left
            }
            End::Air(place, _) => {
                let mut left = self.part_off(&mut contents, false);
                let left_over = self.air.give(place.at, place.radius, contents, warmth, terrain);
                self.note_air();
                left.add_all(&left_over);
                left
            }
        }
    }

    /// Takes the gases, or what is none, out of a mixture.
    fn part_off(&self, contents: &mut Contents, gases: bool) -> Contents {
        let mut parted = Contents::default();
        for (fluid, amount) in contents.parts() {
            if self.fluids.is_gas(fluid) == gases {
                parted.add(fluid, amount);
            }
        }
        for (fluid, amount) in parted.parts() {
            contents.add(fluid, -amount);
        }
        parted
    }

    fn columns(&self, place: Place) -> Vec<Column> {
        let cell = self.settings.cell.metres();
        let Spot { land, at: [x, y, _] } = place.at;
        let reach = (place.radius / cell).max(0.0);
        let (cx, cy) = (x / cell, y / cell);
        let own = (cx.floor() as i32, cy.floor() as i32);
        let mut columns = Vec::new();
        for gy in (cy - reach).floor() as i32..=(cy + reach).floor() as i32 {
            for gx in (cx - reach).floor() as i32..=(cx + reach).floor() as i32 {
                let (dx, dy) = (f64::from(gx) + 0.5 - cx, f64::from(gy) + 0.5 - cy);
                if (gx, gy) == own || dx * dx + dy * dy <= reach * reach {
                    let cell = Cell { land, x: gx, y: gy };
                    columns.extend(self.grid.column(cell).map(Column::of));
                }
            }
        }
        columns
    }

    /// The body every one of these columns rests in, when so small a change
    /// would not show: then the body's amount changes and nothing moves. Where
    /// nothing flows no change is too large.
    fn still_body(&self, columns: &[Column], z: i32, amount: Amount) -> Option<crate::body::BodyId> {
        let limits = &self.limits;
        let mut found = None;
        for column in columns {
            let Some(rest) = self.rests.get(&column.key) else {
                // Dry ground beside a pond is no reason to disturb the pond.
                if self.by_key.contains_key(&column.key) {
                    return None;
                }
                continue;
            };
            if rest.floor(column.i, column.j).is_some() {
                if rest.as_made && self.is_dry_at(column.key, [column.i, column.j], z) {
                    return None;
                }
                if found.is_some_and(|body| body != rest.body) {
                    return None;
                }
                found = Some(rest.body);
            }
        }
        let body = self.body(found?)?;
        let is_small = body.hardly_moved_by(amount, limits.amount_per_depth, limits.wake);
        (is_small || !self.settings.flows).then_some(found?)
    }

    /// The sheet of a tile whose span in a column holds height `z`, else the
    /// nearest below it.
    pub(super) fn sheet_at(&self, slot: u32, cell: usize, z: i32) -> Option<usize> {
        // A point on the ground may be a little under it.
        let slack = depth(self.settings.cell.metres());
        let sheets = &self.tile(slot).sheets;
        let spans = || {
            sheets
                .iter()
                .enumerate()
                .filter_map(|(index, sheet)| Some((index, sheet.span(cell)?)))
        };
        spans()
            .filter(|(_, span)| span.floor <= z.saturating_add(slack))
            .max_by_key(|(_, span)| (span.floor <= z, span.floor))
            .or_else(|| spans().min_by_key(|(_, span)| span.floor))
            .map(|(index, _)| index)
    }

    pub(super) fn take_at(&mut self, place: Place, amount: Amount, terrain: &dyn Terrain) -> Contents {
        let columns = self.columns(place);
        self.look_at(columns.iter().map(|column| column.key), terrain);
        let per_depth = self.limits.amount_per_depth;
        let z = depth(place.at.at[2]);
        if let Some(id) = self.still_body(&columns, z, amount) {
            let body = self.body_mut(id).expect("found above");
            if body.spec.is_endless() {
                body.contents.add(body.spec.fluid, -amount);
                return Contents::of(body.spec.fluid, amount);
            }
            return body.contents.take(amount);
        }
        let mut cells = Vec::new();
        for column in columns {
            if self
                .rests
                .get(&column.key)
                .is_some_and(|rest| rest.floor(column.i, column.j).is_some())
            {
                self.enter(column.key, FluidId(0), terrain);
            }
            let Some(&slot) = self.by_key.get(&column.key) else {
                continue;
            };
            let cell = at(column.i, column.j);
            if let Some(sheet) = self.sheet_at(slot, cell, z)
                && self.tile(slot).sheets[sheet].depth[cell] > 0
            {
                cells.push((slot, sheet, cell));
            }
        }
        let mut want = amount.0 / per_depth;
        let mut taken = Contents::default();
        let mut wet = cells.clone();
        while want > 0 && !wet.is_empty() {
            let each = (want / wet.len() as i64).clamp(1, i64::from(i32::MAX)) as i32;
            wet.retain(|&(slot, sheet, cell)| {
                if want == 0 {
                    return false;
                }
                let sheet = &mut self.tiles[slot as usize].as_mut().expect("a slot in use").sheets[sheet];
                let drawn = sheet.draw(cell, each.min(want.min(i64::from(i32::MAX)) as i32), |fluid, units| {
                    taken.add(fluid, Amount(i64::from(units) * per_depth));
                });
                want -= i64::from(drawn);
                sheet.depth[cell] > 0
            });
        }
        self.stir(&cells);
        taken
    }

    pub(super) fn give_at(&mut self, place: Place, mut contents: Contents, terrain: &dyn Terrain) -> Contents {
        let columns = self.columns(place);
        self.look_at(columns.iter().map(|column| column.key), terrain);
        let per_depth = self.limits.amount_per_depth;
        let z = depth(place.at.at[2]);
        if let Some(id) = self.still_body(&columns, z, contents.total()) {
            contents.parts().for_each(|part| self.meet(part.0));
            self.body_mut(id).expect("found above").contents.add_all(&contents);
            return Contents::default();
        }
        if !self.settings.flows {
            self.ledger.soaked.add_all(&contents);
            return Contents::default();
        }
        let main = contents.main().expect("a give of something");
        let mut cells = Vec::new();
        for column in columns {
            let rests = self.rests.contains_key(&column.key);
            let slot = if rests {
                self.enter(column.key, main, terrain)
            } else if self.is_full() && !self.by_key.contains_key(&column.key) {
                None
            } else {
                self.tile_for(column.key, main, terrain)
            };
            let Some(slot) = slot else { continue };
            let cell = at(column.i, column.j);
            if let Some(sheet) = self.sheet_at(slot, cell, z) {
                cells.push((slot, sheet, cell));
            }
        }
        if cells.is_empty() {
            return contents;
        }
        for (fluid, amount) in contents.clone().parts() {
            self.meet(fluid);
            let units = amount.0 / per_depth;
            let (each, more) = (units / cells.len() as i64, units % cells.len() as i64);
            for (n, &(slot, sheet, cell)) in cells.iter().enumerate() {
                let share = each + i64::from((n as i64) < more);
                self.tile_mut(slot).sheets[sheet].pour(cell, fluid, share as i32);
            }
            contents.add(fluid, Amount(-units * per_depth));
        }
        self.stir(&cells);
        contents
    }

    /// Wakes the tiles of changed columns where the change will make them
    /// flow, and marks them changed.
    fn stir(&mut self, cells: &[(u32, usize, usize)]) {
        for &(slot, sheet, cell) in cells {
            let limit = self.limits.wake;
            let tile = self.tile_mut(slot);
            tile.revision += 1;
            if tile.awake {
                tile.quiet = 0;
                continue;
            }
            let sheet = &tile.sheets[sheet];
            let top = sheet.top(cell);
            let flows = [cell - 1, cell + 1, cell - STRIDE, cell + STRIDE]
                .into_iter()
                .any(|beside| {
                    let (x, y) = (beside % STRIDE, beside / STRIDE);
                    if sheet.floor[beside] == SOLID {
                        return false;
                    }
                    // The next tile's surface is not looked up: waking is cheap.
                    if x == 0 || y == 0 || x > N || y > N {
                        return true;
                    }
                    let bed = sheet.floor[beside].max(sheet.floor[cell]);
                    top.max(bed).abs_diff(sheet.top(beside).max(bed)) > limit as u32
                });
            if flows {
                self.wake(slot);
            }
        }
    }

    /// What a sea has at a height under the ground of a square at rest, which
    /// is as it was made.
    fn in_a_cave(&self, column: Column, z: i32, slack: i32, sea: &Body) -> Option<Sample> {
        let at = [column.i, column.j];
        if self.is_dry_at(column.key, at, z) {
            return None;
        }
        let floor = match self.ground_at_hand(column.key) {
            Some(columns) => {
                let mut spans = columns.column(column.j * (N + 2) + column.i).iter();
                let holds = |span: &&Span| span.floor <= z.saturating_add(slack) && z < span.ceiling;
                metres(spans.find(holds).filter(|span| span.floor < sea.level)?.floor)
            }
            // It is there, as deep as the ground is.
            None => f64::NEG_INFINITY,
        };
        let surface = metres(sea.level);
        Some(Sample {
            fluid: sea.spec.fluid,
            floor,
            surface,
            depth: surface - floor,
            velocity: [0.0; 2],
            under: surface - metres(z),
        })
    }

    /// What is in the column at a point: in the span of open space the point
    /// is in, or the nearest under it. `None` where that is dry.
    pub fn sample(&self, spot: impl Into<Spot>) -> Option<Sample> {
        let Spot { land, at: point } = spot.into();
        let [x, y] = [0, 1].map(|axis| (point[axis] / self.settings.cell.metres()).floor() as i32);
        let column = Column::of(self.grid.column(Cell { land, x, y })?);
        let z = depth(point[2]);
        // A point on the ground may be a little under it.
        let slack = depth(self.settings.cell.metres());
        let made = |fluid, floor: i32, surface: i32, velocity| Sample {
            fluid,
            floor: metres(floor),
            surface: metres(surface),
            depth: metres(surface - floor),
            velocity,
            under: metres(surface) - point[2],
        };
        if let Some(rest) = self.rests.get(&column.key) {
            let floor = rest.floor(column.i, column.j)?;
            let body = self.body(rest.body)?;
            if rest.as_made && z.saturating_add(slack) < floor && body.spec.is_sea() {
                return self.in_a_cave(column, z, slack, body);
            }
            let fluid = body
                .contents
                .main()
                .filter(|_| !body.spec.is_endless())
                .unwrap_or(body.spec.fluid);
            return (body.level > floor).then(|| made(fluid, floor, body.level, [0.0; 2]));
        }
        let Some(&slot) = self.by_key.get(&column.key) else {
            self.ask_of(column.key, z);
            let sea = self.unseen_sea(column.key, [column.i, column.j], z)?;
            return Some(Sample {
                floor: f64::NEG_INFINITY,
                depth: f64::INFINITY,
                ..made(sea.spec.fluid, 0, sea.level, [0.0; 2])
            });
        };
        let cell = at(column.i, column.j);
        let sheet = &self.tile(slot).sheets[self.sheet_at(slot, cell, z)?];
        // Under a solid that sits on the ground there is no fluid, but it stands in it.
        if sheet.depth[cell] == 0 && sheet.sunk(cell) == 0 {
            return None;
        }
        let velocity = sheet.flow.as_ref().map_or([0.0; 2], |flow| flow.velocity(cell));
        let mut rest = sheet.depth[cell];
        let mut most = (FluidId(0), 0);
        for carried in &sheet.carried {
            rest -= carried.depth[cell];
            if carried.depth[cell] > most.1 {
                most = (carried.fluid, carried.depth[cell]);
            }
        }
        let fluid = if rest >= most.1 { sheet.fluid } else { most.0 };
        Some(made(fluid, sheet.floor[cell], sheet.top(cell), velocity))
    }
}

/// Puts an item in the first free place of a list, and returns where.
fn put<T>(list: &mut Vec<Option<T>>, item: T) -> u32 {
    let index = list.iter().position(Option::is_none).unwrap_or(list.len());
    if index == list.len() {
        list.push(None);
    }
    list[index] = Some(item);
    index as u32
}
