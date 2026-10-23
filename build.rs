fn main() {
    println!("cargo:rerun-if-changed=src/ofx/varargs.c");
    cc::Build::new().file("src/ofx/varargs.c").warnings(true).compile("ofx_varargs");
    built_in_themes();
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
