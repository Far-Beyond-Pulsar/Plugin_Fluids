//! What is to be seen of the fluid world, made ready to draw on the fluid thread.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use fluids_sim::{
    Ball, BallId, BodyId, BrickKey, FluidId, Frame, Patch, SeaChange, SeaPoint, Spot, Stamp, Style, TileKey, Vertex,
    World,
};
use glam::{DMat3, DMat4, DQuat, DVec3};
use helio_fog_api::LiveMedium;
use helio_light_api::LiveLight;
use helio_water_api::{ChangePoint, ChangedSquare, LiveSurface, SurfaceChange, SurfaceVertex};
use pulsar_scene_model::Transform;
use pulsar_scene_model::hierarchy_transform::from_matrix;
use pulsar_scenedb::Entity;
use pulsar_solids::Placement;

use crate::fluids;
use crate::globes::Globes;
use crate::ground::to_world;
use crate::lights::{Pool, Shines, in_few, pools};
use crate::smoke::{Cube, Puffs};

/// Metres between the squares of one mesh at most: farther out, places in it
/// are not told finely enough. A world has few meshes, for one takes a place
/// in the renderer's list.
const WIDEST: f64 = 8000.0;

/// A part of the picture: of which region, and what of it.
pub type Part = (u32, Of);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Of {
    Fluid(u16),
    /// The bits of the sea's object.
    Sea(u64),
    Air(Cube),
    /// What glows in it: flames, and what is in it of glowing liquids.
    Light(Cube),
    Pool(Cube),
}

/// What is to be seen of a part.
#[derive(Clone, Debug)]
pub enum Shown {
    Surface(LiveSurface),
    /// Whoever placed a sea draws it: this is what was done to it.
    Change(SurfaceChange),
    /// Smoke, and what glows in it.
    Medium(LiveMedium),
    /// What flames and glowing liquids give their surroundings.
    Light(LiveLight),
}

/// Where a part is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Site {
    pub ball: Option<BallId>,
    /// In the world, or on the ball in its frame. Upright there.
    pub place: Placement,
}

impl Site {
    fn of(ball: Option<BallId>, frame: &Frame) -> Self {
        let place = match ball {
            None => Placement {
                position: DVec3::from_array(to_world(frame.origin)),
                ..Placement::IDENTITY
            },
            Some(_) => {
                let [x, z, y] = frame.axes.map(DVec3::from_array);
                Placement {
                    position: DVec3::from_array(frame.origin),
                    rotation: DQuat::from_mat3(&DMat3::from_cols(x, y, z)).normalize(),
                }
            }
        };
        Self { ball, place }
    }

    /// A place along its ground's axes and up. It has no way round.
    fn at(ball: Option<&Ball>, spot: Spot) -> Self {
        let position = ball.map_or_else(|| to_world(spot.at), |ball| ball.point(spot));
        let position = DVec3::from_array(position);
        let up = ball.map_or(DVec3::Y, |_| position.normalize_or(DVec3::Y));
        let place = Placement {
            position,
            rotation: DQuat::from_rotation_arc(DVec3::Y, up),
        };
        let ball = spot.land.on_ball().map(|(ball, _)| ball);
        Self { ball, place }
    }

    /// Where it is in the world now.
    pub fn transform(&self, globes: &Globes) -> Transform {
        let globe = self.ball.and_then(|ball| globes.get(ball));
        let place = globe.map_or(self.place, |globe| globe.place.then(&self.place));
        Transform::new(from_matrix(DMat4::from_rotation_translation(
            place.rotation,
            place.position,
        )))
    }
}

/// Every fluid's surface, what was done to the seas, and the smoke.
#[derive(Clone, Debug, Default)]
pub struct Picture {
    pub parts: BTreeMap<Part, (Site, Shown)>,
    /// The game time at which the next step is due. Until then the surface
    /// glides to where it is pictured.
    pub until: f64,
}

/// In the engine's axes.
fn vertex(vertex: &Vertex) -> SurfaceVertex {
    let [x, y, height] = vertex.at;
    let mut drawn = SurfaceVertex::new([x, height, y], vertex.depth).flowing(vertex.flow, vertex.slope);
    (drawn.rise, drawn.foam) = (vertex.rise, vertex.foam);
    drawn
}

