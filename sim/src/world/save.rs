//! Taking what is not as it was made out of a world, and putting it in an
//! empty one ([`crate::saved`]).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::World;
use super::hollow::DryPlaces;
use super::rest::{Filled, house};
use crate::area::Area;
use crate::body::{Body, BodyId};
use crate::contents::Contents;
use crate::fluid::FluidId;
use crate::grid::{BallId, Land};
use crate::kernel::{Flow, N, at};
use crate::saved::{COLUMNS, Kind, Motion, Saved, SavedBody, SavedLayer, SavedSquare, SavedTile};
use crate::terrain::Terrain;
use crate::tile::{Around, Tile, TileKey};
use crate::units::Amount;

/// The place of a column of a square in a sheet.
fn cell(column: usize) -> usize {
    at(column % N + 1, column / N + 1)
}

impl World {
    /// Everything that is not as the bodies were made.
    pub fn saved(&self) -> Saved {
        let mut saved = Saved {
            cell: self.settings.cell,
            balls: BTreeMap::new(),
            bodies: self.changed_bodies().collect(),
            squares: self
                .changed_squares()
                .filter_map(|(key, _)| Some((key, self.saved_square(key)?)))
                .collect(),
            bricks: self
                .changed_bricks()
                .into_keys()
                .map(|key| (key, self.saved_brick(key)))
                .collect(),
        };
        let lands = saved.squares.keys().filter_map(|key| key.land.on_ball());
        let areas = saved.bodies.values().filter_map(|body| body.spec.area.ball());
        let air = saved.bricks.keys().filter_map(|key| key.square.land.on_ball());
        let used: BTreeSet<BallId> = lands.chain(air).map(|(ball, _)| ball).chain(areas).collect();
        let balls = self.balls().filter(|(id, _)| used.contains(id));
        saved.balls = balls.map(|(id, ball)| (id, *ball)).collect();
        saved
    }

