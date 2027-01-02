//! The fluid world of a game with several players: the server's, and what
//! each player sees of it.
//!
//! Every machine steps the whole fluid by itself, so between two messages it
//! runs on as it should. The server says how its own stands, a square of
//! 32 x 32 columns or a body at a time, and the others are put right by it:
//!
//! - A square that changed for the first time or came to rest is told at
//!   once. One that goes on moving is told again every half second, or as
//!   often as [`MOVING_BYTES_PER_S`] allows, the one that waited longest
//!   first ([`Teller`]).
//! - A player's machine takes in what it is told where that shows
//!   ([`Follower`]). What moved there and not on the server goes back to
//!   what the server said last, or to how the level was made.
//! - A brick of air with gas or fire in it is told of likewise, a second
//!   apart at least and within [`AIR_BYTES_PER_S`].
//! - Every program numbers its fluids by itself ([`crate::fluids`]), so the
//!   server says what its numbers mean, and what names one that is not heard
//!   of yet waits for that.
//! - A bucket or a tank holds what the server says. A script there moves no
//!   fluid: the server's does.
//!
//! It costs what moves. A lake nobody touched is never spoken of.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use fluids_sim::{
    Amount, BallId, BodyId, BodySpec, BrickKey, Contents, FluidId, SavedBrick, SavedSquare, Standing, Terrain, TileKey,
    World as Fluid,
};
use pulsar_scene_model::attachments;
use pulsar_scene_model::world_ext::SceneWorldExt;
use pulsar_scenedb::{Entity, World};
use pulsar_world_registry::WorldComponentClass;

use crate::FluidContainerComponent;
use crate::fluids;
use crate::globes::hash;
use crate::session::FluidLink;
use crate::simulation::{Shared, is_same};

/// What squares that go on moving may take of every player's connection.
const MOVING_BYTES_PER_S: f64 = 64.0 * 1024.0;
/// What bricks of air may take of it.
const AIR_BYTES_PER_S: f64 = 32.0 * 1024.0;
/// Steps between two times the same brick of air is told.
const AIR_AGAIN: u64 = 30;
/// Steps between two times the same moving square is told, and a body whose
/// level moves.
const AGAIN: u64 = 15;
/// Squares told in one call at most: encoding one takes some 20 microseconds
/// of the game's thread.
const MOST_AT_ONCE: usize = 32;
/// Metres a level moves before it is told again: less than shows.
const LEVEL_STEP: f64 = 0.001;
/// Metres a moving square may be off what it was told and stay as it is: its
/// own motion is smoother than a correction nobody would see the need of.
const NEAR_ENOUGH: f64 = 0.02;
/// The part of a cubic metre that gas may be off likewise.
const THIN_ENOUGH: f64 = 0.02;
/// Steps between looks for what is not as the server has it, and how long it
/// may be so: the server's word may be on its way.
const LOOK_EVERY: u64 = 15;
const GRACE: u64 = 60;

/// What a message is about, in the top bits of its key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Subject {
    /// The server tells of its fluid, and what the fluids are by their ids.
    Fluid,
    /// By a hash of its [`TileKey`], which its messages begin with. Two of a
    /// world have the same by a chance of one in 10^10, and then one of them
    /// is told of.
    Square(u64),
    /// By a hash of its [`BrickKey`], as a square is.
    Brick(u64),
    Body(BodyId),
    /// The container of this place in the scene, by a hash of its name.
    Container(u64),
}

const HASH: u64 = u64::MAX >> 2;
/// Set where no other subject has a bit.
const BRICK: u64 = 1 << 61;

impl Subject {
    fn square(key: TileKey) -> Self {
        let mut bytes = Vec::new();
        key.write(&mut bytes);
        Self::Square(hash(bytes) & HASH)
    }

    fn brick(key: BrickKey) -> Self {
        let mut bytes = Vec::new();
        key.write(&mut bytes);
        Self::Brick(hash(bytes) & (BRICK - 1))
    }

    fn key(self) -> u64 {
        match self {
            Self::Fluid => 0,
            Self::Brick(brick) => BRICK | brick,
            Self::Square(square) => 1 << 62 | square,
            Self::Body(id) => 2 << 62 | u64::from(id.0),
            Self::Container(name) => 3 << 62 | name,
        }
    }

    fn of(key: u64) -> Self {
        match key >> 62 {
            0 if key & BRICK != 0 => Self::Brick(key & (BRICK - 1)),
            0 => Self::Fluid,
            1 => Self::Square(key & HASH),
            2 => Self::Body(BodyId(key as u32)),
            _ => Self::Container(key & HASH),
        }
    }
}

