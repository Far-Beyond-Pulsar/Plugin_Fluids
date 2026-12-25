//! Column-steps a second on one core.
//!
//! `cargo run --release --example throughput`. Grids of 512 x 512 columns of
//! 0.25 m, stepped with sleeping off: a dam break over a rough bed; still
//! water; the same with every third 8 m square over a flooded cave; and the
//! dam break with two fluids in every column. Then what it takes to read the
//! fluid at a point, as what floats does for each of its cells, and to copy all
//! of it for a saved game and write that down, and to take it in where another
//! machine says so.

use std::time::Instant;

use fluids_sim::*;

const SIDE: f64 = 128.0;

fn noise(x: f64, y: f64) -> f64 {
    let (i, j) = ((x * 4.0).floor() as i64, (y * 4.0).floor() as i64);
    0.1 * ((i * 7919 + j * 104_729).rem_euclid(1000)) as f64 / 1000.0
}

struct Ground {
    caves: bool,
}

impl Terrain for Ground {
    fn columns(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool {
        for_each_centre(area, cell, |x, y| {
            if !(0.0..SIDE).contains(&x) || !(0.0..SIDE).contains(&y) {
                return out.push([]);
            }
            let bed = depth(noise(x, y));
            let square = (x / 8.0).floor() as i32 + (y / 8.0).floor() as i32;
            if self.caves && square % 3 == 0 {
                out.push([
                    Span {
                        floor: bed,
                        ceiling: bed + depth(0.2),
                    },
                    Span::open(bed + depth(0.25)),
                ]);
            } else {
                out.push([Span::open(bed)]);
            }
        });
        true
    }
}

fn measure(name: &str, high: f64, caves: bool, mixed: bool) {
    let ground = Ground { caves };
    let water = Fluid::water();
    let oil = Fluid {
        name: "oil".into(),
        ..water.clone()
    };
    let settings = Settings {
        cell: CellSize::Quarter,
        steps_per_second: 60,
        sleep_after: 1.0e9,
        wake: 0.0,
        disturb: 0.0,
        soak: 0.0,
        ..Settings::default()
    };
    let mut world = World::new(settings, Fluids::new(vec![water, oil]));
    let body = |fluid: u16, max: f64, level: f64| BodySpec {
        fluid: FluidId(fluid),
        area: Area::Flat {
            min: [0.0; 2],
            max: [max, SIDE],
        },
        bottom: -1.0,
        level,
        supply: Supply::Own,
    };
    world.add_body(body(0, SIDE, 0.3), &ground);
    world.add_body(body(u16::from(mixed), SIDE, 0.4), &ground);
    world.add_body(body(0, SIDE / 2.0, high), &ground);
    for _ in 0..60 {
        world.step(&ground);
    }
    let columns = world.tiles().flat_map(TileView::wet_columns).count();
    // The best of several runs: other work on the machine only adds time.
    let steps = 30;
    let seconds = (0..8)
        .map(|_| {
            let start = Instant::now();
            for _ in 0..steps {
                world.step(&ground);
            }
            start.elapsed().as_secs_f64()
        })
        .fold(f64::INFINITY, f64::min);
    assert!(world.balance().is_empty(), "the amounts are exact");
    // Points all over it, as what floats asks for them.
    let points: Vec<_> = (0..100_000u32)
        .map(|i| [7919, 104_729].map(|prime| f64::from(i.wrapping_mul(prime) % 4096) / 4096.0 * SIDE))
        .map(|[x, y]| [x, y, 0.2])
        .collect();
    let start = Instant::now();
    let wet = points.iter().filter(|&&point| world.sample(point).is_some()).count();
    let read = start.elapsed().as_nanos() as f64 / points.len() as f64;
    let rate = (columns * steps) as f64 / seconds / 1.0e6;
    println!(
        "{name}: {rate:.1} M column-steps/s; 100,000 columns at 30 Hz take {:.1}% of a core; {read:.0} ns to read a point ({wet} wet) ({:?})",
        3.0 / rate * 100.0,
        world.stats()
    );
    let start = Instant::now();
    let saved = world.saved();
    let copied = start.elapsed();
    let mut bytes = Vec::new();
    for square in saved.squares.values() {
        square.write(&mut bytes);
    }
    let squares = saved.squares.len();
    println!(
        "    saved: a square in {:.1} us to copy, {:.1} us to write as {} bytes",
        copied.as_secs_f64() * 1.0e6 / squares as f64,
        (start.elapsed() - copied).as_secs_f64() * 1.0e6 / squares as f64,
        bytes.len() / squares
    );
    let start = Instant::now();
    let told = saved.squares.into_iter().map(|(key, square)| (key, Some(square)));
    world.put_squares(told, &ground);
    println!(
        "    told to a player: a square in {:.1} us to take in",
        start.elapsed().as_secs_f64() * 1.0e6 / squares as f64
    );
}

fn main() {
    measure("dam break", 1.0, false, false);
    measure("still", 0.4, false, false);
    measure("caves", 1.0, true, false);
    measure("two fluids", 1.0, false, true);
}
