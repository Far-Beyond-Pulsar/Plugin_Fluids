//! Substance gates 1 and 2: the volume, mass and energy ledgers over a
//! long random sequence through the real tile step.
//!
//! Gate 5's scene at level 2 (so base remainders are exercised) in tiles
//! of 8, filled with the sample table's water. Before every step a random
//! handful of edits: sources of any substance at any temperature, sinks,
//! heat in and out, held temperatures and whole contents replaced. The
//! step moves every component, boils, condenses, burns and decays smoke
//! into nothing.
//!
//! Expected (SUBSTANCES.md section 7): after every edit and every step the
//! set's liquid volume, mass and energy (sensible plus content) equal
//! their initial values plus what reservoirs, sources, sinks and
//! processes booked, as single integers with no tolerance, and every
//! segment's amount is at least zero.

mod common;
use common::*;
use fluids_sim::{LevelConsts, TileSet};

struct Lcg(u64);

impl Lcg {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % n
    }
}

fn holds(c: &TileSet, what: &str) {
    assert!(
        c.ledger_holds(),
        "after {what} at step {}: volume {} against {}, mass {} against {}, energy {} against {}",
        c.steps,
        c.total(),
        c.ledger.initial + c.ledger.boundary + c.ledger.converted,
        c.mass(),
        c.ledger.mass_initial + c.ledger.mass_boundary,
        c.energy(),
        c.ledger.energy_initial + c.ledger.energy_boundary
    );
}

#[test]
fn ledgers_hold_after_every_edit_and_step() {
    let tb = sample_table();
    let f = fluid_of(&tb, "water", 293_150);
    let t = f.table.clone();
    let mut c = gate5_scene(LevelConsts::new(2, 2), &f, 8);
    let ids = c.segment_ids();
    let mut rng = Lcg(0x5eed);
    let steps = if cfg!(debug_assertions) { 600 } else { 3000 };
    let mut counts = [0u64; 6];
    let mut seen = [0usize; 4];
    for _ in 0..steps {
        for _ in 0..rng.below(6) {
            let (i, j, s) = ids[rng.below(ids.len() as u64) as usize];
            let sub = rng.below(t.substances.len() as u64) as u16;
            let temp = 250_000 + rng.below(250_000) as u32;
            let op = rng.below(6) as usize;
            match op {
                0 => {
                    let m = u128::from(rng.below(1 << 40));
                    c.add_mass(i, j, s, sub, m, temp);
                }
                1 => {
                    let m = u128::from(rng.below(1 << 40));
                    c.remove_mass(i, j, s, sub, m);
                }
                2 => {
                    let de = rng.below(1 << 50) as i128 - (1 << 49);
                    c.add_energy(i, j, s, de);
                }
                3 => {
                    c.set_temperature(i, j, s, temp);
                }
                4 => {
                    let x = c.cell(i, j, s);
                    let m = x.parts.iter().map(|p| p.mass).sum::<u128>().max(1 << 30);
                    let a = u128::from(rng.below(1000));
                    let parts = [(t.id("water").unwrap(), m * a / 1000), (sub, m * (1000 - a) / 1000)];
                    let parts: Vec<_> = if parts[0].0 == parts[1].0 {
                        vec![(sub, m)]
                    } else {
                        parts.to_vec()
                    };
                    c.set_cell(i, j, s, &cell_of(&parts, x.energy));
                }
                _ => {
                    // Fuel and oxygen at once, warm enough to burn.
                    c.add_mass(i, j, s, t.id("fuel").unwrap(), 1 << 30, 360_000);
                    c.add_mass(i, j, s, t.id("oxygen").unwrap(), 5 << 30, 360_000);
                }
            }
            counts[op] += 1;
            holds(&c, &format!("edit {op}"));
        }
        step(&mut c);
        for &(i, j, s) in &ids {
            assert!(c.amount(i, j, s) >= 0);
        }
        let k = c.class_counts();
        for (x, y) in seen.iter_mut().zip([k.0, k.1, k.2, k.3]) {
            *x = (*x).max(y);
        }
    }
    let made = |n: &str| mass_of(&c, t.id(n).unwrap());
    eprintln!(
        "gates 1 and 2: {steps} steps of {} segments with {:?} edits (sources, sinks, heat, held temperatures, contents, fuel); ledgers exact throughout; booked volume {} converted {}, mass {}, energy {}; at the end vapour {} exhaust {} smoke {} quanta; classes at most {seen:?}",
        ids.len(),
        counts,
        c.ledger.boundary,
        c.ledger.converted,
        c.ledger.mass_boundary,
        c.ledger.energy_boundary,
        made("vapour"),
        made("exhaust"),
        made("smoke"),
    );
}
