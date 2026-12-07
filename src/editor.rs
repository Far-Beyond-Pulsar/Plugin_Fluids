//! What the editor adds (the `editor` feature): the substance table's
//! findings and the plugin's icon.
//!
//! A substance file is TOML, so it opens in the code editor's TOML editor
//! (by its extension) with no registration here.

/// The open project's substance table, checked (`fluids_component::live`).
fn substance_findings() -> Vec<pulsar_findings::Finding> {
    fluids_component::live::collect(pulsar_plugins::origin!())
}

pub(crate) fn build(p: &mut pulsar_plugins::PluginBuilder) {
    // The icon the editor shows beside this plugin (Extensions window).
    p.add(pulsar_plugins::PluginIcon {
        origin: p.origin(),
        format: pulsar_plugins::IconFormat::Png,
        bytes: include_bytes!("../icon.png"),
    });

    // Every error of the project's substance table, as a finding naming its
    // file and row; the editor runs it on a worker about once a second.
    p.add(pulsar_findings::FindingSource {
        origin: p.origin(),
        id: "substances",
        label: "Fluids",
        collect: substance_findings,
    });
}
