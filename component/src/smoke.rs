//! What is in the fluid world's air, made ready to draw on the fluid thread:
//! smoke, steam and flames as media given at points
//! ([`helio_fog_api::LiveMedium`]), and the light the flames give
//! ([`helio_light_api::LiveLight`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use fluids_sim::{AirValues, BRICK_POINTS, Ball, BrickKey, Spot, World};
use glam::{DMat3, DQuat, DVec3, Vec3};
use helio_fog_api::{LiveMedium, MediumBlock, MediumPoint};
use helio_light_api::LiveLight;
use pulsar_solids::Placement;

use crate::fluids;
use crate::ground::to_world;
use crate::picture::Site;

/// Of a point: what it scatters and stops a metre, the light it gives and how
/// much there is of it to be seen, and how it moves and how much of that is
/// torn into wisps.
type Seen = [f32; 12];
type Points = Arc<[MediumPoint]>;

/// Less than this a metre is not seen at all.
const LEAST: f32 = 1.0e-4;
/// Metres the ground of a planet may bend away under one cube of blocks, which
/// is flat.
const BENDS: f64 = 0.1;
/// Metres of a brick, along its ground's axes and up.
const BRICK: f64 = fluids_sim::BRICK_CELLS as f64;
/// Metres from one of a brick's points to the next.
const APART: f64 = BRICK / BRICK_POINTS as f64;
/// The most lights all flames together give. Where there are more of them,
/// those near each other are one.
const MOST_LIGHTS: usize = 32;
/// Bricks across which flames may become one light.
const WIDEST_LIGHT: i32 = 64;
/// Candela of a flame that lights nothing.
const DIMMEST: f32 = 0.05;

const _: () = assert!(BRICK_POINTS == MediumBlock::OWN);

/// A cube of bricks: the first of them, and how many it is long.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Cube {
    first: BrickKey,
    side: i32,
}

impl Cube {
    fn holding(key: BrickKey, ball: Option<&Ball>) -> Self {
        let bends = |side: i32| ball.map_or(0.0, |ball| (f64::from(side) * BRICK).powi(2) / (8.0 * ball.radius));
        let most = LiveMedium::SIDE as i32;
        let side = [most, most / 2, most / 4]
            .into_iter()
            .find(|side| bends(*side) <= BENDS)
            .unwrap_or(1);
        Self::of(key, side)
    }

    /// The one `side` bricks long that a brick is in.
    fn of(key: BrickKey, side: i32) -> Self {
        let mut first = key;
        for index in [&mut first.square.x, &mut first.square.y, &mut first.floor] {
            *index -= index.rem_euclid(side);
        }
        Self { first, side }
    }

    /// The brick's place in it, in the engine's axes.
    fn place(&self, key: BrickKey) -> [u32; 3] {
        [
            key.square.x - self.first.square.x,
            key.floor - self.first.floor,
            key.square.y - self.first.square.y,
        ]
        .map(|index| index as u32)
    }

    /// Where its middle is and how it is turned, and how long a brick of it is
    /// that way.
    fn site(&self, ball: Option<&Ball>) -> (Site, [[f32; 3]; 3]) {
        let first = self.first;
        let first = [first.square.x, first.square.y, first.floor].map(f64::from);
        let half = 0.5 * f64::from(self.side);
        // A point of it, in bricks along the ground and up.
        let at = |off: [f64; 3]| [0, 1, 2].map(|k| (first[k] + half + off[k]) * BRICK);
        let land = self.first.square.land;
        let Some(ball) = ball else {
            let place = Placement {
                position: DVec3::from_array(to_world(at([0.0; 3]))),
                ..Placement::IDENTITY
            };
            let edges = DMat3::from_diagonal(DVec3::splat(BRICK));
            return (Site { ball: None, place }, edges.as_mat3().to_cols_array_2d());
        };
        let point = |off: [f64; 3]| DVec3::from_array(ball.point(Spot { land, at: at(off) }));
        let middle = point([0.0; 3]);
        // Bricks near a corner of a face are not square.
        let edge = |axis: usize| {
            let mut off = [0.0; 3];
            off[axis] = half;
            (point(off) - point(off.map(|along| -along))) / (2.0 * half)
        };
        let edges = [edge(0), edge(2), edge(1)];
        let up = middle.normalize_or(DVec3::Y);
        let along = edges[0]
            .reject_from_normalized(up)
            .normalize_or(up.any_orthonormal_vector());
        let turned = DMat3::from_cols(along, up, along.cross(up));
        let place = Placement {
            position: middle,
            rotation: DQuat::from_mat3(&turned).normalize(),
        };
        let edges = edges.map(|edge| (turned.transpose() * edge).as_vec3().to_array());
        let ball = land.on_ball().map(|(ball, _)| ball);
        (Site { ball, place }, edges)
    }
}

