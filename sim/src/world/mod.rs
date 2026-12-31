//! The fluid world: bodies at rest, tiles in motion, and the accounts around
//! them.
//!
//! Every amount in the world came through [`World::transfer`] or a body made
//! by [`World::add_body`], and leaves the same way, soaks into the ground or
//! is buried by an edit. [`World::balance`] adds all of it up, per fluid, and
//! is zero at all times.

mod air;
mod blocks;
mod displace;
mod dry;
mod fire;
mod follow;
mod hollow;
mod known;
mod moves;
mod rest;
mod save;
mod sea;
mod shown;
mod step;
mod surface;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

pub use displace::{Hull, HullColumn};
pub use fire::{Fire, FirePlace};
pub(crate) use hollow::DryPlaces;
pub use known::Ahead;
pub use moves::{ContainerId, End, Place, PortId, Sample};
pub use sea::{LARGEST_LAKE, Side};
pub use shown::{SeaChange, SeaPoint};
pub use surface::{Footprint, Patch, Stamp, Style, Vertex};

use crate::air::{Air, AirSettings};
use crate::area::Area;
use crate::body::{Body, BodyId, BodySpec, Rest};
use crate::contents::Contents;
use crate::fluid::{Fluid, FluidId, Fluids};
use crate::grid::{Ball, BallId, Cell, Grid, Land};
use crate::kernel::{GRAVITY, N, Step};
use crate::saved::SavedTile;
use crate::terrain::Terrain;
use crate::tile::{Tile, TileKey};
use crate::units::{Amount, CellSize, DEPTH_PER_METRE, depth};
use moves::{Container, Port};

/// The rules of a world. The defaults suit water a player wades through.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub cell: CellSize,
    pub steps_per_second: u32,
    /// Without it nothing moves by itself and no step is taken: bodies lie
    /// where they were made whatever ground is dug from under them, and what is
    /// poured out beside them soaks away.
    pub flows: bool,
    /// Steps [`World::advance`] runs at most. The rest of a long frame is dropped.
    pub most_steps: u32,
    /// Squares of 32 by 32 cells that hold fluid off its rest. With this many,
    /// fluid stands at the edge of the next one as at a wall until there is
    /// room, so a flood takes no more memory and time. Bodies that are made,
    /// ground that is dug and saved worlds may go over it.
    pub most_tiles: usize,
    /// Metres. A drop between a tile asleep and one awake that wakes it.
    pub wake: f64,
    /// Metres. A drop from a body at rest that makes tiles of its edge.
    /// Smaller drops only move fluid in or out of the body.
    pub disturb: f64,
    /// Metres. The same of an endless body, which has waves of its own.
    pub swell: f64,
    /// m^2/s. Flow below this does not keep a tile awake.
    pub still: f64,
    /// Seconds without flow before a tile sleeps.
    pub sleep_after: f64,
    /// Per second. How fast slow fluid that nothing drives loses its motion.
    pub settle: f32,
    /// Metres. Fluid this thin with none deeper beside it soaks away.
    pub film: f64,
    /// Metres per second a film loses to the ground. Zero keeps films.
    pub soak: f64,
    /// Metres per second that dry up of any liquid under the open, as fast as
    /// its [`Fluid::dries`](crate::Fluid::dries) says. Endless ones do not.
    pub dry: f64,
    pub air: AirSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            cell: CellSize::default(),
            steps_per_second: 30,
            flows: true,
            most_steps: 4,
            // Water in all of them takes most of a core.
            most_tiles: 2048,
            wake: 0.002,
            disturb: 0.02,
            swell: 0.1,
            still: 0.002,
            sleep_after: 1.0,
            settle: 1.0,
            film: 0.005,
            soak: 0.0002,
            dry: 0.0,
            air: AirSettings::default(),
        }
    }
}

/// [`Settings`] in the units a step works in.
#[derive(Clone, Copy)]
struct Limits {
    amount_per_depth: i64,
    wake: i32,
    disturb: i32,
    swell: i32,
    /// How far from an endless body's level its own swell hides what is left of a wave.
    calm: i32,
    /// Depth units a step through a face.
    still: i32,
    sleep_after: u32,
    film: i32,
    /// How far a level may stand above dry ground beside it before it spills:
    /// less would lie there as a film and soak away.
    spill: i32,
    /// Depth units a film loses each [`SOAK_EVERY`] steps.
    soak: i32,
}