    /// The bodies that are not as they were made.
    pub fn changed_bodies(&self) -> impl Iterator<Item = (BodyId, SavedBody)> + '_ {
        self.bodies.iter().enumerate().filter_map(|(id, body)| {
            let body = body.as_ref().filter(|body| !body.is_as_made())?;
            Some((BodyId(id as u32), body.save()))
        })
    }

    /// The squares that are not as the bodies were made, each with a number
    /// that is another whenever it changed.
    pub fn changed_squares(&self) -> impl Iterator<Item = (TileKey, u64)> + '_ {
        let tiles = self.tiles.iter().flatten().map(|tile| (tile.key, tile.revision));
        let rests = self.rests.iter().filter(|(_, rest)| !rest.as_made);
        let made = self.bodies.iter().flatten().filter(|body| !body.found);
        let areas: Vec<_> = made.map(|body| self.grid.may_meet(&body.spec.area, 0)).collect();
        let dry = self.changed.iter().filter(move |key| {
            let holds = self.by_key.contains_key(key) || self.rests.contains_key(key) || self.coming.contains_key(key);
            !holds && !self.is_kept(**key) && areas.iter().any(|holds| holds(**key))
        });
        let kept = self.hollows.all_kept().filter(|(key, _)| {
            let is_told = self.by_key.contains_key(key) || self.coming.contains_key(key);
            !is_told && self.rests.get(key).is_none_or(|rest| rest.as_made)
        });
        tiles
            .chain(rests.map(|(key, rest)| (*key, rest.made)))
            .chain(self.coming.keys().map(|key| (*key, u64::MAX)))
            .chain(dry.map(|key| (*key, 0)))
            .chain(kept.map(|(key, kept)| (*key, kept.made)))
    }

    fn is_kept(&self, key: TileKey) -> bool {
        self.hollows.kept(key).is_some()
    }

    /// One of [`Self::changed_squares`]. None when it is as it was made.
    pub fn saved_square(&self, key: TileKey) -> Option<SavedSquare> {
        let kind = if let Some(&slot) = self.by_key.get(&key) {
            Kind::Tile(save_tile(self.tile(slot)))
        } else if let Some(tile) = self.coming.get(&key) {
            Kind::Tile(tile.clone())
        } else if let Some(rest) = self.rests.get(&key) {
            if rest.as_made {
                if !self.is_kept(key) {
                    return None;
                }
                Kind::AsMade
            } else {
                let mut rest = rest.clone();
                rest.made = 0;
                Kind::Rest(rest)
            }
        } else if self.changed.contains(&key) {
            Kind::Dry
        } else if self.is_kept(key) {
            Kind::AsMade
        } else {
            return None;
        };
        let dry = self.hollows.kept(key).map(|kept| kept.dry.clone());
        Some(SavedSquare { kind, dry })
    }

    /// Puts what was saved in a world that has no fluid yet, and returns the
    /// ids its bodies have now. Whoever made a body that is among them must
    /// not make it again. What stands over ground that is not known waits for
    /// [`Self::terrain_changed`].
    ///
    /// # Panics
    /// When there is fluid in the world, or the cells are of another size.
    pub fn restore(&mut self, saved: Saved, terrain: &dyn Terrain) -> BTreeMap<BodyId, BodyId> {
        assert_eq!(saved.cell, self.settings.cell, "saved with other cells");
        assert!(
            self.by_key.is_empty() && self.rests.is_empty() && self.bodies.is_empty(),
            "only an empty world takes back what was saved"
        );
        for (id, ball) in saved.balls {
            self.set_ball(id, ball.radius, ball.gravity);
        }
        let count = self.steps.on(Land::PLANE).len();
        let known = move |fluid: FluidId| {
            if usize::from(fluid.0) < count {
                fluid
            } else {
                FluidId(0)
            }
        };
        let mut given = Contents::default();
        let mut ids = BTreeMap::new();
        for (id, mut body) in saved.bodies {
            body.rename(known);
            given.add_all(body.contents());
            self.meet(body.spec.fluid);
            body.contents().parts().for_each(|part| self.meet(part.0));
            let mut body = Body::saved(body);
            if !body.found {
                let squares = saved.squares.iter();
                let others = squares.filter(|(_, square)| !matches!(square.kind, Kind::AsMade));
                let elsewhere: HashSet<&TileKey> = others.map(|(key, _)| key).chain(&body.waiting).collect();
                body.coming_back = self.squares_of(&body.spec);
                body.coming_back.retain(|key| !elsewhere.contains(key));
            }
            ids.insert(id, self.put_body(body));
        }
        for (key, mut square) in saved.squares {
            if !self.grid.has(key) {
                continue;
            }
            square.rename(known);
            if let Some(dry) = square.dry {
                self.keep_dry(key, (*dry).clone());
            }
            match square.kind {
                Kind::AsMade => continue,
                Kind::Dry => {}
                Kind::Rest(mut rest) => {
                    // Without its body it holds nothing.
                    let Some(&id) = ids.get(&rest.body) else { continue };
                    rest.body = id;
                    rest.made = self.touch();
                    self.body_mut(id).expect("put above").put_back(key);
                    self.rests.insert(key, rest);
                }
                Kind::Tile(mut tile) => {
                    tile.home = tile.home.and_then(|home| ids.get(&home).copied());
                    tile.for_each_fluid(|fluid, units| {
                        given.add(fluid, Amount(units * self.limits.amount_per_depth));
                        self.meet(fluid);
                    });
                    self.coming.insert(key, tile);
                }
            }
            self.changed.insert(key);
            self.stirred.insert(key);
        }
        self.ledger.given.add_all(&given);
        for (key, brick) in saved.bricks {
            self.put_brick(key, brick, terrain);
        }
        self.come_back(None, terrain);
        ids
    }

    /// Finds again what tiles that were put here in motion know from the last
    /// step, and from the tiles beside them: the next step carries motion by it.
    pub(super) fn run_on(&mut self, slots: &[u32]) {
        for &slot in slots {
            self.surfaces(slot);
            let beside = self.tile(slot).around;
            let beside = beside.into_iter().filter_map(|around| match around {
                Around::Tile(beside) => Some(beside),
                Around::Ground => None,
            });
            // Between steps the new speeds are room for the next ones.
            for slot in beside.chain([slot]) {
                for sheet in &mut self.tile_mut(slot).sheets {
                    if let Some(flow) = &mut sheet.flow {
                        flow.next_vx.clone_from(&flow.vx);
                        flow.next_vy.clone_from(&flow.vy);
                    }
                }
            }
        }
        for &slot in slots {
            self.far_faces(slot);
        }
        for &slot in slots {
            for sheet in &mut self.tile_mut(slot).sheets {
                let flow = sheet.flow_mut();
                flow.vx.clone_from(&flow.next_vx);
                flow.vy.clone_from(&flow.next_vy);
            }
            self.fluxes(slot);
        }
    }

    /// Puts the squares that wait for their ground where it is known now, of
    /// all or of those that read the ground of an area. Returns which.
    pub(super) fn come_back(&mut self, area: Option<&Area>, terrain: &dyn Terrain) -> HashSet<TileKey> {
        let grid = self.grid.clone();
        let meets = area.map(|area| grid.may_meet(area, 1));
        let within = |key: &TileKey| meets.as_ref().is_none_or(|meets| meets(*key));
        let mut back = HashSet::new();
        for index in 0..self.bodies.len() {
            let Some(body) = &mut self.bodies[index] else { continue };
            if body.coming_back.is_empty() {
                continue;
            }
            let (id, spec) = (BodyId(index as u32), body.spec.clone());
            let (due, mut later): (Vec<_>, Vec<_>) =
                std::mem::take(&mut body.coming_back).into_iter().partition(within);
            let mut run_out = Vec::new();
            for key in due {
                match self.fill(id, &spec, key, &DryPlaces::default(), terrain) {
                    Some(Filled { rest, units, live }) if units > 0 => {
                        if self.by_key.contains_key(&key) || self.rests.contains_key(&key) {
                            continue;
                        }
                        let mut rest = rest.made_so();
                        rest.made = self.touch();
                        self.changed.remove(&key);
                        self.stirred.insert(key);
                        self.rests.insert(key, rest);
                        self.body_mut(id).expect("in use").put_back(key);
                        back.insert(key);
                        if live && !spec.is_endless() {
                            run_out.push(key);
                        }
                    }
                    Some(_) => {}
                    None => later.push(key),
                }
            }
            let rests = &self.rests;
            let body = self.bodies[index].as_mut().expect("in use");
            body.coming_back = later;
            if body.coming_back.is_empty() {
                let squares = body.squares.clone();
                body.all_back(squares.iter().filter_map(|key| rests.get(key)));
            }
            // The ground changed while it was away.
            for key in run_out {
                self.enter(key, spec.fluid, terrain);
            }
        }
        let mut moves = Vec::new();
        let due: Vec<TileKey> = self.coming.keys().filter(|key| within(key)).copied().collect();
        for key in due {
            let base = self.coming[&key].layers.first().map_or(FluidId(0), |layer| layer.fluid);
            // Fluid ran in there first: the tile joins it.
            if self.rests.contains_key(&key) {
                self.enter(key, base, terrain);
            }
            if let Some(tile) = self.tile_over(key, base, terrain) {
                let saved = self.coming.remove(&key).expect("one that is due");
                moves.extend(self.put_tile(tile, saved));
                back.insert(key);
            }
        }
        self.run_on(&moves);
        back
    }

    /// Fills a tile over the ground as it is now with what a saved one held.
    /// Returns its slot when it moves: then [`Self::run_on`] comes next.
    pub(super) fn put_tile(&mut self, mut tile: Tile, saved: SavedTile) -> Option<u32> {
        let key = tile.key;
        tile.home = saved.home;
        for sheet in &mut tile.sheets {
            sheet.flow = Some(Flow::still());
        }
        let per_depth = self.limits.amount_per_depth;
        let mut buried = Contents::default();
        let mut same = pour(&mut tile, &saved, &mut buried, per_depth);
        // Fluid that ran in before it stays.
        if let Some(&slot) = self.by_key.get(&key) {
            let there = save_tile(&self.remove(slot));
            pour(&mut tile, &there, &mut buried, per_depth);
            same = false;
        }
        self.ledger.buried.add_all(&buried);
        tile.awake = saved.awake || !same;
        for sheet in &mut tile.sheets {
            if tile.awake {
                sheet.start();
            } else {
                sheet.flow = None;
            }
        }
        let awake = tile.awake;
        let slot = self.insert(tile);
        if awake {
            self.awake.push(slot);
        }
        awake.then_some(slot)
    }
}

