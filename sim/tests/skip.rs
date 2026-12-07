//! f1 step 3a: exact tile skipping and the quiesce policy (KERNEL.md
//! section 10).
//!
//! Expected values, derived before the runs:
//!
//! 1. Same bits. A tile's step is a pure function of its window (the tile
//!    and its eight neighbours before the step, KERNEL.md section 8). A tile
//!    is left out only when no tile of its window changed a bit in the last
//!    step and no edit touched one since, so stepping it would give the
//!    state it holds. So skipping changes no bit: the state hash after every
//!    step equals the hash with every tile stepped, for every tile size,
//!    order and thread count.
//! 2. Rest costs nothing. A lake at rest is a fixed point of the step
//!    (gate 1), so the first step changes no tile and queues nothing: zero
//!    tile steps on every later step.
//! 3. Cost follows what is awake. The queue is the union of the windows of
//!    the tiles that changed; on a flat lake the disturbance's tiles are the
//!    same tiles, translated, whatever the world's size, until it reaches
//!    an edge.
//! 4. Wake reaches only where the signal can. A column's new state reads
//!    columns within 3 (the halo), so after `k` steps the changed columns
//!    lie within `3 k` of the edit, and the tiles of step `k` lie within one
//!    tile of the region within `3 (k - 1)`. With friction every state rests
//!    by the bound of KERNEL.md section 3 (`rest_bound`), and a lake at rest
//!    is asleep one step after.
//! 5. Ledger: skipping moves nothing, so the total is the same integer
//!    after every step, through sleep and wake, with edits between steps.
//! 6. Quiesce: see `quiesce_*` below.

mod common;
use common::*;
use fluids_sim::tiles::Quiesce;
use fluids_sim::{GridSpec, LevelConsts, LinkId, Schedule, SegmentSpec, TileSet};
use std::collections::{HashMap, HashSet};

