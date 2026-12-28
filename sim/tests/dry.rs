//! Drying: open fluid goes into the air, as fast wherever it lies, and every
//! litre is accounted for.

mod common;
use common::*;
use fluids_sim::*;

/// Metres that dry up in a second here: half a metre in the time of a test.
const RATE: f64 = 0.001;

fn drying() -> Settings {
    Settings {
        dry: RATE,
        ..Settings::default()
    }
}

/// A square hole in level ground.
fn hole(x: f64, y: f64) -> f64 {
    let inside = |along: f64| (8.0..24.0).contains(&along);
    if inside(x) && inside(y) { -2.0 } else { 0.0 }
}

type Hole = HeightField<fn(f64, f64) -> f64>;

fn pond(settings: Settings, fluid: FluidId, level: f64) -> (World, Hole, BodyId) {
    let ground = HeightField(hole as fn(f64, f64) -> f64);
    let mut world = world(settings);
    let body = world.add_body(pool(fluid, [0.0, 0.0], [32.0, 32.0], level), &ground);
    (world, ground, body)
}

fn run(world: &mut World, ground: &Hole, seconds: usize) {
    for _ in 0..30 * seconds {
        world.step(ground);
    }
    assert_exact(world);
}

#[test]
fn a_pond_falls_as_fast_as_it_is_told_and_dries_up() {
    let (mut world, ground, body) = pond(drying(), WATER, -1.5);
    let start = world.body_contents(body).expect("made").total();
    run(&mut world, &ground, 100);
    let left = world.body_contents(body).expect("made").total();
    // A tenth of a metre of the half there was, within what goes at once.
    assert!((left.m3() / start.m3() - 0.8).abs() < 0.002, "{left} of {start}");
    assert_eq!(world.stats().tiles, 0, "drying disturbs nothing");
    assert_eq!(world.ledger().dried.total(), start - left);
    run(&mut world, &ground, 410);
    assert!(world.sample([16.0, 16.0, -1.9]).is_none());
    assert_eq!(world.ledger().dried.total(), start);
}

#[test]
fn oil_and_the_endless_do_not_dry_up() {
    let (mut world, ground, body) = pond(drying(), OIL, -1.5);
    let mut fluids = world.fluids().clone();
    let oil = Fluid {
        dries: 0.0,
        ..fluids.get(OIL).expect("there").clone()
    };
    fluids.set(OIL, oil);
    world.set_fluids(fluids);
    let start = world.body_contents(body).expect("made").total();
    run(&mut world, &ground, 60);
    assert_eq!(world.body_contents(body).expect("made").total(), start);

    let (mut world, ground, _) = pond(drying(), WATER, -1.5);
    let endless = BodySpec {
        supply: Supply::Endless,
        ..pool(WATER, [40.0, 0.0], [60.0, 32.0], 0.5)
    };
    let sea = world.add_body(endless, &ground);
    run(&mut world, &ground, 60);
    assert!((world.level(sea).expect("made") - 0.5).abs() < 1.0e-4);
}

#[test]
fn what_flows_dries_too_and_its_puddles_leave_nothing() {
    let settings = Settings { soak: 0.0, ..drying() };
    let ground = HeightField(hole as fn(f64, f64) -> f64);
    let mut world = world(settings);
    let poured = Amount::from_litres(4000.0);
    world.transfer(End::Outside(WATER), place(16.0, 16.0, -2.0, 1.0), poured, &ground);
    run(&mut world, &ground, 60);
    // 4 m3 over 256 m2 is 16 mm deep.
    assert_eq!(world.ledger().dried.total(), poured);
    run(&mut world, &ground, 5);
    let stats = world.stats();
    assert_eq!((stats.tiles, stats.squares_at_rest), (0, 0), "{stats:?}");
}
