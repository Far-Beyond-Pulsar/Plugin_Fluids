//! What a host's frame times do to the water: short, long, uneven and absurd
//! ones, with water that is still on the move.

mod common;
use common::*;
use fluids_sim::*;

const HIGH: f64 = 1.0;

/// A walled basin 20 m by 4 m with its floor at 0.
fn basin() -> Ground<impl Fn(f64, f64) -> Vec<(f64, f64)>> {
    Ground(|x: f64, y: f64| {
        if (0.0..20.0).contains(&x) && (0.0..4.0).contains(&y) {
            open(0.0)
        } else {
            vec![]
        }
    })
}

/// Water 1 m deep in one half of the basin and 0.2 m in the other, so that a
/// wave runs as soon as time does.
fn dam() -> World {
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [0.0, 0.0], [10.0, 4.0], HIGH), &basin());
    world.add_body(pool(WATER, [10.0, 0.0], [20.0, 4.0], 0.2), &basin());
    world
}

fn heights(world: &World) -> Vec<f64> {
    (0..20).map(|x| surface(world, f64::from(x) + 0.5, 2.0, 0.1)).collect()
}

/// The surface stays between the floor and a little over the highest water
/// there was, and the accounts stay exact.
#[track_caller]
fn assert_bounded(world: &World) {
    assert_exact(world);
    for (x, height) in heights(world).into_iter().enumerate() {
        // A column that ran dry has no surface.
        assert!(
            height == f64::NEG_INFINITY || (0.0..HIGH + 0.25).contains(&height),
            "the surface is at {height} m, {x} m along, after {} steps",
            world.steps_taken()
        );
    }
}

#[test]
fn uneven_and_long_frames_keep_the_water_in_bounds() {
    let terrain = basin();
    let mut world = dam();
    let most = world.settings().most_steps;
    let step = 1.0 / f64::from(world.settings().steps_per_second);
    let frames = [1.0 / 240.0, 1.0 / 30.0, 0.0, 0.5, 1.0 / 60.0, 10.0, -1.0, 3600.0];
    for round in 0..40 {
        for seconds in frames {
            let taken = world.advance(seconds, &terrain);
            assert!(taken <= most, "{taken} steps for {seconds} s, round {round}");
            let wait = world.until_next_step();
            assert!((0.0..=step).contains(&wait), "{wait}");
            assert_bounded(&world);
        }
    }
    // A clock that is broken is no reason to run more.
    for seconds in [f64::NAN, f64::INFINITY] {
        assert!(world.advance(seconds, &terrain) <= most);
        assert_bounded(&world);
    }
}

/// A hitch is not caught up on in the frames that follow it.
#[test]
fn a_long_hitch_is_dropped() {
    let terrain = basin();
    let mut world = dam();
    let most = world.settings().most_steps;
    let step = 1.0 / f64::from(world.settings().steps_per_second);
    assert_eq!(world.advance(30.0, &terrain), most);
    assert!(world.advance(step * 1.5, &terrain) <= 1);
}

#[test]
fn a_world_made_again_begins_as_the_first_did() {
    let terrain = basin();
    let first = dam();
    let mut played = dam();
    for _ in 0..200 {
        played.advance(1.0 / 30.0, &terrain);
    }
    assert_ne!(heights(&played), heights(&first), "nothing moved");
    assert_eq!(heights(&dam()), heights(&first));
    assert_eq!(dam().steps_taken(), 0);
}
