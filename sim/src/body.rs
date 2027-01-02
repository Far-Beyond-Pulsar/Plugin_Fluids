//! Bodies: fluid at rest, held as a shape and one amount.
//!
//! A pond nobody has touched is a level over some columns and the amount that
//! fills them to it. It has no tiles and costs nothing to step. Where
//! something disturbs it the world makes tiles, which take their part of the
//! amount with them; when they settle back at the level they return it.

use crate::area::Area;
use crate::contents::Contents;
use crate::fluid::FluidId;
use crate::kernel::{CELLS, Ints, N, at};
use crate::saved::{Reader, SavedBody, Standing, Writer};
use crate::tile::TileKey;
use crate::units::{Amount, HEIGHT_LIMIT};

/// A body of a world.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BodyId(pub u32);

/// What a body is made from: fluid standing at `level` in every column of an
/// area, over whatever ground is there.
#[derive(Clone, Debug, PartialEq)]
pub struct BodySpec {
    pub fluid: FluidId,
    pub area: Area,
    /// Below this height nothing is filled, so a cave under a lake stays dry.
    pub bottom: f64,
    pub level: f64,
    pub supply: Supply,
}

/// How much fluid stands behind a body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Supply {
    /// What is in it: its level goes with that.
    #[default]
    Own,
    /// It keeps its level whatever is taken or added.
    Endless,
    /// Endless, and too large to look at: a square of it is part of the world
    /// from when something comes to it until all is as it was.
    Sea,
}

impl BodySpec {
    pub fn is_endless(&self) -> bool {
        self.supply != Supply::Own
    }

    pub(crate) fn is_sea(&self) -> bool {
        self.supply == Supply::Sea
    }
}

