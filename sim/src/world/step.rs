//! One step of the tiles that are awake.
//!
//! The step is a list of phases. Each runs over every awake tile and reads
//! only what the phases before it wrote, so the order of tiles does not
//! matter. A tile fills its halo from its neighbours between phases.

use super::{DryPlaces, SOAK_EVERY, World};
use crate::body::{Body, BodyId, Rest};
use crate::contents::Contents;
use crate::fluid::FluidId;
use crate::grid::Joint;
use crate::kernel::{self, CELLS, FOAM_EVERY, Flow, Gap, Ints, N, STRIDE, Step, at};
use crate::mix::{self, Way};
use crate::terrain::{Span, Terrain};
use crate::tile::{Around, Edge, Link, LinkEnd, NONE, Sheet, Tile, TileKey};
use crate::units::{Amount, SOLID, depth};

/// Lists a step fills, kept so that a step allocates nothing.
#[derive(Default)]
pub(super) struct Scratch {
    /// Squares fluid runs into where there is no tile, and which fluid.
    enter: Vec<(TileKey, FluidId)>,
    wake: Vec<u32>,
    /// Parts of mixed fluxes on their way: tile, sheet, column, fluid, depth.
    arrivals: Vec<(u32, u8, usize, FluidId, i32)>,
    /// Room for [`mix::depart`].
    gained: Vec<Ints>,
    /// Depth units that crossed into or out of bodies at rest.
    crossed: Vec<(BodyId, FluidId, i64)>,
}

impl World {
    /// Advances the world by one step.
    pub fn step(&mut self, terrain: &dyn Terrain) {
        self.run_ports(terrain);
        self.step_air(terrain);
        self.hollows.begin_step();
        self.look_around(terrain);
        self.look_about(terrain);
        let foams = self.taken.is_multiple_of(u64::from(FOAM_EVERY));
        let mut scratch = std::mem::take(&mut self.scratch);
        let awake = std::mem::take(&mut self.awake);

        for &slot in &awake {
            self.surfaces(slot);
        }
        for &slot in &awake {
            self.with_tile(slot, |world, tile| world.fill_halo(tile, foams));
        }
        for &slot in &awake {
            self.velocities(slot);
        }
        for &slot in &awake {
            self.with_tile(slot, |world, tile| world.edges(tile, &mut scratch));
        }
        for &slot in &awake {
            self.with_tile(slot, |world, tile| world.links(tile, &mut scratch));
        }
        for &slot in &awake {
            self.fluxes(slot);
        }
        for &slot in &awake {
            self.with_tile(slot, |world, tile| world.ask_links(tile));
        }
        for &slot in &awake {
            for sheet in &mut self.tile_mut(slot).sheets {
                kernel::shares(&sheet.depth, sheet.flow.as_mut().expect("awake"));
            }
        }
        for &slot in &awake {
            self.with_tile(slot, |world, tile| world.limit(tile));
        }
        for &slot in &awake {
            self.with_tile(slot, |world, tile| world.match_fluxes(tile));
        }
        if self.mixing {
            for &slot in &awake {
                self.with_tile(slot, |world, tile| world.part(slot, tile, &mut scratch));
            }
        }
        for &slot in &awake {
            self.with_tile(slot, |world, tile| world.move_fluid(tile, foams, &mut scratch));
        }
        for (slot, sheet, cell, fluid, depth) in scratch.arrivals.drain(..) {
            self.tile_mut(slot).sheets[usize::from(sheet)].carried_mut(fluid)[cell] += depth;
        }

        if !awake.is_empty() {
            self.touch();
        }
        self.awake = awake;
        self.taken += 1;
        for (body, fluid, units) in scratch.crossed.drain(..) {
            let amount = Amount(units * self.limits.amount_per_depth);
            if let Some(body) = self.body_mut(body) {
                body.contents.add(fluid, amount);
            }
        }
        if self.limits.soak > 0 && self.taken.is_multiple_of(SOAK_EVERY) {
            for slot in self.awake.clone() {
                self.soak(slot, self.limits.soak);
            }
        }
        self.dry();
        for slot in scratch.wake.drain(..) {
            self.wake(slot);
        }
        for (key, fluid) in scratch.enter.drain(..) {
            if self.is_full() && !self.by_key.contains_key(&key) {
                // What stands at its edge stays awake, to run on once there is room.
                self.wake_around(key);
            } else {
                self.enter(key, fluid, terrain);
            }
        }
        self.scratch = scratch;
        self.level_bodies(terrain);
        self.rest_quiet_tiles(terrain);
        self.leave_sea();
    }

    /// Lends one tile out of the world, so that it can read the others.
    fn with_tile(&mut self, slot: u32, act: impl FnOnce(&mut Self, &mut Tile)) {
        let mut tile = self.tiles[slot as usize].take().expect("a slot in use");
        act(self, &mut tile);
        self.tiles[slot as usize] = Some(tile);
    }

