//! The fluid world with everything the level put in it.
//!
//! [`Shared`] is what the game thread and the fluid thread both hold. The
//! game thread leaves changes in the inbox, which costs it nothing; the fluid
//! thread ([`run`]) takes them in, steps, and leaves readings and events. A
//! script that moves fluid does it at once, under the same lock as a step, so
//! what it is told moved has moved. The lock is let go between steps.

use std::collections::{BTreeMap, HashMap};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use editor_task_queue::TaskContext;
use fluids_sim::{
    AirSample, Amount, Area, Ball, BallId, Block, BodyId, BodySpec, ContainerId, Contents, End, Filled, FluidId, Hull,
    Place, PortId, Saved, Settings, Spot, Supply, World,
};
use glam::{DVec3, Vec3};
use parking_lot::{Condvar, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard};
use pulsar_liquids::Solid;
use pulsar_scenedb::Entity;

use crate::fluids;
use crate::globes::Globes;
use crate::ground::{Ground, Source};
use crate::hulls::hull;
use crate::kept::{self, Part, State};
use crate::liquids::{Sea, Squares};
use crate::online::{Follower, Heard, Ids, Teller};
use crate::picture::{Painter, Picture};
use crate::rules::Rules;
use crate::seas::Shores;

/// Events kept for a game that does not collect them.
const MOST_EVENTS: usize = 10_000;
/// Metres above the surface a sensor surfaces at. It goes under at the
/// surface itself: a ripple is not an event.
const SURFACED: f64 = 0.02;
/// Metres a saved body may be off its component and still be its own: a place
/// is worked out again when the level loads.
const SAME_PLACE: f64 = 1.0e-3;
/// How long the game's thread waits for a step before it leaves what players
/// are to be told for the next time.
const PATIENCE: Duration = Duration::from_micros(300);
/// Failures after which the fluid stays still.
const MOST_FAILURES: u32 = 3;

/// Metres around who looks at the level in which caves under a sea are looked
/// at, to be drawn dry where they are.
const SEEN: f64 = 96.0;
/// How long the ground of caves is read for before a step, a square more at the
/// most.
const LOOKS_FOR_CAVES: Duration = Duration::from_millis(8);

/// Metres around what gives gas in which it is known where doors are before
/// there is any.
const NEAR: f64 = 8.0;
/// Steps between two looks at the doors.
const DOORS_EVERY: u64 = 3;
/// Steps between two times a flame lights what burns.
const LIGHT_EVERY: u64 = 10;

/// What a component puts in the fluid world.
#[derive(Clone, Debug, PartialEq)]
pub enum Thing {
    Body(BodySpec),
    Port {
        from: Point,
        to: Point,
        /// Cubic metres a second.
        rate: f64,
    },
    Container {
        /// The object it is on.
        owner: Entity,
        capacity: Amount,
        /// What goes into it ([`fluids::those`]).
        takes: String,
        /// What it holds when it is placed.
        holds: Contents,
    },
    Sensor {
        owner: Entity,
        at: Spot,
        /// The part of the air a gas is that is told of.
        gas_from: f32,
    },
    /// Gas that is there when play begins, between two heights.
    Gas {
        gas: FluidId,
        area: Area,
        heights: [f64; 2],
    },
    /// It lights what burns there.
    Flame {
        at: Spot,
        radius: f64,
    },
}

impl Thing {
    /// Whether it is the same as another, and in the same place as near as a
    /// place on a planet that moves can be worked out again.
    pub(crate) fn is_same(&self, other: &Self, globes: &Globes) -> bool {
        let near = |a: Spot, b: Spot| a.land == b.land && (0..3).all(|axis| is_near(a.at[axis], b.at[axis]));
        let at = |a: Place, b: Place| near(a.at, b.at) && a.radius == b.radius;
        let same_end = |a: &Point, b: &Point| match (a, b) {
            (Point::Ground(a), Point::Ground(b)) => at(*a, *b),
            (Point::Air(a, gas), Point::Air(b, other)) => at(*a, *b) && gas == other,
            (Point::Object(a, place, gas), Point::Object(b, there, other)) => {
                a == b && at(*place, *there) && gas == other
            }
            _ => a == b,
        };
        match (self, other) {
            (Self::Body(a), Self::Body(b)) => is_same(a, b, |ball| globes.get(ball).map(|globe| &globe.ball)),
            (
                Self::Port { from, to, rate },
                Self::Port {
                    from: a,
                    to: b,
                    rate: other,
                },
            ) => same_end(from, a) && same_end(to, b) && rate == other,
            (
                Self::Sensor { owner, at, gas_from },
                Self::Sensor {
                    owner: other,
                    at: b,
                    gas_from: from,
                },
            ) => owner == other && near(*at, *b) && gas_from == from,
            (Self::Flame { at, radius }, Self::Flame { at: b, radius: other }) => near(*at, *b) && radius == other,
            _ => self == other,
        }
    }
}

/// An end of a port or a transfer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Point {
    /// Outside the world, where there is no end of this fluid.
    Outside(FluidId),
    Ground(Place),
    /// The air there: what is taken from it is this gas, or any.
    Air(Place, Option<FluidId>),
    /// The container on an object, or when it has none the ground there, or
    /// the air for one of these gases.
    Object(Entity, Place, Option<Option<FluidId>>),
    /// A container component.
    Container(Entity),
    /// The container on an object.
    ContainerOf(Entity),
}

enum Placed {
    Body(BodyId),
    /// A lake that is not the world's yet.
    Lake(Shores),
    Port(PortId),
    Container(ContainerId),
    Sensor {
        under: bool,
        /// The gases there it told of.
        gases: Vec<FluidId>,
    },
    Gas {
        /// It is not in the air yet.
        due: bool,
    },
    Flame,
}

