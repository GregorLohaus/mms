//! `cargo xtask test-sandboxed` runs mms's tests in the App Sandbox, with the entitlements that
//! `cargo xtask pkg` gives the app:
//!
//!   cargo xtask test-sandboxed plugin:: sandbox:: ffmpeg::
//!
//! Not all of them can pass there: some use folders it has no access to.

use std::path::Path;
use std::process::{Command, ExitCode};

use crate::bundle::{Runs, Signing, copy_helpers, plist};
use crate::ffmpeg;
use crate::pkg::ENTITLEMENTS;
use crate::run::{Result, cargo, copy, make_dir, write};

/// What cargo starts this as to run the tests it has built, with their path and arguments.
pub const RUNNER: &str = "run-sandboxed";

const ID: &str = "com.gregorlohaus.mms.sandboxed-tests";

pub fn test(args: &[&str]) -> Result<ExitCode> {
    ffmpeg::build()?;
    let this = std::env::current_exe().map_err(|e| format!("xtask can't find itself: {e}"))?;
    let runner = format!("target.'cfg(target_os = \"macos\")'.runner = [{:?}, {RUNNER:?}]", this.display().to_string());
    code(cargo().args(["test", "--package", "mms", "--bin", "mms", "--config", &runner, "--"]).args(args))
}

/// Runs the tests from an app of their own: the sandbox is only for apps. Cargo starts this in mms's folder.
pub fn run(tests: &Path, args: &[&str]) -> Result<ExitCode> {
    let app = Path::new("target/sandboxed-tests/mms-tests.app");
    let contents = app.join("Contents");
    let program = contents.join("MacOS/mms-tests");
    make_dir(contents.join("MacOS"))?;
    copy(tests, &program)?;
    copy_helpers(&contents)?;
    write(
        contents.join("Info.plist"),
        plist(&format!(
            "  <key>CFBundleExecutable</key><string>mms-tests</string>
  <key>CFBundleIdentifier</key><string>{ID}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
"
        )),
    )?;
    Signing { identity: "-", id: ID, runs: Runs::Sandboxed(ENTITLEMENTS), dated: false }.sign(app)?;
    code(Command::new(program).args(args))
}

/// Runs a program whose exit code becomes this one's.
fn code(command: &mut Command) -> Result<ExitCode> {
    let status = command.status().map_err(|e| format!("Could not run {}: {e}", command.get_program().display()))?;
    Ok(if status.success() { ExitCode::SUCCESS } else { ExitCode::from(status.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(1)) })
}
