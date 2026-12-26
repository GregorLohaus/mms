//! Builds Luau (`source`, 0.751 as released, without its command line, tests and native code) and the
//! few functions of it mms calls (`src/shim.cpp`).

use std::path::Path;

/// The parts of it, each with its headers.
const PARTS: [&str; 7] = ["Common", "Ast", "Bytecode", "Compiler", "Config", "VM", "Analysis"];

fn main() {
    let mut build = cc::Build::new();
    build.cpp(true).std("c++17").warnings(false).opt_level(2).file("src/shim.cpp");
    for part in PARTS {
        let part = Path::new("source").join(part);
        build.include(part.join("include"));
        for entry in std::fs::read_dir(part.join("src")).into_iter().flatten().flatten() {
            if entry.path().extension().is_some_and(|e| e == "cpp") {
                build.file(entry.path());
            }
        }
    }
    build.compile("luau");
    println!("cargo::rerun-if-changed=source");
    println!("cargo::rerun-if-changed=src/shim.cpp");
}
