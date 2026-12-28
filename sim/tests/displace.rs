//! Solids in the fluid take its place: it stands higher by their volume, and
//! comes back when they leave.

mod common;
use common::*;
use fluids_sim::*;

/// A tank of 16 m by 16 m with a floor at zero.
fn tank(x: f64, y: f64) -> Vec<(f64, f64)> {
    let inside = |v: f64| (0.0..16.0).contains(&v);
    if inside(x) && inside(y) { open(0.0) } else { Vec::new() }
}

/// A box of `size` metres over the columns whose centres it covers.
fn crate_at(world: &World, [x, y]: [f64; 2], size: [f64; 2], bottom: f64, top: f64) -> Hull {
    let cell = world.settings().cell.metres();
    let index = |metres: f64| (metres / cell).round() as i32;
    let columns = (index(y)..index(y + size[1]))
        .flat_map(|j| (index(x)..index(x + size[0])).map(move |i| [i, j]))
        .map(|cell| HullColumn {
            cell: cell.into(),
            bottom,
            top,
            share: 1.0,
        })
        .collect();
    Hull { columns }
}

/// Steps with the same solids in the fluid until all of it sleeps.
fn settle_with(world: &mut World, terrain: &dyn Terrain, hulls: &[Hull]) {
    for step in 0..12_000 {
        world.displace(hulls, terrain);
        if world.stats().awake == 0 {
            return;
        }
        world.step(terrain);
        if step % 64 == 0 {
            assert_exact(world);
        }
    }
    panic!("still {:?}", world.stats());
}

#[test]
fn the_level_rises_by_what_a_solid_displaces_and_falls_back() {
    let ground = Ground(tank);
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [0.0, 0.0], [16.0, 16.0], 2.0), &ground);
    let before = world.in_tiles();
    // 4 m by 8 m, its bottom a metre under the old level, and its top dry.
    let hull = crate_at(&world, [4.0, 4.0], [4.0, 8.0], 1.0, 5.0);
    settle_with(&mut world, &ground, std::slice::from_ref(&hull));
    // 512 m^3 stand over 256 m^2, less the 32 m^2 above the bottom:
    // 256 level - 32 (level - 1) = 512.
    let level = (512.0 - 32.0) / (256.0 - 32.0);
    for (x, y) in [(1.0, 1.0), (15.0, 15.0), (6.0, 8.0), (12.0, 3.0)] {
        let found = surface(&world, x, y, 1.0);
        assert!((found - level).abs() < 0.006, "{found} at {x}, {y}, not {level}");
    }
    assert_exact(&world);

    settle_with(&mut world, &ground, &[]);
    let found = surface(&world, 6.0, 8.0, 1.0);
    assert!((found - 2.0).abs() < 0.004, "{found} without it");
    assert_eq!(world.in_tiles(), before, "the pond took its tiles back");
    assert_exact(&world);
}

#[test]
fn a_sunken_solid_displaces_its_own_height() {
    let ground = Ground(tank);
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [0.0, 0.0], [16.0, 16.0], 2.0), &ground);
    let hull = crate_at(&world, [4.0, 4.0], [8.0, 8.0], 0.0, 1.0);
    settle_with(&mut world, &ground, std::slice::from_ref(&hull));
    let level = 2.0 + 64.0 / 256.0;
    let found = surface(&world, 8.0, 8.0, 1.5);
    assert!((found - level).abs() < 0.006, "{found}, not {level}");
}

#[test]
fn a_solid_that_moves_pushes_a_wave_ahead_and_leaves_a_trough() {
    let inside = |x: f64, y: f64| (0.0..96.0).contains(&x) && (0.0..48.0).contains(&y);
    let ground = Ground(|x, y| if inside(x, y) { open(0.0) } else { Vec::new() });
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [0.0, 0.0], [96.0, 48.0], 2.0), &ground);
    let mut x = 20.0;
    for _ in 0..240 {
        x += 3.0 / 30.0;
        let hull = crate_at(&world, [x, 22.0], [6.0, 3.0], 1.4, 4.0);
        world.displace(&[hull], &ground);
        world.step(&ground);
    }
    let ahead = surface(&world, x + 7.0, 23.5, 1.0);
    let behind = surface(&world, x - 1.0, 23.5, 1.0);
    assert!(ahead > 2.03 && behind < 1.97, "{ahead} ahead, {behind} behind");
    assert_exact(&world);
}

