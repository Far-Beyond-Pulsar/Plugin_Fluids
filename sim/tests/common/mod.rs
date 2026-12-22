//! Grounds and checks the tests share.
#![allow(dead_code, reason = "each test uses some of these")]

use fluids_sim::*;

pub const WATER: FluidId = FluidId(0);
pub const OIL: FluidId = FluidId(1);

pub fn fluids() -> Fluids {
    let oil = Fluid {
        name: "oil".into(),
        density: 900.0,
        viscosity: 1.0e-4,
        chezy: 40.0,
    };
    Fluids::new(vec![Fluid::water(), oil])
}

pub fn world(settings: Settings) -> World {
    World::new(settings, fluids())
}

/// A ground given as the spans of a column at a position in metres. It can be
/// dug, and counts what is asked of it.
pub struct Ground<F>(pub F);

impl<F: Fn(f64, f64) -> Vec<(f64, f64)>> Terrain for Ground<F> {
    fn columns(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool {
        for_each_centre(area, cell, |x, y| {
            out.push((self.0)(x, y).into_iter().map(|(floor, ceiling)| Span {
                floor: depth(floor),
                ceiling: if ceiling.is_infinite() { SOLID } else { depth(ceiling) },
            }));
        });
        true
    }
}

/// Open ground at a height, or a solid column.
pub fn open(height: f64) -> Vec<(f64, f64)> {
    vec![(height, f64::INFINITY)]
}

/// Repeatable noise from 0 to 1, the same over a quarter metre.
pub fn noise(x: f64, y: f64) -> f64 {
    let (i, j) = ((x * 4.0).floor() as i64, (y * 4.0).floor() as i64);
    ((i * 7919 + j * 104_729).rem_euclid(1000)) as f64 / 1000.0
}

pub fn pool(fluid: FluidId, min: [f64; 2], max: [f64; 2], level: f64) -> BodySpec {
    BodySpec {
        fluid,
        min,
        max,
        bottom: -1000.0,
        level,
        endless: false,
    }
}

pub fn place(x: f64, y: f64, z: f64, radius: f64) -> End {
    End::Place(Place { at: [x, y, z], radius })
}

/// Every cell of a rectangle in metres.
pub fn cells(min: [f64; 2], max: [f64; 2], cell: CellSize) -> CellRect {
    let index = |metres: f64| (metres / cell.metres()).floor() as i32;
    let (a, b) = (min.map(index), max.map(index));
    CellRect {
        min: a,
        size: [(b[0] - a[0] + 1) as u32, (b[1] - a[1] + 1) as u32],
    }
}

#[track_caller]
pub fn assert_exact(world: &World) {
    let balance = world.balance();
    assert!(
        balance.is_empty(),
        "after {} steps the accounts are off by {balance:?}",
        world.steps_taken()
    );
}

/// Steps until everything sleeps, and returns the steps it took.
#[track_caller]
pub fn settle(world: &mut World, terrain: &dyn Terrain, most: u32) -> u32 {
    for step in 0..most {
        if world.stats().awake == 0 {
            return step;
        }
        world.step(terrain);
        if step % 64 == 0 {
            assert_exact(world);
        }
    }
    panic!("still {:?} after {most} steps", world.stats());
}

pub fn surface(world: &World, x: f64, y: f64, z: f64) -> f64 {
    world
        .sample([x, y, z])
        .map_or(f64::NEG_INFINITY, |sample| sample.surface)
}
