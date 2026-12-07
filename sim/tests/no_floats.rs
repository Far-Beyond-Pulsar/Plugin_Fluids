//! The kernel modules use no float type: every `.rs` file under `src/`, in
//! every subdirectory, is free of the `f32` and `f64` tokens (the library
//! also denies `clippy::float_arithmetic`).

#[test]
fn no_float_tokens_in_the_library() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let (mut checked, mut in_tiles) = (0, 0);
    let mut dirs = vec![src.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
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
                checked += 1;
                in_tiles += usize::from(path.parent() == Some(&src.join("tiles")));
            }
        }
    }
    // The scan reached the subdirectories: `tiles/` holds at least its
    // `mod.rs` and the step modules.
    assert!(in_tiles >= 8, "scanned {in_tiles} files in src/tiles");
    println!("no_floats: {checked} files scanned, {in_tiles} in src/tiles");
    assert!(checked >= 4 + in_tiles);
}
