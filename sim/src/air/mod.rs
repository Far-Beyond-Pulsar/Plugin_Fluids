//! Gas in the air: smoke, steam, poison, whatever a fluid is that fills space
//! instead of lying on the ground.
//!
//! There is air everywhere and no account of it. A gas is an exact amount in
//! it, and only where there is some does the world keep a brick: 8 x 8 x 8
//! cells of a metre, cut by whatever is solid there ([`shape`]). Air moves
//! through them as air does ([`flow`]): warm rises, heavy sinks, a fire draws
//! in fresh air under the smoke it lets out, and what a window lets out is as
//! much as comes in through the door.
//!
//! A brick whose air stands still sleeps and costs nothing, so a room full of
//! gas is an account until somebody opens it. In the open, what became too
//! thin to matter goes with the wind, into the ledger.

mod flow;
mod saved;
mod shape;
mod shown;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub use saved::SavedBrick;
pub use shape::{BrickKey, CELLS as BRICK_CELLS, Door};
pub use shown::{AirValues, POINTS as BRICK_POINTS};

use crate::area::Area;
use crate::contents::Contents;
use crate::fluid::{FluidId, Fluids};
use crate::grid::{Ball, BallId, Cell, Grid, Spot};
use crate::kernel::{GRAVITY, N};
use crate::terrain::{Block, Terrain};
use crate::tile::TileKey;
use crate::units::{AMOUNT_PER_M3, Amount, CellSize};
use flow::{Link, NOTHING, Net, OUTSIDE, Rules};
use shape::{CELLS, PART, Pocket, Shape, Way};

/// The rules of the air.
#[derive(Clone, Debug, PartialEq)]
pub struct AirSettings {
    pub steps_per_second: u32,
    /// Bricks at most. Past them gas goes with the wind instead of spreading
    /// on.
    pub most_bricks: usize,
    /// The part of the air a gas has to be to be kept, under a roof and in
    /// the open: less goes with the wind.
    pub thin: [f64; 2],
    /// Seconds in which two thirds of a gas in the open goes with the wind,
    /// however much of it there is: near the ground, and high over it.
    pub fades: [f64; 2],
    /// Seconds in which warm air in the open, and air at a wall, loses two
    /// thirds of its warmth.
    pub cools: [f64; 2],
    /// Metres a second. Air slower than this may sleep.
    pub still: f64,
    /// Seconds of still air before a brick sleeps.
    pub sleep_after: f64,
}

impl Default for AirSettings {
    fn default() -> Self {
        Self {
            steps_per_second: 10,
            most_bricks: 96,
            thin: [2.0e-4, 1.0e-3],
            fades: [60.0, 12.0],
            cools: [120.0, 40.0],
            still: 0.03,
            sleep_after: 3.0,
        }
    }
}

/// What is in the air at a point.
#[derive(Clone, Debug, PartialEq)]
pub struct AirSample {
    /// Each gas there is, and what part of the air it is.
    pub parts: Vec<(FluidId, f32)>,
    /// Kelvin over the air outside.
    pub warmth: f32,
    /// Metres a second along the ground's two axes and up.
    pub velocity: [f32; 3],
}

/// What came of filling a part of the air.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filled {
    With(Amount),
    /// The ground there is not known: nothing was given.
    NotYet,
    /// It would take more bricks than there may be: nothing was given.
    TooLarge,
}

/// What the air of a world holds, and is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AirStats {
    pub bricks: usize,
    pub awake: usize,
    pub pockets: usize,
    /// Looks at the pressure the last step took.
    pub rounds: u32,
}

/// Air with a gas in it, or beside some.
#[derive(Clone, Debug)]
struct Brick {
    shape: Shape,
    /// Amount units of each gas, by pocket.
    gases: Vec<(FluidId, Vec<i64>)>,
    warmth: Vec<f32>,
    pressure: Vec<f32>,
    /// Gas it was given since the last step, in cubic metres.
    swell: Vec<f32>,
    /// Metres a second ahead of each pocket, along each axis.
    speed: Vec<[f32; 3]>,
    /// The wind there at the last step, along its square's axes, m/s.
    wind: [f32; 2],
    /// Steps it was still for.
    still: u32,
    awake: bool,
    revision: u64,
}

impl Brick {
    fn new(shape: Shape) -> Self {
        let count = shape.pockets.len();
        Self {
            shape,
            gases: Vec::new(),
            warmth: vec![0.0; count],
            pressure: vec![0.0; count],
            swell: vec![0.0; count],
            speed: vec![[0.0; 3]; count],
            wind: [0.0; 2],
            still: 0,
            awake: true,
            revision: 0,
        }
    }

    fn gas_mut(&mut self, fluid: FluidId) -> &mut Vec<i64> {
        let count = self.shape.pockets.len();
        // In the order of their numbers, so equal air is kept equal.
        let at = self.gases.partition_point(|(own, _)| *own < fluid);
        if self.gases.get(at).is_none_or(|(own, _)| *own != fluid) {
            self.gases.insert(at, (fluid, vec![0; count]));
        }
        &mut self.gases[at].1
    }

