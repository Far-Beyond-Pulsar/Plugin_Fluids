//! What tells a game that something is in fluid, or in gas.

use engine_class_derive::{engine_class, world_component};
use fluids_sim::{AirSample, FluidId};
use glam::Vec3;
use pulsar_scenedb::{Entity, World, component_methods};

use crate::findings::{ANY, Limit};
use crate::fluids;
use crate::session::{FluidLink, InFluid, Not, Scene};
use crate::simulation::{Felt, Reading, Thing};

/// The part of the air from which on a gas is named.
const TRACE: f32 = 0.001;

/// A point of the object that knows the fluid it is in, and what gas is in the
/// air there. It tells the object's scripts when it goes under and when it
/// surfaces, and when a gas comes to it and is gone again.
#[engine_class(category = "Fluids", clone, debug, serialize, deserialize)]
#[category("Sensor", category_color = "#3BA7D9")]
#[serde(default)]
pub struct FluidSensorComponent {
    #[property(category = "Sensor")]
    pub enabled: bool,
    /// The point, in the object's space.
    #[property(category = "Sensor")]
    pub offset: [f32; 3],
    /// The part of the air that a gas has to be for its coming to be told: 0.02
    /// is where smoke starts to sting. It is gone at half of that.
    #[property(min = 0.001, max = 1.0, step = 0.005, category = "Sensor")]
    pub gas_from: f32,
}

impl Default for FluidSensorComponent {
    fn default() -> Self {
        Self {
            enabled: true,
            offset: [0.0; 3],
            gas_from: 0.02,
        }
    }
}

#[world_component]
impl FluidSensorComponent {}

impl InFluid for FluidSensorComponent {
    fn limits(&self) -> Vec<Limit> {
        let mut limits = vec![("gas_from", self.gas_from, TRACE, 1.0)];
        limits.extend(self.offset.map(|metres| ("offset", metres, -ANY, ANY)));
        limits
    }

    fn thing(&self, scene: &mut Scene<'_>) -> Result<Thing, Not> {
        Ok(Thing::Sensor {
            owner: scene.owner,
            at: scene.spot(self.offset)?,
            gas_from: self.gas_from,
        })
    }
}

/// The fluid the sensor is under, if it is.
fn over(world: &World, sensor: Entity) -> Result<Option<Felt>, String> {
    match FluidLink::of(world, sensor)?.reading(sensor) {
        Some(Reading::Sensor(felt, _)) => Ok(felt.filter(|felt| felt.under > 0.0)),
        _ => Err("the fluid sensor is not in play".into()),
    }
}

/// What is in the air at the sensor, if any gas is near.
fn breathes(world: &World, sensor: Entity) -> Result<Option<AirSample>, String> {
    match FluidLink::of(world, sensor)?.reading(sensor) {
        Some(Reading::Sensor(_, air)) => Ok(air),
        _ => Err("the fluid sensor is not in play".into()),
    }
}

/// The gas there is most of here, if there is any to speak of.
fn most_gas(world: &World, sensor: Entity) -> Result<Option<FluidId>, String> {
    let air = breathes(world, sensor)?.map_or_else(Vec::new, |air| air.parts);
    let most = air.into_iter().max_by(|(_, a), (_, b)| a.total_cmp(b));
    Ok(most.filter(|(_, part)| *part >= TRACE).map(|(gas, _)| gas))
}

/// The fluid it is in, or else the gas around it.
fn met(world: &World, sensor: Entity) -> Result<Option<FluidId>, String> {
    match over(world, sensor)? {
        Some(felt) => Ok(Some(felt.fluid)),
        None => most_gas(world, sensor),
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
        Ok(over(world, entity)?.map_or(0.0, |felt| felt.under))
    }

    /// The name of the fluid it is in, or nothing.
    #[world_method(pure, category = "Fluids")]
    fn fluid(world: &World, entity: Entity) -> Result<String, String> {
        Ok(over(world, entity)?.map_or_else(String::new, |felt| fluids::name(felt.fluid)))
    }

    /// How the fluid it is in flows, in metres a second.
    #[world_method(pure, category = "Fluids")]
    fn flow(world: &World, entity: Entity) -> Result<Vec3, String> {
        Ok(over(world, entity)?.map_or(Vec3::ZERO, |felt| felt.flow))
    }

    /// The name of the gas there is most of in the air here, or nothing in
    /// plain air.
    #[world_method(pure, category = "Fluids")]
    fn gas(world: &World, entity: Entity) -> Result<String, String> {
        Ok(most_gas(world, entity)?.map_or_else(String::new, fluids::name))
    }

    /// The part of the air here that is the gas of this name, or with "air"
    /// that is any gas: from 0 to 1.
    #[world_method(pure, category = "Fluids")]
    fn gas_share(world: &World, entity: Entity, gas: String) -> Result<f64, String> {
        let only = fluids::gas(&gas).ok_or_else(|| format!("no gas is called \"{gas}\""))?;
        let air = breathes(world, entity)?.map_or_else(Vec::new, |air| air.parts);
        let parts = air.into_iter().filter(|(gas, _)| only.is_none_or(|only| only == *gas));
        Ok(parts.map(|(_, part)| f64::from(part)).sum::<f64>().min(1.0))
    }

    /// How many kelvin warmer it is here than outside, by a fire and its
    /// smoke.
    #[world_method(pure, category = "Fluids")]
    fn warmth(world: &World, entity: Entity) -> Result<f64, String> {
        Ok(breathes(world, entity)?.map_or(0.0, |air| f64::from(air.warmth)))
    }

    /// How much of what is around it is this fluid, or any fluid with this
    /// tag, from 0 to 1: "toxic", "hot", "slime". Under a surface that is the
    /// fluid there, and elsewhere a part of the air.
    #[world_method(pure, category = "Fluids")]
    fn share_of(world: &World, entity: Entity, fluid_or_tag: String) -> Result<f64, String> {
        if let Some(felt) = over(world, entity)? {
            return Ok(if fluids::is(felt.fluid, &fluid_or_tag) {
                1.0
            } else {
                0.0
            });
        }
        let air = breathes(world, entity)?.map_or_else(Vec::new, |air| air.parts);
        let parts = air.into_iter().filter(|(gas, _)| fluids::is(*gas, &fluid_or_tag));
        Ok(parts.map(|(_, part)| f64::from(part)).sum::<f64>().min(1.0))
    }

    /// The number the fluid it is in, or the gas around it, has under this name
    /// in its file, or 0.
    #[world_method(pure, category = "Fluids")]
    fn fluid_number(world: &World, entity: Entity, name: String) -> Result<f64, String> {
        Ok(fluids::number(met(world, entity)?, &name))
    }

    /// The text the fluid it is in, or the gas around it, has under this name
    /// in its file, or nothing.
    #[world_method(pure, category = "Fluids")]
    fn fluid_text(world: &World, entity: Entity, name: String) -> Result<String, String> {
        Ok(fluids::text(met(world, entity)?, &name))
    }
}