/// What a server's players were told of its fluid.
#[derive(Default)]
pub(crate) struct Teller {
    /// Nobody was told anything.
    anew: bool,
    /// How many fluids there were when they were told of.
    fluids: usize,
    /// Which world it was: after a failure it is another ([`crate::simulation`]).
    rebuilt: u32,
    /// The step each square was told at.
    squares: HashMap<TileKey, u64>,
    /// Squares to tell now.
    due: BTreeSet<TileKey>,
    /// Those told already that go on moving, by when they are told again.
    again: BTreeSet<(u64, TileKey)>,
    bodies: HashMap<BodyId, (u64, Standing)>,
    /// Bricks of air: the step each was told at, and its number then and
    /// whether something went on in it.
    bricks: HashMap<BrickKey, (u64, (u64, bool))>,
    containers: HashMap<Entity, Poured>,
    /// Bytes moving squares may take now, as of step `counted`, and air.
    room: f64,
    air_room: f64,
    counted: u64,
}

impl Teller {
    pub fn start_over(&mut self) {
        *self = Self {
            anew: true,
            rebuilt: self.rebuilt,
            ..Self::default()
        };
    }

    /// Says what is new of a world.
    pub fn tell(&mut self, world: &mut Fluid, rebuilt: u32, say: &mut dyn FnMut(u64, Vec<u8>)) {
        let now = world.steps_taken();
        let stirred = world.stirred();
        if std::mem::replace(&mut self.fluids, world.fluids().len()) != world.fluids().len() {
            say(Subject::Fluid.key(), fluids::references().join("\n").into_bytes());
        }
        if std::mem::take(&mut self.anew) {
            self.rebuilt = rebuilt;
            self.due = world.changed_squares().map(|(key, _)| key).collect();
            self.counted = now;
        } else if std::mem::replace(&mut self.rebuilt, rebuilt) != rebuilt {
            // Its steps start over too.
            self.due.extend(self.squares.keys());
            self.due.extend(world.changed_squares().map(|(key, _)| key));
            self.again.clear();
            self.bodies.values_mut().for_each(|told| told.0 = 0);
            self.bricks.values_mut().for_each(|told| *told = (0, (u64::MAX, false)));
            self.counted = now;
        }
        for key in stirred {
            match self.squares.get(&key) {
                Some(told) if world.tile_at(key).is_some_and(|tile| tile.is_awake()) => {
                    self.again.insert((told + AGAIN, key));
                }
                _ => {
                    self.due.insert(key);
                }
            }
        }
        self.tell_bodies(world, now, say);

        let mut left = MOST_AT_ONCE;
        while left > 0
            && let Some(key) = self.due.pop_first()
        {
            left -= usize::from(self.tell_square(world, key, now, say) > 0);
        }
        let seconds = now.saturating_sub(self.counted) as f64 / f64::from(world.settings().steps_per_second);
        self.room = (self.room + seconds * MOVING_BYTES_PER_S).min(MOVING_BYTES_PER_S);
        self.air_room = (self.air_room + seconds * AIR_BYTES_PER_S).min(AIR_BYTES_PER_S);
        self.counted = now;
        self.tell_bricks(world, now, &mut left, say);
        while left > 0
            && self.room > 0.0
            && let Some((when, key)) = self.again.first().copied()
            && when <= now
        {
            left -= 1;
            self.room -= self.tell_square(world, key, now, say) as f64;
        }
    }

    /// Returns the bytes it took.
    fn tell_square(&mut self, world: &Fluid, key: TileKey, now: u64, say: &mut dyn FnMut(u64, Vec<u8>)) -> usize {
        if let Some(told) = self.squares.get(&key) {
            self.again.remove(&(told + AGAIN, key));
        }
        let mut piece = Vec::new();
        key.write(&mut piece);
        let Some(square) = world.saved_square(key) else {
            // It is as the level has it, and they know that unless they were
            // told something else.
            if self.squares.remove(&key).is_some() {
                say(Subject::square(key).key(), piece);
            }
            return 0;
        };
        // With its body, for that may be told of later, or not again.
        match square.body().and_then(|id| Some((id, world.stands(id)?))) {
            Some((id, standing)) => {
                piece.push(1);
                piece.extend(id.0.to_le_bytes());
                standing.write(&mut piece);
            }
            None => piece.push(0),
        }
        square.write(&mut piece);
        let bytes = piece.len();
        say(Subject::square(key).key(), piece);
        self.squares.insert(key, now);
        bytes
    }

