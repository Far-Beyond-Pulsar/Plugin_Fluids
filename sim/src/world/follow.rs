//! Making one world stand as another does: a player's as the server's.
//!
//! Both step by themselves, and the one that follows is put right a square
//! and a body at a time, while it runs. What it is told is where the fluid is,
//! not what moved: the difference is entered in the ledger as given.

use std::collections::BTreeSet;

use super::World;
use super::hollow::DryPlaces;
use super::rest::Filled;
use super::save::save_tile;
use crate::body::{Body, BodyId, Rest};
use crate::contents::Contents;
use crate::kernel::N;
use crate::saved::{COLUMNS, Kind, SavedSquare, SavedTile, Standing};
use crate::terrain::Terrain;
use crate::tile::TileKey;
use crate::units::{Amount, depth, metres};

/// Where the fluid of a column stands and how much there is, in depth units.
type Column = Option<(i32, i32)>;

impl World {
    /// The squares that may have changed since the last call, with those in
    /// motion: of a lake at rest none, however large.
    pub fn stirred(&mut self) -> BTreeSet<TileKey> {
        let mut stirred: BTreeSet<TileKey> = self.stirred.drain().collect();
        stirred.extend(self.awake.iter().map(|&slot| self.tile(slot).key));
        stirred
    }

    /// The bodies that are not as they were made, and how they stand.
    pub fn standing(&self) -> impl Iterator<Item = (BodyId, Standing)> + '_ {
        let bodies = self.bodies.iter().enumerate();
        bodies.filter_map(|(id, body)| {
            let body = body.as_ref().filter(|body| !body.is_as_made())?;
            Some((BodyId(id as u32), body.standing()))
        })
    }

    /// How a body stands.
    pub fn stands(&self, id: BodyId) -> Option<Standing> {
        self.body(id).map(Body::standing)
    }

    /// How it stood when it was made.
    pub fn stood(&self, id: BodyId) -> Option<Standing> {
        let body = self.body(id)?;
        Some(Standing {
            level: depth(body.spec.level),
            contents: Contents::of(body.spec.fluid, Amount(1)),
            ..body.standing()
        })
    }

    /// A body that is found in the other world and not in this one. It has no
    /// squares yet, and goes with its last like any that is found.
    pub fn find_body(&mut self, standing: &Standing) -> BodyId {
        self.meet(standing.spec.fluid);
        let mut body = Body::new(standing.spec.clone(), standing.level, standing.level);
        body.found = true;
        self.put_body(body)
    }

    /// Brings a body to a level, and its fluids to the proportion they have.
    pub fn stand(&mut self, id: BodyId, standing: &Standing) {
        let Some(body) = self.body_mut(id) else { return };
        let moved = body.level != standing.level;
        (body.level, body.checked) = (standing.level, standing.level);
        standing.contents.parts().for_each(|part| self.meet(part.0));
        self.fill_to_level(id, &standing.contents);
        if moved {
            self.touch();
        }
    }

    /// Gives a body what its squares hold below its level, of this mixture.
    fn fill_to_level(&mut self, id: BodyId, mixture: &Contents) {
        let per_depth = self.limits.amount_per_depth;
        let Some(body) = self.body_mut(id).filter(|body| !body.spec.is_endless()) else {
            return;
        };
        let old = std::mem::take(&mut body.contents);
        body.hold_to_level(mixture, per_depth);
        let new = body.contents.clone();
        self.ledger.given.add_all(&new);
        for (fluid, amount) in old.parts() {
            self.ledger.given.add(fluid, -amount);
        }
    }

    /// Makes squares what they are in the other world, `None` as the bodies
    /// were made. Their bodies are named as in this one ([`SavedSquare::keep_in`]).
    ///
    /// A body keeps its level: [`Self::stand`] changes that.
    pub fn put_squares(
        &mut self,
        squares: impl IntoIterator<Item = (TileKey, Option<SavedSquare>)>,
        terrain: &dyn Terrain,
    ) {
        let mut moves = Vec::new();
        for (key, square) in squares {
            if !self.grid.has(key) {
                continue;
            }
            self.clear_square(key);
            self.forget_dry(key);
            self.stirred.insert(key);
            let Some(SavedSquare { kind, dry }) = square else {
                self.make_square(key, terrain);
                continue;
            };
            if let Some(dry) = dry {
                self.keep_dry(key, (*dry).clone());
            }
            if matches!(kind, Kind::AsMade) {
                self.make_square(key, terrain);
                continue;
            }
            self.changed.insert(key);
            match kind {
                Kind::AsMade => {}
                Kind::Dry => {}
                Kind::Rest(rest) if self.body(rest.body).is_some() => self.put_rest(key, rest),
                // Without its body it holds nothing.
                Kind::Rest(_) => {}
                Kind::Tile(mut tile) => {
                    tile.home = tile.home.filter(|home| self.body(*home).is_some());
                    moves.extend(self.put_moving(key, tile, terrain));
                }
            }
        }
        // One that is put twice is another tile by now.
        moves.retain(|&slot| self.tiles[slot as usize].as_ref().is_some_and(|tile| tile.awake));
        self.run_on(&moves);
    }

    /// Takes everything out of a square.
    pub(super) fn clear_square(&mut self, key: TileKey) {
        let per_depth = self.limits.amount_per_depth;
        if let Some(&slot) = self.by_key.get(&key) {
            let tile = self.remove(slot);
            let given = &mut self.ledger.given;
            tile.for_each_fluid(|fluid, units| given.add(fluid, Amount(-units * per_depth)));
        }
        if let Some(tile) = self.coming.remove(&key) {
            let given = &mut self.ledger.given;
            tile.for_each_fluid(|fluid, units| given.add(fluid, Amount(-units * per_depth)));
        }
        if let Some(rest) = self.rests.remove(&key) {
            self.touch();
            let body = self.body_mut(rest.body).expect("a square's body");
            body.uncover(key, &rest);
            let mixture = body.contents.clone();
            self.fill_to_level(rest.body, &mixture);
        }
        self.forget_look(key);
        for body in self.bodies.iter_mut().flatten() {
            body.waiting.retain(|waiting| *waiting != key);
        }
    }

    fn put_rest(&mut self, key: TileKey, mut rest: Rest) {
        rest.made = self.touch();
        let id = rest.body;
        let body = self.body(id).expect("looked for");
        let (level, mixture) = (body.level, body.contents.clone());
        self.cover(id, key, &rest, level);
        self.rests.insert(key, rest);
        self.fill_to_level(id, &mixture);
    }

    fn put_moving(&mut self, key: TileKey, tile: SavedTile, terrain: &dyn Terrain) -> Option<u32> {
        let per_depth = self.limits.amount_per_depth;
        let base = tile.layers.first()?.fluid;
        tile.for_each_fluid(|fluid, units| {
            self.ledger.given.add(fluid, Amount(units * per_depth));
            self.meet(fluid);
        });
        match self.tile_over(key, base, terrain) {
            Some(over) => self.put_tile(over, tile),
            None => {
                self.coming.insert(key, tile);
                None
            }
        }
    }

    /// Fills an empty square as the body that is there did when it was made.
    fn make_square(&mut self, key: TileKey, terrain: &dyn Terrain) {
        self.changed.remove(&key);
        for id in (0..self.bodies.len() as u32).map(BodyId) {
            let Some(body) = self.body(id).filter(|body| !body.found) else {
                continue;
            };
            let spec = body.spec.clone();
            // A sea is looked at when something is beside it.
            if spec.is_sea() || !self.grid.may_meet(&spec.area, 0)(key) {
                continue;
            }
            match self.fill(id, &spec, key, &DryPlaces::default(), terrain) {
                Some(Filled { rest, units, .. }) if units > 0 => return self.put_rest(key, rest.made_so()),
                Some(_) => {}
                None => self.body_mut(id).expect("looked for").waiting.push(key),
            }
        }
    }

    /// How far a square is from what it is in the other world, in metres: the
    /// most any column differs in height, or in depth where one is dry. None
    /// as the bodies were made.
    pub fn off(&self, key: TileKey, square: Option<&SavedSquare>) -> f64 {
        let its = square.and_then(|square| square.dry.as_deref());
        if self.hollows.kept(key).map(|kept| &*kept.dry) != its {
            return f64::INFINITY;
        }
        let Some(square) = square.filter(|square| !matches!(square.kind, Kind::AsMade)) else {
            let here = self.by_key.contains_key(&key) || self.coming.contains_key(&key);
            let changed = self.changed.contains(&key) || self.rests.get(&key).is_some_and(|rest| !rest.as_made);
            return if here || changed { f64::INFINITY } else { 0.0 };
        };
        let (own, theirs) = (self.columns_here(key), self.columns_of(square));
        let most = own.iter().zip(&theirs).map(|pair| match pair {
            (Some((a, _)), Some((b, _))) => a.abs_diff(*b),
            (Some((_, depth)), None) | (None, Some((_, depth))) => depth.unsigned_abs(),
            (None, None) => 0,
        });
        metres(most.max().unwrap_or(0).min(i32::MAX as u32) as i32)
    }

    fn columns_here(&self, key: TileKey) -> Vec<Column> {
        if let Some(&slot) = self.by_key.get(&key) {
            return tile_columns(&save_tile(self.tile(slot)));
        }
        if let Some(tile) = self.coming.get(&key) {
            return tile_columns(tile);
        }
        match self.rests.get(&key) {
            Some(rest) => self.rest_columns(rest),
            None => vec![None; COLUMNS],
        }
    }

    fn columns_of(&self, square: &SavedSquare) -> Vec<Column> {
        match &square.kind {
            Kind::Dry | Kind::AsMade => vec![None; COLUMNS],
            Kind::Rest(rest) => self.rest_columns(rest),
            Kind::Tile(tile) => tile_columns(tile),
        }
    }

    fn rest_columns(&self, rest: &Rest) -> Vec<Column> {
        let level = self.body(rest.body).map_or(i32::MIN, |body| body.level);
        let floor = |column: usize| rest.floor(column % N + 1, column / N + 1);
        (0..COLUMNS)
            .map(|column| {
                floor(column)
                    .filter(|floor| *floor < level)
                    .map(|floor| (level, level - floor))
            })
            .collect()
    }
}

/// The highest fluid of each column.
fn tile_columns(tile: &SavedTile) -> Vec<Column> {
    let top = |column: usize| {
        let layers = tile.layers.iter().filter(|layer| layer.depth[column] > 0);
        layers
            .map(|layer| (layer.floor(column) + layer.depth[column], layer.depth[column]))
            .max()
    };
    (0..COLUMNS).map(top).collect()
}
