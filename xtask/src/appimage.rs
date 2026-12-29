//! mms for Linux as an AppImage, one file that runs where it is put:
//! target/appimage/mms-<version>-linux-x86_64.AppImage. rsvg-convert (librsvg2-bin) draws its icon from
//! assets/mms.svg. appimagetool and the runtime it puts in front of mms are fetched, once, into
//! target/appimage/downloads.
//!
//! What mms is linked to is the system's own, as every desktop has it: glibc, ALSA, PipeWire's library and
//! D-Bus's. It runs where those are as new as where it was built, and uses the ffmpeg that is installed.

use std::path::Path;
use std::process::Command;

use crate::ffmpeg::{Source, fetch};
use crate::run::{Result, cargo, copy, fresh_dir, make_dir, remove, run, version, write};

const TOOL: Source = Source {
    name: "appimagetool-x86_64",
    ending: ".AppImage",
    from: "https://github.com/AppImage/appimagetool/releases/download/1.9.1",
    sha256: "ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0",
};
const RUNTIME: Source = Source {
    name: "runtime-x86_64",
    ending: "",
    from: "https://github.com/AppImage/type2-runtime/releases/download/20251108",
    sha256: "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d",
};

const TARGET: &str = "x86_64-unknown-linux-gnu";

const DESKTOP: &str = "[Desktop Entry]
Type=Application
Name=mms
Comment=Music, sound and pictures on one timeline
Exec=mms
Icon=mms
Terminal=false
Categories=AudioVideo;Audio;Midi;
";

pub fn build() -> Result<()> {
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return Err("The AppImage is built on Linux, for x86-64".into());
    }
    // For processors with AVX2, as mms.exe is.
    let flags = format!("target.{TARGET}.rustflags=[\"-Ctarget-cpu=x86-64-v3\"]");
    run(cargo().args(["build", "--release", "--locked", "--package", "mms", "--target-dir", "target", "--target", TARGET, "--config", &flags]))?;

    let root = Path::new("target/appimage");
    let app = root.join("mms.AppDir");
    fresh_dir(&app)?;
    let (bin, icons, menu) = (app.join("usr/bin"), app.join("usr/share/icons/hicolor/256x256/apps"), app.join("usr/share/applications"));
    for dir in [&bin, &icons, &menu] {
        make_dir(dir)?;
    }
    copy(Path::new("target").join(TARGET).join("release/mms"), bin.join("mms"))?;
    run(Command::new("rsvg-convert").args(["-w", "256", "-h", "256", "assets/mms.svg", "-o"]).arg(icons.join("mms.png")))?;
    copy(icons.join("mms.png"), app.join("mms.png"))?;
    write(app.join("mms.desktop"), DESKTOP)?;
    write(menu.join("mms.desktop"), DESKTOP)?;
    run(Command::new("ln").args(["-s", "usr/bin/mms"]).arg(app.join("AppRun")))?;
    run(Command::new("ln").args(["-s", "mms.png"]).arg(app.join(".DirIcon")))?;

    let downloads = root.join("downloads");
    make_dir(&downloads)?;
    let (tool, runtime) = (fetch(&TOOL, &downloads)?, fetch(&RUNTIME, &downloads)?);
    run(Command::new("chmod").arg("+x").arg(&tool))?;
    let out = root.join(format!("mms-{}-linux-x86_64.AppImage", version()?));
    remove(&out)?;
    // Unpacked to run, as FUSE, which an AppImage mounts itself with, may not be there.
    run(Command::new(&tool).env("APPIMAGE_EXTRACT_AND_RUN", "1").env("ARCH", "x86_64").arg("--runtime-file").arg(&runtime).arg(&app).arg(&out))?;
    println!("Built {}", out.display());
    Ok(())
}
