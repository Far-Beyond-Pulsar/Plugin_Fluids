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
//! - A bucket or a tank holds what the server says. A script there moves no
//!   fluid: the server's does.
//!
//! It costs what moves. A lake nobody touched is never spoken of.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use fluids_sim::{
    Amount, BodyId, Contents, FluidId, SavedSquare, Settings, Standing, Terrain, TileKey, World as Fluid,
};
use pulsar_scene_model::attachments;
use pulsar_scene_model::world_ext::SceneWorldExt;
use pulsar_scenedb::{Entity, World};
use pulsar_world_registry::WorldComponentClass;

use crate::FluidContainerComponent;
use crate::session::FluidLink;
use crate::simulation::{Shared, is_same};

/// What squares that go on moving may take of every player's connection.
const MOVING_BYTES_PER_S: f64 = 64.0 * 1024.0;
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
/// Steps between looks for what is not as the server has it, and how long it
/// may be so: the server's word may be on its way.
const LOOK_EVERY: u64 = 15;
const GRACE: u64 = 60;

/// What a message is about, in the top bits of its key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Subject {
    /// The server tells of its fluid. It says so once.
    Fluid,
    Square(TileKey),
    Body(BodyId),
    /// The container of this place in the scene, by a hash of its name.
    Container(u64),
}

/// Bits of a square's index along an axis: more than there are in a world as
/// wide as cells are counted.
const AXIS: u32 = 28;

impl Subject {
    fn key(self) -> u64 {
        match self {
            Self::Fluid => 0,
            Self::Square(TileKey { x, y }) => {
                let axis = |index: i32| u64::from(index.cast_unsigned()) & ((1 << AXIS) - 1);
                1 << 62 | axis(x) << AXIS | axis(y)
            }
            Self::Body(id) => 2 << 62 | u64::from(id.0),
            Self::Container(name) => 3 << 62 | name & (u64::MAX >> 2),
        }
    }

    fn of(key: u64) -> Self {
        let axis = |bits: u64| ((bits as u32) << (32 - AXIS)).cast_signed() >> (32 - AXIS);
        match key >> 62 {
            0 => Self::Fluid,
            1 => Self::Square(TileKey {
                x: axis(key >> AXIS),
                y: axis(key),
            }),
            2 => Self::Body(BodyId(key as u32)),
            _ => Self::Container(key & (u64::MAX >> 2)),
        }
    }
}