/// What a component can be asked without waiting for the fluid world.
#[derive(Clone, Debug)]
pub enum Reading {
    Container {
        capacity: Amount,
        contents: Contents,
    },
    /// What is in the column at the sensor, and in the air there if any gas is
    /// near.
    Sensor(Option<Felt>, Option<AirSample>),
}

/// The fluid at a point.
#[derive(Clone, Copy, Debug)]
pub struct Felt {
    pub fluid: FluidId,
    /// Metres under its surface; negative above.
    pub under: f64,
    /// Metres a second, in the world.
    pub flow: Vec3,
}

/// What came to a sensor or left it.
#[derive(Clone, Copy, Debug)]
pub struct Crossing {
    pub owner: Entity,
    pub sensor: Entity,
    pub what: Sensed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sensed {
    Submerged,
    Surfaced,
    GasCame(FluidId),
    GasLeft(FluidId),
}

pub struct Simulation {
    world: World,
    rules: Rules,
    /// The fluids the world knows are those as of this ([`fluids::changes`]).
    fluids: u64,
    ground: Ground,
    /// By the component's bits, so that every run places them in one order.
    things: BTreeMap<u64, (Entity, Thing, Placed)>,
    /// The container on an object.
    containers: HashMap<Entity, ContainerId>,
    /// Bodies that came back with a saved game, until their components claim
    /// them.
    unclaimed: Vec<BodyId>,
    /// It is a saved world, and the components of the level are being placed:
    /// the air has the gas they begin with.
    came_back: bool,
    /// What floats or stands in the fluid.
    hulls: Vec<Hull>,
    /// From where the level is looked at.
    eyes: Vec<Spot>,
    /// The level's air. None: it is still.
    air: Option<pulsar_air::Air>,
    /// A step failed halfway: the world is made again before the next.
    broken: bool,
    /// Times the world was made again: its revisions start over.
    rebuilt: u32,
    failures: u32,
    /// How the server's fluid is, on a player's machine.
    follower: Follower,
    /// It was said that the fluid stopped spreading ([`World::is_full`]).
    told_full: bool,
}

impl Default for Simulation {
    fn default() -> Self {
        Self {
            fluids: fluids::changes(),
            world: new_world(&Rules::default()),
            rules: Rules::default(),
            ground: Ground::default(),
            things: BTreeMap::new(),
            containers: HashMap::new(),
            unclaimed: Vec::new(),
            came_back: false,
            hulls: Vec::new(),
            eyes: Vec::new(),
            air: None,
            broken: false,
            rebuilt: 0,
            failures: 0,
            follower: Follower::default(),
            told_full: false,
        }
    }
}

fn new_world(rules: &Rules) -> World {
    World::new(rules.world.clone(), fluids::all())
}

fn is_near(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= SAME_PLACE
}

/// Whether two bodies are the same one.
pub(crate) fn is_same<'a>(a: &BodySpec, b: &BodySpec, ball: impl FnOnce(BallId) -> Option<&'a Ball>) -> bool {
    let all_near = |a: &[f64], b: &[f64]| a.iter().zip(b).all(|(a, b)| is_near(*a, *b));
    let same_area = match (&a.area, &b.area) {
        (Area::Flat { min, max }, Area::Flat { min: low, max: high }) => all_near(min, low) && all_near(max, high),
        (
            Area::Round {
                ball: on,
                middle,
                along,
                half,
            },
            Area::Round {
                ball: other,
                middle: there,
                along: way,
                half: wide,
            },
        ) => {
            // The ways are of unit length: what they reach is metres.
            let far = ball(*on).map_or(1.0, |ball| ball.radius);
            // All the way round is no farther than round.
            let long = half[0].max(half[1]).min(far * std::f64::consts::PI);
            let reach = |way: &[f64; 3], metres: f64| way.map(|part| part * metres);
            on == other
                && all_near(&reach(middle, far), &reach(there, far))
                && all_near(&reach(along, long), &reach(way, long))
                && all_near(half, wide)
        }
        _ => false,
    };
    (a.fluid, a.supply) == (b.fluid, b.supply) && same_area && all_near(&[a.bottom, a.level], &[b.bottom, b.level])
}

impl Simulation {
    pub fn world(&self) -> &World {
        &self.world
    }

    /// Goes by other rules from now on. With columns of another width, or when
    /// fluid begins or ceases to flow, it is another world, with every body
    /// full.
    fn set_rules(&mut self, rules: Rules) {
        let made = |settings: &Settings| (settings.cell, settings.flows);
        let is_other = made(&rules.world) != made(self.world.settings());
        self.world.set_settings(rules.world.clone());
        self.rules = rules;
        if is_other {
            self.rebuild(None);
        }
    }

    /// Tells the world of fluids that are new, or flow another way now.
    fn learn_fluids(&mut self) {
        let changes = fluids::changes();
        if std::mem::replace(&mut self.fluids, changes) != changes {
            self.world.set_fluids(fluids::all());
            for (_, thing, placed) in self.things.values() {
                if let (Thing::Container { takes, .. }, Placed::Container(container)) = (thing, placed) {
                    self.world.set_takes(*container, fluids::those(takes));
                }
            }
        }
    }

    fn take_in(
        &mut self,
        changes: Vec<(Entity, Option<Thing>)>,
        sources: Option<Vec<Source>>,
        globes: Option<Arc<Globes>>,
    ) {
        if let Some(globes) = &globes {
            self.set_balls(globes);
        }
        if sources.is_some() || globes.is_some() {
            self.ground.set(sources, globes);
        }
        let dug = self.ground.changes(self.world.settings().cell);
        if !dug.is_empty() {
            self.look_at_shores_again();
        }
        self.world.ground_changed(&dug, &self.ground);
        if changes.is_empty() {
            return;
        }
        for (id, thing) in changes {
            self.change(id, thing);
        }
        self.connect();
    }

