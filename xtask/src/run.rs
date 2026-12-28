//! Running other programs, and files with errors that say which.

use std::path::Path;
use std::process::{Command, Output, Stdio};

pub type Result<T> = std::result::Result<T, String>;

/// Runs a program that says itself what it does and what went wrong.
pub fn run(command: &mut Command) -> Result<()> {
    let status = command.status().map_err(|e| cannot_start(command, e))?;
    if status.success() { Ok(()) } else { Err(format!("{} failed ({status})", name(command))) }
}

/// Runs a program for what it prints. What it says beside that is shown only if it fails.
pub fn read(command: &mut Command) -> Result<String> {
    let Output { status, stdout, stderr } = command.stdin(Stdio::null()).output().map_err(|e| cannot_start(command, e))?;
    let printed = String::from_utf8_lossy(&stdout).trim().to_owned();
    if status.success() {
        Ok(printed)
    } else {
        Err(format!("{} failed ({status})\n{printed}\n{}", name(command), String::from_utf8_lossy(&stderr).trim()))
    }
}

fn name(command: &Command) -> String {
    command.get_program().to_string_lossy().into_owned()
}

fn cannot_start(command: &Command, e: std::io::Error) -> String {
    format!("Could not run {}: {e}", name(command))
}

/// Cargo, as if not started by cargo: some build scripts (ring's) run again when what cargo tells the
/// program it runs is there or not.
pub fn cargo() -> Command {
    let mut cargo = Command::new(std::env::var_os("CARGO").unwrap_or("cargo".into()));
    for (key, _) in std::env::vars_os() {
        if key.to_str().is_some_and(|k| k.starts_with("CARGO_PKG_") || k.starts_with("CARGO_MANIFEST_")) {
            cargo.env_remove(key);
        }
    }
    cargo
}

/// The version of mms in Cargo.toml.
pub fn version() -> Result<String> {
    let id = read(cargo().args(["pkgid", "--package", "mms"]))?;
    // path+file:///…/mms#0.1.0, or …/folder#mms@0.1.0 where the folder has another name.
    let version = id.rsplit(['#', '@']).next().unwrap_or_default();
    Ok(version.to_owned())
}

pub fn sha256(file: &Path) -> Result<String> {
    if cfg!(windows) {
        // A line that names the file, the checksum, and a line that says it went well.
        let said = read(Command::new("certutil").arg("-hashfile").arg(file).arg("SHA256"))?;
        return said.lines().map(str::trim).find(|l| l.len() == 64 && l.chars().all(|c| c.is_ascii_hexdigit())).map(str::to_owned).ok_or(said);
    }
    let line = read(Command::new("shasum").args(["-a", "256"]).arg(file))?;
    Ok(line.split_whitespace().next().unwrap_or_default().trim_start_matches('\\').to_owned())
}

/// An empty folder, whatever was there.
pub fn fresh_dir(dir: impl AsRef<Path>) -> Result<()> {
    remove(&dir)?;
    make_dir(dir)
}

pub fn make_dir(dir: impl AsRef<Path>) -> Result<()> {
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.as_ref().display()))
}

/// Removes a file or folder, if it is there.
pub fn remove(path: impl AsRef<Path>) -> Result<()> {
    let path = path.as_ref();
    let removed = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
    match removed {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", path.display())),
        _ => Ok(()),
    }
}

pub fn copy(from: impl AsRef<Path>, to: impl AsRef<Path>) -> Result<()> {
    std::fs::copy(&from, &to).map(|_| ()).map_err(|e| format!("{} to {}: {e}", from.as_ref().display(), to.as_ref().display()))
}

pub fn write(path: impl AsRef<Path>, text: impl AsRef<[u8]>) -> Result<()> {
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.as_ref().display()))
}
