//! Gate 5: order independence. The same world cut into tiles of different
//! sizes (4, 7, 16, 32 and one tile of 40), stepped with its tiles in
//! different orders (as listed, reversed, shuffled) and on 1 to 4 threads,
//! gives identical bits after every step.
//!
//! Expected (KERNEL.md sections 2 and 8): every phase is a pure function of
//! the previous step's state; a tile reads the old state of its columns and
//! a halo of 3 around them and writes only its own columns, into a second
//! buffer; each item a tile computes in its halo is the same function of
//! the same old state as when its owner computes it; and the only
//! reductions (a segment's outflow and net flux, its amount in transit) are
//! integer sums, which are associative and commutative. So neither the
//! tile size, nor the order, nor the thread count can change a bit.
//!
//! The state is chosen to reach every branch: a 2D dam break over a rough
//! bed with dry islands (wetting and drying), caves (full segments under
//! ceilings and their links), a reservoir edge, friction, water falling off
//! ledges, thin films, and cells kicked outward at the clamp velocity on all
//! four faces. A well-stepped flow never gives `2h` a step (KERNEL.md
//! section 4), so the kick is how the outflow limiter is reached. The
//! test also asserts that moving links cross tile edges and touch tile
//! corners at the small sizes, where the halo comes from up to eight
//! neighbours.
//!
//! Both tests run again with the settle drag on (KERNEL.md section 7): it
//! is a function of the link's old velocity and the level's constants, so
//! the same argument holds. Those runs also assert that the drag acted
//! (slow moving links in the reference).

mod common;
use common::*;
use fluids_sim::kernel::transport;
use fluids_sim::{GridSpec, LevelConsts, LinkView, Schedule, SegmentSpec, Settle, TileSet};

const NX: usize = 40;
const NY: usize = 32;

fn spec() -> (GridSpec, LevelConsts) {
    let (nx, ny) = (NX, NY);
    let k = LevelConsts::new(0, 2);
    let mut columns = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            let bed = delta(0.2 * hash01(i as u64, j as u64, 3) + if (i / 5 + j / 4) % 6 == 0 { 0.9 } else { 0.0 });
            let level = if i < nx / 3 { delta(1.2) } else { delta(0.3) };
            let wet = |floor: i32| (i64::from(level - floor)).max(0);
            if i % 9 == 4 && j % 9 == 4 && i > nx / 2 {
                // Water on a 2 m ledge above dry ground, falling over four edges.
                columns.push(vec![SegmentSpec::open(delta(2.0), amount_for_depth(0.3))]);
            } else if i == nx - 1 {
                columns.push(vec![SegmentSpec {
                    floor: bed,
                    ceiling: None,
                    amount: wet(bed),
                    fixed: true,
                }]);
            } else if (i * 7 + j * 3) % 11 == 0 {
                let ceiling = bed + delta(0.4);
                columns.push(vec![
                    SegmentSpec {
                        floor: bed,
                        ceiling: Some(ceiling),
                        amount: wet(bed).min(i64::from(ceiling - bed)),
                        fixed: false,
                    },
                    SegmentSpec::open(ceiling + delta(0.1), wet(ceiling + delta(0.1))),
                ]);
            } else {
                // A thin film (2 units) on some dry cells.
                let a = wet(bed);
                columns.push(vec![SegmentSpec::open(
                    bed,
                    if a == 0 && (i + j) % 3 == 0 { 2 } else { a },
                )]);
            }
        }
    }
    (GridSpec { nx, ny, columns }, k)
}

/// The scene in tiles of `t`: kick every 13th wet open segment outward at
/// the clamp on all four faces, so its outflow is 4 h / 2 = 2 h, twice what
/// it holds. With the settle drag `drag`.
fn scene(t: usize, drag: Settle) -> TileSet {
    let (spec, k) = spec();
    let mut c = TileSet::with_tile(&spec, k, &water(40), t);
    c.set_settle(drag);
    let links = c.links();
    for &s in c.segment_ids().iter().step_by(13) {
        let (i, j, kk) = s;
        if c.amount(i, j, kk) == 0 || c.cap(i, j, kk) != i64::from(fluids_sim::units::OPEN) {
            continue;
        }
        for l in &links {
            if l.a == s {
                c.set_velocity(l.id, fluids_sim::units::C_MAX);
            } else if l.b == s {
                c.set_velocity(l.id, -fluids_sim::units::C_MAX);
            }
        }
    }
    c
}

