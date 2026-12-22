//! Fluid at rest: it costs nothing, does not drift, and settles again after
//! it was disturbed.

mod common;
use common::*;
use fluids_sim::*;

/// A bowl of rough ground: 1.5 m of noise in a 5 m deep basin, 60 m across.
fn bowl(x: f64, y: f64) -> f64 {
    let r = ((x - 40.0).powi(2) + (y - 40.0).powi(2)).sqrt();
    (r / 30.0).powi(4) * 5.0 - 4.0 + 1.5 * noise(x, y)
}

#[test]
fn an_undisturbed_pond_has_no_tiles() {
    let ground = HeightField(bowl);
    let mut world = world(Settings::default());
    let pond = world.add_body(pool(WATER, [0.0, 0.0], [80.0, 80.0], -1.0), &ground);
    for _ in 0..100 {
        world.step(&ground);
    }
    assert_eq!(world.stats().tiles, 0);
    assert!(world.stats().squares_at_rest > 10);
    assert_eq!(world.level(pond), Some(-1.0));
    let sample = world.sample([40.0, 40.0, -1.5]).expect("the middle is wet");
    assert_eq!((sample.fluid, sample.surface), (WATER, -1.0));
    assert!(world.sample([1.0, 1.0, 0.0]).is_none(), "the rim is dry");
    assert_exact(&world);
}

#[test]
fn a_lake_at_rest_stays_as_it_is_while_it_is_stepped() {
    let ground = HeightField(bowl);
    let mut world = world(Settings {
        sleep_after: 1.0e6,
        wake: 0.0,
        soak: 0.0,
        ..Settings::default()
    });
    // A second body over the same squares, so that most of it is in tiles.
    world.add_body(pool(WATER, [0.0, 0.0], [80.0, 80.0], -1.5), &ground);
    world.add_body(pool(WATER, [0.0, 0.0], [80.0, 80.0], -1.0), &ground);
    assert!(world.stats().awake > 10, "{:?}", world.stats());
    let read = |world: &World| -> Vec<_> { world.tiles().flat_map(TileView::wet_columns).collect() };
    let before = read(&world);
    for _ in 0..3000 {
        world.step(&ground);
    }
    assert!(before == read(&world), "a column moved");
    assert_exact(&world);
}

#[test]
fn a_splash_settles_and_the_pond_takes_its_tiles_back() {
    // Smooth ground: on rough ground the wave leaves puddles above the pond's
    // level on its bank, and tiles that hold some stay, asleep.
    let ground = HeightField(|x: f64, y: f64| bowl(x, y) - 1.5 * noise(x, y));
    let mut world = world(Settings::default());
    let pond = world.add_body(pool(WATER, [0.0, 0.0], [80.0, 80.0], -1.0), &ground);
    let squares = world.stats().squares_at_rest;
    let moved = world
        .transfer(
            End::Outside(WATER),
            place(40.0, 40.0, 0.0, 2.0),
            Amount::from_m3(8.0),
            &ground,
        )
        .total();
    assert!((moved.m3() - 8.0).abs() < 0.01);
    assert!(world.stats().awake > 0, "8 m^3 on 12 m^2 moves");
    let steps = settle(&mut world, &ground, 20_000);
    println!(
        "asleep after {steps} steps: {:?}, level {:?}",
        world.stats(),
        world.level(pond)
    );
    let level = world.level(pond).expect("the pond is still there");
    assert!(level > -1.0 && level < -0.98, "{level}");
    assert!(
        world.stats().tiles == 0 && world.stats().squares_at_rest >= squares,
        "{:?} of {squares}",
        world.stats()
    );
    assert_exact(&world);
}

#[test]
fn water_on_rough_hills_soaks_in_and_everything_sleeps() {
    let hills = HeightField(|x: f64, y: f64| 3.0 * (x / 22.0).sin() * (y / 17.0).cos() + 0.1 * noise(x, y));
    let mut world = world(Settings::default());
    for (x, y) in [(10.0, 30.0), (50.0, 12.0), (34.0, 60.0)] {
        world.transfer(
            End::Outside(WATER),
            place(x, y, 9.0, 4.0),
            Amount::from_m3(40.0),
            &hills,
        );
    }
    let steps = settle(&mut world, &hills, 20_000);
    println!(
        "asleep after {steps} steps: {:?}, soaked {}",
        world.stats(),
        world.ledger().soaked.total()
    );
    assert_exact(&world);
}
