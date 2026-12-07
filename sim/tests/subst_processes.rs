//! Substance gates 4 and 5: heating through boiling and a reaction, on one
//! segment stepped by the real tile step (the transport, then the process
//! pass, SUBSTANCES.md section 6), at level 0 with one substep, so a step
//! is a tick and the rate denominator is `60 x 2^24`.
//!
//! Gate 4: one segment of `m` quanta of water at 293.15 K takes a constant
//! power of `P = 2^37` energy quanta a step (525 J a step, a source
//! between steps).
//! Boiling is `water -> vapour` above 373.15 K with no rate cap, so only
//! the energy past the threshold limits it. Expected:
//!
//! - Below the threshold the energy is `E0 + t P` exactly, so the
//!   temperature is `T0 + t P 10^6 / (m c)` to within the view's rounding
//!   (1 mK).
//! - The transition converts `x = floor((10^6 E - HC T_b) / L)` quanta a
//!   step, with `L = 10^6 (h_v - h_l) + (c_v - c_l) T_b` a quantum's
//!   latent heat at the threshold in micro energy quanta. Converting `x`
//!   lowers `10^6 E - HC T_b` by exactly `x L`, so the mass converted by
//!   step `t` is exactly `min(m, floor((10^6 (E0 + t P) - HC0 T_b) /
//!   L))` and the segment stays within `L / HC` mK of `T_b`. The time from
//!   the first converted quantum to the last is `m L / P` to within one
//!   step.
//! - Vapour holds exactly the mass the water had; then it warms at
//!   `P / (m c_v)`.
//!
//! Gate 5: `fuel + 4 oxygen -> 4 exhaust + smoke` (mass parts) releasing
//! 5e7 J/kg of fuel at 1/2 a second in the fuel, above its ignition
//! temperature. Expected:
//!
//! - Every extent consumes 1 quantum of fuel and 4 of oxygen and makes 4 of
//!   exhaust and 1 of smoke, and the energy rises by exactly `extents x
//!   5e7` quanta; the total energy (sensible and content) is unchanged.
//! - Each step delivers `floor(m_f k' + rho)` extents with `k' = 1/120`
//!   and `rho` carried, so the carried fractions telescope and `|m_f(t) -
//!   m_f(0) (1 - k')^t| < 2` quanta.
//! - With oxygen limiting, it stops when fewer than 4 quanta of oxygen
//!   are left, the fuel reduced by exactly `floor(oxygen / 4)`; a cold
//!   segment does not react.

mod common;
use common::*;
use fluids_sim::{Fluid, GridSpec, LevelConsts, SegmentSpec, TileSet};

/// One closed, empty, open segment of `f` at level 0 with one substep.
fn one(f: &Fluid) -> TileSet {
    let spec = GridSpec {
        nx: 1,
        ny: 1,
        columns: vec![vec![SegmentSpec::open(0, 0)]],
    };
    TileSet::with_tile(&spec, LevelConsts::new(0, 1), f, 4)
}

fn table_without_decay() -> fluids_sim::Table {
    let mut tb = sample_table();
    for s in tb.substances.iter_mut() {
        s.decay = None;
    }
    tb
}

#[test]
fn boiling_holds_the_temperature_and_takes_m_l_over_p() {
    let f = fluid_of(&sample_table(), "water", 293_150);
    let t = f.table.clone();
    let (w, vap) = (t.id("water").unwrap(), t.id("vapour").unwrap());
    let mut c = one(&f);
    let m: u128 = 1024 * 1_000_000;
    c.add_mass(0, 0, 0, w, m, 293_150);
    let (cl, cv) = (u128::from(t.get(w).heat_capacity), u128::from(t.get(vap).heat_capacity));
    let hc0 = m * cl;
    let e0 = c.cell(0, 0, 0).energy;
    let p: u128 = 1 << 37;
    let latent: i128 = 1_000_000 * (i128::from(t.get(vap).energy) - i128::from(t.get(w).energy))
        + (cv as i128 - cl as i128) * i128::from(BOIL_MK);
    let lu = latent as u128;
    let excess = |s: u128| -> i128 { (1_000_000 * (e0 + s * p)) as i128 - (hc0 * u128::from(BOIL_MK)) as i128 };

    let mut first = None;
    let last;
    let mut s: u128 = 0;
    let mut worst_heat = 0.0f64;
    loop {
        s += 1;
        c.add_energy(0, 0, 0, p as i128);
        step(&mut c);
        let cell = c.cell(0, 0, 0);
        let converted = mass_in(&cell, vap);
        let ex = excess(s);
        let predicted = if ex <= 0 { 0 } else { (ex as u128 / lu).min(m) };
        assert_eq!(converted, predicted, "step {s}");
        assert_eq!(mass_in(&cell, w) + converted, m);
        let temp = c.temperature_mk(0, 0, 0).unwrap();
        if converted == 0 {
            let analytic = 293_150.0 + s as f64 * p as f64 * 1e6 / hc0 as f64;
            let d = (temp as f64 - analytic).abs();
            assert!(d <= 1.0, "step {s}: {temp} mK against {analytic}");
            worst_heat = worst_heat.max(d);
        } else {
            first.get_or_insert(s);
            if converted < m {
                let hc = mass_in(&cell, w) * cl + converted * cv;
                let band = lu.div_ceil(hc) as u64;
                assert!(
                    temp >= u64::from(BOIL_MK) && temp <= u64::from(BOIL_MK) + band,
                    "step {s}: {temp} mK"
                );
            } else {
                last = s;
                break;
            }
        }
    }
    let first = first.unwrap();
    let cell = c.cell(0, 0, 0);
    assert_eq!(mass_in(&cell, w), 0);
    assert_eq!(mass_in(&cell, vap), m, "the vapour has exactly the water's mass");
    assert_eq!(c.amount(0, 0, 0), 0, "no liquid volume is left");
    let duration = (last - first) as f64;
    let analytic = m as f64 * latent as f64 / 1e6 / p as f64;
    assert!(
        (duration - analytic).abs() <= 1.0,
        "{duration} steps against m L / P = {analytic}"
    );

    let t1 = c.temperature_mk(0, 0, 0).unwrap();
    for _ in 0..1000 {
        c.add_energy(0, 0, 0, p as i128);
        step(&mut c);
    }
    let rise = (c.temperature_mk(0, 0, 0).unwrap() - t1) as f64;
    let want = 1000.0 * p as f64 * 1e6 / (m * cv) as f64;
    assert!((rise - want).abs() <= 2.0, "vapour warmed {rise} mK against {want}");
    eprintln!(
        "gate 4: heating within {worst_heat:.2} mK of T0 + tP/(mc); boiling from step {first} to {last}: {duration} steps against m L / P = {analytic:.2}, held at 373150 mK; vapour mass {m} quanta exactly; vapour warmed {rise} mK against {want:.1}"
    );
}

