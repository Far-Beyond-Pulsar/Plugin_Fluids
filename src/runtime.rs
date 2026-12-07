//! What a game links: the plugin's folder, the substance files' asset
//! updates and the plugin's setting.

use std::sync::Arc;

use engine_fs::{FolderSource, InGame, MemoryFolder, PluginFolder};

/// The files of the plugin's folder (`plugins/Fluids/`), embedded from
/// `assets/`; each path is where it sits in the folder.
pub const FILES: &[engine_fs::EmbeddedFile] = engine_fs::embedded_files!("assets":
    "substances/default.substances.toml",
);

fn open(folder: PluginFolder) -> Arc<dyn FolderSource> {
    Arc::new(MemoryFolder::with_files(folder, FILES))
}

pub(crate) fn build(p: &mut pulsar_plugins::PluginBuilder) {
    // ── Files ───────────────────────────────────────────────────────────────

    // The shipped substance table, read-only. A game serves the packager's
    // snapshot of the folder.
    p.add(engine_fs::FileProvider {
        origin: p.origin(),
        open,
        in_game: InGame::Snapshot,
    });

    // A substance file changed on disk is an update of the table's files
    // (`fluids_component::live` reloads on it).
    p.add(engine_fs::AssetChangeKind {
        origin: p.origin(),
        id: "fluids.substance_files",
        kind_of: fluids_component::live::substance_change,
    });

    // ── Settings ────────────────────────────────────────────────────────────

    // Whether the shipped table is part of the project's table.
    p.add(pulsar_settings::plugin::PluginSettings {
        origin: p.origin(),
        id: "",
        schema: fluids_component::settings::schema,
    });
}

#[cfg(test)]
mod tests {
    /// Every registration of the plugin names this root, so it resolves to
    /// the plugin's id.
    #[test]
    fn every_registration_resolves_to_the_plugin() {
        let ours: Vec<_> = pulsar_plugins::contributions()
            .into_iter()
            .filter(|summary| summary.origin == pulsar_plugins::origin!())
            .collect();
        for category in ["fs.file_providers", "fs.asset_changes", "plugin.settings"] {
            assert!(
                ours.iter().any(|summary| summary.category == category),
                "{category}: {ours:?}"
            );
        }
        #[cfg(feature = "editor")]
        assert!(
            ours.iter()
                .any(|summary| summary.category == "findings.source"),
            "{ours:?}"
        );
        for summary in &ours {
            assert_eq!(
                pulsar_plugins::plugin_of(summary.origin).map(|plugin| plugin.id.as_str()),
                Some(fluids_component::live::PLUGIN_ID),
                "{summary:?}"
            );
        }
    }

    #[test]
    fn substance_files_are_updates_and_others_are_not() {
        use std::path::Path;
        let kind = |path: &str| fluids_component::live::substance_change(Path::new(path));
        assert!(kind("Content/water.substances.toml").is_some());
        assert!(kind("Content/Lava.Substances.TOML").is_some());
        assert_eq!(kind("Content/notes.toml"), None);
        assert_eq!(kind("Content/.substances.toml"), None);
        assert_eq!(kind("Pulsar.toml"), None);
    }
}
