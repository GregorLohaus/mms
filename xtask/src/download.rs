//! `cargo xtask download` makes what a link on a website can give to anyone with a Mac like this one:
//! target/download/mms-macos-<arch>.dmg, with mms.app to drag into Applications. The name stays the same
//! from one version to the next, so a link to it does too.
//!
//! The app isn't in the App Sandbox, which only the App Store requires. It has the hardened runtime, as
//! Apple's notary requires, with packaging/macos/download.entitlements for what plugins and recording need
//! there; packaging/macos/entitlements.csv says what each is for.
//!
//! macOS opens a downloaded app only if it is signed by a developer Apple knows and Apple has looked it
//! through. That takes, once:
//!
//! - a Developer ID Application certificate in the keychain, which a membership of the Apple Developer
//!   Program gives; SIGN names another identity, or "-" for none;
//! - what Apple's notary asks for, kept in the keychain as "mms", or as what NOTARY says:
//!   xcrun notarytool store-credentials mms
//!
//! Without the certificate the image is made all the same, to try here; others have to approve the app in
//! System Settings.

use std::path::Path;
use std::process::Command;

use crate::bundle::{ID, Runs, Signing, assemble, compile, identity};
use crate::run::{Result, fresh_dir, make_dir, read, run, version};

const NOTARY: &str = "mms";

pub fn build() -> Result<()> {
    let identity = match std::env::var("SIGN") {
        Ok(identity) if !identity.is_empty() => Some(identity).filter(|i| i != "-"),
        _ => identity("Developer ID Application")?,
    };
    let notary = std::env::var("NOTARY").ok().filter(|n| !n.is_empty()).unwrap_or(NOTARY.into());
    // Better to hear of that before the long build.
    if identity.is_some() {
        read(Command::new("xcrun").args(["notarytool", "history", "--keychain-profile", &notary]))
            .map_err(|e| format!("Apple's notary can't be asked; `xcrun notarytool store-credentials {notary}` keeps what it wants to know\n{e}"))?;
    }

    let dir = Path::new("target/download");
    let image = dir.join("image");
    let app = image.join("mms.app");
    let binary = compile()?;
    fresh_dir(dir)?;
    make_dir(&image)?;
    assemble(&app, dir, &binary, "mms", ID, &version()?)?;
    let signing = Signing { identity: identity.as_deref().unwrap_or("-"), id: ID, runs: Runs::Hardened("packaging/macos/download.entitlements"), dated: identity.is_some() };
    signing.sign(&app)?;
    read(Command::new("codesign").args(["--verify", "--strict", "--deep"]).arg(&app))?;
    if identity.is_some() {
        // The app itself too, so that it opens without the network once it is out of the image.
        let zip = dir.join("mms.zip");
        run(Command::new("ditto").args(["-c", "-k", "--keepParent"]).arg(&app).arg(&zip))?;
        notarize(&zip, &app, &notary)?;
    }

    std::os::unix::fs::symlink("/Applications", image.join("Applications")).map_err(|e| format!("Applications: {e}"))?;
    let dmg = dir.join(format!("mms-macos-{}.dmg", read(Command::new("uname").arg("-m"))?));
    run(Command::new("hdiutil").args(["create", "-quiet", "-volname", "mms", "-fs", "HFS+", "-format", "UDZO", "-srcfolder"]).arg(&image).arg(&dmg))?;
    if let Some(identity) = &identity {
        read(Command::new("codesign").args(["--sign", identity, "--timestamp"]).arg(&dmg))?;
        notarize(&dmg, &dmg, &notary)?;
        // What macOS says to someone who has downloaded it.
        read(Command::new("spctl").args(["--assess", "--type", "open", "--context", "context:primary-signature"]).arg(&dmg))?;
        read(Command::new("spctl").args(["--assess", "--type", "execute"]).arg(&app))?;
        println!("Built {}, which opens on any Mac it is made for", dmg.display());
    } else {
        println!("Built {}", dmg.display());
        println!("It has no Developer ID signature: whoever downloads it has to approve mms in System Settings, Privacy & Security.");
    }
    Ok(())
}

/// Has Apple look through what is in `sent`, and puts its word for it on `what`.
fn notarize(sent: &Path, what: &Path, notary: &str) -> Result<()> {
    println!("Apple looks through {}…", sent.display());
    // It ends well even when Apple refuses.
    let answer = read(Command::new("xcrun").args(["notarytool", "submit", "--wait", "--keychain-profile", notary]).arg(sent))?;
    if !answer.contains("status: Accepted") {
        return Err(format!("{answer}\n`xcrun notarytool log <id> --keychain-profile {notary}` says why"));
    }
    read(Command::new("xcrun").args(["stapler", "staple"]).arg(what)).map(|_| ())
}
