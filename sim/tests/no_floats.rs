//! The kernel modules use no float type: every `src/` file is free of the
//! `f32` and `f64` tokens (the library also denies `clippy::float_arithmetic`).

use std::path::{Path, PathBuf};

/// Every `.rs` file directly under `src/`, with its text.
// The crate has no engine dependency by design, so it reads its own sources
// from the real disk, not through the engine's file system.
#[allow(clippy::disallowed_methods)]
fn library_sources() -> Vec<(PathBuf, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).unwrap();
            sources.push((path, text));
        }
    }
    sources
}

#[test]
fn no_float_tokens_in_the_library() {
    let sources = library_sources();
    for (path, text) in &sources {
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap();
            for token in code.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_')) {
                assert!(
                    token != "f32" && token != "f64",
                    "{}:{}: float type in the library",
                    path.display(),
                    n + 1
                );
            }
        }
    }
    assert!(sources.len() >= 4);
}
