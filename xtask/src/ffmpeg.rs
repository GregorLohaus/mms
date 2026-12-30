//! `cargo xtask ffmpeg` builds the ffmpeg and ffprobe that go into mms.app, for Apple Silicon:
//! target/ffmpeg-macos/bin/ffmpeg and ffprobe, and target/ffmpeg-macos/licences, which has to go
//! wherever they go. Nothing is built again until this file changes. Needs the Command Line Tools and
//! Python 3.10 or later; the other build tools are fetched for the build alone. JOBS says how many
//! compilers run at once.
//!
//! They are LGPL: no --enable-gpl (x264, x265) and no --enable-nonfree, so that they can go with an app
//! from the App Store, and H.264 is written by the system's VideoToolbox. What the LGPL 2.1 asks of
//! whoever hands them out, for FFmpeg and for LAME inside it:
//!
//!   - The licence's text and a notice that they are used go along: the licences folder, in the app.
//!   - Their source is to be had from the same place: the release workflow puts the very archives of
//!     them below with each release, and this file, the rest of it ("the scripts used to control compilation").
//!   - One may change them and use the changed ones: mms starts them as programs of their own, so anyone
//!     can build others with this, put them in mms.app/Contents/MacOS and sign the app again.
//!
//! dav1d is under the BSD licence, which asks for its text only.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::bundle::HELPERS;
use crate::run::{Result, copy, make_dir, read, remove, run, sha256, write};

pub const BIN: &str = "target/ffmpeg-macos/bin";
pub const LICENCES: &str = "target/ffmpeg-macos/licences";
/// The oldest macOS that mms.app says it runs on.
pub const OLDEST_MACOS: &str = "11.0";

pub struct Source {
    /// Of the folder in the archive, and of the archive but for `ending`.
    pub name: &'static str,
    pub ending: &'static str,
    /// The folder it is had from.
    pub from: &'static str,
    pub sha256: &'static str,
}

/// The version Homebrew has: what mms decodes with either is the same to the sample.
const FFMPEG: Source = Source {
    name: "ffmpeg-9.0.2",
    ending: ".tar.xz",
    from: "https://ffmpeg.org/releases",
    sha256: "8c3850283eb25fa026482078a04051e0be17347b09ef81a0849bec15a96e002e",
};
const LAME: Source = Source {
    name: "lame-4.0",
    ending: ".tar.gz",
    from: "https://downloads.sourceforge.net/project/lame/lame/4.0",
    sha256: "3df5124d5ad3a98312ffd7ba6a9b36230e4f8a3e66d3ce0f425e336c32d216eb",
};
/// FFmpeg's own AV1 decoder only works where the chip decodes AV1, from the M3 on.
const DAV1D: Source = Source {
    name: "dav1d-1.5.4",
    ending: ".tar.bz2",
    from: "https://code.videolan.org/videolan/dav1d/-/archive/1.5.4",
    sha256: "2abfb0c89212e6e4733a54e0ae509ec00a5b845a6360946f918806e14aedb011",
};

/// dav1d is built with meson, and FFmpeg finds it with pkg-config. Neither comes with the Command Line Tools.
const TOOLS: &str = "\
meson==1.13.0 --hash=sha256:7a0a42fbad2c72b18cfb78c6149e2005a8c425081380f7c6efdfd724afa389e2
ninja==1.13.2 --hash=sha256:fd82e26c0706ad4ab88e5fdd26f3fab0a987a90f810160f6c322e752c6af298b
pkgconf==3.0.7.post0 --hash=sha256:47cbf6889d84297b9a4e1741ae016daa4e198f3ec8bab7ce74554cc50b77cce4
";

/// All that FFmpeg reads itself, as one may import any file; of what it writes and filters only what mms
/// asks for (src/ffmpeg.rs, src/render.rs, src/export.rs, src/media_cache.rs, src/audio_data.rs),
/// with what FFmpeg puts between filters by itself. No network, and so no TLS.
const CONFIGURE: &[&str] = &[
    "--cc=/usr/bin/clang",
    // As seen from its folder: ffmpeg tells anyone what it was configured with.
    "--extra-cflags=-I../../deps/include",
    "--extra-ldflags=-L../../deps/lib",
    "--pkg-config-flags=--static",
    "--disable-autodetect",
    "--disable-network",
    "--disable-securetransport",
    "--disable-doc",
    "--disable-debug",
    "--disable-ffplay",
    "--disable-shared",
    "--enable-static",
    "--enable-videotoolbox",
    "--enable-audiotoolbox",
    "--enable-zlib",
    "--enable-bzlib",
    "--enable-libmp3lame",
    "--enable-libdav1d",
    "--disable-protocols",
    "--enable-protocol=file,fd,pipe",
    "--disable-devices",
    "--enable-indev=lavfi",
    "--disable-encoders",
    "--enable-encoder=h264_videotoolbox,prores_ks,rawvideo,aac,libmp3lame,flac,pcm_s16le,pcm_s24le,pcm_f32le",
    "--disable-muxers",
    "--enable-muxer=mp4,mov,matroska,wav,mp3,flac,rawvideo,pcm_f32le",
    "--disable-filters",
    "--enable-filter=scale,crop,fps,trim,atrim,setpts,asetpts,concat,minterpolate,testsrc2,aresample,format,aformat,null,anull,split,asplit",
];

