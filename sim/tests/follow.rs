//! A world that is told how another one stands, and steps by itself between.

mod common;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use common::*;
use fluids_sim::*;

/// What one world tells another, and what the other made of it.
#[derive(Default)]
struct Line {
    told: BTreeSet<TileKey>,
    /// The other world's names for the bodies.
    bodies: BTreeMap<BodyId, BodyId>,
}

impl Line {
    fn own(&mut self, id: BodyId, standing: &Standing, to: &mut World) -> BodyId {
        let known = self.bodies.get(&id).copied();
        let is_it = |own: &BodyId| {
            to.stands(*own)
                .is_some_and(|own| own.spec == standing.spec && own.found == standing.found)
        };
        let own = known.filter(is_it).or_else(|| {
            let made = (0..64).map(BodyId).find(is_it);
            made.filter(|_| !standing.found)
        });
        let own = own.unwrap_or_else(|| to.find_body(standing));
        self.bodies.insert(id, own);
        own
    }

    /// Brings the squares of `from` that `pick` takes over to `to`. Returns
    /// how many there were.
    fn tell(&mut self, from: &mut World, to: &mut World, terrain: &dyn Terrain, pick: impl Fn(TileKey) -> bool) {
        let keys: Vec<TileKey> = from.stirred().into_iter().filter(|key| pick(*key)).collect();
        for key in keys {
            let mut bytes = Vec::new();
            let square = from.saved_square(key).map(|square| {
                square.write(&mut bytes);
                let mut square = SavedSquare::read(&mut &bytes[..]).expect("a square");
                if let Some(id) = square.body() {
                    let standing = from.stands(id).expect("a square's body");
                    square.keep_in(self.own(id, &standing, to));
                }
                square
            });
            match square {
                Some(_) => _ = self.told.insert(key),
                None if !self.told.remove(&key) => continue,
                None => {}
            }
            to.put_squares([(key, square)], terrain);
        }
        self.level(from, to);
    }

    fn level(&mut self, from: &World, to: &mut World) {
        for (id, standing) in from.standing() {
            let own = self.own(id, &standing, to);
            to.stand(own, &standing);
        }
    }

    /// Puts back what `to` did where `from` did nothing.
    fn put_right(&mut self, to: &mut World, terrain: &dyn Terrain) {
        for key in to.stirred() {
            if !self.told.contains(&key) && to.off(key, None) > 0.0 {
                to.put_squares([(key, None)], terrain);
            }
        }
    }
}

/// The largest difference between two surfaces over a rectangle, in metres.
fn apart(a: &World, b: &World, size: [f64; 2]) -> f64 {
    let [w, h] = size.map(|size| (size * 2.0) as i32);
    let at = |n: i32| f64::from(n) * 0.5 + 0.25;
    (0..h)
        .flat_map(|j| (0..w).map(move |i| [at(i), at(j), 0.0]))
        .map(|point| match (a.sample(point), b.sample(point)) {
            (Some(a), Some(b)) => (a.surface - b.surface).abs(),
            (None, None) => 0.0,
            (one, other) => one.or(other).expect("one of them is wet").depth,
        })
        .fold(0.0, f64::max)
}

/// A lake behind a wall at 64 m that breaks, a valley, and a pond at its end.
fn valley(x: f64, y: f64, broken: bool) -> f64 {
    let inside = (0.0..190.0).contains(&x) && (0.0..64.0).contains(&y);
    let wall = (64.0..65.0).contains(&x) && !(broken && (28.0..36.0).contains(&y));
    let pond = (150.0..180.0).contains(&x) && (10.0..50.0).contains(&y);
    if !inside || wall {
        8.0
    } else if pond {
        -2.0
    } else {
        noise(x, y) * 0.3
    }
}

const SIZE: [f64; 2] = [192.0, 64.0];

fn level(ground: &dyn Terrain) -> World {
    let mut world = world(Settings::default());
    world.add_body(pool(WATER, [0.0, 0.0], [64.0, 64.0], 4.0), ground);
    world.add_body(pool(WATER, [150.0, 10.0], [180.0, 50.0], -0.5), ground);
    world
}

fn breaks(world: &mut World, ground: &dyn Terrain) {
    world.terrain_changed(
        &Area::Flat {
            min: [64.0, 28.0],
            max: [65.0, 36.0],
        },
        ground,
    );
}