/// The columns of a resting body in one tile's square.
#[derive(Clone, Debug, PartialEq)]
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
    /// It is as its body was made, so the body and the ground say all of it.
    pub as_made: bool,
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
            as_made: false,
        }
    }

    pub fn write(&self, out: &mut Writer) {
        out.count(self.body.0 as usize);
        self.wet.iter().for_each(|&row| out.word(row));
        for number in [self.lowest, self.step, self.brim] {
            out.number(i64::from(number));
        }
        for (j, i) in self.columns() {
            out.byte(self.floors[j][i]);
        }
    }

    pub fn read(from: &mut Reader) -> Option<Self> {
        let body = BodyId(from.count(u32::MAX as usize)? as u32);
        let mut wet = [0; N];
        for row in &mut wet {
            *row = from.word()?;
        }
        let mut number = || i32::try_from(from.number()?).ok();
        let mut rest = Self {
            body,
            wet,
            floors: Box::new([[0; N]; N]),
            lowest: number()?,
            step: number()?,
            brim: number()?,
            made: 0,
            as_made: false,
        };
        // Every floor it can name is a height.
        let highest = i64::from(rest.lowest) + 255 * i64::from(rest.step);
        if rest.step < 1 || rest.lowest < -HEIGHT_LIMIT || highest > i64::from(HEIGHT_LIMIT) + 255 {
            return None;
        }
        #[expect(
            clippy::needless_collect,
            reason = "the loop writes to what the columns are read from"
        )]
        for (j, i) in rest.columns().collect::<Vec<_>>() {
            rest.floors[j][i] = from.byte()?;
        }
        Some(rest)
    }

    /// Notes that it is as its body was made.
    pub fn made_so(self) -> Self {
        Self { as_made: true, ..self }
    }

    /// The row and the place in it of each wet column, from 0.
    fn columns(&self) -> impl Iterator<Item = (usize, usize)> + use<> {
        let wet = self.wet;
        (0..N).flat_map(move |j| (0..N).filter_map(move |i| (wet[j] >> i & 1 == 1).then_some((j, i))))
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
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stage {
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
        // Under a body that comes back the ground may have changed: then it is
        // measured again once all of it is known (`Body::all_back`).
        self.count[slice] = self.count[slice].saturating_sub(1);
        self.sum[slice] -= i64::from(floor);
    }

    /// The same columns in slices that suit other heights.
    fn regrown(&self, lowest: i32, level: i32) -> Self {
        let mut new = Self::new(lowest.min(self.base), level);
        for (&count, &sum) in self.count.iter().zip(&self.sum).filter(|(count, _)| **count > 0) {
            let slice = new.slice(sum.div_euclid(i64::from(count)) as i32);
            new.count[slice] += count;
            new.sum[slice] += sum;
        }
        new
    }

    pub fn write(&self, out: &mut Writer) {
        out.number(i64::from(self.base));
        out.number(i64::from(self.width));
        let used = || (0..BINS).filter(|&slice| self.count[slice] > 0);
        out.count(used().count());
        let mut before = 0;
        for slice in used() {
            out.count(slice - before);
            out.count(self.count[slice] as usize);
            out.number(self.sum[slice]);
            before = slice;
        }
    }

    pub fn read(from: &mut Reader) -> Option<Self> {
        let mut number = || i32::try_from(from.number()?).ok();
        let (base, width) = (number()?, number()?);
        if base.abs() > HEIGHT_LIMIT || width < 1 {
            return None;
        }
        let mut stage = Self {
            base,
            width,
            count: vec![0; BINS],
            sum: vec![0; BINS],
        };
        let mut slice = 0;
        for _ in 0..from.count(BINS)? {
            slice += from.count(BINS)?;
            *stage.count.get_mut(slice)? = from.count(u32::MAX as usize)? as u32;
            let sum = from.number()?;
            if sum.abs() > i64::from(stage.count[slice]) * i64::from(HEIGHT_LIMIT) {
                return None;
            }
            stage.sum[slice] = sum;
        }
        Some(stage)
    }

    fn columns(&self) -> u64 {
        self.count.iter().map(|&c| u64::from(c)).sum()
    }

    /// The columns whose floor is under a level.
    fn under(&self, level: i32) -> i64 {
        let slices = self.count.iter().zip(&self.sum).filter(|(count, _)| **count > 0);
        let wet = slices.filter(|&(&count, &sum)| i64::from(level) > sum.div_euclid(i64::from(count)));
        wet.map(|(&count, _)| i64::from(count)).sum()
    }

    /// The depth units the columns hold below a level: [`Self::level`] the
    /// other way round.
    fn below(&self, level: i32) -> i64 {
        let slices = self.count.iter().zip(&self.sum).filter(|(count, _)| **count > 0);
        slices
            .map(|(&count, &sum)| {
                let mean = sum.div_euclid(i64::from(count));
                if i64::from(level) > mean {
                    i64::from(count) * i64::from(level) - sum
                } else {
                    0
                }
            })
            .sum()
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
    /// Squares of a body put back ([`World::restore`]) whose ground is not
    /// known yet. What they hold is in `contents` and `stage` already.
    ///
    /// [`World::restore`]: crate::World::restore
    pub coming_back: Vec<TileKey>,
    /// The level when its neighbours were last checked for waking.
    pub checked: i32,
    /// What its squares held as it was made. `None` for one that was put back,
    /// or that a square left or joined: it is not as it was made any more.
    pub as_made: Option<Amount>,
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
            coming_back: Vec::new(),
            checked: level,
            as_made: Some(Amount::ZERO),
        }
    }

    /// A body as it was saved, without its squares.
    pub fn saved(saved: SavedBody) -> Self {
        Self {
            level: saved.level,
            checked: saved.level,
            settled: Some(saved.contents.total()),
            contents: saved.contents,
            spec: saved.spec,
            stage: saved.stage,
            squares: Vec::new(),
            found: saved.found,
            waiting: saved.unfilled,
            coming_back: Vec::new(),
            as_made: None,
        }
    }

    pub fn save(&self) -> SavedBody {
        SavedBody {
            spec: self.spec.clone(),
            found: self.found,
            contents: self.contents.clone(),
            level: self.level,
            stage: self.stage.clone(),
            unfilled: self.waiting.clone(),
        }
    }

    /// The columns it fills.
    pub fn wet_columns(&self) -> i64 {
        self.stage.under(self.level)
    }

    /// Whether nothing happened to it since it was made.
    pub fn is_as_made(&self) -> bool {
        self.as_made == Some(self.contents.total())
    }

    /// Whether it has no square, nor will have.
    pub fn is_bare(&self) -> bool {
        self.squares.is_empty() && self.coming_back.is_empty()
    }

    /// Puts a square back that is in its measure and its contents already.
    pub fn put_back(&mut self, key: TileKey) {
        self.squares.push(key);
    }

    /// All its squares are back. Over ground that changed meanwhile its
    /// measure is wrong, and is taken again.
    pub fn all_back<'a>(&mut self, rests: impl Iterator<Item = &'a Rest>) {
        let mut stage = Stage {
            count: vec![0; BINS],
            sum: vec![0; BINS],
            ..self.stage
        };
        rests.flat_map(Rest::floors).for_each(|floor| stage.add(floor));
        if stage != self.stage {
            self.stage = stage;
            self.settled = None;
        }
    }

    /// Whether the body can find its level with these floors added.
    /// If not, [`Self::measure`] it again first.
    pub fn suits(&self, rest: &Rest, level: i32) -> bool {
        self.stage.suits(rest.lowest, level)
    }

    /// Starts its measure of the ground over, for all its squares.
    pub fn measure<'a>(&mut self, rests: impl Iterator<Item = &'a Rest> + Clone, lowest: i32, level: i32) {
        self.settled = None;
        if !self.coming_back.is_empty() {
            // Not all its floors are at hand.
            self.stage = self.stage.regrown(lowest, level);
            return;
        }
        let lowest = rests
            .clone()
            .map(|rest| rest.lowest)
            .min()
            .unwrap_or(lowest)
            .min(lowest);
        // Room to deepen, so that a lake that grows is not measured each time.
        self.stage = Stage::new(lowest - (level - lowest).max(1) / 4, level);
        rests.flat_map(Rest::floors).for_each(|floor| self.stage.add(floor));
    }

    /// Adds a square's columns. Their fluid is added to `contents` apart.
    pub fn cover(&mut self, key: TileKey, rest: &Rest) {
        self.measure_square(rest, Stage::add);
        self.squares.push(key);
        if !rest.as_made {
            self.as_made = None;
        }
    }

    pub fn uncover(&mut self, key: TileKey, rest: &Rest) {
        self.measure_square(rest, Stage::remove);
        self.squares.retain(|square| *square != key);
        self.as_made = None;
    }

    /// A sea looks for no level, so it has no measure.
    fn measure_square(&mut self, rest: &Rest, act: impl Fn(&mut Stage, i32)) {
        if !self.spec.is_sea() {
            rest.floors().for_each(|floor| act(&mut self.stage, floor));
            self.settled = None;
        }
    }

    /// The columns at rest.
    pub fn columns(&self) -> u64 {
        self.stage.columns()
    }

    /// Finds the level again after the amount or the columns changed.
    pub fn settle(&mut self, amount_per_depth: i64) {
        let total = self.contents.total();
        if !self.spec.is_endless() && !self.is_bare() && self.settled != Some(total) {
            self.level = self.stage.level(total.0 / amount_per_depth);
            self.settled = Some(total);
        }
    }

    pub fn standing(&self) -> Standing {
        Standing {
            spec: self.spec.clone(),
            found: self.found,
            level: self.level,
            contents: self.contents.clone(),
        }
    }

    /// Holds what its squares do below its level, of a mixture.
    pub fn hold_to_level(&mut self, mixture: &Contents, amount_per_depth: i64) {
        let total = Amount(self.stage.below(self.level) * amount_per_depth);
        self.contents = mixture.scaled(total);
        if self.contents.is_empty() {
            self.contents = Contents::of(self.spec.fluid, total);
        }
        self.settled = Some(total);
    }

    /// Takes the level the body was made with as the one its amount stands at,
    /// while nothing has moved it.
    pub fn keep_level(&mut self) {
        if self.level == self.checked {
            self.settled = Some(self.contents.total());
        }
    }

    /// Whether a change of `amount` moves the level by less than `limit`: of an
    /// endless body, that of a square.
    pub fn hardly_moved_by(&self, amount: Amount, amount_per_depth: i64, limit: i32) -> bool {
        let columns = if self.spec.is_endless() {
            (N * N) as i64
        } else {
            self.columns() as i64
        };
        let units = columns * amount_per_depth * i64::from(limit);
        amount.0.abs() <= units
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