    /// Gives the world the balls that the level's planets are now.
    fn set_balls(&mut self, globes: &Globes) {
        let before = self.ground.globes().clone();
        let goes = |id: BallId, ball: &Ball| match globes.get(id) {
            Some(globe) => globe.ball.radius != ball.radius,
            // One that was saved, and is not here yet, stays.
            None => before.get(id).is_some(),
        };
        let gone: Vec<BallId> = {
            let balls = self.world.balls();
            balls.filter(|(id, ball)| goes(*id, ball)).map(|(id, _)| id).collect()
        };
        for id in &gone {
            self.world.remove_ball(*id);
        }
        let mut came = Vec::new();
        for globe in globes.all() {
            if self.world.ball(globe.id).is_none() || before.get(globe.id).is_none() {
                came.push(globe.id);
            }
            self.world.set_ball(globe.id, globe.ball.radius, globe.ball.gravity);
        }
        if !gone.is_empty() {
            // Their bodies went with them.
            let on_it = |thing: &Thing| matches!(thing, Thing::Body(spec) if spec.area.ball().is_some_and(|ball| gone.contains(&ball)));
            let bodies = self.things.extract_if(.., |_, (_, thing, _)| on_it(thing));
            for (_, (id, thing, _)) in bodies.collect::<Vec<_>>() {
                let Thing::Body(spec) = &thing else { continue };
                if spec.area.ball().is_some_and(|ball| self.world.ball(ball).is_some()) {
                    self.place(id, thing, None);
                }
            }
        }
        self.follower.balls_came(&mut self.world, &self.ground, &came);
    }

    fn change(&mut self, id: Entity, thing: Option<Thing>) {
        // A container keeps what it holds, and a sensor what it told.
        match (self.things.get_mut(&id.bits()), &thing) {
            (Some((_, old, Placed::Container(container))), Some(Thing::Container { capacity, takes, .. })) => {
                self.world.set_capacity(*container, *capacity);
                self.world.set_takes(*container, fluids::those(takes));
                *old = thing.expect("matched above");
                return;
            }
            (Some((_, old @ Thing::Sensor { .. }, _)), Some(Thing::Sensor { .. }))
            | (Some((_, old @ Thing::Port { .. }, _)), Some(Thing::Port { .. }))
            // Gas that is out stays out: none comes with a move.
            | (Some((_, old @ Thing::Gas { .. }, _)), Some(Thing::Gas { .. }))
            | (Some((_, old @ Thing::Flame { .. }, _)), Some(Thing::Flame { .. })) => {
                *old = thing.expect("matched above");
                return;
            }
            _ => {}
        }
        match self.things.remove(&id.bits()) {
            Some((_, _, Placed::Body(body))) => drop(self.world.remove_body(body)),
            Some((_, _, Placed::Port(port))) => self.world.remove_port(port),
            Some((_, _, Placed::Container(container))) => drop(self.world.remove_container(container)),
            Some((_, _, Placed::Sensor { .. } | Placed::Lake(_) | Placed::Gas { .. } | Placed::Flame)) | None => {}
        }
        if let Some(thing) = thing {
            self.place(id, thing, None);
        }
    }

    /// Puts a thing in the world, a container with what it `holds` if that is
    /// known.
    fn place(&mut self, id: Entity, thing: Thing, holds: Option<Contents>) {
        let placed = match &thing {
            Thing::Body(spec) => {
                let ball = |ball| self.world.ball(ball);
                let is_its = |id: &BodyId| self.world.spec(*id).is_some_and(|saved| is_same(saved, spec, ball));
                match self.unclaimed.iter().position(is_its) {
                    Some(saved) => Placed::Body(self.unclaimed.swap_remove(saved)),
                    None => match Shores::of(spec, &self.world) {
                        Some(shores) => Placed::Lake(shores),
                        None => Placed::Body(self.world.add_body(spec.clone(), &self.ground)),
                    },
                }
            }
            // `connect` opens it.
            Thing::Port { .. } => {
                let nowhere = End::Outside(FluidId(0));
                Placed::Port(self.world.add_port(nowhere, nowhere, 0.0))
            }
            Thing::Container {
                capacity,
                takes,
                holds: at_first,
                ..
            } => {
                let container = self.world.add_container(*capacity);
                for (fluid, amount) in holds.unwrap_or_else(|| at_first.clone()).parts() {
                    self.world
                        .transfer(End::Outside(fluid), End::Container(container), amount, &self.ground);
                }
                self.world.set_takes(container, fluids::those(takes));
                Placed::Container(container)
            }
            Thing::Sensor { .. } => Placed::Sensor {
                under: false,
                gases: Vec::new(),
            },
            Thing::Gas { .. } => Placed::Gas { due: !self.came_back },
            Thing::Flame { .. } => Placed::Flame,
        };
        self.things.insert(id.bits(), (id, thing, placed));
    }

    /// Takes over the lakes that turn out to stay where they are.
    fn take_lakes(&mut self) {
        for (_, thing, placed) in self.things.values_mut() {
            if let (Thing::Body(spec), Placed::Lake(shores)) = (thing, &mut *placed)
                && shores.look(spec, &self.world, &self.ground)
            {
                *placed = Placed::Body(self.world.add_body(spec.clone(), &self.ground));
            }
        }
    }

    /// Lets out the gas that the level begins with, where the ground is known.
    fn let_gas_out(&mut self) {
        for (_, thing, placed) in self.things.values_mut() {
            let (Thing::Gas { gas, area, heights }, Placed::Gas { due }) = (thing, placed) else {
                continue;
            };
            // Walls may still be loading: without them it would be all over.
            if !*due || !self.ground.is_under(area, self.world.settings().cell) {
                continue;
            }
            match self.world.fill_air(area, *heights, *gas, &self.ground) {
                Filled::NotYet => {}
                Filled::With(_) => *due = false,
                Filled::TooLarge => {
                    *due = false;
                    tracing::warn!(
                        "a body of {} is too large to be one: gas is for rooms and streets",
                        fluids::name(*gas)
                    );
                }
            }
        }
    }

