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
        // Lower water goes on into the ground under this column.
        let shown = |mut heights: Vec<f64>| {
            heights.retain(|height| *height > sample.floor - 0.1);
            heights
        };
        for (dx, dy) in [
            (0.2137, 0.1291),
            (-0.2137, 0.1291),
            (0.2137, -0.1291),
            (-0.2137, -0.1291),
        ] {
            let found = shown(over(near, middle[0] + dx * cell, middle[1] + dy * cell));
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

/// Triangles steeper than any ground here, as `[lowest, highest]`, near a
/// place.
fn falling(triangles: &[Triangle], x: [f64; 2], y: [f64; 2]) -> Vec<[f64; 2]> {
    let within = |[at_x, at_y, _]: &[f64; 3]| (x[0]..=x[1]).contains(at_x) && (y[0]..=y[1]).contains(at_y);
    triangles
        .iter()
        .filter(|triangle| triangle.iter().all(within))
        .map(|triangle| triangle.map(|corner| corner[2]))
        .map(|[a, b, c]| [a.min(b).min(c), a.max(b).max(c)])
        .filter(|[low, high]| high - low > 1.0)
        .collect()
}

#[test]
fn water_runs_to_the_lip_and_falls_as_a_sheet_from_there() {
    // A shelf 5 m over the ground beyond x = 0.
    let ground = HeightField(|x: f64, _: f64| {
        if x < -20.0 {
            9.0
        } else if x < 0.0 {
            5.0
        } else {
            0.0
        }
    });
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [-20.0, -10.0], [-1.0, 10.0], 6.0), &ground);
    for _ in 0..45 {
        world.step(&ground);
    }
    assert!(assert_covers(&world, [-40, -60], [60, 60]) > 1000);
    let triangles = triangles(&world);
    let lip = over(&triangles, -0.01, 0.1);
    assert!(
        lip.iter().any(|&height| height > 5.0),
        "it ends before the lip: {lip:?}"
    );
    let sheets = falling(&triangles, [-0.001, 0.126], [-0.5, 0.5]);
    assert!(!sheets.is_empty(), "nothing falls");
    for [low, high] in sheets {
        assert!(high > 5.0 && low < 1.0, "from {high} to {low}");
    }
    for corner in triangles.iter().flatten().filter(|corner| corner[2] > 1.0) {
        assert!(corner[0] < 1.0e-6, "{corner:?} hangs in front of the shelf");
    }
}

#[test]
fn water_leaves_a_cave_by_its_mouth_and_nowhere_beside_it() {
    // A pit, a hill with a tunnel 2 m wide through it, and a deeper valley.
    let ground = Ground(|x: f64, y: f64| {
        if x.abs() > 12.0 || y.abs() > 6.0 {
            return open(8.0);
        }
        match x {
            x if x < -4.0 => open(0.0),
            x if x >= 4.0 => open(-5.0),
            _ if y.abs() < 1.0 => vec![(1.0, 4.0), (6.0, f64::INFINITY)],
            _ => open(6.0),
        }
    });
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [-12.0, -6.0], [-4.0, 6.0], 2.5), &ground);
    world.transfer(
        End::Outside(WATER),
        place(-3.5, 0.0, 1.2, 0.4),
        Amount::from_m3(0.2),
        &ground,
    );
    let mut fell = 0;
    for step in 0..240 {
        world.step(&ground);
        if step % 20 != 0 {
            continue;
        }
        let triangles = triangles(&world);
        // In front of the hill, beside the mouth, there is water only below.
        for corner in triangles.iter().flatten().filter(|corner| corner[0] > 4.0 + 1.0e-6) {
            assert!(corner[2] < 1.0, "{corner:?} sticks out of the hill");
        }
        // Where the tunnel begins the water in it goes on from the pit's.
        if world
            .sample([-3.75, 0.25, 2.0])
            .is_some_and(|sample| sample.surface > 1.0)
        {
            for x in [-4.4, -4.1, -3.9, -3.6] {
                let found = over(&triangles, x, 0.1);
                assert!(
                    found.iter().any(|&height| height > 1.0 && height < 4.0),
                    "at {x}: {found:?}"
                );
            }
        }
        if world
            .sample([3.75, 0.25, 2.0])
            .is_some_and(|sample| sample.surface > 1.02)
        {
            let lip = over(&triangles, 3.99, 0.1);
            assert!(
                lip.iter().any(|&height| height > 1.0 && height < 4.0),
                "at the lip: {lip:?}"
            );
            let sheets = falling(&triangles, [3.999, 4.126], [-1.001, 1.001]);
            assert!(!sheets.is_empty(), "nothing falls from the mouth");
            fell += 1;
        }
    }
    assert!(fell > 2, "the tunnel ran {fell} times");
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
