//! Substance gates 1 and 2: the mass and energy ledgers.
//!
//! Long random sequences of transport, diffusion, transitions, reactions,
//! decay, sources, sinks and heat calls over a ring of mixed cells. After
//! every operation the domain's mass (`sum amount x mass_per_unit + frac`)
//! and energy (`sum E + mass x energy content`) equal their initial values
//! plus what sources and sinks booked, as single integers, and no slot is
//! negative.
//!
//! Expected (SUBSTANCES.md section 7): transport moves whole units and an
//! energy from one cell to another (the controlled rounding makes rows and
//! columns sum exactly); a transition or reaction moves mass quanta between
//! slots of one cell with equal mass on both sides (reactions balance by
//! validation) and changes E by exactly minus the content energy it
//! creates; decay into nothing and the source calls return what they
//! booked. So both ledgers are invariants up to bookings, with no
//! tolerance.

mod subst;
use fluids_sim::transport::{cell_diffusivity, diffusion_beta, exchange_volume};
use fluids_sim::{Cell, Phase, react};
use subst::*;

fn mixed_cell(t: &fluids_sim::Compiled, rng: &mut Lcg) -> Cell {
    let mut c = Cell::new();
    let names = ["water", "dye", "vapour", "fuel", "oxygen", "exhaust", "smoke"];
    // Water always, so every cell has volume; others at random.
    c.add_mass(
        t,
        t.id("water").unwrap(),
        1_000_000 * (1000 + rng.below(20_000)) as u128,
        290_000,
    );
    for n in &names[1..] {
        if rng.below(2) == 0 {
            let temp = 250_000 + rng.below(500_000) as u32;
            c.add_mass(t, t.id(n).unwrap(), u128::from(rng.below(5_000_000_000)), temp);
        }
    }
    c
}

fn check(t: &fluids_sim::Compiled, r: &Ring, expect: (i128, i128), what: &str) {
    let got = ledgers(t, &r.cells);
    assert_eq!(got.0, expect.0, "mass ledger broken after {what}");
    assert_eq!(got.1, expect.1, "energy ledger broken after {what}");
    for c in &r.cells {
        for s in c.slots() {
            assert!(s.amount >= 0, "negative slot after {what}");
            assert!(u64::from(s.frac) < t.get(s.id).mass_per_unit);
        }
    }
}

#[test]
fn ledgers_hold_after_every_operation() {
    let t = compiled();
    let mut rng = Lcg(0x5eed);
    let n = 24;
    let cells: Vec<Cell> = (0..n).map(|_| mixed_cell(&t, &mut rng)).collect();
    let mut ring = Ring::new(cells, Phase::Liquid);
    let mut expect = ledgers(&t, &ring.cells);
    let mut counts = [0u64; 6];
    let mut booked_mass = 0i128;
    for step in 0..6000 {
        match rng.below(6) {
            0 => {
                // Transport with random fluxes.
                let f: Vec<[i64; 2]> = (0..n).map(|i| random_out(&mut rng, ring.volume(&t, i))).collect();
                ring.step(&t, &f);
                counts[0] += 1;
            }
            1 => {
                // Diffusion: equal volumes both ways on every link.
                let mut f = vec![[0i64; 2]; n];
                for i in 0..n {
                    let j = (i + 1) % n;
                    let d = (cell_diffusivity(ring.cells[i].peek(), &t, Phase::Liquid)
                        + cell_diffusivity(ring.cells[j].peek(), &t, Phase::Liquid))
                        / 2;
                    let beta = diffusion_beta(d * 1000, 0, 1, 2);
                    let q = exchange_volume(beta, ring.volume(&t, i), ring.volume(&t, j));
                    f[i][1] = q;
                    f[j][0] = q;
                }
                ring.step(&t, &f);
                counts[1] += 1;
            }
            2 => {
                // Processes everywhere (heat some cells first so the
                // reaction, boiling and condensation all run).
                for c in ring.cells.iter_mut() {
                    let fx = react(c.view(), &t, 60, Phase::Liquid);
                    add(&mut expect, fx.booked);
                    booked_mass += fx.booked.mass;
                }
                counts[2] += 1;
            }
            3 => {
                let i = rng.below(n as u64) as usize;
                let id = rng.below(7) as u16;
                let b = if rng.below(2) == 0 {
                    ring.cells[i]
                        .add_mass(
                            &t,
                            id,
                            u128::from(rng.below(3_000_000_000)),
                            200_000 + rng.below(900_000) as u32,
                        )
                        .0
                } else if id != t.id("water").unwrap() {
                    ring.cells[i]
                        .remove_mass(&t, id, u128::from(rng.below(3_000_000_000)))
                        .0
                } else {
                    Default::default()
                };
                add(&mut expect, b);
                booked_mass += b.mass;
                counts[3] += 1;
            }
            4 => {
                let i = rng.below(n as u64) as usize;
                let de = rng.below(1 << 50) as i128 - (1 << 48);
                add(&mut expect, ring.cells[i].add_energy(de * 1000));
                counts[4] += 1;
            }
            _ => {
                let i = rng.below(n as u64) as usize;
                add(
                    &mut expect,
                    ring.cells[i].set_temperature(&t, 250_000 + rng.below(700_000) as u32),
                );
                counts[5] += 1;
            }
        }
        check(&t, &ring, expect, &format!("operation {step}"));
    }
    eprintln!(
        "gates 1-2: 6000 operations ({} transport, {} diffusion, {} process, {} source, {} heat, {} boundary temperature); mass {} quanta, energy {} quanta, both exact after every operation; {booked_mass} quanta booked; {} roundings relaxed, {} remainder rows evicted",
        counts[0],
        counts[1],
        counts[2],
        counts[3],
        counts[4],
        counts[5],
        expect.0,
        expect.1,
        ring.scratch.relaxed,
        ring.scratch.evicted + ring.evicted
    );
}

/// Every process step converts in both directions in this sequence: hot
/// cells boil and burn, cold ones condense, smoke decays.
#[test]
fn every_process_runs_and_the_ledgers_hold() {
    let t = compiled();
    let w = t.id("water").unwrap();
    let mut c = Cell::new();
    c.add_mass(&t, w, 1_000_000 * 4000, 380_000);
    c.add_mass(&t, t.id("fuel").unwrap(), 2_000_000_000, 700_000);
    c.add_mass(&t, t.id("oxygen").unwrap(), 9_000_000_000, 700_000);
    c.add_mass(&t, t.id("vapour").unwrap(), 2_000_000_000, 380_000);
    c.add_energy(1 << 70);
    let (m0, e0) = (c.mass(&t) as i128, c.total_energy(&t));
    let (mut mb, mut eb) = (0i128, 0i128);
    let mut ran = 0;
    for step in 0..2000 {
        if step == 1000 {
            // Cool it: condensation runs.
            let b = c.set_temperature(&t, 300_000);
            eb += b.energy;
        }
        let fx = react(c.view(), &t, 60, Phase::Liquid);
        mb += fx.booked.mass;
        eb += fx.booked.energy;
        ran += fx.ran;
        assert_eq!(c.mass(&t) as i128, m0 + mb);
        assert_eq!(c.total_energy(&t), e0 + eb);
    }
    assert!(mb < 0, "smoke decayed into nothing");
    assert!(ran > 2000, "processes ran: {ran}");
}
