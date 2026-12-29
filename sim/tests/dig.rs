//! Digging and building: the ground changes and the fluid follows.

mod common;
use std::cell::Cell;

use common::*;
use fluids_sim::*;

/// A pond 20 m across and 2 m deep on a plateau at 0 m, beside a valley floor
/// at -6 m that starts at x = 40. `dug` opens a channel 2 m wide between them,
/// 3 m deep.
fn plateau(x: f64, y: f64, dug: f64) -> f64 {
    let pond = (x - 16.0).hypot(y - 16.0) < 10.0;
    let channel = (15.0..17.0).contains(&y) && (20.0..40.0).contains(&x) && x < dug;
    if x >= 40.0 {
        -6.0
    } else if pond || channel {
        -2.0 - if channel { 1.0 } else { 0.0 }
    } else {
        0.0
    }
}

#[test]
fn a_dug_channel_drains_the_pond() {
    let dug = Cell::new(0.0);
    let ground = Ground(|x: f64, y: f64| {
        // A 60 x 32 m box of solid around it all keeps the water in the valley.
        if (0.0..72.0).contains(&x) && (0.0..32.0).contains(&y) {
            open(plateau(x, y, dug.get()))
        } else {
            vec![]
        }
    });
    let mut world = world(Settings::default());
    let pond = world.add_body(pool(WATER, [2.0, 2.0], [30.0, 30.0], -0.5), &ground);
    let start = world.body_contents(pond).expect("made").total();
    for _ in 0..30 {
        world.step(&ground);
    }
    assert_eq!(world.stats().tiles, 0, "nothing moves before the dig");
    // The player digs a metre at a time, from the pond outwards.
    for metre in 21..=40 {
        dug.set(f64::from(metre));
        world.terrain_changed(
            &Area::Flat {
                min: [f64::from(metre) - 1.0, 15.0],
                max: [f64::from(metre), 17.0],
            },
            &ground,
        );
        for _ in 0..10 {
            world.step(&ground);
        }
        assert_exact(&world);
    }
    let steps = settle(&mut world, &ground, 60_000);
    let left = surface(&world, 16.0, 16.0, 0.0);
    let valley = surface(&world, 60.0, 16.0, -6.0);
    println!(
        "asleep after {steps} steps: {:?}, pond {left}, valley {valley}",
        world.stats()
    );
    assert!(left < -1.9, "the pond's floor is above the channel's: {left}");
    // 32 x 32 m of valley takes the pond.
    let expected = -6.0 + (start - world.ledger().soaked.total()).m3() / (32.0 * 32.0);
    assert!((valley - expected).abs() < 0.03, "{valley} for {expected}");
    assert_exact(&world);
}

#[test]
fn filling_a_pond_with_earth_pushes_the_water_out_and_loses_none() {
    let filled = Cell::new(false);
    let ground = HeightField(|x: f64, y: f64| {
        let r = (x - 16.0).hypot(y - 16.0);
        if r < 10.0 && !(filled.get() && x > 16.0) {
            -2.0
        } else {
            0.0
        }
    });
    let mut world = world(Settings {
        soak: 0.0,
        ..Settings::default()
    });
    let pond = world.add_body(pool(WATER, [0.0, 0.0], [32.0, 32.0], -0.2), &ground);
    let start = world.body_contents(pond).expect("made").total();
    filled.set(true);
    world.terrain_changed(
        &Area::Flat {
            min: [16.0, 6.0],
            max: [26.0, 26.0],
        },
        &ground,
    );
    assert_exact(&world);
    for _ in 0..600 {
        world.step(&ground);
    }
    assert_exact(&world);
    assert_eq!(world.ledger().buried.total(), Amount::ZERO);
    let held: Amount = world.body_contents(pond).map_or(Amount::ZERO, Contents::total);
    let running = world.in_tiles();
    assert_eq!(held + running, start);
}

#[test]
fn an_edit_that_changes_nothing_wakes_nothing() {
    let ground = HeightField(|x: f64, y: f64| if (x - 16.0).hypot(y - 16.0) < 10.0 { -2.0 } else { 0.0 });
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [0.0, 0.0], [32.0, 32.0], -0.2), &ground);
    world.terrain_changed(
        &Area::Flat {
            min: [-50.0; 2],
            max: [150.0; 2],
        },
        &ground,
    );
    assert_eq!(world.stats().tiles, 0);
}

