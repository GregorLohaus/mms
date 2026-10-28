fn main() {
    println!("cargo:rerun-if-changed=src/ofx/varargs.c");
    cc::Build::new().file("src/ofx/varargs.c").warnings(true).compile("ofx_varargs");
    built_in_themes();
    built_in_presets();
}

/// Every theme in `themes/` becomes a built-in one: `$OUT_DIR/themes.rs` lists their texts.
fn built_in_themes() {
    println!("cargo:rerun-if-changed=themes");
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("themes");
    let mut files: Vec<_> = std::fs::read_dir(&dir).expect("themes folder").flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "toml")).collect();
    files.sort();
    let list: String = files.iter().map(|p| format!("include_str!({:?}),\n", p.display().to_string())).collect();
    let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("themes.rs");
    std::fs::write(out, format!("&[\n{list}]")).expect("write the theme list");
}

/// Every preset under `presets/` becomes a built-in one: `$OUT_DIR/presets.rs` lists their texts,
/// and `$OUT_DIR/preset_samples.rs` the samples beside them, each by where it is under `presets/`.
fn built_in_presets() {
    println!("cargo:rerun-if-changed=presets");
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for path in std::fs::read_dir(dir).expect("presets folder").flatten().map(|e| e.path()) {
            // Hidden files (a Finder's .DS_Store) aren't samples.
            if path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
                continue;
            }
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("presets");
    let mut files = Vec::new();
    walk(&root, &mut files);
    files.sort();
    let key = |p: &std::path::Path| p.strip_prefix(&root).expect("under presets").components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
    let (texts, samples): (Vec<_>, Vec<_>) = files.iter().partition(|p| p.extension().is_some_and(|e| e == "toml"));
    let texts: String = texts.iter().map(|p| format!("({:?}, include_str!({:?})),\n", key(p), p.display().to_string())).collect();
    let samples: String = samples.iter().map(|p| format!("({:?}, include_bytes!({:?}).as_slice()),\n", key(p), p.display().to_string())).collect();
    let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).to_path_buf();
    std::fs::write(out.join("presets.rs"), format!("&[\n{texts}]")).expect("write the preset list");
    std::fs::write(out.join("preset_samples.rs"), format!("&[\n{samples}]")).expect("write the preset sample list");
}