    /// The constants for a fluid through a tile's two kinds of face.
    pub(super) fn consts(&self, tile: &Tile, fluid: FluidId) -> [Step; 2] {
        self.steps.on(tile.key.land)[usize::from(fluid.0)].stretched(tile.stretch)
    }

    pub(super) fn surfaces(&mut self, slot: u32) {
        let tile = self.tiles[slot as usize].as_mut().expect("a slot in use");
        let steps = self.steps.on(tile.key.land);
        for sheet in &mut tile.sheets {
            let [step, _] = steps[usize::from(sheet.fluid.0)].stretched(tile.stretch);
            let flow = sheet.flow.as_mut().expect("awake");
            kernel::surfaces(&step, &sheet.floor, &sheet.ceiling, &sheet.depth, sheet.roofed, flow);
            if let Some(sunk) = &sheet.sunk {
                kernel::raise(&step, sunk, flow);
            }
        }
    }

    fn velocities(&mut self, slot: u32) {
        let tile = self.tiles[slot as usize].as_mut().expect("a slot in use");
        let steps = self.steps.on(tile.key.land);
        for sheet in &mut tile.sheets {
            let step = steps[usize::from(sheet.fluid.0)].stretched(tile.stretch);
            kernel::velocities(&step, &sheet.floor, &sheet.ceiling, sheet.flow.as_mut().expect("awake"));
        }
    }

    pub(super) fn fluxes(&mut self, slot: u32) {
        let tile = self.tiles[slot as usize].as_mut().expect("a slot in use");
        let steps = self.steps.on(tile.key.land);
        for sheet in &mut tile.sheets {
            let step = steps[usize::from(sheet.fluid.0)].stretched(tile.stretch);
            let flow = sheet.flow.as_mut().expect("awake");
            kernel::fluxes(&step, &sheet.floor, &sheet.ceiling, flow);
            kernel::asked(flow);
        }
    }

    /// What a tile knows of its neighbours before it finds its fluxes.
    pub(super) fn far_faces(&mut self, slot: u32) {
        self.with_tile(slot, |world, tile| {
            world.fill_halo(tile, true);
            world.edges(tile, &mut Scratch::default());
        });
    }

    /// Fills a tile's halo: surfaces, depths and the last step's motion.
    fn fill_halo(&self, tile: &mut Tile, foams: bool) {
        for edge in Edge::ALL {
            let (next, joint) = tile.beside[edge as usize];
            match tile.around[edge as usize] {
                Around::Tile(slot) => {
                    let across = self.tile(slot);
                    if across.awake {
                        for sheet in &mut tile.sheets {
                            for_each_run(&sheet.meets[edge as usize], |first, len, met| {
                                let other = across.sheets[usize::from(met)].flow();
                                let flow = sheet.flow.as_mut().expect("awake");
                                copy_halo(flow, other, (edge, joint), first, len);
                                if foams {
                                    copy_line(&mut flow.foam, &other.foam, (edge, joint), first, len);
                                }
                            });
                        }
                    } else {
                        for sheet in &mut tile.sheets {
                            still_halo(sheet.flow_mut(), edge);
                            for row in 1..=N {
                                let met = sheet.meets[edge as usize][row - 1];
                                if met != NONE {
                                    let other = &across.sheets[usize::from(met)];
                                    let cell = joint.inside(row);
                                    let surface = self.head(across, other, cell);
                                    quiet_halo(sheet, edge, row, surface, other.depth[cell]);
                                }
                            }
                        }
                    }
                }
                Around::Ground => {
                    let rest = self.resting(next);
                    let step = self.consts(tile, tile.sheets[0].fluid)[0];
                    for sheet in &mut tile.sheets {
                        still_halo(sheet.flow_mut(), edge);
                        for row in 1..=N {
                            let halo = edge.beyond(row);
                            let floor = sheet.floor[halo];
                            let rests = rest.filter(|rest| rests_at(*rest, sheet, (edge, joint), row));
                            let surface = rests.map_or(floor, |rest| rest.body.level.max(floor));
                            let depth = step.depth_at(floor, sheet.ceiling[halo], surface);
                            quiet_halo(sheet, edge, row, surface, depth);
                            let flow = sheet.flow_mut();
                            flow.reach[halo] = flow.reach[halo].min(step.reach);
                        }
                    }
                }
            }
        }
    }

