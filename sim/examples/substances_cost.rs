//! Substance gate 9: what substances cost, on one core, in release.
//!
//! `cargo run --release --example substances_cost`. Measures, per cell:
//! - transport (phase 1 split over four outgoing links plus phase 2
//!   receiving four packets) with 1, 2 and 4 occupied slots;
//! - a process step holding boiling water at its threshold (a transition)
//!   and one burning fuel (a reaction);
//! - a process step on a cell whose substances have no processes.
//!
//! It also prints the bytes a cell costs.
//!
//! The common case, one substance at rest thermally, is a `Uniform` tile:
//! no per-cell state and no per-cell work, so it adds nothing to the column
//! kernel's step (SUBSTANCES.md section 4.4). Nothing to measure.

use fluids_sim::substance::{ReactionRow, SubstanceRow, TransitionRow, When};
use fluids_sim::transport::{Packet, SplitScratch, receive, split_outflow};
use fluids_sim::{Cell, Phase, Rate, Table, react};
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

const N: usize = 128;

fn transport(t: &fluids_sim::Compiled, slots: usize) {
    let names = ["brine", "oil", "dye", "water"];
    let mut cells: Vec<Cell> = (0..N * N)
        .map(|i| {
            let mut c = Cell::new();
            for (k, n) in names.iter().take(slots).enumerate() {
                let units = 4000 + ((i * 7919 + k * 104_729) % 2000) as u128;
                c.add_mass(
                    t,
                    t.id(n).unwrap(),
                    units * t.get(t.id(n).unwrap()).mass_per_unit as u128,
                    290_000,
                );
            }
            c
        })
        .collect();
    let mut packets: Vec<[Packet; 4]> = (0..N * N).map(|_| Default::default()).collect();
    let mut sc = SplitScratch::default();
    let steps = 20;
    let mut total = 0.0;
    let mut split_time = 0.0;
    for s in 0..steps + 2 {
        let t0 = Instant::now();
        for (i, c) in cells.iter_mut().enumerate() {
            let v = c.units_of_phase(t, Phase::Liquid);
            // Four outgoing fluxes, together under half the cell.
            let f = [v / 9 + (i % 5) as i64, v / 11, v / 13 + (s % 3) as i64, v / 17];
            split_outflow(c, t, Phase::Liquid, &f, &mut packets[i], &mut sc);
        }
        if s >= 2 {
            split_time += t0.elapsed().as_secs_f64();
        }
        // Each cell receives its neighbours' packets (-x, +x, -y, +y).
        for j in 0..N {
            for i in 0..N {
                let k = j * N + i;
                let l = j * N + (i + N - 1) % N;
                let r = j * N + (i + 1) % N;
                let d = ((j + N - 1) % N) * N + i;
                let u = ((j + 1) % N) * N + i;
                receive(&mut cells[k], &packets[l][1]);
                receive(&mut cells[k], &packets[r][0]);
                receive(&mut cells[k], &packets[d][3]);
                receive(&mut cells[k], &packets[u][2]);
            }
        }
        if s >= 2 {
            total += t0.elapsed().as_secs_f64();
        }
    }
    let ns = total * 1e9 / (steps * N * N) as f64;
    let sp = split_time * 1e9 / (steps * N * N) as f64;
    println!("transport, {slots} slot(s), 4 links: {ns:.0} ns a cell-step ({sp:.0} ns of it the split)");
}

fn process(t: &fluids_sim::Compiled, name: &str, build: impl Fn() -> Cell, heat: i128) {
    let mut cells: Vec<Cell> = (0..N * N).map(|_| build()).collect();
    let steps = 50;
    let mut total = 0.0;
    let mut ran = 0u64;
    for s in 0..steps + 2 {
        let t0 = Instant::now();
        for c in cells.iter_mut() {
            if heat != 0 {
                c.add_energy(heat);
            }
            ran += u64::from(react(c, t, 60, Phase::Liquid).ran);
        }
        if s >= 2 {
            total += t0.elapsed().as_secs_f64();
        }
    }
    let ns = total * 1e9 / (steps * N * N) as f64;
    println!("{name}: {ns:.0} ns a cell-step ({} process runs)", ran);
}

fn main() {
    let t = table();
    println!(
        "bytes: Cell {} (four inline slots of {}, energy, extension pointer); Uniform tile 0 a cell",
        std::mem::size_of::<Cell>(),
        std::mem::size_of::<fluids_sim::Slot>()
    );
    for slots in [1, 2, 4] {
        transport(&t, slots);
    }
    let w = t.id("water").unwrap();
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