/// What glows in a place, added up over its points.
#[derive(Clone, Copy, Debug, Default)]
struct Glow {
    /// The light they give a metre.
    light: Vec3,
    /// The brightness of each times itself: how far apart what glows is.
    squares: f32,
    /// How much a metre of the smoke in it stops, by the brightness there.
    stops: f32,
    /// Where they are, by brightness, along their ground's axes and up.
    places: DVec3,
}

impl Glow {
    /// Of a brick's points, `x` fastest, then `y`.
    fn of(key: BrickKey, points: &[Seen]) -> Self {
        let first = DVec3::from([key.square.x, key.square.y, key.floor].map(|index| f64::from(index) * BRICK));
        let mut all = Self::default();
        for (index, point) in points.iter().enumerate() {
            let light = Vec3::new(point[4], point[5], point[6]);
            let bright = light.element_sum() / 3.0;
            if bright <= LEAST {
                continue;
            }
            let side = BRICK_POINTS;
            let at = [index % side, index / side % side, index / side / side].map(|along| (along as f64 + 0.5) * APART);
            all.add(&Self {
                light,
                squares: bright * bright,
                stops: bright * point[3],
                places: (first + DVec3::from(at)) * f64::from(bright),
            });
        }
        all
    }

    fn add(&mut self, other: &Self) {
        self.light += other.light;
        self.squares += other.squares;
        self.stops += other.stops;
        self.places += other.places;
    }

    fn brightness(&self) -> f32 {
        self.light.element_sum() / 3.0
    }

    /// The middle of it.
    fn middle(&self) -> [f64; 3] {
        (self.places / f64::from(self.brightness())).to_array()
    }

    /// As one ball that glows evenly: what of its light gets out of it, and how
    /// large it is.
    fn shines(&self) -> LiveLight {
        let bright = self.brightness();
        let cell = APART.powi(3) as f32;
        let room = bright * bright / self.squares * cell;
        let radius = (room * 3.0 / (4.0 * std::f32::consts::PI)).cbrt();
        // A way through a ball is four thirds of its radius long on average.
        let depth = self.stops / bright * radius * 4.0 / 3.0;
        let gets_out = if depth > 1.0e-3 {
            -(-depth).exp_m1() / depth
        } else {
            1.0
        };
        LiveLight {
            intensity: (self.light * cell * gets_out).to_array(),
            radius,
            is_surface: false,
        }
    }
}

/// A brick as it was last looked at.
struct Puff {
    revision: u64,
    values: AirValues<12>,
    /// Its own points, in the engine's axes: what they scatter and stop, the
    /// light they give, and how they move and how torn they are.
    points: [Points; 3],
    glow: Glow,
    block: Option<MediumBlock>,
}

/// Keeps what of the air did not change.
#[derive(Default)]
pub struct Puffs {
    bricks: HashMap<BrickKey, Puff>,
    cubes: BTreeMap<Cube, Arc<[MediumBlock]>>,
}

