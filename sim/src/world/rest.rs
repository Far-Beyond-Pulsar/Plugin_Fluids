//! What is at rest, and how it comes to move and to rest again: bodies,
//! tiles made and folded away, and edits of the ground.

use std::collections::HashSet;
use std::sync::Arc;

use super::World;
use super::hollow::DryPlaces;
use crate::area::Area;
use crate::body::{Body, BodyId, BodySpec, NOT_WET, Rest, Supply, no_floors};
use crate::contents::Contents;
use crate::fluid::FluidId;
use crate::kernel::{Ints, N, STRIDE, at};
use crate::terrain::{GroundChange, Span, Terrain};
use crate::tile::{Around, Edge, Tile, TileKey};
use crate::units::{Amount, SOLID, depth};

/// What a body fills in one square.
pub(super) struct Filled {
    pub rest: Rest,
    /// Depth units the body holds in the square.
    pub units: i64,
    /// The square cannot rest: it would spill, or a wet column has a ceiling.
    pub live: bool,
}

impl World {
    /// Adds a body over the ground as it is now. Where the ground is unknown
    /// it waits for [`Self::terrain_changed`]. Where a side is open below the
    /// level the fluid starts to run out at once.
    pub fn add_body(&mut self, spec: BodySpec, terrain: &dyn Terrain) -> BodyId {
        let level = depth(spec.level);
        let squares = self.squares_of(&spec);
        let mut filled = Vec::new();
        let mut waiting = Vec::new();
        let id = BodyId(
            self.bodies
                .iter()
                .position(Option::is_none)
                .unwrap_or(self.bodies.len()) as u32,
        );
        for key in squares {
            self.look_now(key, terrain);
            match self.fill(id, &spec, key, &DryPlaces::default(), terrain) {
                Some(square) if square.units > 0 => filled.push((key, square)),
                Some(_) => {}
                None => waiting.push(key),
            }
        }
        let lowest = filled
            .iter()
            .flat_map(|(_, square)| square.rest.floors())
            .min()
            .unwrap_or(level);
        let mut body = Body::new(spec, level, lowest);
        body.waiting = waiting;
        let placed = self.put_body(body);
        debug_assert_eq!(placed, id);
        for (key, square) in filled {
            self.place_square(id, key, square, terrain);
        }
        id
    }

    /// Takes a body's resting fluid out of the world, and returns it. Fluid
    /// in tiles stays: it is only not the body's any more.
    pub fn remove_body(&mut self, id: BodyId) -> Contents {
        let Some(body) = self.bodies.get_mut(id.0 as usize).and_then(Option::take) else {
            return Contents::default();
        };
        self.touch();
        for key in &body.squares {
            self.rests.remove(key);
            self.stirred.insert(*key);
            self.wake_around(*key);
        }
        self.forget(id);
        for (fluid, amount) in body.contents.parts() {
            self.ledger.given.add(fluid, -amount);
        }
        body.contents
    }

    /// Frees a body's id, and sees that no tile keeps it.
    fn forget(&mut self, id: BodyId) {
        self.bodies[id.0 as usize] = None;
        self.seas.forget(id);
        for tile in self.tiles.iter_mut().flatten() {
            if tile.home == Some(id) {
                tile.home = None;
            }
        }
    }

    /// The squares a body may have columns in: of a sea none until something
    /// comes there.
    pub(super) fn squares_of(&self, spec: &BodySpec) -> Vec<TileKey> {
        if spec.is_sea() {
            return Vec::new();
        }
        self.grid.squares(&spec.area, 0, usize::MAX).unwrap_or_default()
    }

    /// Finds the columns of one square that a body fills, all but its `dry`
    /// places, or `None` while the ground is unknown.
    pub(super) fn fill(
        &self,
        id: BodyId,
        spec: &BodySpec,
        key: TileKey,
        dry: &DryPlaces,
        terrain: &dyn Terrain,
    ) -> Option<Filled> {
        let columns = self.ground(key, terrain)?;
        let (level, bottom) = (depth(spec.level), depth(spec.bottom));
        let within: Vec<bool> = key.ringed().cells().map(self.grid.holds(&spec.area)).collect();
        let inside = |i: usize, j: usize| within[j * (N + 2) + i];
        let fills = |span: &Span| span.floor < level && span.ceiling > bottom;
        let mut floor = no_floors();
        let (mut units, mut live, mut brim) = (0i64, false, SOLID);
        let width = N + 2;
        for (i, j) in (1..=N)
            .flat_map(|j| (1..=N).map(move |i| (i, j)))
            .filter(|&(i, j)| inside(i, j))
        {
            let its = columns.column(j * width + i).iter();
            for span in its.filter(|span| fills(span) && !dry.has([i, j], **span)) {
                units += i64::from(level.min(span.ceiling) - span.floor);
                live |= !span.is_open();
                floor[at(i, j)] = span.floor;
                for (bi, bj) in [(i - 1, j), (i + 1, j), (i, j - 1), (i, j + 1)] {
                    for beside in columns
                        .column(bj * width + bi)
                        .iter()
                        .filter(|beside| beside.meets(*span))
                    {
                        if !(inside(bi, bj) && fills(beside)) {
                            brim = brim.min(beside.floor.max(span.floor));
                        }
                    }
                }
            }
        }
        live |= brim.saturating_add(self.limits.spill) < level;
        Some(Filled {
            rest: Rest::new(id, &floor, brim),
            units,
            live,
        })
    }

