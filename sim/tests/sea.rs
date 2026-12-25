//! Seas: endless water nobody walks over until something comes to it.

mod common;

use common::*;
use fluids_sim::*;
use std::cell::Cell as Count;

/// A sea over all of the plane, at height 0.
fn sea() -> BodySpec {
    BodySpec {
        area: Area::PLANE,
        supply: Supply::Sea,
        ..pool(WATER, [0.0; 2], [0.0; 2], 0.0)
    }
}

/// Counts the squares that are asked of a ground.
struct Asked<T>(T, Count<u32>);

impl<T: Terrain> Terrain for Asked<T> {
    fn columns(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool {
        self.1.set(self.1.get() + 1);
        self.0.columns(area, cell, out)
    }
}

/// 10 m deep in the west, and land 2 m high from x = 40 on.
fn coast(x: f64, _: f64) -> f64 {
    ((x - 40.0) * 0.5).clamp(-10.0, 2.0)
}

fn at_sea<T: Terrain>(ground: &T) -> (World, BodyId) {
    let mut world = world(Settings::default());
    let id = world.add_body(sea(), ground);
    (world, id)
}

fn square(x: f64, y: f64) -> Area {
    Area::Flat {
        min: [x - 6.0, y - 6.0],
        max: [x + 6.0, y + 6.0],
    }
}

#[test]
fn a_sea_costs_nothing_until_something_comes_to_it() {
    let ground = Asked(HeightField(coast), Count::new(0));
    let (mut world, sea) = at_sea(&ground);
    for _ in 0..100 {
        world.step(&ground);
    }
    assert_eq!((ground.1.get(), world.stats()), (0, Stats::default()));
    // It is there all the same.
    let sample = world.sample([-1.0e6, 3.0e5, -4.0]).expect("in the sea");
    assert_eq!((sample.surface, sample.under, sample.fluid), (0.0, 4.0, WATER));

    // A bucket out of the open sea leaves it still, and it owes that.
    let bucket = world.add_container(Amount::from_m3(0.01));
    let from = place(-300.0, 0.0, -1.0, 0.5);
    let taken = world.transfer(from, End::Container(bucket), Amount::MAX, &ground);
    assert_eq!(taken.total(), Amount::from_m3(0.01));
    assert_eq!((world.stats().tiles, world.level(sea)), (0, Some(0.0)));
    assert!(world.stats().squares_at_rest <= 4, "{:?}", world.stats());
    assert_exact(&world);
    // After a while only what it owes is left of that.
    for _ in 0..1100 {
        world.step(&ground);
    }
    assert_eq!(world.stats(), Stats::default());
    assert_eq!(world.saved().bodies.len(), 1);
}

#[test]
fn a_wave_runs_into_the_sea_and_leaves_it_as_it_was() {
    let ground = HeightField(coast);
    let (mut world, _) = at_sea(&ground);
    // 60 m3 fall into it at once, near the shore.
    let there = place(20.0, 5.0, 0.0, 3.0);
    world.transfer(End::Outside(WATER), there, Amount::from_m3(60.0), &ground);
    let mut most = 0;
    let mut high: f64 = 0.0;
    for step in 0..3000 {
        world.step(&ground);
        most = most.max(world.stats().tiles);
        high = high.max(surface(&world, 36.0, 5.0, 0.0));
        if step % 64 == 0 {
            assert_exact(&world);
        }
        if world.stats().awake == 0 {
            break;
        }
    }
    println!("{most} tiles at most, {high} m at the shore, {:?}", world.stats());
    assert!(high > 0.05, "a wave comes to the shore: {high}");
    assert_eq!(world.stats().awake, 0);
    for _ in 0..1100 {
        world.step(&ground);
    }
    assert_exact(&world);
    assert!((surface(&world, 20.0, 5.0, -1.0)).abs() < 0.01);
    let left = world.stats();
    println!("then {left:?}");
    assert!(left.tiles + left.squares_at_rest <= most / 4, "{left:?} of {most}");
}

/// Ground that is dug from one step to the next.
fn dug(hole: impl Fn(f64, f64) -> bool, span: (f64, f64)) -> impl Fn(f64, f64) -> Vec<(f64, f64)> {
    move |x, y| {
        let floor = coast(x, y);
        let (low, high) = span;
        match hole(x, y) {
            true if high < floor => vec![(low, high), (floor, f64::INFINITY)],
            true => vec![(low.min(floor), f64::INFINITY)],
            false => open(floor),
        }
    }
}

#[test]
fn a_pit_in_the_sea_bed_is_full_and_one_on_land_is_dry() {
    for looked in [false, true] {
        let before = HeightField(coast);
        let (mut world, _) = at_sea(&before);
        let near = |cx: f64| move |x: f64, y: f64| (x - cx).abs() < 3.0 && y.abs() < 3.0;
        if looked {
            for x in [10.0, 90.0] {
                let sip = Amount::from_m3(0.001);
                world.transfer(place(x, 0.0, 0.0, 9.0), End::Outside(WATER), sip, &before);
            }
        }
        // A crater that reaches out of the water, as its box does.
        let crater = Ground(dug(near(10.0), (-14.0, 1.0)));
        world.dug(&square(10.0, 0.0), [-15.0, 2.0], &crater);
        world.step(&crater);
        assert_eq!(world.stats().tiles, 0, "nothing happened to the water");
        assert_eq!(surface(&world, 10.0, 0.0, -12.0), 0.0);

        let pit = Ground(dug(near(90.0), (-3.0, 9.0)));
        world.dug(&square(90.0, 0.0), [-4.0, 3.0], &pit);
        for _ in 0..1200 {
            world.step(&pit);
        }
        assert_eq!(surface(&world, 90.0, 0.0, -2.0), f64::NEG_INFINITY, "looked: {looked}");
        assert_exact(&world);
        // Neither is there after a load.
        let mut world = again(&world, &pit);
        world.step(&pit);
        assert_eq!(surface(&world, 90.0, 0.0, -2.0), f64::NEG_INFINITY);
        assert_eq!(surface(&world, 10.0, 0.0, -2.0), 0.0);
    }
}

#[test]
fn a_mine_under_the_sea_stays_dry_until_it_is_opened() {
    let before = HeightField(coast);
    let (mut world, sea) = at_sea(&before);
    let mine = |x: f64, y: f64| (-3.0..9.0).contains(&x) && (-3.0..3.0).contains(&y);
    let ground = Ground(dug(mine, (-20.0, -17.0)));
    world.dug(
        &Area::Flat {
            min: [-4.0, -4.0],
            max: [10.0, 4.0],
        },
        [-21.0, -16.0],
        &ground,
    );
    for _ in 0..200 {
        world.step(&ground);
    }
    assert_eq!(world.sample([3.0, 0.0, -19.0]), None, "the mine is dry");
    assert_eq!(surface(&world, 3.0, 0.0, -9.0), 0.0, "under the sea");
    assert_exact(&world);

    // A shaft from the sea bed to it.
    let shaft = |x: f64, y: f64| (0.0..2.0).contains(&x) && (0.0..2.0).contains(&y);
    let open = Ground(move |x: f64, y: f64| {
        if shaft(x, y) {
            open(-20.0)
        } else {
            dug(mine, (-20.0, -17.0))(x, y)
        }
    });
    world.dug(&square(1.0, 1.0), [-18.0, -9.0], &open);
    for _ in 0..1500 {
        world.step(&open);
    }
    let inside = world.sample([7.0, -1.0, -19.0]).expect("it filled");
    assert!(inside.depth > 2.9, "{inside:?}");
    assert_eq!(world.level(sea), Some(0.0));
    assert_exact(&world);
}

#[test]
fn a_canal_brings_the_sea_inland() {
    let before = HeightField(coast);
    let (mut world, _) = at_sea(&before);
    let canal = |x: f64, y: f64| (30.0..100.0).contains(&x) && (-2.0..2.0).contains(&y);
    let ground = Ground(dug(canal, (-2.0, 9.0)));
    world.dug(
        &Area::Flat {
            min: [29.0, -3.0],
            max: [101.0, 3.0],
        },
        [-3.0, 3.0],
        &ground,
    );
    assert_eq!(surface(&world, 95.0, 0.0, -1.0), f64::NEG_INFINITY, "not at once");
    // It sloshes in and out like the pipe of an organ, a minute at a time:
    // 4 * 70 m at sqrt(g * 2 m).
    let period = (30.0 * 280.0 / (9.81_f64 * 2.0).sqrt()) as usize;
    let mut slosh = Vec::new();
    for _ in 0..3 * period {
        world.step(&ground);
        slosh.push(surface(&world, 98.0, 0.0, -1.9));
    }
    let swing = |part: &[f64]| part.iter().fold(0.0_f64, |most, at| most.max(at.abs()));
    let (second, third) = (&slosh[period..2 * period], &slosh[2 * period..]);
    let mean = third.iter().sum::<f64>() / period as f64;
    println!("{mean} m at the end of it, {} then {}", swing(second), swing(third));
    assert!(mean.abs() < 0.1, "{mean}");
    assert!(swing(third) < 0.8 * swing(second));
    assert_exact(&world);
}

#[test]
fn a_boat_wakes_only_the_water_around_it() {
    let ground = HeightField(coast);
    let (mut world, _) = at_sea(&ground);
    let boat = |x: f64| Hull {
        columns: (0..60)
            .map(|k| HullColumn {
                cell: Cell::from([(x * 2.0) as i32 + k % 12, k / 12]),
                bottom: -0.6,
                top: 1.0,
                share: 1.0,
            })
            .collect(),
    };
    let mut most = 0;
    for step in 0..1500 {
        // Five metres a second out to sea.
        world.displace(&[boat(-f64::from(step) / 6.0)], &ground);
        world.step(&ground);
        let stats = world.stats();
        most = most.max(stats.tiles + stats.squares_at_rest);
    }
    assert_exact(&world);
    println!("{most} squares at most, {:?}", world.stats());
    assert!(world.stats().tiles > 0, "it makes a wave");
    world.displace(&[], &ground);
    for _ in 0..2500 {
        world.step(&ground);
    }
    println!("then {:?}", world.stats());
    assert_eq!(world.stats().awake, 0);
}

#[test]
fn a_sea_waits_for_ground_that_is_not_known() {
    let known = Count::new(false);
    struct Later<'a>(&'a Count<bool>);
    impl Terrain for Later<'_> {
        fn columns(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool {
            HeightField(|_, _| -4.0).columns(area, cell, out) && (self.0.get() || area.min[0] < 31)
        }
    }
    let ground = Later(&known);
    let (mut world, _) = at_sea(&ground);
    world.transfer(
        End::Outside(WATER),
        place(8.0, 8.0, 0.0, 4.0),
        Amount::from_m3(90.0),
        &ground,
    );
    for _ in 0..60 {
        world.step(&ground);
    }
    assert_exact(&world);
    let before = world.stats();
    known.set(true);
    world.terrain_changed(&Area::PLANE, &ground);
    for _ in 0..60 {
        world.step(&ground);
    }
    let now = world.stats();
    let of = |stats: Stats| stats.tiles + stats.squares_at_rest;
    assert!(of(now) > of(before), "{before:?}, {now:?}");
    assert_exact(&world);
}
