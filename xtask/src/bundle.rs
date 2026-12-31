//! `cargo xtask bundle` builds mms, wraps it in mms.app with its icon and the ffmpeg and ffprobe of
//! `cargo xtask ffmpeg` (the first time takes some minutes and the network), signs it all ad hoc and
//! zips it: target/bundle/mms.app and target/bundle/mms-macos-<arch>.zip. resvg (brew install
//! resvg) draws the icon from assets/mms.svg.

use std::path::Path;
use std::process::Command;

use crate::ffmpeg;
use crate::run::{Result, cargo, copy, fresh_dir, make_dir, read, run, version, write};

pub const ID: &str = "com.gregorlohaus.mms";
/// The programs in the app that mms runs. It looks for them beside itself first (src/platform.rs).
pub const HELPERS: [&str; 2] = ["ffmpeg", "ffprobe"];

pub fn build() -> Result<()> {
    let dir = Path::new("target/bundle");
    let version = version()?;
    let binary = compile()?;
    fresh_dir(dir)?;
    let app = dir.join("mms.app");
    assemble(&app, dir, &binary, "mms", ID, &version)?;
    // Apple Silicon runs no unsigned code; an ad-hoc signature is enough to start.
    Signing { identity: "-", id: ID, runs: Runs::Free, dated: false }.sign(&app)?;

    let zip = dir.join(format!("mms-macos-{}.zip", read(Command::new("uname").arg("-m"))?));
    run(Command::new("ditto").args(["-c", "-k", "--keepParent"]).arg(&app).arg(&zip))?;
    println!("Built {}", zip.display());
    Ok(())
}

/// Builds all that goes into an app. Gives where mms is.
pub fn compile() -> Result<std::path::PathBuf> {
    ffmpeg::build()?;
    run(cargo().args(["build", "--release", "--locked", "--package", "mms", "--target-dir", "target"]))?;
    Ok("target/release/mms".into())
}

/// Puts an app together, unsigned, with `work` for what is only needed meanwhile.
pub fn assemble(app: &Path, work: &Path, binary: &Path, name: &str, id: &str, version: &str) -> Result<()> {
    let contents = app.join("Contents");
    let resources = contents.join("Resources");
    make_dir(contents.join("MacOS"))?;
    make_dir(resources.join("licences"))?;
    copy(binary, contents.join("MacOS/mms"))?;
    copy_helpers(&contents)?;
    for licence in std::fs::read_dir(ffmpeg::LICENCES).map_err(|e| format!("{}: {e}", ffmpeg::LICENCES))?.flatten() {
        copy(licence.path(), resources.join("licences").join(licence.file_name()))?;
    }
    // What runs scripts, and the Lua it comes from.
    copy(Path::new("luau/source/LICENSE.txt"), resources.join("licences/Luau.txt"))?;
    copy(Path::new("luau/source/lua_LICENSE.txt"), resources.join("licences/Lua.txt"))?;
    icon(&work.join("mms.iconset"), &resources.join("mms.icns"))?;
    write(contents.join("Info.plist"), info_plist(name, id, version))
}

pub fn copy_helpers(contents: &Path) -> Result<()> {
    HELPERS.iter().try_for_each(|helper| copy(Path::new(ffmpeg::BIN).join(helper), contents.join("MacOS").join(helper)))
}

fn icon(iconset: &Path, icns: &Path) -> Result<()> {
    fresh_dir(iconset)?;
    // No small sizes: macOS 26 puts a frame around those, but none around a large one it scales down itself.
    for size in [128, 256, 512] {
        for (pixels, scale) in [(size, ""), (size * 2, "@2x")] {
            let pixels = pixels.to_string();
            let png = iconset.join(format!("icon_{size}x{size}{scale}.png"));
            run(Command::new("resvg").args(["-w", &pixels, "-h", &pixels, "assets/mms.svg"]).arg(png))?;
        }
    }
    run(Command::new("iconutil").args(["-c", "icns"]).arg(iconset).arg("-o").arg(icns))
}