    /// What moves and is solid where gas is, or may soon be.
    fn look_at_doors(&mut self) {
        // As often as the air moves.
        if !self.world.steps_taken().is_multiple_of(DOORS_EVERY) {
            return;
        }
        let mut blocks: Vec<Block> = self.world.air().map(|brick| brick.block()).collect();
        let near = |place: Spot| Block {
            land: place.land,
            min: place.at.map(|along| along - NEAR),
            max: place.at.map(|along| along + NEAR),
        };
        for (_, thing, _) in self.things.values() {
            match thing {
                Thing::Port {
                    to: Point::Air(place, _) | Point::Object(_, place, Some(_)),
                    ..
                } => {
                    blocks.push(near(place.at));
                }
                Thing::Flame { at, .. } => blocks.push(near(*at)),
                _ => {}
            }
        }
        let doors = self.ground.doors(blocks);
        self.world.set_doors(doors, &self.ground);
    }

    /// Lights what burns at the level's flames.
    fn light(&mut self) {
        if !self.world.steps_taken().is_multiple_of(LIGHT_EVERY) {
            return;
        }
        for (_, thing, _) in self.things.values() {
            if let Thing::Flame { at, radius } = thing
                && *radius >= 0.0
            {
                self.world.ignite(*at, *radius, &self.ground);
            }
        }
    }

    /// The ground is another: it may hold those that it did not.
    fn look_at_shores_again(&mut self) {
        for (_, thing, placed) in self.things.values_mut() {
            if let (Thing::Body(spec), Placed::Lake(shores @ Shores::Open)) = (thing, &mut *placed)
                && let Some(anew) = Shores::of(spec, &self.world)
            {
                *shores = anew;
            }
        }
    }

    /// Takes over the lakes that the server says it has.
    fn take_lakes_of(&mut self, heard: &[Heard]) {
        let bodies: Vec<&BodySpec> = heard.iter().filter_map(Heard::spec).collect();
        for (_, thing, placed) in self.things.values_mut() {
            if let (Thing::Body(spec), Placed::Lake(_)) = (thing, &*placed)
                && bodies
                    .iter()
                    .any(|body| is_same(body, spec, |ball| self.world.ball(ball)))
            {
                *placed = Placed::Body(self.world.add_body(spec.clone(), &self.ground));
            }
        }
    }

    /// Points every port at the containers there are now.
    fn connect(&mut self) {
        self.containers = self
            .things
            .values()
            .filter_map(|(_, thing, placed)| match (thing, placed) {
                (Thing::Container { owner, .. }, Placed::Container(container)) => Some((*owner, *container)),
                _ => None,
            })
            .collect();
        let ports: Vec<_> = self
            .things
            .values()
            .filter_map(|(_, thing, placed)| match (thing, placed) {
                (Thing::Port { from, to, rate }, Placed::Port(port)) => Some((*port, *from, *to, *rate)),
                _ => None,
            })
            .collect();
        for (port, from, to, rate) in ports {
            match (self.end(from), self.end(to)) {
                (Some(from), Some(to)) => self.world.set_port(port, from, to, rate),
                _ => self
                    .world
                    .set_port(port, End::Outside(FluidId(0)), End::Outside(FluidId(0)), 0.0),
            }
        }
    }

    fn end(&self, point: Point) -> Option<End> {
        Some(match point {
            Point::Outside(fluid) => End::Outside(fluid),
            Point::Ground(place) => End::Place(place),
            Point::Air(place, gas) => End::Air(place, gas),
            Point::Object(owner, place, gas) => match (self.containers.get(&owner), gas) {
                (Some(container), _) => End::Container(*container),
                (None, Some(gas)) => End::Air(place, gas),
                (None, None) => End::Place(place),
            },
            Point::ContainerOf(owner) => End::Container(*self.containers.get(&owner)?),
            Point::Container(id) => match self.things.get(&id.bits())?.2 {
                Placed::Container(container) => End::Container(container),
                _ => return None,
            },
        })
    }

    /// A step of `seconds`, with room for what stands in the fluid. How deep
    /// that is follows the fluid, so it is measured again for each.
    fn step(&mut self, seconds: f64) {
        self.take_lakes();
        if !self.rules.world.flows {
            return;
        }
        self.let_gas_out();
        self.look_at_doors();
        self.light();
        self.world.see(&self.eyes, SEEN);
        self.world.displace(&self.hulls, &self.ground);
        self.world.advance(seconds, &self.ground);
        if self.world.is_full() && !self.told_full {
            self.told_full = true;
            tracing::warn!(
                "fluid moves in {} squares, the most there may be: it spreads no further until \
                 some of them come to rest or dry up",
                self.world.stats().tiles
            );
        }
        self.follower.look(&mut self.world, &self.ground);
    }

    /// Takes in what the server said of its fluid.
    fn hear(&mut self, heard: Vec<Heard>) {
        for heard in &heard {
            if let Heard::Container(id, holds) = heard
                && let Some((_, _, Placed::Container(container))) = self.things.get(&id.bits())
            {
                self.world.fill_container(*container, holds.clone());
            }
        }
        self.take_lakes_of(&heard);
        self.follower.hear(&mut self.world, &self.ground, heard);
    }

    /// Makes the fluid world again, as it was `saved` or with its bodies full
    /// and nothing flowing. Containers have what they held.
    fn rebuild(&mut self, saved: Option<Saved>) {
        let old = std::mem::replace(&mut self.world, new_world(&self.rules));
        self.unclaimed.clear();
        self.came_back = saved.is_some();
        self.feel_wind();
        if let Some(saved) = saved {
            let ids = self.world.restore(saved, &self.ground).into_values();
            // They claim theirs in the order they were made in.
            self.unclaimed.extend(ids);
        }
        for globe in self.ground.globes().all() {
            self.world.set_ball(globe.id, globe.ball.radius, globe.ball.gravity);
        }
        for (id, thing, placed) in std::mem::take(&mut self.things).into_values() {
            let holds = match placed {
                Placed::Container(container) => old.container(container).cloned(),
                _ => None,
            };
            self.place(id, thing, holds);
        }
        self.connect();
        self.follower.start_over(&mut self.world, &self.ground);
        self.broken = false;
        self.rebuilt += 1;
    }