/// Squares near each other, in one frame.
struct Region {
    id: Option<BallId>,
    ball: Option<Ball>,
    /// It stays, or every square would change.
    frame: Frame,
    shown: BTreeMap<Of, Shown>,
}

struct Square {
    region: u32,
    stamp: Stamp,
    patches: Vec<Patch>,
    change: Option<(BodyId, ChangedSquare)>,
    /// What of it glows.
    pools: Vec<(BrickKey, Pool)>,
}

/// Keeps what of the surface did not change.
#[derive(Default)]
pub(crate) struct Painter {
    style: Style,
    /// Which of the simulation's worlds it knows.
    of: u32,
    /// The revisions of the world and of its air when it was last looked at.
    seen: Option<[u64; 2]>,
    /// The fluids looked like this ([`fluids::looks`]).
    looks: u64,
    until: f64,
    puffs: Puffs,
    regions: BTreeMap<u32, Region>,
    squares: HashMap<TileKey, Square>,
    pools: BTreeMap<BrickKey, Pool>,
}

impl Painter {
    fn new(of: u32, style: Style) -> Self {
        Self {
            style,
            of,
            looks: fluids::looks(),
            ..Self::default()
        }
    }

    /// It paints this world, and in this style.
    pub fn is_of(&mut self, of: u32, style: Style) {
        if (self.of, self.style) != (of, style) {
            *self = Self::new(of, style);
        }
    }

    /// The region a square goes in: one it is near, or a new one.
    fn region_for(&mut self, world: &World, key: TileKey) -> u32 {
        let id = key.land.on_ball().map(|(ball, _)| ball);
        let frame = world.frame(key);
        let origin = DVec3::from_array(frame.origin);
        let near =
            |region: &Region| region.id == id && origin.distance(DVec3::from_array(region.frame.origin)) < WIDEST;
        if let Some((number, _)) = self.regions.iter().find(|(_, region)| near(region)) {
            return *number;
        }
        let number = self.regions.last_key_value().map_or(0, |(last, _)| last + 1);
        let region = Region {
            id,
            ball: id.and_then(|id| world.ball(id)).copied(),
            frame,
            shown: BTreeMap::new(),
        };
        self.regions.insert(number, region);
        number
    }

    /// The world as it is `now`, in game time, if that is not as it was. `seas`
    /// are the objects of its seas.
    pub fn paint(&mut self, world: &World, seas: &HashMap<BodyId, Entity>, now: f64) -> Option<Picture> {
        if self.looks != fluids::looks() {
            *self = Self::new(self.of, self.style);
        }
        let revisions = [world.revision(), world.air_revision()];
        let seen = self.seen.replace(revisions);
        if seen == Some(revisions) {
            return None;
        }
        self.puffs.look(world);
        let is_still = seen.is_some_and(|[surface, _]| surface == revisions[0]);
        if !is_still {
            self.look_at_surface(world, seas);
            self.until = now + world.until_next_step();
        }
        let mut picture = Picture {
            until: self.until,
            ..Picture::default()
        };
        for (number, region) in &self.regions {
            let site = Site::of(region.id, &region.frame);
            let parts = region.shown.iter();
            picture
                .parts
                .extend(parts.map(|(of, shown)| ((*number, *of), (site, shown.clone()))));
        }
        for (cube, site, medium) in self.puffs.media(world) {
            picture.parts.insert((0, Of::Air(cube)), (site, Shown::Medium(medium)));
        }
        let flames = self.puffs.lights().map(|light| (Of::Light(light.0), light));
        let liquids = in_few(&self.pools).map(|light| (Of::Pool(light.0), light));
        for (of, (_, spot, light)) in flames.chain(liquids) {
            let ball = spot.land.on_ball().and_then(|(ball, _)| world.ball(ball));
            let site = Site::at(ball, spot);
            picture.parts.insert((0, of), (site, Shown::Light(light)));
        }
        Some(picture)
    }

