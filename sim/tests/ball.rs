//! Fluid all the way round a ball: over the sides of the cube its columns are
//! laid out on, and where three of them meet.

mod common;

use std::f64::consts::TAU;

use common::*;
use fluids_sim::*;

const ID: BallId = BallId(BallId::END - 1);
const RADIUS: f64 = 200.0;

type Vector = [f64; 3];

/// The ground of a ball, as heights over its radius by the way out.
struct Hills<F> {
    ball: Ball,
    height: F,
}

impl<F: Fn(Vector) -> f64> Terrain for Hills<F> {
    fn columns(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool {
        let ball = self.ball.with_cell(cell);
        for cell in area.cells() {
            out.push([Span::open(depth((self.height)(ball.way_of(cell))))]);
        }
        true
    }
}

fn on<F: Fn(Vector) -> f64>(height: F) -> (World, Hills<F>) {
    let mut world = world(Settings {
        soak: 0.0,
        ..Settings::default()
    });
    world.set_ball(ID, RADIUS, 9.81);
    let ball = *world.ball(ID).expect("just made");
    (world, Hills { ball, height })
}

fn dot(a: Vector, b: Vector) -> f64 {
    (0..3).map(|k| a[k] * b[k]).sum()
}

fn cross(a: Vector, b: Vector) -> Vector {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn unit(way: Vector) -> Vector {
    let length = dot(way, way).sqrt();
    way.map(|part| part / length)
}

/// Two ways that are level over a place, across one another.
fn level_at(middle: Vector) -> [Vector; 2] {
    let along = unit(cross(middle, [0.3, -0.5, 0.8]));
    [along, cross(middle, along)]
}

fn metres_between(a: Vector, b: Vector) -> f64 {
    let gap = [0, 1, 2].map(|k| a[k] - b[k]);
    2.0 * (dot(gap, gap).sqrt() / 2.0).asin() * RADIUS
}

/// The middle of a face, of each side between two, and each corner.
fn places() -> Vec<Vector> {
    let mut places = vec![[1.0, 0.0, 0.0]];
    for a in [-1.0, 1.0] {
        for b in [-1.0, 1.0] {
            places.extend([[a, b, 0.0], [a, 0.0, b], [0.0, a, b], [a, b, 1.0], [a, b, -1.0]]);
        }
    }
    places.into_iter().map(unit).collect()
}

/// A side whose rows run on over it, one where they turn, and a corner.
fn some_places() -> [Vector; 3] {
    [[1.0, 0.0, 1.0], [1.0, 1.0, 0.0], [-1.0, 1.0, 1.0]].map(unit)
}

fn around(middle: Vector, half: f64, level: f64) -> BodySpec {
    BodySpec {
        fluid: WATER,
        area: Area::Round {
            ball: ID,
            middle,
            along: level_at(middle)[0],
            half: [half; 2],
        },
        bottom: -1000.0,
        level,
        supply: Supply::Own,
    }
}

/// Flat for 24 metres around a place, then a bank.
fn bowl(middle: Vector) -> impl Fn(Vector) -> f64 {
    move |way| ((metres_between(way, middle) - 24.0) * 0.5).clamp(0.0, 4.0)
}

/// Every wet column: the way out there, its depth and its surface.
fn wet(world: &World) -> Vec<(Vector, f64, f64)> {
    let ball = world.ball(ID).expect("the ball");
    let columns = world.tiles().flat_map(|tile| {
        let (land, [x, y]) = (tile.key().land, tile.key().origin());
        tile.wet_columns().map(move |wet| {
            let (x, y) = (x + wet.i as i32, y + wet.j as i32);
            (Cell { land, x, y }, wet)
        })
    });
    columns
        .map(|(cell, wet)| (ball.way_of(cell), metres(wet.surface - wet.floor), metres(wet.surface)))
        .collect()
}

/// Asserts that everything rests at one level, and returns it. Squares sleep
/// up to [`Settings::wake`] apart, and there are four or five in a row here. A
/// film stays on the bank where the wave ran up.
#[track_caller]
fn one_level(world: &World) -> f64 {
    let bodies = world.bodies().filter(|body| world.squares(*body).next().is_some());
    let mut levels: Vec<f64> = bodies.filter_map(|body| world.level(body)).collect();
    levels.extend(wet(world).iter().filter(|wet| wet.1 > 0.05).map(|wet| wet.2));
    let low = levels.iter().copied().fold(f64::MAX, f64::min);
    let high = levels.iter().copied().fold(f64::MIN, f64::max);
    let most = 4.0 * world.settings().wake;
    assert!((0.0..=most).contains(&(high - low)), "it rests from {low} to {high}");
    (low + high) / 2.0
}

/// Water let go in the middle of a bowl spreads alike wherever on the ball the
/// bowl is, and comes to rest level in it.
#[test]
fn a_flood_does_not_see_the_sides_of_the_cube() {
    for middle in places() {
        let [along, other] = level_at(middle);
        let (mut world, ground) = on(bowl(middle));
        world.add_body(around(middle, 6.0, 1.5), &ground);
        for _ in 0..60 {
            world.step(&ground);
        }
        assert_exact(&world);
        // How far it is, an eighth of a turn each.
        let mut reach = [0.0f64; 8];
        for (way, depth, _) in wet(&world) {
            if depth > 0.02 {
                let turn = dot(way, other).atan2(dot(way, along)) / TAU;
                let part = &mut reach[(turn * 8.0).rem_euclid(8.0) as usize % 8];
                *part = part.max(metres_between(way, middle));
            }
        }
        println!("{middle:.2?}: {reach:.1?}");
        // Over a corner three columns meet at 120 degrees instead of four at a
        // right angle, and the step takes every angle for a right one.
        let corner = middle.iter().all(|part| part.abs() > 0.5);
        let bounds = if corner { 14.0..20.5 } else { 15.0..18.0 };
        assert!(reach.iter().all(|far| bounds.contains(far)), "{middle:?}: {reach:?}");
        settle(&mut world, &ground, 8_000);
        assert_exact(&world);
        let level = one_level(&world);
        assert!((0.10..0.13).contains(&level), "{middle:?}: {level}");
    }
}

/// What the fluid's motion is told in is what the ball turns by.
#[test]
fn a_velocity_runs_the_way_the_ground_does() {
    let ball = Ball::new(RADIUS, 9.81, CellSize::Half);
    for middle in places()
        .into_iter()
        .map(|way| unit([way[0] + 0.03, way[1] - 0.02, way[2] + 0.05]))
    {
        let spot = ball.spot(ID, middle.map(|part| part * RADIUS));
        for velocity in [[1.0, 0.0], [0.0, 1.0]] {
            let along = ball.along(spot, velocity);
            let mut ahead = spot;
            (0..2).for_each(|axis| ahead.at[axis] += velocity[axis] * 0.1);
            let [from, to] = [spot, ahead].map(|spot| ball.point(spot));
            let ran = unit([0, 1, 2].map(|k| to[k] - from[k]));
            assert!(dot(ran, along) > 0.9999, "{middle:?} {along:?} {ran:?}");
        }
    }
}

/// The triangles of the surface, from the ball's middle.
fn triangles(world: &World, frame: &Frame, style: Style) -> Vec<[Vector; 3]> {
    let point = |at: [f32; 3]| -> Vector {
        [0, 1, 2].map(|k| {
            frame.origin[k]
                + (0..3)
                    .map(|axis| frame.axes[axis][k] * f64::from(at[axis]))
                    .sum::<f64>()
        })
    };
    let mut out = Vec::new();
    for key in world.squares_in_use() {
        for patch in world.patches(key, frame, style) {
            let corners = |corners: [u32; 3]| corners.map(|corner| point(patch.vertices[corner as usize].at));
            out.extend(patch.triangles.iter().copied().map(corners));
        }
    }
    out
}

/// How far out the triangles are that a ray from the ball's middle goes
/// through.
fn over(triangles: &[[Vector; 3]], way: Vector) -> Vec<f64> {
    let hit = |[a, b, c]: &[Vector; 3]| {
        let sides = [(b, c), (c, a), (a, b)].map(|(p, q)| dot(cross(*p, *q), way));
        let inside = sides.iter().all(|side| *side >= 0.0) || sides.iter().all(|side| *side <= 0.0);
        let total: f64 = sides.iter().sum();
        (inside && total != 0.0).then(|| dot(*a, cross(*b, *c)) / total)
    };
    triangles.iter().filter_map(hit).collect()
}

/// Asserts that every ray out within eleven metres of a place goes through the
/// surface, at the height of the column there. Returns how many went through
/// two triangles, and the most a triangle is off its column.
#[track_caller]
fn assert_closed(world: &World, middle: Vector) -> (usize, f64) {
    const RAYS: usize = 3000;
    let [along, other] = level_at(middle);
    let ball = world.ball(ID).expect("the ball");
    let nearest = ball.spot(ID, middle.map(|part| part * RADIUS));
    let frame = world.frame(TileKey::of(Cell {
        land: nearest.land,
        x: (nearest.at[0] / 0.5) as i32,
        y: (nearest.at[1] / 0.5) as i32,
    }));
    let all = triangles(world, &frame, Style::Smooth);
    let (mut twice, mut worst) = (0, 0.0f64);
    for n in 0..RAYS {
        // A spiral.
        let (far, turn) = ((n as f64 / RAYS as f64).sqrt() * 11.0, n as f64 * 2.399963);
        let [a, b] = [turn.cos() * far / RADIUS, turn.sin() * far / RADIUS];
        let way = unit([0, 1, 2].map(|k| middle[k] + along[k] * a + other[k] * b));
        let sample = world.sample(ball.spot(ID, way.map(|part| part * (RADIUS + 5.0))));
        let surface = sample.expect("it is wet there").surface;
        let found = over(&all, way);
        assert!(!found.is_empty(), "a hole at {middle:?}, {far} m out");
        twice += usize::from(found.len() > 1);
        for found in found {
            worst = worst.max((found - RADIUS - surface).abs());
        }
    }
    println!(
        "{middle:.2?}: {} triangles, {twice} rays through two, {worst:.4} m off",
        all.len()
    );
    (twice, worst)
}

/// There is one surface over every wet column, at its height, without a hole
/// where squares of different faces meet.
#[test]
fn the_surface_is_closed_over_sides_and_corners() {
    for middle in places() {
        let (mut world, ground) = on(bowl(middle));
        world.add_body(around(middle, 9.0, 1.5), &ground);
        (0..45).for_each(|_| world.step(&ground));
        let (twice, off) = assert_closed(&world, middle);
        assert_eq!(twice, 0);
        // A column's height is that of its middle: half a cell of slope.
        assert!(off < 0.1, "{off}");

        // A lake at rest is a few large quads. They overlap by a hair, and are
        // flat where the lake is round.
        let (mut world, ground) = on(bowl(middle));
        world.add_body(around(middle, 40.0, 1.5), &ground);
        assert_eq!(world.stats().tiles, 0);
        let (twice, off) = assert_closed(&world, middle);
        assert!(twice < 300, "{twice}");
        assert!(off < 0.004, "{off}");
    }
}

/// The largest difference between two worlds' surfaces around a place.
fn apart(a: &World, b: &World, middle: Vector) -> f64 {
    let [along, other] = level_at(middle);
    let ball = a.ball(ID).expect("the ball");
    let step = |n: i32| f64::from(n) * 0.5 / RADIUS;
    let mut most = 0.0f64;
    for (x, y) in (-56..56).flat_map(|y| (-56..56).map(move |x| (x, y))) {
        let way = unit([0, 1, 2].map(|k| middle[k] + along[k] * step(x) + other[k] * step(y)));
        let spot = ball.spot(ID, way.map(|part| part * RADIUS));
        most = most.max(match (a.sample(spot), b.sample(spot)) {
            (Some(a), Some(b)) => (a.surface - b.surface).abs(),
            (None, None) => 0.0,
            (one, other) => one.or(other).expect("one of them is wet").depth,
        });
    }
    most
}

#[test]
fn a_flood_goes_on_where_it_was_saved() {
    for middle in some_places() {
        let (mut world, ground) = on(bowl(middle));
        world.add_body(around(middle, 9.0, 1.5), &ground);
        (0..45).for_each(|_| world.step(&ground));
        let mut new = again(&world, &ground);
        assert!(apart(&world, &new, middle) < 0.001);
        for _ in 0..45 {
            world.step(&ground);
            new.step(&ground);
        }
        let gap = apart(&world, &new, middle);
        println!("{middle:.2?}: {gap} m apart");
        assert!(gap < 0.03, "{gap}");
        settle(&mut new, &ground, 8_000);
        one_level(&new);
    }
}

#[test]
fn a_world_that_is_told_of_a_flood_has_it() {
    for middle in some_places() {
        let (mut first, ground) = on(bowl(middle));
        let (mut second, _) = on(bowl(middle));
        first.add_body(around(middle, 9.0, 1.5), &ground);
        second.add_body(around(middle, 9.0, 1.5), &ground);
        first.stirred();
        (0..45).for_each(|_| first.step(&ground));
        let told: Vec<_> = first
            .stirred()
            .into_iter()
            .map(|key| (key, first.saved_square(key)))
            .collect();
        second.put_squares(told, &ground);
        for (id, standing) in first.standing() {
            second.stand(id, &standing);
        }
        assert_exact(&second);
        let gap = apart(&first, &second, middle);
        assert!(gap < 0.001, "{middle:?}: {gap}");
    }
}

#[test]
fn a_bucket_dips_over_a_side_and_a_corner() {
    for middle in some_places() {
        let (mut world, ground) = on(bowl(middle));
        world.add_body(around(middle, 40.0, 1.5), &ground);
        settle(&mut world, &ground, 8_000);
        let level = one_level(&world);
        let bucket = world.add_container(Amount::from_m3(30.0));
        let at = ground.ball.spot(ID, middle.map(|part| part * (RADIUS + 1.0)));
        let pond = End::Place(Place { at, radius: 3.0 });
        let taken = world.transfer(pond, End::Container(bucket), Amount::from_m3(30.0), &ground);
        assert!((taken.total().m3() - 30.0).abs() < 1.0e-3, "{middle:?}: {taken:?}");
        settle(&mut world, &ground, 8_000);
        assert!(one_level(&world) < level);
        world.transfer(End::Container(bucket), pond, taken.total(), &ground);
        settle(&mut world, &ground, 8_000);
        let again = one_level(&world);
        assert!((again - level).abs() < 0.004, "{middle:?}: {again}, not {level}");
        assert_exact(&world);
    }
}

#[test]
fn a_solid_over_a_side_lifts_the_level_by_its_volume() {
    for middle in some_places() {
        let (mut world, ground) = on(bowl(middle));
        world.add_body(around(middle, 40.0, 1.5), &ground);
        settle(&mut world, &ground, 8_000);
        let before = one_level(&world);
        let place = around(middle, 4.0, 0.0).area;
        // Every column of it, whichever face that is on.
        let columns: Vec<HullColumn> = world
            .columns_in(&place)
            .map(|cell| HullColumn {
                cell,
                bottom: 0.5,
                top: 9.0,
                share: 1.0,
            })
            .collect();
        assert!((256..400).contains(&columns.len()), "{}", columns.len());
        let hull = Hull { columns };
        for _ in 0..4_000 {
            world.displace(std::slice::from_ref(&hull), &ground);
            if world.stats().awake == 0 {
                break;
            }
            world.step(&ground);
        }
        assert_eq!(world.stats().awake, 0);
        assert!(one_level(&world) > before + 0.02, "{} from {before}", one_level(&world));
        for _ in 0..8_000 {
            world.displace(&[], &ground);
            if world.stats().awake == 0 {
                break;
            }
            world.step(&ground);
        }
        assert!((one_level(&world) - before).abs() < 0.004);
        assert_exact(&world);
    }
}

#[test]
fn a_ball_that_goes_takes_its_fluid_and_nothing_else() {
    let middle = some_places()[2];
    let (mut world, ground) = on(bowl(middle));
    let plane = HeightField(|x: f64, y: f64| if x.hypot(y) < 30.0 { -2.0 } else { 1.0 });
    world.add_body(pool(WATER, [-40.0; 2], [40.0; 2], 0.0), &plane);
    let pond = world.stats();
    let given = world.ledger().given.clone();
    world.add_body(around(middle, 9.0, 1.5), &ground);
    (0..30).for_each(|_| world.step(&ground));
    assert!(world.stats().tiles > pond.tiles);
    world.remove_ball(ID);
    assert_exact(&world);
    assert_eq!(world.stats(), pond);
    assert_eq!(world.ledger().given, given);
    assert!(world.ball(ID).is_none());
    // And one may come in its place.
    world.set_ball(ID, 90.0, 3.7);
    assert!(world.ball(ID).is_some_and(|ball| ball.radius == 90.0));
}

/// Heavy gas let go where faces meet lies on the ground there as anywhere.
#[test]
fn gas_spreads_over_the_sides_of_faces() {
    let places = [[1.0, 0.0, 0.0], [1.0, 0.02, 1.0], [1.0, 1.0, 0.98]].map(unit);
    let mut found = Vec::new();
    for place in places {
        let (mut world, hills) = on(|_| 0.0);
        let ball = *world.ball(ID).expect("made");
        let spot = ball.spot(ID, place.map(|part| part * (RADIUS + 0.5)));
        let to = End::Air(Place { at: spot, radius: 2.0 }, None);
        let given = Amount::from_m3(20.0);
        assert_eq!(world.transfer(End::Outside(POISON), to, given, &hills).total(), given);
        for _ in 0..240 {
            world.step(&hills);
        }
        assert_exact(&world);
        let (mut middle, mut all, mut wide) = ([0.0; 3], 0.0, 0.0f64);
        for brick in world.air() {
            let block = brick.block();
            for (cell, _, parts) in brick.pockets() {
                let holds = f64::from(parts.sum::<f32>());
                let own = [cell % 8, cell / 8 % 8, cell / 64];
                let at = [0, 1, 2].map(|k| block.min[k] + own[k] as f64 + 0.5);
                let point = ball.point(Spot { land: block.land, at });
                let off: f64 = (0..3).map(|k| (point[k] - place[k] * RADIUS).powi(2)).sum();
                wide += holds * off;
                middle = [0, 1, 2].map(|k| middle[k] + holds * point[k]);
                all += holds;
            }
        }
        let middle = middle.map(|part| part / all);
        let off = (0..3)
            .map(|k| (middle[k] - place[k] * RADIUS).powi(2))
            .sum::<f64>()
            .sqrt();
        let wide = (wide / all).sqrt();
        println!(
            "{place:.2?}: {all:.1} m3, {off:.2} m off, {wide:.1} m wide, {:?}",
            world.air_stats()
        );
        assert!(off < 1.5, "it went to one side: {off}");
        found.push(wide);
    }
    // A corner's cells are smaller, so it lies a little less wide there.
    assert!(
        found.iter().all(|wide| (wide / found[0] - 1.0).abs() < 0.35),
        "{found:?}"
    );
}

/// Smoke on a ball goes with the wind there, as fast on any face, over their
/// sides and corners too.
#[test]
fn smoke_goes_with_the_wind_on_a_ball() {
    let mut far = Vec::new();
    for middle in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 1.0], [1.0, 1.0, 1.0]].map(unit) {
        let (mut world, hills) = on(|_| 0.0);
        let toward = level_at(middle)[0];
        // The same wind all over, as a level has.
        world.set_winds(Box::new(move |ball, _| {
            assert_eq!(ball, Some(ID));
            toward.map(|part| part * 4.0)
        }));
        let at = middle.map(|part| part * (RADIUS + 1.0));
        let at = Place {
            at: world.ball(ID).expect("it").spot(ID, at),
            radius: 1.5,
        };
        world.transfer(End::Outside(SMOKE), End::Air(at, None), Amount::from_m3(8.0), &hills);
        for _ in 0..8 * world.settings().steps_per_second {
            world.step(&hills);
        }
        let ball = *world.ball(ID).expect("it");
        let (mut went, mut holds) = ([0.0; 3], 0.0);
        for brick in world.air() {
            let block = brick.block();
            for (cell, bits, parts) in brick.pockets() {
                let units = f64::from(parts.sum::<f32>()) * f64::from(bits.count_ones()) / 64.0;
                let own = [cell % 8, cell / 8 % 8, cell / 64];
                let place = [0, 1, 2].map(|k| block.min[k] + own[k] as f64 + 0.5);
                let point = ball.point(Spot {
                    land: block.land,
                    at: place,
                });
                (0..3).for_each(|k| went[k] += units * point[k]);
                holds += units;
            }
        }
        let went = went.map(|part| part / holds);
        let [along, across] = [toward, level_at(middle)[1]].map(|way| dot(went, way));
        println!("over {middle:.2?}: {holds:.1} m3 went {along:.1} m, and {across:.1} aside");
        assert!(across.abs() < 0.15 * along, "{along} m, {across} aside");
        far.push(along);
    }
    let most = far.iter().copied().fold(0.0, f64::max);
    assert!(far.iter().all(|far| *far > 10.0 && *far > 0.8 * most), "{far:?}");
}