    /// Those it was not told of first, then the one that waited longest.
    fn tell_bricks(&mut self, world: &Fluid, now: u64, left: &mut usize, say: &mut dyn FnMut(u64, Vec<u8>)) {
        let there = world.changed_bricks();
        self.bricks.retain(|key, _| {
            let stays = there.contains_key(key);
            if !stays {
                let mut piece = Vec::new();
                key.write(&mut piece);
                say(Subject::brick(*key).key(), piece);
            }
            stays
        });
        let stirred = world.stirred_bricks();
        let due = there.into_iter().filter_map(|(key, number)| {
            let state = (number, stirred.contains(&key));
            let told = self.bricks.get(&key).copied();
            let is_due = told.is_none_or(|(when, was)| was != state && now >= when + AIR_AGAIN);
            is_due.then_some((told.map(|(when, _)| when), key, state))
        });
        let mut due: Vec<_> = due.collect();
        due.sort_unstable();
        for (told, key, state) in due {
            if *left == 0 || (told.is_some() && self.air_room <= 0.0) {
                break;
            }
            let mut piece = Vec::new();
            key.write(&mut piece);
            piece.push(state.1.into());
            world.saved_brick(key).write(&mut piece);
            *left -= 1;
            self.air_room -= piece.len() as f64;
            say(Subject::brick(key).key(), piece);
            self.bricks.insert(key, (now, state));
        }
    }

    fn tell_bodies(&mut self, world: &Fluid, now: u64, say: &mut dyn FnMut(u64, Vec<u8>)) {
        let standing: HashMap<_, _> = world.standing().collect();
        self.bodies.retain(|id, _| {
            let stays = standing.contains_key(id);
            if !stays {
                say(Subject::Body(*id).key(), Vec::new());
            }
            stays
        });
        for (id, standing) in standing {
            let same = |told: &Standing| {
                told.spec == standing.spec && told.is_alike(&standing) && told.off(&standing) < LEVEL_STEP
            };
            match self.bodies.get(&id) {
                Some((when, told)) if same(told) || now < when + AGAIN => continue,
                _ => {}
            }
            let mut piece = Vec::new();
            standing.write(&mut piece);
            say(Subject::Body(id).key(), piece);
            self.bodies.insert(id, (now, standing));
        }
    }

    /// Says what the containers of the scene hold now.
    pub fn tell_containers(&mut self, scene: &World, shared: &Shared, say: &mut dyn FnMut(u64, Vec<u8>)) {
        let now = self.counted;
        let holds: BTreeMap<u64, (Entity, Contents)> = scene
            .query::<(&FluidContainerComponent, &FluidLink)>()
            .filter_map(|(container, _)| Some((container.bits(), (container, shared.contents(container)?))))
            .collect();
        self.containers.retain(|container, told| {
            let stays = holds.contains_key(&container.bits());
            if !stays {
                say(told.key, Vec::new());
            }
            stays
        });
        for (container, holds) in holds.into_values() {
            match self.containers.get(&container) {
                Some(told) if told.holds == holds || now < told.when + AGAIN => continue,
                _ => {}
            }
            let Some(name) = Name::of(scene, container) else {
                continue;
            };
            let key = Subject::Container(name.hash()).key();
            say(key, name.with(&holds));
            let when = now;
            self.containers.insert(container, Poured { key, when, holds });
        }
    }
}

/// What was told of a container, and the step it was told at.
struct Poured {
    key: u64,
    when: u64,
    holds: Contents,
}

/// Which container it is, on every machine: of the object with this id, the
/// `nth` it has.
#[derive(Debug, PartialEq)]
struct Name {
    object: String,
    nth: u8,
}

/// The containers on an object, in one order everywhere.
fn containers(scene: &World, object: Entity) -> impl Iterator<Item = Entity> + '_ {
    let class = FluidContainerComponent::REGISTRATION.class_name;
    let instances = attachments::instances(scene, object).into_iter();
    instances.filter(move |instance| attachments::meta(scene, *instance).is_some_and(|meta| meta.class_name == class))
}

impl Name {
    fn of(scene: &World, container: Entity) -> Option<Self> {
        let object = attachments::owner_of(scene, container)?;
        let nth = containers(scene, object).position(|other| other == container)?;
        Some(Self {
            object: scene.stable_id_of(object)?.to_owned(),
            nth: nth.try_into().ok()?,
        })
    }

    fn find(&self, scene: &World) -> Option<Entity> {
        containers(scene, scene.entity_for(&self.object)?).nth(self.nth.into())
    }

    /// Two containers of one game have the same by a chance of one in
    /// 10^12, and then the later one is told of.
    fn hash(&self) -> u64 {
        hash(self.object.bytes().chain([self.nth])) & HASH
    }

    fn with(&self, holds: &Contents) -> Vec<u8> {
        let mut piece = vec![self.nth];
        piece.extend((self.object.len() as u32).to_le_bytes());
        piece.extend(self.object.bytes());
        for (fluid, amount) in holds.parts() {
            piece.extend(fluid.0.to_le_bytes());
            piece.extend(amount.0.to_le_bytes());
        }
        piece
    }

