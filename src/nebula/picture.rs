//! What a video looks like, in a few numbers: its colours and where they are, and how much moves.

use std::io::Read;
use std::path::Path;
use std::process::Stdio;

use serde::{Deserialize, Serialize};

/// How much of a video is looked at, in seconds, and how many pictures of each.
const SEEN: f32 = 20.0;
const EACH: f32 = 2.0;
/// How large they are looked at.
const WIDTH: usize = 32;
const HEIGHT: usize = 18;
/// The fields its colours are told in, across and down.
const ACROSS: usize = 4;
const DOWN: usize = 3;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Picture {
    /// The mean colour of each field, from the top left: its brightness, and how much more red than
    /// green and more yellow than blue it is, each to 1.
    pub fields: Vec<[f32; 3]>,
    /// How bright it is, from 0 to 1, and how far its lights and darks are apart.
    pub light: f32,
    pub contrast: f32,
    /// How much of the picture is another half a second later, from 0 to 1.
    pub motion: f32,
}

impl Picture {
    /// Looks at the video at `path`.
    pub fn of(path: &Path) -> Result<Picture, String> {
        let mut command = crate::platform::command("ffmpeg");
        command.args(["-v", "error", "-nostdin", "-t", &SEEN.to_string()]);
        crate::ffmpeg::input(&mut command, path)?;
        let filter = format!("fps={EACH},scale={WIDTH}:{HEIGHT}:flags=area");
        command.args(["-an", "-sn", "-vf", &filter, "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|e| format!("ffmpeg: {e}"))?;
        let mut bytes = Vec::new();
        if let Some(mut out) = child.stdout.take() {
            let _ = out.read_to_end(&mut bytes);
        }
        let output = child.wait_with_output().map_err(|e| e.to_string())?;
        Self::seen(&bytes).ok_or_else(|| String::from_utf8_lossy(&output.stderr).lines().last().unwrap_or("no picture in it").to_string())
    }

    fn seen(bytes: &[u8]) -> Option<Picture> {
        let frames: Vec<&[u8]> = bytes.chunks_exact(WIDTH * HEIGHT * 3).collect();
        if frames.is_empty() {
            return None;
        }
        let mut fields = vec![[0.0f32; 3]; ACROSS * DOWN];
        let (mut light, mut square) = (0.0f32, 0.0f32);
        for frame in &frames {
            for (i, pixel) in frame.chunks_exact(3).enumerate() {
                let [r, g, b] = [pixel[0], pixel[1], pixel[2]].map(|v| v as f32 / 255.0);
                let bright = 0.3 * r + 0.59 * g + 0.11 * b;
                let field = i / WIDTH * DOWN / HEIGHT * ACROSS + i % WIDTH * ACROSS / WIDTH;
                for (sum, v) in fields[field].iter_mut().zip([bright, r - g, (r + g) * 0.5 - b]) {
                    *sum += v;
                }
                light += bright;
                square += bright * bright;
            }
        }
        let seen = (frames.len() * WIDTH * HEIGHT) as f32;
        let share = (ACROSS * DOWN) as f32 / seen;
        fields.iter_mut().flatten().for_each(|v| *v *= share);
        let light = light / seen;
        let moved = |pair: &[&[u8]]| pair[0].iter().zip(pair[1]).map(|(a, b)| a.abs_diff(*b) as f32).sum::<f32>() / (pair[0].len() as f32 * 255.0);
        let motion = frames.windows(2).map(moved).sum::<f32>() / (frames.len() - 1).max(1) as f32;
        Some(Picture { fields, light, contrast: (square / seen - light * light).max(0.0).sqrt(), motion })
    }

    /// Where it lies: dark to bright from left to right, still to lively from below, from 0 to 1.
    pub fn place(&self) -> [f32; 2] {
        // Pictures seldom change by more than a fifth in half a second, and most by far less.
        [self.light.sqrt().clamp(0.0, 1.0), (self.motion * 5.0).sqrt().clamp(0.0, 1.0)]
    }

    /// The numbers two videos are compared by.
    pub fn likeness(&self) -> Vec<f32> {
        let even = (self.fields.len() as f32).sqrt();
        let mut out = vec![self.light * 2.0, (self.motion * 5.0).sqrt(), self.contrast * 2.0];
        out.extend(self.fields.iter().flat_map(|[light, red, yellow]| [light * 2.0 / even, red * 4.0 / even, yellow * 4.0 / even]));
        out
    }
}