    /// Puts a filled square in the world, at rest when it can be.
    fn place_square(&mut self, id: BodyId, key: TileKey, square: Filled, terrain: &dyn Terrain) {
        let Some(body) = self.body(id) else { return };
        let (fluid, endless, level) = (body.spec.fluid, body.spec.is_endless(), body.level);
        let bottom = depth(body.spec.bottom);
        self.meet(fluid);
        let occupied = self.by_key.contains_key(&key) || self.rests.contains_key(&key);
        if occupied || (square.live && !endless) {
            // Another body or tile is here already, or the fluid will run:
            // the columns are filled in a tile.
            if self.rests.contains_key(&key) {
                self.enter(key, fluid, terrain);
            }
            let Some(slot) = self.tile_for(key, fluid, terrain) else {
                return;
            };
            self.changed.insert(key);
            if let Some(body) = self.body_mut(id) {
                body.as_made = None;
            }
            self.tile_mut(slot).home.get_or_insert(id);
            let units = self.raise(slot, fluid, bottom, level, &square.rest);
            self.ledger
                .given
                .add(fluid, Amount(units * self.limits.amount_per_depth));
            self.wake(slot);
            return;
        }
        let units = square.units;
        let per_depth = self.limits.amount_per_depth;
        if self.changed.remove(&key) {
            self.stirred.insert(key);
        }
        self.rest_square(key, square.rest.made_so());
        if !endless {
            let amount = Amount(units * per_depth);
            self.ledger.given.add(fluid, amount);
            if let Some(body) = self.body_mut(id) {
                body.contents.add(fluid, amount);
                body.as_made = body.as_made.map(|made| made + amount);
                body.keep_level();
            }
        }
    }

    /// Fills the columns `rest` names in a tile, between two heights, and
    /// returns how many depth units that took.
    fn raise(&mut self, slot: u32, fluid: FluidId, bottom: i32, level: i32, rest: &Rest) -> i64 {
        let [step, _] = self.consts(self.tile(slot), fluid);
        let mut given = 0i64;
        let tile = self.tile_mut(slot);
        for (i, j) in (1..=N).flat_map(|j| (1..=N).map(move |i| (i, j))) {
            if rest.floor(i, j).is_none() {
                continue;
            }
            let cell = at(i, j);
            for sheet in &mut tile.sheets {
                let floor = sheet.floor[cell];
                if floor < level && sheet.ceiling[cell] > bottom {
                    let more = step.depth_at(floor, sheet.ceiling[cell], level) - sheet.depth[cell];
                    if more > 0 {
                        sheet.pour(cell, fluid, more);
                        given += i64::from(more);
                    }
                }
            }
        }
        tile.revision += 1;
        given
    }

    pub(super) fn rest_square(&mut self, key: TileKey, mut rest: Rest) {
        rest.made = self.touch();
        if let Some(body) = self.body_mut(rest.body) {
            body.cover(key, &rest);
        }
        self.rests.insert(key, rest);
        self.wake_around(key);
    }

    /// Wakes the tiles beside a square: what they meet there changed.
    pub(super) fn wake_around(&mut self, key: TileKey) {
        for edge in Edge::ALL {
            if let Some(&slot) = self.by_key.get(&self.grid.neighbour(key, edge)) {
                self.wake(slot);
            }
        }
    }

    /// The tile at a square, made over dry ground if there is none. `None`
    /// while the ground is unknown.
    pub(super) fn tile_for(&mut self, key: TileKey, fluid: FluidId, terrain: &dyn Terrain) -> Option<u32> {
        if let Some(&slot) = self.by_key.get(&key) {
            return Some(slot);
        }
        debug_assert!(
            !self.rests.contains_key(&key),
            "a square at rest becomes a tile in `enter`"
        );
        // Where it is not known yet what a sea has there, nothing is.
        if !self.look(key, terrain) {
            return None;
        }
        if self.rests.contains_key(&key) {
            return self.enter(key, fluid, terrain);
        }
        let tile = self.tile_over(key, fluid, terrain)?;
        self.meet(fluid);
        Some(self.insert(tile))
    }

