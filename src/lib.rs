//! Fluids (`pulsar.fluids`): the plugin's root crate, the one place it
//! registers what it contributes, through its `build`.
//!
//! What it registers today (phase f1, step 1):
//!
//! | Registration | What |
//! |---|---|
//! | `engine_fs::FileProvider` | The plugin's folder, `plugins/Fluids/`, read-only: the shipped substance table, `substances/default.substances.toml` |
//! | `engine_fs::AssetChangeKind` | A `*.substances.toml` file changed on disk is an update of the custom asset kind `fluids.substances` |
//! | `pulsar_settings::plugin::PluginSettings` | The project setting that includes or leaves out the shipped table |
//! | `pulsar_findings::FindingSource` (editor) | The project's substance table, loaded and compiled when it is stale; every error a finding naming its file and row |
//! | `pulsar_plugins::PluginIcon` (editor) | The plugin's icon in the Extensions window |
//!
//! The format, the union of files and the findings are `fluids_component`'s;
//! the rows and their compiler are `fluids_sim`'s.

// The descriptor and the build: linking the root installs the plugin.
pulsar_plugins::installed!("pulsar-plugin.toml", build);

/// Everything the plugin registers (runtime always, editor with `editor`).
pub fn build(p: &mut pulsar_plugins::PluginBuilder) {
    runtime::build(p);
    #[cfg(feature = "editor")]
    editor::build(p);
}

// Hosts and tests reach the plugin's crates through its root.
pub use fluids_component;

#[cfg(feature = "editor")]
pub mod editor;
pub mod runtime;

// The plugin as a library of its own, loaded by the editor from `plugins/editor`
// (`cargo build -p <this package> --release --features dll`).
#[cfg(feature = "dll")]
plugin_editor_api::export_library_plugin!();
