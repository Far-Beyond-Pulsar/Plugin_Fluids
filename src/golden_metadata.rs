//! The fluid components' properties as scripts see them, against a checked-in file: a
//! renamed parameter or a lost category fails here and not in a user's
//! Blueprint. It is a unit test because an integration test links only the
//! registrations it happens to touch.
//!
//! After a change on purpose: `PULSAR_UPDATE_SNAPSHOT=1 cargo test -p
//! fluids_plugin golden`, and review the file's diff.

#![cfg_attr(test, expect(clippy::disallowed_methods))]

use std::collections::BTreeSet;

use pulsar_world_registry::{WorldComponentRegistration, find_overloaded_methods, metadata_snapshot_json};

const SNAPSHOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/expected_registry_snapshot.json");

/// The checked-in file is this crate's, not the project's.
#[test]
fn scripts_see_what_they_did() {
    let own: BTreeSet<&str> = pulsar_plugins::built::<WorldComponentRegistration>()
        .into_iter()
        .filter(|registration| registration.origin == env!("CARGO_PKG_NAME"))
        .map(|registration| registration.class_name)
        .collect();
    assert_eq!(own.len(), 6, "{own:?}");
    let mut now = metadata_snapshot_json();
    now["classes"]
        .as_array_mut()
        .expect("the snapshot lists classes")
        .retain(|class| class["name"].as_str().is_some_and(|name| own.contains(name)));
    if std::env::var_os("PULSAR_UPDATE_SNAPSHOT").is_some() {
        let text = serde_json::to_string_pretty(&now).expect("it is JSON") + "\n";
        std::fs::write(SNAPSHOT, text).expect("the file is written");
    }
    let expected = std::fs::read_to_string(SNAPSHOT).expect("the file is checked in");
    let expected: serde_json::Value = serde_json::from_str(&expected).expect("it is JSON");
    assert_eq!(now, expected);
}

#[test]
fn no_method_hides_another() {
    assert_eq!(find_overloaded_methods(), Vec::new());
}
