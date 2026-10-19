use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::model::{ClipContent, ClipKind, Project};

const RATE: u32 = 48000;
const TEMPO: f32 = 124.0;
const VERSION: u32 = 3;

fn data_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")))?;
    Some(base.join("mms").join("demo"))
}

fn beat(b: f32) -> f32 {
    b * 60.0 / TEMPO
}

fn hz(midi: f32) -> f32 {
    440.0 * 2f32.powf((midi - 69.0) / 12.0)
}

struct Buffer {
    left: Vec<f32>,
    right: Vec<f32>,
}

impl Buffer {
    fn new(seconds: f32) -> Self {
        let n = (seconds * RATE as f32) as usize;
        Self {
            left: vec![0.0; n],
            right: vec![0.0; n],
        }
    }

    fn add(&mut self, i: usize, v: f32, pan: f32) {
        if i < self.left.len() {
            let a = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
            self.left[i] += v * a.cos();
            self.right[i] += v * a.sin();
        }
    }

    fn echo(&mut self, seconds: f32, feedback: f32, mix: f32) {
        let d = (seconds * RATE as f32) as usize;
        let (mut l, mut r) = (self.left.clone(), self.right.clone());
        for i in d..l.len() {
            l[i] += r[i - d] * feedback;
            r[i] += l[i - d] * feedback;
        }
        for i in 0..self.left.len() {
            self.left[i] = self.left[i] * (1.0 - mix) + l[i] * mix;
            self.right[i] = self.right[i] * (1.0 - mix) + r[i] * mix;
        }
    }

    fn normalize(&mut self, peak_db: f32) {
        let peak = self.left.iter().chain(&self.right).fold(0f32, |m, x| m.max(x.abs()));
        if peak > 0.0 {
            let g = 10f32.powf(peak_db / 20.0) / peak;
            for x in self.left.iter_mut().chain(self.right.iter_mut()) {
                *x *= g;
            }
        }
    }

    fn write(&self, path: &Path) -> std::io::Result<()> {
        let frames = self.left.len() as u32;
        let data = frames * 8;
        let mut out = Vec::with_capacity(data as usize + 44);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&3u16.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&RATE.to_le_bytes());
        out.extend_from_slice(&(RATE * 8).to_le_bytes());
        out.extend_from_slice(&8u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data.to_le_bytes());
        for (l, r) in self.left.iter().zip(&self.right) {
            out.extend_from_slice(&l.to_le_bytes());
            out.extend_from_slice(&r.to_le_bytes());
        }
        let tmp = path.with_extension("tmp.wav");
        std::fs::write(&tmp, out)?;
        std::fs::rename(&tmp, path)
    }
}

fn gauss(f: f32, center: f32, width: f32) -> f32 {
    (-((f - center) / width).powi(2)).exp()
}

fn lead_take() -> Buffer {
    let melody: [(f32, f32, f32); 14] = [
        (0.0, 1.0, 74.0),
        (1.0, 1.0, 77.0),
        (2.0, 0.5, 74.0),
        (2.5, 0.5, 72.0),
        (3.0, 1.0, 70.0),
        (4.0, 1.5, 72.0),
        (5.5, 0.5, 75.0),
        (6.0, 1.0, 72.0),
        (7.0, 1.0, 68.0),
        (8.0, 1.0, 67.0),
        (9.0, 0.5, 70.0),
        (9.5, 0.5, 72.0),
        (10.0, 1.0, 74.0),
        (11.0, 1.0, 70.0),
    ];
    let mut buf = Buffer::new(beat(12.0) + 0.4);
    for (start, length, midi) in melody {
        let (t0, dur) = (beat(start), beat(length) * 0.95);
        let f0 = hz(midi);
        let n0 = (t0 * RATE as f32) as usize;
        let n = ((dur + 0.12) * RATE as f32) as usize;
        let mut phase = 0f32;
        for i in 0..n {
            let t = i as f32 / RATE as f32;
            let attack = (t / 0.04).min(1.0);
            let release = if t > dur { (-(t - dur) / 0.04).exp() } else { 1.0 };
            let vibrato = 1.0 + 0.007 * ((t - 0.15).max(0.0) * 2.0).min(1.0) * (TAU * 5.4 * t).sin();
            phase += f0 * vibrato / RATE as f32;
            let mut v = 0f32;
            for k in 1..=24 {
                let f = f0 * k as f32;
                if f > 9000.0 {
                    break;
                }
                let formant = 0.15 + gauss(f, 750.0, 180.0) + 0.8 * gauss(f, 1150.0, 220.0) + 0.35 * gauss(f, 2700.0, 450.0);
                v += (TAU * phase * k as f32).sin() * formant / k as f32;
            }
            buf.add(n0 + i, v * attack * release * 0.4, 0.0);
        }
    }
    buf.echo(beat(0.75), 0.35, 0.25);
    buf.normalize(-3.0);
    buf
}

