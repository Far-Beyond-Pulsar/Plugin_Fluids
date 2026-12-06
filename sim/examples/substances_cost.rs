//! Substance gate 9: what substances cost per storage class, on one core,
//! in release.
//!
//! `cargo run --release --example substances_cost`, pinned to one core
//! (for example `start /affinity 10 /wait`). Measures, on a 128 x 128 grid
//! with four links a segment (the dense layout's -x, +x, -y, +y), per
//! segment and step:
//! - the heat class (one substance, energy varying): phase 1
//!   ([`heat_split`]) and phase 2 ([`heat_apply`]), at one temperature and
//!   with a temperature in every segment;
//! - the mixed class: phase 1 (`split_outflow`) and phase 2 (four
//!   `receive`), with 1, 2 and 4 occupied slots;
//! - a process step: a transition, a reaction, and none keyed.
//!
//! The uniform class does no per-segment work (its faces are the kernel's
//! fluxes at the tile's energy a unit), so there is nothing to measure.
//! Fluxes are made outside the timed regions; the kernel computes them.

// Rows, links and their remainders are indexed together by link.
#![allow(clippy::needless_range_loop)]

use fluids_sim::substance::{ReactionRow, SubstanceRow, TransitionRow, When};
use fluids_sim::tile::{HeatFace, HeatScratch, HeatTile, MixedTile};
use fluids_sim::transport::{Packet, SplitScratch, receive, split_outflow};
use fluids_sim::{Cell, Phase, Rate, Table, Uniform, react};
use std::time::Instant;