impl Puffs {
    /// Looks at the air as it is now.
    pub fn look(&mut self, world: &World) {
        if self.bricks.is_empty() && world.air().next().is_none() {
            return;
        }
        profiling::profile_scope!("Fluids::Smoke");
        let look = |gas| {
            let look = fluids::look(gas);
            let extinction = look.extinction.iter().sum::<f32>() / 3.0;
            let [r, g, b] = look.color.map(|part| part * extinction);
            let [red, green, blue] = look.glow;
            let seen = extinction + (red + green + blue) / 3.0;
            let torn = look.wisps * seen;
            [r, g, b, extinction, red, green, blue, seen, 0.0, 0.0, 0.0, torn]
        };
        let flame = |fuel| {
            let [red, green, blue] = fluids::flame(fuel);
            let seen = (red + green + blue) / 3.0;
            [0.0, 0.0, 0.0, 0.0, red, green, blue, seen, 0.0, 0.0, 0.0, seen]
        };
        let moves = |[x, y, up]: [f32; 3]| [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, x, up, y, 0.0];
        let values = world.air_values(look, flame, moves);
        let revisions: BTreeMap<BrickKey, u64> = world.air().map(|brick| (brick.key(), brick.revision())).collect();
        let is_same = |key: &BrickKey| {
            let old = self.bricks.get(key);
            old.is_some_and(|old| Some(&old.revision) == revisions.get(key) && Some(&old.values) == values.get(key))
        };
        let gone = self.bricks.keys().filter(|key| !revisions.contains_key(key));
        let changed: HashSet<BrickKey> = revisions
            .keys()
            .filter(|key| !is_same(key))
            .chain(gone)
            .copied()
            .collect();
        if changed.is_empty() {
            return;
        }
        self.bricks.retain(|key, _| revisions.contains_key(key));

        // What a point looks like comes from the brick and those beside it.
        let beside = |key: &BrickKey| world.air_beside(*key).into_iter().chain([*key]);
        let mut others: HashSet<BrickKey> = changed
            .iter()
            .filter(|key| !revisions.contains_key(key))
            .copied()
            .collect();
        for (key, revision) in &revisions {
            if !beside(key).any(|key| changed.contains(&key)) {
                continue;
            }
            let (Some(points), Some(own)) = (world.air_points(*key, &values), values.get(key)) else {
                continue;
            };
            let puff = Puff {
                revision: *revision,
                values: own.clone(),
                points: thirds(&points),
                glow: Glow::of(*key, &points),
                block: None,
            };
            self.bricks.insert(*key, puff);
            others.insert(*key);
        }

        // Its border comes from all those around it.
        let mut cubes: BTreeMap<Cube, (Vec<BrickKey>, bool)> = BTreeMap::new();
        for key in revisions.keys() {
            let cube = Cube::holding(*key, ball_of(world, *key));
            let (bricks, changed) = cubes.entry(cube).or_default();
            bricks.push(*key);
            if around(*key).any(|(key, _)| others.contains(&key)) {
                let block = self.block(*key, cube.place(*key));
                if let Some(puff) = self.bricks.get_mut(key) {
                    puff.block = block;
                }
                *changed = true;
            }
        }
        self.cubes.retain(|cube, _| cubes.contains_key(cube));
        for (cube, (bricks, changed)) in cubes {
            let gone = || {
                others
                    .iter()
                    .any(|key| Cube::holding(*key, ball_of(world, *key)) == cube)
            };
            if changed || gone() {
                let blocks = bricks.iter().filter_map(|key| self.bricks[key].block.clone());
                self.cubes.insert(cube, blocks.collect());
            }
        }
    }

    /// What there is to be seen, and where.
    pub fn media(&self, world: &World) -> impl Iterator<Item = (Cube, Site, LiveMedium)> {
        let seen = self.cubes.iter().filter(|(_, blocks)| !blocks.is_empty());
        seen.map(|(cube, blocks)| {
            let (site, edges) = cube.site(ball_of(world, cube.first));
            let medium = LiveMedium {
                edges,
                side: cube.side as u32,
                offset: [cube.first.square.x, cube.first.floor, cube.first.square.y],
                blocks: blocks.clone(),
            };
            (*cube, site, medium)
        })
    }

