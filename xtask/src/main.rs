//! What is done with mms beside compiling it, run as `cargo xtask`.

mod appimage;
mod bundle;
mod cask;
mod download;
mod ffmpeg;
mod irgen;
mod pkg;
mod run;
mod sandboxed;
mod windows;

use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "\
cargo xtask ffmpeg                     builds the ffmpeg and ffprobe that go into mms.app
cargo xtask bundle                     builds mms.app and its zip, in target/bundle
cargo xtask download                   builds a disk image of mms to download, in target/download
cargo xtask pkg                        builds a package of mms in the App Sandbox, in target/pkg
cargo xtask test-sandboxed [ARGS]...   runs mms's tests in the App Sandbox; the arguments go to the tests
cargo xtask cask VERSION ZIP           prints the Homebrew cask for a release
cargo xtask asio COMMAND [ARGS]...     runs cargo (run, test, check...) on mms with ASIO, on Windows
cargo xtask exe                        builds mms.exe with ASIO, in target/exe
cargo xtask appimage                   builds an AppImage of mms for Linux, in target/appimage
cargo xtask irgen                      makes the impulse responses of the Reverb's IR presets, in target/irgen";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match go(&args.iter().map(String::as_str).collect::<Vec<_>>()) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn go(args: &[&str]) -> run::Result<ExitCode> {
    // These two take paths as seen from where they are run.
    match args {
        ["cask", version, zip] => return cask::print(version, Path::new(zip)).map(|()| ExitCode::SUCCESS),
        [sandboxed::RUNNER, tests, args @ ..] => return sandboxed::run(Path::new(tests), args),
        _ => {}
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("xtask is in mms's folder");
    std::env::set_current_dir(root).map_err(|e| format!("{}: {e}", root.display()))?;
    match args {
        ["ffmpeg"] => ffmpeg::build()?,
        ["bundle"] => bundle::build()?,
        ["asio", args @ ..] => windows::asio(args)?,
        ["exe"] => windows::exe()?,
        ["appimage"] => appimage::build()?,
        ["download"] => download::build()?,
        ["irgen"] => irgen::make()?,
        ["pkg"] => pkg::build()?,
        ["test-sandboxed", args @ ..] => return sandboxed::test(args),
        _ => return Err(USAGE.into()),
    }
    Ok(ExitCode::SUCCESS)
}
