//! A world that is saved, put in another one, and goes on.

mod common;
use std::cell::Cell;

use common::*;
use fluids_sim::*;

/// The world as another process gets it: through bytes, into an empty one.
#[track_caller]
fn again(world: &World, terrain: &dyn Terrain) -> World {
    let mut saved = Saved {
        cell: world.settings().cell,
        bodies: Default::default(),
        squares: Default::default(),
    };
    let kept = world.saved();
    let mut bytes = Vec::new();
    kept.bodies.values().for_each(|body| body.write(&mut bytes));
    kept.squares.values().for_each(|square| square.write(&mut bytes));
    let mut from = &bytes[..];
    for id in kept.bodies.keys() {
        saved.bodies.insert(*id, SavedBody::read(&mut from).expect("a body"));
    }
    for key in kept.squares.keys() {
        saved
            .squares
            .insert(*key, SavedSquare::read(&mut from).expect("a square"));
    }
    println!("{} squares in {} bytes", kept.squares.len(), bytes.len());
    assert!(from.is_empty(), "{} bytes are left over", from.len());
    assert_eq!(saved, kept, "what is read is what was written");
    let mut new = World::new(world.settings().clone(), world.fluids().clone());
    new.restore(saved, terrain);
    assert_exact(&new);
    new
}

/// Everything in the ground, a fluid each.
fn held(world: &World) -> [i64; 2] {
    [WATER, OIL].map(|fluid| {
        let ledger = world.ledger();
        (ledger.given.amount(fluid) - ledger.soaked.amount(fluid) - ledger.buried.amount(fluid)).0
    })
}

/// The largest difference between the surfaces of two worlds over a square of
/// ground, in metres.
fn apart(a: &World, b: &World, size: f64) -> f64 {
    let steps = (size * 2.0) as i32;
    let at = |n: i32| f64::from(n) * 0.5 + 0.25;
    let pairs = (0..steps).flat_map(|j| (0..steps).map(move |i| [at(i), at(j), 0.0]));
    pairs
        .map(|point| match (a.sample(point), b.sample(point)) {
            (Some(a), Some(b)) => (a.surface - b.surface).abs(),
            (None, None) => 0.0,
            (one, other) => one.or(other).expect("one of them is wet").depth,
        })
        .fold(0.0, f64::max)
}

#[test]
fn what_nobody_touched_is_not_saved() {
    let ground = HeightField(|x: f64, y: f64| {
        let pond = (4.0..100.0).contains(&x) && (4.0..190.0).contains(&y);
        if pond { -4.0 + noise(x, y) } else { 1.0 }
    });
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [0.0, 0.0], [120.0, 200.0], 0.0), &ground);
    let sea = BodySpec {
        endless: true,
        ..pool(WATER, [200.0, 0.0], [400.0, 200.0], 0.0)
    };
    world.add_body(sea, &HeightField(|_, _| -9.0));
    assert!(world.stats().squares_at_rest > 200, "{:?}", world.stats());
    let saved = world.saved();
    assert!(saved.bodies.is_empty() && saved.squares.is_empty(), "{saved:?}");
}

/// A valley 96 m long with a wall at 32 m that breaks.
fn valley(x: f64, y: f64, broken: bool) -> Vec<(f64, f64)> {
    let inside = (0.0..96.0).contains(&x) && (0.0..32.0).contains(&y);
    if !inside {
        return vec![];
    }
    let wall = (32.0..33.0).contains(&x) && !(broken && (12.0..20.0).contains(&y));
    open(if wall { 5.0 } else { noise(x, y) * 0.3 })
}

#[test]
fn a_dam_break_goes_on_where_it_was_saved() {
    let broken = Cell::new(false);
    let ground = Ground(|x, y| valley(x, y, broken.get()));
    let mut world = world(Settings::default());
    let cell = world.settings().cell;
    world.add_body(pool(WATER, [0.0, 0.0], [32.0, 32.0], 3.0), &ground);
    world.add_body(pool(OIL, [80.0, 0.0], [96.0, 32.0], 0.5), &ground);
    broken.set(true);
    world.terrain_changed(cells([32.0, 12.0], [33.0, 20.0], cell), &ground);
    for _ in 0..180 {
        world.step(&ground);
    }
    assert!(world.stats().awake > 0, "the water is on its way");
    let mut other = again(&world, &ground);
    assert_eq!(held(&world), held(&other));
    assert_eq!(world.stats(), other.stats());
    assert_eq!(apart(&world, &other, 96.0), 0.0);
    // Two seconds later the front stands where it would have.
    for _ in 0..60 {
        world.step(&ground);
        other.step(&ground);
    }
    let front = apart(&world, &other, 96.0);
    println!("{front} m apart after 60 steps");
    assert!(front < 0.01, "{front}");
    // And they come to rest alike, with not a drop between them but for what
    // soaked away.
    settle(&mut world, &ground, 60_000);
    settle(&mut other, &ground, 60_000);
    assert_exact(&other);
    let rest = apart(&world, &other, 96.0);
    println!("{rest} m apart at rest");
    assert!(rest < 0.001, "{rest}");
    let third = again(&other, &ground);
    assert_eq!(apart(&other, &third, 96.0), 0.0);
    assert_eq!(held(&other), held(&third));
}

