//! The air as whoever draws it wants it: what it looks like at points half a
//! metre apart, even from one to the next, and never through a wall.

use std::array::from_fn;
use std::collections::HashMap;

use super::shape::{self, CELLS, Pocket, Way};
use super::{Air, BrickKey, beyond};
use crate::fluid::FluidId;
use crate::grid::Spot;
use crate::units::AMOUNT_PER_M3;

/// Points along a side of a brick, each in the middle of its half metre.
pub const POINTS: usize = 2 * CELLS;

/// How the flame of a fire goes on in the cubic metre it burns in, and in
/// those over it.
const FLAME: [f32; 3] = [1.0, 0.5, 0.15];

/// `V` numbers of what there is in every open part of a brick, whatever they
/// mean.
#[derive(Clone, Debug, PartialEq)]
pub struct AirValues<const V: usize>(Vec<[f32; V]>);

impl Air {
    /// What each gas there is adds up to in the open parts of a brick, by how
    /// much of the air it is, and what the way the air `moves` adds, in metres
    /// a second.
    pub fn values<const V: usize>(
        &self,
        key: BrickKey,
        of: impl Fn(FluidId) -> [f32; V],
        moves: impl Fn([f32; 3]) -> [f32; V],
    ) -> Option<AirValues<V>> {
        let brick = self.bricks.get(&key)?;
        let mut values: Vec<[f32; V]> = brick.speed.iter().map(|speed| moves(*speed)).collect();
        for (fluid, units) in &brick.gases {
            let own = of(*fluid);
            for ((value, units), pocket) in values.iter_mut().zip(units).zip(&brick.shape.pockets) {
                let part = (*units as f64 / AMOUNT_PER_M3) as f32 / pocket.volume();
                add(value, &own, part);
            }
        }
        Some(AirValues(values))
    }

    /// Where the flame of a fire at a point is, and how strong it is there: 1
    /// where the fire is.
    pub fn flame(&self, fire: Spot) -> impl Iterator<Item = (BrickKey, usize, f32)> {
        let place = self.place(fire);
        let mut at = place.and_then(|(key, cell, bit)| Some((key, self.bricks.get(&key)?.shape.pocket_at(cell, bit)?)));
        FLAME.into_iter().map_while(move |strength| {
            let (key, pocket) = at?;
            at = self.over(key, pocket);
            Some((key, pocket, strength))
        })
    }

    /// The open part over one, if it is open to it.
    fn over(&self, key: BrickKey, pocket: usize) -> Option<(BrickKey, usize)> {
        let shape = &self.bricks[&key].shape;
        let Pocket { cell, bits } = shape.pockets[pocket];
        let face = Way::Up.face(bits);
        let (key, shape, cell) = match Way::Up.from(cell.into()) {
            Some(cell) => (key, shape, cell),
            None => {
                let key = beyond(&self.grid, key, Way::Up);
                (key, &self.bricks.get(&key)?.shape, usize::from(cell) % (CELLS * CELLS))
            }
        };
        let shared = |other: &usize| (face & Way::Down.face(shape.pockets[*other].bits)).count_ones();
        let widest = shape.of_cell(cell).max_by_key(shared)?;
        (shared(&widest) > 0).then_some((key, widest))
    }

    /// The bricks beside one, whether there is gas in them or not.
    pub fn beside(&self, key: BrickKey) -> [BrickKey; 6] {
        Way::ALL.map(|way| beyond(&self.grid, key, way))
    }