/// The water a boat 3 m long and half a metre deep goes through at `speed`,
/// m/s, for 24 m: how white it is at most in its track, and far from it.
fn whitened_at(speed: f64) -> [f32; 2] {
    let ground = Ground(|x, y| {
        let inside = (0.0..48.0).contains(&x) && (0.0..32.0).contains(&y);
        if inside { open(0.0) } else { Vec::new() }
    });
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [0.0, 0.0], [48.0, 32.0], 2.0), &ground);
    let cell = world.settings().cell.metres();
    let mut stern = 8.0;
    while stern < 32.0 {
        let covered = |i: i32| {
            let [from, to] = [i, i + 1].map(|i| f64::from(i) * cell);
            (to.min(stern + 3.0) - from.max(stern)).max(0.0) / cell
        };
        let columns = (0..(48.0 / cell) as i32)
            .filter(|&i| covered(i) > 0.0)
            .flat_map(|i| [31, 32].map(|j| ([i, j], covered(i))))
            .map(|(cell, share)| HullColumn {
                cell: cell.into(),
                bottom: 1.5,
                top: 4.0,
                share: share as f32,
            })
            .collect();
        world.displace(&[Hull { columns }], &ground);
        world.step(&ground);
        stern += speed / 30.0;
    }
    assert_exact(&world);
    let frame = Frame::over([0.0; 3]);
    let patches = |key| world.patches(key, &frame, Style::Smooth);
    let vertices: Vec<Vertex> = world
        .squares_in_use()
        .flat_map(patches)
        .flat_map(|patch| patch.vertices)
        .collect();
    let within = |rows: std::ops::Range<f64>| {
        let there = vertices.iter().filter(|vertex| {
            let [x, y] = [0, 1].map(|axis| f64::from(vertex.at[axis]));
            (24.0..32.0).contains(&x) && rows.contains(&y)
        });
        there.map(|vertex| vertex.foam).fold(0.0, f32::max)
    };
    [within(14.0..18.0), within(26.0..32.0)]
}

#[test]
fn a_fast_boat_leaves_white_water_and_a_slow_one_does_not() {
    let [[fast, beside], [slow, _]] = [12.0, 0.5].map(whitened_at);
    println!("{fast} at 12 m/s, {beside} beside it, {slow} at half a metre a second");
    assert!(fast > 0.5 && beside < 0.05, "{fast}, {beside} beside it");
    assert!(slow < 0.15, "{slow}");
}

#[test]
fn a_solid_at_rest_lets_the_fluid_sleep_and_dry_ones_cost_nothing() {
    let ground = Ground(tank);
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [0.0, 0.0], [16.0, 16.0], 2.0), &ground);
    let above = crate_at(&world, [4.0, 4.0], [4.0, 4.0], 2.5, 4.0);
    let beside = crate_at(&world, [100.0, 4.0], [4.0, 4.0], 0.0, 4.0);
    world.displace(&[above, beside], &ground);
    assert_eq!(world.stats().tiles, 0, "nothing is in the fluid");

    let bobs = |lift: f64| crate_at(&world_of(), [4.0, 4.0], [4.0, 4.0], 1.0 + lift, 4.0);
    settle_with(&mut world, &ground, &[bobs(0.0)]);
    world.displace(&[bobs(0.001)], &ground);
    assert_eq!(world.stats().awake, 0, "a millimetre wakes nothing");
    world.displace(&[bobs(0.1)], &ground);
    assert!(world.stats().awake > 0, "ten centimetres do");
}

/// The columns under a solid look ahead at how they fill, and in deep water a
/// step carries only part of that.
#[test]
fn a_solid_at_rest_leaves_deep_water_calm() {
    for deep in [2.0, 4.0, 5.7, 6.0, 10.0, 60.0] {
        let inside = |v: f64| (-32.0..32.0).contains(&v);
        let ground = HeightField(move |x, y| if inside(x) && inside(y) { -deep } else { 2.0 });
        let mut world = world(Settings::default());
        world.add_body(pool(WATER, [-32.0, -32.0], [32.0, 32.0], 0.0), &ground);
        let hull = [crate_at(&world, [-3.0, -1.5], [6.0, 2.5], -0.6, 1.0)];
        let (mut most, mut late) = (0.0_f64, 0.0_f64);
        for step in 0..600 {
            world.displace(&hull, &ground);
            world.step(&ground);
            for x in -40..40 {
                let off = surface(&world, f64::from(x) / 4.0, 0.25, -1.0).abs();
                most = most.max(off);
                if step >= 500 {
                    late = late.max(off);
                }
            }
        }
        println!("{deep} m deep: {most} m at most, {late} m at the end");
        // It came down all at once: waves as high as it is deep, and where two
        // of them meet twice that.
        assert!(most <= 1.2, "{most} m of waves in {deep} m");
        assert!(late < 0.02, "{late} m of waves are left in {deep} m");
        assert_exact(&world);
    }
}

