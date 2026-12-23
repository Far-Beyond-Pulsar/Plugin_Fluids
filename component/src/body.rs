//! A pond, a lake, a flooded room: fluid at rest over the ground.

use engine_class_derive::{engine_class, world_component};
use fluids_sim::BodySpec;

use crate::fluids;
use crate::session::{InFluid, Scene};
use crate::simulation::Thing;

/// Fluid standing at the object's height, over whatever ground is in a box
/// under it. It lies still until something disturbs it: ground dug away
/// beside it, a pump, a bucket. The box is along the world's axes. Changing
/// or moving the component makes the body again, full.
#[engine_class(category = "Fluids", clone, debug, serialize, deserialize)]
#[category("Fluid", category_color = "#3BA7D9")]
#[serde(default)]
pub struct FluidBodyComponent {
    #[property(category = "Fluid")]
    pub enabled: bool,
    /// The fluid's name: water, oil, honey or lava.
    #[property(category = "Fluid")]
    pub fluid: String,
    /// Metres along X and Z, around the object. The ground decides the shore.
    #[property(min = 1.0, max = 100000.0, step = 1.0, category = "Fluid")]
    pub size: [f32; 2],
    /// Metres under the surface the box reaches. Ground deeper than that,
    /// such as a cave under a lake, stays dry.
    #[property(min = 0.1, max = 10000.0, step = 0.5, category = "Fluid")]
    pub depth: f32,
    /// Whether it keeps its level whatever is taken or added, as a sea does.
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
    /// The body with its object at a point of the fluid world's axes.
    pub(crate) fn spec(&self, [x, y, level]: [f64; 3]) -> Result<BodySpec, String> {
        let half = self.size.map(|size| f64::from(size.max(0.0)) * 0.5);
        Ok(BodySpec {
            fluid: fluids::named(&self.fluid)?,
            min: [x - half[0], y - half[1]],
            max: [x + half[0], y + half[1]],
            bottom: level - f64::from(self.depth.max(0.0)),
            level,
            endless: self.endless,
        })
    }
}

impl InFluid for FluidBodyComponent {
    fn thing(&self, scene: &mut Scene<'_>) -> Result<Thing, String> {
        self.spec(scene.point([0.0; 3])).map(Thing::Body)
    }
}