/// Runs in debug builds are cut to this fraction of their steps (the
/// arithmetic is the same; debug only checks the overflow assertions).
fn steps(n: u64) -> u64 {
    if cfg!(debug_assertions) { n.div_ceil(10) } else { n }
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

/// A channel of `n` open columns in tiles of `t`.
fn channel_t(k: LevelConsts, n: usize, t: usize, depth: impl Fn(f64) -> f64) -> TileSet {
    let h = dx(k.level);
    let columns = (0..n)
        .map(|i| {
            vec![SegmentSpec::open(
                0,
                amount_for_depth(depth((i as f64 + 0.5) * h).max(0.0)),
            )]
        })
        .collect();
    TileSet::with_tile(&GridSpec { nx: n, ny: 1, columns }, k, &water(40), t)
}

/// A flat lake `depth_m` deep over a flat bed, `n x n` columns in tiles of
/// `t`, friction Chezy 40, level 0, one substep.
fn flat_lake(n: usize, t: usize, depth_m: f64) -> TileSet {
    let columns = vec![vec![SegmentSpec::open(0, amount_for_depth(depth_m))]; n * n];
    TileSet::with_tile(
        &GridSpec { nx: n, ny: n, columns },
        LevelConsts::new(0, 1),
        &water(40),
        t,
    )
}

/// The deepest opening any link can have: the highest head over the
/// lowest floor (an upper bound of `h_max` in `rest_bound`).
fn deepest(c: &TileSet) -> i64 {
    let ids = c.segment_ids();
    let floor = |&(i, j, k): &(usize, usize, usize)| {
        let (h, v, cap) = (c.head(i, j, k), c.amount(i, j, k), c.cap(i, j, k));
        if v > cap {
            h - (v - cap) * c.slot_k(i, j, k) - cap
        } else {
            h - v
        }
    };
    let hi = ids.iter().map(|&(i, j, k)| c.head(i, j, k)).max().unwrap();
    hi - ids.iter().map(floor).min().unwrap()
}

/// A scene in tiles of a given size.
type MakeT = Box<dyn Fn(usize) -> TileSet>;
/// A scene.
type Make = Box<dyn Fn() -> TileSet>;

// ---- gate 1: same bits ----

/// Steps `make(t)` with every tile (the reference) and with skipping in
/// four schedules, comparing the state hash after every step. Returns the
/// tile steps of the skipping run and of the reference.
fn same_bits(name: &str, make: &dyn Fn(usize) -> TileSet, t: usize, n: u64) -> (u64, u64) {
    let mut reference = make(t);
    reference.set_skipping(false);
    let nt = reference.tiles.len();
    let orders = [(0..nt as u32).rev().collect::<Vec<u32>>(), shuffled(nt, 17 + t as u64)];
    let mut runs: Vec<(&str, TileSet)> = ["listed", "reversed", "shuffled", "4 threads"]
        .into_iter()
        .map(|s| (s, make(t)))
        .collect();
    for _ in 0..n {
        step(&mut reference);
        let want = reference.state_hash();
        for (kind, c) in runs.iter_mut() {
            match *kind {
                "listed" => c.step(),
                "reversed" => c.step_with(Schedule::Order(&orders[0])),
                "shuffled" => c.step_with(Schedule::Order(&orders[1])),
                _ => c.step_with(Schedule::Threads(4)),
            }
            assert_eq!(
                c.state_hash(),
                want,
                "{name}, tile {t}, {kind}: differs at step {}",
                c.steps
            );
        }
    }
    (runs[0].1.tile_steps(), reference.tile_steps())
}

#[test]
fn skipping_gives_the_same_bits() {
    let pi = std::f64::consts::PI;
    let scenes: Vec<(&str, MakeT, u64)> = vec![
        (
            "gate 5 one liquid",
            Box::new(|t| gate5_scene(LevelConsts::new(0, 2), &water(40), t)),
            steps(400),
        ),
        (
            "gate 5 mixed",
            Box::new(|t| gate5_mixed(LevelConsts::new(0, 2), t)),
            steps(300),
        ),
        (
            "dam break, dry bed",
            Box::new(|t| channel_t(LevelConsts::new(1, 4), 200, t, |x| if x < 50.0 { 1.0 } else { 0.0 })),
            steps(900),
        ),
        (
            "sloshing basin",
            Box::new(move |t| channel_t(LevelConsts::new(0, 1), 128, t, |x| 2.0 + 0.01 * (pi * x / 32.0).cos())),
            steps(3000),
        ),
        // To exact rest (195,051 steps) and on, so the tail where tiles
        // sleep and wake is covered.
        ("two basins", Box::new(|t| basins(t).0), steps(196_000)),
    ];
    for (name, make, n) in &scenes {
        for t in [4usize, 7, 32] {
            let (skip, all) = same_bits(name, make.as_ref(), t, *n);
            eprintln!(
                "gate 1 (same bits) {name}, tile {t}: {n} steps x 4 schedules bit-identical; tile steps {skip} against {all} ({:.1} %)",
                100.0 * skip as f64 / all as f64
            );
            if *name == "dam break, dry bed" || (*name == "two basins" && !cfg!(debug_assertions)) {
                assert!(skip < all, "{name}: no tile slept");
            }
        }
    }
}

// ---- gate 2: rest costs nothing ----

#[test]
fn rest_costs_nothing() {
    let heat = || {
        let mut c = flat_lake(128, 32, 1.0);
        for j in 0..128 {
            for i in 0..128 {
                c.set_temperature(i, j, 0, 283_150 + ((i * 7919 + j * 104_729) % 20_000) as u32);
            }
        }
        c
    };
    let scenes: Vec<(&str, TileSet)> = vec![
        ("gate 1 lake, level 0", rough_lake(0, 96, 64, 32).0),
        ("gate 1 lake, level 3", rough_lake(3, 64, 48, 32).0),
        ("gate 1 lake, level 0, tiles of 7", rough_lake(0, 96, 64, 7).0),
        ("flat lake", flat_lake(128, 32, 1.0)),
        ("flat lake, a temperature a column (Heat tiles)", heat()),
    ];
    for (name, mut c) in scenes {
        let n = c.tiles.len();
        // Every tile holds water, so every tile is queued and stepped once.
        assert_eq!(c.awake(), n, "{name}");
        step(&mut c);
        assert_eq!(c.stepped().len(), n, "{name}");
        let after = c.tile_steps();
        for _ in 0..10_000 {
            step(&mut c);
            assert!(c.stepped().is_empty(), "{name}: tiles stepped at step {}", c.steps);
        }
        assert_eq!(c.tile_steps(), after, "{name}");
        assert_eq!(c.awake(), 0);
        eprintln!("gate 2 (rest costs nothing) {name}: {n} tiles stepped once, then 0 tile steps for 10000 steps");
    }
}

// ---- gate 3: cost follows what is awake ----

#[test]
fn cost_follows_what_is_awake() {
    let t = 8;
    let (small_n, big_n) = (64usize, 256usize);
    let mut small = flat_lake(small_n, t, 1.0);
    let mut big = flat_lake(big_n, t, 1.0);
    step(&mut small);
    step(&mut big);
    assert_eq!((small.awake(), big.awake()), (0, 0));
    // The same column of the same tile alignment in each (32 and 128 are
    // multiples of 8): the 16-times-larger world sees the same disturbance.
    let d = amount_for_depth(0.05) as i128;
    small.add_base(32, 32, 0, d);
    big.add_base(128, 128, 0, d);
    let (ntx_s, shift) = (small_n / t, ((big_n - small_n) / 2 / t) as i64);
    let tiles_of = |c: &TileSet| -> Vec<(i64, i64)> {
        let mut v: Vec<(i64, i64)> = c
            .stepped()
            .iter()
            .map(|&ti| (c.tiles[ti as usize].tx, c.tiles[ti as usize].ty))
            .collect();
        v.sort_unstable();
        v
    };
    let mut equal = 0;
    loop {
        step(&mut small);
        step(&mut big);
        let s = tiles_of(&small);
        let edge = s
            .iter()
            .any(|&(x, y)| x == 0 || y == 0 || x == ntx_s as i64 - 1 || y == ntx_s as i64 - 1);
        if edge {
            break;
        }
        let b: Vec<(i64, i64)> = tiles_of(&big).iter().map(|&(x, y)| (x - shift, y - shift)).collect();
        assert_eq!(s, b, "step {}: the tiles stepped differ", small.steps);
        equal += 1;
    }
    eprintln!(
        "gate 3 (cost follows what is awake): {} and {} tiles; the same tiles (translated) stepped for {equal} steps until the disturbance reached the small world's edge tiles",
        small.tiles.len(),
        big.tiles.len()
    );
    assert!(equal >= 4, "the disturbance reached an edge after {equal} steps");
}

// ---- gate 4: wake reaches only where the signal can, and sleeps again ----

/// Per column: its segments' amounts and its owned links' state.
fn columns_state(c: &TileSet) -> HashMap<(usize, usize), Vec<i64>> {
    let mut m: HashMap<(usize, usize), Vec<i64>> = HashMap::new();
    for (i, j, k) in c.segment_ids() {
        m.entry((i, j)).or_default().push(c.amount(i, j, k));
    }
    for l in c.links() {
        m.entry((l.a.0, l.a.1)).or_default().extend([l.c, l.r, l.flux]);
    }
    m
}

#[test]
fn wake_reaches_only_where_the_signal_can() {
    let t = 8;
    let (mut c, _, _) = rough_lake(0, 64, 48, t);
    step(&mut c);
    assert_eq!(c.awake(), 0);
    // The wet open column nearest the centre.
    let (i0, j0) = (0..64usize)
        .flat_map(|i| (0..48usize).map(move |j| (i, j)))
        .filter(|&(i, j)| {
            c.segments(i, j) == 1 && c.amount(i, j, 0) > 0 && c.cap(i, j, 0) == i64::from(fluids_sim::units::OPEN)
        })
        .min_by_key(|&(i, j)| (i as i64 - 32).abs().max((j as i64 - 24).abs()))
        .unwrap();
    c.add_base(i0, j0, 0, amount_for_depth(0.02) as i128);
    let cheb = |i: usize, j: usize| (i as i64 - i0 as i64).abs().max((j as i64 - j0 as i64).abs());
    let mut prev = columns_state(&c);
    let mut h_max = deepest(&c);
    let mut k = 0u64;
    let mut max_awake = 0;
    while c.awake() > 0 {
        k += 1;
        step(&mut c);
        h_max = h_max.max(deepest(&c));
        let now = columns_state(&c);
        for (&(i, j), v) in &now {
            if prev[&(i, j)] != *v {
                assert!(
                    cheb(i, j) <= 3 * k as i64,
                    "column ({i}, {j}) changed at step {k}, past 3k"
                );
            }
        }
        // Tiles meeting the region within 3 (k - 1), and one tile around.
        let r = 3 * (k as i64 - 1);
        let span = |c0: usize| {
            (
                (c0 as i64 - r).div_euclid(t as i64) - 1,
                (c0 as i64 + r).div_euclid(t as i64) + 1,
            )
        };
        let ((x0, x1), (y0, y1)) = (span(i0), span(j0));
        for &ti in c.stepped() {
            let tile = &c.tiles[ti as usize];
            assert!(
                (x0..=x1).contains(&tile.tx) && (y0..=y1).contains(&tile.ty),
                "tile ({}, {}) stepped at step {k}, outside the bound",
                tile.tx,
                tile.ty
            );
        }
        max_awake = max_awake.max(c.stepped().len());
        prev = now;
        assert!(k <= rest_bound(&c.consts, h_max) + 1, "not asleep by the rest bound");
    }
    eprintln!(
        "gate 4 (wake bound): drop at ({i0}, {j0}); every changed column within 3k and every stepped tile within one tile of the 3(k-1) region at every step; asleep again after {k} steps (bound {}), at most {max_awake} of {} tiles stepped, {} tile steps",
        rest_bound(&c.consts, h_max) + 1,
        c.tiles.len(),
        c.tile_steps()
    );
}

// ---- gate 5: the ledger through sleep and wake ----

#[test]
fn ledger_holds_through_sleep_and_wake() {
    let (mut c, _, _) = rough_lake(0, 32, 24, 4);
    let initial = c.total();
    step(&mut c);
    let wet: Vec<(usize, usize)> = (0..32usize)
        .flat_map(|i| (0..24usize).map(move |j| (i, j)))
        .filter(|&(i, j)| c.segments(i, j) == 1 && c.amount(i, j, 0) > 300)
        .collect();
    let mut rounds = vec![];
    for (n, &(i, j)) in wet.iter().step_by(wet.len() / 5).enumerate() {
        match n % 3 {
            0 => c.add_base(i, j, 0, 200),
            1 => c.add_base(i, j, 0, -150),
            _ => {
                let l = c.links().into_iter().find(|l| l.a == (i, j, 0)).unwrap();
                c.set_velocity(l.id, 1 << 56);
            }
        }
        let mut h_max = deepest(&c);
        let start = c.steps;
        let mut mid_edit = n == 2;
        while c.awake() > 0 {
            step(&mut c);
            assert_eq!(c.total(), initial + c.ledger.boundary, "volume at step {}", c.steps);
            h_max = h_max.max(deepest(&c));
            if mid_edit && c.steps == start + 20 {
                // An edit while the tiles are awake.
                c.add_base(wet[0].0, wet[0].1, 0, 77);
                mid_edit = false;
            }
            assert!(c.steps - start <= rest_bound(&c.consts, h_max) + 1);
        }
        rounds.push(c.steps - start);
    }
    eprintln!(
        "gate 5 (ledger): {} edits, each followed by steps to sleep ({rounds:?}); the total equals initial plus booked after every step",
        rounds.len()
    );
}

/// Every edit entry point, applied to a set whose tiles all sleep, then
/// stepped: the same bits as the same edit on a set that steps every tile.
/// A writer that forgot to queue its tile would leave it asleep and differ.
#[test]
fn every_edit_wakes_its_tile() {
    let tb = sample_table();
    let f = fluid_of(&tb, "water", 293_150);
    let id = |n: &str| f.table.id(n).unwrap();
    let (dye, water_id, brine) = (id("dye"), id("water"), id("brine"));
    let make = || {
        let columns = vec![vec![SegmentSpec::open(0, amount_for_depth(0.5))]; 16 * 16];
        TileSet::with_tile(
            &GridSpec {
                nx: 16,
                ny: 16,
                columns,
            },
            LevelConsts::new(0, 1),
            &f,
            4,
        )
    };
    let mut on = make();
    let mut off = make();
    off.set_skipping(false);
    let link =
        |c: &TileSet, i: usize, j: usize| -> LinkId { c.links().into_iter().find(|l| l.a == (i, j, 0)).unwrap().id };
    type Edit<'a> = Box<dyn Fn(&mut TileSet) + 'a>;
    let edits: Vec<(&str, Edit<'_>)> = vec![
        ("add_base", Box::new(|c| c.add_base(1, 1, 0, 500))),
        ("add_base, removing", Box::new(|c| c.add_base(5, 1, 0, -300))),
        (
            "set_temperature",
            Box::new(|c| {
                let _ = c.set_temperature(9, 1, 0, 300_000);
            }),
        ),
        (
            "add_energy",
            Box::new(|c| {
                let _ = c.add_energy(13, 1, 0, 1 << 50);
            }),
        ),
        (
            "add_mass",
            Box::new(move |c| {
                let _ = c.add_mass(1, 5, 0, dye, 1 << 30, 290_000);
            }),
        ),
        (
            "remove_mass",
            Box::new(move |c| {
                let _ = c.remove_mass(5, 5, 0, water_id, 1 << 30);
            }),
        ),
        (
            "set_cell",
            Box::new(move |c| {
                let x = c.cell(9, 5, 0);
                let m = x.parts[0].mass;
                c.set_cell(9, 5, 0, &cell_of(&[(water_id, m / 2), (brine, m / 3)], x.energy));
            }),
        ),
        (
            "set_velocity",
            Box::new(move |c| {
                let l = link(c, 13, 13);
                c.set_velocity(l, 1 << 58)
            }),
        ),
    ];
    for (name, edit) in &edits {
        // Asleep first, so a missed wake would show.
        let mut n = 0;
        while on.awake() > 0 && n < 50_000 {
            step(&mut on);
            step(&mut off);
            assert_eq!(on.state_hash(), off.state_hash());
            n += 1;
        }
        assert_eq!(on.awake(), 0, "{name}: the set did not sleep");
        edit(&mut on);
        edit(&mut off);
        assert!(on.awake() > 0, "{name} queued nothing");
        for _ in 0..30 {
            step(&mut on);
            step(&mut off);
            assert_eq!(
                on.state_hash(),
                off.state_hash(),
                "{name}: differs at step {}",
                on.steps
            );
        }
    }
}

// ---- gate 6: the quiesce policy ----

/// The policy for a scene with speed `s = 2^-e` Courant and `m` steps,
/// and the steps it adds to `N(s)` (below), derived:
///
/// - the basins (two substeps, level 0) take `s = 2^-12` (7 mm/s at 0.25 m
///   and 120 steps a second): above the measured tail's velocities (under
///   5e-4 from step 105,000), so the policy acts in the tail it is meant
///   for; `m = 120`, one simulated second of calm;
/// - head: chosen so that it never decides. If every link's velocity is
///   under `s` at steps `n` and `n + 1`, then at step `n + 1` gravity's
///   change of a link's velocity, `G dP_eff`, is under `|c*| + |c_adv|`,
///   with `|c*| = |c'| (1 + kappa |c_old|) < s (1 + kappa s)` (friction
///   divides by that) and the advected velocity a convex combination of
///   velocities under `s`. So `G |dP_eff| < s (2 + kappa s)`, or the static
///   rule zeroed `c'` with `|dP|` within its band (at most `K`). The
///   integer head difference differs from `dP_eff` by the two ends'
///   amounts in transit, under one unit a link times `K` each: at most
///   `4 K` a side for a column's four faces. `K` is the largest head a unit
///   moves in the scene: the stiffest slot, or 1 with none. So
///   `head = ceil(s (2 + kappa_max s) / G) + 8 K + 1`, with `kappa_max` at
///   a depth of one delta, makes every such state calm.
///
/// Then the step by which every tile sleeps: friction brings every
/// amplitude under `s` by `N(s) = 3 pi (1 + kappa / 2) (1 + 2^-13) /
/// (4 kappa s)` (KERNEL.md section 3, `kappa` at the deepest opening; the
/// act only sets velocities and fluxes to zero, never a head, so it adds
/// no energy). From step `N(s) + 1` every stepped tile is calm on every
/// step, and counters only grow. A step after which a tile is still queued
/// has a tile that changed and was not quiesced, so its counter was under
/// `m`; that can happen at most `m` times a tile. So every tile sleeps by
/// `N(s) + 2 + T m` with `T` tiles.
fn derived_policy(c: &TileSet, e: u32, m: u32) -> (Quiesce, u64) {
    let k = c.consts;
    let g = k.g62 as f64 / 2f64.powi(62);
    let s = 2f64.powi(-(e as i32));
    let kf = water(40).table.get(0).friction as f64 * 2f64.powi(k.level as i32 - 28);
    let ids = c.segment_ids();
    let kk = ids.iter().map(|&(i, j, x)| c.slot_k(i, j, x).max(1)).max().unwrap() as f64;
    let head = (s * (2.0 + kf * s) / g).ceil() + 8.0 * kk + 1.0;
    let p = Quiesce {
        head: head as i32,
        speed: 1u64 << (62 - e),
        steps: m,
    };
    (p, m as u64 * c.tiles.len() as u64 + 2)
}

fn basins_policy(c: &TileSet) -> (Quiesce, u64) {
    derived_policy(c, 12, 120)
}

/// `N(s)` for the deepest opening `h_max` (delta).
fn speed_bound(k: &LevelConsts, h_max: i64, s: f64) -> u64 {
    let kf = water(40).table.get(0).friction as f64 * 2f64.powi(k.level as i32 - 28);
    let kappa = kf / h_max as f64;
    (3.0 * std::f64::consts::PI * (1.0 + kappa / 2.0) * (1.0 + 2f64.powi(-13)) / (4.0 * kappa * s)).ceil() as u64
}

#[test]
fn quiesce_puts_the_basins_to_sleep() {
    let (mut c, _) = basins(4);
    let (p, tail) = basins_policy(&c);
    c.set_quiesce(Some(p));
    let total = c.total();
    let mut h_max = deepest(&c);
    let mut quiesced = 0usize;
    let mut first = None;
    while c.awake() > 0 {
        // The same step with the policy off: the act changes no amount.
        let mut off = c.clone();
        off.set_quiesce(None);
        off.step();
        step(&mut c);
        assert_eq!(c.snapshot().0, off.snapshot().0, "amounts differ at step {}", c.steps);
        assert_eq!(c.ledger, off.ledger);
        assert_eq!(c.total(), total, "the total changed at step {}", c.steps);
        if c.quiesced() > 0 {
            first.get_or_insert(c.steps);
            quiesced += c.quiesced();
        }
        h_max = h_max.max(deepest(&c));
        let bound = speed_bound(&c.consts, h_max, 2f64.powi(-12)) + tail;
        assert!(c.steps <= bound, "not asleep by {bound}");
    }
    let bound = speed_bound(&c.consts, h_max, 2f64.powi(-12)) + tail;
    let asleep = c.steps;
    assert!(at_rest_or_quiet(&c));
    // An edit wakes the edited tile and its window on the next step.
    let held: HashSet<u32> = (0..c.tiles.len() as u32).collect();
    c.add_base(10, 0, 0, 100);
    step(&mut c);
    let stepped: HashSet<u32> = c.stepped().iter().copied().collect();
    let window: HashSet<u32> = [1, 2, 3].into();
    assert!(stepped.is_superset(&window), "{stepped:?}");
    assert!(stepped.is_subset(&held));
    eprintln!(
        "gate 6 (quiesce) basins, tiles of 4: policy head {} delta, speed 2^-12, {} steps; first quiesce at step {:?}, {quiesced} tile quiesces, all asleep after {asleep} steps (bound {bound}, h_max {h_max}; exact rest without the policy: 195,051); amounts equal to the policy-off step after every step, total unchanged; an edit in tile 2 woke {} tiles ({stepped:?})",
        p.head,
        p.steps,
        first,
        stepped.len()
    );
}

/// Every link has zero velocity and flux.
fn at_rest_or_quiet(c: &TileSet) -> bool {
    c.links().iter().all(|l| l.c == 0 && l.flux == 0)
}

#[test]
fn quiesce_is_order_and_thread_independent() {
    // The basins in tiles of 4 and a drop in gate 1's lake in tiles of 7,
    // stepped in four schedules with the policy on, until asleep, then an
    // edit and on until asleep again.
    let lake = |t: usize| {
        let (mut c, _, _) = rough_lake(0, 40, 30, t);
        c.add_base(20, 15, 0, amount_for_depth(0.01) as i128);
        c
    };
    // The lake drop: 2^-10 Courant (3 cm/s at one substep) for 60 steps,
    // so it quiesces within the run; its head follows from its caves'
    // slots (`derived_policy`).
    let scenes: Vec<(&str, Make, (Quiesce, u64), u32)> = vec![
        ("basins", Box::new(|| basins(4).0), basins_policy(&basins(4).0), 12),
        (
            "lake drop",
            Box::new(move || lake(7)),
            derived_policy(&lake(7), 10, 60),
            10,
        ),
    ];
    for (name, make, (p, tail), e) in &scenes {
        let mut runs: Vec<TileSet> = (0..4).map(|_| make()).collect();
        for c in runs.iter_mut() {
            c.set_quiesce(Some(*p));
        }
        let nt = runs[0].tiles.len();
        let orders = [(0..nt as u32).rev().collect::<Vec<u32>>(), shuffled(nt, 3)];
        let mut edited = false;
        let mut n = 0u64;
        let cap = steps(400_000);
        // Steps since the start or the edit, and the deepest opening since.
        let (mut since, mut h_max) = (0u64, deepest(&runs[0]));
        loop {
            for (x, c) in runs.iter_mut().enumerate() {
                match x {
                    0 => c.step(),
                    1 => c.step_with(Schedule::Order(&orders[0])),
                    2 => c.step_with(Schedule::Order(&orders[1])),
                    _ => c.step_with(Schedule::Threads(4)),
                }
                assert!(c.ledger_holds());
            }
            let h = runs[0].state_hash();
            for (x, c) in runs.iter().enumerate().skip(1) {
                assert_eq!(c.state_hash(), h, "{name}: schedule {x} differs at step {}", c.steps);
                assert_eq!(c.stepped(), runs[0].stepped());
            }
            n += 1;
            since += 1;
            h_max = h_max.max(deepest(&runs[0]));
            let bound = speed_bound(&runs[0].consts, h_max, 2f64.powi(-(*e as i32))) + tail;
            assert!(since <= bound, "{name}: not asleep by {bound} steps");
            if runs[0].awake() == 0 {
                eprintln!(
                    "gate 6 (quiesce) {name}: asleep after {since} steps (bound {bound}, head {})",
                    p.head
                );
                if edited {
                    break;
                }
                for c in runs.iter_mut() {
                    c.add_base(10, 0, 0, 300);
                }
                edited = true;
                since = 0;
            }
            // Debug runs check the bits for a tenth of the steps; release
            // runs go on until asleep again, under the derived bound.
            if cfg!(debug_assertions) && n >= cap {
                break;
            }
        }
        eprintln!("gate 6 (quiesce) {name}: 4 schedules bit-identical for {n} steps (edited: {edited})");
    }
}
