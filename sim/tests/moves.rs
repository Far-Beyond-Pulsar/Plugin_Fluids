//! Buckets, tanks, springs, drains and mixtures: every move is exact.

mod common;
use common::*;
use fluids_sim::*;

fn basin(x: f64, y: f64) -> f64 {
    if (x - 16.0).hypot(y - 16.0) < 12.0 { -2.0 } else { 0.0 }
}

type Basin = HeightField<fn(f64, f64) -> f64>;

fn pond() -> (World, Basin, BodyId) {
    let ground = HeightField(basin as fn(f64, f64) -> f64);
    let mut world = world(Settings::default());
    let body = world.add_body(pool(WATER, [0.0, 0.0], [32.0, 32.0], -0.5), &ground);
    (world, ground, body)
}

#[test]
fn a_bucket_takes_exactly_what_the_pond_loses_and_leaves_it_asleep() {
    let (mut world, ground, body) = pond();
    let before = world.body_contents(body).expect("made").total();
    let bucket = world.add_container(Amount::from_litres(10.0));
    let from = place(16.0, 16.0, -0.5, 0.5);
    let moved = world.transfer(from, End::Container(bucket), Amount::from_litres(25.0), &ground);
    assert_eq!(moved.total(), Amount::from_litres(10.0), "the bucket holds ten");
    assert_eq!(world.container(bucket), Some(&moved));
    assert_eq!(world.body_contents(body).expect("made").total(), before - moved.total());
    assert_eq!(world.stats().tiles, 0, "ten litres do not disturb a pond");
    // Poured on the bank, it runs and soaks in.
    let poured = world.transfer(End::Container(bucket), place(2.0, 2.0, 0.0, 0.5), Amount::MAX, &ground);
    let left = world.container(bucket).expect("made").total();
    assert_eq!(poured.total() + left, Amount::from_litres(10.0));
    assert!(
        left < Amount(4 * world.stats().tiles as i64 + 4),
        "{left:?} units stayed"
    );
    settle(&mut world, &ground, 5_000);
    assert_exact(&world);
}

#[test]
fn a_dry_place_gives_nothing_and_a_full_tank_takes_nothing() {
    let (mut world, ground, _) = pond();
    let tank = world.add_container(Amount::from_litres(5.0));
    let dry = world.transfer(
        place(1.0, 1.0, 0.0, 0.5),
        End::Container(tank),
        Amount::from_litres(5.0),
        &ground,
    );
    assert!(dry.is_empty());
    world.transfer(End::Outside(OIL), End::Container(tank), Amount::MAX, &ground);
    assert_eq!(world.container(tank).expect("made").total(), Amount::from_litres(5.0));
    let more = world.transfer(place(16.0, 16.0, -1.0, 0.5), End::Container(tank), Amount(1), &ground);
    assert!(more.is_empty());
    assert_exact(&world);
}

#[test]
fn a_pump_empties_the_pond_into_a_tank() {
    let (mut world, ground, body) = pond();
    let start = world.body_contents(body).expect("made").total();
    let tank = world.add_container(Amount::MAX);
    world.add_port(place(16.0, 16.0, -2.0, 2.0), End::Container(tank), 2.0);
    for step in 0..30 * 600 {
        world.step(&ground);
        if step % 1000 == 0 {
            assert_exact(&world);
        }
    }
    let pumped = world.container(tank).expect("made").total();
    println!("pumped {pumped} of {start}, {:?}", world.stats());
    assert!(pumped.m3() > 0.97 * start.m3(), "{pumped} of {start}");
    assert_exact(&world);
}

#[test]
fn an_endless_sea_keeps_its_level() {
    let ground = HeightField(|x: f64, _: f64| if x < 40.0 { -5.0 } else { 1.0 });
    let mut world = world(Settings::default());
    let sea = BodySpec {
        supply: Supply::Endless,
        ..pool(WATER, [-64.0, -64.0], [64.0, 64.0], 0.0)
    };
    let sea = world.add_body(sea, &ground);
    world.add_port(place(0.0, 0.0, -1.0, 4.0), End::Outside(WATER), 50.0);
    for _ in 0..900 {
        world.step(&ground);
    }
    assert_eq!(world.level(sea), Some(0.0));
    let beside = surface(&world, 30.0, 0.0, -1.0);
    assert!(beside.abs() < 0.1, "{beside}");
    assert_exact(&world);
}

