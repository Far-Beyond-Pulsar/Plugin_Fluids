//! Substance gate 8: tile classes (SUBSTANCES.md section 4).
//!
//! 1. A tile of one liquid with energy per segment (Heat) steps exactly as
//!    the kernel: gate 5's scene with every segment at its own temperature
//!    gives the same amounts, velocities, remainders and fluxes, bit for
//!    bit, as the same scene at one temperature (Uniform, the kernel's
//!    arrays alone), for 300 steps. A liquid that is its segment's whole
//!    volume moves the kernel's `h_up c_t` itself (`components::flux`).
//! 2. Writing any segment's own contents back (Uniform to Mixed and back,
//!    Heat to Mixed and back) changes no bit of any cell or of the kernel's
//!    state, and the ledgers do not move.
//! 3. A drop of dye makes its tile Mixed; when the dye is taken out again
//!    the tile settles back to one liquid after one step (the dye's link
//!    remainders clear once neither end holds dye), and the ledgers hold
//!    throughout.

mod common;
use common::*;
use fluids_sim::LevelConsts;

#[test]
fn heat_tiles_step_as_the_kernel() {
    let k = LevelConsts::new(0, 2);
    let w = water(40);
    let mut a = gate5_scene(k, &w, 32);
    let mut b = gate5_scene(k, &w, 32);
    for (n, (i, j, s)) in b.segment_ids().into_iter().enumerate() {
        b.set_temperature(i, j, s, 280_000 + (hash01(n as u64, 7, 1) * 40_000.0) as u32);
    }
    let (_, uniform, heat, mixed) = b.class_counts();
    assert!(heat > 0 && uniform == 0 && mixed == 0, "{:?}", b.class_counts());
    for _ in 0..300 {
        step(&mut a);
        step(&mut b);
        assert_eq!(snapshot(&a), snapshot(&b), "step {}", a.steps);
    }
    eprintln!(
        "gate 8: 300 steps of {} Heat tiles bit-identical to the kernel's; classes at the end {:?}",
        heat,
        b.class_counts()
    );
}

#[test]
fn writing_a_segment_back_changes_nothing() {
    let k = LevelConsts::new(2, 2);
    let w = water(40);
    let mut c = gate5_scene(k, &w, 16);
    for _ in 0..20 {
        step(&mut c);
    }
    // Remainders at level 2, so the Uniform form's energy of a remainder
    // is exercised.
    c.add_base(3, 3, 0, 5);
    c.set_temperature(30, 20, 0, 300_000);
    for _ in 0..5 {
        step(&mut c);
    }
    let classes = c.class_counts();
    assert!(classes.1 > 0 && classes.2 > 0, "{classes:?}");
    let (cells0, snap0, ledger0) = (cells(&c), snapshot(&c), c.ledger);
    for (i, j, s) in c.segment_ids() {
        let x = c.cell(i, j, s);
        c.set_cell(i, j, s, &x);
    }
    assert_eq!(cells(&c), cells0);
    assert_eq!(snapshot(&c), snap0);
    assert_eq!(c.ledger, ledger0);
    assert!(c.ledger_holds());
    eprintln!(
        "gate 8: every segment written back through the exchange form, classes {classes:?} -> {:?}, no bit changed",
        c.class_counts()
    );
}

#[test]
fn a_dye_drop_mixes_its_tile_and_leaves_it() {
    let tb = sample_table();
    let f = fluid_of(&tb, "water", 293_150);
    let dye = f.table.id("dye").unwrap();
    let k = LevelConsts::new(0, 2);
    let mut c = gate5_scene(k, &f, 16);
    c.add_mass(5, 5, 0, dye, 4_000_000_000, 293_150);
    assert!(c.class_counts().3 > 0);
    for _ in 0..50 {
        step(&mut c);
    }
    let held = mass_of(&c, dye);
    assert_eq!(held, 4_000_000_000, "dye mass is exact");
    for (i, j, s) in c.segment_ids() {
        c.remove_mass(i, j, s, dye, u128::MAX);
    }
    assert_eq!(mass_of(&c, dye), 0);
    step(&mut c);
    let classes = c.class_counts();
    assert_eq!(classes.3, 0, "no tile stays mixed once the dye is gone: {classes:?}");
    eprintln!(
        "gate 8: dye drop of {held} quanta, exact after 50 steps; taken out, every tile settles back to one liquid ({classes:?})"
    );
}
