//! The fluid components in a level, driven as a game drives them, on ground
//! that this file registers the way a terrain plugin does.

use std::any::Any;
use std::sync::{Arc, Mutex};

use fluids_component::ground::to_sim;
use fluids_component::session::{self, FluidSession};
use fluids_component::*;
// Links the plugin's descriptor and `build`.
use fluids_plugin as _;
use glam::{DQuat, DVec3, Vec3};
use helio_water_api::{LiveSurface, SurfaceChange};
use pulsar_component_lifecycle::SessionKind;
use pulsar_events::gamma::{Channel, DynValue, SubscribeOptions};
use pulsar_events::{EventHub, FlushPoint};
use pulsar_liquids::{Basin, Liquid, Liquids, LiquidsRegistration, Pool, SolidPart, Surface};
use pulsar_scene_model::attachments::{self, NewInstance};
use pulsar_scene_model::hierarchy_transform::world_matrix_of;
use pulsar_scene_model::world_ext::SceneWorldExt;
use pulsar_scene_model::{Name, Transform, TransformValue};
use pulsar_scenedb::{Component, Entity, SceneDb, World, component_id};
use pulsar_solids::{ChangeLog, ColumnArea, PlacedSource, Region, SolidColumns, SolidSource, SolidsRegistration};
use pulsar_world_registry::{ComponentRuntimeState, install_scene_subsystems, tick_live_components};

/// Ground whose height is `height(x, z, dug)`, where `dug` is how many metres
/// of a channel were dug. Nothing is known until it is loaded.
struct Hills {
    height: fn(f64, f64, f64) -> f64,
    state: Mutex<(Option<f64>, ChangeLog)>,
}

impl Hills {
    fn dig(&self, dug: f64) {
        let (now, changes) = &mut *self.state.lock().unwrap();
        // All that is another now: from where it ended to where it ends.
        let ended = now.replace(dug).unwrap_or(dug);
        let (middle, half) = ((ended + dug) * 0.5, (ended - dug).abs() * 0.5);
        let half = DVec3::new(half + 4.0, 4.0, 4.0);
        changes.push(Region::around(DVec3::new(middle, 0.0, 16.0), half));
    }

    fn load(&self) {
        let (now, changes) = &mut *self.state.lock().unwrap();
        *now = Some(0.0);
        changes.push(Region::EVERYWHERE);
    }
}

impl SolidSource for Hills {
    fn columns(&self, area: &ColumnArea, out: &mut SolidColumns) -> bool {
        let Some(dug) = self.state.lock().unwrap().0 else {
            return false;
        };
        for (column, [x, z]) in area.centres() {
            out.add(column, f64::NEG_INFINITY, (self.height)(x, z, dug));
        }
        true
    }

    fn changes(&self, cursor: u64, out: &mut Vec<Region>) -> u64 {
        self.state.lock().unwrap().1.since(cursor, out)
    }
}

struct HillsHere(Arc<Hills>);

inventory::submit! {
    SolidsRegistration {
        origin: env!("CARGO_PKG_NAME"),
        name: "test.hills",
        sources: |world, out| {
            out.extend(world.query::<&HillsHere>().map(|(entity, hills)| PlacedSource {
                id: entity.bits(),
                of: None,
                source: hills.0.clone(),
            }));
        },
    }
}

/// A pond bed 2 m deep and 20 m across around (16, 16) on a plateau at 0 m,
/// with a valley at -6 m from x = 40, walled in at 72 x 32 m.
fn plateau(x: f64, z: f64, dug: f64) -> f64 {
    let channel = (15.0..17.0).contains(&z) && (20.0..40.0).contains(&x) && x < dug;
    match () {
        () if !(0.0..72.0).contains(&x) || !(0.0..32.0).contains(&z) => 20.0,
        () if x >= 40.0 => -6.0,
        () if channel => -3.0,
        () if (x - 16.0).hypot(z - 16.0) < 10.0 => -2.0,
        () => 0.0,
    }
}

/// The sea of a level: water without end at this height, as another plugin has
/// it.
struct SeaHere(f64);

/// Water that keeps its level in a box with this middle, as far as `half` each
/// way from it.
#[derive(Clone)]
struct LakeHere {
    middle: DVec3,
    half: DVec3,
    level: f64,
}

inventory::submit! {
    LiquidsRegistration {
        origin: env!("CARGO_PKG_NAME"),
        name: "test.sea",
        liquids: |world, out| {
            let pool = |object, level, basin| Pool {
                object,
                liquid: Liquid::named("water"),
                surface: Surface::Flat(level),
                basin,
                flow: DVec3::ZERO,
                density: 1000.0,
            };
            out.still.extend(world.query::<&SeaHere>().map(|(object, sea)| pool(object, sea.0, None)));
            out.still.extend(world.query::<&LakeHere>().map(|(object, lake)| {
                let basin = Basin {
                    middle: lake.middle,
                    rotation: DQuat::IDENTITY,
                    half: lake.half,
                };
                pool(object, lake.level, Some(basin))
            }));
        },
    }
}

/// The clouds of a level, all in one place: m³ they hold and have room for, and
/// what they rain.
#[derive(Clone, Copy)]
struct SkyHere {
    held: f64,
    room: f64,
    rain: f64,
}

fn sky(world: &World) -> Option<(Entity, SkyHere)> {
    world.query::<&SkyHere>().map(|(entity, sky)| (entity, *sky)).next()
}

inventory::submit! {
    pulsar_air::clouds::CloudsRegistration {
        origin: env!("CARGO_PKG_NAME"),
        name: "test.clouds",
        over: |world, _, _| {
            let (_, SkyHere { held, room, .. }) = sky(world)?;
            Some(pulsar_air::clouds::Clouds { cover: 1.0, held, room })
        },
        change: |world, _, _, amount| {
            let Some((entity, mut sky)) = sky(world) else { return 0.0 };
            let moves = amount.clamp(-sky.held, sky.room);
            sky.held += moves;
            sky.room -= moves;
            world.insert(entity, sky);
            moves
        },
        rain: |world, _| sky(world).map_or(0.0, |(_, sky)| sky.rain),
    }
}

/// A sea bed at -6 m and land at 1 m from x = 20, with a channel in it at -3 m
/// or, when that is dug at 52, a pit.
fn coast(x: f64, z: f64, dug: f64) -> f64 {
    let channel = (15.0..17.0).contains(&z) && (20.0..dug).contains(&x);
    let pit = (15.0..17.0).contains(&z) && (50.0..54.0).contains(&x);
    match () {
        () if x < 20.0 => -6.0,
        () if channel && dug < 45.0 || pit && dug == 52.0 => -3.0,
        () => 1.0,
    }
}

fn level_object(world: &mut World, position: [f64; 3]) -> Entity {
    let object = world.spawn();
    let place = TransformValue {
        position,
        ..TransformValue::default()
    };
    world.insert(object, Transform::new(place));
    object
}

struct Level {
    world: World,
    state: ComponentRuntimeState,
    hub: EventHub,
    ground: Arc<Hills>,
}

impl Level {
    fn new() -> Self {
        Self::on(plateau)
    }

    fn on(height: fn(f64, f64, f64) -> f64) -> Self {
        let mut world = World::new();
        let ground = Arc::new(Hills {
            height,
            state: Mutex::default(),
        });
        ground.load();
        let entity = world.spawn();
        world.insert(entity, HillsHere(ground.clone()));
        let mut state = ComponentRuntimeState::default();
        state.scope_mut().set_kind(SessionKind::Standalone);
        Self {
            world,
            state,
            hub: EventHub::new(),
            ground,
        }
    }