pub(super) fn save_tile(tile: &Tile) -> SavedTile {
    let layers = tile.sheets.iter().map(|sheet| {
        let mut layer = SavedLayer::new(sheet.fluid);
        layer.motion = sheet.flow.as_ref().map(|flow| {
            let mut motion = Motion::still();
            for column in 0..COLUMNS {
                let cell = cell(column);
                motion.set(column, [flow.vx[cell], flow.vy[cell], flow.foam[cell]]);
            }
            motion
        });
        for column in 0..COLUMNS {
            layer.depth[column] = sheet.depth[cell(column)];
            if layer.keeps(column) {
                layer.set_floor(column, sheet.floor[cell(column)]);
            }
        }
        for carried in &sheet.carried {
            let mut depth = Box::new([0; COLUMNS]);
            for (column, depth) in depth.iter_mut().enumerate() {
                *depth = carried.depth[cell(column)];
            }
            if depth.iter().any(|&h| h > 0) {
                layer.carried.push((carried.fluid, depth));
            }
        }
        layer
    });
    let layers = layers.filter(|layer| (0..COLUMNS).any(|column| layer.keeps(column)));
    SavedTile {
        awake: tile.awake,
        home: tile.home,
        layers: layers.collect(),
    }
}

/// Pours what a saved tile held in a tile, and what finds no room in
/// `buried`. Returns whether every column is where it was.
fn pour(tile: &mut Tile, saved: &SavedTile, buried: &mut Contents, per_depth: i64) -> bool {
    let mut same = true;
    let mut parts = Vec::new();
    for layer in &saved.layers {
        for column in (0..COLUMNS).filter(|&column| layer.keeps(column)) {
            parts.clear();
            parts.extend(layer.carried.iter().map(|(fluid, depth)| (*fluid, depth[column])));
            let carried: i32 = parts.iter().map(|part| part.1).sum();
            parts.push((layer.fluid, layer.depth[column] - carried));
            let Some((sheet, place)) = house(tile, cell(column), layer.floor(column), &parts) else {
                for &(fluid, units) in &parts {
                    buried.add(fluid, Amount(i64::from(units) * per_depth));
                }
                same = false;
                continue;
            };
            let sheet = &mut tile.sheets[sheet];
            let stayed = place == cell(column) && layer.stands_on(column, sheet.floor[place]);
            same &= stayed;
            if let (Some(motion), Some(flow), true) = (&layer.motion, &mut sheet.flow, stayed) {
                [flow.vx[place], flow.vy[place], flow.foam[place]] = motion.get(column);
            }
        }
    }
    same
}
