//! Energy: with no drag, no settling and no ground, waves in a closed basin
//! never gain energy beyond what the staggered scheme's half step of offset
//! between depth and velocity shows, and they do lose some.

mod common;
use common::*;
use fluids_sim::*;

/// Standing waves over 64 m of water 1 m deep. Returns the largest and the
/// last energy over the first, both averaged over a period.
fn run(amplitude: f64, steps: usize) -> (f64, f64) {
    let basin = Ground(|x: f64, y: f64| {
        if (0.0..64.0).contains(&x) && (0.0..4.0).contains(&y) {
            open(0.0)
        } else {
            vec![]
        }
    });
    let ideal = Fluid {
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
        settle: 0.0,
        soak: 0.0,
        sleep_after: 1.0e6,
        wake: 0.0,
        still: 0.0,
        ..Settings::default()
    };
    let mut world = World::new(settings, Fluids::new(vec![ideal]));
    for column in 0..128 {
        let x = (f64::from(column) + 0.5) * 0.5;
        let level = 1.0 + amplitude * (x / 64.0 * std::f64::consts::PI).cos();
        world.transfer(
            End::Outside(WATER),
            place(x, 2.0, 0.0, 0.0),
            Amount::from_m3(level * 2.0),
            &basin,
        );
    }
    // Poured in the middle row: let it spread across before measuring.
    for _ in 0..1200 {
        world.step(&basin);
    }
    let energy = |world: &World| -> f64 {
        (0..128)
            .filter_map(|column| world.sample([(f64::from(column) + 0.5) * 0.5, 2.0, 0.5]))
            .map(|s| {
                let speed = f64::from(s.velocity[0]).hypot(f64::from(s.velocity[1]));
                0.5 * s.depth * speed * speed + 0.5 * 9.81 * (s.surface - 1.0).powi(2)
            })
            .sum()
    };
    let period = 1200;
    let mut mean = Vec::new();
    for _ in 0..steps / period {
        let mut sum = 0.0;
        for _ in 0..period {
            world.step(&basin);
            sum += energy(&world);
        }
        mean.push(sum);
    }
    assert_exact(&world);
    let most = mean.iter().copied().fold(0.0, f64::max) / mean[0];
    (most, mean[mean.len() - 1] / mean[0])
}

#[test]
fn waves_gain_no_energy() {
    for amplitude in [0.01, 0.05, 0.25] {
        let (most, last) = run(amplitude, 40_000);
        println!("{amplitude} m: at most {most:.3}, at the end {last:.3} of the energy at the start");
        assert!(most < 1.02, "{most}");
        assert!(last < 1.0, "{last}");
    }
}