    fn object(&mut self, name: &str, position: [f64; 3]) -> Entity {
        let object = level_object(&mut self.world, position);
        self.world.insert(object, Name(name.into()));
        object
    }

    fn attach<T: Component>(&mut self, owner: Entity, component: T) -> Entity {
        let instance = attachments::spawn_instance(&mut self.world, owner, NewInstance::new("test")).unwrap();
        self.world.insert(instance, component);
        instance
    }

    /// The pond, filled to half a metre under its edge.
    fn pond(&mut self) -> Entity {
        let object = self.object("Pond", [16.0, -0.5, 16.0]);
        self.attach(
            object,
            FluidBodyComponent {
                size: [28.0; 2],
                ..Default::default()
            },
        )
    }

    /// The same water, as another plugin has it: it keeps its level. Its box is
    /// as far as `half` each way from the pond's middle.
    fn lake(&mut self, half: f64) -> Entity {
        let lake = LakeHere {
            middle: DVec3::new(16.0, -5.0, 16.0),
            half: DVec3::new(half, 5.0, half),
            level: -0.5,
        };
        let object = self.object("Lake", [16.0, -0.5, 16.0]);
        self.world.insert(object, lake);
        object
    }

    fn bucket(&mut self, capacity_litres: f32) -> Entity {
        let object = self.object("Bucket", [0.0, 0.0, 0.0]);
        self.attach(
            object,
            FluidContainerComponent {
                capacity_litres,
                ..Default::default()
            },
        )
    }

    /// Frames of 1/60 s, each done before the next.
    fn play(&mut self, seconds: f64) {
        for _ in 0..(seconds * 60.0).round() as usize {
            tick_live_components(&mut self.world, &self.hub, 1.0 / 60.0, 1, &mut self.state);
            if let Some(session) = self.session() {
                session.wait();
            }
            self.hub.flush(FlushPoint::AfterSystems);
        }
    }

    /// Digs the channel from the pond to the valley, 20 m in 2 s.
    fn dig_the_channel(&mut self) {
        for metre in 21..=40 {
            self.ground.dig(f64::from(metre));
            self.play(0.1);
        }
    }

    fn play_until_still(&mut self) {
        let mut seconds = 0;
        while self.fluid(|world| world.stats().awake) > 0 {
            self.play(10.0);
            seconds += 10;
            let stats = self.fluid(|world| world.stats());
            assert!(seconds < 600, "it never comes to rest: {stats:?}");
        }
    }

    fn session(&self) -> Option<&FluidSession> {
        self.state.scope().resource::<FluidSession>()
    }

    fn fluid<R>(&self, read: impl FnOnce(&fluids_sim::World) -> R) -> R {
        let session = self.session().expect("a fluid component is in play");
        session.shared().with(|simulation| read(simulation.world())).unwrap()
    }

    /// The surface over a point, in the engine's axes.
    fn surface(&self, point: [f64; 3]) -> Option<f64> {
        self.fluid(|world| world.sample(to_sim(point)).map(|sample| sample.surface))
    }

    fn assert_exact(&self) {
        self.fluid(|world| assert!(world.balance().is_empty(), "off by {:?}", world.balance()));
    }

    /// Calls a method the way a script does.
    fn call<T: Component, R: Any>(
        &mut self,
        on: Entity,
        method: &str,
        mut args: Vec<Box<dyn Any>>,
    ) -> Result<R, String> {
        self.world
            .call_component_method(on, component_id::<T>(), method, &mut args)
            .map_err(|error| error.to_string())
            .map(|result| *result.expect("returns a value").downcast().expect("of this type"))
    }

    fn litres(&mut self, container: Entity) -> f64 {
        self.call::<FluidContainerComponent, _>(container, "litres", vec![])
            .unwrap()
    }
}

#[test]
fn a_dug_channel_drains_the_pond() {
    let mut level = Level::new();
    let pond = level.pond();
    level.play(0.5);
    assert_eq!(level.surface([16.0, -1.0, 16.0]), Some(-0.5));
    assert_eq!(level.fluid(|world| world.stats().tiles), 0, "still water costs nothing");
    level.dig_the_channel();
    level.assert_exact();
    level.play_until_still();
    level.assert_exact();
    // The pond's bed is at -2 m and the channel's under it.
    let left = level.surface([12.0, -1.5, 12.0]).unwrap_or(-2.0);
    assert!(left < -1.95, "the pond still stands at {left}");
    let valley = level.surface([60.0, -5.0, 16.0]).expect("the water is in the valley");
    assert!(valley > -5.9, "{valley}");
    // Without the component its resting water goes, and the flowed water stays.
    level.bucket(1.0);
    level.play(0.1);
    level.world.despawn(pond);
    level.play(0.1);
    assert!(level.surface([60.0, -5.0, 16.0]).is_some());
    level.assert_exact();
}

#[test]
fn a_script_fills_a_bucket_and_pours_it_out() {
    let mut level = Level::new();
    level.pond();
    let bucket = level.bucket(10.0);
    let tank = level.bucket(6.0);
    level.play(0.2);
    let water: Box<dyn Any> = Box::new(Vec3::new(16.0, -0.6, 16.0));
    let dry: Box<dyn Any> = Box::new(Vec3::new(3.0, 0.0, 3.0));

    let filled: f64 = level
        .call::<FluidContainerComponent, _>(bucket, "fill_from", vec![water, Box::new(50.0f64)])
        .unwrap();
    assert!((filled - 10.0).abs() < 1.0e-3, "a 10 litre bucket took {filled}");
    assert_eq!(level.litres(bucket), filled, "at once, without a frame in between");
    let name: String = level
        .call::<FluidContainerComponent, _>(bucket, "contents", vec![])
        .unwrap();
    assert_eq!(name, "water");

    let tank_object = attachments::owner_of(&level.world, tank).unwrap();
    let poured: f64 = level
        .call::<FluidContainerComponent, _>(bucket, "pour_into", vec![Box::new(tank_object), Box::new(50.0f64)])
        .unwrap();
    assert!((poured - 6.0).abs() < 1.0e-3, "a 6 litre tank took {poured}");
    level.assert_exact();

    let out: f64 = level
        .call::<FluidContainerComponent, _>(bucket, "pour_at", vec![dry, Box::new(50.0f64)])
        .unwrap();
    assert!(out > 3.0, "the last four litres: {out}");
    assert!((level.litres(bucket) - (filled - poured - out)).abs() < 1.0e-9);
    level.assert_exact();
    level.play(1.0);
    level.assert_exact();

    let nothing: Result<f64, _> =
        level.call::<FluidContainerComponent, _>(bucket, "pour_into", vec![Box::new(bucket), Box::new(1.0f64)]);
    assert!(nothing.is_err(), "that is not an object with a container");
}