fn info_plist(name: &str, id: &str, version: &str) -> String {
    let oldest = ffmpeg::OLDEST_MACOS;
    plist(&format!(
        "  <key>CFBundleName</key><string>{name}</string>
  <key>CFBundleDisplayName</key><string>{name}</string>
  <key>CFBundleExecutable</key><string>mms</string>
  <key>CFBundleIconFile</key><string>mms</string>
  <key>CFBundleIdentifier</key><string>{id}</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>CFBundleVersion</key><string>{version}</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.music</string>
  <key>LSMinimumSystemVersion</key><string>{oldest}</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>To connect directly with people in your session who are on the same network.</string>
  <key>NSAudioCaptureUsageDescription</key><string>To record what other programs play into a track whose input is System Audio, a program, a screen or a window.</string>
  <key>NSMicrophoneUsageDescription</key><string>To record and monitor the audio input on tracks that take from it, and for plugins that use the microphone.</string>
  <key>NSDesktopFolderUsageDescription</key><string>To open and save the projects, sounds and videos you keep there.</string>
  <key>NSDocumentsFolderUsageDescription</key><string>To open and save the projects, sounds and videos you keep there.</string>
  <key>NSDownloadsFolderUsageDescription</key><string>To open and save the projects, sounds and videos you keep there.</string>
  <key>NSRemovableVolumesUsageDescription</key><string>To open and save the projects, sounds and videos you keep there.</string>
  <key>NSNetworkVolumesUsageDescription</key><string>To open and save the projects, sounds and videos you keep there.</string>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
"
    ))
}

/// A property list with these entries.
pub fn plist(entries: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
{entries}</dict>
</plist>
"#
    )
}

/// What macOS holds an app to, and the file of the entitlements it asks for there.
#[derive(Clone, Copy)]
pub enum Runs<'a> {
    Free,
    /// With the hardened runtime, as Apple's notary wants.
    Hardened(&'a str),
    /// In the App Sandbox, and with the hardened runtime.
    Sandboxed(&'a str),
}

pub struct Signing<'a> {
    /// The keychain's identity to sign with, or "-" for none.
    pub identity: &'a str,
    pub id: &'a str,
    pub runs: Runs<'a>,
    /// Whether Apple's clock says when it was signed, as its notary wants. It takes the network.
    pub dated: bool,
}

/// The keychain's first identity of a `kind`, such as Apple Development, by its hash.
pub fn identity(kind: &str) -> Result<Option<String>> {
    // A line for each: 1) 0123… "Apple Development: …"
    let identities = read(Command::new("security").args(["find-identity", "-v", "-p", "codesigning"]))?;
    Ok(identities.lines().filter(|line| line.contains(&format!("\"{kind}"))).find_map(|line| line.split_whitespace().nth(1)).map(str::to_owned))
}

impl Signing<'_> {
    /// Signs the programs inside each on its own and before the app, whose signature covers theirs.
    pub fn sign(&self, app: &Path) -> Result<()> {
        // In the sandbox they take over the app's, and may ask for nothing else.
        let (own, helpers) = match self.runs {
            Runs::Free => (None, None),
            Runs::Hardened(own) => (Some(own), None),
            Runs::Sandboxed(own) => (Some(own), Some("packaging/macos/helper.entitlements")),
        };
        for helper in HELPERS {
            let id = format!("{}.{helper}", self.id);
            self.codesign(&app.join("Contents/MacOS").join(helper), &id, helpers)?;
        }
        self.codesign(app, self.id, own)
    }

    fn codesign(&self, what: &Path, id: &str, entitlements: Option<&str>) -> Result<()> {
        let mut codesign = Command::new("codesign");
        codesign.args(["--force", "--sign", self.identity, "--identifier", id]);
        if self.dated {
            codesign.arg("--timestamp");
        }
        if !matches!(self.runs, Runs::Free) {
            codesign.args(["--options", "runtime"]);
        }
        if let Some(entitlements) = entitlements {
            codesign.args(["--entitlements", entitlements]);
        }
        read(codesign.arg(what)).map(|_| ())
    }
}
