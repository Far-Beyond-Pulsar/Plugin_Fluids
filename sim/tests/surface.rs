//! The triangles of the free surface: every wet column is under them, once,
//! whatever square, tile or body it is in.

mod common;
use std::collections::HashMap;

use common::*;
use fluids_sim::*;

const ORIGIN: [f64; 3] = [10.0, -3.0, 2.0];

type Triangle = [[f64; 3]; 3];

fn triangles(world: &World) -> Vec<Triangle> {
    let mut out = Vec::new();
    for key in world.squares_in_use() {
        for patch in world.patches(key, ORIGIN) {
            for corners in patch.triangles {
                out.push(corners.map(|corner| {
                    let [x, y, z, _] = patch.vertices[corner as usize].map(f64::from);
                    [x + ORIGIN[0], y + ORIGIN[1], z + ORIGIN[2]]
                }));
            }
        }
    }
    out
}

/// Heights of the triangles over a point.
fn over<'a>(triangles: impl IntoIterator<Item = &'a Triangle>, x: f64, y: f64) -> Vec<f64> {
    let mut heights = Vec::new();
    for [a, b, c] in triangles {
        let side = |p: &[f64; 3], q: &[f64; 3]| (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0]);
        let (u, v, w) = (side(b, c), side(c, a), side(a, b));
        if u >= 0.0 && v >= 0.0 && w >= 0.0 {
            heights.push((u * a[2] + v * b[2] + w * c[2]) / (u + v + w));
        }
    }
    heights
}

/// Checks points inside the wet columns, off the lines the quads may overlap
/// along.
#[track_caller]
fn assert_covers(world: &World, min: [i32; 2], max: [i32; 2]) -> usize {
    let triangles = triangles(world);
    for [a, b, c] in &triangles {
        let up = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        assert!(up > 0.0, "a triangle faces down: {a:?} {b:?} {c:?}");
    }
    let cell = world.settings().cell.metres();
    // By the column they may be over, to look at a few for each point.
    let mut near: HashMap<[i32; 2], Vec<Triangle>> = HashMap::new();
    for triangle in &triangles {
        let range = |axis: usize| {
            let along = triangle.map(|corner| (corner[axis] / cell).floor() as i32);
            along.iter().copied().min().unwrap()..=along.iter().copied().max().unwrap()
        };
        for j in range(1) {
            range(0).for_each(|i| near.entry([i, j]).or_default().push(*triangle));
        }
    }
    let mut wet = 0;
    for (i, j) in (min[1]..max[1]).flat_map(|j| (min[0]..max[0]).map(move |i| (i, j))) {
        let middle = [i, j].map(|index| (f64::from(index) + 0.5) * cell);
        let Some(sample) = world.sample([middle[0], middle[1], 1000.0]) else {
            continue;
        };
        wet += 1;
        let near = near.get(&[i, j]).map_or(&[][..], Vec::as_slice);
        for (dx, dy) in [
            (0.2137, 0.1291),
            (-0.2137, 0.1291),
            (0.2137, -0.1291),
            (-0.2137, -0.1291),
        ] {
            let found = over(near, middle[0] + dx * cell, middle[1] + dy * cell);
            assert_eq!(
                found.len(),
                1,
                "over column {i} {j}, surface {}: {found:?}",
                sample.surface
            );
        }
        // Next to its middle the triangles are at the column's surface.
        let found = over(near, middle[0] + 1.0e-5, middle[1] + 2.0e-5);
        assert!(
            found.iter().any(|height| (height - sample.surface).abs() < 1.0e-2),
            "column {i} {j} stands at {}, drawn at {found:?}",
            sample.surface
        );
    }
    wet
}

#[test]
fn a_pond_at_rest_is_a_few_large_triangles() {
    let ground = HeightField(|x: f64, y: f64| if (x - 5.0).hypot(y + 3.0) < 60.0 { -2.0 } else { 1.0 });
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [-70.0; 2], [80.0; 2], 0.0), &ground);
    let wet = assert_covers(&world, [-150; 2], [150; 2]);
    let count = triangles(&world).len();
    assert!(count < wet / 10, "{count} triangles for {wet} columns");
}

