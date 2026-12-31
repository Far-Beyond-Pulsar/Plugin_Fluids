//! Water that meets what stands in its way, against reference cases of the
//! shallow-water equations: a wave thrown back by a wall, and a sill that a
//! lake runs over. And a pillar, which it goes round on both sides alike.

mod common;
use common::*;
use fluids_sim::*;

const G: f64 = 9.81;

/// Water with no friction, on ground that takes none of it.
fn ideal(cell: CellSize) -> World {
    let smooth = Fluid {
        chezy: 1.0e6,
        viscosity: 0.0,
        ..Fluid::water()
    };
    let settings = Settings {
        cell,
        steps_per_second: (60.0 / cell.metres()) as u32,
        settle: 0.0,
        soak: 0.0,
        wake: 0.0,
        still: 0.0,
        ..Settings::default()
    };
    World::new(settings, Fluids::new(vec![smooth]))
}

fn run(world: &mut World, terrain: &dyn Terrain, seconds: f64) {
    for _ in 0..(seconds * f64::from(world.settings().steps_per_second)) as u32 {
        world.step(terrain);
    }
    assert_exact(world);
}

/// Halves the way to where `miss` is zero between `a`, where it is over that,
/// and `b`.
fn root(mut a: f64, mut b: f64, miss: impl Fn(f64) -> f64) -> f64 {
    for _ in 0..200 {
        let middle = 0.5 * (a + b);
        if miss(middle) > 0.0 { a = middle } else { b = middle }
    }
    0.5 * (a + b)
}

/// How fast water changes its speed over a bore from depth `low` to `high`.
fn jump(low: f64, high: f64) -> f64 {
    (high - low) * (G * (high + low) / (2.0 * high * low)).sqrt()
}

/// A dam breaks, and its wave hits a wall that stands across the channel: the
/// water there stands still again, as deep as the bore that runs back leaves it.
#[test]
fn a_wall_throws_a_wave_back_as_deep_as_the_exact_solution() {
    const DAM: f64 = 70.0;
    const WALL: f64 = 100.0;
    const LOW: f64 = 0.3;
    // Behind the front of the dam break (Stoker).
    let speed = |depth: f64| 2.0 * (G.sqrt() - (G * depth).sqrt());
    let depth = root(LOW, 1.0, |depth| speed(depth) - jump(LOW, depth));
    let front = speed(depth) * depth / (depth - LOW);
    // Behind the bore that comes back, where nothing moves.
    let thrown = root(depth, 4.0, |thrown| speed(depth) - jump(depth, thrown));
    let back = depth * speed(depth) / (thrown - depth);

    let channel = Ground(|x: f64, y: f64| {
        let inside = (0.0..WALL).contains(&x) && (0.0..4.0).contains(&y);
        if inside { open(0.0) } else { vec![] }
    });
    let mut world = ideal(CellSize::Half);
    world.add_body(pool(WATER, [0.0, 0.0], [DAM, 4.0], 1.0), &channel);
    world.add_body(pool(WATER, [DAM, 0.0], [WALL, 4.0], LOW), &channel);
    let since = 5.0;
    run(&mut world, &channel, (WALL - DAM) / front + since);

    let at = |x: f64| world.sample([x, 2.0, 0.0]).unwrap();
    let bore = WALL - back * since;
    println!("depth {depth:.3}, thrown back {thrown:.3}, the bore at {bore:.1} m");
    // It ripples about its depth behind the bore, as real ones do.
    let columns = ((WALL - bore - 2.0) * 2.0) as usize;
    let still: Vec<_> = (0..columns).map(|i| at(WALL - 0.25 - i as f64 * 0.5)).collect();
    let mean = still.iter().map(|found| found.depth).sum::<f64>() / columns as f64;
    println!("  behind it {mean:.3} m deep");
    assert!((mean / thrown - 1.0).abs() < 0.02, "{mean:.3}, not {thrown:.3}");
    for found in still {
        assert!(
            (found.depth / thrown - 1.0).abs() < 0.1 && found.velocity[0].abs() < 0.2,
            "{found:?}"
        );
    }
    let found = at(bore - 4.0);
    println!(
        "  before the bore: {:.3} m deep, {:.3} m/s",
        found.depth, found.velocity[0]
    );
    assert!(
        (found.depth / depth - 1.0).abs() < 0.03,
        "{:.3}, not {depth:.3}",
        found.depth
    );
    assert!((f64::from(found.velocity[0]) / speed(depth) - 1.0).abs() < 0.05);
}