    /// Puts what a pocket held, of this shape or of the one before, where
    /// there is room for it now: in the pockets that have its place, else
    /// beside it.
    fn pour(
        &mut self,
        pocket: Pocket,
        warmth: f32,
        gases: impl Iterator<Item = (FluidId, i64)>,
        buried: &mut Contents,
    ) {
        let cell = usize::from(pocket.cell);
        let shared = |other: usize| (self.shape.pockets[other].bits & pocket.bits).count_ones();
        let mut into: Vec<(usize, i64)> = self
            .shape
            .of_cell(cell)
            .map(|other| (other, shared(other).into()))
            .collect();
        into.retain(|(_, bits)| *bits > 0);
        for &(other, _) in &into {
            self.warmth[other] = self.warmth[other].max(warmth);
        }
        if into.is_empty() {
            let beside = Way::ALL.iter().filter_map(|way| way.from(cell));
            into.extend(beside.flat_map(|cell| self.shape.of_cell(cell)).map(|other| (other, 1)));
        }
        let all: i64 = into.iter().map(|(_, bits)| bits).sum();
        for (fluid, units) in gases.filter(|(_, units)| *units != 0) {
            if into.is_empty() {
                buried.add(fluid, Amount(units));
                continue;
            }
            let (mut left, mut of) = (units, all);
            for &(other, bits) in &into {
                let part = crate::mix::split(left, bits, of);
                left -= part;
                of -= bits;
                self.gas_mut(fluid)[other] += part;
            }
        }
    }

    /// The most that gas is of any of its pockets.
    fn thickest(&self) -> f64 {
        let part = |pocket: usize| {
            let units: i64 = self.gases.iter().map(|(_, units)| units[pocket]).sum();
            units as f64 / AMOUNT_PER_M3 / f64::from(self.shape.pockets[pocket].volume())
        };
        (0..self.shape.pockets.len()).map(part).fold(0.0, f64::max)
    }

    /// Whether nothing is over most of it.
    fn is_open(&self) -> bool {
        self.shape.is_open()
    }
}

/// Where the pockets of a step are, and who is beside whom.
#[derive(Default)]
struct Laid {
    /// The bricks that are awake, and where their pockets start.
    bricks: Vec<(BrickKey, usize)>,
    /// Ways out of a brick to one that is not there, by link: which brick.
    out: HashMap<u32, BrickKey>,
    /// Pockets of awake bricks and the ones of asleep bricks they meet.
    beside: Vec<(u32, BrickKey, u32)>,
}

/// The wind at a point, metres a second: of the plane, whose axes are x, y and
/// up, or of a ball, in its frame.
pub type Winds = Box<dyn Fn(Option<BallId>, [f64; 3]) -> [f64; 3] + Send + Sync>;

/// Gas that lies still stirs when the wind there becomes another by this, m/s.
const STIRS: f32 = 0.5;

pub(crate) struct Air {
    settings: AirSettings,
    grid: Grid,
    bricks: BTreeMap<BrickKey, Brick>,
    /// What is open beside the bricks, where there is none. `None` where the
    /// ground is not known: gas waits for it.
    shells: HashMap<BrickKey, Option<Shape>>,
    /// Gas that was put back where the ground is not known yet.
    coming: BTreeMap<BrickKey, SavedBrick>,
    doors: Vec<Door>,
    winds: Winds,
    /// The bricks awake, their shapes or their neighbours are no longer what
    /// they were when the net was laid.
    changed: bool,
    laid: Laid,
    net: Net,
    /// Seconds of the world's not stepped yet.
    behind: f64,
    revision: u64,
    /// Too thin to be kept.
    pub thinned: Contents,
    /// Had no room left when a place was filled in.
    pub buried: Contents,
}

/// The wind in the middle of a brick, along its square's axes, m/s.
fn wind_in(grid: &Grid, key: BrickKey, winds: &Winds) -> [f32; 2] {
    let half = N as i32 / 2;
    let [x, y] = key.square.origin().map(|first| f64::from(first + half) * PART);
    let height = (f64::from(key.floor) + 0.5) * CELLS as f64;
    let land = key.square.land;
    let Some((ball, (id, _))) = grid.ball(land).zip(land.on_ball()) else {
        let [along, across, _] = winds(None, [x, y, height]);
        return [along as f32, across as f32];
    };
    let point = ball.point(Spot {
        land,
        at: [x, y, height],
    });
    let [along, across, _] = ball.turn_on(land, point, winds(Some(id), point));
    // (In the places of its square a second, as the air goes.)
    [along as f32, across as f32]
}

impl Air {
    pub fn set_settings(&mut self, settings: AirSettings) {
        self.settings = settings;
    }

    pub fn new(settings: AirSettings) -> Self {
        Self {
            settings,
            grid: Grid {
                cell: CellSize::Quarter,
                balls: BTreeMap::new(),
            },
            bricks: BTreeMap::new(),
            shells: HashMap::new(),
            coming: BTreeMap::new(),
            doors: Vec::new(),
            winds: Box::new(|_, _| [0.0; 3]),
            changed: false,
            laid: Laid::default(),
            net: Net::default(),
            behind: 0.0,
            revision: 0,
            thinned: Contents::default(),
            buried: Contents::default(),
        }
    }

    pub fn set_ball(&mut self, id: BallId, ball: &Ball) {
        self.grid.balls.insert(id, ball.with_cell(CellSize::Quarter));
        self.changed = true;
    }

