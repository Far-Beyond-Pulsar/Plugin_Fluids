//! One step of the tiles that are awake.
//!
//! The step is a list of phases. Each runs over every awake tile and reads
//! only what the phases before it wrote, so the order of tiles does not
//! matter. A tile fills its halo from its neighbours between phases.

use super::{SOAK_EVERY, World};
use crate::body::BodyId;
use crate::contents::Contents;
use crate::fluid::FluidId;
use crate::kernel::{self, CELLS, FOAM_EVERY, Flow, Gap, Ints, N, STRIDE, Step, at};
use crate::mix::{self, Way};
use crate::terrain::Terrain;
use crate::tile::{Around, Edge, Link, LinkEnd, NONE, Sheet, Tile, TileKey};
use crate::units::{Amount, SOLID};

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
        for slot in scratch.wake.drain(..) {
            self.wake(slot);
        }
        for (key, fluid) in scratch.enter.drain(..) {
            self.enter(key, fluid, terrain);
        }
        self.scratch = scratch;
        self.level_bodies(terrain);
        self.rest_quiet_tiles(terrain);
    }

    /// Lends one tile out of the world, so that it can read the others.
    fn with_tile(&mut self, slot: u32, act: impl FnOnce(&mut Self, &mut Tile)) {
        let mut tile = self.tiles[slot as usize].take().expect("a slot in use");
        act(self, &mut tile);
        self.tiles[slot as usize] = Some(tile);
    }

    fn consts(&self, fluid: FluidId) -> Step {
        self.steps[usize::from(fluid.0)]
    }

    pub(super) fn surfaces(&mut self, slot: u32) {
        let tile = self.tiles[slot as usize].as_mut().expect("a slot in use");
        for sheet in &mut tile.sheets {
            let step = &self.steps[usize::from(sheet.fluid.0)];
            let flow = sheet.flow.as_mut().expect("awake");
            kernel::surfaces(step, &sheet.floor, &sheet.ceiling, &sheet.depth, sheet.roofed, flow);
            if let Some(sunk) = &sheet.sunk {
                kernel::raise(sunk, flow);
            }
        }
    }

    fn velocities(&mut self, slot: u32) {
        let tile = self.tiles[slot as usize].as_mut().expect("a slot in use");
        for sheet in &mut tile.sheets {
            let step = &self.steps[usize::from(sheet.fluid.0)];
            kernel::velocities(step, &sheet.floor, &sheet.ceiling, sheet.flow.as_mut().expect("awake"));
        }
    }

    pub(super) fn fluxes(&mut self, slot: u32) {
        let tile = self.tiles[slot as usize].as_mut().expect("a slot in use");
        for sheet in &mut tile.sheets {
            let step = &self.steps[usize::from(sheet.fluid.0)];
            let flow = sheet.flow.as_mut().expect("awake");
            kernel::fluxes(step, &sheet.floor, &sheet.ceiling, flow);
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
            match tile.around[edge as usize] {
                Around::Tile(slot) => {
                    let across = self.tile(slot);
                    if across.awake {
                        for sheet in &mut tile.sheets {
                            for_each_run(&sheet.meets[edge as usize], |first, len, met| {
                                let other = across.sheets[usize::from(met)].flow();
                                let flow = sheet.flow.as_mut().expect("awake");
                                copy_halo(flow, other, edge, first, len);
                                if foams {
                                    copy_line(&mut flow.foam, &other.foam, edge, first, len);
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
                                    let cell = edge.opposite().inside(row);
                                    let surface = self.head(other, cell);
                                    quiet_halo(sheet, edge, row, surface, other.depth[cell]);
                                }
                            }
                        }
                    }
                }
                Around::Ground => {
                    let rest = self.rests.get(&tile.key.neighbour(edge));
                    let level = rest.and_then(|rest| self.body(rest.body)).map(|body| body.level);
                    let reach = self.consts(tile.sheets[0].fluid).reach;
                    for sheet in &mut tile.sheets {
                        still_halo(sheet.flow_mut(), edge);
                        for row in 1..=N {
                            let halo = edge.beyond(row);
                            let floor = sheet.floor[halo];
                            let surface = match (rest, level) {
                                (Some(rest), Some(level)) if rests_at(rest, sheet, edge, row) => level.max(floor),
                                _ => floor,
                            };
                            let depth = if floor == SOLID {
                                0
                            } else {
                                surface.saturating_sub(floor)
                            };
                            quiet_halo(sheet, edge, row, surface, depth);
                            let flow = sheet.flow_mut();
                            flow.reach[halo] = flow.reach[halo].min(reach);
                        }
                    }
                }
            }
        }
    }

    /// The surface or head of a column of a tile asleep.
    fn head(&self, sheet: &Sheet, cell: usize) -> i32 {
        let step = self.consts(sheet.fluid);
        step.head(sheet.floor[cell], sheet.ceiling[cell], sheet.depth[cell])
            .saturating_add(sheet.sunk(cell))
    }

    /// Which way fluid would run through a shut face, if enough would to be
    /// worth stepping: a drop alone is not, for a film on a slope always has one.
    fn pushes(&self, (gap, inside, beyond): Face, fluid: FluidId) -> Option<Push> {
        let drop = gap.drop(inside, beyond);
        let flows = drop.abs() > self.limits.wake
            && self.consts(fluid).steady_flux(gap, inside, beyond) > self.limits.still as f32;
        flows.then_some(if drop > 0 { Push::Out } else { Push::In })
    }

    /// Settles the far faces: a face between two awake tiles takes the
    /// velocity its owner found, one against a tile asleep or dry ground
    /// stays shut, and says so if fluid pushes on it.
    fn edges(&self, tile: &mut Tile, scratch: &mut Scratch) {
        for edge in Edge::ALL {
            match tile.around[edge as usize] {
                Around::Tile(slot) => {
                    let across = self.tile(slot);
                    if across.awake {
                        if matches!(edge, Edge::Right | Edge::Far) {
                            for sheet in &mut tile.sheets {
                                for_each_run(&sheet.meets[edge as usize], |first, len, met| {
                                    let other = across.sheets[usize::from(met)].flow();
                                    let flow = sheet.flow.as_mut().expect("awake");
                                    for row in first..first + len {
                                        let (own, theirs) = (edge.face(row), edge.opposite().face(row));
                                        if edge.is_x() {
                                            flow.next_vx[own] = other.next_vx[theirs];
                                        } else {
                                            flow.next_vy[own] = other.next_vy[theirs];
                                        }
                                    }
                                });
                            }
                        }
                        continue;
                    }
                    let mut pushed = false;
                    for sheet in &mut tile.sheets {
                        for row in 1..=N {
                            pushed |= self.pushes(shut(sheet, edge, row), sheet.fluid).is_some();
                        }
                    }
                    if pushed {
                        scratch.wake.push(slot);
                    }
                }
                Around::Ground => {
                    let key = tile.key.neighbour(edge);
                    let rest = self.rests.get(&key);
                    for sheet in &mut tile.sheets {
                        let mut enter = false;
                        for row in 1..=N {
                            if rest.is_some_and(|rest| rests_at(rest, sheet, edge, row)) {
                                let (gap, inside, beyond) = face(sheet, edge, row);
                                enter |= gap.drop(inside, beyond).abs() > self.limits.disturb;
                            } else {
                                enter |= self.pushes(shut(sheet, edge, row), sheet.fluid) == Some(Push::Out);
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
        let step = self.consts(tile.sheets[0].fluid);
        let Tile {
            sheets,
            links,
            edge_links,
            around,
            ..
        } = tile;
        let surface =
            |sheets: &[Sheet], end: LinkEnd| sheets[usize::from(end.sheet)].flow().surface[usize::from(end.cell)];
        // A tile asleep has no surfaces at hand.
        let asleep = |tile: &Tile, end: LinkEnd| {
            let sheet = &tile.sheets[usize::from(end.sheet)];
            (self.head(sheet, usize::from(end.cell)), sheet.fluid)
        };
        let run = |link: &mut Link, a: i32, b: i32| {
            link.speed = step.face(link.gap, a, b, link.speed);
            link.flux = step.flux(link.gap, a, b, link.speed);
        };
        for link in links.iter_mut() {
            run(link, surface(sheets, link.a), surface(sheets, link.b));
        }
        for (links, edge) in edge_links.iter_mut().zip([Edge::Left, Edge::Near]) {
            let Around::Tile(slot) = around[edge as usize] else {
                continue;
            };
            let across = self.tile(slot);
            for link in links.iter_mut() {
                let b = surface(sheets, link.b);
                if across.awake {
                    run(link, surface(&across.sheets, link.a), b);
                } else {
                    (link.speed, link.flux) = (0.0, 0);
                    let (a, fluid) = asleep(across, link.a);
                    if self.pushes((link.gap, a, b), fluid).is_some() {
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
            let side = edge.opposite().link_side().expect("left or near");
            let pushed = across.edge_links[side].iter().any(|link| {
                let (b, fluid) = asleep(across, link.b);
                self.pushes((link.gap, surface(sheets, link.a), b), fluid).is_some()
            });
            if pushed {
                scratch.wake.push(slot);
            }
        }
    }

    /// The fluxes of the links across `edge` that belong to the next tile, as
    /// this tile's columns see them: sheet, column, and what each gives.
    fn far_links<'a>(&'a self, tile: &Tile, edge: Edge) -> impl Iterator<Item = &'a Link> + use<'a> {
        let side = edge.opposite().link_side().expect("right or far");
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
                        edge,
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
            for sheet in &mut tile.sheets {
                for_each_run(&sheet.meets[edge as usize], |first, len, met| {
                    let other = across.sheets[usize::from(met)].flow();
                    let flow = sheet.flow.as_mut().expect("awake");
                    for row in first..first + len {
                        let (own, theirs) = (edge.face(row), edge.opposite().face(row));
                        if edge.is_x() {
                            flow.qx[own] = other.qx[theirs];
                        } else {
                            flow.qy[own] = other.qy[theirs];
                        }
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
            let around = tile.around;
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
                        if let (Around::Tile(to), true) = (around[edge as usize], met != NONE) {
                            send(to, met, edge.opposite().inside(row), fluid, depth);
                        } else if let Some(rest) = self.rests.get(&tile.key.neighbour(edge)) {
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
            let Some(rest) = self.rests.get(&tile.key.neighbour(edge)) else {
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
                    if self.mixing && !body.spec.endless {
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
        let step = self.consts(tile.sheets[0].fluid);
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
        for sheet in &mut tile.sheets {
            let step = &self.steps[usize::from(sheet.fluid.0)];
            let flow = sheet.flow.as_mut().expect("awake");
            largest = largest.max(kernel::apply(&mut sheet.depth, flow));
            if foams {
                kernel::foam(step, &sheet.floor, &sheet.depth, flow);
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
        tile.quiet = 0;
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

/// Whether the halo column at `row` beyond `edge` is a body's.
fn rests_at(rest: &crate::body::Rest, sheet: &Sheet, edge: Edge, row: usize) -> bool {
    let (i, j) = match edge {
        Edge::Left => (N, row),
        Edge::Right => (1, row),
        Edge::Near => (row, N),
        Edge::Far => (row, 1),
    };
    let halo = edge.beyond(row);
    sheet.floor[halo] != SOLID && sheet.ceiling[halo] == SOLID && rest.floor(i, j).is_some()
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

/// Copies a run of the halo from the tile across `edge`. Velocities and
/// fluxes include the face after the last row and, on the far sides, the
/// second face in.
fn copy_halo(flow: &mut Flow, other: &Flow, edge: Edge, first: usize, len: usize) {
    copy_line(&mut flow.surface, &other.surface, edge, first, len);
    copy_line(&mut flow.reach, &other.reach, edge, first, len);
    let in_x = usize::from(edge == Edge::Right);
    let in_y = usize::from(edge == Edge::Far) * STRIDE;
    let (more_x, more_y) = if edge.is_x() { (0, 1) } else { (1, 0) };
    let (to, from) = (edge.beyond(first), edge.opposite().inside(first));
    let along = if edge.is_x() { STRIDE } else { 1 };
    copy_from(&mut flow.vx, to + in_x, &other.vx, from + in_x, along, len + more_x);
    copy_from(&mut flow.qx, to + in_x, &other.qx, from + in_x, along, len + more_x);
    copy_from(&mut flow.vy, to + in_y, &other.vy, from + in_y, along, len + more_y);
    copy_from(&mut flow.qy, to + in_y, &other.qy, from + in_y, along, len + more_y);
}

/// Copies the inner edge column of the next tile into the halo, for a run.
fn copy_line<T: Copy>(to: &mut [T; CELLS], from: &[T; CELLS], edge: Edge, first: usize, len: usize) {
    let along = if edge.is_x() { STRIDE } else { 1 };
    copy_from(to, edge.beyond(first), from, edge.opposite().inside(first), along, len);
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
