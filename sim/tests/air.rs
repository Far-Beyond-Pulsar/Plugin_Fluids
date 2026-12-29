//! Gas in the air of buildings and in the open: where it goes, and that none
//! of it is lost.

mod common;

use common::*;
use fluids_sim::*;

/// Rooms in a row, five metres each and four deep, with a door between two
/// and a window at the end.
struct House {
    rooms: i32,
    has_glass: bool,
    has_doors: bool,
}

const ROOM: f64 = 5.0;
const DEEP: f64 = 4.0;
const HIGH: f64 = 3.0;
const WALL: f64 = 0.25;

impl House {
    fn new(rooms: i32) -> Self {
        Self {
            rooms,
            has_glass: true,
            has_doors: true,
        }
    }

    fn long(&self) -> f64 {
        f64::from(self.rooms) * ROOM + WALL
    }

    fn column(&self, x: f64, y: f64) -> Vec<(f64, f64)> {
        let sky = (HIGH + WALL, f64::INFINITY);
        if !(0.0..self.long()).contains(&x) || !(0.0..DEEP + WALL).contains(&y) {
            return open(0.0);
        }
        let is_side = !(WALL..DEEP).contains(&y);
        let is_wall = x.rem_euclid(ROOM) < WALL;
        let wall = (x / ROOM) as i32;
        if is_side {
            return vec![sky];
        }
        if !is_wall {
            return vec![(0.0, HIGH), sky];
        }
        if wall == self.rooms && (1.0..3.0).contains(&y) {
            return vec![(1.0, 2.0), sky];
        }
        if self.has_doors && wall > 0 && wall < self.rooms && (1.5..2.5).contains(&y) {
            return vec![(0.0, 2.0), sky];
        }
        vec![sky]
    }

    fn middle(room: i32) -> [f64; 3] {
        [f64::from(room) * ROOM + 2.6, 2.1, 1.5]
    }

    fn window(&self) -> Area {
        Area::Flat {
            min: [self.long() - 1.0, 0.0],
            max: [self.long() + 1.0, DEEP],
        }
    }
}

