//! Substance gate 7: the widths SUBSTANCES.md section 3 states hold the
//! largest quantities, computed here in exact integers, and the ends of
//! every range stepped through the real tile step (in debug, where Rust
//! checks every operation, as well as in release).

mod common;
use common::*;
use fluids_sim::energy::{EPS_SHIFT, MAX_ELU, elu_shift};
use fluids_sim::substance::{MAX_ENERGY_J_KG, MAX_RATE, MAX_TEMPERATURE_MK, MAX_UNIT_HEAT, Phase, Table};
use fluids_sim::units::{HEIGHT_LIMIT, MAX_LEVEL, MAX_SUBSTEPS, rate_den};
use fluids_sim::wide::U256;
use fluids_sim::{GridSpec, LevelConsts, SegmentSpec, TileSet};

fn bits(x: u128) -> u32 {
    128 - x.leading_zeros()
}

/// A liquid's base unit is 2^-18 m^3 and the mass quantum 2^-18 g, so a
/// unit of a liquid of density rho g/m^3 is rho quanta; the energy quantum
/// is a mass quantum times 1 J/kg (2^-18 mJ).
#[test]
fn units_are_their_definitions() {
    let f = fluid_of(&sample_table(), "water", 293_150);
    let w = f.table.id("water").unwrap();
    assert_eq!(f.table.get(w).mass_per_unit, 1_000_000);
    let spec = GridSpec {
        nx: 1,
        ny: 1,
        columns: vec![vec![SegmentSpec::open(0, 0)]],
    };
    let mut c = TileSet::with_tile(&spec, LevelConsts::new(0, 1), &f, 4);
    // 1 kg of water at 1 K: 2^18 x 1000 quanta holding 4186 J = 4186e3 mJ.
    let kg = 1000u128 << 18;
    c.add_mass(0, 0, 0, w, kg, 1000);
    assert_eq!(c.cell(0, 0, 0).energy, 4_186_000u128 << 18);
    assert_eq!(c.temperature_mk(0, 0, 0), Some(1000));
    // 262.144 base units: 262 whole and the rest as mass under a unit.
    assert_eq!(c.amount(0, 0, 0), 262);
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
    let content = U256::mul(ocean, MAX_ENERGY_J_KG as u128);
    assert!(content.hi == 0 && bits(content.lo) <= 127);
    let air = 5_150_000_000_000_000_000_000u128 << 18;
    assert!(bits(air) <= 91);
    eprintln!(
        "gate 7: ocean 2^{} quanta, its sensible energy 2^{} quanta, the ledgers are i128",
        bits(ocean),
        bits(sensible)
    );
}

/// The step's energy widths (SUBSTANCES.md section 3) at the coarsest
/// level, from the constants.
#[test]
fn the_step_widths_hold_at_every_level() {
    // eps: a base unit's energy at the hottest temperature over 2^16.
    let eps_max = (MAX_UNIT_HEAT - 1) * u128::from(MAX_TEMPERATURE_MK) / (1_000_000u128 << EPS_SHIFT);
    assert!(eps_max < 1 << 31, "eps is 2^{}", (eps_max as f64).log2());
    // eps V + rho with V at most the height limit in level units: under
    // MAX_ELU, and every eps F (F <= V) an i64.
    let v_max = HEIGHT_LIMIT as u128;
    assert!(eps_max * v_max + v_max <= MAX_ELU);
    assert!(eps_max * v_max < 1 << 63);
    for level in [0, MAX_LEVEL] {
        // A segment's whole energy in quanta, and 10^6 E against HC T in
        // 256 bits.
        let e = (MAX_ELU << elu_shift(level)) | ((1 << elu_shift(level)) - 1);
        let base = v_max << (2 * level); // base units
        let hc = base * (MAX_UNIT_HEAT - 1);
        assert!(bits(hc) <= 108, "a lane's heat capacity is 2^{}", bits(hc));
        assert!(bits(hc) + 6 <= 114, "64 lanes' sum fits u128");
        let _ = U256::mul(e, 1_000_000);
        let _ = U256::mul(hc, u128::from(MAX_TEMPERATURE_MK));
        // erem: under one ELU plus a base remainder's energy (under 4^L
        // base units at the hottest temperature).
        let erem = (1u128 << elu_shift(level))
            + ((1u128 << (2 * level)) * (MAX_UNIT_HEAT - 1) * u128::from(MAX_TEMPERATURE_MK) / 1_000_000);
        assert!(bits(erem) <= 82);
        // A rate step: mass (base units x a u32 density) x rate +
        // remainder, the remainder under the denominator.
        let mass = base * u128::from(u32::MAX);
        let d = rate_den(&LevelConsts::new(level, MAX_SUBSTEPS));
        assert!(d < 1 << 62);
        assert!(
            mass.checked_mul(u128::from(MAX_RATE))
                .and_then(|x| x.checked_add(d))
                .is_some()
        );
        // A reaction's energy: extents x release <= mass x |energy|.
        assert!(bits(mass) + bits(MAX_ENERGY_J_KG as u128) <= 127);
        eprintln!(
            "gate 7 L{level}: eps < 2^{:.2}, eps V < 2^{:.2} ELU, a lane's HC 2^{}, erem 2^{}, rate step 2^{}",
            (eps_max as f64).log2(),
            ((eps_max * v_max) as f64).log2(),
            bits(hc),
            bits(erem),
            bits(mass * u128::from(MAX_RATE) + d)
        );
    }
}

