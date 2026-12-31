//! What lights fires: a torch, a pilot light, a spark.

use engine_class_derive::{engine_class, world_component};
use glam::Vec3;
use pulsar_scenedb::{Entity, World, component_methods};

use crate::findings::Limit;
use crate::session::{FluidLink, InFluid, Not, Scene};
use crate::simulation::Thing;

/// A flame: what burns near it catches fire, oil on the ground and methane in
/// the air. The fire goes on by itself while there is fuel and fresh air, and
/// its own smoke puts it out in a closed room.
#[engine_class(category = "Fluids", clone, debug, serialize, deserialize)]
#[category("Fire", category_color = "#E0703A")]
#[serde(default)]
pub struct FluidFireComponent {
    /// Whether it lights what is near it by itself. A script lights and puts
    /// out fires with it either way.
    #[property(category = "Fire")]
    pub burning: bool,
    /// Whether scripts can use it.
    #[property(category = "Fire")]
    pub enabled: bool,
    /// Metres around the object that it lights.
    #[property(min = 0.0, max = 32.0, step = 0.1, category = "Fire")]
    pub radius: f32,
}

impl Default for FluidFireComponent {
    fn default() -> Self {
        Self {
            burning: true,
            enabled: true,
            radius: 0.5,
        }
    }
}

#[world_component]
impl FluidFireComponent {}

impl InFluid for FluidFireComponent {
    fn limits(&self) -> Vec<Limit> {
        vec![("radius", self.radius, 0.0, 32.0)]
    }

    fn thing(&self, scene: &mut Scene<'_>) -> Result<Thing, Not> {
        Ok(Thing::Flame {
            at: scene.spot([0.0; 3])?,
            // Below zero it lights nothing.
            radius: if self.burning { f64::from(self.radius) } else { -1.0 },
        })
    }
}

fn shared_at(
    world: &World,
    fire: Entity,
    point: Vec3,
) -> Result<(&crate::simulation::Shared, fluids_sim::Spot), String> {
    if !point.is_finite() {
        return Err("the point is not a place".into());
    }
    let shared = FluidLink::of(world, fire)?;
    Ok((shared, shared.globes().spot(point.as_dvec3())))
}

#[component_methods]
impl FluidFireComponent {
    /// Lights what burns within `radius` metres of `point`. Whether anything
    /// did.
    #[world_method(category = "Fluids")]
    fn ignite_at(world: &mut World, entity: Entity, point: Vec3, radius: f32) -> Result<bool, String> {
        let (shared, at) = shared_at(world, entity, point)?;
        shared.ignite(at, f64::from(radius.max(0.0)))
    }

    /// Puts out what burns within `radius` metres of `point`.
    #[world_method(category = "Fluids")]
    fn put_out_at(world: &mut World, entity: Entity, point: Vec3, radius: f32) -> Result<(), String> {
        let (shared, at) = shared_at(world, entity, point)?;
        shared.put_out(at, f64::from(radius.max(0.0)))
    }
}
