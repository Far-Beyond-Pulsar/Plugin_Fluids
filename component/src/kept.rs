//! What of the fluid world is not as the level made it, in the scene, so that
//! a saved game and a server that keeps its world have it with everything
//! else.
//!
//! Before the game is saved ([`keep`]) the session writes it into objects of
//! its own: one with the bodies, and one for each region of 4 x 4 squares, so
//! that only regions that changed are written again. The next session that
//! finds such objects ([`found`]) begins with what they say. Squares are
//! copied here on the tick, and encoded when the component is.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use engine_class_derive::{engine_class, world_component};
use fluids_sim::{
    Ball, BallId, BodyId, FluidId, Saved, SavedBody, SavedSquare, Settings, TileKey, World as FluidWorld,
};
use pulsar_scene_model::attachments::{self, NewInstance};
use pulsar_scene_model::world_ext::{SceneWorldExt, SpawnObject};
use pulsar_scenedb::{Entity, World};
use pulsar_world_registry::{ComponentPayload, WorldComponentClass, attach_component};
use serde::{Deserialize, Serialize};

use crate::fluids;

/// Squares along a region, as a power of two.
const REGION: u32 = 2;
/// The first byte of what is encoded: a later layout has another.
const LAYOUT: u8 = 1;

/// Part of what a saved game knows of the fluid. The fluid session makes,
/// writes and removes these; no level has one.
#[engine_class(category = "Fluids", default, clone, debug, serialize, deserialize)]
#[serde(default)]
pub struct FluidStateComponent {
    pub(crate) state: State,
}

#[world_component]
impl FluidStateComponent {}

/// Which part of the world a [`State`] is: a region, by the number of its
/// ground and where it is on that, or the bodies.
pub(crate) type Part = Option<(u32, [i32; 2])>;

/// A part of the fluid world, to be shared and not changed.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(into = "Packed", from = "Packed")]
pub(crate) struct State(Arc<Kept>);

#[derive(Default, PartialEq)]
struct Kept {
    part: Part,
    /// A column's width in metres.
    cell: f64,
    /// The planets it is on.
    balls: BTreeMap<BallId, Ball>,
    /// Which world its squares' numbers are of ([`crate::simulation`]). None
    /// when they were read.
    made: Option<u32>,
    bodies: BTreeMap<BodyId, SavedBody>,
    /// Each with the number it had in that world.
    squares: BTreeMap<TileKey, (u64, Arc<SavedSquare>)>,
}

impl fmt::Debug for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("State")
            .field("part", &self.0.part)
            .field("bodies", &self.0.bodies.len())
            .field("squares", &self.0.squares.len())
            .finish()
    }
}

/// A [`State`] as it is written.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Packed {
    part: Part,
    cell: f64,
    /// Planets: the number of each, its radius, and how it pulls.
    balls: Vec<(u32, f64, f64)>,
    /// The fluids' names, by the numbers they have in `data`.
    fluids: Vec<String>,
    /// Bodies and squares as `fluids_sim` writes them, in base64.
    data: String,
}

impl From<State> for Packed {
    fn from(State(kept): State) -> Self {
        let mut data = vec![LAYOUT];
        data.extend((kept.bodies.len() as u32).to_le_bytes());
        for (id, body) in &kept.bodies {
            data.extend(id.0.to_le_bytes());
            body.write(&mut data);
        }
        data.extend((kept.squares.len() as u32).to_le_bytes());
        for (key, (_, square)) in &kept.squares {
            key.write(&mut data);
            square.write(&mut data);
        }
        let balls = kept.balls.iter();
        Self {
            part: kept.part,
            cell: kept.cell,
            balls: balls.map(|(id, ball)| (id.0, ball.radius, ball.gravity)).collect(),
            fluids: fluids::names(),
            data: BASE64_STANDARD.encode(data),
        }
    }
}

impl From<Packed> for State {
    fn from(packed: Packed) -> Self {
        let kept = packed.open().unwrap_or_else(|| {
            tracing::error!("saved fluid can not be read: it is as the level has it");
            Kept::default()
        });
        Self(Arc::new(kept))
    }
}

impl Packed {
    fn open(&self) -> Option<Kept> {
        let size = Settings::default().cell;
        let ball = |&(id, radius, gravity): &(u32, f64, f64)| {
            let is_one = id < BallId::END && radius >= 1.0 && radius.is_finite() && gravity.is_finite();
            is_one.then(|| (BallId(id), Ball::new(radius, gravity, size)))
        };
        let mut kept = Kept {
            part: self.part,
            cell: self.cell,
            balls: self.balls.iter().map(ball).collect::<Option<_>>()?,
            ..Kept::default()
        };
        if self.data.is_empty() {
            return Some(kept);
        }
        let ids: Vec<FluidId> = self.fluids.iter().map(|name| fluids::known(name)).collect();
        let now = |id: FluidId| ids.get(usize::from(id.0)).copied().unwrap_or(FluidId(0));
        let data = BASE64_STANDARD.decode(&self.data).ok()?;
        let from = &mut data.strip_prefix(&[LAYOUT])?;
        for _ in 0..word(from)? {
            let id = BodyId(word(from)?);
            let mut body = SavedBody::read(from)?;
            body.rename(now);
            kept.bodies.insert(id, body);
        }
        for _ in 0..word(from)? {
            let key = TileKey::read(from)?;
            let mut square = SavedSquare::read(from)?;
            square.rename(now);
            kept.squares.insert(key, (0, Arc::new(square)));
        }
        Some(kept)
    }
}

fn word(from: &mut &[u8]) -> Option<u32> {
    let (word, rest) = from.split_first_chunk()?;
    *from = rest;
    Some(u32::from_le_bytes(*word))
}

