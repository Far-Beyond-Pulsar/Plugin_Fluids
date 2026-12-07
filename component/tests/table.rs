//! The substance table as an asset: the shipped table compiles; a file keeps
//! every integer through a write and a read; a project's files merge in path
//! order, which sets the ids; every problem names its file and row; the
//! format's version seam migrates old files and refuses new ones.

use fluids_component::format::{self, FORMAT_VERSION, FormatError, MIGRATIONS, RowKind};
use fluids_component::project::{ProjectTable, SubstanceFile};
use fluids_sim::substance::{
    Decay, Phase, Rate, ReactionRow, SubstanceRow, Table, TransitionRow, When,
};

const SHIPPED: &str = include_str!("../../assets/substances/default.substances.toml");

fn liquid(name: &str) -> String {
    format!(
        "[[substances]]\nname = \"{name}\"\nphase = \"liquid\"\ndensity_g_m3 = 1_000_000\nchezy = 40\n\
         diffusion_mm2_s = 0\nheat_capacity_mj_kg_k = 4_000_000\nenergy_j_kg = 0\n"
    )
}

fn file(path: &str, body: &str) -> SubstanceFile {
    SubstanceFile::new(path, format!("version = {FORMAT_VERSION}\n\n{body}"))
}

#[test]
fn the_shipped_table_compiles() {
    let table = format::parse(SHIPPED).expect("the shipped file reads");
    let compiled = table.compile().expect("the shipped table compiles");
    let names: Vec<&str> = compiled
        .substances
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(names, ["water", "water vapour", "dry air", "smoke"]);
    let phase = |name: &str| compiled.get(compiled.id(name).unwrap()).phase;
    assert_eq!(phase("water"), Phase::Liquid);
    assert_eq!(phase("water vapour"), Phase::Gas);
    assert_eq!(phase("dry air"), Phase::Gas);
    assert_eq!(phase("smoke"), Phase::Aerosol);
    let processes: Vec<&str> = compiled.processes.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(processes, ["boil", "condense"]);
}

/// Every field of every row kind set, the integers at their type's limits
/// where the format allows it (a TOML integer is an `i64`), so a write and a
/// read keep each one exactly.
fn every_field() -> Table {
    Table {
        substances: vec![
            SubstanceRow {
                name: "a".into(),
                phase: Phase::Liquid,
                density_g_m3: u32::MAX,
                aerosol_unit_quanta: 0,
                chezy: u32::MAX - 1,
                diffusion_mm2_s: 7,
                heat_capacity_mj_kg_k: 4_181_300,
                energy_j_kg: i64::MIN,
                decay: Some(Decay {
                    rate: Rate(u32::MAX),
                    into: Some("b".into()),
                }),
                optics: vec![0, 1, 254, 255],
                tags: vec!["wet".into(), "toxic".into()],
            },
            SubstanceRow {
                name: "b".into(),
                phase: Phase::Aerosol,
                density_g_m3: 1,
                aerosol_unit_quanta: u32::MAX,
                chezy: 0,
                diffusion_mm2_s: 0,
                heat_capacity_mj_kg_k: 1,
                energy_j_kg: i64::MAX,
                decay: Some(Decay {
                    rate: Rate(1),
                    into: None,
                }),
                optics: vec![],
                tags: vec![],
            },
            SubstanceRow {
                name: "c".into(),
                phase: Phase::Gas,
                density_g_m3: 804,
                aerosol_unit_quanta: 0,
                chezy: 0,
                diffusion_mm2_s: 22,
                heat_capacity_mj_kg_k: 1_865_000,
                energy_j_kg: -3_120_667,
                decay: None,
                optics: vec![],
                tags: vec![],
            },
        ],
        transitions: vec![
            TransitionRow {
                name: "up".into(),
                from: "a".into(),
                to: "c".into(),
                when: When::Above(u32::MAX),
                rate: Some(Rate(123_456)),
                latent_j_kg: Some(i64::MIN),
            },
            TransitionRow {
                name: "down".into(),
                from: "c".into(),
                to: "a".into(),
                when: When::Below(0),
                rate: None,
                latent_j_kg: None,
            },
        ],
        reactions: vec![
            ReactionRow {
                name: "r".into(),
                reactants: vec![("a".into(), u32::MAX), ("b".into(), 1)],
                products: vec![("c".into(), 3)],
                rate: Rate(1 << 23),
                min_temperature_mk: Some(u32::MAX),
                requires_tag: Some("wet".into()),
                energy_j_kg: Some(i64::MAX),
            },
            ReactionRow {
                name: "s".into(),
                reactants: vec![("c".into(), 1)],
                products: vec![("a".into(), 1)],
                rate: Rate(0),
                min_temperature_mk: None,
                requires_tag: None,
                energy_j_kg: None,
            },
        ],
    }
}