impl Terrain for House {
    fn columns(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool {
        Ground(|x, y| self.column(x, y)).columns(area, cell, out)
    }

    fn panes(&self, _: &Block, _: f64, out: &mut Vec<Pane>) {
        if self.has_glass {
            let x = self.long() - 0.1;
            out.push(Pane([[x, 1.0, 1.0], [x, 3.0, 1.0], [x, 3.0, 2.0], [x, 1.0, 2.0]]));
        }
    }
}

fn air(at: [f64; 3], radius: f64) -> End {
    End::Air(Place { at: at.into(), radius }, None)
}

fn part(world: &World, at: [f64; 3], fluid: FluidId) -> f32 {
    let sample = world.air_at(at);
    let part = |sample: AirSample| {
        sample
            .parts
            .iter()
            .find(|(own, _)| *own == fluid)
            .map(|(_, part)| *part)
    };
    sample.and_then(part).unwrap_or(0.0)
}

/// What a gas is of a room, over its middle, from the floor to the ceiling.
fn in_room(world: &World, room: i32, fluid: FluidId) -> f32 {
    let [x, y, _] = House::middle(room);
    [0.5, 1.5, 2.5]
        .map(|z| part(world, [x, y, z], fluid))
        .iter()
        .sum::<f32>()
        / 3.0
}

fn run(world: &mut World, ground: &dyn Terrain, seconds: u32) {
    for _ in 0..seconds {
        for _ in 0..world.settings().steps_per_second {
            world.step(ground);
        }
        assert_exact(world);
    }
}

#[test]
fn gas_stays_in_a_shut_room_and_sleeps() {
    let house = House {
        has_doors: false,
        ..House::new(3)
    };
    let mut world = world(Settings::default());
    let given = Amount::from_m3(6.0);
    let moved = world.transfer(End::Outside(POISON), air(House::middle(1), 0.0), given, &house);
    assert_eq!(moved.total(), given);
    run(&mut world, &house, 60);
    let rooms = [0, 1, 2].map(|room| in_room(&world, room, POISON));
    println!("{rooms:?} {:?}", world.air_stats());
    for brick in world.air() {
        let most = brick.pockets().flat_map(|(_, _, parts)| parts).fold(0.0f32, f32::max);
        println!("brick {:?} {most} {} pockets", brick.key(), brick.pockets().count());
    }
    assert_eq!([rooms[0], rooms[2]], [0.0; 2], "it went through a wall");
    // 6 of the 4.75 x 3.75 x 3 cubic metres.
    assert!((rooms[1] - 0.112).abs() < 0.03, "{rooms:?}");
    let held: Amount = Amount(given.0 - world.ledger().thinned.total().0);
    assert_eq!(held, given, "some of it left");
    assert_eq!(world.air_stats().awake, 0, "still air costs nothing");
}

#[test]
fn smoke_fills_a_building_room_by_room_and_leaves_through_a_broken_window() {
    let mut house = House::new(4);
    let mut world = world(Settings::default());
    // A fire of a chair: a quarter of a cubic metre a second.
    let fire = world.add_port(End::Outside(SMOKE), air([2.0, 2.0, 0.5], 0.0), 0.25);
    let mut came = [None; 4];
    for second in 0..300 {
        run(&mut world, &house, 1);
        for (room, came) in came.iter_mut().enumerate() {
            if came.is_none() && in_room(&world, room as i32, SMOKE) > 0.01 {
                *came = Some(second);
            }
        }
        if second % 40 == 39 {
            let rooms = [0, 1, 2, 3].map(|room| in_room(&world, room, SMOKE));
            println!("{second} s: {rooms:.3?} {:?}", world.air_stats());
        }
    }
    println!("came after {came:?}");
    let came = came.map(|came| came.expect("smoke came to every room"));
    assert!(came.is_sorted_by(|a, b| a < b), "one room after the other: {came:?}");
    assert!(world.ledger().thinned.is_empty(), "the house is shut");
    assert!(
        world
            .air_at([house.long() + 1.0, 2.0, 1.5])
            .is_none_or(|air| air.parts.is_empty())
    );

    // The fire goes on, and the window breaks.
    house.has_glass = false;
    world.terrain_changed(&house.window(), &house);
    let mut outside = 0.0f32;
    let inside = |world: &World| {
        let holds = |air: &BrickView| -> f64 {
            let [x0, y0, z0] = air.block().min;
            let of_house = |cell: usize| {
                let at = [
                    x0 + (cell % 8) as f64,
                    y0 + (cell / 8 % 8) as f64,
                    z0 + (cell / 64) as f64,
                ];
                at[0] >= 0.0 && at[0] < house.long() - 0.5 && at[1] >= 0.0 && at[1] < DEEP && at[2] < HIGH
            };
            let pockets = air.pockets().filter(|(cell, _, _)| of_house(*cell));
            pockets
                .map(|(_, bits, parts)| f64::from(bits.count_ones()) / 64.0 * f64::from(parts.sum::<f32>()))
                .sum()
        };
        world.air().map(|air| holds(&air)).sum::<f64>()
    };
    let before = inside(&world);
    for second in 0..300 {
        run(&mut world, &house, 1);
        outside = outside.max(part(&world, [house.long() + 0.5, 2.0, 1.6], SMOKE));
        if second % 60 == 59 {
            let rooms = [0, 1, 2, 3].map(|room| in_room(&world, room, SMOKE));
            println!(
                "open {second} s: {rooms:.3?} {:?} {}",
                world.air_stats(),
                world.ledger().thinned.total()
            );
        }
    }
    let gained = inside(&world) - before;
    println!("{gained:.1} of 75 cubic metres stayed");
    assert!(outside > 0.05, "it comes out of the window: {outside}");
    assert!(gained < 65.0, "and does not come back: {gained}");
    world.remove_port(fire);
}

#[test]
fn a_draught_airs_a_room() {
    // No glass in either end: x = 0 has a hole of the same size.
    let house = House {
        has_glass: false,
        ..House::new(1)
    };
    let through = Ground(|x, y| {
        let is_hole = (0.0..WALL).contains(&x) && (1.0..3.0).contains(&y);
        if is_hole {
            vec![(1.0, 2.0), (HIGH + WALL, f64::INFINITY)]
        } else {
            house.column(x, y)
        }
    });
    let mut left = [0.0, 0.0];
    for (left, wind) in left.iter_mut().zip([0.0, 4.0]) {
        let mut world = world(Settings::default());
        world.set_winds(Box::new(move |_, _| [wind, 0.0, 0.0]));
        world.transfer(
            End::Outside(POISON),
            air(House::middle(0), 1.5),
            Amount::from_m3(5.0),
            &through,
        );
        run(&mut world, &through, 90);
        *left = in_room(&world, 0, POISON);
        println!("wind {wind}: {left} {:?}", world.air_stats());
    }
    assert!(left[1] < 0.2 * left[0], "{left:?}");
}

/// The most of what one room holds and the next does not goes through the
/// door between them as two streams, one over the other. How fast is known:
/// a third of the opening, by the speed the difference of weight gives over
/// its height, by what an opening lets through of that (0.6 to 0.7).
#[test]
fn two_rooms_exchange_their_air_through_a_door_as_fast_as_they_should() {
    let house = House::new(2);
    let shut = House {
        has_doors: false,
        ..House::new(2)
    };
    let mut world = world(Settings::default());
    let room = (ROOM - WALL) * (DEEP - WALL) * HIGH;
    // Evenly, and at rest before the door opens.
    for x in 0..5 {
        for y in 0..4 {
            for z in 0..3 {
                let at = [x, y, z].map(|v| f64::from(v) + 0.5);
                let cell = |v: i32| if v == 0 { 0.75 } else { 1.0 };
                let given = Amount::from_m3(0.1 * cell(x) * cell(y));
                world.transfer(End::Outside(POISON), air(at, 0.0), given, &shut);
            }
        }
    }
    run(&mut world, &shut, 10);
    world.terrain_changed(&Area::PLANE, &house);
    let beyond = |world: &World| {
        let mut held = 0.0;
        for x in 5..10 {
            for y in 0..4 {
                for z in 0..3 {
                    let at = [x, y, z].map(|v| f64::from(v) + 0.5);
                    let cell = |v: i32| if v % 5 == 0 { 0.75 } else { 1.0 };
                    held += f64::from(part(world, at, POISON)) * cell(x) * cell(y);
                }
            }
        }
        held
    };
    let mut before = 0.0;
    let mut fastest = 0.0f64;
    for second in 0..20 {
        run(&mut world, &house, 1);
        let now = beyond(&world);
        let share = (now - before) / 0.1;
        fastest = fastest.max(share);
        println!("{second}: {share:.2} m3/s, {:.3} of the room", now / (0.1 * room));
        before = now;
    }
    let lighter: f64 = 9.81 * 0.1 * (3.0 - 1.2) / 1.2;
    let known = 0.65 / 3.0 * 2.0 * (lighter * 2.0).sqrt();
    println!("{fastest:.2} of {known:.2} m3/s");
    assert!((fastest / known - 1.0).abs() < 0.3, "{fastest} of {known} m3/s");
}

/// Where the middle of all gas is, and how many cubic metres there are.
fn middle(world: &World) -> ([f64; 3], f64) {
    let (mut middle, mut all) = ([0.0f64; 3], 0.0);
    for brick in world.air() {
        let low = brick.block().min;
        for (cell, bits, parts) in brick.pockets() {
            let holds = f64::from(parts.sum::<f32>()) * f64::from(bits.count_ones()) / 64.0;
            let at = [cell % 8, cell / 8 % 8, cell / 64];
            for k in 0..3 {
                middle[k] += holds * (low[k] + at[k] as f64 + 0.5);
            }
            all += holds;
        }
    }
    (middle.map(|along| along / all), all)
}

/// A fire in a field: its smoke rises, leans with the wind and is gone.
#[test]
fn smoke_in_the_open_rises_and_goes_with_the_wind() {
    for wind in [0.0, 6.0] {
        let ground = HeightField(|_, _| 0.0);
        let mut world = world(Settings::default());
        world.set_winds(Box::new(move |_, _| [wind, 0.0, 0.0]));
        world.add_port(End::Outside(SMOKE), air([4.0, 4.0, 0.5], 1.0), 0.5);
        let mut bricks = 0;
        for second in 0..60 {
            run(&mut world, &ground, 1);
            if second == 39 {
                bricks = world.air_stats().bricks;
            }
        }
        let ([x, y, z], all) = middle(&world);
        println!(
            "wind {wind}: {all:.1} m3 around {x:.1} {y:.1} {z:.1}, {:?}",
            world.air_stats()
        );
        assert!((y - 4.0).abs() < 0.2, "it keeps to its side: {y}");
        if wind > 0.0 {
            assert!(x > 20.0 && z < 6.0, "it lies down: {x} {z}");
        } else {
            assert!((x - 4.0).abs() < 0.2 && z > 8.0, "it stands up: {x} {z}");
        }
        assert!(all < 12.0, "most of the 30 are gone: {all}");
        assert!(world.air_stats().bricks < bricks + 6, "it does not go on for ever");
    }
}

#[test]
fn a_door_shuts_gas_in_and_lets_it_out() {
    let house = House::new(2);
    let mut world = world(Settings::default());
    // On its hinge at one side, a door of five centimetres.
    let door = |turn: f64| {
        let (sin, cos) = turn.sin_cos();
        Door {
            land: Land::PLANE,
            middle: [ROOM + 0.12 + 0.5 * sin, 1.5 + 0.5 * cos, 1.0],
            half: [
                [0.5 * sin, 0.5 * cos, 0.0],
                [0.025 * cos, -0.025 * sin, 0.0],
                [0.0, 0.0, 1.0],
            ],
        }
    };
    world.set_doors(vec![door(0.0)], &house);
    world.transfer(
        End::Outside(POISON),
        air(House::middle(0), 1.5),
        Amount::from_m3(5.0),
        &house,
    );
    run(&mut world, &house, 20);
    assert_eq!(in_room(&world, 1, POISON), 0.0, "it is shut");
    for step in 1..=10 {
        world.set_doors(vec![door(f64::from(step) * 0.15)], &house);
        world.step(&house);
        assert_exact(&world);
    }
    run(&mut world, &house, 30);
    let through = part(&world, [ROOM + 2.0, 2.0, 0.5], POISON);
    println!("{through} beyond the open door");
    assert!(through > 0.02, "{through}");
}

#[test]
fn a_room_that_is_filled_in_keeps_its_gas_in_the_accounts() {
    let house = House::new(1);
    let mut world = world(Settings::default());
    world.transfer(
        End::Outside(POISON),
        air(House::middle(0), 1.5),
        Amount::from_m3(5.0),
        &house,
    );
    run(&mut world, &house, 5);
    let half = Ground(|x, y| if x < 2.5 { open(4.0) } else { house.column(x, y) });
    world.terrain_changed(&Area::PLANE, &half);
    assert_exact(&world);
    let buried = world.ledger().buried.amount(POISON);
    println!("{buried} buried");
    assert!(buried > Amount::ZERO);
    world.terrain_changed(&Area::PLANE, &HeightField(|_, _| 10.0));
    run(&mut world, &HeightField(|_, _| 10.0), 5);
    assert_eq!(world.ledger().buried.amount(POISON), Amount::from_m3(5.0));
}

#[test]
fn gas_and_fire_go_on_as_they_were_kept() {
    let house = House::new(3);
    let mut one = world(Settings::default());
    one.add_body(pool(OIL, [1.0, 1.0], [3.0, 3.0], 0.05), &house);
    assert!(one.ignite([2.0, 2.0, 0.1], 0.0, &house));
    one.add_port(End::Outside(POISON), air(House::middle(1), 0.0), 0.02);
    run(&mut one, &house, 40);
    let mut two = again(&one, &house);
    assert_eq!(two.saved().bricks, one.saved().bricks);
    two.add_port(End::Outside(POISON), air(House::middle(1), 0.0), 0.02);
    run(&mut one, &house, 30);
    run(&mut two, &house, 30);
    for room in 0..3 {
        for gas in [SMOKE, POISON] {
            let [a, b] = [&one, &two].map(|world| in_room(world, room, gas));
            println!("room {room}: {a:.4} {b:.4}");
            assert!((a - b).abs() < 0.01 + 0.1 * a, "{a} {b}");
        }
    }
    // How the air moved is not kept, so a flame at the edge may differ.
    assert!(one.fires().count().abs_diff(two.fires().count()) <= 1);
}

#[test]
fn a_room_is_filled_as_far_as_it_is_open_and_one_gas_is_taken_out_of_it() {
    let house = House::new(2);
    let mut world = world(Settings::default());
    let area = Area::Flat {
        min: [0.0; 2],
        max: [ROOM, DEEP],
    };
    let fill = |world: &mut World, gas| world.fill_air(&area, [0.0, HIGH], gas, &house);
    let room = (ROOM - WALL) * (DEEP - WALL) * HIGH;
    assert_eq!(fill(&mut world, POISON), Filled::With(Amount::from_m3(room)));
    assert_eq!(fill(&mut world, SMOKE), Filled::With(Amount::ZERO), "it is full");
    let take = |world: &mut World, only| {
        let at = House::middle(0).into();
        let from = End::Air(Place { at, radius: 1.0 }, only);
        world.transfer(from, End::Outside(POISON), Amount::from_m3(0.5), &house)
    };
    assert!(take(&mut world, Some(SMOKE)).is_empty());
    assert_eq!(take(&mut world, Some(POISON)).amount(POISON), Amount::from_m3(0.5));
    let wide = Area::Flat {
        min: [-1000.0; 2],
        max: [1000.0; 2],
    };
    assert_eq!(world.fill_air(&wide, [0.0, HIGH], SMOKE, &house), Filled::TooLarge);
    assert!(world.balance().is_empty());
}

/// A smoke grenade beside a wall is a room's, not the next one's too.
#[test]
fn gas_let_out_beside_a_wall_stays_on_its_side() {
    let house = House {
        has_doors: false,
        ..House::new(2)
    };
    let mut world = world(Settings::default());
    let beside = End::Air(
        Place {
            at: [ROOM - 0.3, 2.0, 1.0].into(),
            radius: 2.5,
        },
        None,
    );
    world.transfer(End::Outside(POISON), beside, Amount::from_m3(3.0), &house);
    let along = |x: f64| (0..8).map(move |y| [x, 0.3 + 0.5 * f64::from(y), 1.0]);
    let most = |world: &World, x| along(x).map(|at| part(world, at, POISON)).fold(0.0, f32::max);
    assert!(most(&world, ROOM - 0.3) > 0.05);
    assert_eq!(most(&world, ROOM + 0.4), 0.0);
    let back = world.transfer(beside, End::Outside(POISON), Amount::from_m3(3.0), &house);
    assert_eq!(back.total(), Amount::from_m3(3.0));
}

/// What is to be seen at every point: the smoke, and the flame.
fn seen(world: &World) -> Vec<([f64; 3], [f32; 2])> {
    let smoke = |fluid: FluidId| [f32::from(u8::from(fluid == SMOKE)), 0.0];
    let values = world.air_values(smoke, |_| [0.0, 1.0], |_| [0.0; 2]);
    let side = BRICK_POINTS;
    let of_brick = |brick: BrickView<'_>| {
        let points = world.air_points(brick.key(), &values).expect("it is there");
        let corner = brick.block().min;
        let place = move |index: usize| {
            let at = [index % side, index / side % side, index / side / side];
            [0, 1, 2].map(|k| corner[k] + 0.25 + 0.5 * at[k] as f64)
        };
        points
            .into_iter()
            .enumerate()
            .map(move |(index, value)| (place(index), value))
    };
    world.air().flat_map(of_brick).collect()
}