#[test]
fn a_splash_and_the_pond_around_it_join_without_a_hole() {
    let ground = HeightField(|x: f64, y: f64| (x / 25.0).powi(2) + (y / 25.0).powi(2) - 3.0 + 0.4 * noise(x, y));
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [-60.0; 2], [60.0; 2], 0.0), &ground);
    world.transfer(
        End::Outside(WATER),
        place(3.0, -2.0, 0.0, 3.0),
        Amount::from_m3(60.0),
        &ground,
    );
    let (mut tiles, mut rests) = (0, 0);
    for step in 0..150 {
        world.step(&ground);
        if step % 30 == 0 {
            assert_covers(&world, [-100; 2], [100; 2]);
        }
        tiles = tiles.max(world.stats().tiles);
        rests = rests.max(world.stats().squares_at_rest);
    }
    assert!(tiles > 4 && rests > 4, "{tiles} tiles, {rests} squares");
}

#[test]
fn a_front_ends_on_the_ground_it_runs_over() {
    let ground = HeightField(|x: f64, _: f64| if x < -30.0 { 9.0 } else { x * -0.02 });
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [-30.0, -20.0], [0.0, 20.0], 3.0), &ground);
    for _ in 0..40 {
        world.step(&ground);
    }
    assert!(assert_covers(&world, [-80, -80], [120, 80]) > 1000);
    for corner in triangles(&world).into_iter().flatten() {
        let under = (ground.0)(corner[0], corner[1]) - corner[2];
        assert!(
            under < 0.02 || corner[0] < -29.0,
            "{corner:?} is {under} m under the ground"
        );
    }
}

#[test]
fn a_river_under_a_bridge_is_drawn_under_it() {
    // A flat floor, with a slab over a part of it that holds a puddle.
    let ground = Ground(|x: f64, y: f64| {
        if x.abs() > 20.0 || y.abs() > 20.0 {
            return open(8.0);
        }
        if x.abs() < 5.0 {
            return vec![(0.0, 3.0), (4.0, f64::INFINITY)];
        }
        open(0.0)
    });
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [-20.0; 2], [20.0; 2], 1.0), &ground);
    for _ in 0..10 {
        world.step(&ground);
    }
    let triangles = triangles(&world);
    for x in [-15.3, -4.7, 0.3, 4.6, 14.8] {
        let found = over(&triangles, x, 3.3);
        assert!(
            found.iter().any(|height| (height - 1.0).abs() < 0.1),
            "at {x}: {found:?}"
        );
    }
}

#[test]
fn a_stamp_changes_with_what_is_drawn_and_only_then() {
    let ground = HeightField(|x: f64, y: f64| if x.hypot(y) < 60.0 { -2.0 } else { 1.0 });
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [-70.0; 2], [70.0; 2], 0.0), &ground);
    let look = |world: &World| {
        let mut all: Vec<_> = world.squares_in_use().collect();
        all.sort_unstable();
        all.into_iter()
            .map(|key| (key, world.stamp(key), world.patches(key, ORIGIN)))
            .collect::<Vec<_>>()
    };
    let (mut before, revision) = (look(&world), world.revision());
    world.step(&ground);
    assert_eq!(world.revision(), revision, "nothing moves in a pond at rest");
    world.transfer(
        place(1.0, 1.0, -1.0, 2.0),
        End::Outside(WATER),
        Amount::from_m3(8.0),
        &ground,
    );
    for _ in 0..60 {
        world.step(&ground);
        let after = look(&world);
        for (key, stamp, patches) in &after {
            let old = before.iter().find(|(other, ..)| other == key);
            if let Some((_, old_stamp, old_patches)) = old
                && stamp == old_stamp
            {
                assert!(patches == old_patches, "{key:?} changed under its stamp");
            }
        }
        before = after;
    }
    assert!(world.revision() > revision);
}