#[test]
fn a_world_that_comes_late_catches_up() {
    let broken = Cell::new(false);
    let ground = HeightField(|x, y| valley(x, y, broken.get()));
    let mut first = level(&ground);
    broken.set(true);
    breaks(&mut first, &ground);
    for _ in 0..200 {
        first.step(&ground);
    }
    // The second has the ground as it is now, and the bodies as they were made.
    let mut second = level(&ground);
    let mut line = Line::default();
    line.tell(&mut first, &mut second, &ground, |_| true);
    line.put_right(&mut second, &ground);
    assert_exact(&second);
    let at_once = apart(&first, &second, SIZE);
    println!("{at_once} m apart at once");
    assert!(at_once < 0.001, "{at_once}");
    // Left alone it goes on much as the first does.
    for _ in 0..60 {
        first.step(&ground);
        second.step(&ground);
    }
    let alone = apart(&first, &second, SIZE);
    println!("{alone} m apart after 60 steps");
    // A front over rough ground spreads what rounding the speeds left out.
    assert!(alone < 0.05, "{alone}");
    // Told of what moves until it rests, it comes to rest alike.
    for step in 0..60_000 {
        if first.stats().awake == 0 {
            break;
        }
        first.step(&ground);
        second.step(&ground);
        if step % 15 == 0 {
            line.tell(&mut first, &mut second, &ground, |_| true);
        }
    }
    line.tell(&mut first, &mut second, &ground, |_| true);
    line.put_right(&mut second, &ground);
    assert_exact(&second);
    let rest = apart(&first, &second, SIZE);
    println!("{rest} m apart at rest, {:?} and {:?}", first.stats(), second.stats());
    assert!(rest < 0.001, "{rest}");
}

#[test]
fn a_world_that_went_its_own_way_is_brought_back() {
    let broken = Cell::new(false);
    let ground = HeightField(|x, y| valley(x, y, broken.get()));
    let mut first = level(&ground);
    let mut second = level(&ground);
    first.stirred();
    // Here the wall broke, and there it did not.
    broken.set(true);
    breaks(&mut second, &ground);
    for _ in 0..200 {
        second.step(&ground);
    }
    assert!(apart(&first, &second, SIZE) > 0.5);
    let mut line = Line::default();
    broken.set(false);
    for key in second.stirred() {
        second.put_squares([(key, None)], &ground);
    }
    for id in [BodyId(0), BodyId(1)] {
        let stood = second.stood(id).expect("made with the level");
        second.stand(id, &stood);
    }
    line.level(&first, &mut second);
    assert_exact(&second);
    assert_eq!(apart(&first, &second, SIZE), 0.0);
    assert_eq!(first.stats(), second.stats());
}

#[test]
fn squares_told_a_few_at_a_time_still_agree_in_the_end() {
    let broken = Cell::new(false);
    let ground = HeightField(|x, y| valley(x, y, broken.get()));
    let mut first = level(&ground);
    let mut second = level(&ground);
    broken.set(true);
    breaks(&mut first, &ground);
    let mut line = Line::default();
    let mut late = BTreeSet::new();
    let mut worst: f64 = 0.0;
    for step in 0..60_000 {
        if first.stats().awake == 0 && late.is_empty() {
            break;
        }
        // The second hears of the wall 5 steps late.
        if step == 5 {
            breaks(&mut second, &ground);
        }
        first.step(&ground);
        second.step(&ground);
        // One square in each two steps, the one that waits longest.
        late.extend(first.stirred());
        if step % 2 == 0
            && let Some(key) = late
                .iter()
                .copied()
                .min_by_key(|key| (key.x * 7 + key.y * 3 + step / 2) % 24)
        {
            late.remove(&key);
            let square = first.saved_square(key).map(|mut square| {
                if let Some(id) = square.body() {
                    let standing = first.stands(id).expect("a square's body");
                    square.keep_in(line.own(id, &standing, &mut second));
                }
                square
            });
            if square.is_some() || line.told.contains(&key) {
                line.told.insert(key);
                second.put_squares([(key, square)], &ground);
            }
            line.level(&first, &mut second);
        }
        if step == 300 {
            worst = apart(&first, &second, SIZE);
        }
    }
    println!("{worst} m apart after 300 steps");
    line.put_right(&mut second, &ground);
    line.level(&first, &mut second);
    assert_exact(&second);
    let rest = apart(&first, &second, SIZE);
    println!("{rest} m apart at rest");
    assert!(rest < 0.01, "{rest}");
}
