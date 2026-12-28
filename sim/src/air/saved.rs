//! A brick of air as it is kept, and as other machines are told of it: its
//! gases to the last unit, how warm it is, and what burns in it. Not how the
//! air moves: that finds itself again in a second or two.

use std::collections::BTreeMap;

use super::shape::{Pocket, Shape};
use super::{Air, Brick, BrickKey};
use crate::contents::Contents;
use crate::fluid::FluidId;
use crate::saved::{Reader, Writer};
use crate::terrain::Terrain;
use crate::tile::TileKey;
use crate::units::Amount;
use crate::world::{Fire, FirePlace};

/// Steps of a kept warmth in a kelvin.
const WARMTH_STEPS: f32 = 4.0;
/// Cells of a brick.
const CELLS: usize = 512;
/// The most parts one mixture is read with.
const MOST_GASES: usize = 64;

/// What is in a brick of air.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedBrick {
    gases: Vec<FluidId>,
    /// The parts of cells with something in them, by their cells.
    pockets: Vec<SavedPocket>,
    pub(crate) fires: Vec<(FirePlace, Fire)>,
}

#[derive(Clone, Debug, PartialEq)]
struct SavedPocket {
    cell: u16,
    /// Which part of the cell it was: the ground may be read again before
    /// its gas is.
    bits: u64,
    /// In [`WARMTH_STEPS`].
    warmth: i32,
    /// Units, in the order of `gases`.
    units: Vec<i64>,
}

impl SavedBrick {
    pub fn is_empty(&self) -> bool {
        self.pockets.is_empty() && self.fires.is_empty()
    }

    /// How far it is from another: the most any gas of a cell differs, in
    /// cubic metres. A fire that only one has is a whole one.
    pub fn off(&self, other: &Self) -> f64 {
        if self.fires.len() != other.fires.len() {
            return 1.0;
        }
        let mut cells: BTreeMap<(u16, FluidId), i64> = BTreeMap::new();
        for (brick, sign) in [(self, 1), (other, -1)] {
            for pocket in &brick.pockets {
                for (gas, units) in brick.gases.iter().zip(&pocket.units) {
                    *cells.entry((pocket.cell, *gas)).or_default() += sign * units;
                }
            }
        }
        cells
            .into_values()
            .map(|units| Amount(units.abs()).m3())
            .fold(0.0, f64::max)
    }

    pub fn contents(&self) -> Contents {
        let mut all = Contents::default();
        for pocket in &self.pockets {
            for (gas, units) in self.gases.iter().zip(&pocket.units) {
                all.add(*gas, Amount(*units));
            }
        }
        all
    }

    /// See [`crate::SavedSquare::rename`].
    pub fn rename(&mut self, name: impl Fn(FluidId) -> FluidId) {
        for (_, fire) in &mut self.fires {
            fire.fuel = name(fire.fuel);
        }
        self.keep(|gas| Some(name(gas)));
    }

    /// Calls each gas by another name, and drops what has none.
    pub(crate) fn keep(&mut self, name: impl Fn(FluidId) -> Option<FluidId>) {
        let names: Vec<Option<FluidId>> = self.gases.iter().map(|gas| name(*gas)).collect();
        let mut gases: Vec<FluidId> = names.iter().flatten().copied().collect();
        gases.sort_unstable();
        gases.dedup();
        for pocket in &mut self.pockets {
            let mut units = vec![0; gases.len()];
            for (name, old) in names.iter().zip(&pocket.units) {
                if let Some(at) = name.and_then(|name| gases.iter().position(|gas| *gas == name)) {
                    units[at] += old;
                }
            }
            pocket.units = units;
        }
        self.gases = gases;
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        let mut out = Writer(out);
        out.count(self.gases.len());
        self.gases.iter().for_each(|gas| out.count(usize::from(gas.0)));
        out.count(self.pockets.len());
        let mut cell = 0;
        // What is in a cell is near what is in the one before.
        let mut last = vec![0i64; self.gases.len() + 1];
        for pocket in &self.pockets {
            let is_whole = pocket.bits == u64::MAX;
            let step = usize::from(pocket.cell - cell);
            out.count(step << 1 | usize::from(!is_whole));
            cell = pocket.cell;
            if !is_whole {
                out.0.extend(pocket.bits.to_le_bytes());
            }
            for (last, now) in last.iter_mut().zip(
                [i64::from(pocket.warmth)]
                    .into_iter()
                    .chain(pocket.units.iter().copied()),
            ) {
                out.number(now - *last);
                *last = now;
            }
        }
        out.count(self.fires.len());
        for (place, fire) in &self.fires {
            place.at.iter().for_each(|at| out.number(i64::from(*at)));
            out.count(usize::from(fire.fuel.0));
            out.0.extend(fire.height.to_le_bytes());
            out.byte((fire.strength * 255.0).round() as u8);
        }
    }