/// A deterministic permutation of 0..n.
fn shuffled(n: usize, seed: u64) -> Vec<u32> {
    let mut v: Vec<u32> = (0..n as u32).collect();
    let mut s = seed;
    for i in (1..n).rev() {
        s = s
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        v.swap(i, (s >> 33) as usize % (i + 1));
    }
    v
}

/// Moving links (nonzero flux) that cross a tile edge in tiles of `t`, and
/// those of them with an end on a tile corner column.
fn crossings(links: &[LinkView], t: usize) -> (usize, usize) {
    let tile = |(i, j, _): (usize, usize, usize)| (i / t, j / t);
    let corner = |(i, j, _): (usize, usize, usize)| {
        let e = |x: usize| x.is_multiple_of(t) || x % t == t - 1;
        e(i) && e(j)
    };
    let mut edge = 0;
    let mut at_corner = 0;
    for l in links.iter().filter(|l| l.flux != 0 && tile(l.a) != tile(l.b)) {
        edge += 1;
        if corner(l.a) || corner(l.b) {
            at_corner += 1;
        }
    }
    (edge, at_corner)
}

/// Moving links slower than the settle speed (0 when the drag is off).
fn slow(c: &TileSet) -> usize {
    let s = c.consts.settle_ct as i64;
    c.links()
        .iter()
        .filter(|l| l.c != 0 && transport(l.c).abs() < s)
        .count()
}

#[test]
fn every_tile_size_order_and_thread_count_gives_the_same_bits() {
    order_and_threads(Settle::OFF);
}

#[test]
fn every_tile_size_order_and_thread_count_gives_the_same_bits_with_the_settle_drag() {
    order_and_threads(settle(1 << 24));
}

fn order_and_threads(drag: Settle) {
    let base = scene(fluids_sim::tiles::TILE, drag);
    let (nl, ns) = (base.n_links(), base.n_segments());
    let sizes = [4usize, 7, 16, 32, 40];
    let orders: Vec<Vec<Vec<u32>>> = sizes
        .iter()
        .map(|&t| {
            let n = NX.div_ceil(t) * NY.div_ceil(t);
            vec![(0..n as u32).rev().collect(), shuffled(n, 11 + t as u64)]
        })
        .collect();
    let mut runs: Vec<(String, TileSet, usize, usize)> = vec![];
    for (si, &t) in sizes.iter().enumerate() {
        for (name, kind) in [
            ("sequential", 0),
            ("reversed", 1),
            ("shuffled", 2),
            ("2 threads", 3),
            ("3 threads", 4),
            ("4 threads", 5),
        ] {
            runs.push((format!("tile {t}, {name}"), scene(t, drag), si, kind));
        }
    }
    let mut reference = base.clone();
    let mut cross = [(0usize, 0usize); 3];
    let mut slow_steps = 0;
    for _ in 0..400 {
        step(&mut reference);
        slow_steps += slow(&reference);
        let want = snapshot(&reference);
        for (name, c, si, kind) in runs.iter_mut() {
            let sched = match *kind {
                0 => Schedule::Sequential,
                1 => Schedule::Order(&orders[*si][0]),
                2 => Schedule::Order(&orders[*si][1]),
                n => Schedule::Threads(n - 1),
            };
            c.step_with(sched);
            assert!(c.ledger_holds());
            assert_eq!(snapshot(c), want, "{name} differs at step {}", c.steps);
            assert_eq!(c.ledger, reference.ledger);
            assert_eq!(c.limited_segments, reference.limited_segments, "{name}");
        }
        let links = reference.links();
        for (x, t) in cross.iter_mut().zip([4, 7, 16]) {
            let (e, k) = crossings(&links, t);
            x.0 += e;
            x.1 += k;
        }
    }
    let links = reference.links();
    let moving = links.iter().filter(|l| l.flux != 0).count();
    eprintln!(
        "gate 5, settle {drag:?}: {slow_steps} slow moving link-steps; {ns} segments, {nl} links, 400 steps x {} runs (tiles of 4, 7, 16, 32, 40; listed, reversed, shuffled; 1 to 4 threads) bit-identical; \
         {moving} links moving at the end, {} reservoir units booked; outflow limiter acted on {} segment-steps; \
         moving link-steps across tile edges (corners) at tiles of 4: {} ({}), 7: {} ({}), 16: {} ({})",
        runs.len() + 1,
        reference.ledger.boundary,
        reference.limited_segments,
        cross[0].0,
        cross[0].1,
        cross[1].0,
        cross[1].1,
        cross[2].0,
        cross[2].1,
    );
    assert!(
        reference.limited_segments > 0,
        "the scene must exercise the outflow limiter"
    );
    assert!(moving > nl / 4, "the scene must keep most links moving");
    assert_eq!(slow_steps > 0, drag != Settle::OFF, "the drag must act when on");
    for (x, t) in cross.iter().zip([4, 7, 16]) {
        assert!(
            x.0 > 0 && x.1 > 0,
            "tiles of {t}: flow must cross tile edges and corners"
        );
    }
}

