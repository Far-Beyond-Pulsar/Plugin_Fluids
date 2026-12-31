//! The game thread's side of a session's fluid world.
//!
//! The first fluid component that begins play starts the session's fluid
//! thread, or a sea the level has ([`crate::seas`]), and the last of them to go
//! stops it. Each frame [`step`] looks at every fluid component and sea once,
//! hands over the ones that are not what they were, the scene's solid things
//! when those changed, and the time.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use editor_task_queue::{ServiceDescription, ServiceHandle, ThreadRole};
use engine_backend::scene::level_streaming::sources::streaming_sources;
use fluids_sim::{Amount, BodySpec, Contents, FluidId, Place, Spot};
use glam::{DMat4, DVec3};
use helio_water_api::{LiveSurface, SurfaceChange};
use pulsar_class::replication::has_authority;
use pulsar_component_lifecycle::{ActorCx, SessionKind, SessionScope, WorldActor};
use pulsar_events::gamma::DynValue;
use pulsar_scene_model::hierarchy_transform::world_matrix_of;
use pulsar_scene_model::world_ext::SceneWorldExt;
use pulsar_scene_model::{Name, Transient, Visibility};
use pulsar_scenedb::{Component, Entity, World};
use pulsar_world_registry::SystemContext;

use crate::events::{self, Ids};
use crate::findings::{self, Limit, SettingFindings};
use crate::fluids;
use crate::globes::Globes;
use crate::ground::{self, Source};
use crate::kept;
use crate::picture::{Part, Picture, Shown, Site};
use crate::rules::Rules;
use crate::seas;
use crate::simulation::{Point, Sensed, Shared, Thing};
use crate::{
    FluidBodyComponent, FluidContainerComponent, FluidFireComponent, FluidPortComponent, FluidSensorComponent,
};

/// Frames between looks for an object that is not there.
const LOOK_AGAIN: u64 = 30;
/// Frames until an object is told again how much it rains there: the clouds
/// over it do not go by faster.
const RAIN_AGAIN: u64 = 60;

/// A component that puts something in the fluid world.
pub(crate) trait InFluid: Component {
    /// Its numbers, each with how far it goes. With one that is not in there it
    /// puts nothing.
    fn limits(&self) -> Vec<Limit>;
    /// What it puts there now, or why it can not.
    fn thing(&self, scene: &mut Scene<'_>) -> Result<Thing, Not>;
}

/// Why a component puts nothing in the fluid world.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Not {
    /// It may be on a planet that is still being made.
    Yet,
    /// By the level's rules.
    Now,
    Ever(String),
}

impl<T: Into<String>> From<T> for Not {
    fn from(problem: T) -> Self {
        Self::Ever(problem.into())
    }
}

/// Where a component is, and what is around it.
pub(crate) struct Scene<'a> {
    world: &'a World,
    names: &'a mut Names,
    pub globes: &'a Globes,
    pub rules: &'a Rules,
    /// The object the component is on.
    pub owner: Entity,
}

impl Scene<'_> {
    /// What takes an object to its place in the world, once it is known what
    /// that is a place of.
    pub fn object_at(&self, object: Entity) -> Result<DMat4, Not> {
        let at = world_matrix_of(self.world, object).unwrap_or(DMat4::IDENTITY);
        if self.globes.is_coming(at.w_axis.truncate()) {
            return Err(Not::Yet);
        }
        Ok(at)
    }

    /// A point of the component's object, as the fluid world has it.
    pub fn spot(&self, offset: [f32; 3]) -> Result<Spot, Not> {
        let offset = DVec3::from_array(offset.map(f64::from));
        let at = self.object_at(self.owner)?;
        Ok(self.globes.spot(at.transform_point3(offset)))
    }

    /// An object as the end of a port of what lies on the ground, or of one of
    /// these gases.
    pub fn end_at(&self, object: Entity, radius: f32, gas: Option<Option<FluidId>>) -> Result<Point, Not> {
        let place = Place {
            at: self.globes.spot(self.object_at(object)?.w_axis.truncate()),
            radius: f64::from(radius),
        };
        Ok(Point::Object(object, place, gas))
    }

    pub fn object(&mut self, name: &str) -> Option<Entity> {
        self.names.find(self.world, name)
    }

    /// What rains on the component's object: metres of water a second.
    pub fn rain(&mut self) -> Result<f64, Not> {
        let at = self.object_at(self.owner)?.w_axis.truncate();
        Ok(self.names.rain(self.world, self.owner, at) * self.rules.rain)
    }
}

