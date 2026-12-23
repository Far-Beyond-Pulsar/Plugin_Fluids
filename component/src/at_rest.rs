//! What a fluid body looks like while its level is edited: its surface at
//! rest, flat over its whole box. The ground in the scene hides what lies
//! under it, so the shore shows where it will be. In play the fluid world
//! draws the body instead ([`crate::picture`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use fluids_sim::BodySpec;
use helio_water_api::{LiveSurface, SurfaceVertex};
use pulsar_scene_model::attachments::enabled_components;
use pulsar_scene_model::hierarchy_transform::world_matrix_of;
use pulsar_scene_model::world_ext::SceneWorldExt;
use pulsar_scene_model::{Transform, TransformValue, Transient, Visibility};
use pulsar_scenedb::phase::SimulateA;
use pulsar_scenedb::{Entity, Subsystem, World};

use crate::FluidBodyComponent;
use crate::fluids;
use crate::ground::{to_sim, to_world};
use crate::session::FluidLink;

/// Keeps a surface in the scene for every enabled body that is not in play.
#[derive(Default)]
pub struct BodiesAtRest {
    /// By the body's instance: what is shown, and the object that holds it.
    shown: BTreeMap<u64, (BodySpec, Entity)>,
}

impl BodiesAtRest {
    pub const NAME: &'static str = "pulsar.fluids.bodies_at_rest";

    fn step(&mut self, world: &mut World) {
        // Every body each frame: a move of its object, or of one above it,
        // leaves no change to look for on the body.
        let bodies: BTreeMap<u64, BodySpec> = enabled_components::<FluidBodyComponent>(world)
            .filter(|(instance, _, body)| body.enabled && world.get::<FluidLink>(*instance).is_none())
            .filter_map(|(instance, owner, body)| {
                let place = world_matrix_of(world, owner)?.w_axis.truncate();
                Some((instance.bits(), body.spec(to_sim(place.to_array())).ok()?))
            })
            .collect();
        self.shown.retain(|instance, (spec, object)| {
            let stays = world.is_alive(*object) && bodies.get(instance) == Some(spec);
            if !stays && world.is_alive(*object) {
                world.despawn_tree(*object);
            }
            stays
        });
        for (instance, spec) in bodies {
            self.shown.entry(instance).or_insert_with(|| {
                let object = show(world, &spec);
                (spec, object)
            });
        }
    }
}

/// The body's surface in the scene. The object has no id or name, so nothing
/// lists or saves it.
fn show(world: &mut World, body: &BodySpec) -> Entity {
    let middle = [0, 1].map(|axis| (body.min[axis] + body.max[axis]) * 0.5);
    let half = [0, 1].map(|axis| ((body.max[axis] - body.min[axis]) * 0.5) as f32);
    let depth = (body.level - body.bottom) as f32;
    let corner = |x: f32, z: f32| SurfaceVertex::new([x * half[0], 0.0, z * half[1]], depth);
    world.spawn_bundle((
        Transform::new(TransformValue {
            position: to_world([middle[0], middle[1], body.level]),
            ..TransformValue::default()
        }),
        Visibility::default(),
        Transient,
        LiveSurface {
            vertices: Arc::from([
                corner(-1.0, -1.0),
                corner(-1.0, 1.0),
                corner(1.0, 1.0),
                corner(1.0, -1.0),
            ]),
            indices: Arc::from([0, 1, 2, 0, 2, 3]),
            look: fluids::look(body.fluid),
            behind: 0.0,
        },
    ))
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