    fn resting(&self, key: TileKey) -> Option<Resting<'_>> {
        let rest = self.rests.get(&key)?;
        let body = self.body(rest.body)?;
        let dry = self.hollows.dry(key).map(|dry| &**dry);
        Some(Resting { rest, body, dry })
    }

    /// The surface or head of a column of a tile asleep.
    fn head(&self, tile: &Tile, sheet: &Sheet, cell: usize) -> i32 {
        let [step, _] = self.consts(tile, sheet.fluid);
        step.head(sheet.floor[cell], sheet.ceiling[cell], sheet.depth[cell])
            .saturating_add(sheet.sunk(cell))
    }

    /// Which way fluid would run through a shut face, if enough would to be
    /// worth stepping: a drop alone is not, for a film on a slope always has one.
    fn pushes(&self, (gap, inside, beyond): Face, step: &Step) -> Option<Push> {
        let drop = gap.drop(inside, beyond);
        let flows = drop.abs() > self.limits.wake && step.steady_flux(gap, inside, beyond) > self.limits.still as f32;
        flows.then_some(if drop > 0 { Push::Out } else { Push::In })
    }

    /// Settles the far faces: a face between two awake tiles takes the
    /// velocity its owner found, one against a tile asleep or dry ground
    /// stays shut, and says so if fluid pushes on it.
    fn edges(&self, tile: &mut Tile, scratch: &mut Scratch) {
        for edge in Edge::ALL {
            let (key, joint) = tile.beside[edge as usize];
            let axis = usize::from(!edge.is_x());
            let (land, stretch) = (tile.key.land, tile.stretch);
            let step = |sheet: &Sheet| self.steps.on(land)[usize::from(sheet.fluid.0)].stretched(stretch)[axis];
            match tile.around[edge as usize] {
                Around::Tile(slot) => {
                    let across = self.tile(slot);
                    if across.awake {
                        if matches!(edge, Edge::Right | Edge::Far) {
                            for sheet in &mut tile.sheets {
                                for_each_run(&sheet.meets[edge as usize], |first, len, met| {
                                    let other = across.sheets[usize::from(met)].flow();
                                    let flow = sheet.flow.as_mut().expect("awake");
                                    let theirs = if joint.side.is_x() {
                                        &other.next_vx
                                    } else {
                                        &other.next_vy
                                    };
                                    let own = if edge.is_x() {
                                        &mut flow.next_vx
                                    } else {
                                        &mut flow.next_vy
                                    };
                                    for row in first..first + len {
                                        own[edge.face(row)] = theirs[joint.face(row)];
                                    }
                                });
                            }
                        }
                        continue;
                    }
                    let mut pushed = false;
                    for sheet in &mut tile.sheets {
                        let step = step(sheet);
                        for row in 1..=N {
                            pushed |= self.pushes(shut(sheet, edge, row), &step).is_some();
                        }
                    }
                    if pushed {
                        scratch.wake.push(slot);
                    }
                }
                Around::Ground => {
                    let rest = self.resting(key);
                    let has_end = rest.is_none_or(|rest| !rest.body.spec.is_endless());
                    let disturb = if has_end {
                        self.limits.disturb
                    } else {
                        self.limits.swell
                    };
                    for sheet in &mut tile.sheets {
                        let step = step(sheet);
                        let mut enter = false;
                        for row in 1..=N {
                            if rest.is_some_and(|rest| rests_at(rest, sheet, (edge, joint), row)) {
                                let (gap, inside, beyond) = face(sheet, edge, row);
                                enter |= gap.drop(inside, beyond).abs() > disturb;
                                if !has_end {
                                    let speed = step.away(gap, inside, beyond) * edge.outward() as f32;
                                    let flow = sheet.flow_mut();
                                    let own = if edge.is_x() {
                                        &mut flow.next_vx
                                    } else {
                                        &mut flow.next_vy
                                    };
                                    own[edge.face(row)] = speed;
                                }
                            } else {
                                enter |= self.pushes(shut(sheet, edge, row), &step) == Some(Push::Out);
                            }
                        }
                        if enter && !scratch.enter.iter().any(|(entered, _)| *entered == key) {
                            scratch.enter.push((key, sheet.fluid));
                        }
                    }
                }
            }
        }
    }

    /// New velocities and fluxes of the links of a tile.
    fn links(&self, tile: &mut Tile, scratch: &mut Scratch) {
        let steps = self.consts(tile, tile.sheets[0].fluid);
        let Tile {
            sheets,
            links,
            edge_links,
            around,
            beside,
            ..
        } = tile;
        let surface =
            |sheets: &[Sheet], end: LinkEnd| sheets[usize::from(end.sheet)].flow().surface[usize::from(end.cell)];
        // A tile asleep has no surfaces at hand.
        let asleep = |tile: &Tile, end: LinkEnd| {
            let sheet = &tile.sheets[usize::from(end.sheet)];
            (self.head(tile, sheet, usize::from(end.cell)), sheet.fluid)
        };
        let run = |link: &mut Link, axis: usize, a: i32, b: i32| {
            let step = &steps[axis];
            link.speed = step.face(link.gap, a, b, link.speed);
            link.flux = step.flux(link.gap, a, b, link.speed);
        };
        for link in links.iter_mut() {
            let axis = usize::from(link.a.cell.abs_diff(link.b.cell) != 1);
            run(link, axis, surface(sheets, link.a), surface(sheets, link.b));
        }
        for (links, edge) in edge_links.iter_mut().zip([Edge::Left, Edge::Near]) {
            let Around::Tile(slot) = around[edge as usize] else {
                continue;
            };
            let across = self.tile(slot);
            for link in links.iter_mut() {
                let b = surface(sheets, link.b);
                if across.awake {
                    run(link, usize::from(!edge.is_x()), surface(&across.sheets, link.a), b);
                } else {
                    (link.speed, link.flux) = (0.0, 0);
                    let (a, fluid) = asleep(across, link.a);
                    let step = &self.consts(across, fluid)[usize::from(!edge.is_x())];
                    if self.pushes((link.gap, a, b), step).is_some() {
                        scratch.wake.push(slot);
                    }
                }
            }
        }
        // The links on the other two sides are the next tile's. If it sleeps,
        // this one looks at them for it.
        for edge in [Edge::Right, Edge::Far] {
            let Around::Tile(slot) = around[edge as usize] else {
                continue;
            };
            let across = self.tile(slot);
            if across.awake {
                continue;
            }
            let its = beside[edge as usize].1.side;
            let side = its.link_side().expect("left or near");
            let pushed = across.edge_links[side].iter().any(|link| {
                let (b, fluid) = asleep(across, link.b);
                let step = &self.consts(across, fluid)[usize::from(!its.is_x())];
                self.pushes((link.gap, surface(sheets, link.a), b), step).is_some()
            });
            if pushed {
                scratch.wake.push(slot);
            }
        }
    }

    /// The fluxes of the links across `edge` that belong to the next tile, as
    /// this tile's columns see them: sheet, column, and what each gives.
    fn far_links<'a>(&'a self, tile: &Tile, edge: Edge) -> impl Iterator<Item = &'a Link> + use<'a> {
        let side = tile.joint(edge).side.link_side().expect("right or far");
        match tile.around[edge as usize] {
            Around::Tile(slot) => Some(self.tile(slot)).filter(|across| across.awake),
            Around::Ground => None,
        }
        .into_iter()
        .flat_map(move |across| across.edge_links[side].iter())
    }

    /// Adds what the links ask to what the faces ask.
    fn ask_links(&self, tile: &mut Tile) {
        let ask = |sheets: &mut [Sheet], end: LinkEnd, flux: i32| {
            if flux > 0 {
                sheets[usize::from(end.sheet)].flow_mut().asked[usize::from(end.cell)] += flux;
            }
        };
        for link in &tile.links {
            ask(&mut tile.sheets, link.a, link.flux);
            ask(&mut tile.sheets, link.b, -link.flux);
        }
        for link in tile.edge_links.iter().flatten() {
            ask(&mut tile.sheets, link.b, -link.flux);
        }
        for edge in [Edge::Right, Edge::Far] {
            for link in self.far_links(tile, edge) {
                ask(&mut tile.sheets, link.a, link.flux);
            }
        }
    }

    /// Cuts fluxes to what their givers hold.
    fn limit(&self, tile: &mut Tile) {
        for edge in Edge::ALL {
            let joint = tile.joint(edge);
            let across = match tile.around[edge as usize] {
                Around::Tile(slot) => Some(self.tile(slot)).filter(|across| across.awake),
                Around::Ground => None,
            };
            for sheet in &mut tile.sheets {
                let flow = sheet.flow.as_mut().expect("awake");
                let Some(across) = across else {
                    // A body at rest gives what it is asked.
                    (1..=N).for_each(|row| flow.share[edge.beyond(row)] = 1.0);
                    continue;
                };
                for_each_run(&sheet.meets[edge as usize], |first, len, met| {
                    copy_line(
                        &mut flow.share,
                        &across.sheets[usize::from(met)].flow().share,
                        (edge, joint),
                        first,
                        len,
                    );
                });
            }
        }
        for sheet in &mut tile.sheets {
            kernel::limit(sheet.flow.as_mut().expect("awake"));
        }
        let Tile {
            sheets,
            links,
            edge_links,
            around,
            ..
        } = tile;
        let share = |sheets: &[Sheet], end: LinkEnd| sheets[usize::from(end.sheet)].flow().share[usize::from(end.cell)];
        for link in links.iter_mut() {
            link.flux = kernel::cut(link.flux, share(sheets, link.a), share(sheets, link.b));
        }
        for (links, edge) in edge_links.iter_mut().zip([Edge::Left, Edge::Near]) {
            let Around::Tile(slot) = around[edge as usize] else {
                continue;
            };
            let across = self.tile(slot);
            if across.awake {
                for link in links.iter_mut() {
                    link.flux = kernel::cut(link.flux, share(&across.sheets, link.a), share(sheets, link.b));
                }
            }
        }
    }

    /// Takes each far face's flux from its owner, so that what one tile gives
    /// is what the other gets, whatever the arithmetic did.
    fn match_fluxes(&self, tile: &mut Tile) {
        for edge in [Edge::Right, Edge::Far] {
            let Around::Tile(slot) = tile.around[edge as usize] else {
                continue;
            };
            let across = self.tile(slot);
            if !across.awake {
                continue;
            }
            let joint = tile.joint(edge);
            for sheet in &mut tile.sheets {
                for_each_run(&sheet.meets[edge as usize], |first, len, met| {
                    let other = across.sheets[usize::from(met)].flow();
                    let flow = sheet.flow.as_mut().expect("awake");
                    let theirs = if joint.side.is_x() { &other.qx } else { &other.qy };
                    let own = if edge.is_x() { &mut flow.qx } else { &mut flow.qy };
                    for row in first..first + len {
                        own[edge.face(row)] = theirs[joint.face(row)];
                    }
                });
            }
        }
    }

    /// Splits the fluxes of mixed sheets into fluids, and sends each part on.
    fn part(&self, slot: u32, tile: &mut Tile, scratch: &mut Scratch) {
        for index in 0..tile.sheets.len() {
            // Links this sheet gives through: its column, the flux, where to.
            let mut gives: Vec<(usize, i32)> = Vec::new();
            let mut ends: Vec<(u32, LinkEnd)> = Vec::new();
            let mut give = |from: LinkEnd, flux: i32, to_slot: u32, to: LinkEnd| {
                if usize::from(from.sheet) == index && flux > 0 {
                    gives.push((usize::from(from.cell), flux));
                    ends.push((to_slot, to));
                }
            };
            for link in &tile.links {
                give(link.a, link.flux, slot, link.b);
                give(link.b, -link.flux, slot, link.a);
            }
            for (links, edge) in tile.edge_links.iter().zip([Edge::Left, Edge::Near]) {
                if let Around::Tile(behind) = tile.around[edge as usize] {
                    links.iter().for_each(|link| give(link.b, -link.flux, behind, link.a));
                }
            }
            for edge in [Edge::Right, Edge::Far] {
                if let Around::Tile(ahead) = tile.around[edge as usize] {
                    self.far_links(tile, edge)
                        .for_each(|link| give(link.a, link.flux, ahead, link.b));
                }
            }
            let own_fluids: Vec<FluidId> = tile.sheets.iter().map(|sheet| sheet.fluid).collect();
            let meets = tile.sheets[index].meets;
            let (around, beside) = (tile.around, tile.beside);
            let fluid_of = |at: u32, sheet: u8| {
                if at == slot {
                    own_fluids[usize::from(sheet)]
                } else {
                    self.tile(at).sheets[usize::from(sheet)].fluid
                }
            };
            let mut send = |to_slot: u32, sheet: u8, cell: usize, fluid: FluidId, depth: i32| {
                // A sheet's own fluid is what its other parts leave.
                if fluid != fluid_of(to_slot, sheet) {
                    scratch.arrivals.push((to_slot, sheet, cell, fluid, depth));
                }
            };
            mix::depart(
                &mut tile.sheets[index],
                &gives,
                &mut scratch.gained,
                |way, fluid, depth| match way {
                    Way::Link(number) => {
                        let (to_slot, end) = ends[number];
                        send(to_slot, end.sheet, usize::from(end.cell), fluid, depth);
                    }
                    Way::Edge(edge, row) => {
                        let met = meets[edge as usize][row - 1];
                        let (next, joint) = beside[edge as usize];
                        if let (Around::Tile(to), true) = (around[edge as usize], met != NONE) {
                            send(to, met, joint.inside(row), fluid, depth);
                        } else if let Some(rest) = self.rests.get(&next) {
                            scratch.crossed.push((rest.body, fluid, i64::from(depth)));
                        }
                    }
                },
            );
        }
    }

    /// Moves every flux, and notes what crossed into bodies at rest.
    fn move_fluid(&self, tile: &mut Tile, foams: bool, scratch: &mut Scratch) {
        for edge in Edge::ALL {
            if tile.around[edge as usize] != Around::Ground {
                continue;
            }
            let Some(rest) = self.rests.get(&tile.beside[edge as usize].0) else {
                continue;
            };
            let Some(body) = self.body(rest.body) else { continue };
            for (index, sheet) in tile.sheets.iter().enumerate() {
                let flow = sheet.flow();
                let array = if edge.is_x() { &flow.qx } else { &flow.qy };
                let out = |row: usize| array[edge.face(row)] * edge.outward();
                let gone: i64 = (1..=N).map(|row| i64::from(out(row).max(0))).sum();
                // With mixing on, `part` has sent what leaves, fluid by fluid.
                if gone > 0 && !self.mixing {
                    scratch.crossed.push((rest.body, sheet.fluid, gone));
                }
                for row in 1..=N {
                    let mut come = i64::from(-out(row).min(0));
                    if come == 0 {
                        continue;
                    }
                    let (mut left, own) = (body.contents.total().0, body.spec.fluid);
                    let mut arrive = |fluid: FluidId, units: i64| {
                        if units > 0 {
                            scratch.crossed.push((rest.body, fluid, -units));
                            if fluid != sheet.fluid {
                                let slot = self.by_key[&tile.key];
                                scratch
                                    .arrivals
                                    .push((slot, index as u8, edge.inside(row), fluid, units as i32));
                            }
                        }
                    };
                    if self.mixing && !body.spec.is_endless() {
                        for (fluid, held) in body.contents.parts().filter(|part| part.0 != own) {
                            let units = mix::split(come, held.0, left);
                            arrive(fluid, units);
                            come -= units;
                            left -= held.0;
                        }
                    }
                    arrive(own, come);
                }
            }
        }
        let [step, _] = self.consts(tile, tile.sheets[0].fluid);
        let moved = |sheets: &mut [Sheet], end: LinkEnd, by: i32| {
            sheets[usize::from(end.sheet)].depth[usize::from(end.cell)] += by;
        };
        // What comes through a link from high above makes foam.
        let surface = |sheets: &[Sheet], end: LinkEnd| {
            i64::from(sheets[usize::from(end.sheet)].flow().surface[usize::from(end.cell)])
        };
        let land = |sheets: &mut [Sheet], end: LinkEnd, flux: i32, from: i64| {
            let drop = (from - surface(sheets, end)) as f32;
            if flux > 0 && drop > step.fall {
                sheets[usize::from(end.sheet)].flow_mut().landed[usize::from(end.cell)] += flux as f32 * drop;
            }
        };
        let mut largest = 0;
        for number in 0..tile.links.len() {
            let link = tile.links[number];
            moved(&mut tile.sheets, link.a, -link.flux);
            moved(&mut tile.sheets, link.b, link.flux);
            let [a, b] = [link.a, link.b].map(|end| surface(&tile.sheets, end));
            land(&mut tile.sheets, link.b, link.flux, a);
            land(&mut tile.sheets, link.a, -link.flux, b);
            largest = largest.max(link.flux.abs());
        }
        for (side, edge) in [Edge::Left, Edge::Near].into_iter().enumerate() {
            for number in 0..tile.edge_links[side].len() {
                let link = tile.edge_links[side][number];
                moved(&mut tile.sheets, link.b, link.flux);
                if let (Around::Tile(slot), true) = (tile.around[edge as usize], link.flux > 0) {
                    let from = surface(&self.tile(slot).sheets, link.a);
                    land(&mut tile.sheets, link.b, link.flux, from);
                }
                largest = largest.max(link.flux.abs());
            }
        }
        for edge in [Edge::Right, Edge::Far] {
            for link in self.far_links(tile, edge) {
                moved(&mut tile.sheets, link.a, -link.flux);
                if let (Around::Tile(slot), true) = (tile.around[edge as usize], link.flux < 0) {
                    let from = surface(&self.tile(slot).sheets, link.b);
                    land(&mut tile.sheets, link.a, -link.flux, from);
                }
            }
        }
        let steps = self.steps.on(tile.key.land);
        for sheet in &mut tile.sheets {
            let [step, _] = steps[usize::from(sheet.fluid.0)].stretched(tile.stretch);
            let flow = sheet.flow.as_mut().expect("awake");
            largest = largest.max(kernel::apply(&mut sheet.depth, flow));
            if foams {
                kernel::foam(&step, &sheet.floor, &sheet.depth, flow);
            }
            debug_assert!(
                sheet.depth.iter().all(|&h| h >= 0),
                "a column below zero in {:?}",
                tile.key
            );
        }
        tile.largest = largest;
        tile.quiet = if largest <= self.limits.still {
            tile.quiet + 1
        } else {
            0
        };
        let home = tile.home.and_then(|home| self.body(home));
        let is_calm = home.filter(|home| home.spec.is_endless()).is_some_and(|home| {
            let [step, _] = self.consts(tile, tile.sheets[0].fluid);
            let sheet = &tile.sheets[0];
            step.is_calm(&sheet.floor, &sheet.depth, sheet.flow(), home.level, self.limits.calm)
        });
        tile.calm = if is_calm { tile.calm + 1 } else { 0 };
        tile.revision += 1;
    }

    /// Takes up to `depth` from every column that holds only a film, and gives
    /// it to the ground. A thin column at a pool's edge is not a film: the
    /// pool beside it stands above its floor and would fill it again.
    pub(super) fn soak(&mut self, slot: u32, depth: i32) {
        let film = self.limits.film;
        let mut soaked = Contents::default();
        let per_depth = self.limits.amount_per_depth;
        let tile = self.tiles[slot as usize].as_mut().expect("a slot in use");
        for sheet in &mut tile.sheets {
            let mut lost: Vec<usize> = Vec::new();
            for (i, j) in (1..=N).flat_map(|j| (1..=N).map(move |i| (i, j))) {
                let cell = at(i, j);
                if !(1..=film).contains(&sheet.depth[cell]) {
                    continue;
                }
                let pool = [cell - 1, cell + 1, cell - STRIDE, cell + STRIDE]
                    .into_iter()
                    .any(|beside| {
                        let (x, y) = (beside % STRIDE, beside / STRIDE);
                        let (depth, surface) = match &sheet.flow {
                            Some(flow) if x == 0 || y == 0 || x > N || y > N => {
                                (flow.reach[beside] as i32, flow.surface[beside])
                            }
                            _ => (
                                sheet.depth[beside],
                                sheet.floor[beside].saturating_add(sheet.depth[beside]),
                            ),
                        };
                        depth > film && surface > sheet.floor[cell]
                    });
                if !pool {
                    lost.push(cell);
                }
            }
            for cell in lost {
                sheet.draw(cell, depth, |fluid, units| {
                    soaked.add(fluid, Amount(i64::from(units) * per_depth))
                });
            }
        }
        if !soaked.is_empty() {
            tile.revision += 1;
            self.ledger.soaked.add_all(&soaked);
        }
    }

    pub(super) fn wake(&mut self, slot: u32) {
        let tile = self.tile_mut(slot);
        (tile.quiet, tile.calm) = (0, 0);
        if !tile.awake {
            tile.awake = true;
            for sheet in &mut tile.sheets {
                sheet.start();
            }
            self.awake.push(slot);
        }
    }
}