/// Objects by name, found once, and how much it rained on them, each with
/// when that was looked up.
#[derive(Default)]
struct Names {
    found: HashMap<String, (Option<Entity>, u64)>,
    rain: HashMap<Entity, (f64, u64)>,
    frame: u64,
}

impl Names {
    fn find(&mut self, world: &World, name: &str) -> Option<Entity> {
        let is_it = |entity: Entity| world.get::<Name>(entity).is_some_and(|its| its.0 == name);
        match self.found.get(name) {
            Some((Some(entity), _)) if is_it(*entity) => return Some(*entity),
            Some((None, looked)) if self.frame < looked + LOOK_AGAIN => return None,
            _ => {}
        }
        let found = world
            .query::<&Name>()
            .find(|(_, its)| its.0 == name)
            .map(|(entity, _)| entity);
        self.found.insert(name.to_string(), (found, self.frame));
        found
    }

    fn rain(&mut self, world: &World, object: Entity, at: DVec3) -> f64 {
        match self.rain.get(&object) {
            Some((rain, looked)) if self.frame < looked + RAIN_AGAIN => *rain,
            _ => {
                let rain = pulsar_air::clouds::rain(world, at);
                self.rain.insert(object, (rain, self.frame));
                rain
            }
        }
    }
}

type Describe = fn(&World, Entity, &mut Scene<'_>) -> Option<Result<Thing, Not>>;

fn describe<T: InFluid>(world: &World, instance: Entity, scene: &mut Scene<'_>) -> Option<Result<Thing, Not>> {
    let component = world.get::<T>(instance)?;
    Some(match findings::check(&component.limits()) {
        Ok(()) => component.thing(scene),
        Err(problem) => Err(Not::Ever(problem)),
    })
}

struct Member {
    instance: Entity,
    owner: Entity,
    describe: Describe,
    /// What the fluid world was last told.
    told: Option<Result<Thing, Not>>,
}

impl Member {
    /// Tells the fluid world what the component puts there now. False while
    /// that is not known.
    fn tell(&mut self, world: &World, names: &mut Names, globes: &Globes, rules: &Rules, shared: &Shared) -> bool {
        let owner = self.owner;
        let mut scene = Scene {
            world,
            names,
            globes,
            rules,
            owner,
        };
        let now = (self.describe)(world, self.instance, &mut scene);
        let same = match (&now, &self.told) {
            (Some(Err(Not::Yet)), _) => return false,
            (Some(Ok(now)), Some(Ok(told))) => now.is_same(told, globes),
            (now, told) => now == told,
        };
        if same {
            return true;
        }
        if let Some(Err(Not::Ever(problem))) = &now {
            tracing::warn!(object = ?owner, "a fluid component does nothing: {problem}");
        }
        shared.change(self.instance, now.clone().and_then(Result::ok));
        self.told = now;
        true
    }
}

/// A session's fluid world. A resource of the session's scope; its `Drop`
/// joins the thread.
pub struct FluidSession {
    shared: Arc<Shared>,
    thread: Option<ServiceHandle<()>>,
    /// The components in play, by the instance's bits.
    members: BTreeMap<u64, Member>,
    /// The level's seas as the fluid world was told of them, by the bits of
    /// their objects.
    seas: BTreeMap<u64, (Entity, Thing)>,
    names: Names,
    sources: Vec<Source>,
    globes: Arc<Globes>,
    rules: Rules,
    findings: SettingFindings,
    /// Somebody sees it: this is no server.
    draws: bool,
    /// The scene's [`kept`] objects are of this session's world.
    keeps: bool,
    /// It began with a saved world, and not every component has had its turn
    /// to claim what is its own.
    came_back: bool,
    events: Option<Ids>,
    /// The objects that hold the picture's parts, and where each is.
    drawn: BTreeMap<Part, (Entity, Site)>,
    /// The game time until which it glides, and how far behind it is drawn.
    glides_until: f64,
    behind: f32,
}

impl FluidSession {
    fn start(kind: SessionKind, rules: Rules) -> Self {
        let shared = Arc::new(Shared::by(rules.clone()));
        let draws = kind != SessionKind::Headless;
        if !draws {
            shared.show();
        }
        let worker = shared.clone();
        let thread = editor_task_queue::spawn_service(
            ServiceDescription::new("Fluid simulation", "fluids", "Pulsar-Fluids", ThreadRole::Service)
                .owner("fluids_plugin"),
            move |ctx| crate::simulation::run(&worker, draws, ctx),
        )
        .inspect_err(|error| tracing::error!("could not start the fluid thread: {error}"))
        .ok();
        Self {
            shared,
            thread,
            members: BTreeMap::new(),
            seas: BTreeMap::new(),
            names: Names::default(),
            sources: Vec::new(),
            globes: Arc::default(),
            rules,
            findings: SettingFindings::default(),
            draws,
            keeps: false,
            came_back: false,
            events: None,
            drawn: BTreeMap::new(),
            glides_until: 0.0,
            behind: 0.0,
        }
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// Begins with the fluid of a saved game, if the scene has one.
    fn come_back(&mut self, world: &mut World) {
        if self.keeps || !kept::is_here(world) {
            return;
        }
        if !self.rules.saved {
            // Of a game that was saved while the level said so.
            kept::forget(world);
            return;
        }
        self.keeps = true;
        if let Some(saved) = kept::found(world, self.rules.world.cell) {
            self.shared.restore(saved);
            // It may not be as the level has it.
            self.shared.show();
            self.came_back = true;
        }
    }

    /// Writes what containers hold in their components, and tells of it.
    fn settle(&mut self, world: &mut World) {
        // What comes from the ground comes in whole depths of a column.
        let least = self.rules.world.cell.amount_per_depth();
        for (instance, contents) in self.shared.poured() {
            let Some(mut container) = world.get_mut::<FluidContainerComponent>(instance) else {
                continue;
            };
            container.hold(&contents);
            // The fluid world told this, so it is not told back.
            if let Some(member) = self.members.get_mut(&instance.bits())
                && let Some(Ok(Thing::Container { holds, capacity, .. })) = &mut member.told
            {
                let held = std::mem::replace(holds, contents);
                if let Some(ids) = &self.events {
                    tell_of_change(ids, (member.owner, instance), *capacity, least, &held, holds);
                }
            }
        }
    }

    /// Moves the surface on to where it is at `now`, in game time.
    fn glide(&mut self, world: &mut World, now: f64) {
        let behind = (self.glides_until - now).max(0.0) as f32;
        if behind == self.behind {
            return;
        }
        self.behind = behind;
        for &(object, _) in self.drawn.values() {
            if let Some(mut surface) = world.get_mut::<LiveSurface>(object) {
                surface.behind = behind;
            } else if let Some(mut change) = world.get_mut::<SurfaceChange>(object) {
                change.behind = behind;
            }
        }
    }

    /// Puts the picture in the scene, an object a part.
    fn draw(&mut self, world: &mut World, picture: Picture) {
        self.shared.show();
        self.drawn.retain(|part, (object, _)| {
            let stays = picture.parts.contains_key(part) && world.is_alive(*object);
            if !stays && world.is_alive(*object) {
                world.despawn_tree(*object);
            }
            stays
        });
        for (part, (site, shown)) in picture.parts {
            let (object, at) = self.drawn.entry(part).or_insert_with(|| {
                // No id or name, so nothing lists or saves it.
                let object = world.spawn_bundle((site.transform(&self.globes), Visibility::default(), Transient));
                (object, site)
            });
            if *at != site {
                *at = site;
                world.insert(*object, site.transform(&self.globes));
            }
            let behind = self.behind;
            match shown {
                Shown::Surface(surface) => world.insert(*object, LiveSurface { behind, ..surface }),
                Shown::Change(change) => world.insert(*object, SurfaceChange { behind, ..change }),
                Shown::Medium(medium) => world.insert(*object, medium),
                Shown::Light(light) => world.insert(*object, light),
            };
        }
        self.glides_until = picture.until;
    }

    /// Takes the surfaces on planets along with them.
    fn carry(&self, world: &mut World) {
        for (object, site) in self.drawn.values() {
            if site.ball.is_some() && world.is_alive(*object) {
                world.insert(*object, site.transform(&self.globes));
            }
        }
    }

    /// Looks at the scene's solid things and planets.
    fn look(&mut self, world: &World, level: DVec3) -> bool {
        let sources = pulsar_solids::sources(world);
        let globes = Globes::of(world, level, || sources.clone());
        if !ground::same(&sources, &self.sources) {
            self.sources.clone_from(&sources);
            self.shared.set_sources(sources);
        }
        let moved = globes != *self.globes;
        if moved {
            self.globes = Arc::new(globes);
            self.shared.set_globes(self.globes.clone());
        }
        moved
    }

    /// Tells the fluid world of the level's seas, and whoever asks for one of
    /// the fluid world. False while it is not known what one goes round.
    fn tell_of(&mut self, world: &mut World, seas: Vec<(Entity, Result<BodySpec, Not>)>) -> bool {
        let mut gone = std::mem::take(&mut self.seas);
        let mut all_told = true;
        for (object, spec) in seas {
            let told = gone.remove(&object.bits());
            let Ok(spec) = spec else {
                all_told = false;
                continue;
            };
            let sea = Thing::Body(spec);
            let sea = match told {
                Some((_, told)) if sea.is_same(&told, &self.globes) => told,
                _ => {
                    self.shared.change(object, Some(sea.clone()));
                    world.insert(object, FluidLink(self.shared.clone()));
                    sea
                }
            };
            self.seas.insert(object.bits(), (object, sea));
        }
        for (object, _) in gone.into_values() {
            self.shared.change(object, None);
            if world.is_alive(object) {
                world.remove::<FluidLink>(object);
            }
        }
        all_told
    }

    /// Tells the fluid world from where it is looked at.
    fn see(&self, world: &World) {
        if self.draws {
            let sources = streaming_sources(world);
            let from = sources.iter().map(|source| DVec3::from_array(source.position));
            self.shared.set_eyes(from.map(|eye| self.globes.spot(eye)).collect());
        }
    }

    fn is_idle(&self) -> bool {
        self.members.is_empty() && self.seas.is_empty()
    }

    /// Waits until the fluid thread is done with every frame so far.
    pub fn wait(&self) {
        if self.thread.is_some() {
            self.shared.wait();
        }
    }
}

impl Drop for FluidSession {
    fn drop(&mut self) {
        self.shared.stop();
        if let Some(thread) = self.thread.take() {
            // A panic of its own is in its task's log.
            let _ = thread.join();
        }
    }
}

/// Tells what a container got and lost, and whether that filled or emptied it.
/// With less room than the `least` that comes from the ground it is full.
fn tell_of_change(
    ids: &Ids,
    (owner, container): (Entity, Entity),
    capacity: Amount,
    least: i64,
    held: &Contents,
    holds: &Contents,
) {
    let mut change = holds.clone();
    for (fluid, amount) in held.parts() {
        change.add(fluid, -amount);
    }
    for (fluid, amount) in change.parts() {
        let event = if amount > Amount::ZERO {
            events::FILLED
        } else {
            events::POURED
        };
        let says = [DynValue::Str(fluids::name(fluid)), DynValue::F64(amount.litres().abs())];
        ids.publish(event, owner, container, &says);
    }
    let is_full = |contents: &Contents| (capacity - contents.total()).0 < least;
    if is_full(holds) && !is_full(held) {
        ids.publish(events::FULL, owner, container, &[]);
    }
    if holds.is_empty() && !held.is_empty() {
        ids.publish(events::EMPTY, owner, container, &[]);
    }
}

/// The session's fluid world, on every fluid component in play and on the
/// objects of seas: how a component's methods reach it, and whatever floats.
/// Never saved.
pub(crate) struct FluidLink(Arc<Shared>);

impl FluidLink {
    pub fn shared(&self) -> &Arc<Shared> {
        &self.0
    }

    pub fn of(world: &World, instance: Entity) -> Result<&Shared, String> {
        world
            .get::<Self>(instance)
            .map(|link| &*link.0)
            .ok_or_else(|| "the fluid component is not in play".to_string())
    }
}

/// The session's fluid world, and the thread that it runs on.
fn running(scope: &mut SessionScope) -> &mut FluidSession {
    let kind = scope.kind();
    let mut problems = Vec::new();
    let rules = Rules::of(scope, &mut problems);
    let session = scope.get_or_insert_with(|| FluidSession::start(kind, rules.clone()));
    if session.rules != rules {
        session.shared.set_rules(rules.clone());
        session.rules = rules;
    }
    session.findings.tell(problems);
    session
}

fn begin<T: InFluid>(world: &mut World, cx: &mut ActorCx<'_>, instance: Entity) {
    let owner = cx.entity;
    let level = pulsar_gravity::level(cx.session());
    let session = running(cx.session());
    session.shared.follow(!has_authority(world));
    world.insert(instance, FluidLink(session.shared.clone()));
    let mut member = Member {
        instance,
        owner,
        describe: describe::<T>,
        told: None,
    };
    session.come_back(world);
    // A script may use it in this same frame.
    if !pulsar_gravity::wells(world).is_empty() {
        session.look(world, level);
    }
    member.tell(
        world,
        &mut session.names,
        &session.globes,
        &session.rules,
        &session.shared,
    );
    session.members.insert(instance.bits(), member);
}

fn end(world: &mut World, cx: &mut ActorCx<'_>) {
    let Some(instance) = cx.instance else { return };
    if world.is_alive(instance) {
        world.remove::<FluidLink>(instance);
    }
    let scope = cx.session();
    let Some(session) = scope.resource_mut::<FluidSession>() else {
        return;
    };
    session.members.remove(&instance.bits());
    session.shared.change(instance, None);
    if session.is_idle() {
        stop(world, scope);
    }
}

/// Nothing of the level is in the fluid world any more.
fn stop(world: &mut World, scope: &mut SessionScope) {
    let Some(mut session) = scope.remove_resource::<FluidSession>() else {
        return;
    };
    for (object, _) in std::mem::take(&mut session.drawn).into_values() {
        if world.is_alive(object) {
            world.despawn_tree(object);
        }
    }
    kept::forget(world);
}

macro_rules! in_play {
    ($($component:ty),*) => {$(
        impl WorldActor for $component {
            fn enabled(&self) -> bool {
                self.enabled
            }

            fn begin_play(world: &mut World, cx: &mut ActorCx<'_>, instance: Entity) {
                begin::<Self>(world, cx, instance);
            }

            fn end_play(world: &mut World, cx: &mut ActorCx<'_>) {
                end(world, cx);
            }
        }
    )*};
}

in_play!(
    FluidBodyComponent,
    FluidPortComponent,
    FluidContainerComponent,
    FluidSensorComponent,
    FluidFireComponent
);

/// One frame, on the game thread.
pub fn step(ctx: &mut SystemContext<'_>) {
    profiling::profile_scope!("Fluids::Frame");
    let scope = ctx.runtime.scope_mut();
    let level = pulsar_gravity::level(scope);
    if scope.resource::<FluidSession>().is_none() {
        if !scope.kind().is_playing() || !seas::are_in(ctx.world) {
            return;
        }
        running(scope);
    }
    let session = running(scope);
    session.come_back(ctx.world);
    session.settle(ctx.world);
    session.shared.follow(!has_authority(ctx.world));
    if session.look(ctx.world, level) {
        session.carry(ctx.world);
    }
    session.shared.set_air(pulsar_air::air(ctx.world));
    session.see(ctx.world);
    let seas = seas::seas(ctx.world, &session.globes);
    let mut all_told = session.tell_of(ctx.world, seas);
    let world: &World = ctx.world;
    session.names.frame += 1;
    for member in session.members.values_mut() {
        all_told &= member.tell(
            world,
            &mut session.names,
            &session.globes,
            &session.rules,
            &session.shared,
        );
    }
    if all_told && session.is_idle() {
        stop(ctx.world, scope);
        return;
    }
    // What was saved waits for the planet it is on.
    if session.came_back && all_told {
        session.came_back = false;
        session.shared.all_placed();
    }
    let now = session.shared.frame(f64::from(ctx.delta_seconds));
    if let Some(picture) = session.shared.picture() {
        session.draw(ctx.world, picture);
    }
    session.glide(ctx.world, now);

    if !session.events.as_ref().is_some_and(|ids| ids.are_on(ctx.events)) {
        session.events = Some(Ids::on(ctx.events));
    }
    if let Some(ids) = &session.events {
        for crossing in session.shared.crossings() {
            let gas = |gas| vec![DynValue::Str(fluids::name(gas))];
            let (event, says) = match crossing.what {
                Sensed::Submerged => (events::SUBMERGED, Vec::new()),
                Sensed::Surfaced => (events::SURFACED, Vec::new()),
                Sensed::GasCame(which) => (events::GAS_CAME, gas(which)),
                Sensed::GasLeft(which) => (events::GAS_LEFT, gas(which)),
            };
            ids.publish(event, crossing.owner, crossing.sensor, &says);
        }
    }
}

/// The game is about to be saved: what of the fluid is not as the level made
/// it goes into the scene, where the save finds it.
pub fn before_save(world: &mut World, scope: &mut SessionScope) {
    profiling::profile_scope!("Fluids::BeforeSave");
    let Some(session) = scope.resource_mut::<FluidSession>() else {
        return;
    };
    // The components of a level that was just loaded have not begun.
    if !session.keeps && kept::is_here(world) {
        return;
    }
    if !session.rules.saved {
        // What containers hold goes with whoever carries them.
        kept::forget(world);
        session.settle(world);
        return;
    }
    session.keeps = true;
    let shared = session.shared.clone();
    kept::keep(world, |before| shared.with(|simulation| simulation.parts(before)));
    session.settle(world);
}

/// The game left a level: its water goes. What outlives the level, such as a
/// player's bucket, keeps what it holds.
pub fn level_ended(_world: &mut World, scope: &mut SessionScope) {
    if let Some(session) = scope.resource_mut::<FluidSession>() {
        session.sources.clear();
        session.globes = Arc::default();
        session.keeps = false;
        session.names = Names::default();
        session.shared.level_ended();
    }
}