    fn read(piece: &[u8]) -> Option<(Self, Contents)> {
        let (&nth, rest) = piece.split_first()?;
        let (length, rest) = rest.split_first_chunk()?;
        let (object, rest) = rest.split_at_checked(u32::from_le_bytes(*length) as usize)?;
        let object = String::from_utf8(object.to_vec()).ok()?;
        let (parts, []) = rest.as_chunks::<10>() else {
            return None;
        };
        let mut holds = Contents::default();
        for part in parts {
            let (fluid, amount) = part.split_first_chunk()?;
            let amount = Amount(i64::from_le_bytes(amount.try_into().ok()?));
            if amount.0 > 0 {
                holds.add(FluidId(u16::from_le_bytes(*fluid)), amount);
            }
        }
        Some((Self { object, nth }, holds))
    }
}

/// A square as the server told of it, with its body as that names it.
#[derive(Clone, Debug)]
pub(crate) struct Square {
    square: SavedSquare,
    body: Option<(BodyId, Standing)>,
}

impl Square {
    fn read(piece: &[u8]) -> Option<Self> {
        let (&has_body, rest) = piece.split_first()?;
        let from = &mut &*rest;
        let body = if has_body == 1 {
            let (id, rest) = from.split_first_chunk()?;
            *from = rest;
            Some((BodyId(u32::from_le_bytes(*id)), Standing::read(from)?))
        } else {
            None
        };
        let square = SavedSquare::read(from)?;
        from.is_empty().then_some(Self { square, body })
    }
}

/// A brick of air as the server told of it.
#[derive(Clone, Debug)]
pub(crate) struct Brick {
    /// Something goes on in it: the server says more by itself.
    moves: bool,
    brick: SavedBrick,
}

/// Something the server said.
#[derive(Debug)]
pub(crate) enum Heard {
    /// It tells of its fluid from now on.
    Fluid,
    /// `None`: it is as the level has it.
    Square(TileKey, Option<Box<Square>>),
    /// `None`: there is nothing in it but air.
    Brick(BrickKey, Option<Brick>),
    /// `None`: it is as the level has it, or gone.
    Body(BodyId, Option<Standing>),
    Container(Entity, Contents),
}

impl Heard {
    /// The body it is of, or that a square is part of.
    pub fn spec(&self) -> Option<&BodySpec> {
        match self {
            Self::Body(_, standing) => Some(&standing.as_ref()?.spec),
            Self::Square(_, square) => Some(&square.as_ref()?.body.as_ref()?.1.spec),
            _ => None,
        }
    }
}

/// The fluids of this program by the server's ids.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ids(Vec<FluidId>);

impl Ids {
    fn read(piece: &[u8]) -> Option<Self> {
        let names = std::str::from_utf8(piece).ok()?;
        Some(Self(names.lines().map(fluids::known).collect()))
    }

    fn of(&self, id: FluidId) -> Option<FluidId> {
        let known = self.0.get(usize::from(id.0)).copied();
        // Those of every game have the same everywhere.
        known.or((usize::from(id.0) < fluids::built_in()).then_some(id))
    }
}

/// Reads a message. `Ok(None)`: what it is of is not here yet.
fn read(scene: &World, ids: &Ids, key: u64, piece: &[u8]) -> Result<Option<Heard>, String> {
    let is_known = Cell::new(true);
    let name = |id| {
        ids.of(id).unwrap_or_else(|| {
            is_known.set(false);
            id
        })
    };
    let mut heard = read_as_told(scene, key, piece)?;
    match &mut heard {
        Some(Heard::Square(_, Some(told))) => {
            told.square.rename(name);
            if let Some((_, standing)) = &mut told.body {
                standing.rename(name);
            }
        }
        Some(Heard::Brick(_, Some(told))) => told.brick.rename(name),
        Some(Heard::Body(_, Some(standing))) => standing.rename(name),
        Some(Heard::Container(_, holds)) => {
            let mut here = Contents::default();
            holds.parts().for_each(|(fluid, amount)| here.add(name(fluid), amount));
            *holds = here;
        }
        _ => {}
    }
    Ok(heard.filter(|_| is_known.get()))
}