#[test]
fn flooded_caves_and_mixed_fluids_come_back() {
    // Two basins joined by a tunnel under a hill, and a cave over it.
    let ground = Ground(|x: f64, y: f64| {
        if !(0.0..64.0).contains(&x) || !(0.0..32.0).contains(&y) {
            vec![]
        } else if (20.0..44.0).contains(&x) {
            let tunnel = (10.0..20.0).contains(&y);
            let mut spans = vec![];
            if tunnel {
                spans.push((-3.0, -1.5));
            }
            spans.push((0.5, 2.0));
            spans.push((6.0 + noise(x, y), f64::INFINITY));
            spans
        } else {
            open(-3.0 + noise(x, y) * 0.2)
        }
    });
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [0.0, 0.0], [20.0, 32.0], 3.0), &ground);
    world.add_body(pool(OIL, [44.0, 0.0], [64.0, 32.0], -1.0), &ground);
    for round in 0..6 {
        for _ in 0..90 {
            world.step(&ground);
        }
        let other = again(&world, &ground);
        assert_eq!(held(&world), held(&other), "round {round}");
        assert_eq!(world.stats(), other.stats(), "round {round}");
        for z in [-2.0, 1.0, 7.0] {
            for (x, y) in (0..64).flat_map(|x| (0..32).map(move |y| (f64::from(x) + 0.25, f64::from(y) + 0.25))) {
                let [mut a, b] = [&world, &other].map(|world| world.sample([x, y, z]));
                if let (Some(a), Some(b)) = (&mut a, &b) {
                    // Speeds are kept to 4 mm a second, all else as it is.
                    let off = |i: usize| (a.velocity[i] - b.velocity[i]).abs();
                    assert!(off(0).max(off(1)) < 0.004, "{a:?} and {b:?}");
                    a.velocity = b.velocity;
                }
                assert_eq!(a, b, "at {x} {y} {z}");
            }
        }
        // It goes on from its copy, copy after copy.
        world = other;
    }
    assert!(held(&world).iter().all(|&held| held > 0));
}

/// A lake of 320 x 320 m with a hill in it.
fn lake(x: f64, y: f64) -> f64 {
    let shore = (x - 160.0).hypot(y - 160.0) - 150.0;
    let hill = 3.0 - (x - 220.0).hypot(y - 200.0) * 0.1;
    shore.clamp(-5.0, 2.0).max(hill) + noise(x, y) * 0.2
}

#[test]
fn a_drained_lake_has_its_level_before_its_ground_is_there() {
    let ground = HeightField(lake);
    let mut made = world(Settings::default());
    let id = made.add_body(pool(WATER, [0.0, 0.0], [320.0, 320.0], 0.0), &ground);
    let bucket = made.add_container(Amount::from_m3(1.0e6));
    // A pump takes 20,000 m3 from the middle, a little at a time.
    for _ in 0..4_000 {
        made.transfer(
            place(160.0, 160.0, -3.0, 1.0),
            End::Container(bucket),
            Amount::from_m3(5.0),
            &ground,
        );
        made.step(&ground);
    }
    settle(&mut made, &ground, 60_000);
    let level = made.level(id).expect("still there");
    println!("level {level}, {:?}", made.stats());
    assert!(level < -0.1, "it went down: {level}");

    // Nothing of the ground is known, then half of it, then all.
    struct Partly<'a>(&'a dyn Terrain, i32);
    impl Terrain for Partly<'_> {
        fn columns(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool {
            area.min[0] + (area.size[0] as i32) < self.1 && self.0.columns(area, cell, out)
        }
    }
    let mut new = world(Settings::default());
    let kept = made.saved();
    let ids = new.restore(kept.clone(), &Partly(&ground, i32::MIN));
    assert_exact(&new);
    assert_eq!(new.level(ids[&id]), Some(level));
    // Saved again before anything came back, it is the same.
    let same = new.saved();
    assert_eq!(
        same.bodies.values().collect::<Vec<_>>(),
        kept.bodies.values().collect::<Vec<_>>()
    );
    assert_eq!(same.squares.len(), kept.squares.len());
    for known in [300, i32::MAX] {
        let half = Partly(&ground, known);
        new.terrain_changed(
            CellRect {
                min: [-100; 2],
                size: [1_000; 2],
            },
            &half,
        );
        for _ in 0..90 {
            new.step(&half);
        }
        assert_exact(&new);
        let now = new.level(ids[&id]).expect("still there");
        assert!((now - level).abs() < 0.002, "{now} for {level}");
    }
    assert_eq!(new.stats().awake, 0, "{:?}", new.stats());
    let away = apart(&made, &new, 320.0);
    assert!(away < 0.003, "{away}");
    assert_eq!(
        held(&made)[0],
        held(&new)[0] + made.container(bucket).expect("there").total().0
    );
}

