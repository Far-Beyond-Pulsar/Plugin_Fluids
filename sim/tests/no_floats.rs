//! The kernel modules use no float type: every `.rs` file under `src/`, in
//! every subdirectory, is free of the `f32` and `f64` tokens (the library
//! also denies `clippy::float_arithmetic`).

use std::path::{Path, PathBuf};

/// Every `.rs` file under `src/`, in every subdirectory, with its text.
// The crate has no engine dependency by design, so it reads its own sources
// from the real disk, not through the engine's file system.
#[allow(clippy::disallowed_methods)]
fn library_sources(src: &Path) -> Vec<(PathBuf, String)> {
    let mut sources = Vec::new();
    let mut dirs = vec![src.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                sources.push((path, text));
            }
        }
    }
    sources
}

#[test]
fn no_float_tokens_in_the_library() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let sources = library_sources(&src);
    let tiles = src.join("tiles");
    let mut in_tiles = 0;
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
        in_tiles += usize::from(path.parent() == Some(tiles.as_path()));
    }
    // The scan reached the subdirectories: `tiles/` holds at least its
    // `mod.rs` and the step modules.
    assert!(in_tiles >= 8, "scanned {in_tiles} files in src/tiles");
    println!("no_floats: {} files scanned, {in_tiles} in src/tiles", sources.len());
    assert!(sources.len() >= 4 + in_tiles);
}
