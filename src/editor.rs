//! What the plugin adds to the editor (the `editor` feature).

use std::sync::Arc;

use fluids_component::session::BLOCKS_SETTING;
use fluids_editor::{FluidFilesProvider, PROVIDER};
use plugin_manager::PluginEditorProvider;
use ui_level_editor::extend::{WorldSettingField, WorldSettingKind};

pub(crate) fn build(p: &mut pulsar_plugins::PluginBuilder) {
    // The icon beside this plugin (Extensions window).
    p.add(pulsar_plugins::PluginIcon {
        origin: p.origin(),
        format: pulsar_plugins::IconFormat::Png,
        bytes: include_bytes!("../icon.png"),
    });
    // `.fluid` files.
    p.add(PluginEditorProvider {
        origin: p.origin(),
        id: PROVIDER,
        create: || Arc::new(FluidFilesProvider),
    });
    p.add(WorldSettingField {
        origin: p.origin(),
        id: "fluids.as_blocks",
        section: "Fluids",
        section_title: || rust_i18n::t!("Fluids.World.Section").into_owned(),
        label: || rust_i18n::t!("Fluids.World.AsBlocks").into_owned(),
        order: 0,
        key: BLOCKS_SETTING,
        kind: WorldSettingKind::Toggle { default: false },
    });
}