    fn look_at_surface(&mut self, world: &World, seas: &HashMap<BodyId, Entity>) {
        profiling::profile_scope!("Fluids::Surface");
        let mut keys: Vec<TileKey> = world.squares_to_show().collect();
        keys.sort_unstable();
        // A ball of another size is another.
        self.regions
            .retain(|_, region| region.id.and_then(|id| world.ball(id)) == region.ball.as_ref());
        let mut old = std::mem::take(&mut self.squares);
        old.retain(|_, square| self.regions.contains_key(&square.region));
        // The squares of each region, and whether it has another surface now.
        let mut regions: BTreeMap<u32, (Vec<TileKey>, bool)> = BTreeMap::new();
        for key in keys {
            let stamp = world.stamp(key);
            let known = old.remove(&key);
            let is_new = known.as_ref().is_none_or(|square| square.stamp != stamp);
            let square = match known {
                Some(square) if !is_new => square,
                known => {
                    let region = known.map_or_else(|| self.region_for(world, key), |square| square.region);
                    let at = &self.regions[&region];
                    let change = world.changes(key, &at.frame);
                    let patches = world.patches(key, &at.frame, self.style);
                    Square {
                        region,
                        stamp,
                        pools: pools(&patches, &at.frame, at.id.zip(at.ball.as_ref())),
                        patches,
                        change: change.map(|change| (change.sea, square_of(&change))),
                    }
                }
            };
            let (squares, changed) = regions.entry(square.region).or_default();
            squares.push(key);
            *changed |= is_new;
            self.squares.insert(key, square);
        }
        for gone in old.into_values() {
            if let Some((_, changed)) = regions.get_mut(&gone.region) {
                *changed = true;
            }
        }
        self.pools.clear();
        for (key, pool) in self.squares.values().flat_map(|square| &square.pools) {
            self.pools.entry(*key).or_default().add(pool);
        }
        self.regions.retain(|number, _| regions.contains_key(number));
        for (number, region) in &mut self.regions {
            let (squares, changed) = &regions[number];
            if *changed {
                let squares = || squares.iter().map(|key| &self.squares[key]);
                region.shown = surfaces(squares().flat_map(|square| &square.patches)).collect();
                let changes = squares().filter_map(|square| square.change.as_ref());
                region.shown.extend(changes_of(changes, seas));
            }
        }
    }
}

/// One mesh a fluid.
fn surfaces<'a>(patches: impl Iterator<Item = &'a Patch>) -> impl Iterator<Item = (Of, Shown)> {
    let mut meshes: BTreeMap<u16, (Vec<SurfaceVertex>, Vec<u32>)> = BTreeMap::new();
    for patch in patches {
        let (vertices, indices) = meshes.entry(patch.fluid.0).or_default();
        let first = vertices.len() as u32;
        vertices.extend(patch.vertices.iter().map(vertex));
        // The engine's axes are the other way round.
        let corners = patch.triangles.iter().flat_map(|&[a, b, c]| [a, c, b]);
        indices.extend(corners.map(|index| first + index));
    }
    meshes.into_iter().map(|(fluid, (vertices, indices))| {
        let surface = LiveSurface {
            vertices: Arc::from(vertices),
            indices: Arc::from(indices),
            look: fluids::surface_look(FluidId(fluid)),
            behind: 0.0,
        };
        (Of::Fluid(fluid), Shown::Surface(surface))
    })
}

const _: () = assert!(SeaChange::SIDE == ChangedSquare::SIDE);

/// In the engine's axes.
fn square_of(change: &SeaChange) -> ChangedSquare {
    let point = |point: &SeaPoint| {
        let [x, y, height] = point.at;
        ChangePoint {
            place: [x, height, y],
            rise: point.rise,
            foam: point.foam,
            hole: f32::from(u8::from(point.hole)),
            dry_under: point.dry_under.unwrap_or(ChangePoint::NOT_DRY),
            unused: 0.0,
        }
    };
    ChangedSquare {
        points: change.points.iter().map(point).collect(),
    }
}

/// What was done to each sea.
fn changes_of<'a>(
    squares: impl Iterator<Item = &'a (BodyId, ChangedSquare)>,
    seas: &HashMap<BodyId, Entity>,
) -> impl Iterator<Item = (Of, Shown)> {
    let mut changes: BTreeMap<u64, (Entity, Vec<ChangedSquare>)> = BTreeMap::new();
    for (sea, square) in squares {
        if let Some(&object) = seas.get(sea) {
            let of = changes.entry(object.bits()).or_insert((object, Vec::new()));
            of.1.push(square.clone());
        }
    }
    changes.into_iter().map(|(bits, (of, squares))| {
        let change = SurfaceChange {
            of,
            squares: squares.into(),
            behind: 0.0,
        };
        (Of::Sea(bits), Shown::Change(change))
    })
}