    /// Makes a tile of a square fluid runs into: of a body at rest, with its
    /// part of the body, or of dry ground.
    pub(super) fn enter(&mut self, key: TileKey, fluid: FluidId, terrain: &dyn Terrain) -> Option<u32> {
        if let Some(&slot) = self.by_key.get(&key) {
            self.wake(slot);
            return Some(slot);
        }
        let Some(rest) = self.rests.get(&key) else {
            // (Looking at it may have put a body there, that is entered then.)
            let slot = self.tile_for(key, fluid, terrain)?;
            self.wake(slot);
            return Some(slot);
        };
        let id = rest.body;
        let own = self.body(id).map_or(fluid, |body| match body.contents.main() {
            Some(main) if !body.spec.is_endless() => main,
            _ => body.spec.fluid,
        });
        let mut tile = self.tile_over(key, own, terrain)?;
        let rest = self.rests.remove(&key).expect("found above");
        self.stirred.insert(key);
        if rest.as_made {
            self.changed.insert(key);
        }
        self.touch();
        self.meet(own);
        let per_depth = self.limits.amount_per_depth;
        let body = self.bodies[id.0 as usize].as_mut().expect("a square's body");
        let level = body.level;
        body.uncover(key, &rest);
        if rest.as_made && body.spec.is_sea() {
            // Its caves may be full too, which a square at rest does not say.
            let spec = body.spec.clone();
            let dry = self.hollows.dry(key).cloned().unwrap_or_default();
            tile.home = Some(id);
            let units = self.pour_sea(&mut tile, &spec, &dry);
            self.give_from(id, units);
            let slot = self.insert(tile);
            self.wake(slot);
            return Some(slot);
        }
        let mut wet: Vec<(usize, usize, i32)> = Vec::new();
        let mut buried = 0i64;
        for (i, j) in (1..=N).flat_map(|j| (1..=N).map(move |i| (i, j))) {
            let Some(old) = rest.floor(i, j).filter(|&floor| floor < level) else {
                continue;
            };
            // The ground may have changed under the body since it was measured:
            // then the column keeps the depth it had.
            match find_room(&tile, i, j, old, level) {
                Some((sheet, cell)) => {
                    let floor = tile.sheets[sheet].floor[cell];
                    let same = floor.abs_diff(old) <= 2 * rest.precision() as u32;
                    wet.push((sheet, cell, if same { (level - floor).max(0) } else { level - old }));
                }
                None => buried += i64::from(level - old),
            }
        }
        // What the body can give, against what its level says it holds here.
        let asked: i64 = wet.iter().map(|w| i64::from(w.2)).sum::<i64>() + buried;
        let held = if body.spec.is_endless() {
            i64::MAX
        } else {
            (body.contents.total().0 / per_depth).max(0)
        };
        let last = body.is_bare() && !body.spec.is_endless();
        let give = if last { held } else { asked.min(held) };
        if !wet.is_empty() {
            let mut off = give - asked;
            for (n, column) in wet.iter_mut().enumerate().rev() {
                let part = off / (n as i64 + 1);
                let part = part.max(-i64::from(column.2)) as i32;
                column.2 += part;
                off -= i64::from(part);
            }
            // Columns too shallow for their part leave it to the others.
            for column in &mut wet {
                let part = off.max(-i64::from(column.2)).min(0) as i32;
                column.2 += part;
                off -= i64::from(part);
            }
        }
        let placed: i64 = wet.iter().map(|w| i64::from(w.2)).sum();
        let gone = (give - placed).max(0);
        let parts = withdraw(body, placed + gone, per_depth);
        body.settle(per_depth);
        tile.home = Some(id);
        let mut left: i64 = parts.iter().map(|part| part.1).sum();
        let mut parts = parts;
        let mut pour = |units: i64, act: &mut dyn FnMut(FluidId, i64)| {
            let (mut want, mut of) = (units.min(left), left);
            left -= want;
            for part in parts.iter_mut().rev() {
                let given = if of == part.1 {
                    want
                } else {
                    crate::mix::split(want, part.1, of)
                };
                act(part.0, given);
                want -= given;
                of -= part.1;
                part.1 -= given;
            }
        };
        for (sheet, cell, units) in wet {
            let sheet = &mut tile.sheets[sheet];
            pour(i64::from(units), &mut |fluid, given| {
                sheet.pour(cell, fluid, given as i32)
            });
        }
        let mut lost = Contents::default();
        pour(gone, &mut |fluid, given| lost.add(fluid, Amount(given * per_depth)));
        self.ledger.buried.add_all(&lost);
        let slot = self.insert(tile);
        self.wake(slot);
        Some(slot)
    }

    /// Puts a tile in a slot and joins it to what is around it.
    pub(super) fn insert(&mut self, mut tile: Tile) -> u32 {
        let slot = self.free.pop().unwrap_or(self.tiles.len() as u32);
        // No tile before it at this square had this revision.
        tile.revision = self.touch() << 32;
        let key = tile.key;
        self.stirred.insert(key);
        self.keep_as_found(key);
        self.seas.look_beside(tile.beside.map(|(next, _)| next));
        for edge in Edge::ALL {
            let (next, joint) = tile.beside[edge as usize];
            match self.by_key.get(&next).copied() {
                Some(other) if matches!(edge, Edge::Left | Edge::Near) => {
                    tile.join(slot, self.tile_mut(other), other, edge);
                }
                Some(other) => {
                    // The next tile owns the faces and links between the two.
                    let next = self.tile_mut(other);
                    next.join(other, &mut tile, slot, joint.side);
                }
                None => tile.meet_ground(edge),
            }
        }
        if slot as usize == self.tiles.len() {
            self.tiles.push(None);
        }
        self.tiles[slot as usize] = Some(Box::new(tile));
        self.by_key.insert(key, slot);
        slot
    }