#[test]
fn smoke_is_not_seen_through_a_wall() {
    let house = House {
        has_doors: false,
        ..House::new(2)
    };
    let mut world = world(Settings::default());
    world.add_port(End::Outside(SMOKE), air([2.0, 2.0, 0.5], 0.0), 0.25);
    run(&mut world, &house, 60);
    let points = seen(&world);
    let within = |[x, y, z]: [f64; 3], from: f64, to: f64| {
        (from..to).contains(&x) && (0.5..3.5).contains(&y) && (0.0..HIGH).contains(&z)
    };
    let most = |from: f64, to: f64| {
        let inside = points.iter().filter(|(at, _)| within(*at, from, to));
        inside.map(|(_, value)| value[0]).fold(0.0, f32::max)
    };
    let (near, beyond) = (most(0.5, 5.0), most(5.5, 10.0));
    println!("{near} on this side of the wall, {beyond} on the other");
    assert!(near > 0.2);
    assert_eq!(beyond, 0.0);
    // All of it is seen, and what is drawn into the walls too.
    let all: f64 = points.iter().map(|(_, value)| f64::from(value[0]) / 8.0).sum();
    let held = world.air_contents().amount(SMOKE).m3();
    println!("{all} m3 seen of {held}");
    assert!((1.0..1.5).contains(&(all / held)), "{all} of {held}");
}