#[test]
fn a_write_and_a_read_keep_every_integer() {
    let table = every_field();
    let text = format::write(&table);
    assert_eq!(format::parse(&text), Ok(table.clone()), "{text}");
    // Twice: the written form is stable.
    assert_eq!(format::write(&format::parse(&text).unwrap()), text);

    // The shipped file: rows -> file -> rows.
    let shipped = format::parse(SHIPPED).unwrap();
    assert_eq!(format::parse(&format::write(&shipped)), Ok(shipped));
}

#[test]
fn files_merge_in_path_order_and_that_order_sets_the_ids() {
    // Given out of order: `a/` sorts before `b/`, and `b/x` before `b/y`.
    let files = vec![
        file("b/y.substances.toml", &liquid("third")),
        file(
            "a/z.substances.toml",
            &(liquid("first") + &liquid("second")),
        ),
        file("b/x.substances.toml", &liquid("between")),
    ];
    let table = ProjectTable::load(files);
    assert_eq!(table.problems, []);
    assert_eq!(
        table.files,
        [
            "a/z.substances.toml",
            "b/x.substances.toml",
            "b/y.substances.toml"
        ]
    );
    let compiled = table.compiled.expect("compiles");
    let ids: Vec<(&str, u16)> = compiled
        .substances
        .iter()
        .map(|s| (s.name.as_str(), compiled.id(&s.name).unwrap()))
        .collect();
    assert_eq!(
        ids,
        [("first", 0), ("second", 1), ("between", 2), ("third", 3)]
    );
}

#[test]
fn a_name_in_two_files_is_a_problem_naming_both() {
    let table = ProjectTable::load(vec![
        file("mods/water.substances.toml", &liquid("water")),
        file("base/water.substances.toml", &liquid("water")),
    ]);
    assert_eq!(table.compiled, None);
    assert_eq!(table.problems.len(), 1, "{:?}", table.problems);
    let problem = &table.problems[0];
    assert_eq!(
        problem.files,
        ["base/water.substances.toml", "mods/water.substances.toml"]
    );
    assert_eq!(problem.row, "substance 'water'");
    assert_eq!(problem.reason, "duplicate substance name");
}

#[test]
fn a_name_in_three_files_is_one_problem_naming_all_three() {
    let table = ProjectTable::load(vec![
        file("c/water.substances.toml", &liquid("water")),
        file(
            "a/water.substances.toml",
            &(liquid("oil") + &liquid("water")),
        ),
        file("b/water.substances.toml", &liquid("water")),
    ]);
    assert_eq!(table.problems.len(), 1, "{:#?}", table.problems);
    let problem = &table.problems[0];
    assert_eq!(
        problem.files,
        [
            "a/water.substances.toml",
            "b/water.substances.toml",
            "c/water.substances.toml"
        ]
    );
    assert_eq!(problem.row, "substance 'water'");
}

#[test]
fn a_row_is_found_by_its_position_not_its_name() {
    // A substance and a transition share the name "steam"; only the
    // substance is wrong, so only its file is named.
    let table = ProjectTable::load(vec![
        file(
            "a/steam.substances.toml",
            &(liquid("water")
                + &liquid("steam").replace("density_g_m3 = 1_000_000", "density_g_m3 = 0")),
        ),
        file(
            "b/steam.substances.toml",
            "[[transitions]]
name = \"steam\"
from = \"water\"
to = \"steam\"
when = { above = 373_124 }
",
        ),
    ]);
    let zero: Vec<_> = table
        .problems
        .iter()
        .filter(|p| p.reason == "density is zero")
        .collect();
    assert_eq!(zero.len(), 1, "{:#?}", table.problems);
    assert_eq!(zero[0].files, ["a/steam.substances.toml"]);
    assert_eq!(zero[0].row, "substance 'steam'");
    // An unnamed row is named by its position in the merged list.
    let table = ProjectTable::load(vec![
        file("a.substances.toml", &liquid("water")),
        file("b.substances.toml", &liquid("")),
    ]);
    assert_eq!(table.problems.len(), 1, "{:#?}", table.problems);
    assert_eq!(table.problems[0].files, ["b.substances.toml"]);
    assert_eq!(table.problems[0].row, "substance #2 (unnamed)");
}