    /// Reads a brick of `key` and leaves what follows it in `bytes`. None when
    /// they are not one.
    pub fn read(key: BrickKey, bytes: &mut &[u8]) -> Option<Self> {
        let mut from = Reader(bytes);
        let gases: Vec<FluidId> = (0..from.count(MOST_GASES)?)
            .map(|_| from.fluid())
            .collect::<Option<_>>()?;
        let count = from.count(CELLS * 32)?;
        let mut cell = 0usize;
        let mut last = vec![0i64; gases.len() + 1];
        let mut pockets = Vec::new();
        for _ in 0..count {
            let head = from.count(CELLS * 2)?;
            cell += head >> 1;
            let bits = if head & 1 == 1 {
                u64::from_le_bytes(from.bytes()?)
            } else {
                u64::MAX
            };
            if cell >= CELLS || bits == 0 {
                return None;
            }
            for last in &mut last {
                *last = last.checked_add(from.number()?)?;
            }
            let (warmth, units) = last.split_first()?;
            // A cell pressed full a thousand times over is no gas of ours.
            if units.iter().any(|units| !(0..1 << 31).contains(units)) || warmth.abs() > 40_000 {
                return None;
            }
            pockets.push(SavedPocket {
                cell: cell as u16,
                bits,
                warmth: *warmth as i32,
                units: units.to_vec(),
            });
        }
        let mut fires = Vec::new();
        for _ in 0..from.count(CELLS)? {
            let mut index = || i32::try_from(from.number()?).ok();
            let at = [index()?, index()?, index()?];
            let fuel = from.fluid()?;
            let height = f64::from_le_bytes(from.bytes()?);
            let strength = f32::from(from.byte()?) / 255.0;
            let place = FirePlace {
                land: key.square.land,
                at,
            };
            if !height.is_finite() || place.brick() != key {
                return None;
            }
            fires.push((place, Fire::kept(fuel, height, strength)));
        }
        Some(Self { gases, pockets, fires })
    }
}

impl BrickKey {
    pub fn write(self, out: &mut Vec<u8>) {
        self.square.write(out);
        out.extend(self.floor.to_le_bytes());
    }

    /// Reads a key and leaves what follows it in `bytes`.
    pub fn read(bytes: &mut &[u8]) -> Option<Self> {
        let square = TileKey::read(bytes)?;
        let (floor, rest) = bytes.split_first_chunk()?;
        *bytes = rest;
        Some(Self {
            square,
            floor: i32::from_le_bytes(*floor),
        })
    }
}

impl Air {
    /// The bricks with gas in them, or about to have it once their ground is
    /// known, each with a number that is another whenever it changed.
    pub fn changed(&self) -> impl Iterator<Item = (BrickKey, u64)> + '_ {
        let bricks = self.bricks.iter().map(|(key, brick)| (*key, brick.revision));
        bricks.chain(self.coming.keys().map(|key| (*key, u64::MAX)))
    }

    pub fn is_awake(&self, key: BrickKey) -> bool {
        self.bricks.get(&key).is_some_and(|brick| brick.awake)
    }

    pub fn saved(&self, key: BrickKey) -> SavedBrick {
        let Some(brick) = self.bricks.get(&key) else {
            return self.coming.get(&key).cloned().unwrap_or_default();
        };
        let mut saved = SavedBrick {
            gases: brick.gases.iter().map(|(fluid, _)| *fluid).collect(),
            ..SavedBrick::default()
        };
        for (index, pocket) in brick.shape.pockets.iter().enumerate() {
            let units: Vec<i64> = brick.gases.iter().map(|(_, units)| units[index]).collect();
            let warmth = (brick.warmth[index] * WARMTH_STEPS).round() as i32;
            if warmth != 0 || units.iter().any(|units| *units != 0) {
                saved.pockets.push(SavedPocket {
                    cell: pocket.cell,
                    bits: pocket.bits,
                    warmth,
                    units,
                });
            }
        }
        saved
    }

    /// Makes a brick hold what was kept of one, and returns what it held.
    /// Where the ground is not known yet it waits for it.
    pub fn put(&mut self, key: BrickKey, saved: SavedBrick, terrain: &dyn Terrain) -> Contents {
        let mut old = Contents::default();
        if let Some(coming) = self.coming.remove(&key) {
            old.add_all(&coming.contents());
        }
        self.revision += 1;
        if saved.pockets.is_empty() {
            if let Some(brick) = self.bricks.remove(&key) {
                super::each_gas(&brick, |fluid, amount| old.add(fluid, amount));
                self.changed = true;
            }
            return old;
        }
        if !self.bricks.contains_key(&key) {
            let shell = self.shells.remove(&key).flatten();
            let Some(shape) = shell.or_else(|| Shape::read(terrain, key, &self.doors)) else {
                self.coming.insert(key, saved);
                return old;
            };
            self.bricks.insert(key, Brick::new(shape));
            self.changed = true;
        }
        let brick = self.bricks.get_mut(&key).expect("there or just made");
        super::each_gas(brick, |fluid, amount| old.add(fluid, amount));
        brick.gases.clear();
        brick.warmth.fill(0.0);
        brick.revision = self.revision;
        for pocket in &saved.pockets {
            let kept = Pocket {
                cell: pocket.cell,
                bits: pocket.bits,
            };
            let gases = saved.gases.iter().copied().zip(pocket.units.iter().copied());
            let warmth = pocket.warmth as f32 / WARMTH_STEPS;
            brick.pour(kept, warmth, gases, &mut self.buried);
        }
        self.wake(&key);
        old
    }

    /// Puts what waited for its ground where that is known now.
    pub fn come_back(&mut self, meets: impl Fn(TileKey) -> bool, terrain: &dyn Terrain) {
        let keys: Vec<BrickKey> = self.coming.keys().filter(|key| meets(key.square)).copied().collect();
        for key in keys {
            if let Some(saved) = self.coming.remove(&key) {
                self.put(key, saved, terrain);
            }
        }
    }
}