#[test]
fn smoke_is_even_from_one_brick_to_the_next() {
    let ground = Ground(|_, _| open(0.0));
    let mut world = world(Settings::default());
    // Where eight bricks meet.
    world.transfer(
        End::Outside(SMOKE),
        air([8.0, 8.0, 8.0], 3.0),
        Amount::from_m3(60.0),
        &ground,
    );
    run(&mut world, &ground, 4);
    let points = seen(&world);
    let key = |at: [f64; 3]| at.map(|along| (along * 4.0).round() as i64);
    let by_place: std::collections::HashMap<_, _> = points.iter().map(|(at, value)| (key(*at), value[0])).collect();
    let most = points.iter().map(|(_, value)| value[0]).fold(0.0, f32::max);
    let (mut inside, mut across) = (0.0f32, 0.0f32);
    for (at, value) in &points {
        for axis in 0..3 {
            let mut next = *at;
            next[axis] += 0.5;
            let Some(other) = by_place.get(&key(next)) else {
                continue;
            };
            let steep = (value[0] - other).abs();
            if at[axis].div_euclid(8.0) == next[axis].div_euclid(8.0) {
                inside = inside.max(steep);
            } else {
                across = across.max(steep);
            }
        }
    }
    println!("{most} at most; from point to point {inside} within a brick, {across} between two");
    assert!(across > 0.0 && across <= 1.2 * inside && inside < 0.3 * most);
}

