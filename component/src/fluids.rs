//! The fluids a level can hold.

use std::sync::LazyLock;

use fluids_sim::{Fluid, FluidId, Fluids};

/// The fluid a component starts with.
pub const DEFAULT: &str = "water";

static ALL: LazyLock<Fluids> = LazyLock::new(|| {
    let fluid = |name: &str, density, viscosity, chezy| Fluid {
        name: name.into(),
        density,
        viscosity,
        chezy,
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

/// A fluid's name.
pub fn name(id: FluidId) -> String {
    ALL.get(id).map_or_else(String::new, |fluid| fluid.name.to_string())
}
