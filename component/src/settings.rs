//! The plugin's project setting: whether the substance table it ships is part
//! of the project's table.
//!
//! The shipped file is read-only in the plugin's folder, like every file a
//! plugin provides. A project adds substances with files of its own; it
//! replaces the shipped table by copying the file into the project, editing
//! the copy and turning this setting off, so the copy's names do not collide
//! with the shipped rows.

use pulsar_config::{FieldType, NamespaceSchema, SchemaEntry};

/// The key of the switch.
pub const INCLUDE_SHIPPED: &str = "include_shipped_substances";

/// The plugin's settings group (Project Settings > Plugins > Fluids).
pub fn schema() -> NamespaceSchema {
    NamespaceSchema::new("Fluids", "The substance table the fluid simulation reads").setting(
        INCLUDE_SHIPPED,
        SchemaEntry::new(
            "Include the substances the plugin ships (plugins/Fluids/substances/default.substances.toml: water, ice, water vapour, dry air, smoke) in the project's table. To replace them, copy that file into the project, edit the copy and turn this off.",
            true,
        )
        .label("Include the shipped substances")
        .page("Substances")
        .field_type(FieldType::Checkbox),
    )
}

/// Whether the shipped table is included: the project's setting, read through
/// the group `origin` (the plugin's root) registered; its default, on, while
/// the group is not registered.
pub fn include_shipped(origin: &'static str) -> bool {
    pulsar_settings::plugin::handle(origin, "")
        .and_then(|handle| handle.get_bool(INCLUDE_SHIPPED))
        .unwrap_or(true)
}