pub fn build() -> Result<()> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return Err("This builds on Apple Silicon only".into());
    }
    let root = std::env::current_dir().map_err(|e| e.to_string())?.join("target/ffmpeg-macos");
    // What it was built by.
    let built = root.join("built");
    let recipe = include_str!("ffmpeg.rs");
    if HELPERS.iter().all(|program| root.join("bin").join(program).is_file()) && std::fs::read_to_string(&built).is_ok_and(|by| by == recipe) {
        return Ok(());
    }

    for part in ["bin", "built", "licences", "src", "deps", "tools"] {
        remove(root.join(part))?;
    }
    for part in ["downloads", "bin", "licences", "src", "deps", "tools"] {
        make_dir(root.join(part))?;
    }
    for source in [&FFMPEG, &LAME, &DAV1D] {
        let archive = fetch(source, &root.join("downloads"))?;
        run(Command::new("tar").arg("-xf").arg(archive).arg("-C").arg(root.join("src")))?;
    }
    fetch_tools(&root.join("tools"))?;

    let build = Build { root: &root, jobs: jobs() };
    build.dav1d()?;
    build.lame()?;
    build.ffmpeg()?;
    check(&root.join("bin"))?;
    licences(&root)?;

    for part in ["src", "deps", "tools"] {
        remove(root.join(part))?;
    }
    write(built, recipe)?;
    println!("Built {BIN}/ffmpeg and ffprobe");
    Ok(())
}

fn jobs() -> String {
    std::env::var("JOBS").unwrap_or_else(|_| std::thread::available_parallelism().map_or(1, |n| n.get()).to_string())
}

/// Leaves an archive in `downloads` only once its checksum is right.
pub fn fetch(source: &Source, downloads: &Path) -> Result<PathBuf> {
    let name = format!("{}{}", source.name, source.ending);
    let archive = downloads.join(&name);
    if !archive.is_file() {
        let part = downloads.join(format!("{name}.part"));
        let url = format!("{}/{name}", source.from);
        run(Command::new("curl").args(["-fsSL", "--retry", "5", "--proto", "=https", "--proto-redir", "=https", "-o"]).arg(&part).arg(&url))?;
        if sha256(&part)? != source.sha256 {
            return Err(format!("{url} isn't what it was: wrong SHA-256"));
        }
        std::fs::rename(&part, &archive).map_err(|e| format!("{}: {e}", archive.display()))?;
    } else if sha256(&archive)? != source.sha256 {
        return Err(format!("{} isn't what it was: wrong SHA-256", archive.display()));
    }
    Ok(archive)
}

fn fetch_tools(tools: &Path) -> Result<()> {
    read(Command::new("python3").args(["-c", "import sys; sys.exit(sys.version_info < (3, 10))"])).map_err(|_| "Needs Python 3.10 or later")?;
    run(Command::new("python3").args(["-m", "venv"]).arg(tools))?;
    let pins = tools.join("requirements.txt");
    write(&pins, TOOLS)?;
    run(Command::new(tools.join("bin/pip")).args(["install", "-q", "--disable-pip-version-check", "--only-binary", ":all:", "--require-hashes", "-r"]).arg(pins))
}

struct Build<'a> {
    root: &'a Path,
    jobs: String,
}