#[test]
fn a_cycle_across_files_names_every_row_and_file_on_it() {
    // Water boils above 373.124 K and its vapour condenses below 380 K:
    // between the two, both run and mass cycles with no heat put in.
    let water = liquid("water");
    let vapour = liquid("vapour")
        .replace("phase = \"liquid\"", "phase = \"gas\"")
        .replace("density_g_m3 = 1_000_000", "density_g_m3 = 804")
        .replace(
            "heat_capacity_mj_kg_k = 4_000_000",
            "heat_capacity_mj_kg_k = 1_865_000",
        )
        .replace("energy_j_kg = 0", "energy_j_kg = 3_120_667");
    let table = ProjectTable::load(vec![
        file(
            "a/boil.substances.toml",
            &(water
                + &vapour
                + "[[transitions]]
name = \"boil\"
from = \"water\"
to = \"vapour\"
when = { above = 373_124 }
"),
        ),
        file(
            "b/condense.substances.toml",
            "[[transitions]]
name = \"condense\"
from = \"vapour\"
to = \"water\"
when = { below = 380_000 }
",
        ),
    ]);
    assert_eq!(table.problems.len(), 1, "{:#?}", table.problems);
    let problem = &table.problems[0];
    assert!(problem.reason.contains("cycle"), "{problem:?}");
    assert_eq!(
        problem.files,
        ["a/boil.substances.toml", "b/condense.substances.toml"]
    );
    assert_eq!(problem.row, "transition 'boil', transition 'condense'");
}

#[test]
fn each_compile_error_names_its_file_and_row() {
    let good = file(
        "a/good.substances.toml",
        &(liquid("water") + &liquid("oil")),
    );
    // A transition to a substance no file defines.
    let unknown = file(
        "b/unknown.substances.toml",
        "[[transitions]]\nname = \"evaporate\"\nfrom = \"water\"\nto = \"steam\"\nwhen = { above = 373_124 }\n",
    );
    // A reaction whose mass does not balance.
    let unbalanced = file(
        "c/unbalanced.substances.toml",
        "[[reactions]]\nname = \"mix\"\nreactants = [[\"water\", 2], [\"oil\", 1]]\nproducts = [[\"oil\", 2]]\nrate = 1_048_576\n",
    );
    // A substance of zero density.
    let weightless = file(
        "d/weightless.substances.toml",
        &liquid("ghost").replace("density_g_m3 = 1_000_000", "density_g_m3 = 0"),
    );
    // A transition that gives heat as it runs above its threshold: the heat
    // keeps it running for ever.
    let runaway = file(
        "e/runaway.substances.toml",
        &(liquid("hot brine").replace("energy_j_kg = 0", "energy_j_kg = 500_000")
            + "[[transitions]]\nname = \"settle\"\nfrom = \"hot brine\"\nto = \"water\"\nwhen = { above = 273_150 }\n"),
    );
    // A decay faster than one e-fold a tick.
    let fast = file(
        "f/fast.substances.toml",
        &(liquid("fizz") + "decay = { rate = 4_000_000_000 }\n"),
    );
    let table = ProjectTable::load(vec![runaway, fast, unbalanced, good, weightless, unknown]);
    assert_eq!(table.compiled, None);
    let found = |file: &str, row: &str, reason: &str| {
        assert!(
            table
                .problems
                .iter()
                .any(|p| p.files == [file] && p.row == row && p.reason.contains(reason)),
            "no problem in {file} for {row} ({reason}): {:#?}",
            table.problems
        );
    };
    found(
        "b/unknown.substances.toml",
        "transition 'evaporate'",
        "unknown substance 'steam'",
    );
    found(
        "c/unbalanced.substances.toml",
        "reaction 'mix'",
        "mass does not balance",
    );
    found(
        "d/weightless.substances.toml",
        "substance 'ghost'",
        "density is zero",
    );
    found(
        "e/runaway.substances.toml",
        "transition 'settle'",
        "runs without energy",
    );
    found(
        "f/fast.substances.toml",
        "decay of substance 'fizz'",
        "faster than one e-fold a tick",
    );
    assert_eq!(table.problems.len(), 5, "{:#?}", table.problems);
}

#[test]
fn a_limit_of_the_whole_table_names_no_file() {
    // 129 distinct tags over two files: a table interns at most 128.
    let tags = |range: std::ops::Range<u32>| {
        let list: Vec<String> = range.map(|i| format!("\"t{i}\"")).collect();
        format!("tags = [{}]\n", list.join(", "))
    };
    let table = ProjectTable::load(vec![
        file("a.substances.toml", &(liquid("one") + &tags(0..100))),
        file("b.substances.toml", &(liquid("two") + &tags(100..129))),
    ]);
    assert_eq!(table.problems.len(), 1, "{:#?}", table.problems);
    assert_eq!(table.problems[0].files, Vec::<String>::new());
    assert_eq!(table.problems[0].row, "the whole table");
}

#[test]
fn a_file_that_does_not_read_is_reported_and_nothing_is_compiled() {
    let table = ProjectTable::load(vec![
        file("a.substances.toml", &liquid("water")),
        // `phase` misspelt.
        file(
            "b.substances.toml",
            &liquid("oil").replace("phase", "phaze"),
        ),
        SubstanceFile::new("c.substances.toml", "[[substances]]\nname = \"x\"\n"),
        SubstanceFile::new("d.substances.toml", "version = 1\n[[substances]\n"),
        SubstanceFile {
            path: "e.substances.toml".into(),
            text: Err("access denied".into()),
        },
    ]);
    assert_eq!(table.compiled, None);
    let rows: Vec<(&str, &str)> = table
        .problems
        .iter()
        .map(|p| (p.files[0].as_str(), p.row.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            ("b.substances.toml", "substance 'oil'"),
            ("c.substances.toml", "file"),
            ("d.substances.toml", "file"),
            ("e.substances.toml", "file"),
        ],
        "{:#?}",
        table.problems
    );
    assert!(
        table.problems[0].reason.contains("phaze"),
        "{:?}",
        table.problems[0]
    );
    assert!(
        table.problems[1].reason.contains("version"),
        "{:?}",
        table.problems[1]
    );
    assert!(
        table.problems[2].reason.contains("line 2"),
        "{:?}",
        table.problems[2]
    );
    assert!(
        table.problems[3].reason.contains("access denied"),
        "{:?}",
        table.problems[3]
    );
}

#[test]
fn the_version_seam_migrates_old_files_and_refuses_new_ones() {
    // The build's own steps lead from version 1 to the current one.
    assert_eq!(MIGRATIONS.len() + 1, FORMAT_VERSION as usize);

    // A format version 2 that renamed `density_g_m3` from version 1's
    // `density`: the step runs on a version 1 file before its rows are read.
    fn rename_density(document: &mut toml::Table) -> Result<(), String> {
        let Some(toml::Value::Array(rows)) = document.get_mut("substances") else {
            return Ok(());
        };
        for row in rows {
            let row = row.as_table_mut().ok_or("a substance is not a table")?;
            let density = row
                .remove("density")
                .ok_or("a substance without `density`")?;
            row.insert("density_g_m3".into(), density);
        }
        Ok(())
    }
    let old = liquid("water").replace("density_g_m3", "density");
    let migrated =
        format::parse_with(&format!("version = 1\n{old}"), 2, &[rename_density]).unwrap();
    assert_eq!(migrated.substances[0].density_g_m3, 1_000_000);
    // A version 2 file is read as it is.
    let current = format::parse_with(
        &format!("version = 2\n{}", liquid("water")),
        2,
        &[rename_density],
    )
    .unwrap();
    assert_eq!(current, migrated);
    // A step that refuses names the version it started from.
    assert_eq!(
        format::parse_with(
            &format!("version = 1\n{}", liquid("water")),
            2,
            &[rename_density]
        ),
        Err(FormatError::Migration {
            from: 1,
            message: "a substance without `density`".into()
        })
    );

    // Newer than the build, missing, not an integer, below the first.
    let refused = |text: &str| match format::parse(text) {
        Err(FormatError::Version(message)) => message,
        other => panic!("{text}: {other:?}"),
    };
    assert!(
        refused(&format!("version = {}\n", FORMAT_VERSION + 1)).contains("newer than this build")
    );
    assert!(refused(&liquid("water")).contains("no `version`"));
    assert!(refused("version = \"1\"\n").contains("not an integer"));
    assert!(refused("version = 0\n").contains("does not exist"));
}

#[test]
fn an_unknown_key_or_section_shape_is_refused() {
    assert!(matches!(
        format::parse("version = 1\nsubstance = []\n"),
        Err(FormatError::Key(message)) if message.contains("`substance`")
    ));
    assert!(matches!(
        format::parse("version = 1\nsubstances = 3\n"),
        Err(FormatError::Key(message)) if message.contains("not an array")
    ));
    let error = format::parse(&format!(
        "version = 1\n{}\n[[transitions]]\nname = \"t\"\n",
        liquid("water")
    ))
    .unwrap_err();
    assert!(
        matches!(&error, FormatError::Row { kind: RowKind::Transition, index: 0, name: Some(name), .. } if name == "t"),
        "{error:?}"
    );
    assert_eq!(error.row(), "transition 't'");
}

#[test]
fn substance_files_are_known_by_name() {
    assert!(format::is_substance_file("Content/water.substances.toml"));
    assert!(format::is_substance_file(
        "plugins/Fluids/substances/default.substances.toml"
    ));
    assert!(format::is_substance_file("C:\\p\\Lava.SUBSTANCES.toml"));
    assert!(!format::is_substance_file("Content/.substances.toml"));
    assert!(!format::is_substance_file("Content/substances.toml"));
    assert!(!format::is_substance_file("Content/water.substances.json"));
}