/// The way a shut face is pushed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Push {
    Out,
    In,
}

/// A square at rest beside a tile.
#[derive(Clone, Copy)]
struct Resting<'a> {
    rest: &'a Rest,
    body: &'a Body,
    dry: Option<&'a DryPlaces>,
}

/// Whether what the halo has at `row` beyond a side is a body's. A square at
/// rest names one floor a column. Of a sea that is as it was made what is under
/// that is full too but for its dry places, so its caves draw nothing and water
/// at the mouth of one stands still.
fn rests_at(Resting { rest, body, dry }: Resting<'_>, sheet: &Sheet, (edge, joint): (Edge, Joint), row: usize) -> bool {
    let halo = edge.beyond(row);
    let (floor, ceiling) = (sheet.floor[halo], sheet.ceiling[halo]);
    let cell = joint.inside(row);
    let place = [cell % STRIDE, cell / STRIDE];
    let is_full = || {
        rest.as_made
            && body.spec.is_sea()
            && floor < body.level
            && ceiling > depth(body.spec.bottom)
            && !dry.is_some_and(|dry| dry.has(place, Span { floor, ceiling }))
    };
    floor != SOLID && (ceiling == SOLID || is_full()) && rest.floor(place[0], place[1]).is_some()
}

/// An edge face: its gap, and the surfaces inside the tile and beyond it.
type Face = (Gap, i32, i32);

