//! The game thread's side of a session's fluid world.
//!
//! The first fluid component that begins play starts the session's fluid
//! thread and the last one to end stops it. Each frame [`step`] looks at
//! every fluid component once, hands over the ones that are not what they
//! were, the scene's solid things when those changed, and the time.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use editor_task_queue::{ServiceDescription, ServiceHandle, ThreadRole};
use fluids_sim::{Place, Style};
use glam::DVec3;
use helio_water_api::LiveSurface;
use pulsar_class::replication::has_authority;
use pulsar_component_lifecycle::{ActorCx, SessionKind, SessionScope, WorldActor};
use pulsar_scene_model::hierarchy_transform::world_matrix_of;
use pulsar_scene_model::world_ext::SceneWorldExt;
use pulsar_scene_model::{Name, Transform, TransformValue, Transient, Visibility};
use pulsar_scenedb::{Component, Entity, World};
use pulsar_world_registry::SystemContext;

use crate::events::Ids;
use crate::ground::{self, Source, to_sim};
use crate::kept;
use crate::picture::Picture;
use crate::simulation::{Point, Shared, Thing};
use crate::{FluidBodyComponent, FluidContainerComponent, FluidPortComponent, FluidSensorComponent};

/// The level's setting (World Settings) that shows its fluids as blocks.
pub const BLOCKS_SETTING: &str = "fluids_as_blocks";

/// Frames between looks for an object that is not there.
const LOOK_AGAIN: u64 = 30;

/// A component that puts something in the fluid world.
pub(crate) trait InFluid: Component {
    /// What it puts there now, or why it can not.
    fn thing(&self, scene: &mut Scene<'_>) -> Result<Thing, String>;
}

/// Where a component is, and what is around it.
pub(crate) struct Scene<'a> {
    world: &'a World,
    names: &'a mut Names,
    /// The object the component is on.
    pub owner: Entity,
}

impl Scene<'_> {
    /// A point of the component's object, in the fluid world's axes.
    pub fn point(&self, offset: [f32; 3]) -> [f64; 3] {
        self.point_of(self.owner, offset)
    }

    fn point_of(&self, object: Entity, offset: [f32; 3]) -> [f64; 3] {
        let offset = DVec3::from_array(offset.map(f64::from));
        let point = world_matrix_of(self.world, object).map_or(offset, |matrix| matrix.transform_point3(offset));
        to_sim(point.to_array())
    }

    /// An object as the end of a port.
    pub fn end_at(&self, object: Entity, radius: f32) -> Point {
        let place = Place {
            at: self.point_of(object, [0.0; 3]),
            radius: f64::from(radius),
        };
        Point::Object(object, place)
    }

    pub fn object(&mut self, name: &str) -> Option<Entity> {
        self.names.find(self.world, name)
    }
}

/// Objects by name, found once.
#[derive(Default)]
struct Names {
    found: HashMap<String, (Option<Entity>, u64)>,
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
}

