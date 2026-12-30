//! Caves under a sea: which hold its water as the world begins, and what comes
//! of opening one or walling it off.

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

/// 10 m deep in the west, and land 5 m high from x = 60 on.
fn coast(x: f64) -> f64 {
    ((x - 50.0) * 0.5).clamp(-10.0, 5.0)
}

const TOP: f64 = f64::INFINITY;

/// A tunnel 3 m high along x, from `ends.0` to `ends.1`, under the coast, and
/// what is `else` of it at a place.
fn tunnel(ends: (f64, f64), shaft: impl Fn(f64) -> Option<(f64, f64)>) -> impl Fn(f64, f64) -> Vec<(f64, f64)> {
    move |x, y| {
        let bed = coast(x);
        if !(0.0..4.0).contains(&y) {
            return open(bed);
        }
        if let Some((low, high)) = shaft(x) {
            return if high >= bed {
                open(low)
            } else {
                vec![(low, high), (bed, TOP)]
            };
        }
        if (ends.0..ends.1).contains(&x) {
            return vec![(-18.0, -15.0), (bed, TOP)];
        }
        open(bed)
    }
}

fn at_sea(ground: &dyn Terrain) -> World {
    let mut world = world(Settings::default());
    world.add_body(sea(), ground);
    world
}

/// Looks at the world from a place for some steps.
fn look(world: &mut World, ground: &dyn Terrain, x: f64, z: f64, steps: usize) {
    world.see(&[[x, 2.0, z].into()], 40.0);
    step(world, ground, steps);
}

fn is_wet(world: &World, x: f64) -> bool {
    world.sample([x, 2.0, -17.0]).is_some()
}

/// The world as a saved game has it, with the level's sea.
fn reload(world: &World, ground: &dyn Terrain) -> World {
    let mut world = again(world, ground);
    if world.bodies().count() == 0 {
        world.add_body(sea(), ground);
    }
    world
}

