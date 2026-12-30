//! Solids in the fluid: a boat, a crate, a boulder that rolled in.
//!
//! A solid takes the place of fluid. In the columns it covers it adds its
//! depth to the surface, so the fluid there runs out from under it and stands
//! higher elsewhere, by exactly its volume, and comes back when it leaves.
//! One that moves pushes a wave ahead of it and leaves a trough behind it.
//! No fluid is made or lost: solids are not in the accounts.
//!
//! How deep a solid stands is measured from the fluid around it, never from
//! the columns it covers: their surface is what its depth changes.

use std::collections::HashMap;

use super::World;
use crate::fluid::FluidId;
use crate::grid::Cell;
use crate::kernel::{CELLS, Ints, at};
use crate::terrain::Terrain;
use crate::tile::{Edge, Sheet, TileKey};
use crate::units::depth;

/// A solid, by the columns it covers. It is measured as one, against the mean
/// level of the fluid around it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hull {
    pub columns: Vec<HullColumn>,
}

/// What of a solid is over one column of ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HullColumn {
    /// One past its face's sides is the column of the next face there.
    pub cell: Cell,
    /// Metres.
    pub bottom: f64,
    pub top: f64,
    /// The part of the column's area it covers, from 0 to 1.
    pub share: f32,
}

impl World {
    /// Says what solids are in the fluid, in place of those of the last call.
    /// The steps after it move the fluid out of their way.
    ///
    /// Costs what the solids cover. Fluid at rest wakes only where one came,
    /// went or moved by more than [`super::Settings::wake`].
    pub fn displace(&mut self, hulls: &[Hull], terrain: &dyn Terrain) {
        if hulls.is_empty() && self.displaced.is_empty() {
            return;
        }
        let mut stands: Vec<(Cell, i32, i32)> = Vec::new();
        for hull in hulls {
            self.look_under(hull, terrain);
            self.measure(hull, &mut stands);
        }
        let mut sunk: HashMap<(u32, usize), Box<Ints>> = HashMap::new();
        for (cell, bottom, deep) in stands {
            let (key, [i, j]) = TileKey::holding(cell);
            if self.rests.get(&key).is_some_and(|rest| rest.floor(i, j).is_some()) && deep > self.limits.disturb {
                self.enter(key, FluidId(0), terrain);
            }
            let Some(&slot) = self.by_key.get(&key) else { continue };
            if let Some(sheet) = self.sheet_at(slot, at(i, j), bottom) {
                sunk.entry((slot, sheet)).or_insert_with(|| Box::new([0; CELLS]))[at(i, j)] += deep;
            }
        }
        for key in std::mem::take(&mut self.displaced) {
            let Some(&slot) = self.by_key.get(&key) else { continue };
            for sheet in 0..self.tile(slot).sheets.len() {
                if !sunk.contains_key(&(slot, sheet)) {
                    self.sink(slot, sheet, None);
                }
            }
        }
        for ((slot, sheet), depths) in sunk {
            self.sink(slot, sheet, Some(depths));
            let key = self.tile(slot).key;
            if !self.displaced.contains(&key) {
                self.displaced.push(key);
            }
        }
    }

    /// The columns of `hull` that are in fluid, each with the height of the
    /// solid's bottom there and how deep it stands.
    fn measure(&self, hull: &Hull, stands: &mut Vec<(Cell, i32, i32)>) {
        let column = |cell: Cell| self.grid.column(cell);
        let covered: HashMap<Cell, i32> = hull
            .columns
            .iter()
            .filter_map(|own| Some((column(own.cell)?, depth(own.bottom))))
            .collect();
        let (mut sum, mut count) = (0i64, 0i64);
        for (&cell, &bottom) in &covered {
            for edge in Edge::ALL {
                let [x, y] = edge.step();
                let beside = Cell {
                    x: cell.x + x,
                    y: cell.y + y,
                    ..cell
                };
                let Some(beside) = column(beside).filter(|beside| !covered.contains_key(beside)) else {
                    continue;
                };
                if let Some(level) = self.level_at(beside, bottom) {
                    sum += i64::from(level);
                    count += 1;
                }
            }
        }
        if count == 0 {
            return;
        }
        let level = (sum / count) as i32;
        for column in &hull.columns {
            let (bottom, top) = (depth(column.bottom), depth(column.top));
            let Some(cell) = self.grid.column(column.cell) else {
                continue;
            };
            let Some(floor) = self.floor_at(cell, bottom) else {
                continue;
            };
            let deep = level.min(top).saturating_sub(bottom.max(floor)).max(0);
            let deep = (deep as f32 * column.share.clamp(0.0, 1.0)) as i32;
            if deep > 0 {
                stands.push((cell, bottom, deep));
            }
        }
    }

    /// Where the fluid of a column stands, or `None` where it is dry.
    fn level_at(&self, cell: Cell, z: i32) -> Option<i32> {
        let (key, [i, j]) = TileKey::holding(cell);
        if let Some(rest) = self.rests.get(&key) {
            let floor = rest.floor(i, j)?;
            if rest.as_made && self.is_dry_at(key, [i, j], z) {
                return None;
            }
            return Some(self.body(rest.body)?.level).filter(|&level| level > floor);
        }
        let slot = *self.by_key.get(&key)?;
        let sheet = &self.tile(slot).sheets[self.sheet_at(slot, at(i, j), z)?];
        (sheet.depth[at(i, j)] > 0).then(|| sheet.top(at(i, j)))
    }

    /// The ground of a column fluid is known in.
    fn floor_at(&self, cell: Cell, z: i32) -> Option<i32> {
        let (key, [i, j]) = TileKey::holding(cell);
        if let Some(rest) = self.rests.get(&key) {
            return rest.floor(i, j);
        }
        let slot = *self.by_key.get(&key)?;
        let sheet = &self.tile(slot).sheets[self.sheet_at(slot, at(i, j), z)?];
        Some(sheet.floor[at(i, j)])
    }

    /// Gives a sheet its solids, and wakes its tile if they moved. Water falls
    /// into the hole one leaves behind: white after a fast one, and hardly for
    /// one that drifts, whose hole fills as it goes.
    fn sink(&mut self, slot: u32, sheet: usize, depths: Option<Box<Ints>>) {
        let wake = self.limits.wake as u32;
        let tile = self.tile_mut(slot);
        let own: &mut Sheet = &mut tile.sheets[sheet];
        let left = |cell: usize| own.sunk(cell) - depths.as_ref().map_or(0, |depths| depths[cell]);
        let left: [i32; CELLS] = std::array::from_fn(left);
        let moved = left.iter().any(|left| left.unsigned_abs() > wake);
        if moved || tile.awake || depths.is_none() {
            tile.sheets[sheet].sunk = depths;
        }
        if moved {
            self.wake(slot);
            let landed = &mut self.tile_mut(slot).sheets[sheet].flow_mut().landed;
            for (landed, left) in landed.iter_mut().zip(left) {
                let hole = left.max(0) as f32;
                *landed += 0.5 * hole * hole;
            }
        }
    }
}