/// A stream fills a basin until it runs over a broad sill as fast as it comes.
/// On the sill it then has the least head such a stream can have, that of a
/// broad-crested weir.
#[test]
fn a_stream_runs_over_a_sill_as_over_a_weir() {
    const WIDE: f64 = 8.0;
    // A basin 4 m deep, the sill from 40 m to 60 m, and a pit.
    let ground = Ground(|x: f64, y: f64| match () {
        () if !(0.0..100.0).contains(&x) || !(0.0..WIDE).contains(&y) => vec![],
        () if x < 40.0 => open(-4.0),
        () if x < 60.0 => open(0.0),
        () => open(-40.0),
    });
    for flow in [0.3, 1.0] {
        let mut world = ideal(CellSize::Half);
        world.add_body(pool(WATER, [0.0, 0.0], [40.0, WIDE], 0.0), &ground);
        world.add_port(End::Outside(WATER), place(10.0, 4.0, 0.0, 4.0), flow * WIDE);
        run(&mut world, &ground, 200.0);
        // The mean over ten seconds: the basin still sways a little.
        let mut mean = [0.0; 3];
        for _ in 0..100 {
            run(&mut world, &ground, 0.1);
            for (mean, x) in mean.iter_mut().zip([25.0, 45.0, 55.0]) {
                let found = world.sample([x, 4.0, 0.0]).unwrap();
                *mean += (found.surface + f64::from(found.velocity[0]).powi(2) / (2.0 * G)) / 100.0;
            }
        }
        let weir = 1.5 * (flow * flow / G).cbrt();
        let [basin, sill @ ..] = mean;
        println!("{flow} m^2/s: {weir:.3} m of head over a weir, {sill:.3?} on the sill, {basin:.3} before it");
        for sill in sill {
            assert!((sill / weir - 1.0).abs() < 0.03, "{sill:.3} m, over a weir {weir:.3}");
        }
        // Columns side by side know no edge that water has to get round, so
        // before a sheer step it stands up to a fifth lower.
        assert!(
            (0.8..1.03).contains(&(basin / weir)),
            "{basin:.3} m, before a weir {weir:.3}"
        );
    }
}

/// A flood meets a square pillar: it stands higher before it than behind it,
/// goes round both sides alike, and none of it gets in.
#[test]
fn a_flood_goes_round_a_pillar_on_both_sides_alike() {
    const WIDE: f64 = 24.0;
    let pillar = |x: f64, y: f64| (40.0..44.0).contains(&x) && (10.0..14.0).contains(&y);
    let ground = Ground(move |x: f64, y: f64| {
        let inside = (0.0..100.0).contains(&x) && (0.0..WIDE).contains(&y);
        if inside && !pillar(x, y) { open(0.0) } else { vec![] }
    });
    let mut world = ideal(CellSize::Half);
    world.add_body(pool(WATER, [0.0, 0.0], [30.0, WIDE], 2.0), &ground);
    world.add_body(pool(WATER, [30.0, 0.0], [100.0, WIDE], 0.3), &ground);
    run(&mut world, &ground, 5.0);
    let at = |x: f64, y: f64| world.sample([x, y, 0.0]);
    assert!(at(42.0, 12.0).is_none(), "water in the pillar");
    let [before, behind] = [at(39.0, 11.75), at(45.0, 11.75)].map(|sample| sample.unwrap().depth);
    println!("{before:.3} m before it and {behind:.3} m behind it");
    assert!(before > behind + 0.2, "{before} before it and {behind} behind it");
    let mut sideways = 0.0_f32;
    for i in 0..200 {
        for j in 0..24 {
            let (x, y) = (f64::from(i) * 0.5 + 0.25, f64::from(j) * 0.5 + 0.25);
            let (Some(left), Some(right)) = (at(x, y), at(x, WIDE - y)) else {
                assert!(pillar(x, y), "dry at {x}, {y}");
                continue;
            };
            let [a, b] = [left.velocity, right.velocity];
            let off = (left.depth - right.depth).abs();
            assert!(off < 1.0e-3, "{off} m apart at {x}, {y}");
            assert!(
                (a[0] - b[0]).abs() < 0.01 && (a[1] + b[1]).abs() < 0.01,
                "{a:?} and {b:?} at {x}, {y}"
            );
            sideways = sideways.max(a[1].abs());
        }
    }
    assert!(sideways > 0.5, "it goes round it: {sideways} m/s");
}