    /// Takes a ball away and hands back what was in its air.
    pub fn remove_ball(&mut self, id: BallId) -> Contents {
        let on_it = |key: &BrickKey| key.square.land.on_ball().is_some_and(|(on, _)| on == id);
        let mut held = Contents::default();
        self.bricks.retain(|key, brick| {
            if on_it(key) {
                each_gas(brick, |fluid, amount| held.add(fluid, amount));
            }
            !on_it(key)
        });
        self.coming.retain(|key, saved| {
            if on_it(key) {
                held.add_all(&saved.contents());
            }
            !on_it(key)
        });
        self.grid.balls.remove(&id);
        self.changed = true;
        held
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn set_winds(&mut self, winds: Winds) {
        self.winds = winds;
    }

    /// Asks for the wind in the middle of every brick. A brick is less than a
    /// gust is wide.
    fn feel(&mut self) {
        let mut stirred = Vec::new();
        for (key, brick) in &mut self.bricks {
            let wind = wind_in(&self.grid, *key, &self.winds);
            let another = wind.iter().zip(&brick.wind).any(|(now, was)| (now - was).abs() > STIRS);
            if brick.awake {
                brick.wind = wind;
            } else if another && brick.is_open() {
                stirred.push(*key);
            }
        }
        stirred.iter().for_each(|key| self.wake(key));
    }

    pub fn stats(&self) -> AirStats {
        AirStats {
            bricks: self.bricks.len(),
            awake: self.bricks.values().filter(|brick| brick.awake).count(),
            pockets: self.net.len(),
            rounds: self.net.rounds,
        }
    }

    /// All of every gas in the air.
    pub fn contents(&self) -> Contents {
        let mut all = Contents::default();
        for brick in self.bricks.values() {
            each_gas(brick, |fluid, amount| all.add(fluid, amount));
        }
        self.coming.values().for_each(|saved| all.add_all(&saved.contents()));
        all
    }

    /// Steps when `seconds` more make that due, and says whether it did.
    /// Without any gas nothing is due, unless something `is_needed`.
    pub fn advance(&mut self, seconds: f64, is_needed: bool, fluids: &Fluids, terrain: &dyn Terrain) -> bool {
        if !self.coming.is_empty() {
            self.come_back(|_| true, terrain);
        }
        if self.bricks.is_empty() && !is_needed {
            self.behind = 0.0;
            return false;
        }
        let dt = self.dt();
        self.behind += seconds;
        // The world's own steps are shorter, so at most one is due.
        let is_due = self.behind >= dt * 0.999;
        if is_due {
            self.behind = (self.behind - dt).clamp(0.0, dt);
            self.step(fluids, terrain);
        }
        is_due
    }

    pub fn dt(&self) -> f64 {
        1.0 / f64::from(self.settings.steps_per_second.max(1))
    }

    fn rules(&self) -> Rules {
        let dt = self.dt();
        Rules {
            dt: dt as f32,
            cools: self.settings.cools.map(|seconds| (dt / seconds.max(dt)) as f32),
            mixes: [0.01, 0.12],
            drag: [0.3, 2.8],
            settle: 0.15,
            follows: 1.5,
        }
    }

    // -- What is where ------------------------------------------------------

    /// The brick, the cell and the smaller cell a point is in. One a little
    /// past a face's side is over the next face.
    fn place(&self, spot: Spot) -> Option<(BrickKey, usize, usize)> {
        let part = |along: f64| (along / PART).floor() as i32;
        let [x, y, z] = spot.at.map(part);
        let column = self.grid.column(Cell { land: spot.land, x, y })?;
        let side = N as i32;
        let key = BrickKey {
            square: TileKey::of(column),
            floor: z.div_euclid(side),
        };
        let own = [column.x, column.y, z].map(|index| index.rem_euclid(side) as usize);
        let [i, j, k] = own.map(|index| index / 4);
        let [a, b, c] = own.map(|index| index % 4);
        Some((key, (k * CELLS + j) * CELLS + i, a + 4 * (b + 4 * c)))
    }

    pub fn sample(&self, spot: Spot) -> Option<AirSample> {
        let (key, cell, bit) = self.place(spot)?;
        let brick = self.bricks.get(&key)?;
        let pocket = brick.shape.pocket_at(cell, bit)?;
        let volume = f64::from(brick.shape.pockets[pocket].volume());
        let part = |units: i64| (units as f64 / AMOUNT_PER_M3 / volume) as f32;
        let parts = brick.gases.iter().map(|(fluid, units)| (*fluid, part(units[pocket])));
        Some(AirSample {
            parts: parts.filter(|(_, part)| *part > 0.0).collect(),
            warmth: brick.warmth[pocket],
            velocity: brick.speed[pocket],
        })
    }

    /// The pockets within `radius` of a point that are open to the one it is
    /// in, that one always, and their cubic metres: none behind a wall. `makes`
    /// the bricks there that are not there yet.
    fn around(&mut self, spot: Spot, radius: f64, makes: Option<&dyn Terrain>) -> Vec<(BrickKey, usize, f64)> {
        let reach = radius.clamp(0.0, 64.0);
        let steps = (reach + 0.5).floor() as i32;
        let middle = spot.at.map(|along| along.floor() + 0.5);
        let at = |step: [i32; 3]| [0, 1, 2].map(|k| middle[k] + f64::from(step[k]));
        let off = |step: [i32; 3]| {
            let at = at(step);
            (0..3).map(|k| (at[k] - spot.at[k]).powi(2)).sum::<f64>()
        };
        let place = |air: &mut Self, at: [f64; 3]| {
            let (key, cell, bit) = air.place(Spot { at, ..spot })?;
            if let Some(terrain) = makes {
                air.make(key, terrain);
            }
            air.bricks.contains_key(&key).then_some((key, cell, bit))
        };
        let own = |air: &mut Self| {
            let (key, cell, bit) = place(air, spot.at)?;
            Some(([0; 3], key, air.bricks[&key].shape.pocket_at(cell, bit)?))
        };
        let first = own(self).or_else(|| {
            // It is in the ground, or in a wall: the closest that is not.
            let near = -steps..=steps;
            let all = near
                .clone()
                .flat_map(|z| near.clone().flat_map(move |y| (-steps..=steps).map(move |x| [x, y, z])));
            let mut all: Vec<[i32; 3]> = all.filter(|step| off(*step) <= reach * reach).collect();
            all.sort_by(|a, b| off(*a).total_cmp(&off(*b)));
            all.into_iter().find_map(|step| {
                let (key, cell, bit) = place(self, at(step))?;
                Some((step, key, self.bricks[&key].shape.pocket_at(cell, bit)?))
            })
        });
        let mut found: Vec<_> = first.into_iter().collect();
        let mut seen: HashSet<(BrickKey, usize)> = found.iter().map(|(_, key, pocket)| (*key, *pocket)).collect();
        let mut next = 0;
        while let Some((step, key, pocket)) = found.get(next).copied() {
            next += 1;
            let bits = self.bricks[&key].shape.pockets[pocket].bits;
            for way in Way::ALL {
                let mut beside = step;
                beside[way.axis()] += if way.is_ahead() { 1 } else { -1 };
                let is_near = off(beside) <= reach * reach;
                let Some((there, cell, _)) = is_near.then(|| place(self, at(beside))).flatten() else {
                    continue;
                };
                let shape = &self.bricks[&there].shape;
                for other in shape.of_cell(cell) {
                    let (own, their) = (way.face(bits), way.across().face(shape.pockets[other].bits));
                    // Over a face's side the next one's axes run other ways.
                    let meets = own & their != 0 || there.square.land != spot.land && own != 0 && their != 0;
                    if meets && seen.insert((there, other)) {
                        found.push((beside, there, other));
                    }
                }
            }
        }
        let volume = |(_, key, pocket): ([i32; 3], BrickKey, usize)| {
            let volume = self.bricks[&key].shape.pockets[pocket].volume();
            (key, pocket, f64::from(volume))
        };
        let mut found: Vec<_> = found.into_iter().map(volume).collect();
        found.sort_unstable_by_key(|(key, pocket, _)| (*key, *pocket));
        found
    }

    /// Makes the brick at a place, if its ground is known and there is room
    /// for one more. False when it is not there.
    fn make(&mut self, key: BrickKey, terrain: &dyn Terrain) -> bool {
        if self.bricks.contains_key(&key) {
            return true;
        }
        if self.bricks.len() >= self.settings.most_bricks || !self.grid.has(key.square) {
            return false;
        }
        let shell = self.shells.remove(&key).flatten();
        let Some(shape) = shell.or_else(|| Shape::read(terrain, key, &self.doors)) else {
            return false;
        };
        self.bricks.insert(key, Brick::new(shape));
        self.changed = true;
        true
    }

    fn wake(&mut self, key: &BrickKey) {
        if let Some(brick) = self.bricks.get_mut(key) {
            brick.still = 0;
            self.changed |= !brick.awake;
            brick.awake = true;
        }
    }

    // -- Accounts -----------------------------------------------------------

    /// Gives gas to the air around a point, `warm` kelvin over what is there,
    /// and returns what had no room.
    pub fn give(&mut self, spot: Spot, radius: f64, contents: Contents, warm: f32, terrain: &dyn Terrain) -> Contents {
        let pockets = self.around(spot, radius, Some(terrain));
        let room: f64 = pockets.iter().map(|(_, _, volume)| volume).sum();
        if room <= 0.0 {
            return contents;
        }
        self.revision += 1;
        for (fluid, amount) in contents.parts() {
            let (mut before, mut given) = (0.0, 0i64);
            for (index, (key, pocket, volume)) in pockets.iter().enumerate() {
                before += volume;
                let is_last = index + 1 == pockets.len();
                let up_to = if is_last {
                    amount.0
                } else {
                    (amount.0 as f64 * before / room) as i64
                };
                let units = (up_to - given).max(0);
                given += units;
                let brick = self.bricks.get_mut(key).expect("found above");
                brick.gas_mut(fluid)[*pocket] += units;
                let cubic = (units as f64 / AMOUNT_PER_M3) as f32;
                brick.swell[*pocket] += cubic;
                brick.warmth[*pocket] += warm * (cubic / *volume as f32).min(1.0);
                brick.revision = self.revision;
            }
        }
        let keys: BTreeSet<BrickKey> = pockets.iter().map(|(key, _, _)| *key).collect();
        keys.iter().for_each(|key| self.wake(key));
        Contents::default()
    }

    /// Fills the open air over an area, between two heights, with a gas as far
    /// as there is room for it.
    pub fn fill(&mut self, area: &Area, heights: [f64; 2], gas: FluidId, warm: f32, terrain: &dyn Terrain) -> Filled {
        let grid = self.grid.clone();
        let [first, last] = [heights[0], heights[1].next_down()].map(|height| (height / CELLS as f64).floor() as i32);
        let layers = (first..=last).count();
        let most = self.settings.most_bricks.saturating_sub(self.bricks.len());
        let Some(squares) = grid.squares(area, 0, most / layers.max(1)) else {
            return Filled::TooLarge;
        };
        let keys = squares
            .into_iter()
            .flat_map(|square| (first..=last).map(move |floor| BrickKey { square, floor }));
        let mut made = Vec::new();
        let mut known = true;
        let mut inside = Vec::new();
        for key in keys {
            let is_new = !self.bricks.contains_key(&key);
            known = self.make(key, terrain);
            if !known {
                break;
            }
            if is_new {
                made.push(key);
            }
            inside.push(key);
        }
        if !known {
            for key in &made {
                self.bricks.remove(key);
            }
            return Filled::NotYet;
        }
        let holds = grid.holds(area);
        let mut given = Amount::ZERO;
        self.revision += 1;
        for key in inside {
            let origin = key.square.origin();
            let brick = self.bricks.get_mut(&key).expect("made above");
            for index in 0..brick.shape.pockets.len() {
                let pocket = brick.shape.pockets[index];
                let [x, y, z] = pocket.middle();
                let height = f64::from(key.floor) * CELLS as f64 + f64::from(z) + 0.5 * PART;
                let part = |along: f32| (f64::from(along) / PART) as i32;
                let column = Cell {
                    land: key.square.land,
                    x: origin[0] + part(x),
                    y: origin[1] + part(y),
                };
                if !(heights[0]..heights[1]).contains(&height) || !holds(column) {
                    continue;
                }
                let held: i64 = brick.gases.iter().map(|(_, units)| units[index]).sum();
                let room = (f64::from(pocket.volume()) * AMOUNT_PER_M3) as i64 - held;
                if room > 0 {
                    brick.gas_mut(gas)[index] += room;
                    brick.warmth[index] = brick.warmth[index].max(warm);
                    given += Amount(room);
                }
            }
            brick.revision = self.revision;
            self.wake(&key);
        }
        Filled::With(given)
    }

    /// Takes up to an amount of gas out of the air around a point, of each in
    /// proportion or `only` one.
    pub fn take(&mut self, spot: Spot, radius: f64, only: Option<FluidId>, amount: Amount) -> Contents {
        let is_it = |fluid: FluidId| only.is_none_or(|only| only == fluid);
        let pockets = self.around(spot, radius, None);
        let held = |air: &Self, (key, pocket, _): &(BrickKey, usize, f64)| -> i64 {
            let gases = air.bricks[key].gases.iter().filter(|(fluid, _)| is_it(*fluid));
            gases.map(|(_, units)| units[*pocket]).sum()
        };
        let mut left: i64 = pockets.iter().map(|at| held(self, at)).sum();
        let mut want = amount.0.clamp(0, left);
        let mut taken = Contents::default();
        if want == 0 {
            return taken;
        }
        self.revision += 1;
        for at in &pockets {
            let own = held(self, at);
            let part = crate::mix::split(want, own, left);
            want -= part;
            left -= own;
            let (key, pocket, _) = at;
            let brick = self.bricks.get_mut(key).expect("found above");
            let (mut part, mut own) = (part, own);
            for (fluid, units) in brick.gases.iter_mut().filter(|(fluid, _)| is_it(*fluid)) {
                let more = crate::mix::split(part, units[*pocket], own);
                part -= more;
                own -= units[*pocket];
                units[*pocket] -= more;
                taken.add(*fluid, Amount(more));
                // Fresh air takes its place.
                brick.swell[*pocket] -= (more as f64 / AMOUNT_PER_M3) as f32;
            }
            brick.revision = self.revision;
        }
        let keys: BTreeSet<BrickKey> = pockets.iter().map(|(key, _, _)| *key).collect();
        keys.iter().for_each(|key| self.wake(key));
        taken
    }

    // -- The ground ---------------------------------------------------------

    /// What is solid changed where `meets` says. What gas stood there goes to
    /// the open air beside it.
    pub fn ground_changed(&mut self, area: &Area, terrain: &dyn Terrain) {
        // A thin wall fills the part of a cell beside it too.
        let grid = self.grid.clone();
        let meets = grid.may_meet(area, 1);
        self.come_back(&meets, terrain);
        let keys: Vec<BrickKey> = {
            let shells = self.shells.len();
            self.shells.retain(|key, _| !meets(key.square));
            self.changed |= self.shells.len() != shells;
            self.bricks.keys().filter(|key| meets(key.square)).copied().collect()
        };
        keys.iter().for_each(|key| self.read_again(*key, terrain));
    }

    /// The doors as they stand now.
    pub fn set_doors(&mut self, doors: Vec<Door>, terrain: &dyn Terrain) {
        if doors == self.doors {
            return;
        }
        let old = std::mem::replace(&mut self.doors, doors);
        let moved =
            |a: &[Door], b: &[Door]| -> Vec<Door> { a.iter().filter(|door| !b.contains(door)).copied().collect() };
        let mut moved_ones = moved(&old, &self.doors);
        moved_ones.extend(moved(&self.doors, &old));
        let near = |key: &BrickKey| moved_ones.iter().any(|door| door.meets(&shape::block(*key)));
        let shells = self.shells.len();
        self.shells.retain(|key, _| !near(key));
        self.changed |= self.shells.len() != shells;
        let keys: Vec<BrickKey> = self.bricks.keys().filter(|key| near(key)).copied().collect();
        keys.iter().for_each(|key| self.read_again(*key, terrain));
    }

    fn read_again(&mut self, key: BrickKey, terrain: &dyn Terrain) {
        // Ground that is not known any more stays as it was.
        let Some(shape) = Shape::read(terrain, key, &self.doors) else {
            return;
        };
        let Some(old) = self.bricks.get(&key).filter(|brick| brick.shape != shape) else {
            return;
        };
        let old = old.clone();
        let mut new = Brick::new(shape);
        self.revision += 1;
        new.revision = self.revision;
        for (index, pocket) in old.shape.pockets.iter().enumerate() {
            for other in new.shape.of_cell(usize::from(pocket.cell)) {
                if new.shape.pockets[other].bits & pocket.bits != 0 {
                    new.speed[other] = old.speed[index];
                    new.pressure[other] = old.pressure[index];
                }
            }
            let gases = old.gases.iter().map(|(fluid, units)| (*fluid, units[index]));
            new.pour(*pocket, old.warmth[index], gases, &mut self.buried);
        }
        self.bricks.insert(key, new);
        self.changed = true;
        for way in Way::ALL {
            let beside = beyond(&self.grid, key, way);
            self.wake(&beside);
        }
    }

    // -- A step -------------------------------------------------------------

    fn step(&mut self, fluids: &Fluids, terrain: &dyn Terrain) {
        self.feel();
        if self.changed {
            self.look_beside(terrain);
            self.lay();
        }
        if self.laid.bricks.is_empty() {
            return;
        }
        self.gather();
        let rules = self.rules();
        self.net.step(&rules, fluids);
        let wanted = self.leave();
        self.fade();
        self.scatter();
        for key in wanted {
            // Where the ground is not known gas waits for it.
            self.make(key, terrain);
        }
        self.wake_beside();
        self.quieten();
    }

    /// Reads what is open beside the awake bricks, and forgets what is beside
    /// none any more.
    fn look_beside(&mut self, terrain: &dyn Terrain) {
        let mut shells = HashMap::new();
        for key in self.bricks.iter().filter(|(_, brick)| brick.awake).map(|(key, _)| *key) {
            for next in Way::ALL.map(|way| beyond(&self.grid, key, way)) {
                if self.bricks.contains_key(&next) || shells.contains_key(&next) {
                    continue;
                }
                let known = self.shells.remove(&next).flatten();
                let shell = known.or_else(|| Shape::read(terrain, next, &self.doors));
                shells.insert(next, shell);
            }
        }
        self.shells = shells;
    }

    /// Lays the pockets of the awake bricks one after the other, and finds
    /// what joins them.
    fn lay(&mut self) {
        self.changed = false;
        let net = &mut self.net;
        let laid = &mut self.laid;
        *laid = Laid::default();
        net.links.clear();
        net.speed.clear();
        net.volume.clear();
        net.is_open.clear();
        net.pull.clear();
        let mut starts = HashMap::new();
        for (key, brick) in self.bricks.iter().filter(|(_, brick)| brick.awake) {
            starts.insert(*key, net.volume.len());
            laid.bricks.push((*key, net.volume.len()));
            let pull = self.grid.ball(key.square.land).map_or(GRAVITY, |ball| ball.gravity);
            for (index, pocket) in brick.shape.pockets.iter().enumerate() {
                net.volume.push(pocket.volume());
                net.is_open.push(brick.shape.is_under_sky(index));
                net.pull.push(pull as f32);
            }
        }
        net.beside.clear();
        net.beside.resize(net.volume.len(), [NOTHING; 6]);
        for &(key, start) in &laid.bricks {
            let brick = &self.bricks[&key];
            let pockets = &brick.shape.pockets;
            let area = |shared: u16, axis: usize, a: Pocket, b: Option<Pocket>| {
                let way = Way::ALL[axis * 2 + 1];
                // A pocket that goes right through is as wide as it is at its
                // narrowest.
                let limit = |pocket: Pocket| {
                    let through = way.face(pocket.bits) != 0 && way.across().face(pocket.bits) != 0;
                    if through { pocket.throat(axis) } else { 16 }
                };
                let least = limit(a).min(b.map_or(16, limit));
                shared.count_ones().min(least) as f32 / 16.0
            };
            let mut join = |a: u32, b: u32, axis: usize, area: f32, speed: f32| {
                let link = Link {
                    a,
                    b,
                    axis: axis as u8,
                    area,
                };
                net.links.push(link);
                net.speed.push(speed);
                if a < NOTHING {
                    net.beside[a as usize][axis * 2 + 1] = b;
                }
                if b < NOTHING {
                    net.beside[b as usize][axis * 2] = a;
                }
                net.links.len() as u32 - 1
            };
            for (index, pocket) in pockets.iter().enumerate() {
                for way in Way::ALL.into_iter().filter(|way| way.is_ahead()) {
                    let Some(cell) = way.from(usize::from(pocket.cell)) else {
                        continue;
                    };
                    let face = way.face(pocket.bits);
                    for other in brick.shape.of_cell(cell) {
                        let shared = face & way.across().face(pockets[other].bits);
                        if shared != 0 {
                            let area = area(shared, way.axis(), *pocket, Some(pockets[other]));
                            let ends = [index, other].map(|index| (start + index) as u32);
                            join(ends[0], ends[1], way.axis(), area, brick.speed[index][way.axis()]);
                        }
                    }
                }
            }
            for way in Way::ALL {
                let next = beyond(&self.grid, key, way);
                let (axis, ahead) = (way.axis(), way.is_ahead());
                match (starts.get(&next), self.bricks.get(&next)) {
                    (Some(&other), Some(there)) if ahead => {
                        shape::meeting(&self.grid, key, way, &brick.shape, &there.shape, |a, b, shared| {
                            let area = area(shared, axis, pockets[a], None);
                            let speed = brick.speed[a][axis];
                            join((start + a) as u32, (other + b) as u32, axis, area, speed);
                        });
                    }
                    (Some(_), _) => {}
                    (None, Some(there)) => {
                        shape::meeting(&self.grid, key, way, &brick.shape, &there.shape, |a, b, _| {
                            laid.beside.push(((start + a) as u32, next, b as u32));
                        });
                    }
                    (None, None) => {
                        let Some(Some(shell)) = self.shells.get(&next) else {
                            continue;
                        };
                        // One pocket may meet two out there: it is one way out.
                        let mut faces: BTreeMap<usize, u16> = BTreeMap::new();
                        shape::meeting(&self.grid, key, way, &brick.shape, shell, |a, _, shared| {
                            *faces.entry(a).or_default() |= shared;
                        });
                        for (a, shared) in faces {
                            let area = area(shared, axis, pockets[a], None);
                            let own = (start + a) as u32;
                            let link = match ahead {
                                true => join(own, OUTSIDE, axis, area, brick.speed[a][axis]),
                                false => join(OUTSIDE, own, axis, area, 0.0),
                            };
                            laid.out.insert(link, next);
                        }
                    }
                }
            }
        }
    }

    /// Takes what the awake bricks hold into the net.
    fn gather(&mut self) {
        let Self { net, laid, bricks, .. } = self;
        let mut fluids: BTreeSet<FluidId> = BTreeSet::new();
        for (key, _) in &laid.bricks {
            fluids.extend(bricks[key].gases.iter().map(|(fluid, _)| *fluid));
        }
        let count = net.volume.len();
        net.gases.clear();
        net.gases
            .extend(fluids.into_iter().map(|fluid| (fluid, vec![0; count])));
        for list in [&mut net.pressure, &mut net.warmth, &mut net.swell] {
            list.clear();
        }
        net.wind.clear();
        for (key, start) in &laid.bricks {
            let brick = &bricks[key];
            net.pressure.extend(&brick.pressure);
            net.warmth.extend(&brick.warmth);
            net.swell.extend(&brick.swell);
            net.wind.extend(std::iter::repeat_n(brick.wind, brick.pressure.len()));
            for (fluid, units) in &brick.gases {
                let (_, all) = net
                    .gases
                    .iter_mut()
                    .find(|(own, _)| own == fluid)
                    .expect("listed above");
                all[*start..*start + units.len()].copy_from_slice(units);
            }
        }
    }

    /// Puts what the net holds back in its bricks.
    fn scatter(&mut self) {
        self.revision += 1;
        let Self {
            net,
            laid,
            bricks,
            revision,
            settings,
            ..
        } = self;
        let mut fastest = vec![0.0f32; net.volume.len()];
        for (link, speed) in net.links.iter().zip(&net.speed) {
            for end in [link.a, link.b].into_iter().filter(|end| *end < NOTHING) {
                let fastest = &mut fastest[end as usize];
                *fastest = fastest.max(speed.abs() * link.area);
            }
        }
        for (key, start) in &laid.bricks {
            let brick = bricks.get_mut(key).expect("laid");
            let range = *start..*start + brick.pressure.len();
            brick.pressure.copy_from_slice(&net.pressure[range.clone()]);
            brick.warmth.copy_from_slice(&net.warmth[range.clone()]);
            brick.swell.fill(0.0);
            brick.speed.fill([0.0; 3]);
            for (fluid, units) in &net.gases {
                let units = &units[range.clone()];
                let known = brick.gases.iter().any(|(own, _)| own == fluid);
                if known || units.iter().any(|units| *units != 0) {
                    brick.gas_mut(*fluid).copy_from_slice(units);
                }
            }
            brick.gases.retain(|(_, units)| units.iter().any(|units| *units != 0));
            brick.revision = *revision;
            let still = fastest[range].iter().all(|speed| f64::from(*speed) < settings.still);
            brick.still = if still { brick.still + 1 } else { 0 };
        }
        let home = |pocket: u32| {
            let at = laid.bricks.partition_point(|(_, start)| *start <= pocket as usize) - 1;
            let (key, start) = laid.bricks[at];
            (key, pocket as usize - start)
        };
        // Links are in the order of their bricks, so the last one is at hand.
        let mut last: Option<(BrickKey, usize, usize)> = None;
        for (link, speed) in net.links.iter().zip(&net.speed) {
            if link.a >= NOTHING {
                continue;
            }
            let at = link.a as usize;
            let (key, start) = match last {
                Some((key, start, end)) if (start..end).contains(&at) => (key, start),
                _ => {
                    let (key, own) = home(link.a);
                    let start = at - own;
                    last = Some((key, start, start + bricks[&key].pressure.len()));
                    (key, start)
                }
            };
            bricks.get_mut(&key).expect("laid").speed[at - start][usize::from(link.axis)] = *speed;
        }
    }

    /// Gas on its way to where there is no brick stays until there is one, and
    /// goes with the wind when there will be none. Returns the bricks it asks
    /// for.
    fn leave(&mut self) -> BTreeSet<BrickKey> {
        let mut wanted = BTreeSet::new();
        let is_full = self.bricks.len() >= self.settings.most_bricks;
        let leaving = std::mem::take(&mut self.net.leaving);
        for &(link, gas, units) in &leaving {
            let Some(next) = self.laid.out.get(&link) else { continue };
            let Link { a, b, .. } = self.net.links[link as usize];
            let from = if a == OUTSIDE { b } else { a } as usize;
            let volume = f64::from(self.net.volume[from]);
            let part = self.net.gases[usize::from(gas)].1[from] as f64 / AMOUNT_PER_M3 / volume;
            let is_open = self.net.is_open[from];
            let is_thin = part < self.settings.thin[usize::from(is_open)];
            // Under a roof it waits until it is worth a brick.
            let goes = is_full || is_thin && is_open;
            if !goes {
                if !is_thin {
                    wanted.insert(*next);
                }
                continue;
            }
            let (fluid, held) = &mut self.net.gases[usize::from(gas)];
            let units = units.min(held[from]);
            held[from] -= units;
            self.thinned.add(*fluid, Amount(units));
        }
        self.net.leaving = leaving;
        wanted
    }

    /// Lets some of the gas in the open go with the wind.
    fn fade(&mut self) {
        let dt = self.dt();
        let part = self.settings.fades.map(|seconds| dt / seconds.max(dt));
        for (key, start) in &self.laid.bricks {
            let shape = &self.bricks[key].shape;
            let range = *start..*start + shape.pockets.len();
            let part = part[usize::from(shape.is_free())];
            for (fluid, units) in &mut self.net.gases {
                let mut gone = 0;
                for (units, is_open) in units[range.clone()].iter_mut().zip(&self.net.is_open[range.clone()]) {
                    let less = if *is_open { (*units as f64 * part) as i64 } else { 0 };
                    *units -= less;
                    gone += less;
                }
                self.thinned.add(*fluid, Amount(gone));
            }
        }
    }

    /// Wakes the still bricks that something is going on beside.
    fn wake_beside(&mut self) {
        let mut woken = BTreeSet::new();
        for &(own, key, pocket) in &self.laid.beside {
            let there = &self.bricks[&key];
            let push = self.net.pressure[own as usize] - there.pressure[pocket as usize];
            let part = |units: i64, volume: f32| (units as f64 / AMOUNT_PER_M3) as f32 / volume;
            let own_part: f32 = self
                .net
                .gases
                .iter()
                .map(|(_, units)| units[own as usize])
                .map(|units| part(units, self.net.volume[own as usize]))
                .sum();
            let volume = there.shape.pockets[pocket as usize].volume();
            let their_part: f32 = there
                .gases
                .iter()
                .map(|(_, units)| part(units[pocket as usize], volume))
                .sum();
            let warmer = self.net.warmth[own as usize] - there.warmth[pocket as usize];
            if push.abs() > 0.05
                || (own_part - their_part).abs() > 0.001 + 0.2 * own_part.max(their_part)
                || warmer.abs() > 10.0
            {
                woken.insert(key);
            }
        }
        woken.iter().for_each(|key| self.wake(key));
    }

    /// Lets go of the bricks whose gas became too thin, and puts the still
    /// ones to sleep.
    fn quieten(&mut self) {
        let sleeps = (self.settings.sleep_after / self.dt()).ceil() as u32;
        let mut gone = Vec::new();
        for (key, _) in &self.laid.bricks {
            let brick = self.bricks.get_mut(key).expect("laid");
            let warmest = brick.warmth.iter().fold(0.0f32, |most, warmth| most.max(warmth.abs()));
            if warmest < 1.0 && brick.thickest() < self.settings.thin[usize::from(brick.is_open())] {
                gone.push(*key);
            } else if brick.still >= sleeps {
                brick.awake = false;
                self.changed = true;
            }
        }
        for key in gone {
            // One that something flows into is needed though it is empty.
            let fed = Way::ALL.iter().any(|way| {
                let next = self.bricks.get(&beyond(&self.grid, key, *way));
                next.is_some_and(|next| next.thickest() > self.settings.thin[usize::from(next.is_open())])
            });
            let brick = &self.bricks[&key];
            if fed {
                let sleeps = brick.still >= sleeps;
                self.bricks.get_mut(&key).expect("looked at").awake = !sleeps;
                self.changed |= sleeps;
                continue;
            }
            let brick = self.bricks.remove(&key).expect("looked at");
            each_gas(&brick, |fluid, amount| self.thinned.add(fluid, amount));
            self.changed = true;
        }
    }
}

fn beyond(grid: &Grid, key: BrickKey, way: Way) -> BrickKey {
    let floor = |floor: i32| BrickKey { floor, ..key };
    match way {
        Way::Side(edge) => BrickKey {
            square: grid.neighbour(key.square, edge),
            ..key
        },
        Way::Up => floor(key.floor + 1),
        Way::Down => floor(key.floor - 1),
    }
}

fn each_gas(brick: &Brick, mut visit: impl FnMut(FluidId, Amount)) {
    for (fluid, units) in &brick.gases {
        visit(*fluid, Amount(units.iter().sum()));
    }
}

/// A brick, to read: what whoever draws or saves the air asks for.
#[derive(Clone, Copy)]
pub struct BrickView<'a> {
    key: BrickKey,
    brick: &'a Brick,
}