    /// Takes a tile out, and leaves its neighbours at the ground's edge.
    pub(super) fn remove(&mut self, slot: u32) -> Box<Tile> {
        let tile = self.tiles[slot as usize].take().expect("a slot in use");
        self.touch();
        self.stirred.insert(tile.key);
        self.by_key.remove(&tile.key);
        self.awake.retain(|&awake| awake != slot);
        self.free.push(slot);
        for edge in Edge::ALL {
            if let Around::Tile(other) = tile.around[edge as usize] {
                self.tile_mut(other).meet_ground(tile.joint(edge).side);
            }
        }
        tile
    }

    /// Finds each body's level after what crossed into it, wakes the tiles
    /// around one that moved and opens the squares it would spill from.
    pub(super) fn level_bodies(&mut self, terrain: &dyn Terrain) {
        for index in 0..self.bodies.len() {
            let per_depth = self.limits.amount_per_depth;
            let wake = self.limits.wake;
            let Some(body) = &mut self.bodies[index] else { continue };
            if body.found && body.is_bare() && body.contents.is_empty() {
                self.forget(BodyId(index as u32));
                continue;
            }
            let level = body.level;
            body.settle(per_depth);
            self.changes += u64::from(body.level != level);
            if body.level.abs_diff(body.checked) <= wake as u32 {
                continue;
            }
            body.checked = body.level;
            let (level, fluid, squares) = (body.level, body.spec.fluid, body.squares.clone());
            let id = BodyId(index as u32);
            for key in squares {
                self.wake_around(key);
                for beside in Edge::ALL.map(|edge| self.grid.neighbour(key, edge)) {
                    let other = self
                        .rests
                        .get(&beside)
                        .map(|rest| rest.body)
                        .filter(|other| *other != id);
                    if other
                        .and_then(|other| self.body(other))
                        .is_some_and(|o| o.level.abs_diff(level) > wake as u32)
                    {
                        self.enter(beside, fluid, terrain);
                    }
                }
                if self
                    .rests
                    .get(&key)
                    .is_some_and(|rest| rest.brim.saturating_add(self.limits.spill) < level)
                {
                    self.enter(key, fluid, terrain);
                }
            }
        }
    }

    /// Rests the tiles that stopped moving: one that stands level becomes part
    /// of a body, one that ran dry goes, and any other sleeps. So does a hole in a sea.
    pub(super) fn rest_quiet_tiles(&mut self, terrain: &dyn Terrain) {
        let after = self.limits.sleep_after.max(1);
        for slot in self.awake.clone() {
            let tile = self.tile(slot);
            if tile.quiet < after {
                if tile.calm >= after {
                    self.fold(slot, tile.home, terrain);
                }
                continue;
            }
            if self.limits.soak > 0 {
                self.soak(slot, i32::MAX);
            }
            if self.fold(slot, None, terrain) {
                continue;
            }
            if self.tile(slot).is_dry() && !self.has_a_hole(self.tile(slot)) {
                self.remove(slot);
                continue;
            }
            let tile = self.tile_mut(slot);
            tile.awake = false;
            // It is drawn and told once more, without its last motion.
            tile.revision += 1;
            let key = tile.key;
            for sheet in &mut tile.sheets {
                sheet.flow = None;
                sheet.carried.retain(|carried| carried.depth.iter().any(|&h| h > 0));
            }
            for link in tile.links.iter_mut().chain(tile.edge_links.iter_mut().flatten()) {
                (link.speed, link.flux) = (0.0, 0);
            }
            self.stirred.insert(key);
            self.awake.retain(|&awake| awake != slot);
        }
    }

