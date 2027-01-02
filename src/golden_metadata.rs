//! The fluid components' properties as scripts see them, against a checked-in file: a
//! renamed parameter or a lost category fails here and not in a user's
//! Blueprint. It is a unit test because an integration test links only the
//! registrations it happens to touch.
//!
//! After a change on purpose: `cargo insta review` (or `INSTA_UPDATE=always
//! cargo test -p fluids_plugin golden`), and review the file's diff.

use std::collections::BTreeSet;

use pulsar_world_registry::{WorldComponentRegistration, find_overloaded_methods, metadata_snapshot_json};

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
    // Maps are sorted: whether `serde_json` keeps their order depends on the build.
    insta::with_settings!({
        snapshot_path => "../tests/snapshots",
        prepend_module_to_snapshot => false,
        sort_maps => true,
    }, {
        insta::assert_json_snapshot!("registry_snapshot", now);
    });
}

#[test]
fn no_method_hides_another() {
    assert_eq!(find_overloaded_methods(), Vec::new());
}
