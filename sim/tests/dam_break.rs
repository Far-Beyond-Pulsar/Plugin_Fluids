//! A dam break in a channel against the exact solution of the shallow-water
//! equations (Stoker on wet ground, Ritter on dry): the error falls as the
//! cells shrink, and the water stays exact.

mod common;
use common::*;
use fluids_sim::*;

const DAM: f64 = 50.0;
const G: f64 = 9.81;

/// The depth and speed behind the front, and the front's speed.
fn middle(high: f64, low: f64) -> (f64, f64, f64) {
    let fast = (G * high).sqrt();
    let miss = |h: f64| 2.0 * (fast - (G * h).sqrt()) - (h - low) * (G * (h + low) / (2.0 * h * low)).sqrt();
    let (mut a, mut b) = (low, high);
    for _ in 0..200 {
        let m = 0.5 * (a + b);
        if miss(m) > 0.0 { a = m } else { b = m }
    }
    let h = 0.5 * (a + b);
    let u = 2.0 * (fast - (G * h).sqrt());
    (h, u, u * h / (h - low))
}

fn exact(x: f64, t: f64, low: f64) -> f64 {
    let fast = G.sqrt();
    let ray = (x - DAM) / t;
    let fan = |ray: f64| (2.0 * fast - ray).powi(2) / (9.0 * G);
    if ray <= -fast {
        1.0
    } else if low == 0.0 {
        if ray < 2.0 * fast { fan(ray) } else { 0.0 }
    } else {
        let (h, u, front) = middle(1.0, low);
        if ray <= u - (G * h).sqrt() {
            fan(ray)
        } else if ray < front {
            h
        } else {
            low
        }
    }
}

/// Four seconds after a 1 m dam at 50 m breaks: the area between the found
/// and the exact surface, in square metres.
fn error(cell: CellSize, low: f64) -> f64 {
    let size = cell.metres();
    let channel = Ground(move |x: f64, y: f64| {
        if (0.0..100.0).contains(&x) && (0.0..4.0).contains(&y) {
            open(0.0)
        } else {
            vec![]
        }
    });
    let smooth = Fluid {
        name: "ideal".into(),
        density: 1000.0,
        viscosity: 0.0,
        chezy: 1.0e6,
        is_gas: false,
        warmth: 0.0,
        dries: 1.0,
        burns: None,
    };
    let settings = Settings {
        cell,
        steps_per_second: (60.0 / size) as u32,
        settle: 0.0,
        soak: 0.0,
        wake: 0.0,
        still: 0.0,
        ..Settings::default()
    };
    let mut world = World::new(settings, Fluids::new(vec![smooth]));
    // One tile a body would leave the dam at a tile's edge, where it opens by
    // itself: the two bodies share the squares at the dam.
    world.add_body(pool(WATER, [0.0, 0.0], [DAM, 4.0], 1.0), &channel);
    if low > 0.0 {
        world.add_body(pool(WATER, [DAM, 0.0], [100.0, 4.0], low), &channel);
    }
    for _ in 0..(4.0 * 60.0 / size) as u32 {
        world.step(&channel);
    }
    assert_exact(&world);
    let columns = (100.0 / size) as usize;
    (0..columns)
        .map(|i| {
            let x = (i as f64 + 0.5) * size;
            let mean: f64 = (0..32)
                .map(|q| exact((i as f64 + (f64::from(q) + 0.5) / 32.0) * size, 4.0, low))
                .sum::<f64>()
                / 32.0;
            let depth = world.sample([x, 2.0, 0.0]).map_or(0.0, |sample| sample.depth);
            (depth - mean).abs() * size
        })
        .sum()
}

#[test]
fn a_dam_break_nears_the_exact_solution_as_cells_shrink() {
    // The bounds are the errors of the solver this one replaced, which found
    // them with exact integer motion.
    for (low, bounds) in [(0.1, [0.59, 0.41, 0.25]), (0.0, [0.75, 0.52, 0.34])] {
        let errors = [CellSize::One, CellSize::Half, CellSize::Quarter].map(|cell| error(cell, low));
        println!("over {low} m of water: {errors:.4?} m^2");
        for (error, bound) in errors.iter().zip(bounds) {
            assert!(*error <= bound, "{errors:?} against {bounds:?} over {low} m");
        }
    }
}
