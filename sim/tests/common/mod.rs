//! Shared helpers for the gates. Floats appear only here, in tests, to
//! compare the integer state with analytic solutions.
#![allow(dead_code)]

use std::sync::Arc;

use fluids_sim::substance::{Decay, Phase, Rate, ReactionRow, SubstanceId, SubstanceRow, Table, TransitionRow, When};
use fluids_sim::units::{C_MAX, HEIGHT_SHIFT, OPEN};
use fluids_sim::{Cell, Fluid, GridSpec, LevelConsts, Part, SegmentSpec, Settle, TileSet};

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

/// The settle drag the gates run with (KERNEL.md section 7): 30 mm/s, at
/// `rate` parts per 2^24 a second.
pub fn settle(rate: u32) -> Settle {
    Settle {
        speed_um_s: 30_000,
        rate: Rate(rate),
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

/// Gate 5's scene with components (SUBSTANCES.md section 5): the sample
/// table's water filling it at 20 C; a dye block, a brine block and a warm
/// patch on the flowing side; fuel and oxygen in water at 360 K (they burn,
/// making exhaust and smoke, which decays into nothing); water at 99.9 C
/// heated past boiling (vapour), condensing again as it mixes. Every class
/// occurs and tiles change class while the run lasts.
pub fn gate5_mixed(k: LevelConsts, t: usize) -> TileSet {
    let tb = sample_table();
    let f = fluid_of(&tb, "water", 293_150);
    let id = |n: &str| f.table.id(n).unwrap();
    let mut c = gate5_scene(k, &f, t);
    for (i, j, s) in c.segment_ids() {
        let x = c.cell(i, j, s);
        if x.parts.is_empty() {
            continue;
        }
        let m = x.parts[0].mass;
        if (2..8).contains(&i) && (3..9).contains(&j) {
            c.set_cell(i, j, s, &cell_of(&[(id("water"), m / 2), (id("dye"), m / 2)], x.energy));
        } else if (5..11).contains(&i) && (18..26).contains(&j) {
            c.set_cell(
                i,
                j,
                s,
                &cell_of(&[(id("water"), m / 3), (id("brine"), m)], x.energy * 2),
            );
        } else if (9..14).contains(&i) && (10..16).contains(&j) {
            c.set_temperature(i, j, s, 330_000);
        } else if (16..20).contains(&i) && (20..24).contains(&j) {
            c.add_mass(i, j, s, id("fuel"), m / 5000, 360_000);
            c.add_mass(i, j, s, id("oxygen"), m / 1000, 360_000);
            c.set_temperature(i, j, s, 360_000);
        } else if (24..27).contains(&i) && (2..6).contains(&j) {
            c.set_temperature(i, j, s, 373_000);
            c.add_energy(i, j, s, 1 << 40);
        }
    }
    c
}

/// The throughput example's table: water (Chezy 40), dye (40), brine
/// (Chezy 25, 1.2 t/m^3) and a gas, no processes, filling with water at
/// 20 C.
pub fn throughput_fluid() -> Fluid {
    let r = |name: &str, phase: Phase, density: u32, chezy: u32| SubstanceRow {
        name: name.into(),
        phase,
        density_g_m3: density,
        aerosol_unit_quanta: 0,
        chezy,
        diffusion_mm2_s: 0,
        heat_capacity_mj_kg_k: 4_181_300,
        energy_j_kg: 0,
        decay: None,
        optics: vec![],
        tags: vec![],
    };
    let table = Table {
        substances: vec![
            r("water", Phase::Liquid, 1_000_000, 40),
            r("dye", Phase::Liquid, 1_000_000, 40),
            r("brine", Phase::Liquid, 1_200_000, 25),
            r("gas", Phase::Gas, 1977, 40),
        ],
        ..Default::default()
    };
    Fluid {
        table: Arc::new(table.compile().unwrap()),
        fill: 0,
        temperature_mk: 293_150,
    }
}

/// The throughput example's waves on an `n x n` grid at level 0 in tiles
/// of `t`, with components as there: `lanes` 0 none (the dense step), 1 a
/// temperature a segment (Heat), 2 water and dye, 4 water, dye, brine and
/// a carried gas.
pub fn throughput_waves(n: usize, t: usize, lanes: usize) -> TileSet {
    let noise = |i: usize, j: usize, s: usize| ((i * 7919 + j * 104_729 + s * 15_485_863) % 1000) as u128;
    let d = |m: f64| (m * 16384.0).round() as i32;
    let mut columns = Vec::with_capacity(n * n);
    for j in 0..n {
        for i in 0..n {
            let h = ((i * 7919 + j * 104_729) % 1000) as f64 / 1000.0;
            let bed = d(0.1 * h);
            let (x, y) = (i as f64 / 16.0, j as f64 / 16.0);
            let level = d(1.0 + 0.2 * (x * std::f64::consts::PI).cos() * (y * std::f64::consts::PI).cos());
            columns.push(vec![SegmentSpec::open(bed, i64::from((level - bed).max(0)))]);
        }
    }
    let mut c = TileSet::with_tile(
        &GridSpec { nx: n, ny: n, columns },
        LevelConsts::new(0, 1),
        &throughput_fluid(),
        t,
    );
    if lanes == 0 {
        return c;
    }
    for j in 0..n {
        for i in 0..n {
            let x = c.cell(i, j, 0);
            if lanes == 1 {
                c.set_temperature(i, j, 0, 283_150 + 20 * noise(i, j, 1) as u32);
                continue;
            }
            let m = x.parts[0].mass;
            let f = noise(i, j, 2);
            let parts = if lanes == 2 {
                vec![(0, m * (1000 - f) / 1000), (1, m * f / 1000)]
            } else {
                let g = noise(i, j, 3) * (1000 - f) / 1000;
                vec![
                    (0, m * (1000 - f - g) / 1000),
                    (1, m * f / 1000),
                    (2, m * g / 1000),
                    (3, m / 1000),
                ]
            };
            c.set_cell(i, j, 0, &cell_of(&parts, x.energy));
        }
    }
    c
}

/// Gate 1's lake at rest over a rough bed (level `level`, `nx x ny`
/// columns in tiles of `t`): every wet open segment at 1 m, dry islands,
/// submerged caves holding the amount that puts their head within `K / 2`
/// of the lake, a reservoir column on the left edge. Returns the set, its
/// island cells and its caves.
pub fn rough_lake(level: u32, nx: usize, ny: usize, t: usize) -> (TileSet, usize, usize) {
    let k = LevelConsts::new(level, 1);
    let eta = delta(1.0);
    let mut columns = Vec::new();
    let (mut islands, mut caves) = (0, 0);
    for j in 0..ny {
        for i in 0..nx {
            let (x, y) = (i as f64 / nx as f64, j as f64 / ny as f64);
            // Smooth hills reaching 1.5 m plus +-0.15 m of per-cell roughness.
            let hills = 0.75 + 0.75 * ((x * 9.0).sin() * (y * 7.0).cos());
            let bed = delta(hills.min(1.55) * 0.9 + 0.3 * (hash01(i as u64, j as u64, 7) - 0.5));
            let wet = |floor: i32| (i64::from(eta - floor)).max(0);
            // Reservoir column on the left edge, at the lake level.
            if i == 0 {
                let floor = bed.min(eta - delta(0.5));
                columns.push(vec![SegmentSpec {
                    floor,
                    ceiling: None,
                    amount: wet(floor),
                    fixed: true,
                }]);
                continue;
            }
            if bed > eta {
                islands += 1;
            }
            // Every 7th cell (where deep enough) is a cave: a 0.3 m void
            // under a 0.2 m slab, with open water (or air) above the slab.
            if (i * 31 + j * 17) % 7 == 0 && bed + delta(0.5) < eta {
                caves += 1;
                let ceiling = bed + delta(0.3);
                let cap = i64::from(ceiling - bed);
                let kk = i64::from(k.slot_k(cap as i32));
                let over = (i64::from(eta - ceiling) + kk / 2) / kk;
                let slab = ceiling + delta(0.2);
                columns.push(vec![
                    SegmentSpec {
                        floor: bed,
                        ceiling: Some(ceiling),
                        amount: cap + over,
                        fixed: false,
                    },
                    SegmentSpec::open(slab, wet(slab)),
                ]);
                continue;
            }
            columns.push(vec![SegmentSpec::open(bed, wet(bed))]);
        }
    }
    (
        TileSet::with_tile(&GridSpec { nx, ny, columns }, k, &water(40), t),
        islands,
        caves,
    )
}

/// Gate 6's two basins under a wall, in tiles of `t`: basin A (20 columns,
/// 2.0 m), a passage of 8 columns under a 0.5 m roof (0.2 m), basin B (20
/// columns, 0.2 m), friction (Chezy 40), two substeps. Returns the set and
/// the column counts `(na, nw, nb)`.
pub fn basins(t: usize) -> (TileSet, (usize, usize, usize)) {
    let k = LevelConsts::new(0, 2);
    let (na, nw, nb) = (20usize, 8usize, 20usize);
    let roof = delta(0.5);
    let mut columns = Vec::new();
    for i in 0..na + nw + nb {
        columns.push(vec![if i < na {
            SegmentSpec::open(0, amount_for_depth(2.0))
        } else if i < na + nw {
            SegmentSpec {
                floor: 0,
                ceiling: Some(roof),
                amount: amount_for_depth(0.2),
                fixed: false,
            }
        } else {
            SegmentSpec::open(0, amount_for_depth(0.2))
        }]);
    }
    let c = TileSet::with_tile(
        &GridSpec {
            nx: columns.len(),
            ny: 1,
            columns,
        },
        k,
        &water(40),
        t,
    );
    (c, (na, nw, nb))
}

/// The step by which every link is at rest under friction alone (gate 6's
/// header, KERNEL.md section 3):
/// `N = 3 pi (1 + kappa / 2) / (4 kappa c_th (1 - eps))`,
/// `kappa = Kf / h_max`, `c_th = sqrt(2 G / h_max)`, `h_max` the deepest
/// opening in delta, `Kf` the water row's, and `eps` the most the kernel's
/// decrement falls short of the exact one at `|c_old| = c_th`
/// ([`friction_shortfall`]).
pub fn rest_bound(k: &LevelConsts, h_max: i64) -> u64 {
    amplitude_bound(k, h_max, rest_speed(k, h_max))
}

/// `c_th = sqrt(2 G / h_max)` (Courant): under it a face between two open
/// segments meets the static rule (KERNEL.md section 5).
pub fn rest_speed(k: &LevelConsts, h_max: i64) -> f64 {
    (2.0 * (k.g62 as f64 / 2f64.powi(62)) / h_max as f64).sqrt()
}

/// The step by which friction alone (Chezy 40) has taken every velocity
/// amplitude under `a` (Courant), whatever the start (gate 6's header):
/// `3 pi (1 + kappa / 2) / (4 kappa a (1 - eps))`, `eps` at `a`.
pub fn amplitude_bound(k: &LevelConsts, h_max: i64, a: f64) -> u64 {
    let r = water(40).table.get(0).friction;
    let kf = r as f64 * 2f64.powi(k.level as i32 - 28);
    let kappa = kf / h_max as f64;
    let eps = friction_shortfall(kappa, a);
    (3.0 * std::f64::consts::PI * (1.0 + kappa / 2.0) / (4.0 * kappa * a * (1.0 - eps))).ceil() as u64
}

/// The relative amount by which the kernel's friction decrement can fall
/// short of the exact `kappa c* |c_old| / (1 + kappa |c_old|)` at
/// `|c_old| = c` (KERNEL.md section 3): `tau = kappa c` is formed from
/// below by four normalisations (`3 x 2^-31` each), one count of its own
/// Q32 and one count of the transport velocity (`2^-30`); the series form
/// of `W` is under the exact quotient by at most `t + 2^32 t^5` counts
/// (`t` = `tau`). The decrement is then rounded up. `tau` here is under
/// the series limit (asserted), and `eps` falls as `c` grows, so its
/// value at the rest threshold holds for every larger amplitude.
pub fn friction_shortfall(kappa: f64, c: f64) -> f64 {
    let t = kappa * c;
    let tau = t * 2f64.powi(32);
    assert!(
        tau < fluids_sim::kernel::SERIES_LIMIT as f64,
        "tau {tau} past the series form"
    );
    let w = tau / (1.0 + t);
    4.0 * 3.0 * 2f64.powi(-31) + 1.0 / tau + 1.0 / (c * 2f64.powi(30)) + (t + 2f64.powi(32) * t.powi(5)) / w
}
