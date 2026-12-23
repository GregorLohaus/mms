//! The Visualizer's picture: what of a sound it draws at a moment, and how `visual.wgsl` is told.
//!
//! What it draws is worked out from nothing but the sound up to that moment, never from what was drawn
//! before, so the preview and an export show the same at the same moment however many frames either
//! draws.

use std::sync::Arc;

use crate::audio::dsp::db_to_gain;
use crate::audio::heard::Heard;
use crate::model::{Device, ParamTarget, Track, visualizer as v};
use crate::ui::spectrum;

/// The most values the shader takes: a waveform's points.
const MOST: usize = 512;

/// Smoothing at its most lets what was loud fall from the top to the bottom in this many seconds.
const SLOWEST: f64 = 2.0;

/// The level a pulse is all the way out at, and how far under it it is all the way in, in dB.
const PULSE_TOP: f32 = -3.0;
const PULSE_RANGE: f32 = 42.0;
/// How long a pulse looks at the sound for, in seconds: half a cycle of 25 Hz, so a bass holds it still.
const PULSE_WINDOW: f64 = 0.02;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// A line through values from −1 to 1.
    Wave,
    /// Bars side by side, from 0 to 1 of the height.
    Bars,
    /// Bars around a circle.
    Circle,
    /// A disc as big as its one value.
    Pulse,
}

/// The Visualizer device at a moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Visual {
    pub shape: Shape,
    pub values: Arc<[f32]>,
    /// Its middle, in half pictures from the picture's, +y up.
    pub center: [f32; 2],
    /// As shares of the picture's width and height.
    pub size: [f32; 2],
    /// Clockwise, in radians.
    pub rotation: f32,
    /// From 0 to 1: of a bar's place, or of the thickest line.
    pub thickness: f32,
    pub mirror: bool,
    /// Its colour where the sound is quiet and where it is loud.
    pub colors: [[f32; 3]; 2],
    pub opacity: f32,
    /// Whether the picture it is drawn over still shows.
    pub keeps: bool,
}

/// What a Visualizer draws of the sound it hears now.
pub fn visual(track: &Track, d: &Device, beat: f64, heard: &Heard) -> Visual {
    let value = |index: usize| {
        let p = &d.params[index];
        p.denormalize(track.live_value(ParamTarget::Device { device: d.id, param: index }, beat).unwrap_or(p.value))
    };
    let color = |at: usize| [0, 1, 2].map(|k| value(at + k) / 255.0);
    let smooth = value(v::SMOOTH) as f64 / 100.0;
    let gain = value(v::GAIN);
    let bars = value(v::BARS).round() as usize;
    let mode = value(v::MODE).round() as usize;
    let (shape, values) = match mode {
        v::WAVEFORM => (Shape::Wave, wave(heard, d, value(v::TIME) as f64 / 1000.0, smooth, gain)),
        v::PULSE => (Shape::Pulse, vec![pulse(heard, d, fall(smooth), gain)]),
        _ => (if mode == v::CIRCLE { Shape::Circle } else { Shape::Bars }, spectrum_bars(heard, d, bars, [value(v::LOW), value(v::HIGH)], fall(smooth), gain)),
    };
    Visual {
        shape,
        values: values.into(),
        center: [value(v::X) / 100.0, value(v::Y) / 100.0],
        size: [value(v::WIDTH) / 100.0, value(v::HEIGHT) / 100.0],
        rotation: value(v::ROTATION).to_radians(),
        thickness: value(v::THICKNESS) / 100.0,
        mirror: value(v::MIRROR) >= 0.5,
        colors: [color(v::COLOR), color(v::COLOR_LOUD)],
        opacity: value(v::OPACITY) / 100.0,
        keeps: value(v::PICTURE).round() as usize != v::HIDE,
    }
}

/// How long smoothing lets what was loud take to fall all the way, in seconds: most of the knob for
/// the short ones.
fn fall(smooth: f64) -> f64 {
    smooth * smooth * SLOWEST
}

