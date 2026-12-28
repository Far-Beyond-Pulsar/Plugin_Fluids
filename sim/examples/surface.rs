//! What it costs to make the triangles of water in motion.
//!
//! cargo run --release --example surface

use std::time::Instant;

use fluids_sim::*;

fn main() {
    let ground = HeightField(|x: f64, y: f64| ((x * 0.31).sin() + (y * 0.27).cos()) * 0.3);
    let mut world = World::new(Settings::default(), Fluids::new(vec![Fluid::water()]));
    world.add_body(
        BodySpec {
            fluid: FluidId(0),
            area: Area::Flat {
                min: [0.0; 2],
                max: [80.0, 160.0],
            },
            bottom: -100.0,
            level: 3.0,
            supply: Supply::Own,
        },
        &ground,
    );
    let (mut columns, mut triangles, mut seconds) = (0, 0, 0.0);
    const STEPS: u32 = 100;
    for _ in 0..STEPS {
        world.step(&ground);
        columns += world.tiles().map(|tile| tile.wet_columns().count()).sum::<usize>();
        let start = Instant::now();
        for key in world.squares_in_use() {
            for patch in world.patches(key, &Frame::over([0.0; 3]), Style::Smooth) {
                triangles += patch.triangles.len();
            }
        }
        seconds += start.elapsed().as_secs_f64();
    }
    println!(
        "{} columns: {:.2} ms a step for {} triangles, {:.1} ns a column",
        columns as u32 / STEPS,
        seconds * 1000.0 / f64::from(STEPS),
        triangles as u32 / STEPS,
        seconds * 1.0e9 / columns as f64
    );
}
