//! The substance table as a project sees it, with the plugin linked as a game
//! links it: the shipped table served read-only in the plugin's folder, the
//! project's own files beside it in one table, and the setting that leaves the
//! shipped table out so a project's copy can replace it.

use std::path::Path;
use std::sync::Mutex;

use fluids_plugin::fluids_component::{findings, format, live};

/// The tests change the process's activated plugins and mounts: one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

const SHIPPED: &str = "plugins/Fluids/substances/default.substances.toml";

fn activate() {
    pulsar_plugins::activate(&pulsar_plugins::resolve(
        pulsar_plugins::installed(),
        &pulsar_plugins::ProjectPlugins::default(),
    ));
}

/// Writes a file of the project.
fn write(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    engine_fs::virtual_fs::create_dir_all(path.parent().unwrap()).unwrap();
    engine_fs::virtual_fs::write_file(&path, text.as_bytes()).unwrap();
}

const LAVA: &str = "version = 1\n\n[[substances]]\nname = \"lava\"\nphase = \"liquid\"\ndensity_g_m3 = 2_600_000\n\
                    chezy = 10\ndiffusion_mm2_s = 0\nheat_capacity_mj_kg_k = 1_000_000\nenergy_j_kg = 0\n";

#[test]
fn the_shipped_table_is_in_the_plugins_folder_and_read_only() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    activate();
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    engine_fs::virtual_fs::mount_project(root);

    let path = root.join(SHIPPED);
    let text = engine_fs::virtual_fs::read_to_string(&path)
        .expect("the plugin's folder serves the shipped table");
    format::parse(&text)
        .unwrap()
        .compile()
        .expect("the shipped table compiles");
    let refused = engine_fs::virtual_fs::write_file(&path, b"version = 1\n").unwrap_err();
    assert!(engine_fs::virtual_fs::is_read_only(&refused), "{refused}");

    // A project with no files of its own has the shipped table.
    let table = live::load(root, true);
    assert_eq!(table.files, [SHIPPED]);
    assert_eq!(table.problems, []);
    assert_eq!(table.compiled.unwrap().substances.len(), 4);
    engine_fs::virtual_fs::unmount_project(root);
}

#[test]
fn a_projects_file_adds_to_the_shipped_table_in_path_order() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    activate();
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    write(root, "Content/lava.substances.toml", LAVA);
    write(root, "Content/notes.toml", "not = \"a substance file\"\n");

    let table = live::load(root, true);
    assert_eq!(table.problems, []);
    // `Content/` sorts before `plugins/`: lava is substance 0.
    assert_eq!(table.files, ["Content/lava.substances.toml", SHIPPED]);
    let compiled = table.compiled.unwrap();
    assert_eq!(compiled.id("lava"), Some(0));
    assert_eq!(compiled.id("water"), Some(1));
    engine_fs::virtual_fs::unmount_project(root);
}

#[test]
fn a_copy_of_the_shipped_table_replaces_it_only_with_the_setting_off() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    activate();
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    engine_fs::virtual_fs::mount_project(root);
    let shipped = engine_fs::virtual_fs::read_to_string(&root.join(SHIPPED)).unwrap();
    let copy = "Content/substances/ours.substances.toml";
    write(
        root,
        copy,
        &shipped.replace("density_g_m3 = 999_975", "density_g_m3 = 1_000_000"),
    );

    // Both: every shipped name is defined twice, each reported against both
    // files, and nothing is compiled.
    let both = live::load(root, true);
    assert_eq!(both.compiled, None);
    assert_eq!(both.problems.len(), 4, "{:#?}", both.problems);
    for problem in &both.problems {
        assert_eq!(problem.files, [copy, SHIPPED]);
        assert_eq!(problem.reason, "duplicate substance name");
    }
    let found = findings::findings(root, &both.problems);
    assert!(
        found
            .iter()
            .all(|f| f.detail.contains(copy) && f.detail.contains(SHIPPED))
    );

    // Shipped table left out: the copy is the table.
    let replaced = live::load(root, false);
    assert_eq!(replaced.problems, []);
    assert_eq!(replaced.files, [copy]);
    let compiled = replaced.compiled.unwrap();
    assert_eq!(
        compiled.get(compiled.id("water").unwrap()).mass_per_unit,
        1_000_000
    );
    engine_fs::virtual_fs::unmount_project(root);
}
