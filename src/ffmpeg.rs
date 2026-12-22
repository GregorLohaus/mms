//! What each system wants of ffmpeg and ffprobe: how files get to them and back, and who writes H.264.
//!
//! In the App Sandbox of macOS, Apple promises the programs that mms starts what its entitlements allow,
//! but not the files that one picks while it runs. (macOS 26.5 does let them at a file that mms was given
//! before it started them.) So there they are given the open file instead of its path, and what they
//! write goes into mms's own temporary folder, from where mms moves it into place.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Has `command`, ffmpeg or ffprobe, read `path`: as its next input, and with nothing else on its stdin.
///
/// On macOS the file is its stdin, which `fd:` reads and seeks in as in any file. That needs no
/// descriptor that other programs started at the same time could take along.
pub fn input(command: &mut Command, path: &Path) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        command.args(["-i", "fd:"]).stdin(file);
    } else {
        command.arg("-i").arg(path).stdin(Stdio::null());
    }
    Ok(())
}

/// A file that ffmpeg writes. Unless `finish` is reached, nothing is left of it.
///
/// On macOS it is written in the temporary folder. Writing to an open file would do for most formats,
/// but `+faststart` opens an MP4 a second time by its name, and one that is written elsewhere leaves
/// the file it replaces alone until it is whole. An empty file holds its place until then, so that
/// nothing else takes the name, and a folder that can't be written to is known before the work.
pub struct Output {
    target: PathBuf,
    written: PathBuf,
    replaces: bool,
    finished: bool,
}

impl Output {
    pub fn new(target: &Path) -> Result<Self, String> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let replaces = target.exists();
        let written = if cfg!(target_os = "macos") {
            std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(target).map_err(|e| format!("{}: {e}", target.display()))?;
            let name = PathBuf::from(format!("mms-output-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
            // ffmpeg tells the format by the extension.
            std::env::temp_dir().join(name.with_extension(target.extension().unwrap_or_default()))
        } else {
            target.to_path_buf()
        };
        Ok(Self { target: target.to_path_buf(), written, replaces, finished: false })
    }

    /// Where ffmpeg is to write it.
    pub fn path(&self) -> &Path {
        &self.written
    }

    /// Puts the file, now whole, where it belongs.
    pub fn finish(mut self) -> Result<PathBuf, String> {
        if self.written != self.target && std::fs::rename(&self.written, &self.target).is_err() {
            // Another disk. If that fails halfway, what is there is no file to keep.
            if let Err(e) = std::fs::copy(&self.written, &self.target) {
                self.replaces = false;
                return Err(format!("{}: {e}", self.target.display()));
            }
            let _ = std::fs::remove_file(&self.written);
        }
        self.finished = true;
        Ok(self.target.clone())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if !self.finished {
            let _ = std::fs::remove_file(&self.written);
            if !self.replaces {
                let _ = std::fs::remove_file(&self.target);
            }
        }
    }
}

/// A picture to encode: its size and how many come a second.
#[derive(Clone, Copy, Debug)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
}

/// The arguments that write H.264 at a quality given as x264's CRF (lower is better). `preset` is how
/// thorough x264 is.
///
/// On macOS it is VideoToolbox that writes it, as x264 is GPL. It has no such presets.
pub fn h264(crf: u32, preset: &str, picture: Picture) -> Vec<String> {
    let args: Vec<String> = if cfg!(target_os = "macos") {
        let mut args = videotoolbox(crf, picture, holds_quality(picture));
        // A keyframe as often as x264 has one; ffmpeg's own every 12 frames makes files half as large again.
        args.extend(["-profile:v", "high", "-g", "250"].map(String::from));
        args
    } else {
        ["-c:v", "libx264", "-preset", preset, "-crf", &crf.to_string()].map(String::from).to_vec()
    };
    args.into_iter().chain(["-pix_fmt", "yuv420p"].map(String::from)).collect()
}

fn videotoolbox(crf: u32, picture: Picture, holds_quality: bool) -> Vec<String> {
    let rate = if holds_quality { ["-q:v".to_string(), constant_quality(crf).to_string()] } else { ["-b:v".to_string(), bit_rate(crf, picture).to_string()] };
    ["-c:v", "h264_videotoolbox", "-allow_sw", "1"].map(String::from).into_iter().chain(rate).collect()
}

/// VideoToolbox's constant quality (1 to 100) that looks like x264's `crf`.
///
/// Measured on an M5 with six clips of 720p and 1080p (landscape, soft gradients, a screen recording,
/// a test pattern, grain and a fractal): the quality with the SSIM of x264's medium preset falls on this
/// line within 3 for the first three. The others need up to 10 less, so come out better than asked.
/// The files are 0.8 to 1.9 times x264's from CRF 17 to 30 at the same SSIM.
fn constant_quality(crf: u32) -> u32 {
    (118.0 - 2.2 * crf as f64).round().clamp(1.0, 100.0) as u32
}

/// Bits a second for the encoder that can't hold a quality: enough for a busy picture at `crf`, and as
/// with x264 half as many for each 6 more.
fn bit_rate(crf: u32, picture: Picture) -> u64 {
    let pixels = picture.width as f64 * picture.height as f64 * picture.fps;
    (pixels * 0.15 * 2f64.powf((20.0 - crf as f64) / 6.0)).clamp(100e3, 400e6) as u64
}

