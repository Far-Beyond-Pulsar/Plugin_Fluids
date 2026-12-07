//! Shared helpers for the graph and drainage gates. Floats appear only here
//! and in the tests, to state geometry in metres and compare with analytic
//! solutions.
#![allow(dead_code)]

use fluids_sim::storage::LEVEL_SHIFT;
use fluids_sim::substance::{Phase, SubstanceRow, Table};
use fluids_sim::{Fluid, Graph};
use std::sync::Arc;

/// Water at 20 C as a one-row table: the fill every graph gate's nodes
/// hold.
pub fn fluid() -> Fluid {
    let table = Table {
        substances: vec![SubstanceRow {
            name: "water".into(),
            phase: Phase::Liquid,
            density_g_m3: 1_000_000,
            aerosol_unit_quanta: 0,
            chezy: 0,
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

pub const G: f64 = 9.80665;
/// One delta in metres.
pub const DELTA: f64 = 1.0 / 16384.0;
/// One amount unit in m^3.
pub const UNIT: f64 = 1.0 / 262_144.0;

/// Metres to delta, nearest.
pub fn d(m: f64) -> i32 {
    (m / DELTA).round() as i32
}

/// Metres to delta as i64.
pub fn dl(m: f64) -> i64 {
    (m / DELTA).round() as i64
}

/// Square metres to area units (units per delta: 16 a square metre).
pub fn area(m2: f64) -> i64 {
    (m2 * 16.0).round() as i64
}

/// Cubic metres to units.
pub fn units(m3: f64) -> i128 {
    (m3 / UNIT).round() as i128
}

/// Manning's n to Q16.
pub fn manning(n: f64) -> u32 {
    (n * 65536.0).round() as u32
}

/// A node's level in metres.
pub fn level_m(g: &Graph, n: usize) -> f64 {
    g.level(n) as f64 / f64::from(1u32 << LEVEL_SHIFT) * DELTA
}

/// Seconds a base step.
pub fn base_dt(g: &Graph) -> f64 {
    1.0 / g.base_steps_per_second() as f64
}

/// A discharge of `q` m^3/s as the graph's Q32 units a base step.
pub fn discharge(g: &Graph, q: f64) -> i128 {
    (q / UNIT * base_dt(g) * 4_294_967_296.0).round() as i128
}

/// A link's discharge in m^3/s.
pub fn q_m3s(g: &Graph, l: usize) -> f64 {
    g.q[l] as f64 / 4_294_967_296.0 * UNIT / base_dt(g)
}

/// One base step with the ledger checked (gate 1).
pub fn step(g: &mut Graph) {
    g.step();
    assert!(
        g.ledger_holds(),
        "ledger broken at base step {}: total {} vs {} + {}",
        g.now,
        g.total(),
        g.ledger.initial,
        g.ledger.boundary
    );
}

/// Advances to base step `end`, taking every step that does work one at
/// a time and checking the ledger after each (gate 1).
pub fn advance_to(g: &mut Graph, end: u64) {
    while g.now < end {
        match g.next_due() {
            Some(due) if due < end => {
                g.advance(due + 1 - g.now);
                assert!(
                    g.ledger_holds(),
                    "ledger broken at base step {}: total {} vs {} + {}",
                    g.now,
                    g.total(),
                    g.ledger.initial,
                    g.ledger.boundary
                );
            }
            _ => g.advance(end - g.now),
        }
    }
}

/// Advances `secs` seconds (see `advance_to`).
pub fn run_seconds(g: &mut Graph, secs: f64) {
    let n = (secs * g.base_steps_per_second() as f64).round() as u64;
    let end = g.now + n;
    advance_to(g, end);
}

/// Runs about `secs` seconds and stops just before a base step at which
/// every link steps. A source fills its node every few base steps while the
/// node's links move water every `2^rate`, so its level is a sawtooth of
/// the inflow since the links' last step; levels are compared as the links
/// read them, just before they step.
pub fn run_aligned(g: &mut Graph, secs: f64) {
    let p = 1u64 << g.rate.iter().max().unwrap();
    let n = (secs * g.base_steps_per_second() as f64) as u64;
    let end = (g.now + n).next_multiple_of(p);
    advance_to(g, end);
}

/// The whole mutable state, for bit-identity checks.
/// Amounts, discharges, remainders, rates, delivery rates and next steps.
pub type Snapshot = (Vec<i128>, Vec<i128>, Vec<i64>, Vec<u8>, Vec<u8>, Vec<u64>);

pub fn snapshot(g: &Graph) -> Snapshot {
    (
        g.amounts().to_vec(),
        g.q.clone(),
        g.r.clone(),
        g.rate.clone(),
        g.deliver.clone(),
        g.next.clone(),
    )
}

/// Deterministic hash noise in [0, 1).
pub fn hash01(i: u64, j: u64, seed: u64) -> f64 {
    let mut v = i.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ j.wrapping_mul(0xC2B2_AE3D_27D4_EB4F) ^ seed;
    v ^= v >> 31;
    v = v.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    v ^= v >> 29;
    (v >> 11) as f64 / (1u64 << 53) as f64
}