#[test]
fn a_body_waits_for_ground_it_does_not_know() {
    struct Loading(Cell<bool>);
    impl Terrain for Loading {
        fn columns(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool {
            self.0.get()
                && HeightField(|x: f64, _| if x.rem_euclid(30.0) < 20.0 { -1.0 } else { 1.0 }).columns(area, cell, out)
        }
    }
    let ground = Loading(Cell::new(false));
    let mut world = world(Settings::default());
    let pond = world.add_body(pool(WATER, [0.0, 0.0], [20.0, 20.0], 0.0), &ground);
    assert_eq!(world.stats().squares_at_rest, 0);
    ground.0.set(true);
    world.terrain_changed(
        &Area::Flat {
            min: [0.0; 2],
            max: [32.0; 2],
        },
        &ground,
    );
    let held = world.body_contents(pond).expect("made").total();
    assert!(held > Amount::ZERO || world.stats().tiles > 0);
    assert_exact(&world);
}

#[test]
fn a_change_of_everything_costs_what_the_world_holds() {
    let loaded = Cell::new(false);
    let ground = Loading(&loaded);
    let mut world = world(Settings::default());
    let pond = world.add_body(pool(WATER, [0.0, 0.0], [32.0, 32.0], 1.0), &ground);
    assert_eq!(world.level(pond), Some(1.0));
    assert!(world.body_contents(pond).expect("made").is_empty(), "it waits");
    loaded.set(true);
    // Every cell there can be: walking them would never end.
    let everywhere = &Area::PLANE;
    world.terrain_changed(everywhere, &ground);
    let volume = world.body_contents(pond).expect("made").total().m3();
    assert!((volume - 1024.0).abs() < 1.0e-6, "{volume}");
    world.terrain_changed(everywhere, &ground);
    assert_eq!(world.stats().tiles, 0, "ground that is the same disturbs nothing");
    assert_exact(&world);
}

/// A player who digs a shore the waves are at: water comes and goes, and the
/// ground is asked for what the spade changed.
#[test]
fn digging_a_shore_reads_what_was_dug() {
    let (dug, asked) = (Cell::new(0), Cell::new(0));
    let ground = Ground(|x: f64, y: f64| {
        asked.set(asked.get() + 1);
        let pit = (0..dug.get()).any(|n| (x - 0.5 * f64::from(n)).hypot(y - 8.0) < 1.0);
        open(x * 0.1 - if pit { 1.0 } else { 0.0 })
    });
    let mut world = world(Settings::default());
    world.add_body(
        BodySpec {
            area: Area::PLANE,
            supply: Supply::Sea,
            ..pool(WATER, [0.0; 2], [1.0; 2], 0.0)
        },
        &ground,
    );
    let mut most = 0;
    for n in 0..60 {
        dug.set(n + 1);
        let x = 0.5 * f64::from(n);
        let area = Area::Flat {
            min: [x - 1.0, 7.0],
            max: [x + 1.0, 9.0],
        };
        world.dug(&area, [x * 0.1 - 1.1, x * 0.1 + 0.1], &ground);
        for _ in 0..20 {
            world.step(&ground);
        }
        // The first find squares nobody read.
        let read = asked.take();
        most = most.max(if n < 10 { 0 } else { read });
        assert_exact(&world);
    }
    println!("{most} columns at most, {:?}", world.stats());
    // Two new squares and their rings at a time, and not what is there.
    assert!(most <= 3 * 34 * 34, "{most}");
}

/// Flat ground at 0 m, walled in at 32 x 32 m, unknown until it is loaded.
struct Loading<'a>(&'a Cell<bool>);

impl Terrain for Loading<'_> {
    fn columns(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool {
        let inside = |v: f64| (0.0..32.0).contains(&v);
        for_each_centre(area, cell, |x, y| {
            out.push((inside(x) && inside(y)).then(|| Span::open(0)));
        });
        self.0.get()
    }
}
