//! Bodies: fluid at rest, held as a shape and one amount.
//!
//! A pond nobody has touched is a level over some columns and the amount that
//! fills them to it. It has no tiles and costs nothing to step. Where
//! something disturbs it the world makes tiles, which take their part of the
//! amount with them; when they settle back at the level they return it.

use crate::contents::Contents;
use crate::fluid::FluidId;
use crate::kernel::{CELLS, Ints, N, at};
use crate::tile::TileKey;
use crate::units::{Amount, HEIGHT_LIMIT};

/// A body of a world.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BodyId(pub(crate) u32);

/// What a body is made from: fluid standing at `level` in every column of a
/// box, over whatever ground is there.
#[derive(Clone, Debug, PartialEq)]
pub struct BodySpec {
    pub fluid: FluidId,
    /// The box's corners on the ground, in metres.
    pub min: [f64; 2],
    pub max: [f64; 2],
    /// Below this height nothing is filled, so a cave under a lake stays dry.
    pub bottom: f64,
    pub level: f64,
    /// An endless body keeps its level whatever is taken or added.
    pub endless: bool,
}

/// The columns of a resting body in one tile's square.
pub(crate) struct Rest {
    pub body: BodyId,
    /// One bit a column, a row a word.
    wet: [u32; N],
    /// Floors, as steps above `lowest`. They only place the level: the amount
    /// is exact, and tiles read the real ground.
    floors: Box<[[u8; N]; N]>,
    pub lowest: i32,
    step: i32,
    /// The lowest ground beside the wet columns: a level above it would spill.
    pub brim: i32,
    /// Unlike that of any square before it.
    pub made: u64,
}

impl Rest {
    /// `floor` holds [`NOT_WET`] outside the body, in a sheet's layout.
    pub fn new(body: BodyId, floor: &Ints, brim: i32) -> Self {
        let own = || (1..=N).flat_map(|j| (1..=N).map(move |i| (i, j)));
        let wet_floors = || own().map(|(i, j)| floor[at(i, j)]).filter(|&f| f != NOT_WET);
        let lowest = wet_floors().min().unwrap_or(0);
        let highest = wet_floors().max().unwrap_or(0);
        let step = (highest - lowest) / 255 + 1;
        let mut wet = [0; N];
        let mut floors = Box::new([[0; N]; N]);
        for (i, j) in own() {
            let f = floor[at(i, j)];
            if f != NOT_WET {
                wet[j - 1] |= 1 << (i - 1);
                floors[j - 1][i - 1] = ((f - lowest + step / 2) / step).min(255) as u8;
            }
        }
        Self {
            body,
            wet,
            floors,
            lowest,
            step,
            brim,
            made: 0,
        }
    }

    /// The floor of column `(i, j)` (1 to `N`), when the body fills it.
    pub fn floor(&self, i: usize, j: usize) -> Option<i32> {
        (self.wet[j - 1] >> (i - 1) & 1 == 1).then(|| self.lowest + i32::from(self.floors[j - 1][i - 1]) * self.step)
    }

    /// How far a floor may be from the ground's.
    pub fn precision(&self) -> i32 {
        self.step
    }

    pub fn floors(&self) -> impl Iterator<Item = i32> + '_ {
        (1..=N).flat_map(move |j| (1..=N).filter_map(move |i| self.floor(i, j)))
    }
}

/// Marks a column that is not the body's in [`Rest::new`]'s floors.
pub(crate) const NOT_WET: i32 = i32::MAX;

/// A blank set of floors for [`Rest::new`].
pub(crate) fn no_floors() -> Box<Ints> {
    Box::new([NOT_WET; CELLS])
}

const BINS: usize = 512;

/// How many of a body's columns have their floor in each slice of height:
/// enough to turn an amount into a level in one walk.
struct Stage {
    base: i32,
    width: i32,
    count: Vec<u32>,
    sum: Vec<i64>,
}

impl Stage {
    fn new(lowest: i32, level: i32) -> Self {
        // Room above the level for the body to rise before the last slice
        // takes every higher floor.
        let span = (level - lowest).max(1).saturating_mul(2);
        Self {
            base: lowest,
            width: span / BINS as i32 + 1,
            count: vec![0; BINS],
            sum: vec![0; BINS],
        }
    }

    /// Whether the slices tell floors around these heights apart.
    fn suits(&self, lowest: i32, level: i32) -> bool {
        let top = i64::from(self.base) + i64::from(self.width) * BINS as i64;
        lowest >= self.base && i64::from(level) < top
    }

    fn slice(&self, floor: i32) -> usize {
        ((floor.saturating_sub(self.base)).max(0) / self.width).min(BINS as i32 - 1) as usize
    }

    fn add(&mut self, floor: i32) {
        let slice = self.slice(floor);
        self.count[slice] += 1;
        self.sum[slice] += i64::from(floor);
    }

    fn remove(&mut self, floor: i32) {
        let slice = self.slice(floor);
        self.count[slice] -= 1;
        self.sum[slice] -= i64::from(floor);
    }

    fn columns(&self) -> u64 {
        self.count.iter().map(|&c| u64::from(c)).sum()
    }

