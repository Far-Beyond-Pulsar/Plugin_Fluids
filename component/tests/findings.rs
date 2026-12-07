//! The substance table's problems as findings: one error a problem, naming
//! its files and row, grouped by the file and opening it; none once the
//! table is valid, so publishing the set clears what was fixed.

use std::path::Path;

use fluids_component::findings::findings;
use fluids_component::project::{ProjectTable, SubstanceFile};
use pulsar_findings::{Action, Category, Location, Severity};

fn liquid(name: &str) -> String {
    format!(
        "version = 1\n[[substances]]\nname = \"{name}\"\nphase = \"liquid\"\ndensity_g_m3 = 1_000_000\nchezy = 40\n\
         diffusion_mm2_s = 0\nheat_capacity_mj_kg_k = 4_000_000\nenergy_j_kg = 0\n"
    )
}

#[test]
fn every_problem_is_a_finding_naming_its_file_and_row() {
    let root = Path::new("/project");
    let table = ProjectTable::load(vec![
        SubstanceFile::new("a/water.substances.toml", liquid("water")),
        SubstanceFile::new("b/water.substances.toml", liquid("water")),
        SubstanceFile::new(
            "c/boil.substances.toml",
            "version = 1\n[[transitions]]\nname = \"boil\"\nfrom = \"water\"\nto = \"steam\"\nwhen = { above = 373_124 }\n",
        ),
    ]);
    let found = findings(root, &table.problems);
    assert_eq!(found.len(), 2, "{found:#?}");

    let duplicate = &found[0];
    assert_eq!(duplicate.category, Category::Project);
    assert_eq!(duplicate.severity, Severity::Error);
    assert_eq!(
        duplicate.title,
        "Substance 'water': duplicate substance name"
    );
    assert_eq!(
        duplicate.subject.as_deref(),
        Some("a/water.substances.toml")
    );
    assert!(
        duplicate
            .detail
            .starts_with("In a/water.substances.toml and b/water.substances.toml."),
        "{}",
        duplicate.detail
    );
    assert_eq!(
        duplicate.location,
        Location::Asset(root.join("a/water.substances.toml"))
    );
    let opened: Vec<_> = duplicate
        .actions
        .iter()
        .map(|action| match &action.action {
            Action::OpenFile { path, .. } => path.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        opened,
        [
            root.join("a/water.substances.toml"),
            root.join("b/water.substances.toml")
        ]
    );

    let unknown = &found[1];
    assert_eq!(
        unknown.title,
        "Transition 'boil': unknown substance 'steam'"
    );
    assert_eq!(unknown.subject.as_deref(), Some("c/boil.substances.toml"));
    assert!(unknown.detail.starts_with("In c/boil.substances.toml."));

    // Keys are what the finding is about: the same on a reload.
    let again = ProjectTable::load(vec![
        SubstanceFile::new("c/boil.substances.toml", unknown_boil()),
        SubstanceFile::new("b/water.substances.toml", liquid("water")),
        SubstanceFile::new("a/water.substances.toml", liquid("water")),
    ]);
    let keys =
        |list: &[pulsar_findings::Finding]| list.iter().map(|f| f.key.clone()).collect::<Vec<_>>();
    assert_eq!(keys(&findings(root, &again.problems)), keys(&found));
}

fn unknown_boil() -> String {
    "version = 1\n[[transitions]]\nname = \"boil\"\nfrom = \"water\"\nto = \"steam\"\nwhen = { above = 373_124 }\n".into()
}

#[test]
fn a_valid_table_has_no_findings() {
    let table = ProjectTable::load(vec![SubstanceFile::new(
        "a.substances.toml",
        liquid("water"),
    )]);
    assert!(table.compiled.is_some());
    assert!(findings(Path::new("/project"), &table.problems).is_empty());
}

#[test]
fn a_limit_of_the_whole_table_is_grouped_under_the_table() {
    let tags: Vec<String> = (0..129).map(|i| format!("\"t{i}\"")).collect();
    let text = format!("{}tags = [{}]\n", liquid("water"), tags.join(", "));
    let table = ProjectTable::load(vec![SubstanceFile::new("a.substances.toml", text)]);
    let found = findings(Path::new("/project"), &table.problems);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].subject.as_deref(), Some("Substance table"));
    assert_eq!(found[0].location, Location::None);
    assert!(found[0].actions.is_empty());
}
