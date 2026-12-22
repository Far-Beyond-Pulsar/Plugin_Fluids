//! Fluids (`pulsar.fluids`): the plugin's root crate, the one place the
//! plugin registers everything it contributes.
//!
//! `fluids_sim` is the fluid world, which knows no engine. `fluids_component`
//! holds the components and the session that runs that world beside the game.
//! Neither registers anything; this crate does, through [`build`].

// The plugin's descriptor (`pulsar-plugin.toml`): linking this crate
// installs the plugin; a project enables it or not (`pulsar_plugins`).
pulsar_plugins::installed!("pulsar-plugin.toml", build);

/// Everything the plugin registers.
pub fn build(p: &mut pulsar_plugins::PluginBuilder) {
    // The icon the editor shows beside this plugin (Extensions window).
    #[cfg(feature = "editor")]
    p.add(pulsar_plugins::PluginIcon {
        origin: p.origin(),
        format: pulsar_plugins::IconFormat::Png,
        bytes: include_bytes!("../icon.png"),
    });
    runtime::build(p);
}

pub use fluids_component;

pub mod runtime;

#[cfg(test)]
mod golden_metadata;

// The plugin as a library of its own, loaded by the editor from `plugins/editor`
// (`cargo build -p <this package> --release --features dll`).
#[cfg(feature = "dll")]
plugin_editor_api::export_library_plugin!();
