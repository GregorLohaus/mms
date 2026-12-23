//! Measures of a sound for the devices' tests.

use std::collections::HashSet;

use rustfft::FftPlanner;
use rustfft::num_complex::Complex;

use super::dsp::Context;
use crate::model::{ClipContent, ClipKind, Device, Note, Project, Uid};

/// What device `device` works with, its knobs at their defaults but for `edits`, each to a value.
pub fn values(device: &str, edits: &[(usize, f32)]) -> Vec<f32> {
    let mut device = Device::create(device, Uid(1)).unwrap();
    for (i, v) in edits {
        device.params[*i].value = device.params[*i].normalize(*v);
    }
    device.params.iter().map(|p| p.denormalize(p.value)).collect()
}

/// A block of `len` samples at `rate`, from sample `at` of a song playing at 120.
pub fn context(rate: f32, at: usize, len: usize) -> Context {
    let beats_per_sample = 2.0 / rate as f64;
    let beat = at as f64 * beats_per_sample;
    Context { sample_rate: rate, beat, position: beat, beats_per_sample, len, tempo: 120.0, playing: true, frame: at as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 }
}

/// How loud `hz` is in `x` (at `rate`), as the amplitude of a sine there.
pub fn level(x: &[f32], hz: f64, rate: f32) -> f64 {
    let (mut re, mut im, mut sum) = (0.0, 0.0, 0.0);
    for (i, v) in x.iter().enumerate() {
        let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / x.len() as f64).cos();
        let (sin, cos) = (std::f64::consts::TAU * hz * i as f64 / rate as f64).sin_cos();
        (re, im, sum) = (re + *v as f64 * w * cos, im + *v as f64 * w * sin, sum + w);
    }
    2.0 * re.hypot(im) / sum
}

/// The share of the energy below 20 kHz in `x`'s last 8192 samples (at `rate`) that is away from
/// `f0`'s harmonics, counting what is below half of `f0` (an offset, a hum) as away: what folded
/// back, or anything else that isn't the note.
pub fn folded(x: &[f32], f0: f32, rate: f32) -> f64 {
    let n = 8192;
    let window = |i: usize| {
        let t = std::f64::consts::TAU * i as f64 / n as f64;
        0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
    };
    let mut spectrum: Vec<Complex<f64>> = x[x.len() - n..].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * window(i), 0.0)).collect();
    FftPlanner::new().plan_fft_forward(n).process(&mut spectrum);
    let bin = rate / n as f32;
    let (mut on, mut off) = (0.0, 0.0);
    for (k, c) in spectrum[..n / 2].iter().enumerate() {
        let hz = k as f32 * bin;
        if hz > f0 * 0.5 && ((hz / f0).round() * f0 - hz).abs() < 6.0 * bin {
            on += c.norm_sqr();
        } else if hz < 20000.0 {
            off += c.norm_sqr();
        }
    }
    off / (on + off)
}

pub fn db(share: f64) -> f64 {
    10.0 * share.max(1e-20).log10()
}

/// The highest `x` reaches between its samples too: its spectrum zero-padded to eight times the
/// rate, so `x` should be a whole number of its periods (its length a power of two).
pub fn true_peak(x: &[f32]) -> f32 {
    let n = x.len();
    let mut s: Vec<Complex<f64>> = x.iter().map(|v| Complex::new(*v as f64, 0.0)).collect();
    FftPlanner::new().plan_fft_forward(n).process(&mut s);
    let m = n * 8;
    let mut up = vec![Complex::new(0.0, 0.0); m];
    up[..n / 2].copy_from_slice(&s[..n / 2]);
    up[m - n / 2..].copy_from_slice(&s[n / 2..]);
    FftPlanner::new().plan_fft_inverse(m).process(&mut up);
    up.iter().fold(0f64, |a, c| a.max(c.re.abs() / n as f64)) as f32
}

/// The left side of a song at 120 BPM with a kick on each of `beats` through `devices`, from its
/// start, `changed` first; with `looping`, that range of it over and over.
pub fn song(beats: &[f64], devices: Vec<Device>, looping: Option<(f64, f64)>, seconds: f64, changed: impl FnOnce(&mut Project, Uid)) -> Vec<f32> {
    let mut project = Project::empty();
    project.tempo = 120.0;
    let drums = project.add_track("Drums");
    let mut clip = project.new_clip(ClipKind::Midi, 0.0, 16.0);
    if let ClipContent::Midi(m) = &mut clip.content {
        for beat in beats {
            m.add(Note::new(36, *beat, 0.25, 1.0));
        }
    }
    let kick = Device::create("Kick Synth", project.new_id()).unwrap();
    let track = project.track_mut(drums).unwrap();
    track.clips.push(clip);
    track.devices = std::iter::once(kick).chain(devices).collect();
    project.loop_range = looping.unwrap_or((0.0, 16.0));
    changed(&mut project, drums);
    let snapshot = super::snapshot::build(&project, looping.is_some(), None, 48000.0, &mut HashSet::new(), None, None, &mut HashSet::new());
    let mut out = vec![0f32; (seconds * 48000.0) as usize * 2];
    super::offline::Offline::new(snapshot, 48000.0, 0.0).render(&mut out);
    out.into_iter().step_by(2).collect()
}

pub fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
}

/// The most `x` moves from one sample to the next.
pub fn roughest(x: &[f32]) -> f32 {
    x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
}