impl<'a> BrickView<'a> {
    pub fn key(&self) -> BrickKey {
        self.key
    }

    pub fn block(&self) -> Block {
        shape::block(self.key)
    }

    /// Changes whenever its gas or its walls do.
    pub fn revision(&self) -> u64 {
        self.brick.revision
    }

    pub fn is_awake(&self) -> bool {
        self.brick.awake
    }

    pub fn gases(&self) -> impl Iterator<Item = FluidId> + 'a {
        self.brick.gases.iter().map(|(fluid, _)| *fluid)
    }

    /// Each open part of a cell with gas in it: the cell, x fastest, then y,
    /// its open smaller cells, a bit each, and what part of the air there
    /// each of [`Self::gases`] is.
    pub fn pockets(&self) -> impl Iterator<Item = (usize, u64, impl Iterator<Item = f32> + 'a)> + 'a {
        let brick = self.brick;
        brick.shape.pockets.iter().enumerate().map(move |(index, pocket)| {
            let volume = pocket.volume();
            let part = move |units: &Vec<i64>| (units[index] as f64 / AMOUNT_PER_M3) as f32 / volume;
            (
                usize::from(pocket.cell),
                pocket.bits,
                brick.gases.iter().map(move |(_, units)| part(units)),
            )
        })
    }
}

impl Air {
    pub fn views(&self) -> impl Iterator<Item = BrickView<'_>> {
        self.bricks.iter().map(|(key, brick)| BrickView { key: *key, brick })
    }
}