#[test]
fn oil_and_water_mix_and_neither_is_lost() {
    let (mut world, ground, body) = pond();
    world.transfer(
        End::Outside(OIL),
        place(12.0, 16.0, 0.0, 2.0),
        Amount::from_m3(12.0),
        &ground,
    );
    for step in 0..3_000 {
        world.step(&ground);
        if step % 100 == 0 {
            assert_exact(&world);
        }
    }
    settle(&mut world, &ground, 40_000);
    // A bucket from the far side now holds some of each.
    let bucket = world.add_container(Amount::from_litres(100.0));
    let moved = world.transfer(
        place(10.0, 16.0, -1.0, 1.0),
        End::Container(bucket),
        Amount::MAX,
        &ground,
    );
    println!("{moved:?}, {:?}, {:?}", world.stats(), world.body_contents(body));
    assert!(moved.amount(OIL) > Amount::ZERO && moved.amount(WATER) > Amount::ZERO);
    assert_exact(&world);
}

#[test]
fn a_thousand_random_moves_and_edits_stay_exact() {
    use std::cell::RefCell;
    let holes: RefCell<Vec<(f64, f64, f64, f64)>> = RefCell::default();
    let ground = Ground(|x: f64, y: f64| {
        let mut floor = 0.6 * (x / 9.0).sin() + 0.8 * (y / 7.0).cos() + 0.2 * noise(x, y);
        for &(hx, hy, r, by) in holes.borrow().iter() {
            if (x - hx).hypot(y - hy) < r {
                floor += by;
            }
        }
        if (x - 30.0).abs() < 3.0 {
            vec![(floor - 3.0, floor - 1.0), (floor, f64::INFINITY)]
        } else {
            open(floor)
        }
    });
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [0.0, 0.0], [40.0, 40.0], 0.1), &ground);
    world.add_body(pool(OIL, [44.0, 0.0], [70.0, 40.0], -0.2), &ground);
    let tanks = [
        world.add_container(Amount::from_m3(3.0)),
        world.add_container(Amount::from_litres(50.0)),
    ];
    let mut seed = 7u64;
    let mut random = |to: f64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as f64 / f64::from(1u32 << 31) * to
    };
    for round in 0..1000 {
        let spot = place(random(70.0), random(40.0), random(6.0) - 4.0, random(3.0));
        let tank = End::Container(tanks[round % 2]);
        let fluid = End::Outside(if random(1.0) < 0.5 { WATER } else { OIL });
        let amount = Amount::from_m3(random(2.0));
        match random(6.0) as u32 {
            0 => drop(world.transfer(spot, tank, amount, &ground)),
            1 => drop(world.transfer(tank, spot, amount, &ground)),
            2 => drop(world.transfer(fluid, spot, amount, &ground)),
            3 => drop(world.transfer(spot, fluid, amount, &ground)),
            4 => {
                let (x, y, r) = (random(70.0), random(40.0), 0.5 + random(3.0));
                holes.borrow_mut().push((x, y, r, random(3.0) - 1.8));
                world.terrain_changed(
                    &Area::Flat {
                        min: [x - r, y - r],
                        max: [x + r, y + r],
                    },
                    &ground,
                );
            }
            _ => {
                let other = place(random(70.0), random(40.0), 0.0, 1.0);
                world.transfer(spot, other, amount, &ground);
            }
        }
        assert_exact(&world);
        for _ in 0..random(20.0) as u32 {
            world.step(&ground);
        }
        assert_exact(&world);
    }
    println!("{:?}, buried {}", world.stats(), world.ledger().buried.total());
}

#[test]
fn a_container_takes_only_the_fluids_it_is_for() {
    let (mut world, ground, body) = pond();
    let before = world.body_contents(body).expect("made").total();
    let can = world.add_container(Amount::from_litres(20.0));
    world.set_takes(can, Some(vec![OIL]));
    let from = place(16.0, 16.0, -0.5, 0.5);
    let water = world.transfer(from, End::Container(can), Amount::from_litres(5.0), &ground);
    assert!(water.is_empty(), "{water:?}");
    assert_eq!(world.body_contents(body).expect("made").total(), before);
    // Out of a mixture it takes its own part, and the rest stays there.
    let mixed = world.add_container(Amount::from_litres(20.0));
    for (fluid, litres) in [(OIL, 12.0), (WATER, 4.0)] {
        world.transfer(
            End::Outside(fluid),
            End::Container(mixed),
            Amount::from_litres(litres),
            &ground,
        );
    }
    let moved = world.transfer(End::Container(mixed), End::Container(can), Amount::MAX, &ground);
    assert_eq!(moved, Contents::of(OIL, Amount::from_litres(12.0)));
    let left = world.container(mixed).expect("made");
    assert_eq!(*left, Contents::of(WATER, Amount::from_litres(4.0)));
    world.set_takes(can, None);
    let water = world.transfer(from, End::Container(can), Amount::from_litres(5.0), &ground);
    assert_eq!(water.total(), Amount::from_litres(5.0));
    assert_exact(&world);
}

