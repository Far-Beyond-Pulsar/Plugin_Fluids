//! The kernel modules use no float type: every `src/` file is free of the
//! `f32` and `f64` tokens (the library also denies `clippy::float_arithmetic`).

#[test]
fn no_float_tokens_in_the_library() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut checked = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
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
        }
    }
    assert!(checked >= 4);
}
