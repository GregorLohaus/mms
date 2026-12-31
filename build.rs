fn main() {
    println!("cargo:rerun-if-changed=src/ofx/varargs.c");
    cc::Build::new().file("src/ofx/varargs.c").warnings(true).compile("ofx_varargs");
    built_in_themes();
    built_in_presets();
    editors_inside();
    newer_frameworks();
    #[cfg(windows)]
    icon();
}

/// `cfg(editors_inside)`: plugins' editors are in windows of mms's own there (src/ui/plugin_window.rs).
fn editors_inside() {
    println!("cargo:rustc-check-cfg=cfg(editors_inside)");
    if matches!(std::env::var("CARGO_CFG_TARGET_OS").as_deref(), Ok("windows" | "macos" | "linux")) {
        println!("cargo:rustc-cfg=editors_inside");
    }
}

/// What only a newer macOS has is looked for as mms starts, and may be missing: mms asks for its classes before
/// it uses any of it. Otherwise an older one wouldn't start mms at all.
fn newer_frameworks() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // CoreAudio for its process taps, from 14.2; ScreenCaptureKit is from 12.3.
        for framework in ["CoreAudio", "ScreenCaptureKit"] {
            println!("cargo:rustc-link-arg=-Wl,-weak_framework,{framework}");
        }
    }
}

/// Gives mms.exe its icon, and what its properties say of it.
#[cfg(windows)]
fn icon() {
    println!("cargo:rerun-if-changed=assets/mms.ico");
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("assets/mms.ico").set("ProductName", "mms").set("FileDescription", "mms");
    resource.compile().expect("the icon goes into mms.exe");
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

/// Every preset under `presets/` becomes a built-in one: `$OUT_DIR/presets.rs` lists their files,
/// each by where it is under `presets/`.
fn built_in_presets() {
    println!("cargo:rerun-if-changed=presets");
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for path in std::fs::read_dir(dir).expect("presets folder").flatten().map(|e| e.path()) {
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "mmsd") {
                out.push(path);
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("presets");
    let mut files = Vec::new();
    walk(&root, &mut files);
    files.sort();
    let key = |p: &std::path::Path| p.strip_prefix(&root).expect("under presets").components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
    let list: String = files.iter().map(|p| format!("({:?}, include_bytes!({:?}).as_slice()),\n", key(p), p.display().to_string())).collect();
    let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("presets.rs");
    std::fs::write(out, format!("&[\n{list}]")).expect("write the preset list");
}