fn pad() -> Buffer {
    let chords: [(f32, [f32; 3]); 4] = [(0.0, [60.0, 63.0, 67.0]), (4.0, [58.0, 62.0, 65.0]), (8.0, [56.0, 60.0, 63.0]), (12.0, [55.0, 58.0, 62.0])];
    let mut buf = Buffer::new(beat(16.0) + 1.0);
    for (start, notes) in chords {
        let (t0, dur) = (beat(start), beat(4.0));
        let n0 = (t0 * RATE as f32) as usize;
        for (j, midi) in notes.iter().enumerate() {
            for (d, detune) in [-0.08f32, 0.0, 0.07].iter().enumerate() {
                let f0 = hz(midi - 12.0 + detune);
                let pan = (d as f32 - 1.0) * 0.6;
                let n = ((dur + 0.8) * RATE as f32) as usize;
                for i in 0..n {
                    let t = i as f32 / RATE as f32;
                    let env = (t / 0.6).min(1.0) * if t > dur { (-(t - dur) / 0.3).exp() } else { 1.0 };
                    let mut v = 0f32;
                    for k in 1..=16 {
                        v += (TAU * f0 * k as f32 * t + j as f32).sin() / (k as f32).powf(1.6);
                    }
                    buf.add(n0 + i, v * env * 0.08, pan);
                }
            }
        }
    }
    buf.echo(0.37, 0.4, 0.3);
    buf.normalize(-4.0);
    buf
}

fn arpeggio() -> Buffer {
    let chords = [[60.0f32, 63.0, 67.0], [58.0, 62.0, 65.0], [56.0, 60.0, 63.0], [55.0, 58.0, 62.0], [60.0, 63.0, 67.0], [58.0, 62.0, 65.0]];
    let pattern = [0usize, 1, 2, 3, 2, 1, 0, 2];
    let mut buf = Buffer::new(12.0);
    for (c, chord) in chords.iter().enumerate() {
        for step in 0..16 {
            let idx = pattern[step % pattern.len()];
            let midi = if idx == 3 { chord[0] + 12.0 } else { chord[idx] } + 12.0;
            let t0 = beat(c as f32 * 4.0 + step as f32 * 0.25);
            let n0 = (t0 * RATE as f32) as usize;
            let f = hz(midi);
            let accent = if step % 4 == 0 { 1.0 } else { 0.65 };
            let pan = if step % 2 == 0 { -0.35 } else { 0.35 };
            for i in 0..(RATE as usize / 2) {
                let t = i as f32 / RATE as f32;
                let env = (t / 0.003).min(1.0) * (-t / 0.16).exp();
                let v = (TAU * f * t).sin() + 0.25 * (TAU * 2.0 * f * t).sin() + 0.08 * (TAU * 3.0 * f * t).sin();
                buf.add(n0 + i, v * env * accent * 0.2, pan);
            }
        }
    }
    buf.echo(beat(0.75), 0.3, 0.2);
    buf.normalize(-6.0);
    buf
}

