//! What tells a game that something is in fluid.

use engine_class_derive::{engine_class, world_component};
use fluids_sim::Sample;
use glam::Vec3;
use pulsar_scenedb::{Entity, World, component_methods};

use crate::fluids;
use crate::ground::to_world;
use crate::session::{FluidLink, InFluid, Scene};
use crate::simulation::{Reading, Thing};

/// A point of the object that knows the fluid it is in. It tells the object's
/// scripts when it goes under and when it surfaces.
#[engine_class(category = "Fluids", clone, debug, serialize, deserialize)]
#[category("Sensor", category_color = "#3BA7D9")]
#[serde(default)]
pub struct FluidSensorComponent {
    #[property(category = "Sensor")]
    pub enabled: bool,
    /// The point, in the object's space.
    #[property(category = "Sensor")]
    pub offset: [f32; 3],
}

impl Default for FluidSensorComponent {
    fn default() -> Self {
        Self {
            enabled: true,
            offset: [0.0; 3],
        }
    }
}

#[world_component]
impl FluidSensorComponent {}

impl InFluid for FluidSensorComponent {
    fn thing(&self, scene: &mut Scene<'_>) -> Result<Thing, String> {
        Ok(Thing::Sensor {
            owner: scene.owner,
            at: scene.point(self.offset),
        })
    }
}

/// The fluid the sensor is under, if it is.
fn over(world: &World, sensor: Entity) -> Result<Option<Sample>, String> {
    match FluidLink::of(world, sensor)?.reading(sensor) {
        Some(Reading::Sensor(sample)) => Ok(sample.filter(|sample| sample.under > 0.0)),
        _ => Err("the fluid sensor is not in play".into()),
    }
}

#[component_methods]
impl FluidSensorComponent {
    /// Whether it is under the surface.
    #[world_method(pure, category = "Fluids")]
    fn is_submerged(world: &World, entity: Entity) -> Result<bool, String> {
        Ok(over(world, entity)?.is_some())
    }

    /// Metres it is under the surface, 0 when it is not.
    #[world_method(pure, category = "Fluids")]
    fn metres_under(world: &World, entity: Entity) -> Result<f64, String> {
        Ok(over(world, entity)?.map_or(0.0, |sample| sample.under))
    }

    /// The name of the fluid it is in, or nothing.
    #[world_method(pure, category = "Fluids")]
    fn fluid(world: &World, entity: Entity) -> Result<String, String> {
        Ok(over(world, entity)?.map_or_else(String::new, |sample| fluids::name(sample.fluid)))
    }

    /// How the fluid it is in flows, in metres a second.
    #[world_method(pure, category = "Fluids")]
    fn flow(world: &World, entity: Entity) -> Result<Vec3, String> {
        let [x, y] = over(world, entity)?.map_or([0.0; 2], |sample| sample.velocity);
        let flow = to_world([f64::from(x), f64::from(y), 0.0]);
        Ok(Vec3::from_array(flow.map(|v| v as f32)))
    }
}