    /// Lets the level's wind blow on the gas, on its planets too.
    fn feel_wind(&mut self) {
        let (air, globes) = (self.air, self.ground.globes().clone());
        self.world.set_winds(Box::new(move |ball, point| {
            let Some(air) = air else {
                return [0.0; 3];
            };
            // (On the plane up is the third axis, in the world the second.)
            let [x, y, z] = point;
            let Some(ball) = ball else {
                let wind = air.at(DVec3::new(x, z, y));
                return [wind.x, wind.z, wind.y].map(f64::from);
            };
            let Some(globe) = globes.get(ball) else {
                return [0.0; 3];
            };
            let wind = air.at(globe.place.to_world(DVec3::from_array(point)));
            (globe.place.rotation.inverse() * wind.as_dvec3()).to_array()
        }));
    }

    /// Lets go of what was saved and is of nothing in the level.
    fn all_placed(&mut self) {
        self.came_back = false;
        for body in std::mem::take(&mut self.unclaimed) {
            self.world.remove_body(body);
        }
        let globes = self.ground.globes();
        let balls = self.world.balls().map(|(id, _)| id);
        #[expect(
            clippy::needless_collect,
            reason = "the loop removes from the world the balls are read from"
        )]
        for id in balls.filter(|id| globes.get(*id).is_none()).collect::<Vec<_>>() {
            self.world.remove_ball(id);
        }
    }

    /// The world's parts for a saved game, those of `before` where nothing
    /// changed.
    pub(crate) fn parts(&self, before: &BTreeMap<Part, State>) -> BTreeMap<Part, State> {
        kept::parts(&self.world, self.rebuilt, before)
    }

    /// The seas in the world.
    fn seas(&self) -> impl Iterator<Item = Sea> {
        self.things
            .values()
            .filter_map(|(object, thing, placed)| match (thing, placed) {
                (Thing::Body(spec), Placed::Body(_)) if spec.supply == Supply::Sea => Some(Sea {
                    object: *object,
                    area: spec.area,
                    level: spec.level,
                }),
                _ => None,
            })
    }

    /// It starts again, if it may.
    fn fail(&mut self) {
        self.broken = true;
        self.failures += 1;
        if self.failures < MOST_FAILURES {
            tracing::error!("the fluid simulation failed: it starts again with every body full");
        } else {
            tracing::error!("the fluid simulation failed {MOST_FAILURES} times: fluids stay still");
        }
    }

    /// The object of each sea.
    fn sea_objects(&self) -> HashMap<BodyId, Entity> {
        let bodies = self
            .things
            .values()
            .filter_map(|(object, thing, placed)| match (thing, placed) {
                (Thing::Body(spec), Placed::Body(body)) if spec.supply == Supply::Sea => Some((*body, *object)),
                _ => None,
            });
        bodies.collect()
    }

    /// Tells what containers hold and sensors see.
    fn read(
        &mut self,
        readings: &mut HashMap<Entity, Reading>,
        poured: &mut HashMap<Entity, Contents>,
        mut crossed: impl FnMut(Crossing),
    ) {
        let before = std::mem::take(readings);
        for (id, thing, placed) in self.things.values_mut() {
            let reading = match (thing, placed) {
                (Thing::Container { capacity, holds, .. }, Placed::Container(container)) => {
                    let contents = self.world.container(*container).cloned().unwrap_or_default();
                    let was = match before.get(id) {
                        Some(Reading::Container { contents, .. }) => contents,
                        _ => holds,
                    };
                    if *was != contents {
                        poured.insert(*id, contents.clone());
                    }
                    Reading::Container {
                        capacity: *capacity,
                        contents,
                    }
                }
                (Thing::Sensor { owner, at, gas_from }, Placed::Sensor { under, gases }) => {
                    let mut crossed = |what| {
                        crossed(Crossing {
                            owner: *owner,
                            sensor: *id,
                            what,
                        });
                    };
                    let globes = self.ground.globes();
                    let felt = self.world.sample(*at).map(|sample| Felt {
                        fluid: sample.fluid,
                        under: sample.under,
                        flow: globes.along(*at, sample.velocity).as_vec3(),
                    });
                    let depth = felt.map_or(f64::NEG_INFINITY, |felt| felt.under);
                    let now = depth > if *under { -SURFACED } else { 0.0 };
                    if now != *under {
                        *under = now;
                        crossed(if now { Sensed::Submerged } else { Sensed::Surfaced });
                    }
                    let air = self.world.air_at(*at);
                    let part_of = |gas: FluidId| {
                        let mut parts = air.iter().flat_map(|air| &air.parts);
                        parts.find(|(other, _)| *other == gas).map_or(0.0, |(_, part)| *part)
                    };
                    gases.retain(|gas| {
                        let stays = part_of(*gas) >= 0.5 * *gas_from;
                        if !stays {
                            crossed(Sensed::GasLeft(*gas));
                        }
                        stays
                    });
                    for (gas, part) in air.iter().flat_map(|air| &air.parts) {
                        if part >= gas_from && !gases.contains(gas) {
                            gases.push(*gas);
                            crossed(Sensed::GasCame(*gas));
                        }
                    }
                    Reading::Sensor(felt, air)
                }
                _ => continue,
            };
            readings.insert(*id, reading);
        }
    }
}