    /// Makes a tile part of a body at rest, if its fluid stands at one level,
    /// open to the sky, and nothing would run out. Into the endless body it is
    /// calm in it goes with the last of its waves.
    fn fold(&mut self, slot: u32, calm_in: Option<BodyId>, terrain: &dyn Terrain) -> bool {
        let tile = self.tile(slot);
        let key = tile.key;
        let has_caves = !tile.links.is_empty() || tile.sheets[1..].iter().any(|sheet| !sheet.is_dry());
        // Of a sea they are full, or as dry as they were.
        let below = self.as_a_sea_has(tile);
        if has_caves && below.is_none() {
            return false;
        }
        // What stands in it holds part of the level up: it sleeps as a tile.
        if tile.sheets[0].sunk.is_some() || self.has_a_hole(tile) {
            return false;
        }
        let calm_at = calm_in.and_then(|id| self.body(id)).map(|body| body.level);
        let sheet = &tile.sheets[0];
        let mut floor = no_floors();
        let (mut low, mut high, mut brim) = (SOLID, i32::MIN, SOLID);
        for (i, j) in (1..=N).flat_map(|j| (1..=N).map(move |i| (i, j))) {
            let cell = at(i, j);
            // The last of a wave on the shore runs back.
            if sheet.depth[cell] == 0 || calm_at.is_some_and(|level| sheet.floor[cell] >= level) {
                // Dry land, with the sea in a cave under it.
                let caves = tile.sheets[1..].iter().filter(|cave| cave.depth[cell] > 0);
                floor[cell] = caves.map(|cave| cave.floor[cell]).max().unwrap_or(NOT_WET);
                continue;
            }
            if sheet.ceiling[cell] != SOLID {
                return false;
            }
            floor[cell] = sheet.floor[cell];
            low = low.min(sheet.top(cell));
            high = high.max(sheet.top(cell));
            for beside in [cell - 1, cell + 1, cell - STRIDE, cell + STRIDE] {
                let (x, y) = (beside % STRIDE, beside / STRIDE);
                let in_halo = x == 0 || y == 0 || x > N || y > N;
                let wet = if in_halo {
                    sheet.flow().reach[beside] > 0.0
                } else {
                    sheet.depth[beside] > 0
                };
                if !wet && sheet.floor[beside] != SOLID {
                    brim = brim.min(sheet.floor[beside].max(sheet.floor[cell]));
                }
            }
        }
        // A square at rest does not say that it is dry under its level: a mine
        // under a lake sleeps in its tile.
        let is_under = |(floor, ceiling): (&i32, &i32)| *ceiling != SOLID && *floor < high;
        let mut others = tile.sheets[1..].iter();
        let has_room = has_caves || others.any(|sheet| sheet.floor.iter().zip(sheet.ceiling.iter()).any(is_under));
        if has_room && below.is_none() {
            return false;
        }
        let (id, level) = match (calm_in, calm_at) {
            (Some(id), Some(level)) => (id, level),
            // Land over a cave that has the sea.
            _ if high == i32::MIN => match &below {
                Some((id, _)) if has_caves => (*id, self.sea(*id).level),
                _ => return false,
            },
            _ if high - low > 2 * self.limits.wake || brim.saturating_add(self.limits.spill) < high => return false,
            _ => {
                // Folding evens out a swell of a few millimetres.
                let level = low + (high - low) / 2;
                (self.body_for(slot, level), level)
            }
        };
        let below = below.filter(|(sea, _)| *sea == id);
        let dry = below.map_or_else(|| self.hollows.dry(key).cloned().unwrap_or_default(), |(_, dry)| dry);
        let as_made = self.as_made(id, key, &floor, level, &dry, terrain);
        // Only of one that is as a sea made it is it known what is in them.
        if has_room && as_made.is_none() {
            return false;
        }
        if as_made.is_some() {
            if self.hollows.dry(key).is_some_and(|were| *were != dry) {
                // The water got everywhere: from now on it is the sea's.
                self.keep_dry(key, (*dry).clone());
            } else {
                self.is_as_found(key);
            }
        }
        let tile = self.remove(slot);
        let per_depth = self.limits.amount_per_depth;
        let mut rest = match as_made {
            Some(rest) => {
                self.changed.remove(&tile.key);
                rest
            }
            None => Rest::new(id, &floor, brim),
        };
        rest.made = self.touch();
        let body = self.body_mut(id).expect("found by `body_for`");
        if body.is_bare() && !body.spec.is_endless() {
            (body.level, body.checked) = (level, level);
        }
        tile.for_each_fluid(|fluid, units| body.contents.add(fluid, Amount(units * per_depth)));
        self.cover(id, tile.key, &rest, level);
        self.body_mut(id).expect("found by `body_for`").settle(per_depth);
        self.rests.insert(tile.key, rest);
        true
    }

    /// The sea over a tile, and its dry places there, when all that is under
    /// other ground in the tile is as the sea has it: full, but for the places
    /// that were dry as it was made, or for none any more.
    fn as_a_sea_has(&self, tile: &Tile) -> Option<(BodyId, Arc<DryPlaces>)> {
        let is_sea = |id: &BodyId| self.body(*id).is_some_and(|body| body.spec.is_sea());
        let id = tile.home.filter(is_sea);
        let id = id.or_else(|| self.sea_over(tile.key).map(|(id, _)| id))?;
        let sea = self.sea(id);
        let bottom = depth(sea.spec.bottom);
        let in_sea = self.grid.holds(&sea.spec.area);
        let is_with = |dry: &DryPlaces| {
            let mut cells = tile.key.cells().enumerate();
            cells.all(|(n, cell)| {
                let place = [n % N + 1, n / N + 1];
                let at = at(place[0], place[1]);
                let mut caves = tile.sheets.iter().filter_map(|sheet| Some((sheet, sheet.span(at)?)));
                caves.all(|(sheet, span)| {
                    if span.is_open() {
                        return true;
                    }
                    let is_its = span.floor < sea.level && span.ceiling > bottom && in_sea(cell);
                    if !is_its || dry.has(place, span) {
                        return sheet.depth[at] == 0;
                    }
                    let [step, _] = self.consts(tile, sheet.fluid);
                    let head = step.head(span.floor, span.ceiling, sheet.depth[at]);
                    sheet.depth[at] > 0 && head.abs_diff(sea.level) <= self.limits.calm as u32
                })
            })
        };
        let were = self.hollows.dry(tile.key).cloned().unwrap_or_default();
        let ways = [were, Arc::default()];
        ways.into_iter().find(|dry| is_with(dry)).map(|dry| (id, dry))
    }