fn row(name: &str, phase: Phase, density: u32, c: u32, energy: i64) -> SubstanceRow {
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

fn table() -> fluids_sim::Compiled {
    Table {
        substances: vec![
            row("water", Phase::Liquid, 1_000_000, 4_186_000, 0),
            row("brine", Phase::Liquid, 1_025_000, 3_993_000, 0),
            row("oil", Phase::Liquid, 900_000, 2_000_000, 0),
            row("dye", Phase::Liquid, 1_000_000, 4_186_000, 0),
            row("vapour", Phase::Gas, 804, 2_010_000, 3_068_974),
            row("fuel", Phase::Gas, 717, 2_220_000, 50_000_000),
            row("oxygen", Phase::Gas, 1429, 918_000, 0),
            row("exhaust", Phase::Gas, 1977, 844_000, 0),
        ],
        transitions: vec![TransitionRow {
            name: "boil".into(),
            from: "water".into(),
            to: "vapour".into(),
            when: When::Above(373_150),
            rate: None,
            latent_j_kg: None,
        }],
        reactions: vec![ReactionRow {
            name: "burn".into(),
            reactants: vec![("fuel".into(), 1), ("oxygen".into(), 4)],
            products: vec![("exhaust".into(), 5)],
            rate: Rate(1 << 20),
            min_temperature_mk: Some(600_000),
            requires_tag: None,
            energy_j_kg: None,
        }],
    }
    .compile()
    .unwrap()
}

/// The four neighbours of segment `k` (-x, +x, -y, +y) on an `n x n`
/// torus.
fn neighbours(n: usize, k: usize) -> [usize; 4] {
    let (j, i) = (k / n, k % n);
    #[allow(non_snake_case)]
    let N = n;
    [
        j * N + (i + N - 1) % N,
        j * N + (i + 1) % N,
        ((j + N - 1) % N) * N + i,
        ((j + 1) % N) * N + i,
    ]
}

/// The face of a neighbour that points back at a segment: opposite links.
const BACK: [usize; 4] = [1, 0, 3, 2];

/// Four outgoing fluxes, together under half the segment.
fn fluxes(v: i64, k: usize, s: usize) -> [i64; 4] {
    [v / 9 + (k % 5) as i64, v / 11, v / 13 + (s % 3) as i64, v / 17]
}

fn heat(t: &fluids_sim::Compiled, n: usize, gradient: bool) {
    #[allow(non_snake_case)]
    let N = n;
    let w = t.id("water").unwrap();
    let u = Uniform::at(t, w, 290_000);
    let mut tile = HeatTile::<u32>::from_uniform(&u, 4, N * N);
    let mut v: Vec<u64> = (0..N * N).map(|k| 4000 + ((k * 7919) % 2000) as u64).collect();
    if gradient {
        for k in 0..N * N {
            tile.eps[k] = Uniform::at(t, w, 280_000 + ((k * 104_729) % 40_000) as u32).eps;
            tile.rho[k] = ((k * 31) as u64 % v[k]) as u32;
        }
    }
    let mut faces = vec![[HeatFace::default(); 4]; N * N];
    let mut sc = HeatScratch::default();
    let steps = 40 * (128 / N) * (128 / N) / 4;
    let (mut ts, mut ta) = (0.0, 0.0);
    let mut f = vec![[0u64; 4]; N * N];
    let e0: u128 = (0..N * N).map(|k| tile.energy(k, v[k])).sum();
    for s in 0..steps + 2 {
        for k in 0..N * N {
            f[k] = fluxes(v[k] as i64, k, s).map(|x| x as u64);
        }
        let t0 = Instant::now();
        for k in 0..N * N {
            tile.split(k, v[k], &f[k], &mut faces[k], &mut sc);
        }
        let t1 = Instant::now();
        for k in 0..N * N {
            let nb = neighbours(N, k);
            let recv = [0, 1, 2, 3].map(|d| faces[nb[d]][BACK[d]]);
            let out: u64 = f[k].iter().sum();
            let v_new = v[k] - out + recv.iter().map(|r| r.units).sum::<u64>();
            tile.apply(k, v_new, &faces[k], &recv);
        }
        let t2 = Instant::now();
        for k in 0..N * N {
            let nb = neighbours(N, k);
            v[k] = v[k] - f[k].iter().sum::<u64>() + (0..4).map(|d| f[nb[d]][BACK[d]]).sum::<u64>();
        }
        if s >= 2 {
            ts += (t1 - t0).as_secs_f64();
            ta += (t2 - t1).as_secs_f64();
        }
    }
    let e1: u128 = (0..N * N).map(|k| tile.energy(k, v[k])).sum();
    assert_eq!(e0, e1);
    let k = 1e9 / (steps * N * N) as f64;
    println!(
        "{N}x{N} heat class, {}: split {:.1} + apply {:.1} = {:.1} ns a segment-step",
        if gradient {
            "temperature varying"
        } else {
            "one temperature"
        },
        ts * k,
        ta * k,
        (ts + ta) * k
    );
}

fn mixed(t: &fluids_sim::Compiled, n: usize, slots: usize) {
    #[allow(non_snake_case)]
    let N = n;
    let names = ["brine", "oil", "dye", "water"];
    let mut tile = MixedTile::new(4);
    for k in 0..N * N {
        let mut c = Cell::new();
        for (j, n) in names.iter().take(slots).enumerate() {
            let units = 4000 + ((k * 7919 + j * 104_729) % 2000) as u128;
            let id = t.id(n).unwrap();
            c.add_mass(t, id, units * u128::from(t.get(id).mass_per_unit), 290_000);
        }
        tile.push(c);
    }
    let mut packets: Vec<[Packet; 4]> = (0..N * N).map(|_| Default::default()).collect();
    let mut sc = SplitScratch::default();
    let mut f = vec![[0i64; 4]; N * N];
    let steps = 16 * (128 / N) * (128 / N) / 4;
    let (mut ts, mut tr) = (0.0, 0.0);
    for s in 0..steps + 2 {
        for k in 0..N * N {
            f[k] = fluxes(tile.view(k).peek().units_of_phase(t, Phase::Liquid), k, s);
        }
        let t0 = Instant::now();
        for k in 0..N * N {
            split_outflow(tile.view(k), t, Phase::Liquid, &f[k], &mut packets[k], &mut sc);
        }
        let t1 = Instant::now();
        for k in 0..N * N {
            let nb = neighbours(N, k);
            for d in 0..4 {
                receive(tile.view(k), t, &packets[nb[d]][BACK[d]]);
            }
        }
        if s >= 2 {
            ts += (t1 - t0).as_secs_f64();
            tr += t1.elapsed().as_secs_f64();
        }
    }
    let k = 1e9 / (steps * N * N) as f64;
    println!(
        "{N}x{N} mixed class, {slots} slot(s): split {:.0} + receive {:.0} = {:.0} ns a segment-step ({} relaxed)",
        ts * k,
        tr * k,
        (ts + tr) * k,
        sc.relaxed
    );
}

fn process(t: &fluids_sim::Compiled, name: &str, build: impl Fn() -> Cell, heat: i128) {
    const N: usize = 128;
    let mut tile = MixedTile::new(4);
    for _ in 0..N * N {
        tile.push(build());
    }
    let steps = 40;
    let mut total = 0.0;
    let mut ran = 0u64;
    for s in 0..steps + 2 {
        let t0 = Instant::now();
        for k in 0..N * N {
            let mut v = tile.view(k);
            if heat != 0 {
                v.add_energy(heat);
            }
            ran += u64::from(react(v, t, 60, Phase::Liquid).ran);
        }
        if s >= 2 {
            total += t0.elapsed().as_secs_f64();
        }
    }
    let ns = total * 1e9 / (steps * N * N) as f64;
    println!("{name}: {ns:.0} ns a segment-step ({ran} process runs)");
}

fn main() {
    let t = table();
    let w = t.id("water").unwrap();
    println!(
        "bytes a segment: uniform 0; heat {} (levels 0-2) or {} (levels 3+), four links; mixed {} plus the extension when used",
        HeatTile::<u32>::new(w, 4).bytes_per_segment(),
        HeatTile::<u64>::new(w, 4).bytes_per_segment(),
        MixedTile::new(4).bytes_per_segment()
    );
    // A 32 x 32 tile's working set stays in the core's L2 (512 KB here);
    // 128 x 128 streams from L3 and memory.
    for n in [32, 128] {
        heat(&t, n, false);
        heat(&t, n, true);
    }
    for n in [32, 128] {
        for slots in [1, 2, 4] {
            mixed(&t, n, slots);
        }
    }
    process(
        &t,
        "transition (water boiling, held at 373.15 K)",
        || {
            let mut c = Cell::new();
            c.add_mass(&t, w, 1u128 << 40, 373_150);
            c
        },
        1 << 34,
    );
    process(
        &t,
        "reaction (fuel burning in oxygen)",
        || {
            let mut c = Cell::new();
            c.add_mass(&t, t.id("fuel").unwrap(), 1 << 40, 900_000);
            c.add_mass(&t, t.id("oxygen").unwrap(), 1 << 43, 900_000);
            c
        },
        0,
    );
    process(
        &t,
        "process step, no process keyed (brine)",
        || {
            let mut c = Cell::new();
            c.add_mass(&t, t.id("brine").unwrap(), 1u128 << 40, 290_000);
            c
        },
        0,
    );
}
