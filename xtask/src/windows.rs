//! mms on Windows, with ASIO. `cargo xtask asio run` (or test, check, …) runs cargo with it, and
//! `cargo xtask exe` builds target/exe/mms.exe, which needs nothing installed beside it but ffmpeg.
//!
//! cpal's ASIO is made from Steinberg's SDK and takes libclang to be bound to. Both are fetched, once, into
//! target/asio. Needs Visual Studio's C++ tools, as Rust does here.
//!
//! The SDK comes under the GPL 3 or a licence that Steinberg signs: whoever hands out an mms.exe with it in
//! needs one of the two.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::ffmpeg::{Source, fetch};
use crate::run::{Result, cargo, copy, fresh_dir, make_dir, run, write};

const SDK: Source = Source {
    name: "ASIO-SDK_2.3.5_2026-12-10",
    ending: ".zip",
    from: "https://download.steinberg.net/sdk_downloads",
    sha256: "ef5c3d2d6ce0ee83adfd90dad9fc1c77a7e0e82e46218312ff610919503d8da6",
};
/// libclang alone, as Python has it: all of LLVM is thirty times as large.
const LIBCLANG: Source = Source {
    name: "libclang-18.1.1-py2.py3-none-win_amd64",
    ending: ".whl",
    from: "https://files.pythonhosted.org/packages/0b/2d/3f480b1e1d31eb3d6de5e3ef641954e5c67430d5ac93b7fa7e07589576c7",
    sha256: "4dd2d3b82fab35e2bf9ca717d7b63ac990a3519c7e312f19fa8e86dcc712f7fb",
};

const TARGET: &str = "x86_64-pc-windows-msvc";

/// Runs cargo with `args`, and with ASIO in mms.
pub fn asio(args: &[&str]) -> Result<()> {
    let [command, rest @ ..] = args else { return Err("Say what cargo is to do: cargo xtask asio run".into()) };
    run(with_asio()?.arg(command).args(["--package", "mms", "--features", "asio"]).args(rest))
}

pub fn exe() -> Result<()> {
    // With the C runtime in it, so that it starts where Visual C++'s isn't installed; and for processors
    // with AVX2 (Intel's since 2013, AMD's since 2015), on which the sound takes a third less work.
    let flags = format!("target.{TARGET}.rustflags=[\"-Ctarget-feature=+crt-static\", \"-Ctarget-cpu=x86-64-v3\"]");
    run(with_asio()?.args(["build", "--release", "--locked", "--package", "mms", "--features", "asio", "--target-dir", "target", "--target", TARGET, "--config", &flags]))?;
    let dir = Path::new("target/exe");
    make_dir(dir)?;
    copy(Path::new("target").join(TARGET).join("release/mms.exe"), dir.join("mms.exe"))?;
    println!("Built {}", dir.join("mms.exe").display());
    Ok(())
}

/// Cargo, told where the SDK and libclang are.
fn with_asio() -> Result<Command> {
    if !cfg!(all(windows, target_arch = "x86_64")) {
        return Err("ASIO is only on Windows, and this builds it for x86-64".into());
    }
    let (sdk, libclang) = parts()?;
    // The SDK includes its own files as seen from its folder, which asio-sys doesn't tell the compilers.
    let include = format!("-I\"{}\"", sdk.display().to_string().replace('\\', "/"));
    let also = |var: &str| std::env::var(var).map_or(include.clone(), |had| format!("{had} {include}"));
    // Visual C++'s headers turn away a Clang older than the one they are tested with, as this libclang is
    // for Visual Studio 2026. It only reads what the SDK declares, and nothing is compiled with it.
    let bindgen = format!("{} -D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH", also("BINDGEN_EXTRA_CLANG_ARGS"));
    let mut cargo = cargo();
    cargo.env("CPAL_ASIO_DIR", &sdk).env("LIBCLANG_PATH", libclang).env("CL", also("CL")).env("BINDGEN_EXTRA_CLANG_ARGS", bindgen);
    Ok(cargo)
}

/// The SDK's folder and the one libclang.dll is in, fetched unless they are there.
fn parts() -> Result<(PathBuf, PathBuf)> {
    let root = std::env::current_dir().map_err(|e| e.to_string())?.join("target/asio");
    let (sdk, clang) = (root.join("sdk"), root.join("libclang"));
    let found = (sdk.join("ASIOSDK"), clang.join("libclang-18.1.1.data/platlib/clang/native"));
    let (unpacked, wanted) = (root.join("unpacked"), format!("{} {}", SDK.sha256, LIBCLANG.sha256));
    if std::fs::read_to_string(&unpacked).is_ok_and(|is| is == wanted) {
        return Ok(found);
    }
    let downloads = root.join("downloads");
    make_dir(&downloads)?;
    // Windows's own, which reads zips; Git's, which may come first in the PATH, doesn't.
    let tar = Path::new(&std::env::var_os("SystemRoot").unwrap_or("C:/Windows".into())).join("System32/tar.exe");
    for (source, to) in [(&SDK, &sdk), (&LIBCLANG, &clang)] {
        let archive = fetch(source, &downloads)?;
        fresh_dir(to)?;
        run(Command::new(&tar).arg("-xf").arg(archive).arg("-C").arg(to))?;
    }
    write(unpacked, wanted)?;
    Ok(found)
}