/// The last `seconds` of the sound as points from −1 to 1, starting where it comes up through zero so
/// a steady tone stands still. Smoothing leaves the finest of it out.
fn wave(heard: &Heard, d: &Device, seconds: f64, smooth: f64, gain: f32) -> Vec<f32> {
    let window = (seconds * heard.rate()).round().max(2.0) as usize;
    // Far enough back for a cycle of 40 Hz, or of what fits twice into what it shows.
    let search = (heard.rate() / 40.0).min(window as f64) as usize;
    let spacing = window as f64 / (MOST - 1) as f64;
    let wide = ((spacing * 0.5).max(smooth * smooth * window as f64 / 16.0)).round() as usize;
    let Some(samples) = heard.last(d.id, window + search + 2 * wide + 1, 0) else { return vec![0.0; 2] };
    // The mean over `wide` samples either side of each, by running sums.
    let mut sums = vec![0f64];
    for s in &samples {
        sums.push(sums[sums.len() - 1] + *s as f64);
    }
    let across = (2 * wide + 1) as f64;
    let eased: Vec<f32> = (0..samples.len() - 2 * wide).map(|i| ((sums[i + 2 * wide + 1] - sums[i]) / across) as f32).collect();
    let from = (1..=search).rev().find(|i| eased[i - 1] < 0.0 && eased[*i] >= 0.0).unwrap_or(search);
    let gain = db_to_gain(gain as f64) as f32;
    (0..MOST)
        .map(|k| {
            let at = from as f64 + k as f64 * spacing;
            let i = (at as usize).min(eased.len() - 1);
            let next = eased[(i + 1).min(eased.len() - 1)];
            ((eased[i] + (next - eased[i]) * (at - i as f64) as f32) * gain).clamp(-1.0, 1.0)
        })
        .collect()
}

/// How far each of `count` bands, evenly spaced to the ear between two frequencies, stands up, 0 to 1.
fn spectrum_bars(heard: &Heard, d: &Device, count: usize, [low, high]: [f32; 2], fall: f64, gain: f32) -> Vec<f32> {
    let count = count.clamp(1, v::MOST_BARS);
    let (low, high) = (low.min(high), high.max(low * 1.01));
    // As many looks into each band as it takes for none of it to go unseen: a level is measured
    // over a twelfth of an octave.
    let looks = ((high / low).log2() * 12.0 / count as f32).ceil().max(1.0) as usize;
    let all = count * looks;
    let freqs: Vec<f32> = (0..all).map(|k| low * (high / low).powf((k as f32 + 0.5) / all as f32)).collect();
    // The gain goes on the heights, as the levels are kept from picture to picture.
    let lift = gain / (spectrum::db_at(1.0) - spectrum::db_at(0.0));
    match heard.spectrum(d.id, &freqs, fall) {
        Some(heights) => heights.chunks(looks).map(|band| (band.iter().copied().fold(0f32, f32::max)).max(0.0)).map(|h| if h > 0.0 { (h + lift).clamp(0.0, 1.0) } else { 0.0 }).collect(),
        None => vec![0.0; count],
    }
}

/// How loud the sound is, 0 to 1, falling back over `fall` seconds.
fn pulse(heard: &Heard, d: &Device, fall: f64, gain: f32) -> f32 {
    let window = (PULSE_WINDOW * heard.rate()) as usize;
    let windows = (fall / PULSE_WINDOW).ceil() as usize + 1;
    let Some(samples) = heard.last(d.id, window * windows, 0) else { return 0.0 };
    let fallen = if fall > 0.0 { (PULSE_WINDOW / fall) as f32 } else { 1.0 };
    let height = |part: &[f32]| {
        let peak = part.iter().fold(0f32, |m, s| m.max(s.abs()));
        ((20.0 * peak.max(1e-9).log10() + gain - PULSE_TOP) / PULSE_RANGE + 1.0).clamp(0.0, 1.0)
    };
    samples.chunks(window).fold(0.0, |value: f32, part| (value - fallen).max(height(part)))
}

impl Visual {
    /// How thick its lines are in a picture `height` high: up to 40 pixels of a 1080-line one, the
    /// thin ones over most of the knob.
    pub fn line(&self, height: f32) -> f32 {
        (40.0 * self.thickness * self.thickness).max(1.0) * height / 1080.0
    }

    /// Its numbers for the shader, drawn into a picture `size` pixels big, coming cross-fading by
    /// `mix` and premultiplied or not.
    pub(super) fn uniform(&self, size: [u32; 2], mix: f32, premultiplied: bool) -> Vec<f32> {
        let (w, h) = (size[0] as f32, size[1] as f32);
        let flag = |on: bool| if on { 1.0 } else { 0.0 };
        let count = self.values.len().min(MOST);
        let half = [self.size[0] * w * 0.5, self.size[1] * h * 0.5];
        let (sin, cos) = self.rotation.sin_cos();
        let mut out = vec![self.shape as usize as f32, count as f32, mix, flag(premultiplied)];
        out.extend([w * 0.5 * (1.0 + self.center[0]), h * 0.5 * (1.0 - self.center[1]), half[0], half[1]]);
        out.extend([self.line(h), self.thickness, cos, sin]);
        out.extend([flag(self.mirror), flag(self.keeps), self.opacity.clamp(0.0, 1.0), (h / 1080.0).max(0.5)]);
        for color in self.colors {
            out.extend([color[0], color[1], color[2], 0.0]);
        }
        out.extend(&self.values[..count]);
        out.resize(24 + MOST, 0.0);
        out
    }
}