/// Reads a message, with the server's ids.
fn read_as_told(scene: &World, key: u64, piece: &[u8]) -> Result<Option<Heard>, String> {
    let unreadable = || "unreadable".to_string();
    Ok(Some(match Subject::of(key) {
        Subject::Fluid => Heard::Fluid,
        Subject::Square(_) => {
            let from = &mut &*piece;
            let key = TileKey::read(from).ok_or_else(unreadable)?;
            let square = (!from.is_empty()).then(|| Square::read(from).ok_or_else(unreadable));
            Heard::Square(key, square.transpose()?.map(Box::new))
        }
        Subject::Brick(_) => {
            let from = &mut &*piece;
            let key = BrickKey::read(from).ok_or_else(unreadable)?;
            let brick = |from: &mut &[u8]| {
                let (&moves, rest) = from.split_first()?;
                *from = rest;
                let brick = SavedBrick::read(key, from)?;
                from.is_empty().then_some(Brick {
                    moves: moves == 1,
                    brick,
                })
            };
            let brick = (!from.is_empty()).then(|| brick(from).ok_or_else(unreadable));
            Heard::Brick(key, brick.transpose()?)
        }
        Subject::Body(id) if piece.is_empty() => Heard::Body(id, None),
        Subject::Body(id) => Heard::Body(id, Some(Standing::read(&mut &*piece).ok_or_else(unreadable)?)),
        Subject::Container(_) if piece.is_empty() => return Ok(None),
        Subject::Container(_) => {
            let (name, holds) = Name::read(piece).ok_or_else(unreadable)?;
            let Some(container) = name.find(scene).filter(|it| scene.get::<FluidLink>(*it).is_some()) else {
                return Ok(None);
            };
            Heard::Container(container, holds)
        }
    }))
}

/// The session's fluid world, if it has one: every component in play leads to
/// the same.
fn shared(scene: &World) -> Option<&Shared> {
    scene.query::<&FluidLink>().next().map(|(_, link)| &**link.shared())
}

/// Says what players do not know of the fluid.
pub fn news(scene: &World, anew: bool, say: &mut dyn FnMut(u64, Vec<u8>)) {
    profiling::profile_scope!("Fluids::Tell");
    if let Some(shared) = shared(scene) {
        shared.tell(scene, anew, say);
    }
}

/// Takes in what the server said. `false` while there is no fluid here.
pub fn hear(scene: &mut World, key: u64, piece: &[u8]) -> Result<bool, String> {
    let Some(shared) = shared(scene) else { return Ok(false) };
    // A container that is gone has nobody to tell.
    let gone = piece.is_empty() && matches!(Subject::of(key), Subject::Container(_));
    if Subject::of(key) == Subject::Fluid {
        shared.name_fluids(Ids::read(piece).ok_or("unreadable")?);
    }
    match read(scene, &shared.fluid_ids(), key, piece)? {
        Some(heard) => shared.hear(heard),
        None => return Ok(gone),
    }
    Ok(true)
}

/// What a player's machine knows of the server's fluid.
#[derive(Default)]
pub(crate) struct Follower {
    /// The server tells of it: what it said nothing of is as the level has it.
    follows: bool,
    /// What it said last of each square that is not as the level has it.
    squares: HashMap<TileKey, Square>,
    /// And of each brick of air with something in it.
    bricks: HashMap<BrickKey, Brick>,
    /// The bodies here by the server's names.
    names: HashMap<BodyId, BodyId>,
    /// How the bodies here should stand, by their own names.
    bodies: HashMap<BodyId, Standing>,
    /// Bodies on planets that are not here yet, by the server's names.
    waiting: BTreeMap<BodyId, Standing>,
    /// Since when squares and bodies here may not be as the server has them.
    astray: HashMap<TileKey, u64>,
    astray_air: HashMap<BrickKey, u64>,
    uneven: HashMap<BodyId, u64>,
}

/// Whether what a body stands on is in the world.
fn is_here(world: &Fluid, body: &BodySpec) -> bool {
    body.area.ball().is_none_or(|ball| world.ball(ball).is_some())
}

impl Follower {
    /// Takes in what the server said.
    pub fn hear(&mut self, world: &mut Fluid, ground: &dyn Terrain, heard: Vec<Heard>) {
        let mut squares = Vec::new();
        for heard in heard {
            match heard {
                Heard::Fluid => self.follows = true,
                Heard::Square(key, Some(square)) => {
                    if let Some((id, standing)) = &square.body
                        && is_here(world, &standing.spec)
                    {
                        let own = self.own(world, *id, standing);
                        self.bodies.insert(own, standing.clone());
                    }
                    self.squares.insert(key, *square);
                    squares.push(key);
                }
                Heard::Square(key, None) => {
                    self.squares.remove(&key);
                    squares.push(key);
                }
                Heard::Brick(key, brick) => {
                    self.astray_air.remove(&key);
                    match brick {
                        Some(brick) => drop(self.bricks.insert(key, brick)),
                        None => drop(self.bricks.remove(&key)),
                    }
                    self.put_brick(world, ground, key);
                }
                Heard::Body(id, Some(standing)) if !is_here(world, &standing.spec) => {
                    self.waiting.insert(id, standing);
                }
                Heard::Body(id, Some(standing)) => {
                    let own = self.own(world, id, &standing);
                    world.stand(own, &standing);
                    self.bodies.insert(own, standing);
                }
                Heard::Body(id, None) => {
                    self.waiting.remove(&id);
                    let own = self.names.remove(&id);
                    own.and_then(|own| self.bodies.remove(&own));
                }
                Heard::Container(..) => {}
            }
        }
        let far = |key: &TileKey| {
            // One that rests is as it stays: it is taken to the last unit.
            let near = self.squares.get(key).is_some_and(|told| {
                told.square.moves()
                    && world.tile_at(*key).is_some_and(|tile| tile.is_awake())
                    && world.off(*key, Some(&told.square)) < NEAR_ENOUGH
            });
            !near
        };
        squares.retain(far);
        self.put(world, ground, squares);
    }