#[derive(Default)]
struct Inbox {
    rules: Option<Rules>,
    /// The world as it was saved, to begin with.
    saved: Option<Saved>,
    /// Every component there is of the level has been placed: what was saved
    /// of others goes.
    all_placed: bool,
    changes: Vec<(Entity, Option<Thing>)>,
    sources: Option<Vec<Source>>,
    globes: Option<Arc<Globes>>,
    solids: Option<Vec<Solid>>,
    eyes: Option<Vec<Spot>>,
    /// None: it is what it was.
    air: Option<Option<pulsar_air::Air>>,
    /// What the server said.
    heard: Vec<Heard>,
    /// Game time not simulated yet, in seconds.
    seconds: f64,
    /// All the game time there was.
    now: f64,
    /// Frames handed over.
    frames: u64,
    stop: bool,
}

#[derive(Default)]
pub struct Shared {
    /// Taken after `simulation` when both are.
    inbox: Mutex<Inbox>,
    wake: Condvar,
    /// Written while a step is made, and only read while its picture is: that
    /// takes longer, and physics asks for the water all the while.
    simulation: RwLock<Simulation>,
    painter: Mutex<Painter>,
    /// These four are taken last, and only for a moment.
    readings: Mutex<HashMap<Entity, Reading>>,
    /// What containers hold now, of those whose components do not say so yet.
    poured: Mutex<HashMap<Entity, Contents>>,
    crossings: Mutex<Vec<Crossing>>,
    /// The surface to draw from now on, if it changed.
    picture: Mutex<Option<Picture>>,
    /// Bodies are no longer seen at rest ([`crate::at_rest`]).
    shown: AtomicBool,
    /// The level's planets where they are in this frame.
    globes: RwLock<Arc<Globes>>,
    /// Where there is fluid at all, as of the last frame.
    squares: RwLock<Squares>,
    /// Frames the fluid thread is done with.
    done: Mutex<u64>,
    finished: Condvar,
    /// What the players of this server were told. Taken before `simulation`.
    teller: Mutex<Teller>,
    /// Another machine decides where fluid goes, and this one shows it.
    follows: AtomicBool,
    /// The fluids here by the ids that machine has.
    ids: RwLock<Ids>,
}

impl Shared {
    /// The fluid world of a session, by a level's rules.
    pub fn by(rules: Rules) -> Self {
        let shared = Self::default();
        shared.set_rules(rules);
        shared
    }

    /// The level's rules from now on.
    pub fn set_rules(&self, rules: Rules) {
        self.inbox.lock().rules = Some(rules);
    }

    /// Places, changes or takes away what a component puts in the world.
    pub fn change(&self, id: Entity, thing: Option<Thing>) {
        self.inbox.lock().changes.push((id, thing));
    }

    /// Begins with the world as it was saved. The components there are of the
    /// level are placed before [`Self::all_placed`].
    pub(crate) fn restore(&self, saved: Saved) {
        self.inbox.lock().saved = Some(saved);
    }

    pub(crate) fn all_placed(&self) {
        self.inbox.lock().all_placed = true;
    }

    pub fn set_sources(&self, sources: Vec<Source>) {
        self.inbox.lock().sources = Some(sources);
    }

    /// The level's planets, and where they are now.
    pub fn set_globes(&self, globes: Arc<Globes>) {
        self.globes.write().clone_from(&globes);
        self.inbox.lock().globes = Some(globes);
    }

    pub fn globes(&self) -> Arc<Globes> {
        self.globes.read().clone()
    }

    /// What floats or stands in the fluid now.
    pub fn set_solids(&self, solids: Vec<Solid>) {
        self.inbox.lock().solids = Some(solids);
    }

    /// From where the level is looked at now.
    pub(crate) fn set_eyes(&self, eyes: Vec<Spot>) {
        self.inbox.lock().eyes = Some(eyes);
    }

    /// The level's wind from now on and where its gusts are, if it has one.
    pub fn set_air(&self, air: Option<pulsar_air::Air>) {
        self.inbox.lock().air = Some(air);
    }

    /// `seconds` of game time went by. Returns what it is now.
    pub fn frame(&self, seconds: f64) -> f64 {
        let mut inbox = self.inbox.lock();
        inbox.seconds += seconds.max(0.0);
        inbox.now += seconds.max(0.0);
        inbox.frames += 1;
        let now = inbox.now;
        drop(inbox);
        self.wake.notify_one();
        now
    }

    pub fn stop(&self) {
        self.inbox.lock().stop = true;
        self.wake.notify_one();
    }

    /// Waits until the fluid thread is done with every frame so far.
    pub fn wait(&self) {
        let frames = self.inbox.lock().frames;
        let mut done = self.done.lock();
        while *done < frames {
            self.finished.wait(&mut done);
        }
    }

    /// Runs `work` on the fluid world as it is after every change so far.
    /// None when it failed.
    pub fn with<R>(&self, work: impl FnOnce(&mut Simulation) -> R) -> Option<R> {
        let mut simulation = self.simulation.write();
        if simulation.failures >= MOST_FAILURES {
            return None;
        }
        let (rules, saved, all_placed, changes, sources, globes, solids, eyes, air, heard) = {
            let mut inbox = self.inbox.lock();
            (
                inbox.rules.take(),
                inbox.saved.take(),
                std::mem::take(&mut inbox.all_placed),
                std::mem::take(&mut inbox.changes),
                inbox.sources.take(),
                inbox.globes.take(),
                inbox.solids.take(),
                inbox.eyes.take(),
                inbox.air.take(),
                std::mem::take(&mut inbox.heard),
            )
        };
        let result = catch_unwind(AssertUnwindSafe(|| {
            if let Some(rules) = rules {
                simulation.set_rules(rules);
            }
            if simulation.broken || saved.is_some() {
                simulation.rebuild(saved);
            }
            simulation.learn_fluids();
            simulation.take_in(changes, sources, globes);
            if all_placed {
                simulation.all_placed();
            }
            if !heard.is_empty() {
                simulation.hear(heard);
            }
            if let Some(air) = air {
                simulation.air = air;
                simulation.feel_wind();
            }
            if let Some(eyes) = eyes {
                simulation.eyes = eyes;
            }
            if let Some(solids) = solids {
                let cell = simulation.world.settings().cell.metres();
                let globes = simulation.ground.globes();
                simulation.hulls = solids.iter().map(|solid| hull(solid, cell, globes)).collect();
            }
            let result = work(&mut simulation);
            let mut crossings = self.crossings.lock();
            simulation.read(&mut self.readings.lock(), &mut self.poured.lock(), |crossing| {
                crossings.push(crossing);
            });
            let extra = crossings.len().saturating_sub(MOST_EVENTS);
            crossings.drain(..extra);
            result
        }));
        if result.is_err() {
            simulation.fail();
        }
        // Whoever waits goes next, so a script never waits for two steps.
        RwLockWriteGuard::unlock_fair(simulation);
        result.ok()
    }