type Describe = fn(&World, Entity, &mut Scene<'_>) -> Option<Result<Thing, String>>;

fn describe<T: InFluid>(world: &World, instance: Entity, scene: &mut Scene<'_>) -> Option<Result<Thing, String>> {
    world.get::<T>(instance).map(|component| component.thing(scene))
}

struct Member {
    instance: Entity,
    owner: Entity,
    describe: Describe,
    /// What the fluid world was last told.
    told: Option<Result<Thing, String>>,
}

impl Member {
    fn tell(&mut self, world: &World, names: &mut Names, shared: &Shared) {
        let owner = self.owner;
        let now = (self.describe)(world, self.instance, &mut Scene { world, names, owner });
        if now == self.told {
            return;
        }
        if let Some(Err(problem)) = &now {
            tracing::warn!(object = ?owner, "a fluid component does nothing: {problem}");
        }
        shared.change(self.instance, now.clone().and_then(Result::ok));
        self.told = now;
    }
}

/// A session's fluid world. A resource of the session's scope; its `Drop`
/// joins the thread.
pub struct FluidSession {
    shared: Arc<Shared>,
    thread: Option<ServiceHandle<()>>,
    /// The components in play, by the instance's bits.
    members: BTreeMap<u64, Member>,
    names: Names,
    sources: Vec<Source>,
    /// The scene's [`kept`] objects are of this session's world.
    keeps: bool,
    /// It began with a saved world, and not every component has had its turn
    /// to claim what is its own.
    came_back: bool,
    events: Option<Ids>,
    /// The objects that hold each fluid's surface, by the fluid.
    drawn: BTreeMap<u16, Entity>,
    drawn_at: Option<[f64; 3]>,
    /// The game time until which it glides, and how far behind it is drawn.
    glides_until: f64,
    behind: f32,
}

impl FluidSession {
    fn start(kind: SessionKind, style: Style) -> Self {
        let shared = Arc::new(Shared::drawn(style));
        let worker = shared.clone();
        let thread = editor_task_queue::spawn_service(
            ServiceDescription::new("Fluid simulation", "fluids", "Pulsar-Fluids", ThreadRole::Service)
                .owner("fluids_plugin"),
            move |ctx| crate::simulation::run(&worker, kind != SessionKind::Headless, ctx),
        )
        .inspect_err(|error| tracing::error!("could not start the fluid thread: {error}"))
        .ok();
        Self {
            shared,
            thread,
            members: BTreeMap::new(),
            names: Names::default(),
            sources: Vec::new(),
            keeps: false,
            came_back: false,
            events: None,
            drawn: BTreeMap::new(),
            drawn_at: None,
            glides_until: 0.0,
            behind: 0.0,
        }
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// Begins with the fluid of a saved game, if the scene has one.
    fn come_back(&mut self, world: &World) {
        if self.keeps || !kept::is_here(world) {
            return;
        }
        self.keeps = true;
        let cell = fluids_sim::Settings::default().cell.metres();
        if let Some(saved) = kept::found(world, cell) {
            self.shared.restore(saved);
            self.came_back = true;
        }
    }

    /// Writes what containers hold in their components.
    fn settle(&mut self, world: &mut World) {
        for (instance, contents) in self.shared.poured() {
            let Some(mut container) = world.get_mut::<FluidContainerComponent>(instance) else {
                continue;
            };
            container.hold(&contents);
            // The fluid world told this, so it is not told back.
            if let Some(member) = self.members.get_mut(&instance.bits())
                && let Some(Ok(Thing::Container { holds, .. })) = &mut member.told
            {
                *holds = contents;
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
        for &object in self.drawn.values() {
            if let Some(mut surface) = world.get_mut::<LiveSurface>(object) {
                surface.behind = behind;
            }
        }
    }

    /// Puts the surface in the scene, an object a fluid.
    fn draw(&mut self, world: &mut World, picture: Picture) {
        self.drawn.retain(|fluid, object| {
            let stays = picture.surfaces.contains_key(fluid) && world.is_alive(*object);
            if !stays && world.is_alive(*object) {
                world.despawn_tree(*object);
            }
            stays
        });
        let transform = TransformValue {
            position: picture.origin,
            ..TransformValue::default()
        };
        for (fluid, surface) in picture.surfaces {
            let object = *self.drawn.entry(fluid).or_insert_with(|| {
                // No id or name, so nothing lists or saves it.
                world.spawn_bundle((Transform::new(transform), Visibility::default(), Transient))
            });
            if self.drawn_at != Some(picture.origin) {
                world.insert(object, Transform::new(transform));
            }
            world.insert(
                object,
                LiveSurface {
                    behind: self.behind,
                    ..surface
                },
            );
        }
        self.drawn_at = Some(picture.origin);
        self.glides_until = picture.until;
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

/// The session's fluid world, on every fluid component in play: how a
/// component's methods reach it. Never saved.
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

fn begin<T: InFluid>(world: &mut World, cx: &mut ActorCx<'_>, instance: Entity) {
    let (owner, kind) = (cx.entity, cx.kind());
    let blocks = cx
        .session()
        .setting(BLOCKS_SETTING)
        .and_then(serde_json::Value::as_bool);
    let style = if blocks == Some(true) {
        Style::Blocks
    } else {
        Style::Smooth
    };
    let session = cx.session().get_or_insert_with(|| FluidSession::start(kind, style));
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
    member.tell(world, &mut session.names, &session.shared);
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
    if session.members.is_empty() {
        for (_, object) in std::mem::take(&mut session.drawn) {
            world.despawn_tree(object);
        }
        kept::forget(world);
        scope.remove_resource::<FluidSession>();
    }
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
    FluidSensorComponent
);

/// One frame, on the game thread.
pub fn step(ctx: &mut SystemContext<'_>) {
    profiling::profile_scope!("Fluids::Frame");
    let Some(session) = ctx.runtime.scope_mut().resource_mut::<FluidSession>() else {
        return;
    };
    session.settle(ctx.world);
    let world: &World = ctx.world;
    session.shared.follow(!has_authority(world));
    let sources = pulsar_solids::sources(world);
    if !ground::same(&sources, &session.sources) {
        session.sources.clone_from(&sources);
        session.shared.set_sources(sources);
    }
    session.names.frame += 1;
    for member in session.members.values_mut() {
        member.tell(world, &mut session.names, &session.shared);
    }
    if std::mem::take(&mut session.came_back) {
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
            ids.publish(crossing.owner, crossing.sensor, crossing.submerged);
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
        session.keeps = false;
        session.names = Names::default();
        session.shared.level_ended();
    }
}
