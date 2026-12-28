//! The fluids a level can hold.

use std::sync::LazyLock;

use fluids_sim::{Fluid, FluidId, Fluids};
use helio_water_api::SurfaceLook;
use pulsar_liquids::Liquid;

/// The fluid a component starts with.
pub const DEFAULT: &str = "water";

static ALL: LazyLock<Fluids> = LazyLock::new(|| {
    let fluid = |name: &str, density, viscosity, chezy| Fluid {
        name: name.into(),
        density,
        viscosity,
        chezy,
        is_gas: false,
        warmth: 0.0,
        burns: None,
    };
    Fluids::new(vec![
        Fluid::water(),
        fluid("oil", 900.0, 1.0e-4, 40.0),
        fluid("honey", 1400.0, 1.0e-2, 40.0),
        fluid("lava", 2700.0, 1.0, 30.0),
    ])
});

/// Every fluid there is.
pub fn all() -> Fluids {
    ALL.clone()
}

/// The fluid called `name`, in any case.
pub fn named(name: &str) -> Result<FluidId, String> {
    ALL.find(&name.trim().to_lowercase())
        .ok_or_else(|| format!("no fluid is called \"{name}\""))
}

/// The fluid that is a liquid of the engine's, if it is one of these.
pub fn of(liquid: Liquid) -> Option<FluidId> {
    let ids = (0..=u16::MAX).map(FluidId);
    let mut known = ids.map_while(|id| Some((id, ALL.get(id)?)));
    known
        .find(|(_, fluid)| Liquid::named(&fluid.name) == liquid)
        .map(|(id, _)| id)
}

/// A fluid's name.
pub fn name(id: FluidId) -> String {
    ALL.get(id).map_or_else(String::new, |fluid| fluid.name.to_string())
}

/// The names of all of them, by their ids.
pub fn names() -> Vec<String> {
    let ids = (0..=u16::MAX).map(FluidId);
    ids.map_while(|id| Some(ALL.get(id)?.name.to_string())).collect()
}

/// The fluid that was called `name` when it was saved. One there no longer is
/// comes back as water, so that its amount is not lost.
pub fn known(name: &str) -> FluidId {
    named(name).unwrap_or(FluidId(0))
}

/// What a fluid looks like.
pub fn look(id: FluidId) -> SurfaceLook {
    let look = |color, extinction| SurfaceLook {
        color,
        extinction,
        foam: 0.0,
        ripples: 0.0,
    };
    match name(id).as_str() {
        "oil" => look([0.012, 0.009, 0.004], [3.0, 4.0, 6.0]),
        "honey" => look([0.35, 0.14, 0.01], [0.6, 2.2, 9.0]),
        // It does not glow yet: the water plugin's surfaces give no light.
        "lava" => look([0.9, 0.16, 0.02], [40.0; 3]),
        _ => SurfaceLook {
            foam: 1.0,
            ripples: 0.3,
            ..look([0.0, 0.05, 0.08], [0.42, 0.075, 0.048])
        },
    }
}