    /// Adds a square's columns to a body that stands at `level`, and measures
    /// its ground again if it was not measured that deep.
    pub(super) fn cover(&mut self, id: BodyId, key: TileKey, rest: &Rest, level: i32) {
        let body = self.bodies[id.0 as usize].as_mut().expect("a body in use");
        if !body.spec.is_sea() && (body.is_bare() || !body.suits(rest, level)) {
            let squares: Vec<TileKey> = body.squares.clone();
            let squares = squares.iter().filter_map(|key| self.rests.get(key));
            body.measure(squares, rest.lowest, level);
        }
        body.cover(key, rest);
    }

    /// A square as its body made it, when that says as much about `floor`, the
    /// wet columns there: then nothing of the square has to be saved.
    fn as_made(
        &self,
        id: BodyId,
        key: TileKey,
        floor: &Ints,
        level: i32,
        dry: &DryPlaces,
        terrain: &dyn Terrain,
    ) -> Option<Rest> {
        let spec = &self.body(id).filter(|body| !body.found)?.spec;
        if !self.changed.contains(&key) {
            return None;
        }
        let made = self.fill(id, spec, key, dry, terrain)?;
        // A sea lies over its caves, as when it was looked at.
        let made = (!made.live || spec.is_sea()).then_some(made.rest)?;
        let near = made.precision().max(self.limits.wake);
        let same = (1..=N).flat_map(|j| (1..=N).map(move |i| (i, j))).all(|(i, j)| {
            match (floor[at(i, j)], made.floor(i, j)) {
                (NOT_WET, None) => true,
                // Its shore, that a lower level left dry.
                (NOT_WET, Some(shore)) => shore.saturating_add(near) >= level,
                (_, None) => false,
                (now, Some(then)) => now.abs_diff(then) <= near as u32,
            }
        });
        same.then(|| made.made_so())
    }

    /// The body a tile standing at `level` belongs to: the one it came from
    /// or one beside it, if that stands as high, else one of its own.
    fn body_for(&mut self, slot: u32, level: i32) -> BodyId {
        let near = self.limits.wake as u32;
        let tile = self.tile(slot);
        let home = tile.home.filter(|id| self.body(*id).is_some());
        let beside = Edge::ALL
            .iter()
            .filter_map(|&edge| self.rests.get(&tile.beside[edge as usize].0).map(|rest| rest.body));
        let stands = |id: &BodyId| {
            self.body(*id)
                .is_some_and(|body| (body.spec.is_endless() || !body.is_bare()) && body.level.abs_diff(level) <= near)
        };
        if let Some(id) = home.into_iter().chain(beside).find(stands) {
            return id;
        }
        if let Some(id) = home.filter(|id| {
            self.body(*id)
                .is_some_and(|body| body.is_bare() && !body.spec.is_endless())
        }) {
            return id;
        }
        let spec = BodySpec {
            fluid: tile.sheets[0].fluid,
            area: Area::NOWHERE,
            bottom: 0.0,
            level: crate::units::metres(level),
            supply: Supply::Own,
        };
        let mut body = Body::new(spec, level, level);
        body.found = true;
        self.put_body(body)
    }

    pub(super) fn put_body(&mut self, body: Body) -> BodyId {
        let id = self
            .bodies
            .iter()
            .position(Option::is_none)
            .unwrap_or(self.bodies.len());
        if id == self.bodies.len() {
            self.bodies.push(None);
        }
        if body.spec.is_sea() && !body.found {
            self.add_sea(BodyId(id as u32), &body.spec.area);
        }
        self.bodies[id] = Some(body);
        BodyId(id as u32)
    }

    /// Tells the world that the ground changed, or became known, somewhere in
    /// an area, of any size. Fluid whose place was filled moves up its
    /// column, then to the nearest one with room.
    ///
    /// Where nothing came to a sea before, it fills the new ground as if that
    /// had always been there: [`Self::dug`] is for ground that was known.
    pub fn terrain_changed(&mut self, area: &Area, terrain: &dyn Terrain) {
        self.ground_changed(&[(*area).into()], terrain);
    }

    /// [`Self::terrain_changed`] of ground that was known, and is what it was
    /// below and above two heights. What opened below a sea in between is dry
    /// until its water gets there: a mine under it stays dry.
    pub fn dug(&mut self, area: &Area, heights: [f64; 2], terrain: &dyn Terrain) {
        let area = *area;
        let heights = Some(heights);
        self.ground_changed(&[GroundChange { area, heights }], terrain);
    }

    /// Several changes of the ground at once: [`Self::dug`] where one has
    /// heights, else [`Self::terrain_changed`]. The ground is as it is after
    /// all of them, and is read once however many are at one place.
    pub fn ground_changed(&mut self, changes: &[GroundChange], terrain: &dyn Terrain) {
        let dug = changes.iter().filter(|change| change.heights.is_some());
        let before = self.ground_before(dug.map(|change| change.area));
        for change in changes {
            self.known.changed(&change.area, &self.grid);
        }
        for GroundChange { area, heights } in changes {
            let mut known = HashSet::new();
            match heights {
                Some(heights) if self.settings.flows => known = self.dig(area, *heights, &before, terrain),
                Some(_) => {}
                None => self.look_again(area),
            }
            self.follow_ground(area, known, terrain);
        }
    }