fn face(sheet: &Sheet, edge: Edge, row: usize) -> Face {
    let (cell, halo) = (edge.inside(row), edge.beyond(row));
    let surface = &sheet.flow().surface;
    (sheet.gap(cell, halo), surface[cell], surface[halo])
}

/// Shuts an edge face, and returns it.
fn shut(sheet: &mut Sheet, edge: Edge, row: usize) -> Face {
    let at = edge.face(row);
    let flow = sheet.flow_mut();
    if edge.is_x() {
        flow.next_vx[at] = 0.0;
    } else {
        flow.next_vy[at] = 0.0;
    }
    face(sheet, edge, row)
}

/// The surface and depth of a halo column that does not move.
fn quiet_halo(sheet: &mut Sheet, edge: Edge, row: usize, surface: i32, depth: i32) {
    let halo = edge.beyond(row);
    let flow = sheet.flow_mut();
    flow.surface[halo] = surface;
    flow.reach[halo] = depth as f32;
}

/// Stills everything beyond an edge. The face on the edge itself is the
/// sheet's own and keeps its motion.
fn still_halo(flow: &mut Flow, edge: Edge) {
    for row in 1..=N + 1 {
        let halo = edge.beyond(row);
        let (x, y) = match edge {
            Edge::Left | Edge::Near => (halo, halo),
            Edge::Right => (halo + 1, halo),
            Edge::Far => (halo, halo + STRIDE),
        };
        (flow.vx[x], flow.qx[x]) = (0.0, 0);
        (flow.vy[y], flow.qy[y]) = (0.0, 0);
        flow.foam[halo] = 0.0;
    }
}

