//! Substance gate 6: table validation. Each class of bad row is refused,
//! and the error names the row and the reason (SUBSTANCES.md section 8.3),
//! and references the rows it is about by kind and position (`RowRef`).
//! Each case starts from the valid sample table and breaks one thing.

mod common;
use common::*;
use fluids_sim::substance::{Decay, RowRef, When};
use fluids_sim::{Compiled, Phase, Rate, Table};

fn table() -> Table {
    sample_table()
}

fn compiled() -> Compiled {
    sample_table().compile().unwrap()
}

/// Compiles `tb` and asserts it is refused with an error on `row` whose
/// reason contains `why`.
fn refused(tb: Table, row: &str, why: &str) {
    let errs = tb.compile().expect_err("the table should be refused");
    assert!(
        errs.iter().any(|e| e.row == row && e.reason.contains(why)),
        "expected '{why}' on '{row}', got {errs:?}"
    );
}

fn sub(tb: &mut Table, name: &str) -> usize {
    tb.substances.iter().position(|s| s.name == name).unwrap()
}

#[test]
fn the_sample_table_is_valid() {
    let c = compiled();
    assert_eq!(c.substances.len(), 8);
    assert_eq!(c.processes.len(), 4, "smoke's decay, boil, condense, burn");
}

#[test]
fn unknown_names_are_refused() {
    let mut tb = table();
    tb.transitions[0].to = "steam".into();
    refused(tb, "boil", "unknown substance 'steam'");
    let mut tb = table();
    tb.reactions[0].reactants[1].0 = "air".into();
    refused(tb, "burn", "unknown substance 'air'");
    let mut tb = table();
    let i = sub(&mut tb, "smoke");
    tb.substances[i].decay = Some(Decay {
        rate: Rate(1 << 20),
        into: Some("ash".into()),
    });
    refused(tb, "smoke (decay)", "unknown substance 'ash'");
    let mut tb = table();
    tb.reactions[0].requires_tag = Some("spark".into());
    refused(tb, "burn", "unknown tag 'spark'");
}

#[test]
fn duplicate_and_empty_names_are_refused() {
    let mut tb = table();
    let dup = tb.substances[0].clone();
    tb.substances.push(dup);
    refused(tb, "water", "duplicate substance name");
    let mut tb = table();
    tb.substances.push(row("", Phase::Gas, 1, 1, 0));
    refused(tb, "substance #8", "empty name");
}

#[test]
fn unbalanced_mass_is_refused() {
    let mut tb = table();
    tb.reactions[0].products[0].1 = 3;
    refused(tb, "burn", "mass does not balance: reactants 5 parts, products 4 parts");
    let mut tb = table();
    tb.reactions[0].products[0].1 = 0;
    refused(tb, "burn", "zero mass parts");
    let mut tb = table();
    tb.reactions[0].products.clear();
    refused(tb, "burn", "needs reactants and products");
    let mut tb = table();
    tb.reactions[0].reactants.push(("fuel".into(), 1));
    refused(tb, "burn", "appears twice");
}

#[test]
fn units_that_break_a_ledger_are_refused() {
    let mut tb = table();
    let i = sub(&mut tb, "vapour");
    tb.substances[i].heat_capacity_mj_kg_k = 0;
    refused(tb, "vapour", "heat capacity is zero");
    let mut tb = table();
    tb.substances[0].density_g_m3 = 0;
    refused(tb, "water", "density is zero");
    let mut tb = table();
    let i = sub(&mut tb, "smoke");
    tb.substances[i].aerosol_unit_quanta = 0;
    refused(tb, "smoke", "an aerosol needs a unit");
    let mut tb = table();
    tb.substances[0].aerosol_unit_quanta = 5;
    refused(tb, "water", "only an aerosol sets its unit");
    let mut tb = table();
    tb.substances[0].density_g_m3 = u32::MAX;
    tb.substances[0].heat_capacity_mj_kg_k = u32::MAX;
    refused(tb, "water", "reaches 2^43");
    // Twice water's unit heat is the limit: 1e6 g/m^3 at 8.8e6 mJ/(kg K).
    let mut tb = table();
    tb.substances[1].heat_capacity_mj_kg_k = 8_796_094;
    refused(tb, "dye", "reaches 2^43");
    let mut tb = table();
    tb.substances[1].heat_capacity_mj_kg_k = 8_796_093;
    tb.compile().expect("just under 2^43");
    let mut tb = table();
    let i = sub(&mut tb, "fuel");
    tb.substances[i].energy_j_kg = 1 << 40;
    refused(tb, "fuel", "energy content beyond");
}

#[test]
fn rates_outside_the_tick_are_refused() {
    let mut tb = table();
    tb.reactions[0].rate = Rate(0);
    refused(tb, "burn", "rate is zero");
    let mut tb = table();
    tb.transitions[1].rate = Some(Rate(61 << 24));
    refused(tb, "condense", "faster than one e-fold a tick");
    let mut tb = table();
    tb.transitions[0].when = When::Above(1 << 24);
    refused(tb, "boil", "beyond 8388608");
}

#[test]
fn transitions_that_run_without_energy_are_refused() {
    // Above its threshold, releasing heat: it would heat itself and run on.
    let mut tb = table();
    tb.transitions[0].from = "vapour".into();
    tb.transitions[0].to = "water".into();
    tb.transitions[0].latent_j_kg = None;
    refused(tb, "boil", "runs without energy: above its threshold it releases heat");
    // Below its threshold, taking heat.
    let mut tb = table();
    tb.transitions[1].from = "water".into();
    tb.transitions[1].to = "vapour".into();
    refused(tb, "condense", "runs without energy: below its threshold it takes heat");
    // To itself.
    let mut tb = table();
    tb.transitions[0].to = "water".into();
    refused(tb, "boil", "from a substance to itself");
}