    /// The change of the ground in the squares that are not in `known`.
    fn follow_ground(&mut self, area: &Area, known: HashSet<TileKey>, terrain: &dyn Terrain) {
        // What waits is filled first: a square at rest looks at the ones
        // beside it.
        let mut filled = self.come_back(Some(area), terrain);
        self.air.ground_changed(area, terrain);
        self.note_air();
        for index in 0..self.bodies.len() {
            let Some(body) = &mut self.bodies[index] else { continue };
            let (id, spec) = (BodyId(index as u32), body.spec.clone());
            let (due, mut waiting): (Vec<_>, Vec<_>) = {
                let meets = self.grid.may_meet(area, 1);
                std::mem::take(&mut body.waiting)
                    .into_iter()
                    .partition(|key| meets(*key))
            };
            for key in due {
                match self.fill(id, &spec, key, &DryPlaces::default(), terrain) {
                    Some(square) if square.units > 0 => {
                        self.place_square(id, key, square, terrain);
                        filled.insert(key);
                    }
                    Some(_) => {}
                    None => waiting.push(key),
                }
            }
            if let Some(body) = &mut self.bodies[index] {
                body.waiting = waiting;
            }
        }
        if !self.settings.flows {
            return;
        }
        for key in self.squares_in(area) {
            if filled.contains(&key) || known.contains(&key) {
                continue;
            }
            if self.by_key.contains_key(&key) {
                self.rebuild(key, terrain);
            } else if self.rests.contains_key(&key) && self.square_changed(key, terrain) {
                self.enter(key, FluidId(0), terrain);
            }
        }
        self.open_shores(area, terrain);
    }

    /// The squares in use that read the ground of an area, of a large one by
    /// looking at all there are.
    fn squares_in(&self, area: &Area) -> Vec<TileKey> {
        let in_use = self.by_key.len() + self.rests.len();
        if let Some(squares) = self.grid.squares(area, 1, in_use) {
            return squares;
        }
        let meets = self.grid.may_meet(area, 1);
        let mut keys: Vec<TileKey> = self.squares_in_use().filter(|key| meets(*key)).collect();
        // One order, whatever the maps' is.
        keys.sort_unstable_by_key(|key| (key.land, key.y, key.x));
        keys
    }

    /// Whether the ground of a square at rest is no longer what it was.
    fn square_changed(&self, key: TileKey, terrain: &dyn Terrain) -> bool {
        let Some(columns) = self.ground(key, terrain) else {
            return false;
        };
        let rest = &self.rests[&key];
        let level = self.body(rest.body).map_or(0, |body| body.level);
        let width = N + 2;
        (0..width * width).any(|index| {
            let (i, j) = (index % width, index / width);
            let own = (1..=N).contains(&i) && (1..=N).contains(&j);
            let spans = columns.column(index);
            match own.then(|| rest.floor(i, j)).flatten() {
                Some(floor) => !spans
                    .last()
                    .is_some_and(|top| top.is_open() && top.floor.abs_diff(floor) <= rest.precision() as u32),
                // Ground beside the water that opened below its level. A ring
                // column may be the body's next square: it is not looked at.
                None if own => spans.iter().any(|span| {
                    span.floor < level.min(rest.brim)
                        && [(i.wrapping_sub(1), j), (i + 1, j), (i, j.wrapping_sub(1)), (i, j + 1)]
                            .into_iter()
                            .filter(|(i, j)| (1..=N).contains(i) && (1..=N).contains(j))
                            .any(|(i, j)| rest.floor(i, j).is_some_and(|floor| span.ceiling > floor))
                }),
                None => {
                    let edge = match (i, j) {
                        (0, 1..=N) => Edge::Left,
                        (_, 1..=N) => Edge::Right,
                        (1..=N, 0) => Edge::Near,
                        (1..=N, _) => Edge::Far,
                        // Nothing runs over a corner.
                        _ => return false,
                    };
                    let (beyond, joint) = self.grid.beyond(key, edge);
                    let [x, y] = joint.column([i, j]);
                    let wet_beyond = |other: &Rest| other.floor(x, y).is_some();
                    let inner = rest.floor(i.clamp(1, N), j.clamp(1, N));
                    let waits = || {
                        self.body(rest.body).is_some_and(|body| {
                            body.waiting.contains(&beyond)
                                || body.coming_back.contains(&beyond)
                                || body.spec.is_sea() && !self.is_looked_at(beyond)
                        })
                    };
                    !self.by_key.contains_key(&beyond)
                        && !self.rests.get(&beyond).is_some_and(wet_beyond)
                        && inner.is_some_and(|floor| {
                            spans
                                .iter()
                                .any(|span| span.floor < level.min(rest.brim) && span.ceiling > floor)
                        })
                        && !waits()
                }
            }
        })
    }