/// Calls `act(first row, rows, sheet)` for each run of rows that meet the
/// same sheet.
#[inline]
fn for_each_run(meets: &[u8; N], mut act: impl FnMut(usize, usize, u8)) {
    let mut row = 0;
    while row < N {
        let met = meets[row];
        let len = meets[row..].iter().take_while(|&&m| m == met).count();
        if met != NONE {
            act(row + 1, len, met);
        }
        row += len;
    }
}

/// Copies a run of the halo from the tile across a side. Velocities and
/// fluxes include the face after the last row and, on the far sides, the
/// second face in.
fn copy_halo(flow: &mut Flow, other: &Flow, (edge, joint): (Edge, Joint), first: usize, len: usize) {
    copy_line(&mut flow.surface, &other.surface, (edge, joint), first, len);
    copy_line(&mut flow.reach, &other.reach, (edge, joint), first, len);
    if joint.turned {
        return copy_turned(flow, other, (edge, joint), first, len);
    }
    let in_x = usize::from(edge == Edge::Right);
    let in_y = usize::from(edge == Edge::Far) * STRIDE;
    let (more_x, more_y) = if edge.is_x() { (0, 1) } else { (1, 0) };
    let (to, from) = (edge.beyond(first), joint.inside(first));
    let along = if edge.is_x() { STRIDE } else { 1 };
    copy_from(&mut flow.vx, to + in_x, &other.vx, from + in_x, along, len + more_x);
    copy_from(&mut flow.qx, to + in_x, &other.qx, from + in_x, along, len + more_x);
    copy_from(&mut flow.vy, to + in_y, &other.vy, from + in_y, along, len + more_y);
    copy_from(&mut flow.qy, to + in_y, &other.qy, from + in_y, along, len + more_y);
}

