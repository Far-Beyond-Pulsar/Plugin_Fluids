//! Gate 5: order independence. The same initial state stepped with links
//! and segments visited in different orders, in tile order, and on 1 to 4
//! threads gives identical bits after every step.
//!
//! Expected (KERNEL.md section 2): every phase is a pure function of the
//! arrays the previous phase wrote, each output element written by one
//! item, and the only reductions (a segment's outflow and net flux, its
//! amount in transit) are integer sums, which are associative and
//! commutative. So no schedule can change a bit.
//!
//! The state is chosen to reach every branch: a 2D dam break over a rough
//! bed with dry islands (wetting and drying), caves (full segments under
//! ceilings and their links), a reservoir edge, friction, water falling off
//! ledges, thin films, and cells kicked outward at the clamp velocity on all
//! four faces. A well-stepped flow never gives `2h` a step (KERNEL.md
//! section 4), so the kick is how the outflow limiter is reached.

mod common;
use common::*;
use fluids_sim::{Columns, GridSpec, LevelConsts, Schedule, SegmentSpec};

fn scene() -> Columns {
    let (nx, ny) = (40usize, 32usize);
    let k = LevelConsts::new(0, 2, Some(40));
    let upd = k.units_per_delta();
    let mut columns = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            let bed = delta(0.2 * hash01(i as u64, j as u64, 3) + if (i / 5 + j / 4) % 6 == 0 { 0.9 } else { 0.0 });
            let level = if i < nx / 3 { delta(1.2) } else { delta(0.3) };
            let wet = |floor: i32| (i64::from(level - floor) * upd).max(0);
            if i % 9 == 4 && j % 9 == 4 && i > nx / 2 {
                // Water on a 2 m ledge above dry ground, falling over four edges.
                columns.push(vec![SegmentSpec::open(delta(2.0), amount_for_depth(0.3, &k))]);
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
                        amount: wet(bed).min(i64::from(ceiling - bed) * upd),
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
    let mut c = Columns::new(&GridSpec { nx, ny, columns }, k);
    // Kick every 13th wet open cell outward at the clamp on all four faces:
    // its outflow is 4 h / 2 = 2 h, twice what it holds.
    for s in (0..c.n_segments()).step_by(13) {
        if c.amount[s] == 0 || c.cap[s] != fluids_sim::units::OPEN {
            continue;
        }
        for e in &c.seg_link[c.seg_link_start[s] as usize..c.seg_link_start[s + 1] as usize] {
            let l = (e >> 1) as usize;
            c.c[l] = if e & 1 == 1 {
                -fluids_sim::units::C_MAX
            } else {
                fluids_sim::units::C_MAX
            };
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

/// Links and segments in 8x8 column tiles, tiles visited last to first.
fn tile_order(c: &Columns) -> (Vec<u32>, Vec<u32>) {
    let tile = |col: usize| ((col / c.nx) / 8) * c.nx.div_ceil(8) + (col % c.nx) / 8;
    let mut segs: Vec<u32> = (0..c.n_segments() as u32).collect();
    segs.sort_by_key(|&s| std::cmp::Reverse(tile(c.seg_col[s as usize] as usize)));
    let mut links: Vec<u32> = (0..c.n_links as u32).collect();
    links.sort_by_key(|&l| std::cmp::Reverse(tile(c.seg_col[c.link_a[l as usize] as usize] as usize)));
    (links, segs)
}

/// Every schedule's limiter count (they must agree).
fn c_limited(cs: &[Columns]) -> u64 {
    let n = cs[0].limited_segments;
    assert!(cs.iter().all(|c| c.limited_segments == n));
    n
}

#[test]
fn every_schedule_gives_the_same_bits() {
    let base = scene();
    let (nl, ns) = (base.n_links, base.n_segments());
    let rev_l: Vec<u32> = (0..nl as u32).rev().collect();
    let rev_s: Vec<u32> = (0..ns as u32).rev().collect();
    let (rnd_l, rnd_s) = (shuffled(nl, 11), shuffled(ns, 12));
    let (tile_l, tile_s) = tile_order(&base);
    let schedules: Vec<(&str, Schedule)> = vec![
        (
            "reversed",
            Schedule::Order {
                links: &rev_l,
                segments: &rev_s,
            },
        ),
        (
            "random",
            Schedule::Order {
                links: &rnd_l,
                segments: &rnd_s,
            },
        ),
        (
            "tiles",
            Schedule::Order {
                links: &tile_l,
                segments: &tile_s,
            },
        ),
        ("2 threads", Schedule::Threads(2)),
        ("3 threads", Schedule::Threads(3)),
        ("4 threads", Schedule::Threads(4)),
    ];
    let mut reference = base.clone();
    let mut others: Vec<Columns> = schedules.iter().map(|_| base.clone()).collect();
    for _ in 0..400 {
        step(&mut reference);
        for ((name, sched), c) in schedules.iter().zip(others.iter_mut()) {
            c.step_with(*sched);
            assert!(c.ledger_holds());
            assert_eq!(snapshot(c), snapshot(&reference), "{name} differs at step {}", c.steps);
            assert_eq!(c.ledger, reference.ledger);
        }
        assert_eq!(c_limited(&others), reference.limited_segments);
    }
    let moving = reference.flux.iter().filter(|&&f| f != 0).count();
    eprintln!(
        "gate 5: {} segments, {} links, 400 steps x {} schedules bit-identical; {moving} links moving at the end, {} reservoir units booked; outflow limiter acted on {} segment-steps",
        ns,
        nl,
        schedules.len() + 1,
        reference.ledger.boundary,
        reference.limited_segments
    );
    assert!(
        reference.limited_segments > 0,
        "the scene must exercise the outflow limiter"
    );
    assert!(moving > nl / 4, "the scene must keep most links moving");
}