/// Steps between looks for films.
const SOAK_EVERY: u64 = 16;

impl Limits {
    fn new(settings: &Settings) -> Self {
        let dt = 1.0 / f64::from(settings.steps_per_second.max(1));
        Self {
            amount_per_depth: settings.cell.amount_per_depth(),
            wake: depth(settings.wake).max(1),
            disturb: depth(settings.disturb).max(1),
            swell: depth(settings.swell).max(1),
            calm: depth(settings.swell / 4.0).max(1),
            still: (settings.still * dt / settings.cell.metres() * DEPTH_PER_METRE) as i32,
            sleep_after: (settings.sleep_after / dt).ceil() as u32,
            film: depth(settings.film),
            spill: depth(settings.wake).max(1) + if settings.soak > 0.0 { depth(settings.film) } else { 0 },
            soak: (settings.soak * dt * SOAK_EVERY as f64 * DEPTH_PER_METRE).ceil() as i32,
        }
    }
}

/// Where fluid went that is no longer in the world, and what came in.
#[derive(Clone, Debug, Default)]
pub struct Ledger {
    /// Came from outside, less what went there.
    pub given: Contents,
    /// Soaked into the ground.
    pub soaked: Contents,
    /// Dried up.
    pub dried: Contents,
    /// Had nowhere to go when an edit filled its place.
    pub buried: Contents,
    /// Gas that became too thin to matter and went with the wind.
    pub thinned: Contents,
    /// Burnt, and what that made.
    pub burnt: Contents,
    pub made: Contents,
}

pub struct World {
    settings: Settings,
    limits: Limits,
    fluids: Fluids,
    grid: Grid,
    steps: Steps,
    tiles: Vec<Option<Box<Tile>>>,
    free: Vec<u32>,
    by_key: HashMap<TileKey, u32>,
    /// The slots of the tiles that are stepped, in the order they woke.
    awake: Vec<u32>,
    /// The squares of bodies at rest.
    rests: HashMap<TileKey, Rest>,
    bodies: Vec<Option<Body>>,
    containers: Vec<Option<Container>>,
    ports: Vec<Option<Port>>,
    /// The squares whose tiles have solids in them.
    displaced: Vec<TileKey>,
    /// Squares a body filled as it was made and does not any more.
    changed: HashSet<TileKey>,
    /// Squares that are no longer what they were when [`World::stirred`] was
    /// last asked. Those in motion are not in it.
    stirred: HashSet<TileKey>,
    /// Tiles put back whose ground is not known yet.
    coming: BTreeMap<TileKey, SavedTile>,
    /// What of the seas was looked at.
    seas: sea::Seas,
    /// Where the seas are not.
    hollows: hollow::Hollows,
    /// What of the ground was read.
    known: Arc<known::Known>,
    air: Air,
    fires: fire::Fires,
    ledger: Ledger,
    /// Whether any two fluids may meet. While not, nothing looks for mixtures.
    mixing: bool,
    /// The one fluid of every tile and body while `mixing` is false.
    only: Option<FluidId>,
    taken: u64,
    /// Grows with every change of what fluid is where.
    changes: u64,
    /// Depth units that are to dry up and have not yet.
    drying: f64,
    /// Seconds not stepped yet.
    behind: f64,
    scratch: step::Scratch,
}

/// The step's constants, a fluid each: over the plane, and on each ball.
struct Steps {
    plane: Vec<Step>,
    balls: HashMap<BallId, Vec<Step>>,
}

impl Steps {
    fn on(&self, land: Land) -> &[Step] {
        match land.on_ball() {
            Some((ball, _)) => &self.balls[&ball],
            None => &self.plane,
        }
    }
}

fn steps(settings: &Settings, fluids: &Fluids, gravity: f64) -> Vec<Step> {
    let dt = 1.0 / f64::from(settings.steps_per_second.max(1));
    let cell = settings.cell.metres();
    let step = |fluid: &Fluid| Step::new(dt, cell, gravity, fluid.chezy, fluid.viscosity, settings.settle);
    fluids.iter().map(|(_, fluid)| step(fluid)).collect()
}

