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
            cell,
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
    assert!(world.sample([6.0, 6.0, 0.5]).is_none_or(|sample| sample.surface < 0.02));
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