#[test]
fn cycles_that_run_without_energy_are_refused() {
    // Boil above 373.15 K but condense below 380 K: between them both run
    // and water cycles through vapour for ever with no heat put in.
    let mut tb = table();
    tb.transitions[1].when = When::Below(380_000);
    let errs = tb.compile().unwrap_err();
    let e = errs.iter().find(|e| e.reason.contains("cycle")).expect("a cycle error");
    assert!(e.reason.contains("boil") && e.reason.contains("condense"), "{e:?}");
    // A reaction and a decay closing a loop at every temperature.
    let mut tb = table();
    let i = sub(&mut tb, "exhaust");
    tb.substances[i].decay = Some(Decay {
        rate: Rate(1 << 20),
        into: Some("fuel".into()),
    });
    let errs = tb.compile().unwrap_err();
    assert!(
        errs.iter()
            .any(|e| e.reason.contains("cycle") && e.reason.contains("burn")),
        "{errs:?}"
    );
    // Thresholds that do not overlap are fine (the sample table).
    compiled();
}

#[test]
fn stated_energies_that_disagree_are_refused() {
    let mut tb = table();
    tb.transitions[0].latent_j_kg = Some(2_260_000);
    refused(tb, "boil", "disagrees with the substances' energies");
    let mut tb = table();
    tb.reactions[0].energy_j_kg = Some(9_000_000);
    refused(tb, "burn", "by the substances' energies");
}

#[test]
fn too_many_tags_are_refused() {
    let mut tb = table();
    tb.substances[0].tags = (0..129).map(|i| format!("t{i}")).collect();
    refused(tb, "table", "distinct tags");
}

#[test]
fn every_error_is_reported_at_once() {
    let mut tb = table();
    tb.transitions[0].to = "steam".into();
    tb.reactions[0].products[0].1 = 3;
    tb.substances[0].density_g_m3 = 0;
    let errs = tb.compile().unwrap_err();
    assert!(errs.len() >= 3, "{errs:?}");
}

/// The one error whose reason contains `why`, from a refused `tb`.
fn error_on(tb: Table, why: &str) -> fluids_sim::TableError {
    let errs = tb.compile().expect_err("the table should be refused");
    let mut found = errs.into_iter().filter(|e| e.reason.contains(why));
    let e = found.next().unwrap_or_else(|| panic!("no '{why}'"));
    assert!(found.next().is_none(), "one error for '{why}'");
    e
}

#[test]
fn every_error_references_the_rows_it_is_about() {
    // A row of each kind, by its position in its list.
    let mut tb = table();
    tb.substances[0].density_g_m3 = 0;
    assert_eq!(error_on(tb, "density is zero").rows, [RowRef::Substance(0)]);
    let mut tb = table();
    tb.substances.push(row("", Phase::Gas, 1, 1, 0));
    assert_eq!(error_on(tb, "empty name").rows, [RowRef::Substance(8)]);
    let mut tb = table();
    let i = sub(&mut tb, "smoke");
    tb.substances[i].decay = Some(Decay {
        rate: Rate(1 << 20),
        into: Some("ash".into()),
    });
    assert_eq!(error_on(tb, "unknown substance 'ash'").rows, [RowRef::Decay(i)]);
    let mut tb = table();
    tb.transitions[1].rate = Some(Rate(0));
    assert_eq!(error_on(tb, "rate is zero").rows, [RowRef::Transition(1)]);
    let mut tb = table();
    tb.reactions[0].products[0].1 = 3;
    assert_eq!(error_on(tb, "mass does not balance").rows, [RowRef::Reaction(0)]);
    let mut tb = table();
    tb.substances[0].tags = (0..129).map(|i| format!("t{i}")).collect();
    assert_eq!(error_on(tb, "distinct tags").rows, [RowRef::Table]);

    // A name three rows share: one error naming all three, in table order.
    let mut tb = table();
    let water = tb.substances[0].clone();
    tb.substances.push(water.clone());
    tb.substances.insert(3, water);
    let e = error_on(tb, "duplicate substance name");
    assert_eq!(e.row, "water");
    assert_eq!(
        e.rows,
        [RowRef::Substance(0), RowRef::Substance(3), RowRef::Substance(9)]
    );
    // Unnamed substances are each `empty name`, not a duplicate of each other.
    let mut tb = table();
    tb.substances.push(row("", Phase::Gas, 1, 1, 0));
    tb.substances.push(row("", Phase::Gas, 1, 1, 0));
    let errs = tb.compile().unwrap_err();
    assert!(errs.iter().all(|e| e.reason == "empty name"), "{errs:?}");
    assert_eq!(errs.len(), 2);

    // A cycle: every process row on it.
    let mut tb = table();
    tb.transitions[1].when = When::Below(380_000);
    assert_eq!(
        error_on(tb, "cycle").rows,
        [RowRef::Transition(0), RowRef::Transition(1)]
    );
    let mut tb = table();
    let i = sub(&mut tb, "exhaust");
    tb.substances[i].decay = Some(Decay {
        rate: Rate(1 << 20),
        into: Some("fuel".into()),
    });
    let errs = tb.compile().unwrap_err();
    let cycle = errs.iter().find(|e| e.reason.contains("cycle")).expect("a cycle");
    assert_eq!(cycle.rows, [RowRef::Decay(i), RowRef::Reaction(0)]);
}
