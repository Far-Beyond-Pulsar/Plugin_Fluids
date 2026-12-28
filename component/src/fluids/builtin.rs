//! The fluids every game has.

use super::file::{Burns, FluidFile, Look};

/// A liquid as thick and as free as this, seen through less.
fn liquid(density: f32, viscosity: f32, glide: f32, color: [f32; 3], extinction: [f32; 3]) -> FluidFile {
    FluidFile {
        density,
        viscosity,
        glide,
        // Only water does.
        dries: 0.0,
        look: Look {
            color,
            extinction,
            foam: 0.0,
            ripples: 0.0,
            ..Look::default()
        },
        ..FluidFile::default()
    }
}

fn gas(density: f32, warmth: f32, extinction: f32, color: [f32; 3], wisps: f32) -> FluidFile {
    let like = liquid(density, 1.5e-5, 40.0, color, [extinction; 3]);
    FluidFile {
        gas: true,
        warmth,
        look: Look { wisps, ..like.look },
        ..like
    }
}

fn tagged(tag: &str, fluid: FluidFile) -> FluidFile {
    FluidFile {
        tags: vec![tag.into()],
        ..fluid
    }
}

/// Their names, and what they are. A player's machine and its server number
/// them alike.
pub fn all() -> [(&'static str, FluidFile); 9] {
    [
        ("water", tagged("drinkable", FluidFile::default())),
        (
            "oil",
            FluidFile {
                // A pool of crude oil burns down some 5 mm a minute. A litre
                // of it would make 10 m^3 of warm smoke: as much as that is a
                // match for a building's air, not for a game's room.
                burns: Some(Burns::default()),
                ..tagged(
                    "flammable",
                    liquid(900.0, 1.0e-4, 40.0, [0.012, 0.009, 0.004], [3.0, 4.0, 6.0]),
                )
            },
        ),
        (
            "honey",
            liquid(1400.0, 1.0e-2, 40.0, [0.35, 0.14, 0.01], [0.6, 2.2, 9.0]),
        ),
        (
            "lava",
            FluidFile {
                look: Look {
                    // As rock is, and brighter than a flame in its cracks.
                    color: [0.05, 0.03, 0.025],
                    extinction: [40.0; 3],
                    glow: [1600.0, 280.0, 16.0],
                    crust: 0.98,
                    foam: 0.0,
                    ripples: 0.0,
                    ..Look::default()
                },
                ..tagged("hot", liquid(2700.0, 1.0, 30.0, [0.0; 3], [0.0; 3]))
            },
        ),
        // Soot swallows most of the light.
        ("smoke", gas(1.2, 300.0, 8.0, [0.32, 0.3, 0.28], 0.9)),
        ("steam", tagged("hot", gas(0.8, 60.0, 4.0, [0.99; 3], 0.8))),
        // Heavier than air: it fills a cellar from the floor up.
        ("poison", tagged("toxic", gas(3.0, 0.0, 2.0, [0.42, 0.72, 0.2], 0.6))),
        (
            "methane",
            FluidFile {
                burns: Some(Burns {
                    makes: 6.0,
                    rate: 3.0,
                    spreads: 5.0,
                    ..Burns::default()
                }),
                // As clear as air.
                ..tagged("flammable", gas(0.67, 0.0, 0.0, [1.0; 3], 0.6))
            },
        ),
        // A little cooler than the air it lies in, and even.
        ("fog", gas(1.22, -2.0, 1.5, [0.99; 3], 0.3)),
    ]
}