/// Whether VideoToolbox encodes such a picture at a constant quality. Only the encoder in the chip does,
/// which goes up to 4096 × 4096 and isn't there in most virtual machines; the one in software wants a
/// bit rate. ffmpeg only finds out which it got by encoding, so this encodes one frame.
fn holds_quality(picture: Picture) -> bool {
    crate::platform::command("ffmpeg")
        .args(["-v", "quiet", "-nostdin", "-f", "lavfi", "-i", &format!("testsrc2=size={}x{}", picture.width, picture.height), "-frames:v", "1"])
        .args(["-c:v", "h264_videotoolbox", "-allow_sw", "1", "-q:v", "50", "-pix_fmt", "yuv420p", "-f", "rawvideo", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mms-ffmpeg-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Has ffmpeg make a file of a test picture and a tone.
    fn make(path: &Path, args: &[&str]) {
        let tone = path.with_extension("f32");
        let samples: Vec<u8> = (0..44100).flat_map(|i| (0.3 * (i as f32 * 440.0 * std::f32::consts::TAU / 44100.0).sin()).to_le_bytes()).collect();
        std::fs::write(&tone, samples).unwrap();
        let made = crate::platform::command("ffmpeg")
            .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", "testsrc2=duration=1:size=320x180:rate=10", "-f", "f32le", "-ar", "44100", "-ac", "1", "-i"])
            .arg(&tone)
            .args(args)
            .arg(path)
            .status()
            .unwrap();
        assert!(made.success(), "{}", path.display());
    }

    fn decoded(command: &mut Command) -> Vec<u8> {
        let out = command.args(["-vn", "-f", "f32le", "-"]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        out.stdout
    }

    #[test]
    fn files_read_the_same_as_by_their_path() {
        let dir = folder("input");
        // An MP4 has its index at its end here, so it is only read by seeking. A name of its own can't be
        // taken for an option, a protocol or a sequence of pictures.
        let video = h264(20, "veryfast", Picture { width: 320, height: 180, fps: 10.0 });
        let both: Vec<&str> = video.iter().map(String::as_str).chain(["-c:a", "aac"]).collect();
        for (name, args) in [("-y %03d.wav", &["-map", "1:a"][..]), ("fd:.flac", &["-map", "1:a"]), ("tone.mp3", &["-map", "1:a", "-c:a", "libmp3lame"]), ("tone.m4a", &["-map", "1:a", "-c:a", "aac", "-f", "mp4"]), ("both.mp4", &both)] {
            let path = dir.join(name);
            make(&path, args);
            let mut by_path = crate::platform::command("ffmpeg");
            let mut handed = crate::platform::command("ffmpeg");
            input(handed.args(["-v", "error", "-nostdin", "-ss", "0.2"]), &path).unwrap();
            let handed = decoded(&mut handed);
            assert_eq!(handed, decoded(by_path.args(["-v", "error", "-nostdin", "-ss", "0.2", "-i"]).arg(&path)), "{name}");
            assert!(handed.len() > 44100 * 4 / 2, "{name}: {}", handed.len());
        }
        let info = crate::media_cache::probe(&dir.join("both.mp4")).unwrap();
        assert!(info.has_video && info.has_audio && info.width == 320 && info.fps == 10.0, "{info:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_read_is_named() {
        let dir = folder("unreadable");
        let path = dir.join("notes.mp4");
        assert!(crate::media_cache::probe(&path).unwrap_err().contains("notes.mp4"));
        std::fs::write(&path, "no video at all").unwrap();
        assert!(crate::media_cache::probe(&path).unwrap_err().contains("notes.mp4"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_output_is_whole_or_not_there() {
        let dir = folder("output");
        let target = dir.join("song.mp4");
        let output = Output::new(&target).unwrap();
        std::fs::write(output.path(), "half").unwrap();
        let written = output.path().to_path_buf();
        assert!(target.exists(), "its name is taken");
        assert_eq!(written.extension(), target.extension());
        drop(output);
        assert!(!target.exists() && !written.exists());

        let output = Output::new(&target).unwrap();
        std::fs::write(output.path(), "whole").unwrap();
        let written = output.path().to_path_buf();
        assert_eq!(output.finish().unwrap(), target);
        assert_eq!(std::fs::read(&target).unwrap(), b"whole");
        assert!(written == target || !written.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_failed_output_leaves_the_file_it_would_replace() {
        let dir = folder("replace");
        let target = dir.join("song.mp4");
        std::fs::write(&target, "before").unwrap();
        let output = Output::new(&target).unwrap();
        std::fs::write(output.path(), "half").unwrap();
        drop(output);
        assert_eq!(std::fs::read(&target).unwrap(), b"before");
        assert!(Output::new(&dir.join("no such folder/song.mp4")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn quality_follows_the_crf() {
        assert_eq!([17, 20, 23, 26, 30, 35].map(constant_quality), [81, 74, 67, 61, 52, 41]);
        assert_eq!([0, 51].map(constant_quality), [100, 6]);
        let picture = Picture { width: 1920, height: 1080, fps: 30.0 };
        assert_eq!(bit_rate(20, picture), 9_331_200);
        assert_eq!(bit_rate(26, picture), 9_331_200 / 2);
    }

    #[test]
    fn h264_is_written_at_every_size_and_better_at_a_lower_crf() {
        let dir = folder("h264");
        let size = |crf: u32, width: u32, height: u32| {
            let path = dir.join(format!("{crf}-{width}.mp4"));
            let picture = Picture { width, height, fps: 10.0 };
            let out = crate::platform::command("ffmpeg")
                .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", &format!("testsrc2=duration=0.5:size={width}x{height}:rate=10")])
                .args(h264(crf, "veryfast", picture))
                .arg(&path)
                .output()
                .unwrap();
            assert!(out.status.success(), "{width}x{height}: {}", String::from_utf8_lossy(&out.stderr));
            std::fs::metadata(&path).unwrap().len()
        };
        assert!(size(16, 640, 360) > size(30, 640, 360));
        // Larger than the encoder in the chip goes.
        assert!(size(20, 5120, 2880) > 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