#[test]
fn a_sensor_tells_when_it_goes_under_and_surfaces() {
    let mut level = Level::new();
    level.pond();
    let player = level.object("Player", [16.0, 1.0, 16.0]);
    let sensor = level.attach(
        player,
        FluidSensorComponent {
            offset: [0.0, 0.5, 0.0],
            ..Default::default()
        },
    );
    let told = Arc::new(Mutex::new(Vec::new()));
    let _subscriptions: Vec<_> = [events::SUBMERGED, events::SURFACED]
        .into_iter()
        .map(|event| {
            let id = level
                .hub
                .register(event.descriptor(), pulsar_events::EventCategory::Simulation)
                .unwrap();
            let told = told.clone();
            level.hub.bus().subscribe_dyn(
                id,
                SubscribeOptions::channel(Channel::Entity(player.bits())),
                move |_| told.lock().unwrap().push(event),
            )
        })
        .collect();
    level.play(0.2);
    assert!(told.lock().unwrap().is_empty());
    let move_to = |level: &mut Level, y| {
        level.world.get_mut::<Transform>(player).unwrap().get_mut().position[1] = y;
        level.play(0.2);
    };
    move_to(&mut level, -1.5);
    let under: f64 = level
        .call::<FluidSensorComponent, _>(sensor, "metres_under", vec![])
        .unwrap();
    assert!((under - 0.5).abs() < 0.01, "{under}");
    move_to(&mut level, 0.0);
    assert_eq!(*told.lock().unwrap(), [events::SUBMERGED, events::SURFACED]);
    let under: bool = level
        .call::<FluidSensorComponent, _>(sensor, "is_submerged", vec![])
        .unwrap();
    assert!(!under);
}

#[test]
fn a_sensor_tells_which_gas_comes_and_goes() {
    let mut level = Level::new();
    let vent = level.object("Vent", [16.0, 0.5, 8.0]);
    level.attach(
        vent,
        FluidPortComponent {
            fluid: "poison".into(),
            litres_per_second: 2000.0,
            ..Default::default()
        },
    );
    let miner = level.object("Miner", [16.0, 1.0, 8.0]);
    level.attach(miner, FluidSensorComponent::default());
    let told = Arc::new(Mutex::new(Vec::new()));
    let _subscriptions: Vec<_> = [events::GAS_CAME, events::GAS_LEFT]
        .into_iter()
        .map(|event| {
            let id = level
                .hub
                .register(event.descriptor(), pulsar_events::EventCategory::Simulation)
                .unwrap();
            let told = told.clone();
            level.hub.bus().subscribe_dyn(
                id,
                SubscribeOptions::channel(Channel::Entity(miner.bits())),
                move |said| told.lock().unwrap().push((event, said.fields[2].clone())),
            )
        })
        .collect();
    level.play(3.0);
    let poison = DynValue::Str("poison".into());
    assert_eq!(*told.lock().unwrap(), [(events::GAS_CAME, poison.clone())]);
    level.world.get_mut::<Transform>(miner).unwrap().get_mut().position[0] = 60.0;
    level.play(0.2);
    let all = [(events::GAS_CAME, poison.clone()), (events::GAS_LEFT, poison)];
    assert_eq!(*told.lock().unwrap(), all);
}

#[test]
fn a_pump_fills_the_tank_it_names_and_a_drain_empties_it() {
    let mut level = Level::new();
    level.pond();
    let pump = level.object("Pump", [16.0, -1.0, 16.0]);
    let pump = level.attach(
        pump,
        FluidPortComponent {
            kind: FluidPortKind::Pump,
            litres_per_second: 100.0,
            target: "Tank".into(),
            ..Default::default()
        },
    );
    // The tank comes later than the pump that names it.
    level.play(0.5);
    let object = level.object("Tank", [50.0, 0.0, 16.0]);
    let tank = level.attach(
        object,
        FluidContainerComponent {
            capacity_litres: 1000.0,
            ..Default::default()
        },
    );
    level.play(1.0);
    let before = level.litres(tank);
    level.play(5.0);
    let rate = (level.litres(tank) - before) / 5.0;
    assert!((rate - 100.0).abs() < 5.0, "{rate} litres a second");
    level.play(6.0);
    assert!((level.litres(tank) - 1000.0).abs() < 1.0e-3, "full");
    level.assert_exact();

    level.world.get_mut::<FluidPortComponent>(pump).unwrap().enabled = false;
    level.attach(
        object,
        FluidPortComponent {
            kind: FluidPortKind::Drain,
            litres_per_second: 500.0,
            ..Default::default()
        },
    );
    level.play(3.0);
    assert!(level.litres(tank) < 10.0, "{} left", level.litres(tank));
    level.assert_exact();
}

#[test]
fn water_waits_for_the_ground_to_load() {
    let mut level = Level::new();
    level.ground.state.lock().unwrap().0 = None;
    level.pond();
    level.play(0.2);
    assert_eq!(level.surface([16.0, -1.0, 16.0]), None);
    level.ground.load();
    level.play(0.2);
    assert_eq!(level.surface([16.0, -1.0, 16.0]), Some(-0.5));
    assert_eq!(level.fluid(|world| world.stats().tiles), 0, "it was filled at rest");
}

#[test]
fn the_next_level_keeps_the_bucket_and_not_the_water() {
    let mut level = Level::new();
    let pond = level.pond();
    let bucket = level.bucket(10.0);
    level.play(0.2);
    let water: Vec<Box<dyn Any>> = vec![Box::new(Vec3::new(16.0, -0.6, 16.0)), Box::new(10.0f64)];
    let held: f64 = level
        .call::<FluidContainerComponent, _>(bucket, "fill_from", water)
        .unwrap();
    level.world.despawn(pond);
    level.play(0.1);
    session::level_ended(&mut level.world, level.state.scope_mut());
    level.play(0.1);
    assert_eq!(level.litres(bucket), held);
    assert_eq!(level.surface([16.0, -1.0, 16.0]), None);
    level.assert_exact();
    // The last component stops the thread.
    level.world.despawn(bucket);
    level.play(0.1);
    assert!(level.session().is_none());
}

/// The level again as a saved game brings it: with the components the saved
/// one had, as they were written.
fn loaded(saved: &mut Level) -> Level {
    session::before_save(&mut saved.world, saved.state.scope_mut());
    let mut level = Level::new();
    level.ground.dig(saved.ground.state.lock().unwrap().0.unwrap());
    fn copy<T: Component + Clone + serde::Serialize + serde::de::DeserializeOwned>(from: &World, to: &mut Level) {
        let mut all: Vec<_> = from
            .query::<&T>()
            .map(|(instance, it)| (instance, it.clone()))
            .collect();
        all.sort_by_key(|(instance, _)| instance.bits());
        for (instance, component) in all {
            let owner = attachments::owner_of(from, instance).unwrap();
            let name = from.get::<Name>(owner).unwrap().0.clone();
            let position = from.get::<Transform>(owner).unwrap().load().position;
            let written = serde_json::to_string(&component).unwrap();
            let object = to.object(&name, position);
            to.attach::<T>(object, serde_json::from_str(&written).unwrap());
        }
    }
    copy::<FluidBodyComponent>(&saved.world, &mut level);
    copy::<FluidContainerComponent>(&saved.world, &mut level);
    copy::<FluidStateComponent>(&saved.world, &mut level);
    for (_, lake) in saved.world.query::<&LakeHere>() {
        let object = level.object("Lake", [16.0, lake.level, 16.0]);
        level.world.insert(object, lake.clone());
    }
    level
}

fn states(level: &Level) -> usize {
    level.world.query::<&FluidStateComponent>().count()
}

