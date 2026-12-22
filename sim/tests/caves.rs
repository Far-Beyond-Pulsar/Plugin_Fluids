//! Columns with several spans: caves, tunnels and bridges.

mod common;
use common::*;
use fluids_sim::*;

/// Two open basins 10 m square with floors at -4 m, and 10 m of rock between
/// them with a tunnel 1 m high through its foot.
fn siphon(x: f64, y: f64) -> Vec<(f64, f64)> {
    if !(0.0..10.0).contains(&y) || !(0.0..30.0).contains(&x) {
        vec![]
    } else if (10.0..20.0).contains(&x) {
        if (4.0..6.0).contains(&y) {
            vec![(-4.0, -3.0), (0.0, f64::INFINITY)]
        } else {
            open(0.0)
        }
    } else {
        open(-4.0)
    }
}

#[test]
fn two_basins_level_out_through_a_flooded_tunnel() {
    let ground = Ground(siphon);
    let mut world = world(Settings {
        soak: 0.0,
        ..Settings::default()
    });
    world.add_body(pool(WATER, [0.0, 0.0], [10.0, 10.0], -1.0), &ground);
    world.add_body(pool(WATER, [20.0, 0.0], [30.0, 10.0], -2.5), &ground);
    let steps = settle(&mut world, &ground, 40_000);
    let (a, b) = (surface(&world, 5.0, 5.0, -2.0), surface(&world, 25.0, 5.0, -2.0));
    println!("asleep after {steps} steps: {a} and {b}, {:?}", world.stats());
    assert!((a - b).abs() < 0.01, "{a} and {b}");
    // The tunnel's 20 m^2 took 1 m of water, and its head 4 mm of slot more.
    let expected = (100.0 * 3.0 + 100.0 * 1.5 - 20.0) / 200.0 - 4.0;
    assert!((a - expected).abs() < 0.05, "{a} for {expected}");
    assert!(world.sample([15.0, 5.0, 0.5]).is_none(), "the rock's top is dry");
    let tunnel = world.sample([15.0, 5.0, -3.5]).expect("the tunnel is full");
    assert_eq!((tunnel.floor, tunnel.surface), (-4.0, -3.0));
    assert_exact(&world);
}

#[test]
fn a_bridge_and_the_river_under_it_are_two_floors() {
    let ground = Ground(|x: f64, _: f64| {
        if (6.0..10.0).contains(&x) {
            vec![(-3.0, 0.0), (0.5, f64::INFINITY)]
        } else {
            open(-3.0)
        }
    });
    let mut world = world(Settings {
        soak: 0.0,
        ..Settings::default()
    });
    let on = place(8.0, 8.0, 0.6, 0.0);
    let under = place(8.0, 8.0, -2.9, 0.0);
    world.transfer(End::Outside(WATER), on, Amount::from_litres(50.0), &ground);
    let on_top = world.sample([8.0, 8.0, 0.6]).expect("on the bridge");
    assert_eq!(on_top.floor, 0.5);
    assert!(world.sample([8.0, 8.0, -2.9]).is_none(), "nothing under it yet");
    world.transfer(End::Outside(OIL), under, Amount::from_litres(50.0), &ground);
    assert_eq!(
        world.sample([8.0, 8.0, -2.9]).map(|s| (s.fluid, s.floor)),
        Some((OIL, -3.0))
    );
    for _ in 0..300 {
        world.step(&ground);
    }
    assert_exact(&world);
}

#[test]
fn a_winding_cave_fills_from_a_spring_at_its_mouth() {
    // A spiral ramp down inside a hill, so that a column has up to four floors.
    let ground = Ground(|x: f64, y: f64| {
        let (dx, dy) = (x - 20.0, y - 20.0);
        let r = dx.hypot(dy);
        let mut spans = Vec::new();
        if (4.0..8.0).contains(&r) {
            let turn = dy.atan2(dx) / std::f64::consts::TAU + 0.5;
            spans.extend((0..3).rev().map(|n| {
                let floor = -4.0 * (f64::from(n) + turn);
                (floor - 1.0, floor + 1.0)
            }));
        }
        let top: f64 = if r < 12.0 { 3.0 } else { 0.0 };
        spans.retain(|span| span.1 < top - 0.1);
        spans.push((top, f64::INFINITY));
        spans
    });
    let mut world = world(Settings::default());
    let spring = world.add_port(End::Outside(WATER), place(26.0, 20.5, -2.0, 1.0), 0.2);
    for step in 0..6_000 {
        world.step(&ground);
        if step % 500 == 0 {
            assert_exact(&world);
        }
    }
    world.remove_port(spring);
    println!("{:?}", world.stats());
    assert!(
        world.stats().sheets > world.stats().tiles,
        "the ramp needs more than one sheet"
    );
    let steps = settle(&mut world, &ground, 60_000);
    println!("asleep after {steps} steps");
    // It ran down the ramp: the lowest turn holds water.
    let lowest = world
        .tiles()
        .flat_map(TileView::wet_columns)
        .map(|c| c.floor)
        .min()
        .expect("wet");
    assert!(metres(lowest) < -11.0, "{}", metres(lowest));
    assert_exact(&world);
}