    /// The values at a brick's points, x fastest, then y. Half way from the
    /// middle of a cubic metre to the next one's they are half way to what it
    /// has, as far as the two are open to each other.
    pub fn points<const V: usize>(
        &self,
        key: BrickKey,
        values: &HashMap<BrickKey, AirValues<V>>,
    ) -> Option<Vec<[f32; V]>> {
        let shape = &self.bricks.get(&key)?.shape;
        let own = &values.get(&key)?.0;
        // What is beyond each side of each part, for each bit of the side.
        let mut beside: Vec<[([f32; V], u32); 6]> = vec![[([0.0; V], 0); 6]; own.len()];
        let mut meets = |pocket: usize, way: Way, value: &[f32; V], shared: u16| {
            let (sum, bits) = &mut beside[pocket][way.index()];
            add(sum, value, shared.count_ones() as f32);
            *bits += shared.count_ones();
        };
        for (index, pocket) in shape.pockets.iter().enumerate() {
            for way in Way::ALL {
                let Some(cell) = way.from(pocket.cell.into()) else {
                    continue;
                };
                let face = way.face(pocket.bits);
                for other in shape.of_cell(cell) {
                    let shared = face & way.across().face(shape.pockets[other].bits);
                    meets(index, way, &own[other], shared);
                }
            }
        }
        for way in Way::ALL {
            let next = beyond(&self.grid, key, way);
            let (Some(there), Some(theirs)) = (self.bricks.get(&next), values.get(&next)) else {
                continue;
            };
            shape::meeting(&self.grid, key, way, shape, &there.shape, |a, b, shared| {
                meets(a, way, &theirs.0[b], shared);
            });
        }
        let mut points: Vec<[f32; V]> = vec![[0.0; V]; POINTS.pow(3)];
        let mut shut: Vec<u16> = Vec::new();
        for cell in 0..CELLS.pow(3) {
            // A quarter of what each open part of it is, then of what is
            // beyond each side: where that is shut it is as it is here.
            let pockets = shape.of_cell(cell);
            let parts = pockets.clone().map(|pocket| {
                let own = &own[pocket];
                let sides = beside[pocket].each_ref().map(|(sum, bits)| -> [f32; V] {
                    let rest = (16 - bits.min(&16)) as f32;
                    from_fn(|k| (own[k] * rest + sum[k]) / 64.0)
                });
                (shape.pockets[pocket].bits, own, sides)
            });
            let parts: Vec<_> = parts.collect();
            for index in 0..8 {
                let half = [index & 1, index >> 1 & 1, index >> 2];
                let at = [cell % CELLS, cell / CELLS % CELLS, cell / CELLS / CELLS];
                let [x, y, z] = [0, 1, 2].map(|k| 2 * at[k] + half[k]);
                let place = (z * POINTS + y) * POINTS + x;
                // The largest open part of its half metre.
                let bits = eighth(half);
                let open = parts.iter().map(|part| ((part.0 & bits).count_ones(), part));
                let largest = open.filter(|(bits, _)| *bits > 0).max_by_key(|(bits, _)| *bits);
                let Some((_, (_, own, sides))) = largest else {
                    shut.push(place as u16);
                    continue;
                };
                let [x, y, z] = [0, 1, 2].map(|axis| &sides[2 * axis + half[axis]]);
                points[place] = from_fn(|k| 0.25 * own[k] + x[k] + y[k] + z[k]);
            }
        }
        // What is drawn between a point in the open and one in a wall is as in
        // the open: smoke is no thinner at a wall.
        shut.sort_unstable();
        let is_shut = |index: usize| shut.binary_search(&(index as u16)).is_ok();
        let around = |index: usize| {
            let steps = [1, POINTS, POINTS * POINTS];
            let beside = steps.into_iter().flat_map(|step| {
                let place = index / step % POINTS;
                let before = (place > 0).then(|| index - step);
                let after = (place + 1 < POINTS).then_some(index + step);
                before.into_iter().chain(after)
            });
            let (mut all, mut count) = ([0.0; V], 0u8);
            for index in beside.filter(|index| !is_shut(*index)) {
                add(&mut all, &points[index], 1.0);
                count += 1;
            }
            all.map(|sum| sum / f32::from(count.max(1)))
        };
        let filled: Vec<[f32; V]> = shut.iter().map(|index| around((*index).into())).collect();
        for (index, value) in shut.iter().zip(filled) {
            points[usize::from(*index)] = value;
        }
        Some(points)
    }
}

impl<const V: usize> AirValues<V> {
    /// Adds a part of `value` to those of one open part.
    pub(crate) fn add(&mut self, pocket: usize, value: &[f32; V], part: f32) {
        add(&mut self.0[pocket], value, part);
    }
}

fn add<const V: usize>(sum: &mut [f32; V], value: &[f32; V], part: f32) {
    sum.iter_mut().zip(value).for_each(|(sum, value)| *sum += value * part);
}

/// The bits of a cell in one of its eight halves along each axis.
fn eighth([x, y, z]: [usize; 3]) -> u64 {
    let square = 0b0011_0011u64 << (2 * x + 8 * y);
    (square | square << 16) << (32 * z)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_eighths_of_a_cell_are_all_of_it() {
        let all = (0..8).map(|index| eighth([index & 1, index >> 1 & 1, index >> 2]));
        assert!(all.clone().all(|bits| bits.count_ones() == 8));
        assert_eq!(all.fold(0, |all, bits| all | bits), u64::MAX);
        assert_eq!(eighth([1, 0, 0]) & 0b1111, 0b1100);
    }
}