impl Build<'_> {
    /// A program run in the folder of a source, where nothing of Homebrew's is to be found, or it would
    /// be linked.
    fn command(&self, source: &Source, program: &str) -> Command {
        let tools = self.root.join("tools/bin");
        // A program given by name is looked for in the PATH of this process, not in the one it gets.
        let own = tools.join(program);
        let mut command = Command::new(if own.is_file() { own } else { program.into() });
        command
            .current_dir(self.root.join("src").join(source.name))
            .env("PATH", format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", tools.display()))
            .env("PKG_CONFIG_LIBDIR", self.root.join("deps/lib/pkgconfig"))
            .env("MACOSX_DEPLOYMENT_TARGET", OLDEST_MACOS);
        for var in ["CPATH", "LIBRARY_PATH", "PKG_CONFIG_PATH", "CFLAGS", "LDFLAGS"] {
            command.env_remove(var);
        }
        command
    }

    fn prefix(&self) -> String {
        format!("--prefix={}", self.root.join("deps").display())
    }

    fn dav1d(&self) -> Result<()> {
        run(self.command(&DAV1D, "meson").args(["setup", "build", &self.prefix(), "--libdir=lib", "--buildtype=release", "--default-library=static", "-Denable_tools=false", "-Denable_tests=false"]))?;
        run(self.command(&DAV1D, "ninja").args(["-C", "build", "-j", &self.jobs, "install"]))
    }

    fn lame(&self) -> Result<()> {
        // It declares some old functions nowhere, which newer C refuses (https://sourceforge.net/p/lame/bugs/517/).
        run(self
            .command(&LAME, "./configure")
            .env("ac_cv_prog_cc_c23", "no")
            .env("CFLAGS", "-O3 -Wno-implicit-function-declaration")
            .args([&self.prefix(), "--disable-shared", "--enable-static", "--disable-frontend", "--disable-decoder", "--disable-dependency-tracking"]))?;
        run(self.command(&LAME, "/usr/bin/make").args(["-j", &self.jobs]))?;
        run(self.command(&LAME, "/usr/bin/make").arg("install"))
    }

    fn ffmpeg(&self) -> Result<()> {
        run(self.command(&FFMPEG, "./configure").args(CONFIGURE))?;
        run(self.command(&FFMPEG, "/usr/bin/make").args(["-j", &self.jobs]).args(HELPERS))?;
        // As the build leaves them they are stripped already; the linker signs them ad hoc.
        HELPERS.iter().try_for_each(|program| copy(self.root.join("src").join(FFMPEG.name).join(program), self.root.join("bin").join(program)))
    }
}

/// Whether what was built may go with mms, and runs on every Mac.
fn check(bin: &Path) -> Result<()> {
    let licence = read(Command::new(bin.join("ffmpeg")).args(["-v", "error", "-L"]))?;
    if !licence.contains("Lesser General Public") {
        return Err(format!("This isn't an LGPL build: {licence}"));
    }
    for program in HELPERS {
        let libraries = read(Command::new("otool").arg("-L").arg(bin.join(program)))?;
        let others: Vec<&str> = libraries.lines().skip(1).map(str::trim).filter(|l| !l.starts_with("/usr/lib/") && !l.starts_with("/System/Library/Frameworks/")).collect();
        if !others.is_empty() {
            return Err(format!("{program} links libraries that not every Mac has:\n{}", others.join("\n")));
        }
    }
    Ok(())
}

fn licences(root: &Path) -> Result<()> {
    let (src, licences) = (root.join("src"), root.join("licences"));
    copy(src.join(FFMPEG.name).join("COPYING.LGPLv2.1"), licences.join("FFmpeg-LGPL-2.1.txt"))?;
    copy(src.join(LAME.name).join("COPYING"), licences.join("LAME-LGPL.txt"))?;
    copy(src.join(DAV1D.name).join("COPYING"), licences.join("dav1d-BSD.txt"))?;
    let notice = format!(
        "\
mms reads and writes audio and video files with ffmpeg and ffprobe, two programs beside it in
Contents/MacOS. They are not part of mms, and come under licences of their own:

  FFmpeg   {}   LGPL 2.1 or later   https://ffmpeg.org
  LAME     {}       LGPL 2 or later     https://lame.sourceforge.io
  dav1d    {}    BSD, 2 clauses      https://code.videolan.org/videolan/dav1d

LAME and dav1d are linked into them. None is changed. The source of FFmpeg and LAME is with every release
of mms, at https://github.com/GregorLohaus/mms/releases, in source-of-the-bundled-ffmpeg.zip. In there is
ffmpeg.rs too, which is how they were built (cargo xtask ffmpeg, in mms's own source). You may change them
and use yours instead: put them in Contents/MacOS and sign the app again (codesign --force --sign - for
each of them, then for mms.app).
",
        FFMPEG.name, LAME.name, DAV1D.name
    );
    write(licences.join("README.txt"), notice)
}