/// The hottest, most heat-holding liquid and a gas, 11 km deep at the
/// hottest temperature beside a cold one and a dry column, stepped at
/// level 0 and the coarsest level: no overflow, the ledgers exact, the
/// temperatures inside their range.
#[test]
fn the_ends_of_every_range_step_through_the_tile_step() {
    let mut hot = row("hot", Phase::Liquid, 1_000_000, 8_796_093, 0);
    hot.chezy = 40;
    let tb = Table {
        substances: vec![
            row("water", Phase::Liquid, 1_000_000, 4_186_000, 0),
            hot,
            row("exhaust", Phase::Gas, 1977, 844_000, MAX_ENERGY_J_KG),
        ],
        ..Default::default()
    };
    let f = fluid_of(&tb, "water", 293_150);
    let id = |n: &str| f.table.id(n).unwrap();
    for level in [0, MAX_LEVEL] {
        let k = LevelConsts::new(level, 64);
        let ocean = i64::from(delta(11_000.0));
        let floor = -HEIGHT_LIMIT + 1;
        let columns = vec![
            vec![SegmentSpec::open(floor, ocean)],
            vec![SegmentSpec::open(floor, ocean)],
            vec![SegmentSpec::open(floor, 0)],
            vec![SegmentSpec::open(floor, 0)],
        ];
        let mut c = TileSet::with_tile(&GridSpec { nx: 4, ny: 1, columns }, k, &f, 4);
        // Column 0: the hot liquid alone at the hottest temperature, with
        // the gas; column 1: water at 1 K.
        let units = (ocean as u128) << (2 * level);
        let x = c.cell(0, 0, 0);
        assert_eq!(x.parts[0].mass, units * 1_000_000);
        c.set_cell(
            0,
            0,
            0,
            &cell_of(&[(id("hot"), units * 1_000_000), (id("exhaust"), units * 1977)], 0),
        );
        c.set_temperature(0, 0, 0, MAX_TEMPERATURE_MK - 1);
        c.set_temperature(1, 0, 0, 1);
        let (lo, hi) = (1u64, u64::from(MAX_TEMPERATURE_MK));
        for _ in 0..200 {
            step(&mut c);
            for (i, j, s) in c.segment_ids() {
                if let Some(t) = c.temperature_mk(i, j, s) {
                    assert!((lo - 1..=hi).contains(&t), "L{level}: {t} mK at ({i}, {j}, {s})");
                }
            }
        }
        let moved = c.amount(2, 0, 0) + c.amount(3, 0, 0);
        assert!(moved > 0, "L{level}: the dam broke");
        eprintln!(
            "gate 7 L{level}: 11 km of a 2^43 unit-heat liquid at {} mK beside water at 1 mK, 200 steps exact; {} level units moved into the dry columns, classes {:?}",
            MAX_TEMPERATURE_MK - 1,
            moved,
            c.class_counts()
        );
    }
}