    /// The lights that what glows gives, and where.
    pub fn lights(&self, world: &World) -> Vec<(Cube, Site, LiveLight)> {
        let glows = self.bricks.iter().map(|(key, puff)| (*key, puff.glow));
        let glows: BTreeMap<BrickKey, Glow> = glows.filter(|(_, glow)| glow.squares > 0.0).collect();
        let lights = in_few(&glows).into_iter().map(|(cube, glow)| {
            let ball = ball_of(world, cube.first);
            let site = Site::at(ball, cube.first.square.land, glow.middle());
            (cube, site, glow.shines())
        });
        lights
            .filter(|(_, _, light)| light.intensity.iter().any(|part| *part > DIMMEST))
            .collect()
    }

    /// A brick with the points around it, if there is anything to be seen.
    fn block(&self, key: BrickKey, at: [u32; 3]) -> Option<MediumBlock> {
        let own = self.bricks.get(&key)?;
        let sources: Vec<&Puff> = around(key)
            // Where nothing is, it is as at its own edge: there is a wall, or
            // it is too thin to be seen.
            .map(|(key, _)| self.bricks.get(&key).unwrap_or(own))
            .collect();
        let is_there: Vec<bool> = around(key).map(|(key, _)| self.bricks.contains_key(&key)).collect();
        let side = BRICK_POINTS as i32;
        let across = MediumBlock::ACROSS as i32;
        let grid = |of: usize| -> Option<Points> {
            if sources.iter().all(|puff| puff.points[of].is_empty()) {
                return None;
            }
            let mut points = Vec::with_capacity(MediumBlock::POINTS);
            for index in 0..MediumBlock::POINTS as i32 {
                let at = [index % across, index / across % across, index / across / across].map(|along| along - 1);
                let step = at.map(|along| along.div_euclid(side));
                let source = ((step[2] + 1) * 9 + (step[1] + 1) * 3 + step[0] + 1) as usize;
                let place = if is_there[source] {
                    at.map(|along| along.rem_euclid(side))
                } else {
                    at.map(|along| along.clamp(0, side - 1))
                };
                let place = place[0] + side * (place[1] + side * place[2]);
                points.push(
                    sources[source].points[of]
                        .get(place as usize)
                        .copied()
                        .unwrap_or_default(),
                );
            }
            Some(points.into())
        };
        let glow = grid(1);
        let points = match (grid(0), &glow) {
            (Some(points), _) => points,
            (None, Some(_)) => vec![MediumPoint::default(); MediumBlock::POINTS].into(),
            (None, None) => return None,
        };
        let flow = grid(2);
        Some(MediumBlock { at, points, glow, flow })
    }
}

/// What glows in bricks near each other is one, where there is much of it.
fn in_few(glows: &BTreeMap<BrickKey, Glow>) -> BTreeMap<Cube, Glow> {
    let mut side = 1;
    loop {
        let mut few: BTreeMap<Cube, Glow> = BTreeMap::new();
        for (key, glow) in glows {
            few.entry(Cube::of(*key, side)).or_default().add(glow);
        }
        if few.len() <= MOST_LIGHTS || side >= WIDEST_LIGHT {
            return few;
        }
        side *= 2;
    }
}

fn ball_of(world: &World, key: BrickKey) -> Option<&Ball> {
    key.square.land.on_ball().and_then(|(ball, _)| world.ball(ball))
}

/// The bricks around one, itself in the middle, and the way to each, in the
/// engine's axes, x fastest. Past the side of a planet's face there is none.
fn around(key: BrickKey) -> impl Iterator<Item = (BrickKey, [i32; 3])> {
    (0..27).map(move |index| {
        let way @ [x, up, z] = [index % 3, index / 3 % 3, index / 9].map(|step| step - 1);
        let mut other = key;
        other.square.x += x;
        other.square.y += z;
        other.floor += up;
        (other, way)
    })
}