    /// Makes a tile again over changed ground, with its fluid.
    fn rebuild(&mut self, key: TileKey, terrain: &dyn Terrain) {
        let slot = self.by_key[&key];
        let base = self.tile(slot).sheets[0].fluid;
        let Some(mut new) = self.tile_over(key, base, terrain) else {
            return;
        };
        if same_ground(self.tile(slot), &new) {
            return;
        }
        let old = self.remove(slot);
        new.home = old.home;
        for sheet in &mut new.sheets {
            sheet.flow = Some(crate::kernel::Flow::still());
        }
        let per_depth = self.limits.amount_per_depth;
        let mut buried = Contents::default();
        for mut sheet in old.sheets {
            for (i, j) in (1..=N).flat_map(|j| (1..=N).map(move |i| (i, j))) {
                let cell = at(i, j);
                let (floor, depth) = (sheet.floor[cell], sheet.depth[cell]);
                if depth == 0 {
                    continue;
                }
                let mut moved: Vec<(FluidId, i32)> = Vec::new();
                sheet.draw(cell, depth, |fluid, units| moved.push((fluid, units)));
                let Some((to, place)) = house(&mut new, cell, floor, &moved) else {
                    for (fluid, units) in moved {
                        buried.add(fluid, Amount(i64::from(units) * per_depth));
                    }
                    continue;
                };
                let target = &mut new.sheets[to];
                let stayed = place == cell && target.floor[cell] == floor;
                if let (Some(from), Some(flow), true) = (&sheet.flow, &mut target.flow, stayed) {
                    flow.vx[cell] = from.vx[cell];
                    flow.vy[cell] = from.vy[cell];
                    flow.foam[cell] = from.foam[cell];
                }
            }
        }
        for sheet in &mut new.sheets {
            sheet.start();
        }
        self.ledger.buried.add_all(&buried);
        new.awake = true;
        let slot = self.insert(new);
        self.awake.push(slot);
    }
}

/// Pours fluids that stood in a cell from `floor` up where a tile has room for
/// them. Returns the sheet and the cell.
pub(super) fn house(tile: &mut Tile, cell: usize, floor: i32, parts: &[(FluidId, i32)]) -> Option<(usize, usize)> {
    let depth = parts.iter().map(|part| part.1).sum();
    let (sheet, place) = find_room(tile, cell % STRIDE, cell / STRIDE, floor, floor.saturating_add(depth))?;
    for &(fluid, units) in parts {
        tile.sheets[sheet].pour(place, fluid, units);
    }
    Some((sheet, place))
}

/// The sheet and column that takes fluid standing from `floor` to `top` in
/// column `(i, j)`: the span there it overlaps most, else the nearest above
/// or below, else the same in the nearest column with any room.
fn find_room(tile: &Tile, i: usize, j: usize, floor: i32, top: i32) -> Option<(usize, usize)> {
    let best = |cell: usize| {
        tile.sheets
            .iter()
            .enumerate()
            .filter_map(|(index, sheet)| sheet.span(cell).map(|span| (index, span)))
            .max_by_key(|(_, span)| {
                let shared = i64::from(top.min(span.ceiling)) - i64::from(floor.max(span.floor));
                // Fluid pushed out of its place rises before it sinks.
                let below = span.ceiling <= floor;
                (shared, !below)
            })
            .map(|(index, _)| (index, cell))
    };
    best(at(i, j)).or_else(|| {
        (1..=N)
            .flat_map(|y| (1..=N).map(move |x| (x, y)))
            .filter(|&(x, y)| tile.sheets.iter().any(|sheet| sheet.span(at(x, y)).is_some()))
            .min_by_key(|&(x, y)| x.abs_diff(i).pow(2) + y.abs_diff(j).pow(2))
            .and_then(|(x, y)| best(at(x, y)))
    })
}

/// Whether two tiles stand on the same ground, ring included.
fn same_ground(old: &Tile, new: &Tile) -> bool {
    old.sheets.len() == new.sheets.len()
        && old.sheets.iter().zip(&new.sheets).all(|(a, b)| {
            (1..=N).all(|j| {
                let row = at(1, j)..at(1, j) + N;
                a.floor[row.clone()] == b.floor[row.clone()] && a.ceiling[row.clone()] == b.ceiling[row]
            })
        })
        && Edge::ALL.iter().all(|&edge| {
            let (a, b) = (&old.ring[edge as usize], &new.ring[edge as usize]);
            (0..N).all(|row| a.column(row) == b.column(row))
        })
}

/// Takes whole depth units out of a body, its fluids in proportion. An
/// endless body gives its own fluid and may owe it.
fn withdraw(body: &mut Body, units: i64, per_depth: i64) -> Vec<(FluidId, i64)> {
    if body.spec.is_endless() {
        body.contents.add(body.spec.fluid, Amount(-units * per_depth));
        return vec![(body.spec.fluid, units)];
    }
    let held: Vec<(FluidId, i64)> = body
        .contents
        .parts()
        .map(|(f, a)| (f, (a.0 / per_depth).max(0)))
        .collect();
    let mut left: i64 = held.iter().map(|part| part.1).sum();
    let mut want = units.min(left);
    let mut taken = Vec::new();
    for (fluid, held) in held {
        let part = crate::mix::split(want, held, left);
        body.contents.add(fluid, Amount(-part * per_depth));
        taken.push((fluid, part));
        want -= part;
        left -= held;
    }
    taken
}