fn mixed(t: usize, drag: Settle) -> TileSet {
    let mut c = gate5_mixed(LevelConsts::new(0, 2), t);
    c.set_settle(drag);
    c
}

#[test]
fn components_are_order_independent() {
    components(Settle::OFF);
}

#[test]
fn components_are_order_independent_with_the_settle_drag() {
    components(settle(1 << 24));
}

fn components(drag: Settle) {
    let sizes = [4usize, 7, 16, 32, 40];
    let mut runs: Vec<(String, TileSet, Option<Vec<u32>>, usize)> = vec![];
    for &t in &sizes {
        let n = NX.div_ceil(t) * NY.div_ceil(t);
        runs.push((format!("tile {t}"), mixed(t, drag), None, 1));
        if t == 7 {
            runs.push((
                format!("tile {t}, reversed"),
                mixed(t, drag),
                Some((0..n as u32).rev().collect()),
                1,
            ));
            runs.push((format!("tile {t}, shuffled"), mixed(t, drag), Some(shuffled(n, 5)), 1));
            runs.push((format!("tile {t}, 3 threads"), mixed(t, drag), None, 3));
        }
    }
    let mut reference = mixed(16, drag);
    let tb = reference.table.clone();
    let mut seen = [0usize; 4];
    let mut changes = 0usize;
    let mut last = reference.class_counts();
    let mut slow_steps = 0;
    for _ in 0..300 {
        step(&mut reference);
        slow_steps += slow(&reference);
        let (want, want_cells) = (snapshot(&reference), cells(&reference));
        for (name, c, order, threads) in runs.iter_mut() {
            match order {
                Some(o) => c.step_with(Schedule::Order(o)),
                None => c.step_with(Schedule::Threads(*threads)),
            }
            assert!(c.ledger_holds(), "{name}");
            assert_eq!(snapshot(c), want, "{name} differs at step {}", c.steps);
            assert_eq!(cells(c), want_cells, "{name}'s contents differ at step {}", c.steps);
            assert_eq!(c.ledger, reference.ledger, "{name}");
            let k = c.class_counts();
            for (s, x) in seen.iter_mut().zip([k.0, k.1, k.2, k.3]) {
                *s = (*s).max(x);
            }
        }
        let k = reference.class_counts();
        changes += usize::from(k != last);
        last = k;
    }
    let made = |n: &str| mass_of(&reference, tb.id(n).unwrap());
    eprintln!(
        "gate 5 components, settle {drag:?}: {slow_steps} slow moving link-steps; {} runs x 300 steps bit-identical (cells too); classes at most in any run (empty, uniform, heat, mixed) {seen:?}, the reference's counts changed on {changes} steps; \
         exhaust {} smoke {} vapour {} quanta at the end; {} component bytes",
        runs.len() + 1,
        made("exhaust"),
        made("smoke"),
        made("vapour"),
        reference.component_bytes()
    );
    assert!(seen[1] > 0 && seen[2] > 0 && seen[3] > 0, "every class must occur");
    assert!(changes > 0, "tiles must change class");
    assert_eq!(slow_steps > 0, drag != Settle::OFF, "the drag must act when on");
    assert!(
        made("exhaust") > 0 && made("vapour") > 0 && made("smoke") > 0,
        "the processes must run"
    );
}