fn riser() -> Buffer {
    let length = beat(16.0);
    let n = (length * RATE as f32) as usize;
    let mut buf = Buffer::new(length + 0.6);
    let mut seed = 0x2545_f491u32;
    let (mut low, mut band) = ([0f32; 2], [0f32; 2]);
    let mut phase = 0f32;
    for i in 0..n {
        let t = i as f32 / n as f32;
        let f = 2.0 * (std::f32::consts::PI * 200.0 * 40f32.powf(t * t) / RATE as f32).sin();
        phase += hz(48.0 + 36.0 * t * t) / RATE as f32;
        let tone = (TAU * phase).sin() * 0.25 + (TAU * phase * 1.5).sin() * 0.1;
        let env = t.powf(1.8);
        for ch in 0..2 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let noise = seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
            low[ch] += f * band[ch];
            let high = noise - low[ch] - 0.3 * band[ch];
            band[ch] += f * high;
        }
        buf.add(i, (band[0] * 0.6 + tone) * env, -0.4);
        buf.add(i, (band[1] * 0.6 + tone) * env, 0.4);
    }
    buf.echo(beat(0.75), 0.35, 0.3);
    buf.normalize(-5.0);
    buf
}

fn ensure_wav(dir: &Path, name: &str, make: fn() -> Buffer) -> Option<PathBuf> {
    let path = dir.join(format!("{name}-v{VERSION}.wav"));
    if !path.is_file() {
        make().write(&path).ok()?;
    }
    Some(path)
}

fn test_pattern(dir: &Path) -> Option<PathBuf> {
    let path = dir.join(format!("test-pattern-v{VERSION}.mp4"));
    if path.is_file() {
        return Some(path);
    }
    let sound = ensure_wav(dir, "arpeggio", arpeggio)?;
    let tmp = dir.join(format!("test-pattern-v{VERSION}.tmp.mp4"));
    let ok = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", "testsrc2=duration=12:size=1280x720:rate=30", "-i"])
        .arg(&sound)
        .args([
            "-map", "0:v", "-map", "1:a", "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "256k",
            "-shortest",
        ])
        .arg(&tmp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    std::fs::rename(&tmp, &path).ok()?;
    Some(path)
}

pub fn attach_media(project: &mut Project) {
    let Some(dir) = data_dir() else { return };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let current = format!("-v{VERSION}.");
        for entry in entries.flatten() {
            if !entry.file_name().to_string_lossy().contains(&current) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let video = test_pattern(&dir);
    let lead = ensure_wav(&dir, "lead-take", lead_take);
    let pad = ensure_wav(&dir, "pad", pad);
    let riser = ensure_wav(&dir, "riser", riser);
    for track in &mut project.tracks {
        for clip in &mut track.clips {
            let kind = clip.kind();
            let (ClipContent::Audio(media) | ClipContent::Video(media)) = &mut clip.content else { continue };
            let path = match (kind, track.name.as_str()) {
                (ClipKind::Video, _) => video.clone(),
                (ClipKind::Audio, "Vocals") => lead.clone(),
                (ClipKind::Audio, "Pad") => pad.clone(),
                (ClipKind::Audio, "FX") => riser.clone(),
                _ => None,
            };
            if let Some(path) = path {
                media.set_path(path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_sounds_are_in_tune_and_level() {
        for (name, buf) in [("lead", lead_take()), ("pad", pad()), ("arp", arpeggio()), ("riser", riser())] {
            let peak = buf.left.iter().chain(&buf.right).fold(0f32, |m, x| m.max(x.abs()));
            assert!(peak > 0.4 && peak <= 0.71, "{name} peak {peak}");
            assert!(buf.left.iter().all(|x| x.is_finite()), "{name}");
        }
        let lead = lead_take();
        assert!((lead.left.len() as f32 / RATE as f32 - (beat(12.0) + 0.4)).abs() < 0.01);
    }

    #[test]
    fn wav_files_decode_with_ffmpeg() {
        let dir = std::env::temp_dir().join(format!("mms-demo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = ensure_wav(&dir, "pad", pad).unwrap();
        let decoded = crate::audio_data::decode(&path, RATE).unwrap();
        assert_eq!(decoded.len(), pad().left.len());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
