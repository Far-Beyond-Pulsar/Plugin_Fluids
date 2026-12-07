//! Shared helpers for the gates. Floats appear only here, in tests, to
//! compare the integer state with analytic solutions.
#![allow(dead_code)]

use std::sync::Arc;

use fluids_sim::substance::{Phase, SubstanceRow, Table};
use fluids_sim::units::HEIGHT_SHIFT;
use fluids_sim::{Fluid, GridSpec, LevelConsts, SegmentSpec, TileSet};

pub const G: f64 = 9.80665;
pub const DELTA: f64 = 1.0 / (1u64 << HEIGHT_SHIFT) as f64;

/// Water as a one-row table: 1000 kg/m^3, 4181.3 J/(kg K), Chezy `chezy`
/// (0: frictionless), filling a set at 20 C.
pub fn water(chezy: u32) -> Fluid {
    let table = Table {
        substances: vec![SubstanceRow {
            name: "water".into(),
            phase: Phase::Liquid,
            density_g_m3: 1_000_000,
            aerosol_unit_quanta: 0,
            chezy,
            diffusion_mm2_s: 0,
            heat_capacity_mj_kg_k: 4_181_300,
            energy_j_kg: 0,
            decay: None,
            optics: vec![],
            tags: vec![],
        }],
        ..Default::default()
    };
    Fluid {
        table: Arc::new(table.compile().unwrap()),
        fill: 0,
        temperature_mk: 293_150,
    }
}

/// Metres to delta, nearest.
pub fn delta(m: f64) -> i32 {
    (m / DELTA).round() as i32
}

/// Cell side of a level in metres.
pub fn dx(level: u32) -> f64 {
    0.25 * f64::from(1u32 << level)
}

/// Seconds a step: `2^L / (60 n)`.
pub fn dt(k: &LevelConsts) -> f64 {
    f64::from(1u32 << k.level) / (60.0 * f64::from(k.substeps))
}

/// Amount (level units: delta of depth over the level's cell) of `depth_m`
/// metres, nearest.
pub fn amount_for_depth(depth_m: f64) -> i64 {
    (depth_m / DELTA).round() as i64
}

/// Depth in metres of the one segment of column `i` of a channel (its
/// amount in base units over its column area).
pub fn depth_m(c: &TileSet, i: usize) -> f64 {
    c.amount_base(i, 0, 0) as f64 / c.consts.base_per_unit() as f64 * DELTA
}

/// One step, asserting the ledger identity (gate 2: the total is the same
/// integer, up to what reservoirs booked, after every step).
pub fn step(c: &mut TileSet) {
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

/// A 1D channel of `n` open columns (ny = 1) of `fluid`, closed at both ends, with a
/// bed `bed(x)` and initial depth `depth(x)` in metres at cell centres.
pub fn channel(
    k: LevelConsts,
    fluid: &Fluid,
    n: usize,
    bed: impl Fn(f64) -> f64,
    depth: impl Fn(f64) -> f64,
) -> TileSet {
    let h = dx(k.level);
    let columns = (0..n)
        .map(|i| {
            let x = (i as f64 + 0.5) * h;
            vec![SegmentSpec::open(delta(bed(x)), amount_for_depth(depth(x).max(0.0)))]
        })
        .collect();
    TileSet::new(&GridSpec { nx: n, ny: 1, columns }, k, fluid)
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
pub fn snapshot(c: &TileSet) -> (Vec<i64>, Vec<i64>, Vec<i64>, Vec<i64>) {
    c.snapshot()
}

/// Every link's velocity and flux are zero.
pub fn at_rest(c: &TileSet) -> bool {
    c.links().iter().all(|l| l.c == 0 && l.flux == 0)
}
