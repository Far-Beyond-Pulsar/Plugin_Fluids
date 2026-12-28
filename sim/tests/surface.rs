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
        for patch in world.patches(key, &Frame::over(ORIGIN), Style::Smooth) {
            for corners in patch.triangles {
                out.push(corners.map(|corner| {
                    let [x, y, z] = patch.vertices[corner as usize].at.map(f64::from);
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
        // The sides of a falling sheet stand upright.
        assert!(up > -1.0e-9, "a triangle faces down: {a:?} {b:?} {c:?}");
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
        // Water that falls on this column arcs over it.
        let under_a_fall = (0..9).any(|beside| {
            let at = [beside % 3, beside / 3].map(|step| f64::from(step - 1) * cell);
            let beside = world.sample([middle[0] + at[0], middle[1] + at[1], 1000.0]);
            beside.is_some_and(|beside| beside.floor - sample.surface > 1.5 * cell)
        });
        // Lower water goes on into the ground under this column.
        let shown = |mut heights: Vec<f64>| {
            heights.retain(|height| *height > sample.floor - 0.1);
            if under_a_fall {
                heights.retain(|height| *height < sample.surface + 0.05);
                heights.truncate(1);
            }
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
        .filter(|[low, high]| high - low > 0.25)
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
    let sheets = falling(&triangles, [-0.001, 0.5], [-0.5, 0.5]);
    assert!(!sheets.is_empty(), "nothing falls");
    let (low, high) = sheets.iter().fold((9.0f64, 0.0f64), |(low, high), sheet| {
        (low.min(sheet[0]), high.max(sheet[1]))
    });
    assert!(high > 5.0 && low < 1.0, "from {high} to {low}");
    // It arcs out over the column it falls on, and has a front and a back.
    for corner in triangles.iter().flatten().filter(|corner| corner[2] > 1.0) {
        assert!(corner[0] < 0.5, "{corner:?} hangs in front of the shelf");
    }
    let halfway: Vec<f64> = triangles
        .iter()
        .flatten()
        .filter(|corner| (2.0..5.0).contains(&corner[2]) && corner[1].abs() < 0.5)
        .map(|corner| corner[0])
        .collect();
    let [back, front] = [f64::min, f64::max].map(|most| halfway.iter().copied().reduce(most).unwrap());
    assert!(back > 0.0 && front - back > 0.02, "from {back} to {front}");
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
        let beside = |corner: &&[f64; 3]| corner[0] > 4.0 + 1.0e-6 && corner[1].abs() > 1.0 + 1.0e-6;
        for corner in triangles.iter().flatten().filter(beside) {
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
            let sheets = falling(&triangles, [3.999, 4.5], [-1.001, 1.001]);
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
            .map(|key| {
                (
                    key,
                    world.stamp(key),
                    world.patches(key, &Frame::over(ORIGIN), Style::Smooth),
                )
            })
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

/// Every vertex, with the square and layer it is in.
fn vertices(world: &World) -> Vec<Vertex> {
    let patches = world
        .squares_in_use()
        .flat_map(|key| world.patches(key, &Frame::over(ORIGIN), Style::Smooth));
    patches.flat_map(|patch| patch.vertices).collect()
}

/// By the place along the ground, to the bit.
fn by_place(vertices: &[Vertex]) -> HashMap<[u32; 2], Vec<Vertex>> {
    let mut places = HashMap::<_, Vec<_>>::new();
    for vertex in vertices {
        let place = [vertex.at[0].to_bits(), vertex.at[1].to_bits()];
        places.entry(place).or_default().push(*vertex);
    }
    places
}

/// A pool let go at one end of a level basin, over four squares.
fn let_go() -> (World, impl Terrain) {
    let ground = HeightField(|x: f64, y: f64| if x.abs() < 24.0 && y.abs() < 12.0 { 0.0 } else { 9.0 });
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [-24.0, -12.0], [-6.0, 12.0], 2.0), &ground);
    (world, ground)
}

#[test]
fn a_vertex_tells_where_the_surface_was_a_step_ago() {
    let (mut world, ground) = let_go();
    (0..20).for_each(|_| world.step(&ground));
    let before = by_place(&vertices(&world));
    world.step(&ground);
    let second = 1.0 / world.settings().steps_per_second as f32;
    let (mut compared, mut most) = (0, 0.0f32);
    for (place, now) in by_place(&vertices(&world)) {
        let Some(old) = before.get(&place).map(|there| there[0]) else {
            continue;
        };
        let new = now[0];
        if old.depth.min(new.depth) < 0.05 {
            continue;
        }
        let glided = new.at[2] - new.rise * second;
        assert!((glided - old.at[2]).abs() < 1.0e-4, "{old:?} became {new:?}");
        compared += 1;
        most = most.max((new.at[2] - old.at[2]).abs());
    }
    assert!(
        compared > 1000 && most > 0.02,
        "{compared} vertices moved {most} m at most"
    );
}

#[test]
fn squares_agree_on_the_motion_where_they_meet() {
    let (mut world, ground) = let_go();
    (0..20).for_each(|_| world.step(&ground));
    let mut shared = 0;
    for there in by_place(&vertices(&world)).into_values() {
        for other in &there[1..] {
            if there[0].depth > 0.0 && other.depth > 0.0 {
                assert_eq!(there[0], *other);
                shared += 1;
            }
        }
    }
    assert!(shared > 50, "{shared} vertices on the squares' sides");
}

#[test]
fn the_motion_is_that_of_the_flow_and_ends_with_it() {
    let (mut world, ground) = let_go();
    (0..20).for_each(|_| world.step(&ground));
    // The front runs to the right and slopes down that way.
    let front: Vec<_> = vertices(&world)
        .into_iter()
        .filter(|vertex| (-6.0..-2.0).contains(&(f64::from(vertex.at[0]) + ORIGIN[0])) && vertex.depth > 0.0)
        .collect();
    assert!(front.len() > 100);
    let mean = |part: fn(&Vertex) -> f32| front.iter().map(part).sum::<f32>() / front.len() as f32;
    let (flow, slope) = (mean(|vertex| vertex.flow[0]), mean(|vertex| vertex.slope[0]));
    assert!((1.0..6.0).contains(&flow), "{flow} m/s");
    assert!((-0.5..-0.02).contains(&slope), "{slope}");
    assert!(mean(|vertex| vertex.flow[1]).abs() < 0.01);

    for _ in 0..30 * 600 {
        world.step(&ground);
        if world.stats().awake == 0 {
            break;
        }
    }
    assert_eq!(world.stats().awake, 0, "it settles");
    for vertex in vertices(&world) {
        assert_eq!((vertex.flow, vertex.rise), ([0.0; 2], 0.0));
        assert!(vertex.slope.iter().all(|slope| slope.abs() < 0.02), "{vertex:?}");
    }
}

#[test]
fn water_foams_where_it_lands_and_clears_up_downstream() {
    // A spring on a shelf 5 m over a long level channel.
    let ground = HeightField(|x: f64, y: f64| match () {
        _ if y.abs() > 2.0 || !(-8.0..56.0).contains(&x) => 12.0,
        _ if x < 0.0 => 5.0,
        _ => 0.0,
    });
    let mut world = world(Settings::default());
    world.add_port(End::Outside(WATER), place(-5.0, 0.0, 5.5, 0.5), 1.0);
    (0..30 * 25).for_each(|_| world.step(&ground));
    let vertices = vertices(&world);
    let foam = |x: std::ops::Range<f64>| {
        let within = |vertex: &&Vertex| {
            let [at_x, at_y, z] = [0, 1, 2].map(|axis| f64::from(vertex.at[axis]) + ORIGIN[axis]);
            x.contains(&at_x) && at_y.abs() < 1.5 && z < 2.0 && vertex.depth > 0.0
        };
        let there: Vec<f32> = vertices.iter().filter(within).map(|vertex| vertex.foam).collect();
        assert!(there.len() > 10, "no water at {x:?}");
        there.iter().sum::<f32>() / there.len() as f32
    };
    let (foot, near, far) = (foam(0.0..1.0), foam(4.0..8.0), foam(24.0..32.0));
    assert!(foot > 0.6, "{foot} at the foot");
    assert!(foot > near && near > far && far < 0.2, "{foot}, {near}, {far}");
}

#[test]
fn blocks_stand_at_whole_steps_with_sides_down_to_what_is_lower() {
    // A pond 1.03 m deep on a shelf 5 m up, half of it let go over the edge.
    let ground = HeightField(|x: f64, y: f64| match () {
        _ if x.abs() > 16.0 || y.abs() > 8.0 => 9.0,
        _ if x < 0.0 => 5.0,
        _ => 0.0,
    });
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [-16.0, -8.0], [-4.0, 8.0], 6.03), &ground);
    let step = world.settings().cell.metres() / 8.0;
    let up = |height: f64| ((height / step - 0.1).floor() + 1.0) * step;
    for _ in 0..60 {
        world.step(&ground);
    }
    let mut blocks: Vec<Triangle> = Vec::new();
    let mut steps = 0;
    for key in world.squares_in_use() {
        for patch in world.patches(key, &Frame::over(ORIGIN), Style::Blocks) {
            // Behind a mere step is all the water below it. A fall whitens on
            // its way down: what is left of its clear part, 0.45 at the top,
            // is e times less each 2 m.
            for corners in &patch.triangles {
                let corners = corners.map(|corner| patch.vertices[corner as usize]);
                let heights = corners.map(|corner| f64::from(corner.at[2]) + ORIGIN[2]);
                let [low, high] = [
                    heights.iter().copied().fold(f64::MAX, f64::min),
                    heights.iter().copied().fold(f64::MIN, f64::max),
                ];
                if high - low < 1.0e-3 {
                    continue;
                }
                if high - low > step + 1.0e-3 {
                    let white = |height: f64| 1.0 - 0.45 * ((height - high) / 2.0).exp() - 1.0e-3;
                    let whitens = corners
                        .iter()
                        .zip(heights)
                        .all(|(corner, at)| f64::from(corner.foam) >= white(at));
                    assert!(whitens, "{corners:?}");
                    continue;
                }
                steps += 1;
                let bed = if f64::from(corners[0].at[0]) + ORIGIN[0] <= 0.0 {
                    5.0
                } else {
                    0.0
                };
                assert!(
                    corners
                        .iter()
                        .all(|corner| (f64::from(corner.depth) - (high - bed)).abs() < 2.0e-3),
                    "{corners:?} up to {high}"
                );
            }
            let place = |corner: u32| patch.vertices[corner as usize].at.map(f64::from);
            blocks.extend(patch.triangles.iter().map(|corners| {
                corners.map(|corner| {
                    let at = place(corner);
                    [0, 1, 2].map(|axis| at[axis] + ORIGIN[axis])
                })
            }));
        }
    }
    let (mut wet, mut falls) = (0, 0);
    let half = world.settings().cell.metres() / 2.0;
    for i in -64..64 {
        let [x, y] = [f64::from(i) * half + half / 2.0, 0.1];
        let Some(sample) = world.sample([x, y, 100.0]) else {
            continue;
        };
        wet += 1;
        let found = over(&blocks, x, y);
        assert_eq!(found.len(), 1, "one top at {x}: {found:?}");
        assert!(
            (found[0] - up(sample.surface)).abs() < 1.0e-3,
            "{} at {x}: {found:?}",
            sample.surface
        );
        // The upright side, from this top to the next.
        let edge = x + half / 2.0;
        let Some(next) = world.sample([edge + half / 2.0, y, 100.0]) else {
            continue;
        };
        let (high, low) = (up(sample.surface), up(next.surface));
        if i % 2 != 0 && high > low + 1.0e-6 {
            let side = blocks.iter().filter(|triangle| {
                // A fall hangs 2 cm in front of the edge.
                let within = |corner: &[f64; 3]| (corner[0] - edge).abs() < 0.021;
                let spans = |height: f64| triangle.iter().any(|corner| (corner[2] - height).abs() < 1.0e-3);
                triangle.iter().all(within) && spans(high) && spans(low)
            });
            assert!(side.count() >= 2, "no side at {edge} from {high} to {low}");
            falls += usize::from(high - low > 2.0);
        }
    }
    assert!(
        wet > 60 && falls > 0 && steps > 0,
        "{wet} columns, {falls} falls, {steps} steps"
    );
}