/// Steps as the engine takes them, with the ground read before each.
fn step(world: &mut World, ground: &dyn Terrain, steps: usize) {
    for _ in 0..steps {
        if let Some(ahead) = world.ahead(&[]) {
            ahead.read(ground, || true);
        }
        world.step(ground);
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

#[test]
fn a_cave_has_the_sea_only_where_it_is_open_to_it() {
    let far = (-200.0, 100.0);
    let mouth = |low: f64, high: f64, at: f64| move |x: f64| (at..at + 2.0).contains(&x).then_some((low, high));
    let nothing = |_: f64| None;
    type Shaft = Box<dyn Fn(f64) -> Option<(f64, f64)>>;
    let cases: [(&str, Shaft, [bool; 2]); 5] = [
        ("sealed", Box::new(nothing), [false; 2]),
        (
            "open in the sea's bed, 200 m away",
            Box::new(mouth(-18.0, TOP, -199.0)),
            [true; 2],
        ),
        // It comes out of a cliff 2 m over the sea.
        (
            "open on land",
            Box::new(|x| {
                let climb = -18.0 + (x - 80.0);
                (x >= 80.0).then_some((climb.min(2.0), if x > 101.0 { TOP } else { climb.min(2.0) + 3.0 }))
            }),
            [false; 2],
        ),
        // A hump in the way, that is over the sea.
        (
            "behind a sill",
            Box::new(|x| match x {
                -199.0..-197.0 => Some((-18.0, TOP)),
                60.0..63.0 => Some((-18.0, 3.0)),
                63.0..66.0 => Some((0.5, 3.0)),
                66.0..68.0 => Some((-18.0, 3.0)),
                _ => None,
            }),
            [true, false],
        ),
        // The way over the hump is under water, by a hand.
        (
            "behind a lower sill",
            Box::new(|x| match x {
                -199.0..-197.0 => Some((-18.0, TOP)),
                60.0..63.0 => Some((-18.0, 3.0)),
                63.0..66.0 => Some((-0.1, 3.0)),
                66.0..68.0 => Some((-18.0, 3.0)),
                _ => None,
            }),
            [true; 2],
        ),
    ];
    for (name, shaft, wet) in cases {
        let ground = Ground(tunnel(far, shaft));
        for x in [20.0, 75.0] {
            let mut world = at_sea(&ground);
            // Whichever end is looked at first.
            for x in [x, 95.0 - x] {
                look(&mut world, &ground, x, -16.0, 40);
            }
            look(&mut world, &ground, 45.0, -16.0, 40);
            assert_eq!([20.0, 75.0].map(|x| is_wet(&world, x)), wet, "{name}, from {x}");
            // The sea is over it all the same, and nothing moves.
            assert_eq!(world.sample([20.0, 2.0, -5.0]).unwrap().surface, 0.0);
            assert_eq!(world.stats(), Stats::default(), "{name}");
            assert_eq!(world.changed_squares().count(), 0, "{name}");
            assert_exact(&world);
        }
    }
}

#[test]
fn a_dry_cave_costs_what_it_is_long_and_once() {
    let ground = Asked(Ground(tunnel((-1000.0, 100.0), |_| None)), Count::new(0));
    let mut world = at_sea(&ground);
    look(&mut world, &ground, 20.0, -16.0, 120);
    let asked = ground.1.take();
    // 1100 m of it, a square wide, and what is within 40 m.
    assert!((69..110).contains(&asked), "{asked}");
    assert!(!is_wet(&world, 20.0));
    look(&mut world, &ground, -300.0, -16.0, 40);
    assert!(!is_wet(&world, -300.0));
    assert!(ground.1.get() < 40, "{:?}", ground.1);
    // Nothing is asked of what is far over it.
    ground.1.take();
    look(&mut world, &ground, 600.0, 500.0, 40);
    assert_eq!(ground.1.get(), 0);
}

/// One without an end is taken to be open somewhere, wherever it is asked.
#[test]
fn a_cave_without_end_has_the_sea() {
    let ground = Ground(tunnel((-1.0e9, 1.0e9), |_| None));
    let mut world = at_sea(&ground);
    look(&mut world, &ground, 20.0, -16.0, 100);
    for x in [20.0, 5000.0] {
        look(&mut world, &ground, x, -16.0, 20);
        assert!(is_wet(&world, x));
    }
}

#[test]
fn a_wave_over_a_dry_cave_leaves_it_dry_and_rests() {
    let waves_over = |ends: (f64, f64)| {
        let ground = Ground(tunnel(ends, |_| None));
        let mut world = at_sea(&ground);
        let there = place(20.0, 5.0, 0.0, 3.0);
        world.transfer(End::Outside(WATER), there, Amount::from_m3(60.0), &ground);
        let (mut most, mut steps) = (0, 0);
        while world.stats().awake > 0 && steps < 6000 {
            world.step(&ground);
            steps += 1;
            assert!(ends.0 == ends.1 || !is_wet(&world, 20.0));
            most = most.max(world.stats().tiles);
        }
        let left = (world.stats(), world.changed_squares().count());
        println!("{ends:?}: at most {most} tiles in {steps} steps, then {left:?}");
        assert_exact(&world);
        most
    };
    let (rock, cave) = (waves_over((0.0, 0.0)), waves_over((-60.0, 100.0)));
    assert!(cave <= rock + 4, "{cave} for {rock}");
}

/// From x = -20 on the tunnel is dug on to a shaft in the sea's bed.
fn opened(x: f64) -> Option<(f64, f64)> {
    match x {
        -22.0..-20.0 => Some((-18.0, TOP)),
        -20.0..0.0 => Some((-18.0, -15.0)),
        _ => None,
    }
}

const OPENING: Area = Area::Flat {
    min: [-23.0, -1.0],
    max: [0.0, 5.0],
};

#[test]
fn a_cave_that_is_opened_fills_from_there() {
    let ends = (0.0, 48.0);
    for (looked, saved) in [(false, false), (true, false), (false, true)] {
        let closed = Ground(tunnel(ends, |_| None));
        let mut world = at_sea(&closed);
        if looked {
            look(&mut world, &closed, 30.0, -16.0, 40);
            assert!(!is_wet(&world, 30.0));
        }
        let ground = Ground(tunnel(ends, opened));
        world.dug(&OPENING, [-19.0, -9.0], &ground);
        world.step(&ground);
        if saved {
            world = reload(&world, &ground);
        }
        // The far end is dry, whoever looks there first.
        look(&mut world, &ground, 44.0, -16.0, 5);
        assert!(!is_wet(&world, 44.0), "looked: {looked}, saved: {saved}");
        assert_exact(&world);
        let mut filled = None;
        for n in 0..20_000 {
            world.step(&ground);
            if n % 500 == 0 {
                assert_exact(&world);
            }
            if world.stats().awake == 0 {
                filled = Some(n);
                break;
            }
        }
        let filled = filled.expect("it comes to rest");
        println!("full after {} s", filled / 30);
        for x in [2.0, 30.0, 44.0, 47.0] {
            let sample = world.sample([x, 2.0, -17.0]).unwrap_or_else(|| panic!("dry at {x}"));
            assert!(
                sample.surface.abs() < 0.05 || sample.surface == -15.0,
                "{x}: {sample:?}"
            );
        }
        // Then it is the sea's, and takes no more than any part of it.
        assert_eq!(world.stats().tiles, 0, "{:?}", world.stats());
        let mut bytes = Vec::new();
        for (key, _) in world.changed_squares() {
            world.saved_square(key).unwrap().write(&mut bytes);
        }
        assert!(bytes.len() < 1000, "{}", bytes.len());
        let mut world = reload(&world, &ground);
        look(&mut world, &ground, 30.0, -16.0, 1100);
        assert!(is_wet(&world, 30.0));
        assert_exact(&world);
    }
}

#[test]
fn a_cave_that_is_walled_off_keeps_its_water() {
    let ends = (0.0, 100.0);
    let ground = Ground(tunnel(ends, opened));
    let mut world = at_sea(&ground);
    look(&mut world, &ground, 50.0, -16.0, 40);
    assert!(is_wet(&world, 50.0));
    // The tunnel ends at x = 0 now.
    let walled = Ground(tunnel(ends, |x| opened(x).map(|_| (-10.0, TOP))));
    world.dug(&OPENING, [-19.0, -9.0], &walled);
    look(&mut world, &walled, 3000.0, -16.0, 1100);
    let mut world = reload(&world, &walled);
    look(&mut world, &walled, 50.0, -16.0, 40);
    assert!(is_wet(&world, 50.0), "nothing took it away");
    assert_exact(&world);
}

/// A wall between two caves goes, one of them the sea's.
#[test]
fn a_wall_that_goes_inside_a_square_lets_the_water_through() {
    let shaft = |wall: bool| {
        move |x: f64| match x {
            -60.0..-58.0 => Some((-18.0, TOP)),
            5.0..6.0 if wall => Some((coast(x), TOP)),
            _ => None,
        }
    };
    let before = Ground(tunnel((-60.0, 40.0), shaft(true)));
    let after = Ground(tunnel((-60.0, 40.0), shaft(false)));
    let mut world = at_sea(&before);
    look(&mut world, &before, 0.0, -16.0, 40);
    assert_eq!([is_wet(&world, 2.0), is_wet(&world, 9.0)], [true, false]);
    let wall = Area::Flat {
        min: [5.0, 0.0],
        max: [6.0, 4.0],
    };
    world.dug(&wall, [-18.0, -15.0], &after);
    world.step(&after);
    assert_eq!([is_wet(&world, 2.0), is_wet(&world, 35.0)], [true, false]);
    step(&mut world, &after, 4000);
    assert!(is_wet(&world, 35.0));
    assert_exact(&world);
}

/// Who joins a game is told what was opened, and not of caves nobody changed.
#[test]
fn another_world_is_told_which_caves_were_dry() {
    let closed = Ground(tunnel((0.0, 100.0), |_| None));
    let ground = Ground(tunnel((0.0, 100.0), opened));
    let mut first = at_sea(&closed);
    look(&mut first, &closed, 50.0, -16.0, 40);
    first.dug(&OPENING, [-19.0, -9.0], &ground);
    step(&mut first, &ground, 30);
    let mut second = at_sea(&ground);
    let told: Vec<_> = first
        .changed_squares()
        .map(|(key, _)| (key, first.saved_square(key)))
        .collect();
    assert!(told.len() < 20, "{}", told.len());
    second.put_squares(told.clone(), &ground);
    assert!(
        told.iter()
            .all(|(key, square)| second.off(*key, square.as_ref()) < 0.01)
    );
    look(&mut second, &ground, 90.0, -16.0, 5);
    assert!(!is_wet(&second, 90.0));
    assert_exact(&second);
    // It is told that all is as it was.
    second.put_squares(told.iter().map(|(key, _)| (*key, None)), &closed);
    assert!(told.iter().all(|(key, _)| second.off(*key, None) == 0.0));
}

/// Water that was placed in a cave is there.
#[test]
fn a_lake_in_a_cave_is_a_lake() {
    let ground = Ground(tunnel((60.0, 100.0), |_| None));
    let lake = BodySpec {
        area: Area::Flat {
            min: [58.0, -2.0],
            max: [102.0, 6.0],
        },
        bottom: -20.0,
        level: -16.5,
        supply: Supply::Sea,
        ..pool(WATER, [0.0; 2], [0.0; 2], 0.0)
    };
    let mut world = world(Settings::default());
    world.add_body(lake, &ground);
    look(&mut world, &ground, 80.0, -16.0, 10);
    assert_eq!(world.sample([80.0, 2.0, -17.0]).unwrap().surface, -16.5);
}

#[test]
fn a_dry_cave_is_dry_in_the_seas_picture() {
    let ground = Ground(tunnel((0.0, 100.0), |_| None));
    let mut world = at_sea(&ground);
    look(&mut world, &ground, 20.0, -16.0, 40);
    let shown = |world: &World, x: f64| {
        let key = TileKey::of(Cell::from([(x * 2.0).floor() as i32, 4]));
        let change = world.changes(key, &Frame::over([0.0; 3]))?;
        let near = |point: &&SeaPoint| (point.at[0] - x as f32).abs() < 0.3 && (point.at[1] - 2.0).abs() < 0.3;
        change.points.iter().find(near).copied()
    };
    // Under the sea up to its bed, and under land all the way up.
    let under_sea = shown(&world, 20.0).unwrap();
    assert_eq!(
        (under_sea.hole, under_sea.at[2], under_sea.dry_under),
        (false, 0.0, Some(-10.0))
    );
    assert!(shown(&world, 55.0).unwrap().dry_under.unwrap() > 0.0);
    assert!(world.squares_to_show().count() > 0);
    assert_eq!(world.stats(), Stats::default());
    // From far away there is nothing to see of it.
    let revision = world.revision();
    look(&mut world, &ground, 600.0, -16.0, 1);
    assert!(shown(&world, 20.0).is_none() && world.revision() != revision);
}

/// A ring of cave round a planet's corner, over three faces, with or without a
/// way up.
#[test]
fn a_cave_on_a_ball_goes_over_its_sides() {
    const ID: BallId = BallId(1);
    struct Round {
        ball: Ball,
        is_open: bool,
    }
    impl Terrain for Round {
        fn columns(&self, area: CellRect, _: CellSize, out: &mut Columns) -> bool {
            for cell in area.cells() {
                let way = self.ball.way_of(cell);
                let along = way.iter().sum::<f64>() / 3f64.sqrt();
                let away = along.clamp(-1.0, 1.0).acos() * self.ball.radius;
                let in_ring = (40.0..46.0).contains(&away);
                let spans = |spans: &[(f64, f64)]| {
                    let span = |&(floor, ceiling): &(f64, f64)| Span {
                        floor: depth(floor),
                        ceiling: if ceiling == TOP { SOLID } else { depth(ceiling) },
                    };
                    spans.iter().map(span).collect::<Vec<_>>()
                };
                out.push(match in_ring {
                    true if self.is_open && way[0] > way[1] && way[0] > way[2] && (way[1] - way[2]).abs() < 0.01 => {
                        spans(&[(-18.0, TOP)])
                    }
                    true => spans(&[(-18.0, -15.0), (-10.0, TOP)]),
                    false => spans(&[(-10.0, TOP)]),
                });
            }
            true
        }
    }
    for is_open in [false, true] {
        let mut world = world(Settings::default());
        world.set_ball(ID, 300.0, 9.81);
        let ground = Round {
            ball: *world.ball(ID).unwrap(),
            is_open,
        };
        world.add_body(
            BodySpec {
                area: Area::whole(ID),
                ..sea()
            },
            &ground,
        );
        // Around the corner from the opening.
        let turn = 43.0f64 / 300.0;
        let out = [1.0 / 3f64.sqrt(); 3];
        let side = [-2.0, 1.0, 1.0].map(|part: f64| part / 6f64.sqrt());
        let point = [0, 1, 2].map(|k| (out[k] * turn.cos() + side[k] * turn.sin()) * (300.0 - 17.0));
        let spot = ground.ball.spot(ID, point);
        world.see(&[spot], 30.0);
        for _ in 0..40 {
            world.step(&ground);
        }
        assert_eq!(world.sample(spot).is_some(), is_open);
    }
}

/// Whoever swims or floats asks where nothing moves, on a server too, where
/// nobody looks.
#[test]
fn who_asks_about_a_cave_is_told_from_the_next_steps_on() {
    let ground = Asked(Ground(tunnel((60.0, 100.0), |_| None)), Count::new(0));
    let mut world = at_sea(&ground);
    step(&mut world, &ground, 5);
    assert_eq!(ground.1.get(), 0, "nobody asked");
    assert!(is_wet(&world, 80.0), "nobody looked");
    step(&mut world, &ground, 6);
    assert!(!is_wet(&world, 80.0));
    let once = ground.1.get();
    // It is looked at once, however often somebody asks.
    for _ in 0..1000 {
        assert!(!is_wet(&world, 80.0));
        step(&mut world, &ground, 1);
    }
    assert_eq!(ground.1.get(), once);
    step(&mut world, &ground, 25_000);
    assert!(is_wet(&world, 80.0), "nobody asks any more, so it was forgotten");
    assert_eq!(world.stats().tiles, 0);
}

/// Whoever does not read the ground before the steps has no more than a square
/// of it read in one, and gets there too.
#[test]
fn a_step_does_not_wait_for_the_ground_of_a_long_cave() {
    let ground = Asked(Ground(tunnel((60.0, 460.0), |_| None)), Count::new(0));
    let mut world = at_sea(&ground);
    world.see(&[[80.0, 2.0, -17.0].into()], 40.0);
    let mut steps = 0;
    while is_wet(&world, 80.0) {
        let before = ground.1.get();
        world.step(&ground);
        assert!(ground.1.get() <= before + 1);
        steps += 1;
        assert!(steps < 200);
    }
    assert!(steps > 20, "{steps}");
}