/// The channel is dug, and the pond is on its way down to the valley when the
/// game is saved. Loaded, it is where it was, and it ends as the other does.
#[test]
fn a_saved_game_has_the_water_where_it_was() {
    let mut level = Level::new();
    level.pond();
    let bucket = level.bucket(10.0);
    level.play(0.2);
    let water: Vec<Box<dyn Any>> = vec![Box::new(Vec3::new(16.0, -0.6, 16.0)), Box::new(7.0f64)];
    level
        .call::<FluidContainerComponent, f64>(bucket, "fill_from", water)
        .unwrap();
    level.dig_the_channel();
    level.play(6.0);
    let held = level.litres(bucket);

    let mut again = loaded(&mut level);
    assert_eq!(states(&level), 3, "the pond, and the regions it is in");
    again.play(1.0 / 60.0);
    level.play(1.0 / 60.0);
    let total = |level: &Level| level.fluid(|world| world.in_tiles());
    assert!(total(&level).litres() > 100_000.0);
    let pond = again.surface([12.0, -1.0, 12.0]).unwrap();
    assert!(pond < -0.55, "it is not full again: {pond}");
    for x in 0..72 {
        let point = [f64::from(x), 1.0, 16.0];
        let [now, then] = [&again, &level].map(|level| level.surface(point));
        assert_eq!(now.is_some(), then.is_some(), "at {x} m: {now:?}, {then:?}");
        if let (Some(now), Some(then)) = (now, then) {
            assert!((now - then).abs() < 0.03, "at {x} m: {now} and {then}");
        }
    }
    let bucket = again.world.query::<&FluidContainerComponent>().next().unwrap().0;
    assert_eq!(again.litres(bucket), held);
    again.assert_exact();
    for level in [&mut level, &mut again] {
        level.play_until_still();
    }
    let end = [&again, &level].map(|level| level.surface([50.0, 1.0, 16.0]).unwrap());
    assert!((end[0] - end[1]).abs() < 0.01, "{end:?}");
    again.assert_exact();
}

/// A game is saved often: only what changed since is written again, and what
/// is as the level made it is not written at all.
#[test]
fn a_save_writes_what_changed() {
    let mut level = Level::new();
    level.pond();
    level.play(0.5);
    let save = |level: &mut Level| {
        session::before_save(&mut level.world, level.state.scope_mut());
        let mut all: Vec<_> = level
            .world
            .query::<&FluidStateComponent>()
            .map(|(instance, state)| (instance.bits(), serde_json::to_string(state).unwrap()))
            .collect();
        all.sort();
        all
    };
    assert!(save(&mut level).is_empty(), "a pond nobody touched");

    level.dig_the_channel();
    let flowing = save(&mut level);
    assert!(!flowing.is_empty());
    assert!(save(&mut level) == flowing, "nothing moved since");
    level.play_until_still();
    let still = save(&mut level);
    assert!(still != flowing);
    level.play(1.0);
    assert!(save(&mut level) == still, "still water is as it was");

    // The last component goes, and with it what was kept.
    let pond = level.world.query::<&FluidBodyComponent>().next().unwrap().0;
    level.world.despawn(pond);
    level.play(0.1);
    assert_eq!(states(&level), 0);
}

/// A lake that the level's next version has elsewhere is where that has it.
#[test]
fn a_body_the_level_moved_is_made_anew() {
    let mut level = Level::new();
    let pond = level.pond();
    level.play(0.1);
    level.dig_the_channel();
    level.play(15.0);
    level.world.get_mut::<FluidBodyComponent>(pond).unwrap().depth = 9.0;
    let mut again = loaded(&mut level);
    again.play(0.1);
    again.assert_exact();
    let [there, before] = [&again, &level].map(|level| level.surface([16.0, -1.0, 16.0]).unwrap());
    assert!(there > before + 0.1, "it is full again: {there}, {before}");
}

/// Text that is not fluid is no fluid, and no failure.
#[test]
fn a_damaged_save_is_as_the_level() {
    let mut level = Level::new();
    level.pond();
    level.play(0.1);
    for data in ["?", "AQ==", "AQEAAAD/////////////"] {
        let state = serde_json::json!({ "state": { "part": null, "cell": 0.5, "fluids": ["mud"], "data": data } });
        let state: FluidStateComponent = serde_json::from_value(state).unwrap();
        let mut again = Level::new();
        again.pond();
        let object = again.object("state", [0.0; 3]);
        again.attach(object, state);
        again.play(0.1);
        assert_eq!(again.surface([16.0, -1.0, 16.0]), level.surface([16.0, -1.0, 16.0]));
    }
}

#[test]
fn the_surface_is_in_the_scene_while_there_is_fluid() {
    let mut level = Level::new();
    let pond = level.pond();
    let seen = |level: &Level| {
        let world = &level.world;
        let surfaces: Vec<_> = world.query::<&LiveSurface>().collect();
        assert!(surfaces.len() <= 1, "one fluid has one surface");
        surfaces.first().map(|(object, surface)| {
            let placed = world_matrix_of(world, *object).expect("it is placed");
            let corners = surface
                .vertices
                .iter()
                .map(|vertex| Vec3::from_array(vertex.place).as_dvec3());
            let heights = corners.map(|corner| placed.transform_point3(corner).y);
            let highest = heights.fold(f64::NEG_INFINITY, f64::max);
            (surface.vertices.clone(), highest)
        })
    };
    level.play(0.2);
    let (still, height) = seen(&level).expect("the pond has a surface");
    assert!(
        (height + 0.5).abs() < 1.0e-3,
        "the pond stands at -0.5 m, drawn at {height}"
    );
    level.play(0.2);
    let (same, _) = seen(&level).unwrap();
    assert!(Arc::ptr_eq(&still, &same), "still water is not made again");

    for metre in 21..=40 {
        level.ground.dig(f64::from(metre));
        level.play(0.05);
    }
    let (moved, _) = seen(&level).unwrap();
    assert!(!Arc::ptr_eq(&still, &moved), "the water moved");

    // There are two frames a step, and between steps the surface glides.
    let behind: Vec<f32> = (0..8)
        .map(|_| {
            level.play(1.0 / 60.0);
            level.world.query::<&LiveSurface>().next().unwrap().1.behind * 60.0
        })
        .collect();
    let is = |frames: f32| behind.iter().filter(|behind| (**behind - frames).abs() < 0.01).count();
    assert!(is(0.0) >= 3 && is(1.0) >= 3, "frames behind: {behind:?}");
    assert_eq!(is(0.0) + is(1.0) + is(2.0), 8, "frames behind: {behind:?}");

    level.world.despawn(pond);
    level.play(0.1);
    assert!(seen(&level).is_none(), "nothing is left to draw it");
}