/// A brick's points in the engine's axes, none where all of them are nothing.
fn thirds(points: &[Seen]) -> [Points; 3] {
    let side = BRICK_POINTS;
    let in_order = |point: &dyn Fn(&Seen) -> MediumPoint| -> Points {
        let places = (0..side.pow(3)).map(|index| {
            let [x, up, z] = [index % side, index / side % side, index / side / side];
            &points[x + side * (z + side * up)]
        });
        places.map(point).collect()
    };
    let part = |first: usize, is_seen: &dyn Fn(&Seen) -> bool| {
        if !points.iter().any(is_seen) {
            return Points::from([]);
        }
        in_order(&|point| MediumPoint::new([point[first], point[first + 1], point[first + 2]], point[first + 3]))
    };
    let stops = part(0, &|point| point[3] > LEAST);
    let glows = part(4, &|point| point[4..7].iter().any(|light| *light > LEAST));
    if stops.is_empty() && glows.is_empty() {
        return [stops, glows, Points::from([])];
    }
    let flows = in_order(&|point| {
        let [x, up, z, torn] = [point[8], point[9], point[10], point[11] / point[7].max(LEAST)];
        MediumPoint::new([x, up, z], torn.min(1.0))
    });
    [stops, glows, flows]
}

#[cfg(test)]
mod tests {
    use fluids_sim::{
        Amount, BallId, CellRect, CellSize, Columns, End, FluidId, Land, Place, Settings, Span, Terrain, TileKey,
    };
    use glam::Mat3;

    use super::*;

    /// Level ground, on a plane or all the way round.
    struct Level;

    impl Terrain for Level {
        fn columns(&self, area: CellRect, _: CellSize, out: &mut Columns) -> bool {
            for _ in area.cells() {
                out.push([Span::open(0)]);
            }
            true
        }
    }

    fn gas(name: &str) -> FluidId {
        fluids::named(name).unwrap()
    }

    fn world() -> World {
        World::new(Settings::default(), fluids::all())
    }

    fn puff(world: &mut World, name: &str, at: Spot, radius: f64, amount: f64) {
        let air = End::Air(Place { at, radius }, None);
        world.transfer(End::Outside(gas(name)), air, Amount::from_m3(amount), &Level);
    }

    /// The points of a medium's own, where they are and what they are.
    fn points(site: &Site, medium: &LiveMedium) -> Vec<(DVec3, [f32; 4])> {
        let edges = Mat3::from_cols_array_2d(&medium.edges).as_dmat3();
        let own = 1..=MediumBlock::OWN;
        let mut all = Vec::new();
        for block in medium.blocks.iter() {
            for index in 0..MediumBlock::POINTS {
                let across = MediumBlock::ACROSS;
                let at = [index % across, index / across % across, index / across / across];
                if !at.iter().all(|along| own.contains(along)) {
                    continue;
                }
                let place = [0, 1, 2].map(|k| {
                    f64::from(block.at[k]) + (at[k] as f64 - 0.5) / MediumBlock::OWN as f64
                        - 0.5 * f64::from(medium.side)
                });
                let place = site.place.position + site.place.rotation * (edges * DVec3::from_array(place));
                all.push((place, block.points[index].0.map(f32::from)));
            }
        }
        all
    }

    fn middle(points: &[(DVec3, [f32; 4])]) -> DVec3 {
        let all: f64 = points.iter().map(|(_, point)| f64::from(point[3])).sum();
        points
            .iter()
            .map(|(at, point)| *at * f64::from(point[3]))
            .sum::<DVec3>()
            / all
    }

    #[test]
    fn smoke_is_shown_where_it_is() {
        let mut world = world();
        // Over a corner of eight cubes.
        let at = Spot::from([66.5, -3.5, 12.5]);
        puff(&mut world, "smoke", at, 3.0, 20.0);
        let mut puffs = Puffs::default();
        puffs.look(&world);
        let mut all = Vec::new();
        for (_, site, medium) in puffs.media(&world) {
            assert_eq!(medium.size(), [64.0; 3]);
            all.extend(points(&site, &medium));
        }
        let held: f64 = all.iter().map(|(_, point)| f64::from(point[3]) / 8.0).sum();
        let extinction = fluids::look(gas("smoke")).extinction[0];
        println!("{} points, {held} of {}", all.len(), 20.0 * extinction);
        assert!((held / f64::from(20.0 * extinction) - 1.0).abs() < 0.01);
        let off = middle(&all).distance(DVec3::from_array(to_world(at.at)));
        assert!(off < 0.01, "{off} m off");
    }

