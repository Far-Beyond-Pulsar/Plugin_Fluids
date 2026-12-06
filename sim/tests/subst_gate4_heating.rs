//! Substance gate 4: heating a liquid through its boiling point.
//!
//! One cell of 1024 units of water (3.9 kg) at 293.15 K takes a constant
//! power of `P = 2^33` energy quanta a step (32.8 J a step, 1966 W at
//! 60 Hz). Boiling is `water -> vapour` above 373.15 K with no rate cap,
//! so only the energy past the threshold limits it.
//!
//! Expected (SUBSTANCES.md sections 6.2 and 7):
//!
//! - Below the threshold the energy is `E0 + t P` exactly, so the
//!   temperature is `T0 + t P 10^6 / (m c)` to within the view's rounding
//!   (1 mK).
//! - The transition converts `x = floor((10^6 E - HC T_b) / L)` quanta a
//!   step, where `L = 10^6 (h_v - h_l) + (c_v - c_l) T_b` is a quantum's
//!   latent heat at the threshold in micro energy quanta. Converting `x`
//!   lowers `10^6 E - HC T_b` by exactly `x L`, so after every step the
//!   cell is at `T_b` to within `L / HC` mK (0.001 mK here), and the mass
//!   converted by step `t` is exactly
//!   `min(m, floor((10^6 (E0 + t P) - HC0 T_b) / L))`. Boiling ends at the
//!   first step where that reaches `m`: the step is predicted exactly, and
//!   the time from the step of the first converted quantum to the step of
//!   the last (each the ceiling of a real instant) is `m L / P`
//!   (`L` per quantum, in energy quanta: 2,256,999.6 J/kg from the
//!   authored 2,257,000 and the rounding of `h_v`) to within one step.
//! - Vapour holds exactly the mass the water had.
//! - Then the vapour warms at `P / (m c_v)`.

mod subst;
use fluids_sim::{Cell, Phase, react};
use subst::*;

#[test]
fn boiling_holds_the_temperature_and_takes_m_l_over_p() {
    let t = compiled();
    let (w, vap) = (t.id("water").unwrap(), t.id("vapour").unwrap());
    let m: u128 = 1024 * 1_000_000;
    let mut c = Cell::new();
    c.add_mass(&t, w, m, 293_150);
    let (cl, cv) = (t.get(w).heat_capacity as u128, t.get(vap).heat_capacity as u128);
    let hc0 = m * cl;
    let e0 = c.energy;
    let p: u128 = 1 << 33;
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
        c.add_energy(p as i128);
        let fx = react(c.view(), &t, 60, Phase::Liquid);
        let converted = c.mass_of(&t, vap);
        // The exact prediction of what has converted by now.
        let ex = excess(s);
        let predicted = if ex <= 0 { 0 } else { (ex as u128 / lu).min(m) };
        assert_eq!(converted, predicted, "step {s}");
        assert_eq!(
            fx.carrier_delta,
            -(fx.carrier_delta.abs()),
            "boiling only removes liquid"
        );
        let temp = c.temperature_mk(&t).unwrap();
        if converted == 0 {
            let analytic = 293_150.0 + s as f64 * p as f64 * 1e6 / hc0 as f64;
            let d = (temp as f64 - analytic).abs();
            assert!(d <= 1.0, "step {s}: {temp} mK against {analytic}");
            worst_heat = worst_heat.max(d);
        } else {
            first.get_or_insert(s);
            if converted < m {
                let hc = c.heat_capacity(&t);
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
    assert_eq!(c.mass_of(&t, w), 0);
    assert_eq!(c.mass_of(&t, vap), m, "the vapour has exactly the water's mass");
    // The first converting step is the ceiling of the instant the excess
    // reached L (a quantum's latent heat, 3e-4 of a step past the
    // crossing), the last the ceiling of the instant it reached m L: their
    // difference is within one step of m L / P.
    let duration = (last - first) as f64;
    let analytic = m as f64 * latent as f64 / 1e6 / p as f64;
    let authored = m as f64 * 2_257_000.0 / p as f64;
    assert!(
        (duration - analytic).abs() <= 1.0,
        "{duration} steps against m L / P = {analytic}"
    );

    // Then the vapour warms at P / (m c_v).
    let t1 = c.temperature_mk(&t).unwrap();
    for _ in 0..1000 {
        c.add_energy(p as i128);
        react(c.view(), &t, 60, Phase::Liquid);
    }
    let rise = (c.temperature_mk(&t).unwrap() - t1) as f64;
    let want = 1000.0 * p as f64 * 1e6 / (m * cv) as f64;
    assert!((rise - want).abs() <= 2.0, "vapour warmed {rise} mK against {want}");
    eprintln!(
        "gate 4: heating within {worst_heat:.2} mK of T0 + tP/(mc); boiling from step {first} to {last}: {duration} steps against m L / P = {analytic:.2} ({authored:.2} with the authored 2,257,000 J/kg), held at 373150 mK; vapour mass {m} quanta exactly; vapour warmed {rise} mK against {want:.1}"
    );
}
