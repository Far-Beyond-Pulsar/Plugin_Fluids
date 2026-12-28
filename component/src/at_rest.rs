//! What a fluid body looks like while its level is edited: its surface at
//! rest, level over its whole box. The ground in the scene hides what lies
//! under it, so the shore shows where it will be. In play the fluid world
//! draws the body instead ([`crate::picture`]), once it has its first picture.

use std::collections::BTreeMap;
use std::f64::consts::FRAC_PI_2;

use fluids_sim::{Area, BodySpec};
use glam::{DMat3, DQuat, DVec3};
use helio_water_api::{LiveSurface, SurfaceVertex};
use pulsar_scene_model::attachments::enabled_components;
use pulsar_scene_model::hierarchy_transform::world_matrix_of;
use pulsar_scene_model::world_ext::SceneWorldExt;
use pulsar_scene_model::{Transient, Visibility};
use pulsar_scenedb::phase::SimulateA;
use pulsar_scenedb::{Entity, Subsystem, World};
use pulsar_solids::Placement;

use crate::FluidBodyComponent;
use crate::fluids;
use crate::globes::Globes;
use crate::ground::to_world;
use crate::picture::Site;
use crate::session::FluidLink;
use crate::simulation::is_same;

/// How far under a planet's round surface the middle of a flat triangle may
/// be, in metres, and into how many a body is cut along a side at most.
const SAG: f64 = 0.01;
const MOST_CUTS: f64 = 128.0;

/// Keeps a surface in the scene for every enabled body that no fluid world
/// draws.
#[derive(Default)]
pub struct BodiesAtRest {
    /// By the body's instance.
    shown: BTreeMap<u64, Shown>,
    globes: Globes,
    /// The fluids looked like this ([`fluids::looks`]).
    looks: u64,
}

struct Shown {
    spec: BodySpec,
    object: Entity,
    site: Site,
}

impl BodiesAtRest {
    pub const NAME: &'static str = "pulsar.fluids.bodies_at_rest";

    fn step(&mut self, world: &mut World) {
        // Every body each frame: a move of its object, or of one above it,
        // leaves no change to look for on the body.
        let bodies: Vec<_> = enabled_components::<FluidBodyComponent>(world)
            .filter(|(instance, _, body)| {
                let link = world.get::<FluidLink>(*instance);
                body.enabled && !link.is_some_and(|link| link.shared().is_shown())
            })
            .filter_map(|(instance, owner, body)| Some((instance.bits(), body.clone(), world_matrix_of(world, owner)?)))
            .collect();
        if bodies.is_empty() && self.shown.is_empty() {
            return;
        }
        let globes = Globes::of(world, pulsar_gravity::LEVEL, || pulsar_solids::sources(world));
        let here = bodies
            .into_iter()
            .filter(|(.., at)| !globes.is_coming(at.w_axis.truncate()));
        let bodies: BTreeMap<u64, BodySpec> = here
            .filter_map(|(instance, body, at)| Some((instance, body.spec(&globes, at).ok()?)))
            // A gas has no surface.
            .filter(|(_, spec)| !fluids::is_gas(spec.fluid))
            .collect();
        let ball = |id| globes.get(id).map(|globe| &globe.ball);
        let looks = fluids::looks();
        let looks_same = std::mem::replace(&mut self.looks, looks) == looks;
        self.shown.retain(|instance, shown| {
            let same = |spec| is_same(spec, &shown.spec, ball);
            let stays = looks_same && world.is_alive(shown.object) && bodies.get(instance).is_some_and(same);
            if !stays && world.is_alive(shown.object) {
                world.despawn_tree(shown.object);
            }
            stays
        });
        if globes != self.globes {
            self.globes = globes;
            for shown in self.shown.values().filter(|shown| shown.site.ball.is_some()) {
                world.insert(shown.object, shown.site.transform(&self.globes));
            }
        }
        for (instance, spec) in bodies {
            self.shown.entry(instance).or_insert_with(|| {
                let (site, surface) = surface(&spec, &self.globes);
                // No id or name, so nothing lists or saves it.
                let bundle = (site.transform(&self.globes), Visibility::default(), Transient, surface);
                let object = world.spawn_bundle(bundle);
                Shown { spec, object, site }
            });
        }
    }
}

/// The body's surface, and where it is.
fn surface(body: &BodySpec, globes: &Globes) -> (Site, LiveSurface) {
    let (site, half, radius) = match body.area {
        Area::Flat { min, max } => {
            let [x, y] = [0, 1].map(|axis| (min[axis] + max[axis]) * 0.5);
            let place = Placement {
                position: DVec3::from_array(to_world([x, y, body.level])),
                ..Placement::IDENTITY
            };
            let half = [0, 1].map(|axis| (max[axis] - min[axis]) * 0.5);
            (Site { ball: None, place }, half, f64::INFINITY)
        }
        Area::Round {
            ball,
            middle,
            along,
            half,
        } => {
            let radius = globes.get(ball).map_or(1.0, |globe| globe.ball.radius);
            let [up, along] = [middle, along].map(DVec3::from_array);
            let turn = DMat3::from_cols(along, up, along.cross(up));
            let place = Placement {
                position: up * (radius + body.level),
                rotation: DQuat::from_mat3(&turn).normalize(),
            };
            // No farther than round to the other side, and to the poles.
            let half = [
                half[0].min(radius * std::f64::consts::PI),
                half[1].min(radius * FRAC_PI_2),
            ];
            let ball = Some(ball);
            (Site { ball, place }, half, radius)
        }
    };
    let cut = |half: f64| {
        let step = (8.0 * SAG * radius).sqrt();
        (2.0 * half / step).ceil().clamp(1.0, MOST_CUTS) as u32
    };
    let [wide, long] = half.map(cut);
    let depth = (body.level - body.bottom) as f32;
    let point = |i: u32, j: u32| {
        let x = (f64::from(i) / f64::from(wide) * 2.0 - 1.0) * half[0];
        let z = (f64::from(j) / f64::from(long) * 2.0 - 1.0) * half[1];
        if radius.is_infinite() {
            return [x as f32, 0.0, z as f32];
        }
        let ((sin_x, cos_x), (sin_z, cos_z)) = ((x / radius).sin_cos(), (z / radius).sin_cos());
        let far = radius + body.level;
        [cos_z * sin_x * far, (cos_z * cos_x - 1.0) * far, sin_z * far].map(|metres| metres as f32)
    };
    let corners = (0..=long).flat_map(|j| (0..=wide).map(move |i| (i, j)));
    let quads = (0..long).flat_map(|j| (0..wide).map(move |i| j * (wide + 1) + i));
    let next = wide + 1;
    let surface = LiveSurface {
        vertices: corners.map(|(i, j)| SurfaceVertex::new(point(i, j), depth)).collect(),
        indices: quads
            .flat_map(|first| {
                [
                    first,
                    first + next,
                    first + next + 1,
                    first,
                    first + next + 1,
                    first + 1,
                ]
            })
            .collect(),
        look: fluids::surface_look(body.fluid),
        behind: 0.0,
    };
    (site, surface)
}

impl Subsystem for BodiesAtRest {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    fn simulate_a(&mut self, world: &mut World, _witness: &SimulateA) {
        self.step(world);
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}