    #[test]
    fn smoke_on_a_planet_is_shown_where_it_is() {
        const ID: BallId = BallId(3);
        for radius in [120.0, 900.0, 6.0e6] {
            let mut world = world();
            world.set_ball(ID, radius, 9.81);
            let ball = *world.ball(ID).unwrap();
            // Near where three faces meet its cells are the least square.
            for [x, y] in [[0.5, 0.5], [0.1, 0.12]] {
                let far = radius * std::f64::consts::FRAC_PI_2;
                let at = [x * far, y * far, 6.5].map(|along| along.floor() + 0.5);
                let spot = Spot {
                    land: Land::face(ID, 2),
                    at,
                };
                puff(&mut world, "steam", spot, 3.0, 20.0);
                let mut puffs = Puffs::default();
                puffs.look(&world);
                let mut all = Vec::new();
                for (cube, site, medium) in puffs.media(&world) {
                    println!("{radius} m: cubes of {}", cube.side);
                    all.extend(points(&site, &medium));
                }
                let off = middle(&all).distance(DVec3::from_array(ball.point(spot)));
                assert!(off < BENDS, "{radius} m: {off} m off");
                world.remove_ball(ID);
                world.set_ball(ID, radius, 9.81);
            }
        }
    }

    #[test]
    fn a_block_says_how_its_gas_moves_and_how_torn_it_is() {
        let mut world = world();
        puff(&mut world, "smoke", Spot::from([4.0, 4.0, 3.0]), 1.5, 4.0);
        for _ in 0..30 {
            world.step(&Level);
        }
        let mut puffs = Puffs::default();
        puffs.look(&world);
        let (mut up, mut all) = (0.0, 0.0);
        for (_, _, medium) in puffs.media(&world) {
            for block in medium.blocks.iter() {
                let flow = block.flow.as_ref().expect("it moves");
                for (point, flow) in block.points.iter().zip(flow.iter()) {
                    let much = point.0[3].to_f32();
                    if much < 0.1 {
                        continue;
                    }
                    let [_, rises, _, torn] = flow.0.map(|part| part.to_f32());
                    assert!((torn - fluids::look(gas("smoke")).wisps).abs() < 0.01, "{torn}");
                    up += rises * much;
                    all += much;
                }
            }
        }
        println!("it rises at {} m/s", up / all);
        assert!(up > 0.3 * all, "warm smoke rises");
    }

