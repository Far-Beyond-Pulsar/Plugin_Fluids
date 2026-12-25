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
        area: Area::Flat { min, max },
        bottom: -1000.0,
        level,
        endless: false,
    }
}

pub fn place(x: f64, y: f64, z: f64, radius: f64) -> End {
    End::Place(Place {
        at: [x, y, z].into(),
        radius,
    })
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

/// The world as another process gets it: through bytes, into an empty one.
#[track_caller]
pub fn again(world: &World, terrain: &dyn Terrain) -> World {
    let mut saved = Saved {
        cell: world.settings().cell,
        bodies: Default::default(),
        squares: Default::default(),
    };
    let kept = world.saved();
    let mut bytes = Vec::new();
    kept.bodies.values().for_each(|body| body.write(&mut bytes));
    kept.squares.values().for_each(|square| square.write(&mut bytes));
    let mut from = &bytes[..];
    for id in kept.bodies.keys() {
        saved.bodies.insert(*id, SavedBody::read(&mut from).expect("a body"));
    }
    for key in kept.squares.keys() {
        saved
            .squares
            .insert(*key, SavedSquare::read(&mut from).expect("a square"));
    }
    println!("{} squares in {} bytes", kept.squares.len(), bytes.len());
    assert!(from.is_empty(), "{} bytes are left over", from.len());
    assert_eq!(saved, kept, "what is read is what was written");
    let mut new = World::new(world.settings().clone(), world.fluids().clone());
    // The ground comes before what is on it.
    for (id, ball) in world.balls() {
        new.set_ball(id, ball.radius, ball.gravity);
    }
    new.restore(saved, terrain);
    assert_exact(&new);
    new
}
