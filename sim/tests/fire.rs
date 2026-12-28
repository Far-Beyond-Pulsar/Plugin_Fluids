//! Oil and gas on fire: how much burns, what comes of it, and what puts it
//! out.

mod common;

use common::*;
use fluids_sim::*;

fn run(world: &mut World, ground: &dyn Terrain, seconds: u32) {
    for _ in 0..seconds {
        for _ in 0..world.settings().steps_per_second {
            world.step(ground);
        }
        assert_exact(world);
    }
}

/// A basin of 4 x 4 metres and half a metre deep.
fn basin(x: f64, y: f64) -> f64 {
    let inside = |along: f64| (2.0..6.0).contains(&along);
    if inside(x) && inside(y) { 0.0 } else { 0.5 }
}

#[test]
fn oil_burns_down_and_becomes_smoke() {
    let ground = HeightField(basin);
    let mut world = world(Settings::default());
    // A centimetre of it.
    world.add_body(pool(OIL, [2.0, 2.0], [6.0, 6.0], 0.01), &ground);
    let oil = |world: &World| world.on_ground(OIL).m3();
    assert!((oil(&world) - 0.16).abs() < 1.0e-3);
    assert!(world.ignite([2.5, 2.5, 0.1], 0.0, &ground), "oil burns");
    assert!(!world.ignite([9.5, 9.5, 0.6], 0.0, &ground), "bare ground does not");
    let mut whole = None;
    let mut out = None;
    let start = std::time::Instant::now();
    for second in 0..230 {
        run(&mut world, &ground, 1);
        let fires = world.fires().count();
        if whole.is_none() && fires >= 16 {
            whole = Some(second);
        }
        if out.is_none() && fires == 0 {
            out = Some(second);
        }
        if second % 20 == 0 {
            println!(
                "{second} s: {fires} fires, {:.3} m3 of oil, {:?}, {:.1} s",
                oil(&world),
                world.air_stats(),
                start.elapsed().as_secs_f32()
            );
        }
    }
    println!("all of it burns after {whole:?} s, none after {out:?} s");
    // From a corner, 6 metres by the sides at 0.3 metres a second.
    assert!(whole.is_some_and(|second| (15..60).contains(&second)), "{whole:?}");
    // A centimetre at a tenth of a millimetre a second.
    assert!(out.is_some_and(|second| (100..220).contains(&second)), "{out:?}");
    let burnt = world.ledger().burnt.amount(OIL);
    let made = world.ledger().made.amount(SMOKE);
    assert!((made.m3() / burnt.m3() - 1500.0).abs() < 1.0);
    assert!(burnt.m3() > 0.15, "{burnt}");
}

#[test]
fn water_does_not_burn_and_a_shut_room_puts_a_fire_out() {
    let open_field = HeightField(basin);
    let mut wet = world(Settings::default());
    wet.add_body(pool(WATER, [2.0, 2.0], [6.0, 6.0], 0.02), &open_field);
    assert!(!wet.ignite([3.5, 3.5, 0.1], 1.0, &open_field));

    // The same basin with walls to the ceiling, 2.5 metres up.
    let cellar = Ground(|x, y| if basin(x, y) < 0.1 { vec![(0.0, 2.5)] } else { open(3.0) });
    let mut world = world(Settings::default());
    world.add_body(pool(OIL, [2.0, 2.0], [6.0, 6.0], 0.02), &cellar);
    assert!(world.ignite([3.5, 3.5, 0.1], 1.5, &cellar));
    run(&mut world, &cellar, 200);
    let left = world.on_ground(OIL).m3();
    let smoke = world.air_at([3.5, 3.5, 1.5]).expect("smoke").parts[0].1;
    println!(
        "{} fires, {left:.3} m3 of oil left, {smoke:.2} of the air is smoke",
        world.fires().count()
    );
    assert_eq!(world.fires().count(), 0, "it has no air");
    assert!(left > 0.2, "most of the oil is left: {left}");
    assert!((0.25..0.6).contains(&smoke), "{smoke}");
}

#[test]
fn gas_in_a_room_goes_up_at_once() {
    let room = Ground(|x, y| if basin(x, y) < 0.1 { vec![(0.0, 2.5)] } else { open(3.0) });
    let mut world = world(Settings::default());
    let middle = |z: f64| {
        End::Air(
            Place {
                at: [4.0, 4.0, z].into(),
                radius: 3.0,
            },
            None,
        )
    };
    world.transfer(End::Outside(METHANE), middle(1.2), Amount::from_m3(3.2), &room);
    run(&mut world, &room, 20);
    assert!(world.ignite([4.0, 4.0, 2.2], 0.0, &room));
    run(&mut world, &room, 6);
    let burnt = world.ledger().burnt.amount(METHANE).m3();
    println!("{burnt:.2} m3 burnt, {} fires", world.fires().count());
    assert!(burnt > 1.5, "{burnt}");
    run(&mut world, &room, 10);
    assert_eq!(world.fires().count(), 0);
}
