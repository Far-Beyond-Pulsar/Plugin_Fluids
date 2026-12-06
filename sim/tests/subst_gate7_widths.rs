//! Substance gate 7: the widths SUBSTANCES.md section 3 states hold the
//! largest quantities, computed here in exact integers.

mod subst;
use fluids_sim::Cell;
use fluids_sim::substance::{MAX_ENERGY_J_KG, MAX_RATE, MAX_TEMPERATURE_MK, MAX_UNIT_HEAT};
use fluids_sim::units::{HEIGHT_SHIFT, MAX_LEVEL};
use fluids_sim::wide::U256;
use subst::*;

fn bits(x: u128) -> u32 {
    128 - x.leading_zeros()
}

/// A liquid's unit is 2^-18 m^3 and the mass quantum 2^-18 g, so a unit of
/// a liquid of density rho g/m^3 is rho quanta; the energy quantum is a
/// mass quantum times 1 J/kg (2^-18 mJ), so a content energy in J/kg is
/// energy quanta a mass quantum.
#[test]
fn units_are_their_definitions() {
    let t = compiled();
    let w = t.get(t.id("water").unwrap());
    assert_eq!(w.mass_per_unit, 1_000_000);
    // 1 kg of water at 1 K above 0: E = HC x T / 10^6 with HC = quanta x
    // mJ/(kg K): one kilogram is 2^18 x 1000 quanta; 4186 J = 4186e3 mJ =
    // 4186e3 x 2^18 quanta.
    let mut c = Cell::new();
    let kg = 1000u128 << 18;
    c.add_mass(&t, t.id("water").unwrap(), kg, 1000);
    assert_eq!(c.energy, 4_186_000u128 << 18);
    assert_eq!(c.temperature_mk(&t), Some(1000));
}

#[test]
fn the_largest_reservoirs_fit_the_ledgers() {
    // Earth's ocean, 1.335e18 m^3 of sea water (1,025,000 g/m^3, 3993
    // J/(kg K)) at 300 K.
    let units: u128 = 1_335_000_000_000_000_000u128 << 18;
    let ocean = units * 1_025_000;
    assert!(bits(ocean) <= 99, "ocean mass is 2^{}", bits(ocean));
    let sensible = ocean * 3_993_000 / 1_000_000 * 300_000;
    assert!(bits(sensible) <= 119, "ocean sensible energy is 2^{}", bits(sensible));
    // Even an ocean of the most energetic substance a table may hold.
    let content = U256::mul(ocean, MAX_ENERGY_J_KG as u128);
    assert!(content.hi == 0 && bits(content.lo) <= 127);
    // Earth's atmosphere, 5.15e18 kg.
    let air = 5_150_000_000_000_000_000_000u128 << 18;
    assert!(bits(air) <= 91);
    eprintln!(
        "gate 7: ocean 2^{} quanta, its sensible energy 2^{} quanta, the ledgers are i128",
        bits(ocean),
        bits(sensible)
    );
}

#[test]
fn the_coarsest_cell_fits_its_widths() {
    // An 11 km water column at level 17: 2^61.4 units (UNITS.md).
    let units: u128 = (11_000u128 << HEIGHT_SHIFT) << (2 * MAX_LEVEL);
    assert!(units < 1 << 62);
    let mass = units * 1_000_000;
    let hc = mass * 4_186_000;
    assert!(bits(hc) <= 104, "heat capacity 2^{}", bits(hc));
    // Sensible energy at the hottest authored temperature, and the
    // temperature comparison 10^6 E against HC T, are under 2^128.
    let e = hc * u128::from(MAX_TEMPERATURE_MK) / 1_000_000;
    assert!(bits(e) <= 107);
    assert!(U256::mul(e, 1_000_000).hi == 0);
    assert!(U256::mul(hc, u128::from(MAX_TEMPERATURE_MK)).hi == 0);
    // A slot at the kernel's height limit (2^62 units) with the largest
    // unit heat (2^60) has a heat capacity under 2^122: a cell's sum fits
    // u128 for up to 64 slots.
    assert!(bits((1u128 << 62) * (MAX_UNIT_HEAT - 1)) <= 122);
    // An atmosphere column at level 17 (10,330 kg/m^2 of air at the
    // reference density 1292 g/m^3: 8.0 km) in reference-volume units.
    let air_units = ((10_330_000u128 << HEIGHT_SHIFT) / 1292) << (2 * MAX_LEVEL);
    assert!(air_units < 1 << 62);
}

#[test]
fn rate_and_reaction_products_fit() {
    // A rate step: mass (amount 2^63 x unit 2^32) x rate + remainder.
    let base = (1u128 << 95) - 1;
    let d = (60u128 << 32) << 24; // 2^32 substeps a tick, a bound
    assert!(
        base.checked_mul(u128::from(MAX_RATE))
            .and_then(|x| x.checked_add(d))
            .is_some()
    );
    assert!(d < 1 << 64, "the remainder is a u64");
    // A reaction's energy: extents x release <= mass x |energy| < 2^123.
    assert!(bits(base * MAX_ENERGY_J_KG as u128) <= 124);
}
