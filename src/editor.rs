//! What the plugin adds to the editor (the `editor` feature).

use std::sync::Arc;

use fluids_component::rules;
use fluids_editor::mode::FluidMode;
use fluids_editor::{FluidFilesProvider, PROVIDER, labels, level_editor};
use plugin_editor_api::world_settings::SettingValue::{Bool, Number};
use plugin_editor_api::world_settings::{SettingPreset, SettingValue, WorldSettingField, WorldSettingKind};
use plugin_manager::PluginEditorProvider;
use ui_level_editor::commands::CommandResult;
use ui_level_editor::extend::{CreateEntry, ToolModeRegistration};
use ui_level_editor::state::LevelEditorState;

/// `Fluids.World.<key>` in the current language.
macro_rules! text {
    ($key:literal) => {
        || rust_i18n::t!(concat!("Fluids.World.", $key)).into_owned()
    };
}

/// Every rule, in the order of World Settings.
type All = [(&'static str, SettingValue); 9];

/// Fluid is finite and flows: it is dug free, carried off and poured out.
const SURVIVAL: All = [
    (rules::BLOCKS, Bool(false)),
    (rules::FLOW, Bool(true)),
    (rules::ENDLESS, Bool(false)),
    (rules::CELL, Number(0.5)),
    (rules::STEPS, Number(30.0)),
    (rules::DRY, Number(0.0)),
    (rules::SOAK, Number(12.0)),
    (rules::RAIN, Number(1.0)),
    (rules::SAVED, Bool(true)),
];
/// The same, a metre at a time, and none of it goes away.
const BLOCKY: All = [
    (rules::BLOCKS, Bool(true)),
    (rules::FLOW, Bool(true)),
    (rules::ENDLESS, Bool(false)),
    (rules::CELL, Number(1.0)),
    (rules::STEPS, Number(20.0)),
    (rules::DRY, Number(0.0)),
    (rules::SOAK, Number(0.0)),
    (rules::RAIN, Number(1.0)),
    (rules::SAVED, Bool(true)),
];
/// As fine as it gets, and a puddle dries as one in the sun does: 5 mm a day.
const REALISTIC: All = [
    (rules::BLOCKS, Bool(false)),
    (rules::FLOW, Bool(true)),
    (rules::ENDLESS, Bool(false)),
    (rules::CELL, Number(0.25)),
    (rules::STEPS, Number(60.0)),
    (rules::DRY, Number(0.2)),
    (rules::SOAK, Number(12.0)),
    (rules::RAIN, Number(1.0)),
    (rules::SAVED, Bool(true)),
];
/// To look at and swim in. Nothing is simulated.
const SCENERY: All = [
    (rules::BLOCKS, Bool(false)),
    (rules::FLOW, Bool(false)),
    (rules::ENDLESS, Bool(true)),
    (rules::CELL, Number(0.5)),
    (rules::STEPS, Number(30.0)),
    (rules::DRY, Number(0.0)),
    (rules::SOAK, Number(12.0)),
    (rules::RAIN, Number(1.0)),
    (rules::SAVED, Bool(false)),
];

const PRESETS: &[SettingPreset] = &[
    SettingPreset {
        label: text!("Survival"),
        sets: &SURVIVAL,
    },
    SettingPreset {
        label: text!("Blocky"),
        sets: &BLOCKY,
    },
    SettingPreset {
        label: text!("Realistic"),
        sets: &REALISTIC,
    },
    SettingPreset {
        label: text!("Scenery"),
        sets: &SCENERY,
    },
];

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
    // Reading and writing them with the asset tools.
    p.add(fluids_editor::assistant::format(p.origin()));

    // Outlines, drag handles and the preview of where a liquid comes to rest.
    p.add(ToolModeRegistration {
        origin: p.origin(),
        id: "fluids.edit",
        order: 51,
        make: || Box::<FluidMode>::default(),
    });
    // The Create menu, among the environment's entries.
    type Create = fn(&mut LevelEditorState) -> CommandResult;
    let entries: [(&str, fn() -> String, Create); 4] = [
        ("fluid_pond", labels::pond, level_editor::create_pond),
        ("fluid_spring", labels::spring, level_editor::create_spring),
        ("fluid_drain", labels::drain, level_editor::create_drain),
        ("fluid_fire", labels::fire, level_editor::create_fire),
    ];
    for (order, (id, label, create)) in (360..).zip(entries) {
        p.add(CreateEntry {
            origin: p.origin(),
            id,
            menu_label: Some(label),
            environment_label: None,
            quick_add: None,
            offered: None,
            order,
            create,
        });
    }

    let on_or_off = |default| WorldSettingKind::Toggle { default };
    let number = |default, unit| WorldSettingKind::Number {
        default,
        unit,
        min: Some(0.0),
    };
    let cells = WorldSettingKind::Choice {
        default: 0.5,
        options: &[
            (|| "0.25 m".to_owned(), 0.25),
            (|| "0.5 m".to_owned(), 0.5),
            (|| "1 m".to_owned(), 1.0),
            (|| "2 m".to_owned(), 2.0),
        ],
    };
    let presets = WorldSettingKind::Presets { options: PRESETS };
    let fields: [(&str, fn() -> String, &str, WorldSettingKind); 10] = [
        ("fluids.presets", text!("Presets"), "", presets),
        ("fluids.as_blocks", text!("AsBlocks"), rules::BLOCKS, on_or_off(false)),
        ("fluids.flow", text!("Flow"), rules::FLOW, on_or_off(true)),
        ("fluids.endless", text!("Endless"), rules::ENDLESS, on_or_off(false)),
        ("fluids.cell", text!("Cell"), rules::CELL, cells),
        ("fluids.steps", text!("Steps"), rules::STEPS, number(30.0, "/s")),
        ("fluids.dry", text!("Dry"), rules::DRY, number(0.0, "mm/h")),
        ("fluids.soak", text!("Soak"), rules::SOAK, number(12.0, "mm/min")),
        ("fluids.rain", text!("Rain"), rules::RAIN, number(1.0, "x")),
        ("fluids.saved", text!("Saved"), rules::SAVED, on_or_off(true)),
    ];
    for (order, (id, label, key, kind)) in fields.into_iter().enumerate() {
        p.add(WorldSettingField {
            origin: p.origin(),
            id,
            section: "Fluids",
            section_title: text!("Section"),
            label,
            order: order as i32,
            key,
            kind,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluids_component::rules::Rules;
    use pulsar_component_lifecycle::SessionScope;

    fn rules(settings: impl IntoIterator<Item = (&'static str, SettingValue)>) -> Rules {
        let json = |value| match value {
            Bool(value) => serde_json::json!(value),
            Number(value) => serde_json::json!(value),
        };
        let mut scope = SessionScope::default();
        scope.set_settings(
            settings
                .into_iter()
                .map(|(key, value)| (key.to_owned(), json(value)))
                .collect(),
        );
        Rules::of(&scope, &mut Vec::new())
    }

    #[test]
    fn world_settings_shows_what_a_level_goes_by() {
        let fields: Vec<_> = pulsar_plugins::registered::<WorldSettingField>()
            .filter(|field| field.section == "Fluids")
            .collect();
        let default = |field: &&WorldSettingField| Some((field.key, field.default_value()?));
        let defaults: Vec<_> = fields.iter().filter_map(|field| default(field)).collect();
        assert_eq!(rules(defaults.iter().copied()), Rules::default());
        // Every preset sets every rule, and the first is what a level has.
        for preset in PRESETS {
            let keys = |list: &[(&'static str, SettingValue)]| list.iter().map(|(key, _)| *key).collect::<Vec<_>>();
            assert_eq!(keys(preset.sets), keys(&defaults), "{}", (preset.label)());
        }
        assert_eq!(SURVIVAL.as_slice(), defaults);
        assert!(!rules(SCENERY).world.flows);
        assert_eq!(rules(BLOCKY).style, fluids_sim::Style::Blocks);
        assert_eq!(rules(REALISTIC).world.steps_per_second, 60);
    }
}