/// The world's parts, those of `before` where nothing changed. `made` says
/// which world it is.
pub(crate) fn parts(world: &FluidWorld, made: u32, before: &BTreeMap<Part, State>) -> BTreeMap<Part, State> {
    let of = |part| Kept {
        part,
        cell: world.settings().cell.metres(),
        made: Some(made),
        ..Kept::default()
    };
    let mut parts = BTreeMap::new();
    let bodies: BTreeMap<_, _> = world.changed_bodies().collect();
    let ball = |id: BallId| Some((id, *world.ball(id)?));
    if !bodies.is_empty() {
        let on = bodies.values().filter_map(|body| ball(body.spec.area.ball()?));
        let balls = on.collect();
        let kept = Kept {
            bodies,
            balls,
            ..of(None)
        };
        parts.insert(None, kept);
    }
    for (key, number) in world.changed_squares() {
        let region = Some((key.land.number(), [key.x >> REGION, key.y >> REGION]));
        let old = before.get(&region).filter(|old| old.0.made == Some(made));
        let square = match old.and_then(|old| old.0.squares.get(&key)) {
            Some((was, square)) if *was == number => square.clone(),
            _ => match world.saved_square(key) {
                Some(square) => Arc::new(square),
                None => continue,
            },
        };
        let kept = parts.entry(region).or_insert_with(|| Kept {
            balls: key.land.on_ball().and_then(|(id, _)| ball(id)).into_iter().collect(),
            ..of(region)
        });
        kept.squares.insert(key, (number, square));
    }
    let same = |a: &Kept, b: &Kept| {
        // A square whose number is the same is the same.
        let numbers = |kept: &Kept| {
            kept.squares
                .iter()
                .map(|(key, kept)| (*key, kept.0))
                .collect::<Vec<_>>()
        };
        a.made == b.made && a.balls == b.balls && a.bodies == b.bodies && numbers(a) == numbers(b)
    };
    parts
        .into_iter()
        .map(|(part, kept)| match before.get(&part) {
            Some(old) if same(&old.0, &kept) => (part, old.clone()),
            _ => (part, State(Arc::new(kept))),
        })
        .collect()
}

/// The objects there are, each with its component's instance.
fn objects(world: &World) -> BTreeMap<Part, (Entity, State)> {
    world
        .query::<&FluidStateComponent>()
        .map(|(instance, component)| (component.state.0.part, (instance, component.state.clone())))
        .collect()
}

/// Whether a saved game left its fluid here.
pub(crate) fn is_here(world: &World) -> bool {
    world.query::<&FluidStateComponent>().next().is_some()
}

/// What the scene's objects say, for a world with columns `cell` metres wide.
pub(crate) fn found(world: &World, cell: f64) -> Option<Saved> {
    let mut saved = Saved {
        cell: Settings::default().cell,
        balls: BTreeMap::new(),
        bodies: BTreeMap::new(),
        squares: BTreeMap::new(),
    };
    for (_, State(kept)) in objects(world).into_values() {
        if kept.bodies.is_empty() && kept.squares.is_empty() {
            continue;
        }
        if kept.cell != cell {
            tracing::error!(
                "the saved fluid has columns of {} m and not {cell} m: every body is full again",
                kept.cell
            );
            return None;
        }
        saved.balls.extend(&kept.balls);
        saved
            .bodies
            .extend(kept.bodies.iter().map(|(id, body)| (*id, body.clone())));
        let squares = kept.squares.iter();
        saved
            .squares
            .extend(squares.map(|(key, (_, square))| (*key, SavedSquare::clone(square))));
    }
    Some(saved)
}

/// Makes the scene's objects say what `now` answers, given what they say.
pub(crate) fn keep(world: &mut World, now: impl FnOnce(&BTreeMap<Part, State>) -> Option<BTreeMap<Part, State>>) {
    let there = objects(world);
    let before = there.iter().map(|(part, (_, state))| (*part, state.clone())).collect();
    let Some(now) = now(&before) else { return };
    for (part, (instance, _)) in &there {
        if !now.contains_key(part) {
            remove(world, *instance);
        }
    }
    for (part, state) in now {
        match there.get(&part) {
            Some((_, old)) if Arc::ptr_eq(&old.0, &state.0) => {}
            Some((instance, _)) => {
                world.insert(*instance, FluidStateComponent { state });
            }
            None => add(world, part, state),
        }
    }
}

fn add(world: &mut World, part: Part, state: State) {
    let (id, name) = match part {
        None => ("fluid-state".to_string(), "Fluid state".to_string()),
        Some((land, [x, y])) => (
            format!("fluid-state.{land}.{x}.{y}"),
            format!("Fluid state {land}: {x}, {y}"),
        ),
    };
    let object = SpawnObject {
        stable_id: Some(id),
        ..SpawnObject::new(name)
    };
    let object = match world.spawn_object(object) {
        Ok(object) => object,
        Err(error) => return tracing::error!("the fluid is not saved: {error}"),
    };
    let class = NewInstance::new(FluidStateComponent::REGISTRATION.class_name);
    let payload = ComponentPayload::Value(Box::new(FluidStateComponent { state }));
    if let Err(error) = attach_component(world, object, class, payload) {
        world.despawn_tree(object);
        tracing::error!("the fluid is not saved: {error}");
    }
}

fn remove(world: &mut World, instance: Entity) {
    if let Some(object) = attachments::owner_of(world, instance) {
        world.despawn_tree(object);
    }
}

/// Takes the objects away: the fluid they told of is gone.
pub(crate) fn forget(world: &mut World) {
    for (instance, _) in objects(world).into_values() {
        remove(world, instance);
    }
}
