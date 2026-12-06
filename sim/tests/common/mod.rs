//! Shared helpers for the gates. Floats appear only here, in tests, to
//! compare the integer state with analytic solutions.
#![allow(dead_code)]

use fluids_sim::units::HEIGHT_SHIFT;
use fluids_sim::{Columns, GridSpec, LevelConsts, SegmentSpec};

pub const G: f64 = 9.80665;
pub const DELTA: f64 = 1.0 / (1u64 << HEIGHT_SHIFT) as f64;

/// Metres to delta, nearest.
pub fn delta(m: f64) -> i32 {
    (m / DELTA).round() as i32
}

/// Cell side of a level in metres.
pub fn dx(level: u32) -> f64 {
    0.25 * f64::from(1u32 << level)
}

/// Seconds a step.
pub fn dt(k: &LevelConsts) -> f64 {
    1.0 / (60.0 * f64::from(k.substeps))
}

/// Amount (units) of `depth_m` metres in one column of a level, nearest.
pub fn amount_for_depth(depth_m: f64, k: &LevelConsts) -> i64 {
    (depth_m / DELTA * k.units_per_delta() as f64).round() as i64
}

/// Depth of a segment in metres (amount over its column area).
pub fn depth_m(c: &Columns, s: usize) -> f64 {
    c.amount[s] as f64 / c.consts.units_per_delta() as f64 * DELTA
}

/// Head (free surface, or the slot head of a full segment) in metres.
pub fn head_m(c: &Columns, s: usize) -> f64 {
    c.head(s) as f64 / c.consts.units_per_delta() as f64 * DELTA
}

/// One step, asserting the ledger identity (gate 2: the total is the same
/// integer, up to what reservoirs booked, after every step).
pub fn step(c: &mut Columns) {
    c.step();
    assert!(
        c.ledger_holds(),
        "ledger broken at step {}: total {} vs initial {} + boundary {}",
        c.steps,
        c.total(),
        c.ledger.initial,
        c.ledger.boundary
    );
}

/// A 1D channel of `n` open columns (ny = 1), closed at both ends, with a
/// bed `bed(x)` and initial depth `depth(x)` in metres at cell centres.
pub fn channel(k: LevelConsts, n: usize, bed: impl Fn(f64) -> f64, depth: impl Fn(f64) -> f64) -> Columns {
    let h = dx(k.level);
    let columns = (0..n)
        .map(|i| {
            let x = (i as f64 + 0.5) * h;
            vec![SegmentSpec::open(
                delta(bed(x)),
                amount_for_depth(depth(x).max(0.0), &k),
            )]
        })
        .collect();
    Columns::new(&GridSpec { nx: n, ny: 1, columns }, k)
}

/// Deterministic integer hash noise in [0, 1).
pub fn hash01(i: u64, j: u64, seed: u64) -> f64 {
    let mut v = i.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ j.wrapping_mul(0xC2B2_AE3D_27D4_EB4F) ^ seed;
    v ^= v >> 31;
    v = v.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    v ^= v >> 29;
    (v >> 11) as f64 / (1u64 << 53) as f64
}

/// Snapshot of the whole state, for bit-identity checks.
pub fn snapshot(c: &Columns) -> (Vec<i64>, Vec<i64>, Vec<i64>, Vec<i64>) {
    (c.amount.clone(), c.c.clone(), c.r.clone(), c.flux.clone())
}