    /// Reads the ground the next step will ask for. That may take long, where
    /// it is dug and hollow, and the world is not held for it: who swims asks
    /// how deep it is there all the while.
    fn look_ahead(&self) {
        let (ahead, ground) = {
            let simulation = self.simulation.read();
            if simulation.broken || !simulation.rules.world.flows {
                return;
            }
            let ahead = simulation.world.ahead(&simulation.hulls);
            let Some(ahead) = ahead else { return };
            (ahead, simulation.ground.clone())
        };
        // A ground that fails does so for the step too, which starts again then.
        let begun = Instant::now();
        let there_is_time = || begun.elapsed() < LOOKS_FOR_CAVES;
        let _ = catch_unwind(AssertUnwindSafe(|| ahead.read(&ground, there_is_time)));
    }

    /// Reads the fluid world as the last step left it. None while it is not
    /// whole.
    pub(crate) fn look<R>(&self, read: impl FnOnce(&World) -> R) -> Option<R> {
        let simulation = self.simulation.read();
        let result = (!simulation.broken).then(|| read(&simulation.world));
        RwLockReadGuard::unlock_fair(simulation);
        result
    }

    /// Says what players do not know of it. While a step has the world, that
    /// waits for the next time.
    pub(crate) fn tell(&self, scene: &pulsar_scenedb::World, anew: bool, say: &mut dyn FnMut(u64, Vec<u8>)) {
        let mut teller = self.teller.lock();
        if anew {
            teller.start_over();
        }
        let Some(mut simulation) = self.simulation.try_write_for(PATIENCE) else {
            return;
        };
        let Simulation {
            world, rebuilt, broken, ..
        } = &mut *simulation;
        if *broken {
            return;
        }
        teller.tell(world, *rebuilt, say);
        RwLockWriteGuard::unlock_fair(simulation);
        teller.tell_containers(scene, self, say);
    }

    /// Takes in what the server said, before the next step.
    pub(crate) fn hear(&self, heard: Heard) {
        self.inbox.lock().heard.push(heard);
    }

    pub(crate) fn name_fluids(&self, ids: Ids) {
        *self.ids.write() = ids;
    }

    pub(crate) fn fluid_ids(&self) -> Ids {
        self.ids.read().clone()
    }

    /// Says whether this machine only shows what a server decides: scripts
    /// move no fluid here.
    pub(crate) fn follow(&self, follows: bool) {
        self.follows.store(follows, Ordering::Relaxed);
    }

    /// What a container held after the last step.
    pub(crate) fn contents(&self, id: Entity) -> Option<Contents> {
        match self.readings.lock().get(&id)? {
            Reading::Container { contents, .. } => Some(contents.clone()),
            Reading::Sensor(..) => None,
        }
    }

    pub(crate) fn squares<R>(&self, read: impl FnOnce(&Squares) -> R) -> R {
        read(&self.squares.read())
    }

    /// Notes where there is fluid now.
    fn survey(&self) {
        let now = {
            let simulation = self.simulation.read();
            let squares = self.squares.read();
            if simulation.failures >= MOST_FAILURES {
                Some(Squares::default())
            } else {
                squares.since(simulation.rebuilt, &simulation.world, simulation.seas())
            }
        };
        if let Some(now) = now {
            *self.squares.write() = now;
        }
    }

    /// Moves up to `amount` and returns what moved. An error when an end is
    /// not there, and on a player's machine: the server moves fluid.
    pub fn transfer(&self, from: Point, to: Point, amount: Amount) -> Result<Contents, String> {
        self.act(|simulation| {
            let missing = || "there is no fluid container there".to_string();
            let from = simulation.end(from).ok_or_else(missing)?;
            let to = simulation.end(to).ok_or_else(missing)?;
            Ok(simulation.world.transfer(from, to, amount, &simulation.ground))
        })?
    }

    /// Lights what burns within `radius` metres of a point. Whether anything
    /// did.
    pub fn ignite(&self, at: Spot, radius: f64) -> Result<bool, String> {
        self.act(|simulation| simulation.world.ignite(at, radius, &simulation.ground))
    }

    /// Puts out what burns there.
    pub fn put_out(&self, at: Spot, radius: f64) -> Result<(), String> {
        self.act(|simulation| simulation.world.put_out(at, radius))
    }

    /// What a script does to the fluid world: on the server.
    fn act<R>(&self, work: impl FnOnce(&mut Simulation) -> R) -> Result<R, String> {
        if self.follows.load(Ordering::Relaxed) {
            return Err("only the server moves fluid: do it in an event that runs on the server".into());
        }
        self.with(work)
            .ok_or_else(|| "the fluid simulation is not running".into())
    }

    /// What a container holds or a sensor sees.
    pub fn reading(&self, id: Entity) -> Option<Reading> {
        let reading = |id| self.readings.lock().get(&id).cloned();
        // One that was only just placed is not read yet.
        reading(id).or_else(|| {
            self.with(|_| ())?;
            reading(id)
        })
    }

