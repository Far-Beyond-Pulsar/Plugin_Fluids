//! Shared pieces of the substance gates: a sample table (test data, not
//! engine code: the library names no substance) and a ring of cells that
//! moves contents with given integer fluxes, as the kernel's tile step
//! will. Floats appear only in tests, to compare with analytic solutions.
#![allow(dead_code)]

use fluids_sim::substance::{Decay, ReactionRow, SubstanceRow, TransitionRow, When};
use fluids_sim::transport::{Packet, SplitScratch, receive, split_outflow};
use fluids_sim::{Booked, Cell, Compiled, Phase, Rate, Table};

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

/// water, vapour (boils above 373.15 K, condenses below it), dye (a liquid
/// tracer), fuel, oxygen, exhaust (gases), smoke (an aerosol that decays).
pub fn table() -> Table {
    let mut water = row("water", Phase::Liquid, 1_000_000, 4_186_000, 0);
    water.tags = vec!["wet".into()];
    water.diffusion_mm2_s = 1000;
    let mut dye = row("dye", Phase::Liquid, 1_000_000, 4_186_000, 0);
    dye.tags = vec!["wet".into(), "toxic".into()];
    dye.diffusion_mm2_s = 1000;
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
        substances: vec![water, dye, vapour, fuel, oxygen, exhaust, smoke],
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
            min_temperature_mk: Some(600_000),
            requires_tag: None,
            energy_j_kg: Some(10_000_000),
        }],
    }
}

pub fn compiled() -> Compiled {
    table().compile().expect("the sample table is valid")
}

/// A ring of cells; link `i` joins cell `i` (its right face) to cell
/// `i + 1` (its left face). Each cell's outgoing links in its own fixed
/// order: 0 = left, 1 = right.
pub struct Ring {
    pub cells: Vec<Cell>,
    pub packets: Vec<[Packet; 2]>,
    pub scratch: SplitScratch,
    pub carrier: Phase,
    /// Ghost rows evicted while receiving.
    pub evicted: u64,
}

impl Ring {
    pub fn new(cells: Vec<Cell>, carrier: Phase) -> Self {
        let n = cells.len();
        Self {
            cells,
            packets: (0..n).map(|_| Default::default()).collect(),
            scratch: SplitScratch::default(),
            carrier,
            evicted: 0,
        }
    }

    pub fn volume(&self, t: &Compiled, i: usize) -> i64 {
        self.cells[i].units_of_phase(t, self.carrier)
    }

    /// Phase 1 for one cell with its (left, right) outflows.
    pub fn split(&mut self, t: &Compiled, i: usize, out: [i64; 2]) {
        split_outflow(
            self.cells[i].view_faces(2),
            t,
            self.carrier,
            &out,
            &mut self.packets[i],
            &mut self.scratch,
        );
    }

    /// Phase 2 for every cell.
    pub fn gather(&mut self, t: &Compiled) {
        let n = self.cells.len();
        for i in 0..n {
            let from_left = &self.packets[(i + n - 1) % n][1];
            let from_right = &self.packets[(i + 1) % n][0];
            self.evicted += u64::from(receive(self.cells[i].view(), t, from_left));
            self.evicted += u64::from(receive(self.cells[i].view(), t, from_right));
        }
    }

    /// One transport step with outflows `f[i] = (left, right)`.
    pub fn step(&mut self, t: &Compiled, f: &[[i64; 2]]) {
        for (i, o) in f.iter().enumerate() {
            self.split(t, i, *o);
        }
        self.gather(t);
    }
}

/// Mass and total energy of the ring.
pub fn ledgers(t: &Compiled, cells: &[Cell]) -> (i128, i128) {
    fluids_sim::cell::ledger(t, cells)
}

pub fn add(acc: &mut (i128, i128), b: Booked) {
    acc.0 += b.mass;
    acc.1 += b.energy;
}

/// Deterministic generator for the tests.
pub struct Lcg(pub u64);

impl Lcg {
    pub fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 11
    }

    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }
}

/// Random outflows for a cell holding `v` units: a random total up to `v`
/// split at random between its two links.
pub fn random_out(rng: &mut Lcg, v: i64) -> [i64; 2] {
    let o = rng.below(v as u64 + 1) as i64;
    let l = rng.below(o as u64 + 1) as i64;
    [l, o - l]
}
