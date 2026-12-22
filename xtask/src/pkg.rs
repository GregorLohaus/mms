//! `cargo xtask pkg` makes a package of mms for this Mac that runs in the App Sandbox, as an app from
//! the App Store has to: target/pkg/mms-sandbox-<version>.pkg. It is a trial beside the real app: it
//! installs as "mms Sandbox" with an identifier, settings and projects folder of its own. The package
//! isn't signed, and neither it nor the app can go to the App Store like this, which takes distribution
//! certificates.
//!
//! packaging/macos/entitlements.csv says what each of the entitlements is for. SIGN names the identity
//! to sign with: by default the keychain's Apple Development one, so that macOS remembers from one build
//! to the next what it was allowed, or "-" for none.

use std::path::Path;
use std::process::Command;

use crate::bundle::{Signing, assemble, compile};
use crate::run::{Result, fresh_dir, read, run, version};

const ID: &str = "com.gregorlohaus.mms.sandbox";

pub fn build() -> Result<()> {
    let dir = Path::new("target/pkg");
    let root = dir.join("root");
    let app = root.join("mms Sandbox.app");
    let version = version()?;
    let identity = match std::env::var("SIGN") {
        Ok(identity) if !identity.is_empty() => identity,
        _ => development_identity()?.unwrap_or("-".into()),
    };

    let binary = compile()?;
    fresh_dir(dir)?;
    assemble(&app, dir, &binary, "mms Sandbox", ID, &version)?;
    Signing { identity: &identity, id: ID, sandboxed: true }.sign(&app)?;
    read(Command::new("codesign").args(["--verify", "--strict", "--deep"]).arg(&app))?;

    // Not relocatable: the installer would else put it wherever it finds an app with the same identifier.
    let components = dir.join("components.plist");
    read(Command::new("pkgbuild").arg("--analyze").arg("--root").arg(&root).arg(&components))?;
    read(Command::new("plutil").args(["-replace", "0.BundleIsRelocatable", "-bool", "NO"]).arg(&components))?;
    let pkg = dir.join(format!("mms-sandbox-{version}.pkg"));
    run(Command::new("pkgbuild")
        .arg("--root")
        .arg(&root)
        .arg("--component-plist")
        .arg(&components)
        .args(["--identifier", ID, "--version", &version, "--install-location", "/Applications"])
        .arg(&pkg))?;
    println!("Built {}", pkg.display());
    Ok(())
}

/// The keychain's first Apple Development identity, by its hash.
fn development_identity() -> Result<Option<String>> {
    // A line for each: 1) 0123… "Apple Development: …"
    let identities = read(Command::new("security").args(["find-identity", "-v", "-p", "codesigning"]))?;
    Ok(identities.lines().filter(|line| line.contains("\"Apple Development")).find_map(|line| line.split_whitespace().nth(1)).map(str::to_owned))
}