fn world_of() -> World {
    world(Settings::default())
}

#[test]
fn a_solid_that_fills_a_shaft_or_stands_in_a_drained_pond_holds_no_level_up() {
    let ground = Ground(tank);
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [0.0, 0.0], [16.0, 16.0], 1.0), &ground);
    let hull = crate_at(&world, [4.0, 4.0], [4.0, 4.0], 0.0, 4.0);
    let sink = world.add_container(Amount::from_m3(1000.0));
    for _ in 0..600 {
        world.displace(std::slice::from_ref(&hull), &ground);
        world.transfer(
            place(12.0, 12.0, 0.5, 3.0),
            End::Container(sink),
            Amount::from_m3(2.0),
            &ground,
        );
        world.step(&ground);
    }
    settle_with(&mut world, &ground, &[hull]);
    // It stands in what is left as deep as that is beside it, and no higher.
    let (under, beside) = (surface(&world, 6.0, 6.0, 0.5), surface(&world, 12.0, 6.0, 0.5));
    assert!(
        beside < 0.2 && (under - beside).abs() < 0.006,
        "{under} at it, {beside} beside it"
    );
    assert_exact(&world);

    let whole = crate_at(&world, [0.0, 0.0], [16.0, 16.0], 0.0, 4.0);
    world.transfer(
        End::Outside(WATER),
        place(8.0, 8.0, 0.5, 2.0),
        Amount::from_m3(50.0),
        &ground,
    );
    settle_with(&mut world, &ground, &[whole]);
    assert_exact(&world);
}

/// The energy of the motion in the tank of [`tank`] over a level, in kJ.
fn stirred(world: &World, level: f64) -> f64 {
    let cell = world.settings().cell.metres();
    let columns = (16.0 / cell) as i32;
    let middle = |i: i32| (f64::from(i) + 0.5) * cell;
    let one = |x: i32, y: i32| {
        let Some(sample) = world.sample([middle(x), middle(y), 1.0]) else {
            return 0.0;
        };
        let speed = sample.velocity.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>();
        0.5 * (9.81 * (sample.surface - level).powi(2) + sample.depth * speed) * cell * cell
    };
    (0..columns)
        .flat_map(|y| (0..columns).map(move |x| (x, y)))
        .map(|(x, y)| one(x, y))
        .sum()
}

/// A crate that weighs half its volume in water, let go too high, bobs on the
/// waves it makes. Nothing slows the crate itself, so only the water can take
/// its energy. The game's bodies hear of the water a step or two late.
#[test]
fn a_bobbing_crate_and_its_waves_come_to_rest() {
    let ground = Ground(tank);
    for late in [0, 2] {
        let mut world = world(Settings::default());
        world.add_body(pool(WATER, [0.0, 0.0], [16.0, 16.0], 1.5), &ground);
        let level = 1.5 + 0.5 / 256.0;
        let (mut bottom, mut speed) = (1.4, 0.0);
        let mut was = vec![bottom; late + 1];
        // By second.
        let mut energy = Vec::new();
        for _ in 0..24 {
            let mut sum = 0.0;
            for _ in 0..30 {
                was.push(bottom);
                let seen = was[was.len() - 1 - late];
                world.displace(&[crate_at(&world, [7.5, 7.5], [1.0, 1.0], seen, seen + 1.0)], &ground);
                world.step(&ground);
                for _ in 0..2 {
                    let deep = (surface(&world, 7.75, 7.75, 1.0) - bottom).clamp(0.0, 1.0);
                    speed += 9.81 * (deep / 0.5 - 1.0) / 60.0;
                    bottom += speed / 60.0;
                }
                sum += stirred(&world, level) / 30.0;
            }
            energy.push(sum);
        }
        let most = energy.iter().copied().fold(0.0, f64::max);
        println!("{late} late: {energy:.2?}, bottom at {bottom:.3}");
        // It fell 0.4 m with half a tonne: 2 kJ, and no wave has more.
        assert!(most < 2.0, "{most} kJ of waves, {late} steps late");
        let left = energy[energy.len() - 4..].iter().sum::<f64>() / 4.0;
        assert!(left < 0.02 * most, "{left} of {most} kJ left, {late} steps late");
        assert!((bottom - (level - 0.5)).abs() < 0.03, "{bottom}, {late} steps late");
        assert_exact(&world);
    }
}
