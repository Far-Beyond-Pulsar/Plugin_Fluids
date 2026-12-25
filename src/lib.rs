//! Fluids (`pulsar.fluids`): the plugin's root crate, the one place the
//! plugin registers everything it contributes.
//!
//! `fluids_sim` is the fluid world, which knows no engine. `fluids_component`
//! holds the components and the session that runs that world beside the game.
//! Neither registers anything; this crate does, through [`build`].

// The plugin's descriptor (`pulsar-plugin.toml`): linking this crate
// installs the plugin; a project enables it or not (`pulsar_plugins`).
pulsar_plugins::installed!("pulsar-plugin.toml", build);

// The editor's text (`locales/`).
#[cfg(feature = "editor")]
rust_i18n::i18n!("locales", fallback = "en");

/// Everything the plugin registers.
pub fn build(p: &mut pulsar_plugins::PluginBuilder) {
    // The property categories, translated where shown (`locales/`).
    #[cfg(feature = "editor")]
    pulsar_plugins::translations!(p);
    runtime::build(p);
    #[cfg(feature = "editor")]
    editor::build(p);
}

pub use fluids_component;

#[cfg(feature = "editor")]
mod editor;
pub mod runtime;

#[cfg(test)]
mod golden_metadata;

// The plugin as a library of its own, loaded by the editor from `plugins/editor`
// (`cargo build -p <this package> --release --features dll`).
#[cfg(feature = "dll")]
plugin_editor_api::export_library_plugin!();