    /// The level at which the columns hold `depth` units in all. A slice
    /// fills as if its columns had their mean floor.
    fn level(&self, depth: i64) -> i32 {
        let (mut columns, mut floors) = (0i64, 0i64);
        let mut level = i64::from(self.base);
        for slice in 0..BINS {
            if self.count[slice] == 0 {
                continue;
            }
            let mean = self.sum[slice].div_euclid(i64::from(self.count[slice]));
            if columns > 0 {
                level = (depth + floors).div_euclid(columns);
                if level <= mean {
                    return level.clamp(-i64::from(HEIGHT_LIMIT), i64::from(HEIGHT_LIMIT)) as i32;
                }
            }
            columns += i64::from(self.count[slice]);
            floors += self.sum[slice];
            level = mean;
        }
        if columns > 0 {
            level = (depth + floors).div_euclid(columns);
        }
        level.clamp(-i64::from(HEIGHT_LIMIT), i64::from(HEIGHT_LIMIT)) as i32
    }
}

pub(crate) struct Body {
    pub spec: BodySpec,
    /// What the resting columns hold. For an endless body, what it was given
    /// less what it gave: it may be below zero.
    pub contents: Contents,
    pub level: i32,
    stage: Stage,
    /// The amount `level` was found for. `None` when the columns changed.
    settled: Option<Amount>,
    /// The squares at rest.
    pub squares: Vec<TileKey>,
    /// Made by the world from fluid that settled, not by [`World::add_body`]:
    /// it goes when its last square does.
    ///
    /// [`World::add_body`]: crate::World::add_body
    pub found: bool,
    /// Squares whose ground was not known when the body was made.
    pub waiting: Vec<TileKey>,
    /// The level when its neighbours were last checked for waking.
    pub checked: i32,
}

impl Body {
    pub fn new(spec: BodySpec, level: i32, lowest: i32) -> Self {
        Self {
            spec,
            contents: Contents::default(),
            level,
            settled: None,
            stage: Stage::new(lowest, level),
            squares: Vec::new(),
            found: false,
            waiting: Vec::new(),
            checked: level,
        }
    }

    /// Whether the body can find its level with these floors added.
    /// If not, [`Self::measure`] it again first.
    pub fn suits(&self, rest: &Rest, level: i32) -> bool {
        self.stage.suits(rest.lowest, level)
    }

    /// Starts its measure of the ground over, for all its squares.
    pub fn measure<'a>(&mut self, rests: impl Iterator<Item = &'a Rest> + Clone, lowest: i32, level: i32) {
        let lowest = rests
            .clone()
            .map(|rest| rest.lowest)
            .min()
            .unwrap_or(lowest)
            .min(lowest);
        // Room to deepen, so that a lake that grows is not measured each time.
        self.stage = Stage::new(lowest - (level - lowest).max(1) / 4, level);
        rests.flat_map(Rest::floors).for_each(|floor| self.stage.add(floor));
        self.settled = None;
    }

    /// Adds a square's columns. Their fluid is added to `contents` apart.
    pub fn cover(&mut self, key: TileKey, rest: &Rest) {
        for floor in rest.floors() {
            self.stage.add(floor);
        }
        self.settled = None;
        self.squares.push(key);
    }

    pub fn uncover(&mut self, key: TileKey, rest: &Rest) {
        for floor in rest.floors() {
            self.stage.remove(floor);
        }
        self.settled = None;
        self.squares.retain(|square| *square != key);
    }

    /// The columns at rest.
    pub fn columns(&self) -> u64 {
        self.stage.columns()
    }

    /// Finds the level again after the amount or the columns changed.
    pub fn settle(&mut self, amount_per_depth: i64) {
        let total = self.contents.total();
        if !self.spec.endless && !self.squares.is_empty() && self.settled != Some(total) {
            self.level = self.stage.level(total.0 / amount_per_depth);
            self.settled = Some(total);
        }
    }

    /// Takes the level the body was made with as the one its amount stands at,
    /// while nothing has moved it.
    pub fn keep_level(&mut self) {
        if self.level == self.checked {
            self.settled = Some(self.contents.total());
        }
    }

    /// Whether a change of `amount` moves the level by less than `limit`.
    pub fn hardly_moved_by(&self, amount: Amount, amount_per_depth: i64, limit: i32) -> bool {
        let units = self.columns() as i64 * amount_per_depth * i64::from(limit);
        self.spec.endless || amount.0.abs() <= units
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stage_finds_the_level_that_holds_an_amount() {
        let floors: Vec<i32> = (0..1000).map(|i| (i * 7919) % 5000).collect();
        let mut stage = Stage::new(0, 4000);
        floors.iter().for_each(|&f| stage.add(f));
        for level in [500, 2500, 4999, 9000] {
            let depth: i64 = floors.iter().map(|&f| i64::from((level - f).max(0))).sum();
            let found = stage.level(depth);
            assert!((found - level).abs() <= stage.width, "{found} for {level}");
        }
        assert_eq!(stage.columns(), 1000);
    }

    #[test]
    fn a_square_keeps_its_floors_to_its_precision() {
        let mut floor = no_floors();
        for i in 1..=N {
            floor[at(i, 3)] = i as i32 * 10_000 - 77;
        }
        let rest = Rest::new(BodyId(0), &floor, 0);
        assert_eq!(rest.floors().count(), N);
        for i in 1..=N {
            assert!((rest.floor(i, 3).unwrap() - floor[at(i, 3)]).abs() <= rest.precision());
            assert_eq!(rest.floor(i, 4), None);
        }
    }
}