/// Water to look at: whatever is taken, poured or dug, it lies as it was made.
#[test]
fn where_nothing_flows_a_tank_leaves_no_hole() {
    fn cut(x: f64, y: f64) -> f64 {
        if y > 10.0 { -3.0 } else { basin(x, y) }
    }
    let ground = HeightField(basin as fn(f64, f64) -> f64);
    let mut world = world(Settings {
        flows: false,
        ..Settings::default()
    });
    let endless = BodySpec {
        supply: Supply::Endless,
        ..pool(WATER, [0.0, 0.0], [32.0, 32.0], -0.5)
    };
    world.add_body(endless, &ground);
    let tank = world.add_container(Amount::from_litres(50_000.0));
    let at = place(16.0, 16.0, -0.7, 0.5);
    let lies = |world: &World| {
        assert_eq!(world.sample([16.0, 16.0, -0.7]).expect("wet").surface, -0.5);
        assert_eq!((world.stats().tiles, world.steps_taken()), (0, 0));
        assert_exact(world);
    };
    let taken = world.transfer(at, End::Container(tank), Amount::MAX, &ground);
    assert_eq!(taken.total(), Amount::from_litres(50_000.0));
    lies(&world);
    let on_the_bank = place(2.0, 2.0, 0.0, 0.5);
    world.transfer(End::Container(tank), on_the_bank, Amount::from_litres(100.0), &ground);
    assert_eq!(world.ledger().soaked.total(), Amount::from_litres(100.0));
    world.transfer(End::Container(tank), at, Amount::MAX, &ground);
    lies(&world);
    let ground = HeightField(cut as fn(f64, f64) -> f64);
    let everywhere = Area::Flat {
        min: [0.0; 2],
        max: [32.0; 2],
    };
    world.dug(&everywhere, [-3.0, 0.0], &ground);
    assert_eq!(world.advance(1.0, &ground), 0);
    lies(&world);
}

/// A spring on wide flat ground: the world stops growing at its limit and loses
/// nothing, and takes fluid elsewhere again once the flood is gone.
#[test]
fn a_flood_stays_within_the_most_tiles() {
    let ground = HeightField(|_: f64, _: f64| 0.0);
    let mut world = world(Settings {
        most_tiles: 9,
        ..Settings::default()
    });
    let spring = world.add_port(End::Outside(WATER), place(16.0, 16.0, 0.0, 2.0), 200.0);
    for _ in 0..30 * 60 {
        world.step(&ground);
        assert!(world.stats().tiles <= 9, "{:?}", world.stats());
    }
    assert!(world.is_full());
    assert_exact(&world);
    // Poured outside the flood there is no room for it, and the bucket keeps it.
    let bucket = world.add_container(Amount::from_litres(10.0));
    world.transfer(End::Outside(OIL), End::Container(bucket), Amount::MAX, &ground);
    let poured = world.transfer(
        End::Container(bucket),
        place(900.0, 900.0, 0.0, 0.5),
        Amount::MAX,
        &ground,
    );
    assert!(poured.is_empty());
    assert_eq!(
        world.container(bucket).expect("made").total(),
        Amount::from_litres(10.0)
    );

    world.remove_port(spring);
    let tank = world.add_container(Amount::MAX);
    world.add_port(place(16.0, 16.0, 0.0, 70.0), End::Container(tank), 1000.0);
    for _ in 0..30 * 300 {
        world.step(&ground);
    }
    assert!(!world.is_full(), "{:?}", world.stats());
    let poured = world.transfer(
        End::Container(bucket),
        place(900.0, 900.0, 0.0, 0.5),
        Amount::MAX,
        &ground,
    );
    assert!(!poured.is_empty());
    assert_exact(&world);
}