/// A level that is edited has no session: its bodies are seen at rest, and in
/// play the fluid world draws them.
#[test]
fn a_body_is_seen_before_play_begins() {
    let mut scene = SceneDb::new();
    install_scene_subsystems(&mut scene);
    let mut level = Level::new();
    std::mem::swap(&mut scene.world, &mut level.world);
    let object = level_object(&mut scene.world, [16.0, -0.5, 16.0]);
    let instance = attachments::spawn_instance(&mut scene.world, object, NewInstance::new("test")).unwrap();
    let size = [28.0, 10.0];
    scene.world.insert(
        instance,
        FluidBodyComponent {
            size,
            ..Default::default()
        },
    );
    // Where each surface there is lies, and its extent.
    let seen = |scene: &mut SceneDb| {
        scene.simulate();
        let world = &scene.world;
        let found: Vec<([f64; 3], [f32; 2])> = world
            .query::<(&LiveSurface, &Transform)>()
            .map(|(_, (surface, transform))| {
                let across = |axis: usize| {
                    let along = surface.vertices.iter().map(|vertex| vertex.place[axis]);
                    along.clone().fold(f32::MIN, f32::max) - along.fold(f32::MAX, f32::min)
                };
                (transform.load().position, [across(0), across(2)])
            })
            .collect();
        found
    };
    assert_eq!(seen(&mut scene), [([16.0, -0.5, 16.0], size)]);
    let before = scene.world.revision();
    assert_eq!(seen(&mut scene).len(), 1);
    assert_eq!(
        scene.world.revision(),
        before,
        "nothing changed, so nothing is made again"
    );

    scene.world.get_mut::<Transform>(object).unwrap().get_mut().position[1] = 3.0;
    assert_eq!(seen(&mut scene), [([16.0, 3.0, 16.0], size)], "it follows its object");
    scene.world.get_mut::<FluidBodyComponent>(instance).unwrap().enabled = false;
    assert_eq!(seen(&mut scene), []);
    scene.world.get_mut::<FluidBodyComponent>(instance).unwrap().enabled = true;
    assert_eq!(seen(&mut scene).len(), 1);

    // Nobody waits for the fluid world here, and the body is seen all along.
    let mut frames = 0;
    while seen(&mut scene).iter().any(|(_, across)| *across == size) {
        frames += 1;
        assert!(frames < 2000, "the fluid world never draws it");
        tick_live_components(&mut scene.world, &level.hub, 1.0 / 60.0, 1, &mut level.state);
        assert_eq!(seen(&mut scene).len(), 1, "in frame {frames} of play");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    std::mem::swap(&mut scene.world, &mut level.world);
    level.play(0.1);
    std::mem::swap(&mut scene.world, &mut level.world);
    let rest = seen(&mut scene);
    assert!(rest.iter().all(|(_, across)| *across != size), "{rest:?}");
    scene.world.despawn_tree(object);
    assert_eq!(seen(&mut scene).len(), rest.len());
}

#[test]
fn a_level_can_show_its_fluids_as_blocks() {
    let mut level = Level::new();
    let settings = serde_json::json!({ (rules::BLOCKS): true });
    level.state.scope_mut().set_settings(settings);
    level.pond();
    for metre in 21..=40 {
        level.ground.dig(f64::from(metre));
        level.play(0.05);
    }
    let step = level.fluid(|world| world.settings().cell.metres()) / 8.0;
    let mut heights = std::collections::BTreeSet::new();
    for (object, surface) in level.world.query::<&LiveSurface>() {
        let placed = world_matrix_of(&level.world, object).unwrap();
        for vertex in surface.vertices.iter().filter(|vertex| vertex.foam == 0.0) {
            let height = placed.transform_point3(Vec3::from_array(vertex.place).as_dvec3()).y;
            heights.insert((height * 1000.0).round() as i64);
        }
    }
    let whole = heights.iter().filter(|&&height| {
        let steps = height as f64 / 1000.0 / step;
        (steps - steps.round()).abs() < 0.02
    });
    // The rest are the feet of sides on the ground.
    assert!(whole.count() * 2 > heights.len() && heights.len() > 3, "{heights:?}");
    level.assert_exact();
}

/// A level whose World Settings say `settings`, with the pond in play.
fn ruled(settings: serde_json::Value) -> Level {
    let mut level = Level::new();
    level.state.scope_mut().set_settings(settings);
    level.pond();
    level.play(0.2);
    level
}

fn scoop(level: &mut Level, bucket: Entity, litres: f64) -> f64 {
    let water: Vec<Box<dyn Any>> = vec![Box::new(Vec3::new(16.0, -0.7, 16.0)), Box::new(litres)];
    level
        .call::<FluidContainerComponent, _>(bucket, "fill_from", water)
        .unwrap()
}

#[test]
fn scenery_costs_no_step_and_still_fills_a_bucket() {
    let mut level = ruled(serde_json::json!({ (rules::FLOW): false }));
    let steps = level.fluid(|world| world.steps_taken());
    level.dig_the_channel();
    assert_eq!(level.fluid(|world| world.steps_taken()), steps);
    let bucket = level.bucket(500.0);
    level.play(0.1);
    assert!(scoop(&mut level, bucket, 500.0) > 499.0);
    assert_eq!(level.surface([16.0, -1.0, 16.0]), Some(-0.5), "it does not run out");
    level.assert_exact();
    // Someone turns it on while it plays.
    level.state.scope_mut().set_settings(serde_json::json!({}));
    level.play(10.0);
    assert!(level.surface([16.0, -1.0, 16.0]).unwrap() < -0.5, "the channel is open");
    level.assert_exact();
}

#[test]
fn fluid_dries_up_as_fast_as_the_level_says() {
    let mut level = ruled(serde_json::json!({}));
    level.play(1.0);
    assert_eq!(level.surface([16.0, -1.0, 16.0]), Some(-0.5));
    // A tenth of a metre a second, from now on.
    level
        .state
        .scope_mut()
        .set_settings(serde_json::json!({ (rules::DRY): 360_000.0 }));
    level.play(3.0);
    let left = level.surface([16.0, -1.0, 16.0]).unwrap();
    // It goes twice a second.
    assert!(left > -0.81 && left < -0.74, "{left}");
    level.assert_exact();
    level.play(20.0);
    assert_eq!(level.surface([16.0, -1.0, 16.0]), None, "it is dry");
    level.assert_exact();
}

/// The columns get another width: the fluid world is made again, and what is
/// in a container is still there.
#[test]
fn a_level_can_have_wider_columns_while_it_plays() {
    let mut level = ruled(serde_json::json!({}));
    let bucket = level.bucket(10.0);
    level.play(0.1);
    let held = scoop(&mut level, bucket, 10.0);
    level
        .state
        .scope_mut()
        .set_settings(serde_json::json!({ (rules::CELL): 1.0 }));
    level.play(0.5);
    assert_eq!(level.fluid(|world| world.settings().cell.metres()), 1.0);
    assert_eq!(level.litres(bucket), held);
    let surface = level.surface([16.0, -1.0, 16.0]).unwrap();
    assert!((surface + 0.5).abs() < 0.01, "{surface}");
    level.dig_the_channel();
    level.assert_exact();
}

#[test]
fn a_game_can_leave_its_fluids_out_of_a_save() {
    let mut level = ruled(serde_json::json!({ (rules::SAVED): false }));
    level.dig_the_channel();
    level.play(6.0);
    let mut again = loaded(&mut level);
    assert_eq!((states(&level), states(&again)), (0, 0));
    again.play(1.0 / 60.0);
    assert!(
        again.surface([12.0, -1.0, 12.0]).unwrap() > -0.52,
        "it is as the level has it"
    );
}

/// What a container's object is told, in order: the event, and the fluid and
/// how many litres where it says so.
fn told_of(level: &Level, container: Entity) -> (Arc<Mutex<Vec<String>>>, impl Sized + use<>) {
    let owner = attachments::owner_of(&level.world, container).unwrap();
    let told = Arc::new(Mutex::new(Vec::new()));
    let subscriptions: Vec<_> = [events::FILLED, events::POURED, events::FULL, events::EMPTY]
        .into_iter()
        .map(|event| {
            let id = level
                .hub
                .register(event.descriptor(), pulsar_events::EventCategory::Simulation)
                .unwrap();
            let told = told.clone();
            level.hub.bus().subscribe_dyn(
                id,
                SubscribeOptions::channel(Channel::Entity(owner.bits())),
                move |said| {
                    let says = match &said.fields[2..] {
                        [DynValue::Str(fluid), DynValue::F64(litres)] => format!(" {litres:.0} of {fluid}"),
                        _ => String::new(),
                    };
                    told.lock().unwrap().push(format!("{}{says}", event.name));
                },
            )
        })
        .collect();
    (told, subscriptions)
}

#[test]
fn a_container_tells_what_goes_in_and_out() {
    let mut level = ruled(serde_json::json!({}));
    let bucket = level.bucket(10.0);
    level.play(0.1);
    let (told, _listening) = told_of(&level, bucket);
    let told_after = |level: &mut Level| {
        level.play(0.1);
        std::mem::take(&mut *told.lock().unwrap())
    };
    scoop(&mut level, bucket, 4.0);
    assert_eq!(told_after(&mut level), ["filled 4 of water"]);
    scoop(&mut level, bucket, 50.0);
    assert_eq!(told_after(&mut level), ["filled 6 of water", "full"]);
    let dry: Vec<Box<dyn Any>> = vec![Box::new(Vec3::new(3.0, 0.0, 3.0)), Box::new(50.0f64)];
    level
        .call::<FluidContainerComponent, f64>(bucket, "pour_at", dry)
        .unwrap();
    assert_eq!(told_after(&mut level), ["poured 10 of water", "empty"]);
    assert!(told_after(&mut level).is_empty());
}

/// A game says what goes into a thing, also while it plays.
#[test]
fn a_canteen_takes_only_what_can_be_drunk() {
    let mut level = ruled(serde_json::json!({}));
    let canteen = level.bucket(10.0);
    let takes = |level: &mut Level, takes: &str| {
        level.world.get_mut::<FluidContainerComponent>(canteen).unwrap().takes = takes.into();
        level.play(0.1);
        scoop(level, canteen, 2.0)
    };
    assert_eq!(takes(&mut level, "oil, hot"), 0.0);
    assert!(takes(&mut level, "Oil, drinkable") > 1.9);
    assert!(takes(&mut level, "water") > 1.9);
    assert_eq!(takes(&mut level, "nothing there is"), 0.0);
    assert!(takes(&mut level, " ") > 1.9);
    level.assert_exact();
}

/// What a floating body asks, without naming this plugin.
#[test]
fn whatever_floats_is_told_how_deep_it_is_and_how_the_water_flows() {
    let mut level = Level::new();
    assert!(Liquids::of(&level.world).is_empty(), "no fluid is in play");
    let pond = level.pond();
    level.play(0.2);
    let waters = Liquids::of(&level.world);
    let wet = waters.at(DVec3::new(16.0, -1.25, 16.0)).expect("it is in the pond");
    assert_eq!(wet.liquid, Liquid::named("water"));
    assert_eq!((wet.depth, wet.room, wet.density), (0.75, 0.75, 1000.0));
    assert_eq!((wet.up, wet.flow), (DVec3::Y, DVec3::ZERO));
    // In the air over it, beside it, and in the ground under it.
    let over = waters.at(DVec3::new(16.0, 0.5, 16.0)).expect("the pond is under it");
    assert_eq!(over.depth, -1.0);
    assert_eq!(waters.at(DVec3::new(3.0, -0.6, 3.0)), None);
    assert_eq!(waters.at(DVec3::new(16.0, -5.0, 16.0)), None);
    // One far away is told without asking the fluid world.
    assert!(waters.is_near(DVec3::new(16.0, 0.0, 16.0), 0.5));
    assert!(waters.is_near(DVec3::new(60.0, 0.0, 16.0), 1.0e12));
    assert!(!waters.is_near(DVec3::new(60.0, 0.0, 16.0), 1.0));

    // The channel lets it out: it flows along, and gets where there was none.
    for metre in 21..=40 {
        level.ground.dig(f64::from(metre));
        level.play(0.1);
    }
    level.play(4.0);
    let waters = Liquids::of(&level.world);
    let flowing = waters.at(DVec3::new(30.0, -2.9, 16.0)).expect("the channel has water");
    assert!(
        flowing.flow.x > 0.5 && flowing.flow.x > 4.0 * flowing.flow.z.abs(),
        "{flowing:?}"
    );
    assert!(waters.is_near(DVec3::new(41.0, -6.0, 16.0), 1.0));

    // The next level has none of it, and still has a fluid world.
    level.bucket(1.0);
    level.world.despawn(pond);
    level.play(0.1);
    session::level_ended(&mut level.world, level.state.scope_mut());
    level.play(0.1);
    let waters = Liquids::of(&level.world);
    assert!(!waters.is_empty() && !waters.is_near(DVec3::new(41.0, -6.0, 16.0), 1.0));
    assert_eq!(waters.at(DVec3::new(60.0, -5.0, 16.0)), None);
}

/// A level with nothing of this plugin's in it, and a sea.
#[test]
fn the_sea_of_a_level_is_simulated_where_something_comes_to_it() {
    let mut level = Level::on(coast);
    let sea = level_object(&mut level.world, [0.0; 3]);
    level.world.insert(sea, SeaHere(0.0));
    let in_the_sea = DVec3::new(-3000.0, -2.0, 500.0);
    let known = Liquids::of(&level.world).at(in_the_sea);
    assert_eq!(
        known.map(|wet| wet.depth),
        Some(2.0),
        "before play it is as it was placed"
    );

    level.play(0.5);
    let waters = Liquids::of(&level.world);
    assert!(waters.still.is_empty() && waters.live.len() == 1, "it was taken over");
    assert_eq!(waters.at(in_the_sea).map(|wet| wet.depth), Some(2.0));
    assert!(waters.is_near(DVec3::new(0.0, 0.5, 0.0), 1.0) && !waters.is_near(DVec3::new(0.0, 5.0, 0.0), 1.0));
    let stats = level.fluid(|world| world.stats());
    assert_eq!((stats.tiles, stats.squares_at_rest), (0, 0), "nothing came to it");

    // A pit inland is dry, though it is deeper than the sea is high.
    level.ground.dig(52.0);
    level.play(1.0);
    let at = |level: &Level, x: f64| Liquids::of(&level.world).at(DVec3::new(x, -2.0, 16.0));
    assert_eq!(at(&level, 52.0), None);

    // A canal fills.
    for metre in 21..=40 {
        level.ground.dig(f64::from(metre));
        level.play(0.1);
    }
    level.play(20.0);
    let depth = at(&level, 38.0).expect("the sea came in").depth;
    assert!((depth - 2.0).abs() < 0.4, "{depth}");
    assert_eq!(at(&level, 45.0), None, "past its end");
    level.assert_exact();
}

#[test]
fn a_boat_makes_waves_in_the_sea_and_a_sea_that_goes_leaves_nothing() {
    let mut level = Level::on(coast);
    let sea = level_object(&mut level.world, [0.0; 3]);
    level.world.insert(sea, SeaHere(0.0));
    level.play(0.5);
    for step in 0..60 {
        let part = SolidPart {
            centre: DVec3::new(-40.0 + f64::from(step) * 0.1, 0.0, 0.0),
            half: DVec3::new(3.0, 0.8, 1.2),
            volume: 6.0 * 1.6 * 2.4,
        };
        let waters = Liquids::of(&level.world);
        waters.live[0].make_room(vec![vec![part]]);
        level.play(1.0 / 60.0);
    }
    let stats = level.fluid(|world| world.stats());
    assert!((1..40).contains(&stats.awake), "{stats:?}");
    level.assert_exact();

    // Whoever placed the sea draws it, so it is told how high it stands.
    let changes: Vec<_> = level.world.query::<&SurfaceChange>().collect();
    let &[(object, change)] = &changes[..] else {
        panic!("one sea has one change, not {}", changes.len());
    };
    assert_eq!(change.of, sea);
    let placed = world_matrix_of(&level.world, object).unwrap();
    let points = change.squares.iter().flat_map(|square| square.points.iter());
    let places = points.map(|point| placed.transform_point3(Vec3::from_array(point.place).as_dvec3()));
    let far_off_level = |place: &DVec3| place.y.abs() > 0.05 && place.distance(DVec3::ZERO) < 60.0;
    let waves = places.clone().filter(far_off_level).count();
    assert!(waves > 20, "{waves} places off its level");
    assert!(places.clone().all(|place| place.y.abs() < 2.0));
    assert_eq!(level.world.query::<&LiveSurface>().count(), 0, "nothing draws it twice");

    level.world.despawn(sea);
    level.play(0.1);
    assert_eq!(level.world.query::<&SurfaceChange>().count(), 0);
    assert!(level.session().is_none(), "nothing is left to simulate");
    assert!(Liquids::of(&level.world).is_empty());
}

/// The lake's own surface over the middle of the pond, if the fluid world has
/// it: then nothing else answers for it.
fn lake_level(level: &Level) -> Option<f64> {
    let waters = Liquids::of(&level.world);
    let middle = DVec3::new(16.0, -1.0, 16.0);
    let wet = waters.at(middle).expect("it is there whoever has it");
    waters.still.is_empty().then_some(middle.y + wet.depth)
}

#[test]
fn a_lake_takes_a_boats_waves_and_runs_out_through_a_dug_channel() {
    let mut level = Level::new();
    let lake = level.lake(14.0);
    level.play(0.5);
    assert_eq!(lake_level(&level), Some(-0.5));
    let waters = Liquids::of(&level.world);
    let near = |x: f64| waters.is_near(DVec3::new(x, -3.0, 16.0), 1.0);
    assert!(near(10.0) && !near(60.0), "it is only in its box");
    let stats = level.fluid(|world| world.stats());
    assert_eq!((stats.tiles, stats.squares_at_rest), (0, 0), "nothing came to it");

    let part = SolidPart {
        centre: DVec3::new(16.0, -0.5, 16.0),
        half: DVec3::new(3.0, 0.8, 1.2),
        volume: 6.0 * 1.6 * 2.4,
    };
    waters.live[0].make_room(vec![vec![part]]);
    level.play(0.3);
    let changes: Vec<_> = level.world.query::<&SurfaceChange>().collect();
    assert!(matches!(changes[..], [(_, change)] if change.of == lake));
    level.assert_exact();

    // It runs down into the valley. All of so small a lake moves, and no part
    // of it that lies still makes up for that.
    Liquids::of(&level.world).live[0].make_room(Vec::new());
    level.dig_the_channel();
    level.play(20.0);
    let valley = level.surface([60.0, -5.9, 16.0]).expect("water in the valley");
    assert!(valley > -5.95, "{valley}");
    let stands = lake_level(&level).unwrap();
    assert!(stands < -0.7, "{stands}");
    level.assert_exact();

    // A saved game has the lake again, though its shore is open now.
    let mut again = loaded(&mut level);
    for level in [&mut again, &mut level] {
        level.play(1.0 / 60.0);
    }
    assert!(lake_level(&again).is_some());
    for x in 0..72 {
        let point = [f64::from(x), 1.0, 16.0];
        let [now, then] = [&again, &level].map(|level| level.surface(point));
        assert_eq!(now, then, "at {x} m");
    }
}

#[test]
fn a_lake_that_no_ground_holds_stays_as_it_was_placed() {
    // Its box ends in the middle of the pond.
    let mut level = Level::new();
    level.lake(6.0);
    level.play(2.0);
    assert_eq!(lake_level(&level), None);
    assert_eq!(level.fluid(|world| world.stats()), Default::default());

    // One whose shore has a gap is held once that is filled in.
    let mut level = Level::new();
    level.ground.dig(40.0);
    level.lake(14.0);
    level.play(2.0);
    assert_eq!(lake_level(&level), None);
    level.ground.dig(20.0);
    level.play(1.0);
    assert_eq!(lake_level(&level), Some(-0.5));
}

#[test]
fn a_bucket_collects_a_cloud_and_makes_one() {
    let mut level = Level::new();
    let bucket = level.bucket(1000.0);
    level.play(0.1);
    let over = Vec3::new(5.0, 0.0, 5.0);
    let call = |level: &mut Level, method, litres: f64| {
        level.call::<FluidContainerComponent, f64>(
            bucket,
            method,
            vec![Box::new(over), Box::new(300.0f32), Box::new(litres)],
        )
    };
    assert_eq!(call(&mut level, "fill_from_clouds", 100.0), Ok(0.0), "no sky");

    let home = level.world.spawn();
    let sky_here = SkyHere {
        held: 1.2,
        room: 0.5,
        rain: 0.0,
    };
    level.world.insert(home, sky_here);
    let all = |level: &mut Level| sky(&level.world).unwrap().1.held * 1000.0 + level.litres(bucket);
    // As much as is asked for, then as much as there is room for.
    let got = call(&mut level, "fill_from_clouds", 300.0).unwrap();
    assert!((got - 300.0).abs() < 1e-3, "{got}");
    let got = call(&mut level, "fill_from_clouds", 5000.0).unwrap();
    assert!((got - 700.0).abs() < 1e-3, "{got}");
    assert!((level.litres(bucket) - 1000.0).abs() < 1e-3);
    assert!((all(&mut level) - 1200.0).abs() < 1e-3);
    // The sky takes what it has room for.
    let gave = call(&mut level, "pour_into_clouds", 400.0).unwrap();
    assert!((gave - 400.0).abs() < 1e-3, "{gave}");
    let gave = call(&mut level, "pour_into_clouds", 5000.0).unwrap();
    assert!((gave - 600.0).abs() < 1e-3, "{gave}");
    assert!((all(&mut level) - 1200.0).abs() < 1e-3);
    level.assert_exact();

    let oil = level.attach(
        home,
        FluidContainerComponent {
            start_litres: 5.0,
            fluid: "oil".into(),
            ..Default::default()
        },
    );
    level.play(0.1);
    let args: Vec<Box<dyn Any>> = vec![Box::new(over), Box::new(300.0f32), Box::new(1.0f64)];
    let wrong = level.call::<FluidContainerComponent, f64>(oil, "pour_into_clouds", args);
    assert!(wrong.is_err(), "oil does not rise");
}

#[test]
fn rain_fills_a_dry_pond_while_it_falls() {
    let mut level = Level::new();
    let object = level.object("Pond", [16.0, -1.5, 16.0]);
    level.attach(
        object,
        FluidPortComponent {
            kind: FluidPortKind::Rain,
            catchment_m2: 10_000.0,
            radius: 3.0,
            ..Default::default()
        },
    );
    let home = level.world.spawn();
    // A shower of 36 mm an hour: 0.1 m³ a second on the whole catchment.
    let shower = SkyHere {
        held: 0.0,
        room: 0.0,
        rain: 1e-5,
    };
    level.world.insert(home, SkyHere { rain: 0.0, ..shower });
    level.play(2.0);
    assert_eq!(level.surface([16.0, 0.0, 16.0]), None, "dry");

    level.world.insert(home, shower);
    level.play(61.0);
    let volume = level.fluid(|world| world.in_tiles().m3());
    assert!((volume - 6.0).abs() < 0.2, "{volume} m³ in a minute");
    let level_now = level.surface([16.0, 0.0, 16.0]).expect("wet");
    assert!(level_now > -2.0 && level_now < -1.9, "{level_now}");

    // It stops, within a second.
    level.world.insert(home, SkyHere { rain: 0.0, ..shower });
    level.play(1.1);
    let stopped = level.fluid(|world| world.in_tiles().m3());
    level.play(5.0);
    assert_eq!(level.fluid(|world| world.in_tiles().m3()), stopped);
    level.assert_exact();
}

/// Land at 1 m with a hall in it from -5 to -2 m, 20 m in from the shore and 1 km
/// from the level's middle, where one looks from at first, and a tunnel
/// to that from the sea when it is dug.
struct Hall(Mutex<(bool, ChangeLog)>);

impl SolidSource for Hall {
    fn columns(&self, area: &ColumnArea, out: &mut SolidColumns) -> bool {
        let is_open = self.0.lock().unwrap().0;
        for (column, [x, z]) in area.centres() {
            let hall = (40.0..56.0).contains(&x) && (1004.0..1028.0).contains(&z);
            let tunnel = is_open && (20.0..40.0).contains(&x) && (1014.0..1018.0).contains(&z);
            match () {
                () if x < 20.0 => out.add(column, f64::NEG_INFINITY, -6.0),
                () if hall || tunnel => {
                    out.add(column, f64::NEG_INFINITY, -5.0);
                    out.add(column, -2.0, 1.0);
                }
                () => out.add(column, f64::NEG_INFINITY, 1.0),
            }
        }
        true
    }

    fn changes(&self, cursor: u64, out: &mut Vec<Region>) -> u64 {
        self.0.lock().unwrap().1.since(cursor, out)
    }
}

struct HallHere(Arc<Hall>);

inventory::submit! {
    SolidsRegistration {
        origin: env!("CARGO_PKG_NAME"),
        name: "test.hall",
        sources: |world, out| {
            out.extend(world.query::<&HallHere>().map(|(entity, hall)| PlacedSource {
                id: entity.bits(),
                of: None,
                source: hall.0.clone(),
            }));
        },
    }
}

#[test]
fn a_cave_is_drawn_dry_for_who_is_near_and_fills_when_it_is_dug_open() {
    let mut level = Level::on(|_, _, _| f64::NEG_INFINITY);
    let hall = Arc::new(Hall(Mutex::default()));
    let ground = level.world.spawn();
    level.world.insert(ground, HallHere(hall.clone()));
    let sea = level_object(&mut level.world, [0.0; 3]);
    level.world.insert(sea, SeaHere(0.0));
    let inside = DVec3::new(48.0, -4.0, 1016.0);
    let drawn = |level: &Level| level.world.query::<&SurfaceChange>().count();

    level.play(0.5);
    let felt = |level: &Level| Liquids::of(&level.world).at(inside).map(|wet| wet.depth);
    felt(&level);
    level.play(0.2);
    assert_eq!(
        felt(&level),
        None,
        "it has no way to the sea, which is found once somebody asks"
    );
    assert_eq!(drawn(&level), 0, "nobody is near it");

    level.world.set_asset_focus(inside.into());
    level.play(0.5);
    assert_eq!(drawn(&level), 1);
    let stats = level.fluid(|world| world.stats());
    assert_eq!(
        (stats.tiles, stats.squares_at_rest),
        (0, 0),
        "to look at it costs no water"
    );

    {
        let (is_open, changes) = &mut *hall.0.lock().unwrap();
        *is_open = true;
        changes.push(Region::around(
            DVec3::new(30.0, -3.5, 1016.0),
            DVec3::new(10.0, 1.5, 2.0),
        ));
    }
    level.play(0.5);
    assert_eq!(felt(&level), None, "the water is on its way");
    level.play(40.0);
    let depth = felt(&level).expect("it ran in");
    // Up to its roof at least, 2 m over there.
    assert!((1.9..4.3).contains(&depth), "{depth}");
    level.assert_exact();
}

/// A game that is paused still ticks, so that its menus work, and no time goes
/// by in it.
#[test]
fn water_that_runs_waits_while_the_game_is_paused() {
    let mut level = Level::new();
    level.pond();
    let bucket = level.bucket(1000.0);
    level.play(0.2);
    for metre in 21..=40 {
        level.ground.dig(f64::from(metre));
        level.play(0.05);
    }
    let paused = |level: &mut Level, frames: usize| {
        for _ in 0..frames {
            tick_live_components(&mut level.world, &level.hub, 0.0, 1, &mut level.state);
            level.session().unwrap().wait();
            level.hub.flush(FlushPoint::AfterSystems);
        }
    };
    let all = |level: &Level| -> Vec<_> {
        level.fluid(|world| world.tiles().flat_map(fluids_sim::TileView::wet_columns).collect())
    };
    level.fluid(|world| assert!(world.stats().awake > 0, "it runs through the channel"));
    let before = all(&level);
    paused(&mut level, 120);
    assert!(all(&level) == before, "a column moved while the game was paused");

    // A menu can still use a bucket, exactly.
    let water: Box<dyn Any> = Box::new(Vec3::new(16.0, -1.5, 16.0));
    let filled: f64 = level
        .call::<FluidContainerComponent, _>(bucket, "fill_from", vec![water, Box::new(50.0f64)])
        .unwrap();
    assert!(filled > 0.0);
    paused(&mut level, 10);
    assert_eq!(level.litres(bucket), filled);
    level.assert_exact();

    // The time it was paused does not come back in a jump: a tenth of a second
    // later no more has run than in that.
    let valley = |level: &Level| {
        level.fluid(|world| {
            let tiles = world.tiles().flat_map(fluids_sim::TileView::wet_columns);
            tiles.count()
        })
    };
    let wet = valley(&level);
    level.play(0.1);
    assert!(all(&level) != before, "it runs on");
    assert!(
        valley(&level) < wet + 200,
        "{wet} columns were wet, and now {}",
        valley(&level)
    );
    level.play_until_still();
    level.assert_exact();
    let below = level.surface([60.0, -5.0, 16.0]).expect("the water is in the valley");
    assert!(below > -5.95, "{below}");
}

/// What no fluid world can go by does nothing, and the Problems panel says
/// why, while the level is edited too.
#[test]
fn a_component_with_a_bad_number_says_so_and_does_nothing() {
    let mut level = Level::new();
    let pond = level.pond();
    let vent = level.object("Vent", [16.0, 0.5, 8.0]);
    let vent = level.attach(vent, FluidPortComponent::default());
    level.bucket(10.0);
    assert_eq!(findings::findings(&level.world), []);

    let bad_sizes = [0.0, -5.0, f32::NAN, f32::INFINITY];
    for size in bad_sizes {
        level.world.get_mut::<FluidBodyComponent>(pond).unwrap().size = [28.0, size];
        let found = findings::findings(&level.world);
        assert_eq!(found.len(), 1, "{size}: {found:?}");
        assert!(found[0].title.contains("Pond"), "{found:?}");
        assert!(found[0].detail.contains(&format!("size is {size}")), "{found:?}");
        level.play(0.1);
        assert_eq!(level.surface([16.0, -1.0, 16.0]), None, "{size}");
        level.assert_exact();
    }
    level.world.get_mut::<FluidBodyComponent>(pond).unwrap().size = [28.0; 2];
    for litres in [-1.0, f32::NAN, f32::INFINITY, 1.0e30] {
        level
            .world
            .get_mut::<FluidPortComponent>(vent)
            .unwrap()
            .litres_per_second = litres;
        let found = findings::findings(&level.world);
        assert!(found[0].detail.starts_with("litres_per_second is"), "{found:?}");
        level.play(0.1);
        level.assert_exact();
    }
    // Put right, all of it is there again.
    level
        .world
        .get_mut::<FluidPortComponent>(vent)
        .unwrap()
        .litres_per_second = 0.0;
    level.play(0.1);
    assert_eq!(findings::findings(&level.world), []);
    assert_eq!(level.surface([16.0, -1.0, 16.0]), Some(-0.5));
}