/// The motion of [`copy_halo`] from a tile whose axes are the other way
/// round: what runs along this tile's side runs back along the next one's.
fn copy_turned(flow: &mut Flow, other: &Flow, (edge, joint): (Edge, Joint), first: usize, len: usize) {
    let is_x = edge.is_x();
    let (own_v, own_q, side_v, side_q) = if is_x {
        (&mut flow.vx, &mut flow.qx, &mut flow.vy, &mut flow.qy)
    } else {
        (&mut flow.vy, &mut flow.qy, &mut flow.vx, &mut flow.qx)
    };
    let (their_v, their_q, their_side_v, their_side_q) = if is_x {
        (&other.vy, &other.qy, &other.vx, &other.qx)
    } else {
        (&other.vx, &other.qx, &other.vy, &other.qy)
    };
    // From one face to the next: across the side and along it, here and there.
    let (across, along) = if is_x { (1, STRIDE) } else { (STRIDE, 1) };
    let (their_across, their_along) = (along, across);
    let second = usize::from(matches!(edge, Edge::Right | Edge::Far));
    for row in first..first + len {
        let (to, from) = (
            edge.beyond(row) + second * across,
            joint.inside(row) + second * their_across,
        );
        (own_v[to], own_q[to]) = (their_v[from], their_q[from]);
    }
    for row in first..=first + len {
        // The face before our row is the one after theirs.
        let (to, from) = (
            edge.beyond(1) + (row - 1) * along,
            joint.inside(N) + (N + 1 - row) * their_along,
        );
        (side_v[to], side_q[to]) = (-their_side_v[from], -their_side_q[from]);
    }
}

/// Copies the inner edge column of the next tile into the halo, for a run.
fn copy_line<T: Copy>(to: &mut [T; CELLS], from: &[T; CELLS], (edge, joint): (Edge, Joint), first: usize, len: usize) {
    if joint.turned {
        for row in first..first + len {
            to[edge.beyond(row)] = from[joint.inside(row)];
        }
        return;
    }
    let along = if edge.is_x() { STRIDE } else { 1 };
    copy_from(to, edge.beyond(first), from, joint.inside(first), along, len);
}

#[inline]
fn copy_from<T: Copy>(to: &mut [T; CELLS], at: usize, from: &[T; CELLS], start: usize, along: usize, len: usize) {
    if along == 1 {
        to[at..at + len].copy_from_slice(&from[start..start + len]);
        return;
    }
    for (to, from) in to[at..]
        .iter_mut()
        .step_by(along)
        .zip(from[start..].iter().step_by(along))
        .take(len)
    {
        *to = *from;
    }
}
