//! The fluids a level can hold.

use std::sync::LazyLock;

use fluids_sim::{Burning, Fluid, FluidId, Fluids};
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
    // The order is kept: a fluid's number is where it is in this list.
    const SMOKE: FluidId = FluidId(4);
    let burns = |makes, rate, spreads| {
        Some(Burning {
            into: SMOKE,
            makes,
            rate,
            spreads,
        })
    };
    Fluids::new(vec![
        Fluid::water(),
        Fluid {
            // A pool of crude oil burns down some 5 mm a minute. A litre of
            // it would make 10 m^3 of warm smoke: as much as that is a match
            // for a building's air, not for a game's room.
            burns: burns(1500.0, 1.0e-4, 0.3),
            ..fluid("oil", 900.0, 1.0e-4, 40.0)
        },
        fluid("honey", 1400.0, 1.0e-2, 40.0),
        fluid("lava", 2700.0, 1.0, 30.0),
        Fluid::gas("smoke", 1.2, 300.0),
        Fluid::gas("steam", 0.8, 60.0),
        // Heavier than air: it fills a cellar from the floor up.
        Fluid::gas("poison", 3.0, 0.0),
        Fluid {
            burns: burns(6.0, 3.0, 5.0),
            ..Fluid::gas("methane", 0.67, 0.0)
        },
        // A little cooler than the air it lies in.
        Fluid::gas("fog", 1.22, -2.0),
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

/// What stands for whatever gas there is, where one is asked for by name.
pub const AIR: &str = "air";

/// The gases called `name`: one, any of them ([`AIR`]), or none when it is
/// not a gas.
pub fn gas(name: &str) -> Option<Option<FluidId>> {
    if name.trim().eq_ignore_ascii_case(AIR) {
        return Some(None);
    }
    named(name).ok().filter(|id| ALL.is_gas(*id)).map(Some)
}

/// Whether it fills the air instead of lying on the ground.
pub fn is_gas(id: FluidId) -> bool {
    ALL.is_gas(id)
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

/// What a gas looks like where the air is all that: how much light it stops a
/// metre, and what part of that goes on another way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GasLook {
    pub extinction: f32,
    pub albedo: [f32; 3],
}

/// What a gas looks like.
pub fn gas_look(id: FluidId) -> GasLook {
    let look = |extinction, albedo| GasLook { extinction, albedo };
    match name(id).as_str() {
        // Soot swallows most of it.
        "smoke" => look(8.0, [0.32, 0.3, 0.28]),
        "steam" => look(4.0, [0.99; 3]),
        "poison" => look(2.0, [0.42, 0.72, 0.2]),
        "fog" => look(1.5, [0.99; 3]),
        // Methane is as clear as air.
        _ => look(0.0, [1.0; 3]),
    }
}

/// What a liquid looks like.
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