#[test]
fn a_flame_stands_on_what_burns_and_not_over_the_ceiling() {
    let house = House::new(1);
    let mut world = world(Settings::default());
    world.transfer(
        End::Outside(OIL),
        End::Place(Place {
            at: [2.5, 2.0, 0.1].into(),
            radius: 0.5,
        }),
        Amount::from_m3(0.05),
        &house,
    );
    assert!(world.ignite([2.5, 2.0, 0.1], 1.0, &house));
    run(&mut world, &house, 3);
    assert!(world.fires().count() > 0);
    let points = seen(&world);
    let at_height = |from: f64, to: f64| {
        let of = points.iter().filter(|(at, _)| (from..to).contains(&at[2]));
        of.map(|(_, value)| value[1]).fold(0.0, f32::max)
    };
    let heights = [(0.0, 1.0), (1.0, 2.0), (2.0, HIGH), (HIGH + 0.5, 8.0)].map(|(from, to)| at_height(from, to));
    println!("the flame by height: {heights:?}");
    assert!(heights.is_sorted_by(|low, high| low > high) && heights[2] > 0.0 && heights[3] == 0.0);
}

/// Heavy gas in a yard without a roof lies there asleep, and a wind that gets
/// up over it stirs it. One that is hardly another lets it lie.
#[test]
fn a_wind_that_gets_up_stirs_gas_that_slept() {
    let is_yard = |x: f64, y: f64| (1.0..7.0).contains(&x) && (1.0..7.0).contains(&y);
    let ground = HeightField(move |x, y| if is_yard(x, y) { 0.0 } else { 5.0 });
    let mut world = world(Settings {
        air: AirSettings {
            fades: [1.0e9; 2],
            ..AirSettings::default()
        },
        ..Settings::default()
    });
    let given = Amount::from_m3(12.0);
    world.transfer(End::Outside(POISON), air([4.0, 4.0, 0.5], 2.0), given, &ground);
    let mut seconds = 0;
    while world.air_stats().awake > 0 {
        run(&mut world, &ground, 1);
        seconds += 1;
        assert!(seconds < 300, "it never sleeps: {:?}", world.air_stats());
    }
    println!("asleep after {seconds} s");
    for (wind, stirs) in [(0.3, false), (3.0, true)] {
        world.set_winds(Box::new(move |_, _| [wind, 0.0, 0.0]));
        run(&mut world, &ground, 1);
        assert_eq!(world.air_stats().awake > 0, stirs, "in {wind} m/s");
    }
}