    #[test]
    fn only_what_changed_is_made_again() {
        let mut world = world();
        let left = Spot::from([4.5, 4.5, 4.5]);
        puff(&mut world, "poison", left, 1.0, 4.0);
        puff(&mut world, "poison", Spot::from([84.5, 4.5, 4.5]), 1.0, 4.0);
        let mut puffs = Puffs::default();
        let shown = |puffs: &Puffs, world: &World| -> Vec<Points> {
            let media = puffs.media(world);
            media
                .flat_map(|(_, _, medium)| {
                    medium
                        .blocks
                        .iter()
                        .map(|block| block.points.clone())
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        puffs.look(&world);
        let before = shown(&puffs, &world);
        assert_eq!(before.len(), 2);
        puffs.look(&world);
        puff(&mut world, "poison", left, 1.0, 1.0);
        puffs.look(&world);
        let after = shown(&puffs, &world);
        assert!(!Arc::ptr_eq(&before[0], &after[0]));
        assert!(Arc::ptr_eq(&before[1], &after[1]));
        // And all of it goes when the gas does.
        let everywhere = End::Air(Place { at: left, radius: 8.0 }, None);
        world.transfer(everywhere, End::Outside(gas("poison")), Amount::from_m3(100.0), &Level);
        puffs.look(&world);
        assert_eq!(shown(&puffs, &world).len(), 1);
    }

    #[test]
    fn a_block_ends_as_the_next_one_begins() {
        let mut world = world();
        puff(&mut world, "smoke", Spot::from([8.5, 4.5, 4.5]), 3.0, 30.0);
        let mut puffs = Puffs::default();
        puffs.look(&world);
        let media: Vec<_> = puffs.media(&world).collect();
        let [(_, _, medium)] = &media[..] else {
            panic!("one cube")
        };
        let block = |at: [u32; 3]| medium.blocks.iter().find(|block| block.at == at).expect("it is there");
        let (left, right) = (block([0; 3]), block([1, 0, 0]));
        let across = MediumBlock::ACROSS;
        let mut seen = 0;
        for index in (0..MediumBlock::POINTS).step_by(across) {
            let own = [index / across % across, index / across / across];
            if !own.iter().all(|along| (1..=MediumBlock::OWN).contains(along)) {
                continue;
            }
            assert_eq!(left.points[index + across - 1], right.points[index + 1]);
            assert_eq!(left.points[index + across - 2], right.points[index]);
            seen += usize::from(right.points[index].0[3].to_f32() > 0.0);
        }
        assert!(seen > 20, "{seen}");
    }

    /// What it takes to show all the air there may be, all of it moving.
    #[test]
    fn a_street_of_smoke_is_shown_in_time() {
        let mut world = world();
        let most = Settings::default().air.most_bricks as i32;
        for index in 0..most {
            let [x, y] = [index % 12, index / 12].map(|along| f64::from(along) * 8.0 + 4.5);
            puff(&mut world, "smoke", Spot::from([x, y, 4.5]), 4.0, 50.0);
        }
        let mut puffs = Puffs::default();
        let start = std::time::Instant::now();
        puffs.look(&world);
        println!("{} bricks in {:?}", world.air_stats().bricks, start.elapsed());
        let blocks: usize = puffs.media(&world).map(|(_, _, medium)| medium.blocks.len()).sum();
        assert_eq!(blocks, world.air_stats().bricks);
    }

    #[test]
    fn a_fire_gives_the_light_of_its_flames_from_where_they_are() {
        let mut world = world();
        let at = Spot::from([20.5, -11.5, 1.5]);
        puff(&mut world, "methane", at, 3.0, 40.0);
        assert!(world.ignite(at, 4.0, &Level));
        let mut puffs = Puffs::default();
        puffs.look(&world);
        let mut flames = Glow::default();
        for puff in puffs.bricks.values() {
            flames.add(&puff.glow);
        }
        let lights = puffs.lights(&world);
        let (mut given, mut middle) = (0.0, DVec3::ZERO);
        for (_, site, light) in &lights {
            assert!(light.radius > 0.3 && light.radius < 4.0, "{light:?}");
            given += light.intensity[0];
            middle += site.place.position * f64::from(light.intensity[0]);
        }
        middle /= f64::from(given);
        let all = flames.light.x * APART.powi(3) as f32;
        let off = middle.distance(DVec3::from_array(to_world(at.at)));
        println!("{} lights, {given} cd of {all}, {off} m off", lights.len());
        assert!(given > 0.2 * all && given <= all);
        assert!(off < 1.5, "{off} m off");
    }

    #[test]
    fn many_fires_are_as_bright_in_fewer_lights() {
        let glow = |x: i32| {
            let key = BrickKey {
                square: TileKey {
                    land: Land::PLANE,
                    x,
                    y: 0,
                },
                floor: 0,
            };
            let mut points = vec![[0.0; 12]; BRICK_POINTS.pow(3)];
            points[0][4..7].copy_from_slice(&[9.0, 6.0, 3.0]);
            (key, Glow::of(key, &points))
        };
        for fires in [3, 100] {
            let few = in_few(&(0..fires).map(glow).collect());
            assert!(few.len() <= MOST_LIGHTS && few.len() >= MOST_LIGHTS.min(fires as usize) / 2);
            let given: f32 = few.values().map(|glow| glow.shines().intensity[0]).sum();
            assert!((given / (fires as f32 * 9.0 / 8.0) - 1.0).abs() < 1.0e-3, "{given}");
        }
    }
}