/// What a world holds and is stepping.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub tiles: usize,
    pub sheets: usize,
    pub awake: usize,
    pub squares_at_rest: usize,
}

impl World {
    pub fn new(settings: Settings, fluids: Fluids) -> Self {
        let air = Air::new(settings.air.clone());
        Self {
            limits: Limits::new(&settings),
            grid: Grid {
                cell: settings.cell,
                balls: BTreeMap::new(),
            },
            steps: Steps {
                plane: steps(&settings, &fluids, GRAVITY),
                balls: HashMap::new(),
            },
            settings,
            fluids,
            tiles: Vec::new(),
            free: Vec::new(),
            by_key: HashMap::new(),
            awake: Vec::new(),
            rests: HashMap::new(),
            bodies: Vec::new(),
            containers: Vec::new(),
            ports: Vec::new(),
            displaced: Vec::new(),
            changed: HashSet::new(),
            stirred: HashSet::new(),
            coming: BTreeMap::new(),
            seas: sea::Seas::default(),
            hollows: hollow::Hollows::default(),
            known: Arc::default(),
            air,
            fires: fire::Fires::default(),
            ledger: Ledger::default(),
            mixing: false,
            only: None,
            taken: 0,
            changes: 0,
            drying: 0.0,
            behind: 0.0,
            scratch: step::Scratch::default(),
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Goes by other rules from now on. The width of a column stays: a world
    /// of another is another world.
    pub fn set_settings(&mut self, settings: Settings) {
        self.settings = Settings {
            cell: self.settings.cell,
            ..settings
        };
        self.limits = Limits::new(&self.settings);
        self.air.set_settings(self.settings.air.clone());
        self.set_steps();
    }

    pub fn fluids(&self) -> &Fluids {
        &self.fluids
    }

    /// From now on there are these fluids: those it had, each under its id and
    /// maybe flowing or burning another way, and more after them.
    ///
    /// # Panics
    /// With fewer fluids, or a gas that is none any more: what is in the world
    /// would be of nothing.
    pub fn set_fluids(&mut self, fluids: Fluids) {
        for (id, old) in self.fluids.iter() {
            let now = fluids.get(id).map(|fluid| fluid.is_gas);
            assert_eq!(now, Some(old.is_gas), "{} is another fluid now", old.name);
        }
        self.fluids = fluids;
        self.set_steps();
    }

    fn set_steps(&mut self) {
        self.steps.plane = steps(&self.settings, &self.fluids, GRAVITY);
        for (id, ball) in &self.grid.balls {
            let steps = steps(&self.settings, &self.fluids, ball.gravity);
            self.steps.balls.insert(*id, steps);
        }
    }

    /// Gives the world a ball to have fluid on, or changes how strongly one
    /// pulls. The plane is always there. One of another size is another ball:
    /// whatever is on it goes ([`Self::remove_ball`]).
    pub fn set_ball(&mut self, id: BallId, radius: f64, gravity: f64) {
        let ball = Ball::new(radius, gravity, self.settings.cell);
        match self.ball(id) {
            Some(old) if *old == ball => return,
            Some(old) if old.radius != radius => self.remove_ball(id),
            _ => {}
        }
        self.grid.balls.insert(id, ball);
        self.air.set_ball(id, &ball);
        let steps = steps(&self.settings, &self.fluids, gravity);
        self.steps.balls.insert(id, steps);
    }

    /// Takes a ball out of the world, with the bodies and all fluid on it.
    pub fn remove_ball(&mut self, id: BallId) {
        let on_it = |land: Land| land.on_ball().is_some_and(|(on, _)| on == id);
        let whose = |body: &BodySpec| body.area.ball() == Some(id);
        let bodies: Vec<BodyId> = self
            .bodies()
            .filter(|body| self.spec(*body).is_some_and(whose))
            .collect();
        for body in bodies {
            self.remove_body(body);
        }
        let tiles = self.by_key.keys().chain(self.coming.keys()).copied();
        let squares: Vec<TileKey> = tiles.filter(|key| on_it(key.land)).collect();
        for key in squares {
            self.clear_square(key);
        }
        self.changed.retain(|key| !on_it(key.land));
        self.stirred.retain(|key| !on_it(key.land));
        self.displaced.retain(|key| !on_it(key.land));
        self.seas.retain(|key| !on_it(key.land));
        self.hollows.retain(|key| !on_it(key.land));
        self.known.retain(|land| !on_it(land));
        for (fluid, amount) in self.air.remove_ball(id).parts() {
            self.ledger.given.add(fluid, -amount);
        }
        self.fires.burning.retain(|place, _| !on_it(place.land));
        self.grid.balls.remove(&id);
        self.steps.balls.remove(&id);
    }

    pub fn ball(&self, id: BallId) -> Option<&Ball> {
        self.grid.ball(Land::face(id, 0))
    }

    pub fn balls(&self) -> impl Iterator<Item = (BallId, &Ball)> {
        self.grid.balls.iter().map(|(id, ball)| (*id, ball))
    }

    /// The columns whose middle is in an area. It looks at every column of the
    /// squares around it, so it is for areas the size of a boat.
    pub fn columns_in(&self, area: &Area) -> impl Iterator<Item = Cell> + use<'_> {
        let squares = self.grid.squares(area, 0, usize::MAX).unwrap_or_default();
        squares.into_iter().flat_map(TileKey::cells).filter({
            let holds = self.grid.holds(area);
            move |cell| holds(*cell)
        })
    }

    pub fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    /// Steps taken since the world was made.
    pub fn steps_taken(&self) -> u64 {
        self.taken
    }

    /// Grows whenever fluid may have moved, so that whoever draws the world
    /// knows when to look.
    pub fn revision(&self) -> u64 {
        self.changes
    }

    /// Runs the steps that `seconds` more of the host's time are due, and
    /// returns how many.
    pub fn advance(&mut self, seconds: f64, terrain: &dyn Terrain) -> u32 {
        if !self.settings.flows {
            return 0;
        }
        let dt = 1.0 / f64::from(self.settings.steps_per_second.max(1));
        self.behind += seconds.max(0.0);
        let due = (self.behind / dt) as u32;
        let steps = due.min(self.settings.most_steps);
        self.behind = if due > steps {
            0.0
        } else {
            self.behind - f64::from(steps) * dt
        };
        for _ in 0..steps {
            self.step(terrain);
        }
        steps
    }

    /// Seconds until enough time went by for the next step: how far behind
    /// now a picture is that glides from one step to the next.
    pub fn until_next_step(&self) -> f64 {
        (1.0 / f64::from(self.settings.steps_per_second.max(1)) - self.behind).max(0.0)
    }

    pub fn stats(&self) -> Stats {
        Stats {
            tiles: self.by_key.len(),
            sheets: self.tiles.iter().flatten().map(|tile| tile.sheets.len()).sum(),
            awake: self.awake.len(),
            squares_at_rest: self.rests.len(),
        }
    }

    /// Whether fluid runs into no further square ([`Settings::most_tiles`]).
    pub fn is_full(&self) -> bool {
        self.by_key.len() >= self.settings.most_tiles
    }

    /// Every fluid in the world and its accounts, less what came in. Each is
    /// zero: anything else is a bug.
    pub fn balance(&self) -> Contents {
        let mut sum = Contents::default();
        for tile in self.tiles.iter().flatten() {
            tile.for_each_fluid(|fluid, units| sum.add(fluid, Amount(units * self.limits.amount_per_depth)));
        }
        for tile in self.coming.values() {
            tile.for_each_fluid(|fluid, units| sum.add(fluid, Amount(units * self.limits.amount_per_depth)));
        }
        for body in self.bodies.iter().flatten() {
            sum.add_all(&body.contents);
        }
        for container in self.containers.iter().flatten() {
            sum.add_all(&container.contents);
        }
        sum.add_all(&self.air.contents());
        sum.add_all(&self.ledger.thinned);
        sum.add_all(&self.ledger.soaked);
        sum.add_all(&self.ledger.dried);
        sum.add_all(&self.ledger.buried);
        sum.add_all(&self.ledger.burnt);
        for (fluid, amount) in self.ledger.given.parts().chain(self.ledger.made.parts()) {
            sum.add(fluid, -amount);
        }
        sum
    }

    /// All of a fluid that lies on the ground.
    pub fn on_ground(&self, fluid: FluidId) -> Amount {
        let mut units = 0;
        for tile in self.tiles.iter().flatten() {
            tile.for_each_fluid(|own, more| units += if own == fluid { more } else { 0 });
        }
        let at_rest = self
            .bodies
            .iter()
            .flatten()
            .map(|body| body.contents.amount(fluid))
            .sum::<Amount>();
        at_rest + Amount(units * self.limits.amount_per_depth)
    }

    /// What the tiles hold, in all.
    pub fn in_tiles(&self) -> Amount {
        let mut units = 0;
        for tile in self.tiles.iter().flatten() {
            tile.for_each_fluid(|_, more| units += more);
        }
        Amount(units * self.limits.amount_per_depth)
    }

    /// Notes that `fluid` is about to be in a tile or a body.
    fn meet(&mut self, fluid: FluidId) {
        match self.only {
            None => self.only = Some(fluid),
            Some(only) if only != fluid => self.mixing = true,
            Some(_) => {}
        }
    }

    fn touch(&mut self) -> u64 {
        self.changes += 1;
        self.changes
    }

    fn tile(&self, slot: u32) -> &Tile {
        self.tiles[slot as usize].as_ref().expect("a slot in use")
    }

    fn tile_mut(&mut self, slot: u32) -> &mut Tile {
        self.tiles[slot as usize].as_mut().expect("a slot in use")
    }

    fn body(&self, id: BodyId) -> Option<&Body> {
        self.bodies.get(id.0 as usize)?.as_ref()
    }

    fn body_mut(&mut self, id: BodyId) -> Option<&mut Body> {
        self.bodies.get_mut(id.0 as usize)?.as_mut()
    }

    /// The tiles in use, for whoever draws or saves them.
    pub fn tiles(&self) -> impl Iterator<Item = TileView<'_>> {
        self.tiles.iter().flatten().map(|tile| TileView { tile })
    }

