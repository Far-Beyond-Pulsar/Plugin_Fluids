//! The open project's substance table as the editor checks it: loaded when a
//! project opens, loaded again when a substance file changes on disk, when
//! the plugin set changes (another plugin's folder may hold substance files)
//! or when the shipped-table setting changes; its problems are the plugin's
//! findings.
//!
//! [`collect`] is the plugin's `FindingSource`: the editor calls it on a
//! worker about once a second while the plugin is enabled. It reloads only
//! when something above changed, which a project-wide file listing finds
//! once, and otherwise returns the findings it holds. A changed file is
//! known from the asset update the project watcher publishes for it (the
//! root's `AssetChangeKind` names substance files [`SUBSTANCE_FILES_KIND`]).
//!
//! Not covered: a substance file deleted outside the editor publishes no
//! asset update, so its rows stay in the checked table until the next change
//! or project open (the watcher reports removals to the file index only).

use std::path::{Path, PathBuf};
use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};

use engine_fs::virtual_fs;
use parking_lot::Mutex;
use pulsar_findings::Finding;
use ui_types_common::AssetKind;

use crate::findings;
use crate::format::is_substance_file;
use crate::project::{Problem, ProjectTable, SubstanceFile};
use crate::settings;

/// The plugin's id: its folder under `plugins/` is where the shipped table is.
pub const PLUGIN_ID: &str = "pulsar.fluids";

/// The shipped table's path inside the plugin's folder.
pub const SHIPPED_TABLE: &str = "substances/default.substances.toml";

/// The custom asset kind a changed substance file's update carries.
pub const SUBSTANCE_FILES_KIND: &str = "fluids.substances";

/// The asset kind of a changed file, when it is a substance file.
pub fn substance_change(path: &Path) -> Option<AssetKind> {
    is_substance_file(&path.to_string_lossy())
        .then(|| AssetKind::Custom(SUBSTANCE_FILES_KIND.into()))
}

/// What the held findings were made from.
#[derive(Clone, PartialEq, Eq)]
struct Made {
    root: PathBuf,
    plugins: u64,
    include_shipped: bool,
}

#[derive(Default)]
struct Checked {
    made: Option<Made>,
    findings: Vec<Finding>,
}

static CHECKED: Mutex<Checked> = Mutex::new(Checked {
    made: None,
    findings: Vec::new(),
});

/// Set by an asset update of a substance file; taken by the next [`collect`].
static CHANGED: AtomicBool = AtomicBool::new(false);

static SUBSCRIBED: Once = Once::new();

/// The findings of the open project's substance table, loading it first when
/// it is stale. `origin` is the plugin's root (its settings group).
pub fn collect(origin: &'static str) -> Vec<Finding> {
    SUBSCRIBED.call_once(|| {
        // Held for the life of the process: the plugin's library is never
        // unloaded, and while the plugin is disabled the flag is only set.
        std::mem::forget(pulsar_events::subscribe_asset_updates(
            Some(AssetKind::Custom(SUBSTANCE_FILES_KIND.into())),
            |_| CHANGED.store(true, Ordering::Release),
        ));
    });
    let Some(root) = engine_state::get_project_path().map(PathBuf::from) else {
        *CHECKED.lock() = Checked::default();
        return Vec::new();
    };
    let made = Made {
        root,
        plugins: pulsar_plugins::generation(),
        include_shipped: settings::include_shipped(origin),
    };
    let changed = CHANGED.swap(false, Ordering::AcqRel);
    let mut checked = CHECKED.lock();
    if changed || checked.made.as_ref() != Some(&made) {
        let table = load(&made.root, made.include_shipped);
        checked.findings = findings::findings(&made.root, &table.problems);
        checked.made = Some(made);
    }
    checked.findings.clone()
}

/// Every substance file of the project at `root` (its own and the enabled
/// plugins' folders; the shipped table only when `include_shipped`), read and
/// compiled.
pub fn load(root: &Path, include_shipped: bool) -> ProjectTable {
    virtual_fs::mount_project(root);
    let entries = match virtual_fs::manifest(root) {
        Ok(entries) => entries,
        Err(error) => {
            let mut table = ProjectTable::load(Vec::new());
            table.compiled = None;
            table.problems.push(Problem {
                files: Vec::new(),
                row: "the whole table".to_owned(),
                reason: format!("the project's files could not be listed: {error:#}"),
            });
            return table;
        }
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry.path.replace('\\', "/");
        if entry.is_dir || !is_substance_file(&path) || (!include_shipped && is_shipped(&path)) {
            continue;
        }
        let text =
            virtual_fs::read_to_string(&root.join(&path)).map_err(|error| format!("{error:#}"));
        files.push(SubstanceFile { path, text });
    }
    ProjectTable::load(files)
}

/// Whether a project-relative path is the shipped table in this plugin's
/// folder (by the folder's name or the plugin's id).
fn is_shipped(path: &str) -> bool {
    let Some(rest) = path
        .strip_prefix(virtual_fs::PLUGINS_FOLDER)
        .and_then(|rest| rest.strip_prefix('/'))
    else {
        return false;
    };
    let Some((segment, inner)) = rest.split_once('/') else {
        return false;
    };
    inner == SHIPPED_TABLE && virtual_fs::mount_owner_id(segment).as_deref() == Some(PLUGIN_ID)
}
