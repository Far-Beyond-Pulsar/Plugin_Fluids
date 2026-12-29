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

/// Caves run under all of the sea, and come out in its bed here and there.
/// They are as full as it is, so a wave over them opens none.
#[test]
fn a_wave_over_caves_wakes_no_more_than_one_over_rock() {
    let waves_over = |has_caves: bool| {
        let ground = Ground(|x: f64, y: f64| {
            let bed = coast(x, y);
            let is_mouth = x.rem_euclid(24.0) < 2.0 && y.rem_euclid(24.0) < 2.0;
            if !has_caves || bed < -13.0 {
                open(bed)
            } else if is_mouth && bed < 0.0 {
                open(-14.0)
            } else {
                vec![(-14.0, -12.0), (bed, f64::INFINITY)]
            }
        });
        let (mut world, _) = at_sea(&ground);
        let there = place(20.0, 5.0, 0.0, 3.0);
        world.transfer(End::Outside(WATER), there, Amount::from_m3(60.0), &ground);
        let mut most = 0;
        for step in 0..3000 {
            world.step(&ground);
            most = most.max(world.stats().tiles);
            if step % 64 == 0 {
                assert_exact(&world);
            }
            if world.stats().awake == 0 {
                break;
            }
        }
        assert_exact(&world);
        (most, world.stats())
    };
    let (rock, caves) = (waves_over(false), waves_over(true));
    println!("rock {rock:?}, caves {caves:?}");
    assert!(caves.0 <= rock.0 + 4, "{caves:?} for {rock:?}");
    assert_eq!((caves.1.awake, caves.1.tiles), (0, 0));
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

/// A lake in a tank of its own size, on a plain. Its walls are none of it.
#[test]
fn a_lake_runs_out_where_its_side_goes() {
    // The side of the lake is at the end of a square of the grid, and in one.
    for half in [4.0, 8.0] {
        for is_dug in [true, false] {
            let tank = move |x: f64, y: f64| {
                let out = x.abs().max(y.abs());
                if out > half && out < half + 1.0 { 2.0 } else { 0.0 }
            };
            let is_wall = move |x: f64, y: f64| x > half && x < half + 1.0 && y.abs() < half;
            let broken = HeightField(move |x, y| if is_wall(x, y) { 0.0 } else { tank(x, y) });
            let mut world = world(Settings::default());
            let lake = BodySpec {
                supply: Supply::Sea,
                ..pool(WATER, [-half; 2], [half; 2], 1.4)
            };
            world.add_body(lake, &HeightField(tank));
            let wall = Area::Flat {
                min: [half, -half],
                max: [half + 1.0, half],
            };
            if is_dug {
                world.dug(&wall, [0.0, 2.0], &broken);
            } else {
                world.terrain_changed(&wall, &broken);
            }
            for _ in 0..300 {
                world.step(&broken);
            }
            assert!(surface(&world, half + 6.0, 0.0, 0.05) > 0.05, "{half} m, dug: {is_dug}");
            assert_eq!(surface(&world, -half - 6.0, 0.0, 0.05), f64::NEG_INFINITY);
            assert_exact(&world);
        }
    }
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

/// What is at the side of a lake 48 m across, or `half` each way.
fn side(ground: &dyn Terrain, half: f64) -> Vec<Side> {
    let world = world(Settings::default());
    let lake = BodySpec {
        supply: Supply::Sea,
        ..pool(WATER, [-half; 2], [half; 2], 0.0)
    };
    let rim = world.rim(&lake.area, usize::MAX).expect("no most");
    rim.into_iter()
        .map(|key| world.side_at(&lake, key, ground).expect("known ground"))
        .collect()
}

#[test]
fn a_lakes_side_tells_whether_the_ground_holds_it() {
    let bowl = |x: f64, y: f64| if x.hypot(y) < 20.0 { -3.0 } else { 1.0 };
    let all = |half: f64, side_is: Side| {
        let sides = side(&HeightField(bowl), half);
        assert!(
            !sides.is_empty() && sides.iter().all(|side| *side == side_is),
            "{half}: {sides:?}"
        );
    };
    all(100.0, Side::Shore);
    all(24.0, Side::Shore);
    // It ends in the water.
    all(10.0, Side::Open);
    // On one side the shore is cut.
    let cut = |x: f64, y: f64| if x > 0.0 && y.abs() < 1.0 { -1.0 } else { bowl(x, y) };
    let sides = side(&HeightField(cut), 24.0);
    let open = sides.iter().filter(|side| **side == Side::Open).count();
    assert!((1..=2).contains(&open) && !sides.contains(&Side::Nothing), "{sides:?}");
    // A wall of the box's own size, as a pool has it.
    let tank = |x: f64, y: f64| if x.abs().max(y.abs()) < 24.0 { -3.0 } else { 0.5 };
    assert!(side(&HeightField(tank), 24.0).iter().all(|side| *side == Side::Shore));
    // Nothing under it.
    assert!(side(&Ground(|_, _| Vec::new()), 24.0).contains(&Side::Nothing));
}

#[test]
fn a_large_lake_has_few_squares_at_its_side() {
    let world = world(Settings::default());
    let area = |half: f64| Area::Flat {
        min: [-half; 2],
        max: [half; 2],
    };
    // 1024 m are 64 squares of 16 m.
    let rim = world.rim(&area(512.0), usize::MAX).unwrap();
    assert_eq!(rim.len(), 4 * 63);
    assert_eq!(world.rim(&area(512.0), 100), None);
}

/// The sea's picture at a place, from the square that has its middle.
fn shown(world: &World, x: f64, y: f64) -> Option<SeaPoint> {
    let cell = world.settings().cell.metres();
    let column = [x, y].map(|along| (along / cell).floor() as i32);
    let n = TILE_CELLS as i32;
    let of = |key: &TileKey| [0, 1].map(|axis| column[axis] - key.origin()[axis]);
    let key = world
        .squares_in_use()
        .find(|key| of(key).iter().all(|index| (0..n).contains(index)))?;
    let [i, j] = of(&key).map(|index| index as usize + 1);
    let change = world.changes(key, &Frame::over([0.0; 3]))?;
    let point = change.points[j * SeaChange::SIDE + i];
    let middle = column.map(|index| ((f64::from(index) + 0.5) * cell) as f32);
    assert_eq!([point.at[0], point.at[1]], middle);
    Some(point)
}

/// Everything in triangles, which is what is no sea.
fn triangles(world: &World) -> usize {
    let patches = world
        .squares_in_use()
        .flat_map(|key| world.patches(key, &Frame::over([0.0; 3]), Style::Smooth));
    patches.map(|patch| patch.triangles.len()).sum()
}

#[test]
fn the_seas_own_surface_shows_what_was_done_to_it() {
    let ground = HeightField(coast);
    let (mut world, _) = at_sea(&ground);
    world.transfer(
        End::Outside(WATER),
        place(12.0, 5.0, 0.0, 3.0),
        Amount::from_m3(12.0),
        &ground,
    );
    assert!(shown(&world, 12.0, 5.0).unwrap().at[2] > 0.1);
    for _ in 0..40 {
        world.step(&ground);
        for x in [6.0, 12.0, 18.0, 30.0] {
            let Some(point) = shown(&world, x, 5.0) else { continue };
            let there = surface(&world, x, 5.0, 0.0) as f32;
            assert!((point.at[2] - there).abs() < 0.01 && !point.hole, "{point:?}, {there}");
        }
    }
    assert_eq!(triangles(&world), 0, "the sea is drawn once");
}

#[test]
fn a_pit_beside_the_sea_is_a_hole_in_it_until_it_is_full() {
    let before = HeightField(coast);
    let (mut world, _) = at_sea(&before);
    let in_pit = |x: f64, y: f64| (44.0..60.0).contains(&x) && (0.0..8.0).contains(&y);
    let pit = Ground(dug(in_pit, (-5.0, 9.0)));
    let area = |min: f64, max: f64| Area::Flat {
        min: [min, -1.0],
        max: [max, 9.0],
    };
    world.dug(&area(43.0, 61.0), [-6.0, 3.0], &pit);
    world.step(&pit);
    let middle = shown(&world, 52.0, 4.0).unwrap();
    assert!(middle.hole && middle.dry_under.unwrap() > 0.0, "{middle:?}");
    // The land beside it is no hole, but whoever looks from close to its side
    // is not in the sea.
    let wall = shown(&world, 60.25, 4.0).unwrap();
    assert!(!wall.hole && wall.dry_under.unwrap() > 0.0, "{wall:?}");
    assert_eq!(triangles(&world), 0);

    // A canal joins them.
    let joined = Ground(dug(
        move |x, y| in_pit(x, y) || (30.0..44.5).contains(&x) && (2.0..6.0).contains(&y),
        (-5.0, 9.0),
    ));
    world.dug(&area(29.0, 45.0), [-6.0, 3.0], &joined);
    let mut fell = 0;
    for _ in 0..40 {
        world.step(&joined);
        fell = fell.max(triangles(&world));
    }
    assert!(fell > 0, "what runs down into it is not the sea yet");
    settle(&mut world, &joined, 6000);
    let full = shown(&world, 52.0, 4.0);
    assert!(full.is_none_or(|point| !point.hole && point.at[2].abs() < 0.05 && point.dry_under.is_none()));
    assert_eq!(triangles(&world), 0);
}

/// Some squares of it have no water and none beside them, and one has the sea
/// too: nothing moves in any.
#[test]
fn a_large_pit_stays_a_hole_in_the_sea() {
    let before = HeightField(coast);
    let (mut world, _) = at_sea(&before);
    let in_pit = |x: f64, y: f64| (44.0..96.0).contains(&x) && (0.0..48.0).contains(&y);
    let pit = Ground(dug(in_pit, (-5.0, 9.0)));
    let area = Area::Flat {
        min: [43.0, -1.0],
        max: [97.0, 49.0],
    };
    world.dug(&area, [-6.0, 3.0], &pit);
    for _ in 0..300 {
        world.step(&pit);
    }
    assert_eq!(world.stats().awake, 0);
    for world in [&world, &again(&world, &pit)] {
        for (x, y) in [(45.0, 2.0), (50.0, 2.0), (72.0, 24.0), (94.0, 46.0)] {
            let point = shown(world, x, y).expect("the sea's picture has it");
            assert!(point.hole && point.dry_under.unwrap() > 0.0, "{x}, {y}: {point:?}");
        }
    }
    // Filled in again nothing is left of it.
    world.dug(&area, [-6.0, 3.0], &before);
    for _ in 0..300 {
        world.step(&before);
    }
    assert!(shown(&world, 72.0, 24.0).is_none());
    assert_eq!(world.stats().tiles, 0);
}

#[test]
fn a_room_under_the_sea_is_dry_and_the_sea_goes_over_it() {
    let before = HeightField(coast);
    let (mut world, _) = at_sea(&before);
    let near = |x: f64, y: f64| (x - 4.0).abs() < 3.0 && y.abs() < 3.0;
    let mine = Ground(dug(near, (-16.0, -13.0)));
    world.dug(&square(4.0, 0.0), [-17.0, -12.0], &mine);
    world.step(&mine);
    let over = shown(&world, 4.0, 0.0).unwrap();
    assert_eq!((over.hole, over.at[2], over.dry_under), (false, 0.0, Some(-10.0)));
    // In its wall too, and not far from it.
    assert_eq!(shown(&world, 7.25, 0.0).unwrap().dry_under, Some(-10.0));
    assert_eq!(shown(&world, 12.0, 0.0).unwrap().dry_under, None);
}