    /// All of it again: the world here is a new one.
    pub fn start_over(&mut self, world: &mut Fluid, ground: &dyn Terrain) {
        self.names.clear();
        self.bodies.clear();
        self.uneven.clear();
        let squares = self.squares.keys().copied().collect();
        self.put(world, ground, squares);
        self.astray_air.clear();
        for key in self.bricks.keys() {
            self.put_brick(world, ground, *key);
        }
    }

    /// The world here has these balls now: what the server said of them is
    /// taken in.
    pub fn balls_came(&mut self, world: &mut Fluid, ground: &dyn Terrain, came: &[BallId]) {
        let on_one = |ball: Option<BallId>| ball.is_some_and(|ball| came.contains(&ball));
        if !self.follows || came.is_empty() {
            return;
        }
        let bodies = self
            .waiting
            .extract_if(.., |_, standing| on_one(standing.spec.area.ball()));
        let bodies = bodies.map(|(id, standing)| Heard::Body(id, Some(standing))).collect();
        self.hear(world, ground, bodies);
        let squares = self.squares.keys().copied();
        let squares = squares.filter(|key| on_one(key.land.on_ball().map(|(ball, _)| ball)));
        self.put(world, ground, squares.collect());
        for key in self.bricks.keys() {
            if on_one(key.square.land.on_ball().map(|(ball, _)| ball)) {
                self.put_brick(world, ground, *key);
            }
        }
    }

    /// Makes a brick of air what the server said it is.
    fn put_brick(&self, world: &mut Fluid, ground: &dyn Terrain, key: BrickKey) {
        let brick = self.bricks.get(&key).map(|told| told.brick.clone());
        world.put_brick(key, brick.unwrap_or_default(), ground);
    }

    /// Puts back the air that is not as the server has it, after a while: gas
    /// where it has none, and what moves here or is gone and is at rest there.
    fn look_at_air(&mut self, world: &mut Fluid, ground: &dyn Terrain, now: u64) {
        let here = world.changed_bricks();
        let stirred = world.stirred_bricks();
        let strays = here.keys().filter(|key| !self.bricks.contains_key(key));
        let at_rest = self.bricks.iter().filter(|(_, told)| !told.moves).map(|(key, _)| key);
        let off = at_rest.filter(|key| stirred.contains(key) || !here.contains_key(key));
        let off: BTreeSet<BrickKey> = strays.chain(off).copied().collect();
        self.astray_air.retain(|key, _| off.contains(key));
        for key in off {
            if now >= *self.astray_air.entry(key).or_insert(now) + GRACE {
                self.astray_air.remove(&key);
                let told = self.bricks.get(&key).map(|told| &told.brick);
                if told.is_none_or(|told| told.off(&world.saved_brick(key)) > THIN_ENOUGH) {
                    self.put_brick(world, ground, key);
                }
            }
        }
    }

    /// Makes squares what the server said they are.
    fn put(&mut self, world: &mut Fluid, ground: &dyn Terrain, keys: Vec<TileKey>) {
        let mut squares = BTreeMap::new();
        let mut bodies = BTreeMap::new();
        for key in keys {
            // On a planet that is not here yet: later.
            if key.land.on_ball().is_some_and(|(ball, _)| world.ball(ball).is_none()) {
                continue;
            }
            let told = self.squares.get(&key).cloned();
            let square = told.map(|Square { mut square, body }| {
                if let Some((id, standing)) = body {
                    let own = self.own(world, id, &standing);
                    square.keep_in(own);
                    let known = self.bodies.get(&own).unwrap_or(&standing).clone();
                    bodies.insert(own, known);
                }
                square
            });
            squares.insert(key, square);
        }
        world.put_squares(squares, ground);
        for (own, standing) in bodies {
            world.stand(own, &standing);
        }
    }

