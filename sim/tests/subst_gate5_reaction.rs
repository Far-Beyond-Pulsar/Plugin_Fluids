//! Substance gate 5: a reaction `fuel + 4 oxygen -> 4 exhaust + smoke`
//! (mass parts) releasing the fuel's energy content, 5e7 J/kg of fuel
//! (1e7 J/kg of reactants), at a rate of 1/2 a second in the fuel, in a
//! cell held above its 600 K ignition temperature.
//!
//! Expected (SUBSTANCES.md sections 6.3 and 7):
//!
//! - Every extent consumes 1 quantum of fuel and 4 of oxygen and makes 4 of
//!   exhaust and 1 of smoke: the changes are in that proportion exactly.
//! - Sensible energy rises by exactly `extents x 5e7` energy quanta.
//! - The rate law: each step delivers `floor(m_f k' + rho)` extents with
//!   `k' = 2^23 / (2^24 x 60) = 1/120` and the fraction `rho` carried, so
//!   `m_f(t+1) = m_f(t) (1 - k') - (rho_t - rho_(t+1))`. Summed by parts,
//!   the carried fractions telescope, and
//!   `|m_f(t) - m_f(0) (1 - k')^t| < 2 nu_f = 2` quanta (the bound is
//!   `3 nu - 1` for a key reactant with `nu` parts, from the floor of
//!   `m / nu`).
//! - With oxygen limiting it stops when fewer than 4 quanta of oxygen are
//!   left, with the fuel reduced by exactly `floor(oxygen / 4)`.

mod subst;
use fluids_sim::{Cell, Phase, react};
use subst::*;

fn table_without_decay() -> fluids_sim::Compiled {
    let mut tb = table();
    for s in tb.substances.iter_mut() {
        s.decay = None;
    }
    tb.compile().unwrap()
}

#[test]
fn reaction_follows_its_rate_law_and_releases_its_energy_exactly() {
    let t = table_without_decay();
    let (fuel, oxy, exh, smoke) = (
        t.id("fuel").unwrap(),
        t.id("oxygen").unwrap(),
        t.id("exhaust").unwrap(),
        t.id("smoke").unwrap(),
    );
    let mut c = Cell::new();
    let f0: u128 = 1_000_000_000;
    let o0: u128 = 8_000_000_000;
    c.add_mass(&t, fuel, f0, 700_000);
    c.add_mass(&t, oxy, o0, 700_000);
    let e0 = c.energy;
    let total0 = c.total_energy(&t);
    let k = 1.0f64 / 120.0;
    let mut worst = 0.0f64;
    let mut at4s = 0u128;
    for s in 1..=3000u32 {
        react(c.view(), &t, 60, Phase::Liquid);
        let mf = c.mass_of(&t, fuel);
        let extents = f0 - mf;
        assert_eq!(o0 - c.mass_of(&t, oxy), 4 * extents);
        assert_eq!(c.mass_of(&t, exh), 4 * extents);
        assert_eq!(c.mass_of(&t, smoke), extents);
        assert_eq!(
            c.energy - e0,
            extents * 50_000_000,
            "energy released is extents x release"
        );
        assert_eq!(c.total_energy(&t), total0);
        let exact = f0 as f64 * (1.0 - k).powi(s as i32);
        let d = (mf as f64 - exact).abs();
        assert!(d < 2.0, "step {s}: fuel {mf} against {exact}");
        worst = worst.max(d);
        if s == 240 {
            at4s = mf;
        }
    }
    // Against the continuous law at 4 s (two time constants): the explicit
    // step's own error, -t k^2 dt / 2 relative to first order.
    let continuous = f0 as f64 * (-2.0f64).exp();
    eprintln!(
        "gate 5: 3000 steps, fuel within {worst:.3} quanta of m0 (1 - k dt)^t (bound 2); at 4 s it is {:.3e} relative from the continuous m0 e^-kt (expected about -2 k dt / 2 = {:.3e})",
        (at4s as f64 - continuous) / continuous,
        -2.0 * k / 2.0
    );
}

#[test]
fn reaction_stops_at_the_limiting_reactant() {
    let t = table_without_decay();
    let (fuel, oxy) = (t.id("fuel").unwrap(), t.id("oxygen").unwrap());
    let mut c = Cell::new();
    let f0: u128 = 1_000_000_000;
    let o0: u128 = 2_000_000_003;
    c.add_mass(&t, fuel, f0, 700_000);
    c.add_mass(&t, oxy, o0, 700_000);
    for _ in 0..20_000 {
        react(c.view(), &t, 60, Phase::Liquid);
    }
    assert_eq!(c.mass_of(&t, oxy), 3, "oxygen left: under one extent's 4 quanta");
    assert_eq!(c.mass_of(&t, fuel), f0 - o0 / 4);
    let before = c.clone();
    react(c.view(), &t, 60, Phase::Liquid);
    assert_eq!(c, before, "nothing more reacts");
}

#[test]
fn a_cold_cell_does_not_react() {
    let t = table_without_decay();
    let mut c = Cell::new();
    c.add_mass(&t, t.id("fuel").unwrap(), 1_000_000, 500_000);
    c.add_mass(&t, t.id("oxygen").unwrap(), 4_000_000, 500_000);
    let before = c.clone();
    for _ in 0..100 {
        react(c.view(), &t, 60, Phase::Liquid);
    }
    assert_eq!(c, before);
}