    pub fn tile_at(&self, key: TileKey) -> Option<TileView<'_>> {
        self.by_key.get(&key).map(|&slot| TileView { tile: self.tile(slot) })
    }

    /// Every body there is.
    pub fn bodies(&self) -> impl Iterator<Item = BodyId> + '_ {
        let bodies = self.bodies.iter().enumerate();
        bodies.filter_map(|(id, body)| body.as_ref().map(|_| BodyId(id as u32)))
    }

    /// What a body was made from.
    pub fn spec(&self, body: BodyId) -> Option<&BodySpec> {
        self.body(body).map(|body| &body.spec)
    }

    /// The resting squares of a body.
    pub fn squares(&self, body: BodyId) -> impl Iterator<Item = TileKey> + '_ {
        self.body(body)
            .into_iter()
            .flat_map(|body| body.squares.iter().copied())
    }

    /// A body's level in metres.
    pub fn level(&self, body: BodyId) -> Option<f64> {
        self.body(body).map(|body| crate::units::metres(body.level))
    }

    /// What a body holds in its resting squares.
    pub fn body_contents(&self, body: BodyId) -> Option<&Contents> {
        self.body(body).map(|body| &body.contents)
    }
}

/// One tile, to read.
#[derive(Clone, Copy)]
pub struct TileView<'a> {
    tile: &'a Tile,
}

/// A column of a tile that holds fluid, in depth units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WetColumn {
    /// The column in the tile, from 0.
    pub i: usize,
    pub j: usize,
    pub sheet: usize,
    pub floor: i32,
    pub surface: i32,
}

impl<'a> TileView<'a> {
    pub fn key(&self) -> TileKey {
        self.tile.key
    }

    /// Changes whenever the tile's fluid or ground does.
    pub fn revision(&self) -> u64 {
        self.tile.revision
    }

    pub fn is_awake(&self) -> bool {
        self.tile.awake
    }

    pub fn sheets(&self) -> usize {
        self.tile.sheets.len()
    }

    pub fn wet_columns(self) -> impl Iterator<Item = WetColumn> + 'a {
        self.tile.sheets.iter().enumerate().flat_map(|(index, sheet)| {
            (0..N * N).filter_map(move |c| {
                let (i, j) = (c % N, c / N);
                let cell = crate::kernel::at(i + 1, j + 1);
                (sheet.depth[cell] > 0).then(|| WetColumn {
                    i,
                    j,
                    sheet: index,
                    floor: sheet.floor[cell],
                    surface: sheet.top(cell),
                })
            })
        })
    }
}
