//! Shared helpers for the gates. Floats appear only here, in tests, to
//! compare the integer state with analytic solutions.
#![allow(dead_code)]

use std::sync::Arc;

use fluids_sim::substance::{Decay, Phase, Rate, ReactionRow, SubstanceId, SubstanceRow, Table, TransitionRow, When};
use fluids_sim::units::{C_MAX, HEIGHT_SHIFT, OPEN};
use fluids_sim::{Cell, Fluid, GridSpec, LevelConsts, Part, SegmentSpec, TileSet};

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
        "ledger broken at step {}: volume {} against {}, mass {} against {}, energy {} against {}",
        c.steps,
        c.total(),
        c.ledger.initial + c.ledger.boundary + c.ledger.converted,
        c.mass(),
        c.ledger.mass_initial + c.ledger.mass_boundary,
        c.energy(),
        c.ledger.energy_initial + c.ledger.energy_boundary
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

/// A substance row (test data: the library names no substance), Chezy 40.
pub fn row(name: &str, phase: Phase, density: u32, c: u32, energy: i64) -> SubstanceRow {
    SubstanceRow {
        name: name.into(),
        phase,
        density_g_m3: density,
        aerosol_unit_quanta: 0,
        chezy: 40,
        diffusion_mm2_s: 0,
        heat_capacity_mj_kg_k: c,
        energy_j_kg: energy,
        decay: None,
        optics: vec![],
        tags: vec![],
    }
}

/// Vapour's energy content so that water boils at 373.15 K with a latent
/// heat of 2,257,000 J/kg: `h_v = L - (c_v - c_l) T`, to the nearest J/kg.
pub const H_VAPOUR: i64 = 2_257_000 + (4_186_000 - 2_010_000) * 373_150 / 1_000_000;
pub const BOIL_MK: u32 = 373_150;

/// water, dye (a liquid tracer), brine (a denser, rougher liquid), vapour
/// (boils above 373.15 K, condenses below it), fuel, oxygen, exhaust
/// (gases), smoke (an aerosol that decays into nothing).
pub fn sample_table() -> Table {
    let mut water = row("water", Phase::Liquid, 1_000_000, 4_186_000, 0);
    water.tags = vec!["wet".into()];
    let mut dye = row("dye", Phase::Liquid, 1_000_000, 4_186_000, 0);
    dye.tags = vec!["wet".into(), "toxic".into()];
    let mut brine = row("brine", Phase::Liquid, 1_200_000, 3_300_000, 0);
    brine.chezy = 25;
    let vapour = row("vapour", Phase::Gas, 804, 2_010_000, H_VAPOUR);
    let mut fuel = row("fuel", Phase::Gas, 717, 2_220_000, 50_000_000);
    fuel.tags = vec!["flammable".into()];
    let mut oxygen = row("oxygen", Phase::Gas, 1429, 918_000, 0);
    oxygen.tags = vec!["breathable".into()];
    let exhaust = row("exhaust", Phase::Gas, 1977, 844_000, 0);
    let mut smoke = row("smoke", Phase::Aerosol, 1_800_000, 1_000_000, 0);
    smoke.aerosol_unit_quanta = 256;
    smoke.decay = Some(Decay {
        rate: Rate(1 << 20), // 1/16 a second
        into: None,
    });
    smoke.tags = vec!["toxic".into()];
    Table {
        substances: vec![water, dye, brine, vapour, fuel, oxygen, exhaust, smoke],
        transitions: vec![
            TransitionRow {
                name: "boil".into(),
                from: "water".into(),
                to: "vapour".into(),
                when: When::Above(BOIL_MK),
                rate: None,
                latent_j_kg: Some(2_257_000),
            },
            TransitionRow {
                name: "condense".into(),
                from: "vapour".into(),
                to: "water".into(),
                when: When::Below(BOIL_MK),
                rate: Some(Rate(1 << 22)),
                latent_j_kg: None,
            },
        ],
        reactions: vec![ReactionRow {
            name: "burn".into(),
            reactants: vec![("fuel".into(), 1), ("oxygen".into(), 4)],
            products: vec![("exhaust".into(), 4), ("smoke".into(), 1)],
            rate: Rate(1 << 23), // 1/2 a second
            min_temperature_mk: Some(340_000),
            requires_tag: None,
            energy_j_kg: Some(10_000_000),
        }],
    }
}

/// A set's fluid from a table: filled with `fill` at `t_mk`.
pub fn fluid_of(table: &Table, fill: &str, t_mk: u32) -> Fluid {
    let c = table.compile().expect("a valid table");
    let fill = c.id(fill).unwrap();
    Fluid {
        table: Arc::new(c),
        fill,
        temperature_mk: t_mk,
    }
}

/// Gate 5's scene: dense and general columns, caves, a reservoir edge,
/// thin films, ledges, and every 13th wet open segment kicked outward at
/// the clamp, in tiles of `t`.
pub fn gate5_scene(k: LevelConsts, fluid: &Fluid, t: usize) -> TileSet {
    let (nx, ny) = (40usize, 32usize);
    let mut columns = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            let bed = delta(0.2 * hash01(i as u64, j as u64, 3) + if (i / 5 + j / 4) % 6 == 0 { 0.9 } else { 0.0 });
            let level = if i < nx / 3 { delta(1.2) } else { delta(0.3) };
            let wet = |floor: i32| (i64::from(level - floor)).max(0);
            if i % 9 == 4 && j % 9 == 4 && i > nx / 2 {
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
                let a = wet(bed);
                columns.push(vec![SegmentSpec::open(
                    bed,
                    if a == 0 && (i + j) % 3 == 0 { 2 } else { a },
                )]);
            }
        }
    }
    let mut c = TileSet::with_tile(&GridSpec { nx, ny, columns }, k, fluid, t);
    let links = c.links();
    for &s in c.segment_ids().iter().step_by(13) {
        let (i, j, kk) = s;
        if c.amount(i, j, kk) == 0 || c.cap(i, j, kk) != i64::from(OPEN) {
            continue;
        }
        for l in &links {
            if l.a == s {
                c.set_velocity(l.id, C_MAX);
            } else if l.b == s {
                c.set_velocity(l.id, -C_MAX);
            }
        }
    }
    c
}

/// Every segment's contents in the canonical order.
pub fn cells(c: &TileSet) -> Vec<Cell> {
    c.segment_ids().iter().map(|&(i, j, k)| c.cell(i, j, k)).collect()
}

/// Mass quanta of `id` in a cell.
pub fn mass_in(cell: &Cell, id: SubstanceId) -> u128 {
    cell.parts.iter().find(|p| p.id == id).map_or(0, |p| p.mass)
}

/// Mass quanta of `id` in the set.
pub fn mass_of(c: &TileSet, id: SubstanceId) -> u128 {
    cells(c).iter().map(|x| mass_in(x, id)).sum()
}

/// A cell of the given `(substance, mass)` parts and energy.
pub fn cell_of(parts: &[(SubstanceId, u128)], energy: u128) -> Cell {
    let mut parts: Vec<Part> = parts
        .iter()
        .filter(|p| p.1 > 0)
        .map(|&(id, mass)| Part { id, mass })
        .collect();
    parts.sort_by_key(|p| p.id);
    Cell { parts, energy }
}