    /// The body here that is the server's `id`. One that was only found there
    /// is made here.
    fn own(&mut self, world: &mut Fluid, id: BodyId, standing: &Standing) -> BodyId {
        let is_it = |own: &BodyId| {
            let own = world.stands(*own);
            own.is_some_and(|own| {
                own.found == standing.found && is_same(&own.spec, &standing.spec, |ball| world.ball(ball))
            })
        };
        let known = self.names.get(&id).copied().filter(is_it);
        let made = || world.bodies().find(|own| !standing.found && is_it(own));
        let own = known.or_else(made).unwrap_or_else(|| world.find_body(standing));
        self.names.insert(id, own);
        own
    }

    /// Puts back what is not as the server has it, after a while.
    pub fn look(&mut self, world: &mut Fluid, ground: &dyn Terrain) {
        let now = world.steps_taken();
        if !self.follows || !now.is_multiple_of(LOOK_EVERY) {
            return;
        }
        for key in world.stirred() {
            self.astray.entry(key).or_insert(now);
        }
        let mut squares = Vec::new();
        self.astray.retain(|key, since| {
            if now < *since + GRACE {
                return true;
            }
            let told = self.squares.get(key).map(|told| &told.square);
            // Of one in motion the server says more by itself.
            if !told.is_some_and(SavedSquare::moves) && world.off(*key, told) > NEAR_ENOUGH {
                squares.push(*key);
            }
            false
        });
        self.put(world, ground, squares);

        #[expect(
            clippy::needless_collect,
            reason = "the loop changes the world the bodies are read from"
        )]
        for id in world.bodies().collect::<Vec<_>>() {
            let should = self.bodies.get(&id).cloned().or_else(|| {
                // One that was found here is gone when its squares are.
                world.stood(id).filter(|stood| !stood.found)
            });
            let stands = world.stands(id);
            let Some((stands, should)) = stands.zip(should) else {
                continue;
            };
            if stands.off(&should) < NEAR_ENOUGH {
                self.uneven.remove(&id);
            } else if now >= *self.uneven.entry(id).or_insert(now) + GRACE {
                self.uneven.remove(&id);
                world.stand(id, &should);
            }
        }
        self.uneven.retain(|id, _| world.stands(*id).is_some());
        self.look_at_air(world, ground, now);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use fluids_sim::{Area, CellSize, HeightField, Land, Supply};

    use super::*;

    /// A lake behind a wall at x = 32 m, over a plain of 160 x 160 m.
    fn plain(x: f64, y: f64, broken: bool) -> f64 {
        let inside = (0.0..160.0).contains(&x) && (0.0..160.0).contains(&y);
        let wall = (32.0..33.0).contains(&x) && !(broken && (60.0..100.0).contains(&y));
        if inside && !wall { 0.0 } else { 9.0 }
    }

    const WALL: Area = Area::Flat {
        min: [32.0, 60.0],
        max: [33.0, 100.0],
    };

    fn lake(ground: &dyn Terrain) -> Fluid {
        let mut world = Fluid::new(fluids_sim::Settings::default(), fluids::all());
        assert_eq!(world.settings().cell, CellSize::default());
        let spec = BodySpec {
            fluid: FluidId(0),
            area: Area::Flat {
                min: [0.0; 2],
                max: [32.0, 160.0],
            },
            bottom: -10.0,
            level: 4.0,
            supply: Supply::Own,
        };
        world.add_body(spec, ground);
        world
    }

    /// Hands a message on as the network does.
    fn pass(key: u64, piece: &[u8]) -> Heard {
        read(&World::new(), &Ids::default(), key, piece)
            .expect("readable")
            .expect("of the fluid")
    }

    #[test]
    fn what_only_a_player_has_goes_back() {
        let broken = Cell::new(true);
        let ground = HeightField(|x, y| plain(x, y, broken.get()));
        let (mut teller, mut follower) = (Teller::default(), Follower::default());
        teller.start_over();
        broken.set(false);
        let mut server = lake(&ground);
        let mut player = lake(&ground);
        let mut heard = Vec::new();
        teller.tell(&mut server, 0, &mut |key, piece| heard.push(pass(key, &piece)));
        assert!(matches!(heard[..], [Heard::Fluid]), "{heard:?}");
        follower.hear(&mut player, &ground, heard);

        // The wall is gone here for a second, and never was there.
        broken.set(true);
        player.terrain_changed(&WALL, &ground);
        for _ in 0..30 {
            player.step(&ground);
            follower.look(&mut player, &ground);
        }
        assert!(player.stats().awake > 0, "it runs out");
        broken.set(false);
        player.terrain_changed(&WALL, &ground);
        for _ in 0..600 {
            player.step(&ground);
            follower.look(&mut player, &ground);
        }
        assert_eq!(player.stats(), server.stats());
        let level = |world: &Fluid| world.level(BodyId(0)).expect("the lake");
        assert!((level(&player) - level(&server)).abs() < NEAR_ENOUGH);
        assert!(player.balance().is_empty());
    }

    #[test]
    fn a_flood_is_told_within_its_bytes_and_followed() {
        let broken = Cell::new(false);
        let ground = HeightField(|x, y| plain(x, y, broken.get()));
        let mut server = lake(&ground);
        let mut player = lake(&ground);
        let (mut teller, mut follower) = (Teller::default(), Follower::default());
        teller.start_over();
        broken.set(true);
        server.terrain_changed(&WALL, &ground);
        let (mut first, mut bytes) = (BTreeSet::new(), [0usize; 2]);
        for step in 0..600 {
            // They hear of the wall and of the water a few steps late.
            if step == 4 {
                player.terrain_changed(&WALL, &ground);
            }
            server.step(&ground);
            player.step(&ground);
            let mut heard = Vec::new();
            let mut most = 0;
            teller.tell(&mut server, 0, &mut |key, piece| {
                bytes[usize::from(!first.insert(key))] += piece.len();
                most = most.max(piece.len());
                heard.push(pass(key, &piece));
            });
            assert!(
                most <= pulsar_class::replication::MAX_PIECE,
                "{most} bytes in one piece"
            );
            follower.hear(&mut player, &ground, heard);
            follower.look(&mut player, &ground);
        }
        let seconds = 600.0 / 30.0;
        let rate = bytes[1] as f64 / seconds;
        println!(
            "{} squares in motion: {} bytes at first, then {rate} a second",
            server.stats().awake,
            bytes[0]
        );
        assert!(server.stats().awake > 60);
        // Bodies and squares that come to rest are told besides.
        assert!(rate < 1.25 * MOVING_BYTES_PER_S, "{rate}");
        let mut most = 0.0f64;
        for (x, y) in (0..80).flat_map(|x| (0..80).map(move |y| (x, y))) {
            let at = [f64::from(x) * 2.0 + 0.25, f64::from(y) * 2.0 + 0.25, 1.0];
            let [a, b] = [&server, &player].map(|world| world.sample(at).map_or(0.0, |sample| sample.depth));
            most = most.max((a - b).abs());
        }
        println!("{most} m apart after 20 seconds");
        assert!(most < 0.1, "{most}");
        assert!(player.balance().is_empty());
    }

    /// Its server read the game's fluids in another order, or more of them.
    #[test]
    fn what_a_server_calls_a_fluid_is_what_it_is_here() {
        let name = Name {
            object: "Bucket".into(),
            nth: 0,
        };
        let (key, piece) = (Subject::Container(1).key(), |id| {
            name.with(&Contents::of(FluidId(id), Amount(5)))
        });
        let standing = |id| {
            let ground = HeightField(|x, y| plain(x, y, false));
            let mut standing = lake(&ground).stands(BodyId(0)).expect("the lake");
            standing.rename(|_| FluidId(id));
            standing
        };
        let told = |ids: &Ids, id| {
            let mut piece = Vec::new();
            standing(id).write(&mut piece);
            read(&World::new(), ids, Subject::Body(BodyId(0)).key(), &piece).expect("readable")
        };
        let ids = Ids::read(b"oil\nwater\nlava").expect("names");
        for (id, here) in [(0, 1), (1, 0), (2, 3)] {
            let Some(Heard::Body(_, Some(heard))) = told(&ids, id) else {
                panic!("{id} is not known");
            };
            assert_eq!(heard, standing(here));
        }
        // It says more of them than were heard of: that waits.
        assert!(told(&ids, 200).is_none());
        assert!(told(&Ids::default(), 3).is_some(), "every game has it");
        assert_eq!(
            read(&World::new(), &ids, key, &piece(0)).map(|heard| heard.is_none()),
            Ok(true)
        );
    }

    #[test]
    fn a_key_says_what_it_is_of() {
        let square = |x: i32, y: i32| {
            let land = Land::face(BallId(77), 3);
            Subject::square(TileKey { land, x, y })
        };
        let others = [Subject::Fluid, Subject::Body(BodyId(u32::MAX)), Subject::Container(77)];
        for subject in [square(0, 0), square(-1, 1), square(1, -1)].into_iter().chain(others) {
            assert_eq!(Subject::of(subject.key()), subject);
        }
        assert_ne!(square(-1, 1), square(1, -1));
    }

    #[test]
    fn a_container_is_told_by_its_object() {
        let name = Name {
            object: "Bucket 3".into(),
            nth: 1,
        };
        let mut holds = Contents::of(FluidId(0), Amount(12_345));
        holds.add(FluidId(2), Amount(1));
        assert_eq!(Name::read(&name.with(&holds)), Some((name, holds)));
        assert_eq!(Name::read(&[0, 200, 0, 0, 0, 1]), None);
    }
}
