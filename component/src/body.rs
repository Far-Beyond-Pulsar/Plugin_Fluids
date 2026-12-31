//! A pond, a lake, a flooded room: fluid at rest over the ground. Or gas that
//! is there when play begins.

use engine_class_derive::{engine_class, world_component};
use fluids_sim::{Area, BodySpec, Supply};
use glam::{DMat4, DVec3};

use crate::findings::{self, ANY, Limit};
use crate::fluids::{self, FluidName};
use crate::globes::{Globe, Globes};
use crate::ground::to_sim;
use crate::session::{InFluid, Not, Scene};
use crate::simulation::Thing;

/// Fluid standing at the object's height, over whatever ground is in a box
/// under it. It lies still until something disturbs it: ground dug away
/// beside it, a pump, a bucket. The box is along the world's axes. On a
/// planet it lies round it, along the object's own X as that is level there.
/// Changing or moving the component makes the body again, full; moving the
/// planet does not.
///
/// A gas fills the open air of the box when play begins, and then goes where
/// it goes: a bank of fog, a room of poison. None comes again when the object
/// moves.
#[engine_class(category = "Fluids", clone, debug, serialize, deserialize)]
#[category("Fluid", category_color = "#3BA7D9")]
#[serde(default)]
pub struct FluidBodyComponent {
    #[property(category = "Fluid")]
    pub enabled: bool,
    /// Which fluid: water, oil, honey, lava, a gas (smoke, steam, poison,
    /// methane, fog), or a `.fluid` file of the game's own.
    #[property(category = "Fluid")]
    pub fluid: FluidName,
    /// Metres along X and Z, around the object. The ground decides the shore.
    #[property(min = 1.0, max = 100000.0, step = 1.0, category = "Fluid")]
    pub size: [f32; 2],
    /// Metres under the surface the box reaches. Ground deeper than that,
    /// such as a cave under a lake, stays dry.
    #[property(min = 0.1, max = 10000.0, step = 0.5, category = "Fluid")]
    pub depth: f32,
    /// Whether it keeps its level whatever is taken or added, as a sea does.
    /// A gas does not.
    #[property(category = "Fluid")]
    pub endless: bool,
}

impl Default for FluidBodyComponent {
    fn default() -> Self {
        Self {
            enabled: true,
            fluid: fluids::DEFAULT.into(),
            size: [20.0; 2],
            depth: 10.0,
            endless: false,
        }
    }
}

#[world_component]
impl FluidBodyComponent {}

impl FluidBodyComponent {
    /// The body with its object at a place in the world.
    pub(crate) fn spec(&self, globes: &Globes, object: DMat4) -> Result<BodySpec, String> {
        findings::check(&self.limits())?;
        let half = self.size.map(|size| f64::from(size) * 0.5);
        let at = object.w_axis.truncate();
        let axes = [object.x_axis, object.z_axis].map(|axis| axis.truncate());
        let (area, level) = around(globes.over(at), at, axes, half)?;
        Ok(BodySpec {
            fluid: fluids::named(&self.fluid)?,
            area,
            bottom: level - f64::from(self.depth),
            level,
            supply: if self.endless { Supply::Endless } else { Supply::Own },
        })
    }
}

/// The ground as far as `half` each way from a point, and how high that is: on
/// the planet, if it is on one, along these axes of an object, elsewhere along
/// the world's.
pub(crate) fn around(
    globe: Option<&Globe>,
    at: DVec3,
    axes: [DVec3; 2],
    half: [f64; 2],
) -> Result<(Area, f64), &'static str> {
    let Some(globe) = globe else {
        let [x, y, level] = to_sim(at.to_array());
        let area = Area::Flat {
            min: [x - half[0], y - half[1]],
            max: [x + half[0], y + half[1]],
        };
        return Ok((area, level));
    };
    let there = globe.place.to_local(at);
    let up = there.try_normalize().ok_or("it is in the middle of a planet")?;
    let level = |axis: DVec3| {
        let along = globe.place.rotation.inverse() * axis.normalize_or_zero();
        let along = along - up * up.dot(along);
        // One that stands upright shows no way.
        (along.length() > 1.0e-3).then(|| along.normalize())
    };
    let along = level(axes[0]).or(level(axes[1])).unwrap_or(up.any_orthonormal_vector());
    let area = Area::Round {
        ball: globe.id,
        middle: up.to_array(),
        along: along.to_array(),
        half,
    };
    Ok((area, there.length() - globe.ball.radius))
}

impl InFluid for FluidBodyComponent {
    fn limits(&self) -> Vec<Limit> {
        vec![
            ("size", self.size[0], 0.01, ANY),
            ("size", self.size[1], 0.01, ANY),
            ("depth", self.depth, 0.01, ANY),
        ]
    }

    fn thing(&self, scene: &mut Scene<'_>) -> Result<Thing, Not> {
        let object = scene.object_at(scene.owner)?;
        let mut spec = self.spec(scene.globes, object)?;
        if scene.rules.endless {
            spec.supply = Supply::Endless;
        }
        Ok(if fluids::is_gas(spec.fluid) {
            Thing::Gas {
                gas: spec.fluid,
                area: spec.area,
                heights: [spec.bottom, spec.level],
            }
        } else {
            Thing::Body(spec)
        })
    }
}