#[test]
fn an_endless_sea_keeps_only_where_it_was_changed() {
    let dug = Cell::new(false);
    let ground = HeightField(|x: f64, y: f64| {
        let hole = dug.get() && (280.0..312.0).contains(&x) && (100.0..110.0).contains(&y);
        let sea = (4.0..288.0).contains(&x) && (4.0..636.0).contains(&y);
        if hole || sea { -3.0 } else { 1.0 }
    });
    let mut world = world(Settings::default());
    let cell = world.settings().cell;
    let sea = BodySpec {
        endless: true,
        ..pool(WATER, [0.0, 0.0], [288.0, 640.0], 0.0)
    };
    world.add_body(sea, &ground);
    dug.set(true);
    world.terrain_changed(cells([280.0, 100.0], [312.0, 110.0], cell), &ground);
    settle(&mut world, &ground, 60_000);
    let saved = world.saved();
    println!("{} of {} squares", saved.squares.len(), world.stats().squares_at_rest);
    // The channel is in 6. A few that settled a hair off the sea's level are
    // bodies of their own.
    assert!((6..20).contains(&saved.squares.len()), "{}", saved.squares.len());
    let mut other = again(&world, &ground);
    settle(&mut other, &ground, 60_000);
    assert!((surface(&other, 300.0, 105.0, 0.0)).abs() < 0.01);
    assert!(apart(&world, &other, 640.0) < 0.005);
}

#[test]
fn a_pond_that_ran_dry_stays_dry() {
    let dug = Cell::new(false);
    let ground = Ground(|x: f64, y: f64| {
        let in_box = (0.0..96.0).contains(&x) && (0.0..32.0).contains(&y);
        let pond = (x - 16.0).hypot(y - 16.0) < 10.0;
        match () {
            () if !in_box => vec![],
            () if x > 40.0 => open(-9.0),
            () if pond || (dug.get() && (15.0..17.0).contains(&y) && x > 16.0) => open(-3.0),
            () => open(0.0),
        }
    });
    // Thirsty ground: the last centimetres soak away soon.
    let mut world = world(Settings {
        film: 0.05,
        soak: 0.002,
        ..Settings::default()
    });
    let cell = world.settings().cell;
    let spec = pool(WATER, [2.0, 2.0], [30.0, 30.0], -0.5);
    world.add_body(spec, &ground);
    dug.set(true);
    world.terrain_changed(cells([16.0, 15.0], [40.0, 17.0], cell), &ground);
    settle(&mut world, &ground, 60_000);
    let other = again(&world, &ground);
    let pond = |world: &World| world.sample([10.0, 16.0, -2.9]).map_or(0.0, |sample| sample.depth);
    assert!(pond(&world) < 0.02, "{}", pond(&world));
    assert_eq!(pond(&world), pond(&other));
    assert_eq!(held(&world), held(&other));
}

#[test]
fn damaged_bytes_are_refused_and_never_panic() {
    let broken = Cell::new(false);
    let ground = Ground(|x, y| valley(x, y, broken.get()));
    let mut world = world(Settings::default());
    let cell = world.settings().cell;
    world.add_body(pool(WATER, [0.0, 0.0], [32.0, 32.0], 3.0), &ground);
    broken.set(true);
    world.terrain_changed(cells([32.0, 12.0], [33.0, 20.0], cell), &ground);
    for _ in 0..200 {
        world.step(&ground);
    }
    let saved = world.saved();
    let mut seed = 1u32;
    let mut random = move |below: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as usize % below
    };
    let mut refused = 0;
    for round in 0..400 {
        let damage = |bytes: &mut Vec<u8>, random: &mut dyn FnMut(usize) -> usize| {
            if round % 2 == 0 {
                bytes.truncate(random(bytes.len()));
            } else {
                let at = random(bytes.len());
                bytes[at] ^= 1 << random(8);
            }
        };
        let mut damaged = saved.clone();
        for body in damaged.bodies.values_mut() {
            let mut bytes = Vec::new();
            body.write(&mut bytes);
            damage(&mut bytes, &mut random);
            match SavedBody::read(&mut &bytes[..]) {
                // Another box is another body, and may be as large as a country.
                Some(read) if read.spec == body.spec => *body = read,
                Some(_) => {}
                None => refused += 1,
            }
        }
        for square in damaged.squares.values_mut() {
            let mut bytes = Vec::new();
            square.write(&mut bytes);
            damage(&mut bytes, &mut random);
            match SavedSquare::read(&mut &bytes[..]) {
                Some(read) => *square = read,
                None => refused += 1,
            }
        }
        // What is read is a world, if not the one that was saved.
        if round % 2 == 1 && round < 60 {
            let mut other = World::new(Settings::default(), fluids());
            other.restore(damaged, &ground);
            for _ in 0..10 {
                other.step(&ground);
            }
            assert_exact(&other);
        }
    }
    assert!(refused > 400, "{refused}");
}
