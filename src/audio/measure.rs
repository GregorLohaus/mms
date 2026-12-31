//! Measures of a sound for the devices' tests, and voices to try them on.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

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

/// What `each` makes of every one of `items`, as many at a time as there are cores.
pub fn side_by_side<T: Sync, R: Send>(items: &[T], each: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let (next, made) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(1, |n| n.get()) {
            s.spawn(|| {
                while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let one = each(item);
                    made.lock().unwrap().push(one);
                }
            });
        }
    });
    made.into_inner().unwrap()
}

/// What `sampler` plays, its samples read.
pub fn zones_of(sampler: &crate::model::sampler::Sampler) -> Arc<super::sampler::Set> {
    let mut media = crate::media_cache::MediaCache::new(Arc::new(|| {}));
    while super::sampler::waiting(sampler, &mut media) > 0 {
        media.poll_audio();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    super::sampler::Set::new(Uid(1), sampler, &mut media)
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

/// A voice's pulses at `rate`, at the pitch `hz` has at each moment: a sawtooth of at most `most`
/// partials, its phase kept exactly, the lowest `first` times as loud; and its pitch at each sample.
pub fn sung(rate: f64, seconds: f64, hz: impl Fn(f64) -> f64, first: f64, most: usize) -> (Vec<f64>, Vec<f64>) {
    let n = (rate * seconds) as usize;
    let (mut phase, mut x, mut f) = (0.0f64, Vec::with_capacity(n), Vec::with_capacity(n));
    for i in 0..n {
        let freq = hz(i as f64 / rate);
        let harmonics = ((rate * 0.45) / freq).floor() as usize;
        // A sawtooth's partials: every harmonic, each as loud as 1/k.
        let v: f64 = (1..=harmonics.min(most)).map(|k| (k as f64 * phase).sin() / k as f64 * if k == 1 { first } else { 1.0 }).sum();
        x.push(v * 0.3);
        f.push(freq);
        phase += std::f64::consts::TAU * freq / rate;
    }
    (x, f)
}

/// The same through three formants (two-pole resonators at a vowel's F1–F3), as a voice's
/// throat and mouth shape its pulses, peaking at a half.
pub fn vowel(x: &[f64], rate: f64) -> Vec<f64> {
    let mut out = x.to_vec();
    for (f, bw) in [(700.0, 110.0), (1220.0, 120.0), (2600.0, 160.0)] {
        let r = (-std::f64::consts::PI * bw / rate).exp();
        let (a1, a2) = (2.0 * r * (std::f64::consts::TAU * f / rate).cos(), -r * r);
        let gain = 1.0 - r;
        let (mut y1, mut y2) = (0.0, 0.0);
        let input = out.clone();
        for (o, v) in out.iter_mut().zip(&input) {
            let y = gain * v + a1 * y1 + a2 * y2;
            (y2, y1) = (y1, y);
            *o = y;
        }
    }
    let peak = out.iter().fold(0f64, |m, v| m.max(v.abs()));
    out.iter().map(|v| v / peak * 0.5).collect()
}

/// An ess: noise between `low` and `high` Hz, 24 dB an octave either side, its RMS at 1.
pub fn hiss(rate: f64, seconds: f64, low: f64, high: f64, seed: u32) -> Vec<f64> {
    use super::dsp::Biquad;
    let mut filters = [Biquad::default(); 4];
    for (filter, q) in filters.chunks_mut(2).zip([0.541, 1.307]) {
        filter[0].highpass_q(low, q, rate);
        filter[1].lowpass_q(high, q, rate);
    }
    let mut state = seed;
    let settle = (rate * 0.02) as usize;
    let x: Vec<f64> = (0..settle + (rate * seconds) as usize).map(|_| filters.iter_mut().fold(super::dsp::white(&mut state), |x, f| f.run(x, 0))).skip(settle).collect();
    let rms = (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt();
    x.iter().map(|v| v / rms).collect()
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
    let snapshot = super::snapshot::build(&project, looping.is_some(), None, 48000.0, &mut Default::default(), None, None, &mut HashSet::new());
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