/// What a server's players were told of its fluid.
#[derive(Default)]
pub(crate) struct Teller {
    /// Nobody was told anything.
    anew: bool,
    /// Which world it was: after a failure it is another ([`crate::simulation`]).
    rebuilt: u32,
    /// The step each square was told at.
    squares: HashMap<TileKey, u64>,
    /// Squares to tell now.
    due: BTreeSet<TileKey>,
    /// Those told already that go on moving, by when they are told again.
    again: BTreeSet<(u64, TileKey)>,
    bodies: HashMap<BodyId, (u64, Standing)>,
    containers: HashMap<Entity, Poured>,
    /// Bytes moving squares may take now, as of step `counted`.
    room: f64,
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
        if std::mem::take(&mut self.anew) {
            say(Subject::Fluid.key(), vec![1]);
            self.rebuilt = rebuilt;
            self.due = world.changed_squares().map(|(key, _)| key).collect();
            self.counted = now;
        } else if std::mem::replace(&mut self.rebuilt, rebuilt) != rebuilt {
            // Its steps start over too.
            self.due.extend(self.squares.keys());
            self.due.extend(world.changed_squares().map(|(key, _)| key));
            self.again.clear();
            self.bodies.values_mut().for_each(|told| told.0 = 0);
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
        let rate = MOVING_BYTES_PER_S / f64::from(Settings::default().steps_per_second);
        let since = now.saturating_sub(self.counted) as f64;
        self.room = (self.room + since * rate).min(MOVING_BYTES_PER_S);
        self.counted = now;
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
        let Some(square) = world.saved_square(key) else {
            // It is as the level has it, and they know that unless they were
            // told something else.
            if self.squares.remove(&key).is_some() {
                say(Subject::Square(key).key(), Vec::new());
            }
            return 0;
        };
        let mut piece = Vec::new();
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
        say(Subject::Square(key).key(), piece);
        self.squares.insert(key, now);
        bytes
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

    /// FNV-1a: two containers of one game have the same by a chance of one in
    /// 10^12, and then the later one is told of.
    fn hash(&self) -> u64 {
        let bytes = self.object.bytes().chain([self.nth]);
        bytes.fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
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

/// Something the server said.
#[derive(Debug)]
pub(crate) enum Heard {
    /// It tells of its fluid from now on.
    Fluid,
    /// `None`: it is as the level has it.
    Square(TileKey, Option<Box<Square>>),
    /// `None`: it is as the level has it, or gone.
    Body(BodyId, Option<Standing>),
    Container(Entity, Contents),
}

/// Reads a message. `Ok(None)`: what it is of is not here yet.
fn read(scene: &World, key: u64, piece: &[u8]) -> Result<Option<Heard>, String> {
    let unreadable = || "unreadable".to_string();
    Ok(Some(match Subject::of(key) {
        Subject::Fluid => Heard::Fluid,
        Subject::Square(key) if piece.is_empty() => Heard::Square(key, None),
        Subject::Square(key) => Heard::Square(key, Some(Box::new(Square::read(piece).ok_or_else(unreadable)?))),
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
    match read(scene, key, piece)? {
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
    /// The bodies here by the server's names.
    names: HashMap<BodyId, BodyId>,
    /// How the bodies here should stand, by their own names.
    bodies: HashMap<BodyId, Standing>,
    /// Since when squares and bodies here may not be as the server has them.
    astray: HashMap<TileKey, u64>,
    uneven: HashMap<BodyId, u64>,
}

impl Follower {
    /// Takes in what the server said.
    pub fn hear(&mut self, world: &mut Fluid, ground: &dyn Terrain, heard: Vec<Heard>) {
        let mut squares = Vec::new();
        for heard in heard {
            match heard {
                Heard::Fluid => self.follows = true,
                Heard::Square(key, Some(square)) => {
                    if let Some((id, standing)) = &square.body {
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
                Heard::Body(id, Some(standing)) => {
                    let own = self.own(world, id, &standing);
                    world.stand(own, &standing);
                    self.bodies.insert(own, standing);
                }
                Heard::Body(id, None) => {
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
    }

    /// Makes squares what the server said they are.
    fn put(&mut self, world: &mut Fluid, ground: &dyn Terrain, keys: Vec<TileKey>) {
        let mut squares = BTreeMap::new();
        let mut bodies = BTreeMap::new();
        for key in keys {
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
            own.is_some_and(|own| own.found == standing.found && is_same(&own.spec, &standing.spec))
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
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use fluids_sim::{BodySpec, CellRect, CellSize, HeightField};

    use super::*;

    /// A lake behind a wall at x = 32 m, over a plain of 160 x 160 m.
    fn plain(x: f64, y: f64, broken: bool) -> f64 {
        let inside = (0.0..160.0).contains(&x) && (0.0..160.0).contains(&y);
        let wall = (32.0..33.0).contains(&x) && !(broken && (60.0..100.0).contains(&y));
        if inside && !wall { 0.0 } else { 9.0 }
    }

    const WALL: CellRect = CellRect {
        min: [64, 120],
        size: [2, 80],
    };

    fn lake(ground: &dyn Terrain) -> Fluid {
        let mut world = Fluid::new(Settings::default(), crate::fluids::all());
        assert_eq!(world.settings().cell, CellSize::default());
        let spec = BodySpec {
            fluid: FluidId(0),
            min: [0.0; 2],
            max: [32.0, 160.0],
            bottom: -10.0,
            level: 4.0,
            endless: false,
        };
        world.add_body(spec, ground);
        world
    }

    /// Hands a message on as the network does.
    fn pass(key: u64, piece: &[u8]) -> Heard {
        read(&World::new(), key, piece)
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
        player.terrain_changed(WALL, &ground);
        for _ in 0..30 {
            player.step(&ground);
            follower.look(&mut player, &ground);
        }
        assert!(player.stats().awake > 0, "it runs out");
        broken.set(false);
        player.terrain_changed(WALL, &ground);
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
        server.terrain_changed(WALL, &ground);
        let (mut first, mut bytes) = (BTreeSet::new(), [0usize; 2]);
        for step in 0..600 {
            // They hear of the wall and of the water a few steps late.
            if step == 4 {
                player.terrain_changed(WALL, &ground);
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

    #[test]
    fn a_key_says_what_it_is_of() {
        let keys = [(0, 0), (-1, 1), (134_217_727, -134_217_728), (-5, -7)];
        let squares = keys.map(|(x, y)| Subject::Square(TileKey { x, y }));
        let others = [Subject::Fluid, Subject::Body(BodyId(u32::MAX)), Subject::Container(77)];
        for subject in squares.into_iter().chain(others) {
            assert_eq!(Subject::of(subject.key()), subject);
        }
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
