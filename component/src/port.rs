//! Springs, drains and pumps.

use engine_class_derive::{engine_class, world_component};
use pulsar_reflection::Reflectable;
use serde::{Deserialize, Serialize};

use crate::findings::{Limit, MOST_LITRES};
use crate::fluids::{self, FluidName};
use crate::session::{InFluid, Not, Scene};
use crate::simulation::{Point, Thing};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Reflectable, Default)]
pub enum FluidPortKind {
    /// Fluid comes out of nowhere here.
    #[default]
    Spring,
    /// Fluid here goes nowhere.
    Drain,
    /// Fluid here goes to the target.
    Pump,
    /// The rain that falls around comes here, while the clouds over it rain.
    Rain,
}

/// Moves fluid at a steady rate, as far as there is some and there is room.
/// An end on an object with a Fluid Container is that container, and else
/// the ground there, or the air when the fluid is a gas: a chimney, a leak, a
/// fan that airs a room.
#[engine_class(category = "Fluids", clone, debug, serialize, deserialize)]
#[category("Port", category_color = "#3BA7D9")]
#[serde(default)]
pub struct FluidPortComponent {
    #[property(category = "Port")]
    pub enabled: bool,
    #[property(category = "Port")]
    pub kind: FluidPortKind,
    /// What a spring gives: water, oil, honey, lava, smoke, steam, poison,
    /// methane or fog. A drain and a pump take whatever lies on the ground,
    /// unless this is a gas: then they take that out of the air, and with
    /// "air" any gas.
    #[property(category = "Port")]
    pub fluid: FluidName,
    #[property(min = 0.0, max = 1000000.0, step = 10.0, category = "Port")]
    pub litres_per_second: f32,
    /// The ground whose rain comes here, in square metres: 1 mm of rain on
    /// each is a litre.
    #[property(min = 0.0, max = 100000000.0, step = 100.0, category = "Port")]
    pub catchment_m2: f32,
    /// Metres around the object it takes from or gives to.
    #[property(min = 0.0, max = 50.0, step = 0.1, category = "Port")]
    pub radius: f32,
    /// The name of the object a pump gives to.
    #[property(category = "Port")]
    pub target: String,
}

impl Default for FluidPortComponent {
    fn default() -> Self {
        Self {
            enabled: true,
            kind: FluidPortKind::Spring,
            fluid: fluids::DEFAULT.into(),
            litres_per_second: 100.0,
            catchment_m2: 1000.0,
            radius: 0.5,
            target: String::new(),
        }
    }
}

#[world_component]
impl FluidPortComponent {}

impl InFluid for FluidPortComponent {
    fn limits(&self) -> Vec<Limit> {
        vec![
            ("litres_per_second", self.litres_per_second, 0.0, MOST_LITRES),
            ("catchment_m2", self.catchment_m2, 0.0, 1.0e12),
            ("radius", self.radius, 0.0, 50.0),
        ]
    }

    fn thing(&self, scene: &mut Scene<'_>) -> Result<Thing, Not> {
        let gas = match self.kind {
            FluidPortKind::Rain => None,
            _ => fluids::gas(&self.fluid),
        };
        if !scene.rules.world.flows {
            return Err(Not::Now);
        }
        let here = scene.end_at(scene.owner, self.radius, gas)?;
        let outside = || fluids::named(&self.fluid).map(Point::Outside);
        let mut rate = f64::from(self.litres_per_second) / 1000.0;
        let (from, to) = match self.kind {
            FluidPortKind::Spring => (outside()?, here),
            // Outside takes any fluid.
            FluidPortKind::Drain => (here, Point::Outside(fluids::named(fluids::DEFAULT)?)),
            FluidPortKind::Pump => {
                let target = scene
                    .object(&self.target)
                    .ok_or_else(|| format!("no object is called \"{}\"", self.target))?;
                (here, scene.end_at(target, self.radius, gas)?)
            }
            FluidPortKind::Rain => {
                rate = scene.rain()? * f64::from(self.catchment_m2);
                (Point::Outside(fluids::named(fluids::DEFAULT)?), here)
            }
        };
        Ok(Thing::Port { from, to, rate })
    }
}