#[test]
fn reaction_follows_its_rate_law_and_releases_its_energy_exactly() {
    let f = fluid_of(&table_without_decay(), "water", 293_150);
    let t = f.table.clone();
    let id = |n: &str| t.id(n).unwrap();
    let (fuel, oxy, exh, smoke) = (id("fuel"), id("oxygen"), id("exhaust"), id("smoke"));
    let mut c = one(&f);
    let f0: u128 = 1_000_000_000;
    let o0: u128 = 8_000_000_000;
    c.add_mass(0, 0, 0, fuel, f0, 700_000);
    c.add_mass(0, 0, 0, oxy, o0, 700_000);
    let e0 = c.cell(0, 0, 0).energy;
    let total0 = c.energy();
    let k = 1.0f64 / 120.0;
    let mut worst = 0.0f64;
    let mut at4s = 0u128;
    for s in 1..=3000u32 {
        step(&mut c);
        let cell = c.cell(0, 0, 0);
        let mf = mass_in(&cell, fuel);
        let extents = f0 - mf;
        assert_eq!(o0 - mass_in(&cell, oxy), 4 * extents);
        assert_eq!(mass_in(&cell, exh), 4 * extents);
        assert_eq!(mass_in(&cell, smoke), extents);
        assert_eq!(
            cell.energy - e0,
            extents * 50_000_000,
            "energy released is extents x release"
        );
        assert_eq!(c.energy(), total0);
        let exact = f0 as f64 * (1.0 - k).powi(s as i32);
        let d = (mf as f64 - exact).abs();
        assert!(d < 2.0, "step {s}: fuel {mf} against {exact}");
        worst = worst.max(d);
        if s == 240 {
            at4s = mf;
        }
    }
    let continuous = f0 as f64 * (-2.0f64).exp();
    eprintln!(
        "gate 5: 3000 steps, fuel within {worst:.3} quanta of m0 (1 - k dt)^t (bound 2); at 4 s it is {:.3e} relative from the continuous m0 e^-kt (expected about -2 k dt / 2 = {:.3e})",
        (at4s as f64 - continuous) / continuous,
        -2.0 * k / 2.0
    );
}

#[test]
fn reaction_stops_at_the_limiting_reactant() {
    let f = fluid_of(&table_without_decay(), "water", 293_150);
    let t = f.table.clone();
    let (fuel, oxy) = (t.id("fuel").unwrap(), t.id("oxygen").unwrap());
    let mut c = one(&f);
    let f0: u128 = 1_000_000_000;
    let o0: u128 = 2_000_000_003;
    c.add_mass(0, 0, 0, fuel, f0, 700_000);
    c.add_mass(0, 0, 0, oxy, o0, 700_000);
    for _ in 0..20_000 {
        step(&mut c);
    }
    let cell = c.cell(0, 0, 0);
    assert_eq!(mass_in(&cell, oxy), 3, "oxygen left: under one extent's 4 quanta");
    assert_eq!(mass_in(&cell, fuel), f0 - o0 / 4);
    step(&mut c);
    assert_eq!(c.cell(0, 0, 0), cell, "nothing more reacts");
}

#[test]
fn a_cold_segment_does_not_react() {
    let f = fluid_of(&table_without_decay(), "water", 293_150);
    let t = f.table.clone();
    let mut c = one(&f);
    c.add_mass(0, 0, 0, t.id("fuel").unwrap(), 1_000_000, 300_000);
    c.add_mass(0, 0, 0, t.id("oxygen").unwrap(), 4_000_000, 300_000);
    let before = c.cell(0, 0, 0);
    for _ in 0..100 {
        step(&mut c);
    }
    assert_eq!(c.cell(0, 0, 0), before);
}