    /// The containers whose contents changed since the last call, and what
    /// they hold.
    pub(crate) fn poured(&self) -> HashMap<Entity, Contents> {
        std::mem::take(&mut self.poured.lock())
    }

    pub fn crossings(&self) -> Vec<Crossing> {
        std::mem::take(&mut self.crossings.lock())
    }

    /// Makes the surface as it is `now`, in game time.
    fn paint(&self, now: f64) {
        let mut painter = self.painter.lock();
        let picture = {
            let simulation = self.simulation.read();
            if simulation.broken {
                return;
            }
            catch_unwind(AssertUnwindSafe(|| {
                painter.is_of(simulation.rebuilt, simulation.rules.style);
                painter.paint(&simulation.world, &simulation.sea_objects(), now)
            }))
        };
        match picture {
            Ok(None) => {}
            Ok(picture) => *self.picture.lock() = picture,
            Err(_) => {
                *painter = Painter::default();
                self.simulation.write().fail();
            }
        }
    }

    /// The surface, if it is not what it was at the last call.
    pub fn picture(&self) -> Option<Picture> {
        self.picture.lock().take()
    }

    /// From now on what is seen of the fluid is this world's, or nothing is.
    pub(crate) fn show(&self) {
        self.shown.store(true, Ordering::Relaxed);
    }

    pub(crate) fn is_shown(&self) -> bool {
        self.shown.load(Ordering::Relaxed)
    }

    /// The level ended: its ground is gone, and with it what lay on it.
    /// Containers still here keep what they hold.
    pub fn level_ended(&self) {
        self.with(|simulation| {
            simulation.ground = Ground::default();
            *self.globes.write() = Arc::default();
            simulation.hulls.clear();
            simulation.eyes.clear();
            simulation.follower = Follower::default();
            simulation.rebuild(None);
        });
    }
}

/// The fluid thread: a step at a time while there is game time to simulate,
/// and the surface after them if anyone `draws` it.
pub fn run(shared: &Shared, draws: bool, ctx: &TaskContext) {
    profiling::set_thread_name("Pulsar-Fluids");
    ctx.set_phase("Simulating");
    loop {
        ctx.set_idle(true);
        let (mut seconds, now, frames) = {
            let mut inbox = shared.inbox.lock();
            while !inbox.stop && inbox.frames == *shared.done.lock() {
                shared.wake.wait(&mut inbox);
            }
            if inbox.stop {
                return;
            }
            (std::mem::take(&mut inbox.seconds), inbox.now, inbox.frames)
        };
        ctx.set_idle(false);
        let started = Instant::now();
        let settings = shared
            .with(|simulation| simulation.rules.world.clone())
            .unwrap_or_default();
        let step = 1.0 / f64::from(settings.steps_per_second);
        // The rest of a long hitch is dropped: catching up would make another.
        seconds = seconds.min(step * f64::from(settings.most_steps));
        loop {
            profiling::profile_scope!("Fluids::Step");
            shared.look_ahead();
            shared.with(|simulation| simulation.step(seconds.min(step)));
            seconds -= step;
            if seconds <= 0.0 {
                break;
            }
        }
        shared.survey();
        if draws {
            shared.paint(now);
        }
        *shared.done.lock() = frames;
        shared.finished.notify_all();
        ctx.tick(started.elapsed());
    }
}

#[cfg(test)]
mod tests {
    use fluids_sim::Settings;

    use super::*;

    /// One that is not would be made again every frame.
    #[test]
    fn a_sea_is_the_same_as_itself() {
        let id = BallId(3);
        let ball = Ball::new(1000.0, 9.81, Settings::default().cell);
        for area in [Area::PLANE, Area::whole(id)] {
            let sea = BodySpec {
                fluid: FluidId(0),
                area,
                bottom: -100.0,
                level: 0.0,
                supply: Supply::Sea,
            };
            let higher = BodySpec {
                level: 0.1,
                ..sea.clone()
            };
            assert!(is_same(&sea, &sea.clone(), |_| Some(&ball)));
            assert!(!is_same(&sea, &higher, |_| Some(&ball)));
        }
    }

    /// A player who joins after its shore was dug away finds it open.
    #[test]
    fn a_lake_that_the_server_has_is_here_too() {
        let lake = BodySpec {
            fluid: FluidId(0),
            area: Area::Flat {
                min: [-10.0; 2],
                max: [10.0; 2],
            },
            bottom: -5.0,
            level: 0.0,
            supply: Supply::Sea,
        };
        let mut simulation = Simulation::default();
        let object = pulsar_scenedb::World::new().spawn();
        simulation.change(object, Some(Thing::Body(lake.clone())));
        for _ in 0..30 {
            simulation.step(1.0 / 30.0);
        }
        assert_eq!(simulation.seas().count(), 0, "no ground holds it");

        let mut server = new_world(&Rules::default());
        let id = server.add_body(lake, &Ground::default());
        let standing = server.stands(id);
        simulation.hear(vec![Heard::Fluid, Heard::Body(id, standing)]);
        assert_eq!(simulation.seas().count(), 1);
        assert_eq!(simulation.world.bodies().count(), 1);
    }

    /// Physics asks for the water at each of its steps, and a picture of much
    /// that moves takes longer than one.
    #[test]
    fn the_water_can_be_looked_at_while_it_is_painted() {
        let shared = Shared::default();
        let _painting = shared.simulation.read();
        let looked = std::thread::scope(|scope| {
            let (say, hear) = std::sync::mpsc::channel();
            let shared = &shared;
            scope.spawn(move || say.send(shared.look(|world| world.bodies().count())));
            hear.recv_timeout(Duration::from_secs(5))
        });
        assert_eq!(looked, Ok(Some(0)));
    }
}