/// A gust is at a place: smoke in it goes further than smoke beside it.
#[test]
fn a_gust_takes_the_smoke_that_it_reaches() {
    let ground = HeightField(|_, _| 0.0);
    let mut world = world(Settings::default());
    world.set_winds(Box::new(|ball, [_, y, _]| {
        assert_eq!(ball, None);
        [if y > 32.0 { 6.0 } else { 2.0 }, 0.0, 0.0]
    }));
    for y in [4.0, 68.0] {
        let given = Amount::from_m3(4.0);
        world.transfer(End::Outside(SMOKE), air([4.0, y, 1.0], 1.5), given, &ground);
    }
    run(&mut world, &ground, 6);
    let mut went = [(0.0, 0.0); 2];
    for brick in world.air() {
        let low = brick.block().min;
        let (along, holds) = &mut went[usize::from(low[1] > 32.0)];
        for (cell, bits, parts) in brick.pockets() {
            let units = f64::from(parts.sum::<f32>()) * f64::from(bits.count_ones()) / 64.0;
            *along += units * (low[0] + (cell % 8) as f64 + 0.5 - 4.0);
            *holds += units;
        }
    }
    let [beside, in_it] = went.map(|(along, holds)| along / holds);
    println!("{in_it:.1} m in the gust, {beside:.1} m beside it");
    assert!(beside > 3.0 && in_it > 2.0 * beside, "{in_it} and {beside} m");
}
