//! The Drum Synth: one drum, from a tuned tone, filtered noise, the metal of six square waves and a
//! click, each falling over its own decay. The tone and the click sound in the middle; Width spreads
//! the noise and the metal, each side its own.

use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use super::dsp::{Block, Context, Glides, Instrument, NoteOn, db_to_gain, param, white};
use super::kick::{amp_at, sweep_at};
use super::synth::{Level, band_limited_square, square_level};
use crate::audio_data::AudioBuffer;
use crate::model::drum;

const VOICES: usize = 8;
/// How long a choked or stolen hit takes to fade out.
const FADE: f64 = 0.004;
/// The attack of every part, just long enough not to click.
const ATTACK: f64 = 0.0003;
/// How the parts fall: quickly at first, then a tail.
const CURVE: f64 = 0.45;
/// The six square waves of the metal, as ratios of its pitch: the 808's.
const METAL: [f64; 6] = [1.0, 1.4826, 1.8004, 2.5459, 2.6303, 3.8968];
/// How far apart the two sides' metal is tuned at full width, as a fraction of its pitch.
const METAL_SPREAD: f64 = 0.006;

#[derive(Clone, Copy)]
struct Settings {
    tune: f64,
    key_track: f64,
    tone_level: f64,
    pitch: f64,
    triangle: bool,
    overtone: f64,
    overtone_level: f64,
    sweep: f64,
    sweep_time: f64,
    tone_decay: f64,
    noise_level: f64,
    noise_filter: usize,
    noise_cutoff: f64,
    noise_k: f64,
    noise_decay: f64,
    bursts: usize,
    burst_gap: f64,
    metal_level: f64,
    metal_pitch: f64,
    metal_tone: f64,
    metal_decay: f64,
    click_tone: f64,
    width: f64,
    choke: bool,
    gate: bool,
    release: f64,
    velocity: f64,
}

impl Settings {
    fn read(params: &[f32]) -> Self {
        let p = |i: usize, fallback: f64| param(params, i, fallback);
        let length = p(drum::LENGTH, 100.0) / 100.0;
        let ms = |i: usize, fallback: f64| p(i, fallback).max(1.0) / 1000.0;
        Self {
            tune: p(drum::TUNE, 0.0),
            key_track: p(drum::KEY_TRACK, 0.0) / 100.0,
            tone_level: p(drum::TONE_LEVEL, 65.0) / 100.0,
            pitch: p(drum::PITCH, 185.0),
            triangle: p(drum::WAVE, 0.0) >= 0.5,
            overtone: p(drum::OVERTONE, 1.65),
            overtone_level: p(drum::OVERTONE_LEVEL, 35.0) / 100.0,
            sweep: p(drum::SWEEP, 5.0),
            sweep_time: ms(drum::SWEEP_TIME, 25.0),
            tone_decay: ms(drum::TONE_DECAY, 140.0) * length,
            noise_level: p(drum::NOISE_LEVEL, 70.0) / 100.0,
            noise_filter: p(drum::NOISE_FILTER, 2.0).round() as usize,
            noise_cutoff: p(drum::NOISE_CUTOFF, 1800.0),
            noise_k: 2.0 - 1.9 * (p(drum::NOISE_RESO, 10.0) / 100.0).clamp(0.0, 1.0),
            noise_decay: ms(drum::NOISE_DECAY, 200.0) * length,
            bursts: p(drum::BURSTS, 1.0).round().clamp(1.0, 5.0) as usize,
            burst_gap: ms(drum::BURST_GAP, 10.0),
            metal_level: p(drum::METAL_LEVEL, 0.0) / 100.0,
            metal_pitch: p(drum::METAL_PITCH, 320.0),
            metal_tone: p(drum::METAL_TONE, 7500.0),
            metal_decay: ms(drum::METAL_DECAY, 300.0) * length,
            click_tone: p(drum::CLICK_TONE, 6000.0),
            width: p(drum::WIDTH, 30.0) / 100.0,
            choke: p(drum::CHOKE, 0.0) >= 0.5,
            gate: p(drum::GATE, 0.0) >= 0.5,
            release: ms(drum::RELEASE, 40.0),
            velocity: p(drum::VELOCITY, 70.0) / 100.0,
        }
    }

    /// How long a hit lasts, its gate aside.
    fn length(&self) -> f64 {
        let noise = if self.noise_level > 0.0 { self.lead() + self.noise_decay } else { 0.0 };
        let tone = if self.tone_level > 0.0 { self.tone_decay } else { 0.0 };
        let metal = if self.metal_level > 0.0 { self.metal_decay } else { 0.0 };
        ATTACK + tone.max(noise).max(metal).max(0.01)
    }

    /// The time the bursts before the last take.
    fn lead(&self) -> f64 {
        (self.bursts - 1) as f64 * self.burst_gap
    }

    fn tone_env(&self, t: f64) -> f64 {
        amp_at(t, ATTACK, 0.0, self.tone_decay, CURVE)
    }

    /// The noise's level: a short burst each gap, then the last one falling over the decay.
    fn noise_env(&self, t: f64) -> f64 {
        let lead = self.lead();
        if t < lead {
            let local = t % self.burst_gap;
            return amp_at(local, ATTACK, 0.0, self.burst_gap * 0.8, 0.6);
        }
        amp_at(t - lead, ATTACK, 0.0, self.noise_decay, CURVE)
    }

    fn metal_env(&self, t: f64) -> f64 {
        amp_at(t, ATTACK, 0.0, self.metal_decay, CURVE)
    }
}

/// The level of each part `t` seconds into a hit, as the editor draws them: tone, noise, metal.
pub fn envelopes(params: &[f32], t: f32) -> [f32; 3] {
    let s = Settings::read(params);
    let t = t as f64;
    [s.tone_env(t) * s.tone_level, s.noise_env(t) * s.noise_level, s.metal_env(t) * s.metal_level].map(|e| e as f32)
}

/// How long a hit lasts, its gate aside.
pub fn length(params: &[f32]) -> f32 {
    Settings::read(params).length() as f32
}

/// A state-variable filter giving low-, band- and high-pass at once.
#[derive(Clone, Copy, Default)]
struct Svf {
    s1: f64,
    s2: f64,
}

impl Svf {
    fn run(&mut self, x: f64, g: f64, k: f64) -> [f64; 3] {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = x - self.s2;
        let v1 = a1 * self.s1 + a2 * v3;
        let v2 = self.s2 + a2 * self.s1 + a3 * v3;
        self.s1 = 2.0 * v1 - self.s1;
        self.s2 = 2.0 * v2 - self.s2;
        [v2, v1, x - k * v1 - v2]
    }
}

fn coefficient(freq: f64, rate: f64) -> f64 {
    (PI * freq.clamp(20.0, rate * 0.45) / rate).tan()
}

#[derive(Clone, Copy, Default)]
struct Voice {
    active: bool,
    age: u64,
    pitch: u8,
    t: f64,
    gain: f64,
    /// What the note does to every frequency, from the tune and the key tracking.
    scale: f64,
    /// The beat its note ends at, for the gate; infinite for a held note.
    end: f64,
    /// 1 until the gate closes, then falling to 0 over the release.
    gate: f64,
    closing: bool,
    /// 1 until choked or stolen, then falling to 0.
    fade: f64,
    fading: bool,
    tone: [f64; 2],
    /// The metal's squares and filters, and the noise's filter, for each side.
    metal: [[f64; 6]; 2],
    noise_filter: [Svf; 2],
    metal_filter: [[Svf; 3]; 2],
    /// The noise both sides share, and the noise that sets them apart, from its note.
    noise: [u32; 2],
}

pub struct DrumSynth {
    voices: [Voice; VOICES],
    counter: u64,
    glides: Glides,
}

impl DrumSynth {
    pub fn new() -> Self {
        Self { voices: [Voice::default(); VOICES], counter: 0, glides: Glides::new() }
    }
}

fn wave(phase: f64, triangle: bool) -> f64 {
    if triangle { super::synth::triangle(phase) } else { (TAU * phase).sin() }
}

impl Instrument for DrumSynth {
    fn note_on(&mut self, note: NoteOn, params: &[f32]) {
        if note.is_off() {
            for v in self.voices.iter_mut().filter(|v| v.active && v.pitch == note.pitch && v.end.is_infinite()) {
                v.closing = true;
            }
            return;
        }
        let s = Settings::read(params);
        if s.choke {
            for v in self.voices.iter_mut().filter(|v| v.active) {
                v.fading = true;
            }
        }
        let slot = match self.voices.iter().position(|v| !v.active) {
            Some(slot) => slot,
            None => self.voices.iter().enumerate().min_by_key(|(_, v)| v.age).map_or(0, |(i, _)| i),
        };
        self.counter += 1;
        let semis = s.tune + s.key_track * (note.pitch as f64 - drum::ROOT as f64);
        self.voices[slot] = Voice {
            active: true,
            age: self.counter,
            pitch: note.pitch,
            gain: 1.0 - s.velocity + s.velocity * note.velocity as f64,
            scale: 2f64.powf(semis / 12.0),
            end: note.end,
            gate: 1.0,
            fade: 1.0,
            noise: {
                let seed = super::dsp::note_seed(&note);
                [seed, seed.rotate_left(16) ^ 0x8765_4321 | 1]
            },
            ..Voice::default()
        };
    }

    fn release_all(&mut self) {
        for v in &mut self.voices {
            v.closing = true;
        }
    }

    fn choke(&mut self) {
        for v in &mut self.voices {
            v.fading = true;
        }
    }

    fn release_timed(&mut self) {
        for v in self.voices.iter_mut().filter(|v| v.end.is_finite()) {
            v.closing = true;
        }
    }

    fn kill_all(&mut self) {
        for v in &mut self.voices {
            v.active = false;
        }
    }

    fn render(&mut self, ctx: &Context, params: &[f32], _samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let s = Settings::read(params);
        let rate = ctx.sample_rate as f64;
        let dt = 1.0 / rate;
        let length = s.length();
        // The levels and drive glide from where they were; a part sounds while its level is up at
        // either end of the block.
        let knobs = self.glides.begin(params, ctx.len);
        let level_at = |index: usize, i: usize, fallback: f64| knobs.at(index, i, fallback) / 100.0;
        let sounds = |index: usize, fallback: f64| level_at(index, 0, fallback) > 0.0 || param(params, index, fallback) > 0.0;
        let (tone_on, noise_on, metal_on, click_on) = (sounds(drum::TONE_LEVEL, 65.0), sounds(drum::NOISE_LEVEL, 70.0), sounds(drum::METAL_LEVEL, 0.0), sounds(drum::CLICK_LEVEL, 35.0));
        for k in 0..VOICES {
            if !self.voices[k].active {
                continue;
            }
            if s.gate && ctx.beat >= self.voices[k].end {
                self.voices[k].closing = true;
            }
            let mut v = self.voices[k];
            let noise_g = coefficient(s.noise_cutoff * v.scale, rate);
            let metal_g = coefficient(s.metal_tone * v.scale, rate);
            // The metal is a band from its tone up: the squares' highest partials are left out.
            let metal_top = coefficient(s.metal_tone * v.scale * 2.5, rate);
            // The noise on each side: what they share and, by the width, what sets them apart, at
            // the level one alone has.
            let spread = 1.0 / (1.0 + s.width * s.width).sqrt();
            // Each side's six squares: how far each moves a sample, and the band-limited table it
            // reads, so their upper partials don't fold back into inharmonic ones that move with
            // the sample rate.
            let squares: [[(f64, Level); 6]; 2] = std::array::from_fn(|side| {
                let sign = if side == 0 { -1.0 } else { 1.0 };
                let pitch = s.metal_pitch * v.scale * (1.0 + sign * METAL_SPREAD * s.width);
                METAL.map(|ratio| (pitch * ratio * dt, square_level(pitch * ratio, rate)))
            });
            for i in 0..ctx.len {
                let t = v.t;
                let mut x = 0.0;
                let mut sides = [0.0f64; 2];
                if tone_on {
                    let freq = s.pitch * v.scale * 2f64.powf(s.sweep * sweep_at(t, s.sweep_time, 0.4) / 12.0);
                    v.tone[0] = (v.tone[0] + freq * dt).fract();
                    v.tone[1] = (v.tone[1] + freq * s.overtone * dt).fract();
                    let env = s.tone_env(t);
                    // The overtone dies away before the body.
                    let body = wave(v.tone[0], s.triangle) + s.overtone_level * wave(v.tone[1], s.triangle) * env;
                    x += body / (1.0 + s.overtone_level) * env * level_at(drum::TONE_LEVEL, i, 65.0);
                }
                if noise_on {
                    let (shared, apart) = (white(&mut v.noise[0]), white(&mut v.noise[1]) * s.width);
                    let env = s.noise_env(t) * level_at(drum::NOISE_LEVEL, i, 70.0) * spread;
                    for (side, sign) in [1.0, -1.0].into_iter().enumerate() {
                        let filtered = v.noise_filter[side].run(shared + sign * apart, noise_g, s.noise_k)[s.noise_filter.min(2)];
                        // A band-pass passes less of the noise the narrower it is.
                        let filtered = if s.noise_filter == 1 { filtered * (1.0 + s.noise_k) } else { filtered };
                        sides[side] += filtered * env;
                    }
                }
                if metal_on {
                    let env = s.metal_env(t) * level_at(drum::METAL_LEVEL, i, 0.0);
                    for side in 0..2 {
                        let mut sum = 0.0;
                        for (phase, (step, level)) in v.metal[side].iter_mut().zip(squares[side]) {
                            *phase = (*phase + step).fract();
                            sum += band_limited_square(*phase, level);
                        }
                        let filters = &mut v.metal_filter[side];
                        let high = filters[0].run(sum / 6.0, metal_g, 1.2)[2];
                        let high = filters[1].run(high, metal_g, 1.2)[2];
                        let band = filters[2].run(high, metal_top, 1.4)[0];
                        sides[side] += band * 2.2 * env;
                    }
                }
                if click_on {
                    let n = t * s.click_tone * v.scale.sqrt();
                    if n < 1.0 {
                        x += (1.0 - n) * (PI * n * 2.0).cos() * level_at(drum::CLICK_LEVEL, i, 35.0);
                    }
                }
                if v.closing {
                    v.gate -= dt / s.release;
                }
                if v.fading {
                    v.fade -= dt / FADE;
                }
                let drive = 1.0 + level_at(drum::DRIVE, i, 20.0).powi(2) * 6.0;
                let level = db_to_gain(knobs.at(drum::OUTPUT, i, 0.0)) * 0.8 / drive.tanh() * v.gate.max(0.0) * v.fade.max(0.0);
                out.l[i] += (((x + sides[0]) * v.gain * drive).tanh() * level) as f32;
                out.r[i] += (((x + sides[1]) * v.gain * drive).tanh() * level) as f32;
                v.t += dt;
                if v.t > length || v.gate <= 0.0 || v.fade <= 0.0 {
                    v.active = false;
                    break;
                }
            }
            self.voices[k] = v;
        }
    }
}

/// One hit of the drum at its own pitch, for the editor to draw.
pub fn preview(params: &[f32], seconds: f32, rate: f32) -> Vec<f32> {
    let mut synth = DrumSynth::new();
    synth.note_on(NoteOn::held(drum::ROOT, 1.0), params);
    let mut out = Vec::new();
    let blocks = (seconds * rate / super::dsp::SLICE as f32).ceil() as u64;
    for frame in 0..blocks {
        let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: super::dsp::SLICE, tempo: 120.0, playing: true, frame: frame * super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample: 4 };
        let mut block = Block::default();
        synth.render(&ctx, params, &[], &mut block);
        out.extend_from_slice(&block.l);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    const RATE: f32 = 48000.0;

    fn preset(name: &str) -> Vec<f32> {
        let mut device = crate::model::Device::create("Drum Synth", crate::model::Uid(1)).unwrap();
        crate::presets::built_in("Drum Synth").into_iter().find(|p| p.name == name).unwrap().apply(&mut device);
        device.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    /// The centre of mass of the power in `x`'s spectrum, in Hz.
    fn centroid(x: &[f32]) -> f32 {
        let n = x.len().min(2048);
        let (mut weighted, mut total) = (0.0, 0.0);
        for bin in 1..n / 2 {
            let (mut re, mut im) = (0.0f32, 0.0f32);
            for (i, v) in x[..n].iter().enumerate() {
                let w = 0.5 - 0.5 * (TAU * i as f32 / n as f32).cos();
                let a = TAU * bin as f32 * i as f32 / n as f32;
                re += v * w * a.cos();
                im += v * w * a.sin();
            }
            let m = re * re + im * im;
            weighted += m * bin as f32 * RATE / n as f32;
            total += m;
        }
        weighted / total.max(1e-9)
    }

    fn at(seconds: f32) -> usize {
        (seconds * RATE) as usize
    }

    /// The metal alone at `rate`: its energy between 1 and 16 kHz, and the share of that away from
    /// its squares' partials (what folded back).
    fn metal_at(params: &[f32], rate: f32) -> (f64, f64) {
        use rustfft::FftPlanner;
        use rustfft::num_complex::Complex;
        let n = (16384.0 * rate / RATE) as usize;
        let hit = preview(params, n as f32 / rate + 0.05, rate);
        let window = |i: usize| 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos();
        let mut spectrum: Vec<Complex<f64>> = hit[hit.len() - n..].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * window(i), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut spectrum);
        let bin = rate as f64 / n as f64;
        let pitch = params[drum::METAL_PITCH] as f64;
        let (mut on, mut off) = (0.0, 0.0);
        for (k, c) in spectrum[..n / 2].iter().enumerate() {
            let hz = k as f64 * bin;
            if !(1000.0..16000.0).contains(&hz) {
                continue;
            }
            let partial = METAL.iter().any(|r| {
                let f = pitch * *r as f64;
                ((((hz / f - 1.0) / 2.0).round().max(0.0) * 2.0 + 1.0) * f - hz).abs() < 5.0 * bin
            });
            let e = c.norm_sqr() / (n * n) as f64;
            if partial { on += e } else { off += e }
        }
        (on + off, off / (on + off))
    }

    #[test]
    fn the_metal_folds_nothing_back_and_sounds_alike_at_any_rate() {
        let mut device = crate::model::Device::create("Drum Synth", crate::model::Uid(1)).unwrap();
        for (i, v) in [(drum::TONE_LEVEL, 0.0), (drum::NOISE_LEVEL, 0.0), (drum::CLICK_LEVEL, 0.0), (drum::METAL_LEVEL, 100.0), (drum::DRIVE, 0.0), (drum::WIDTH, 0.0), (drum::METAL_DECAY, 2000.0)] {
            device.params[i].value = device.params[i].normalize(v);
        }
        let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        let (low, folded) = metal_at(&params, 48000.0);
        let (high, _) = metal_at(&params, 96000.0);
        // Squares that jump between samples left 13% of the band folded back at 48 kHz (−8.7 dB).
        assert!(folded < 1e-3, "{:.1} dB of the band folded back", 10.0 * folded.log10());
        let apart = 10.0 * (low / high).log10();
        assert!(apart.abs() < 0.3, "48 kHz against 96 kHz: {apart:.2} dB");
    }

    #[test]
    fn the_presets_sound_like_what_they_are_named() {
        for name in ["Snare", "Hi-Hat", "Tom", "Cymbal", "Clap"] {
            let out = preview(&preset(name), 2.5, RATE);
            let peak = out.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.0), "{name} clips");
            assert!(peak > 0.3, "{name} is too quiet: {peak}");
        }
        let bright = |name: &str| centroid(&preview(&preset(name), 0.05, RATE)[at(0.005)..]);
        // Where the power of each sits, roughly where a real one's does.
        for (name, low, high) in [("Tom", 80.0, 400.0), ("Clap", 1500.0, 4000.0), ("Snare", 2500.0, 6000.0), ("Cymbal", 5000.0, 11000.0), ("Hi-Hat", 7000.0, 13000.0)] {
            let b = bright(name);
            assert!(b > low && b < high, "{name} centres at {b} Hz, not {low} to {high}");
        }
        let cymbal = preview(&preset("Cymbal"), 2.5, RATE);
        assert!(rms(&cymbal[at(1.0)..at(1.2)]) > 0.02, "a cymbal rings on");
        let tom = preview(&preset("Tom"), 1.0, RATE);
        assert!(rms(&tom[at(0.6)..]) < 1e-3, "a tom is done by then");
    }

    fn hit(params: &[f32], notes: &[(f32, NoteOn)], seconds: f32) -> Vec<f32> {
        let mut synth = DrumSynth::new();
        let mut out = Vec::new();
        let tempo = 120.0;
        let blocks = (seconds * RATE / super::super::dsp::SLICE as f32).ceil() as u64;
        for frame in 0..blocks {
            let time = frame as f32 * super::super::dsp::SLICE as f32 / RATE;
            let beat = time as f64 * tempo / 60.0;
            for (_, n) in notes.iter().filter(|(t, _)| *t >= time && *t < time + super::super::dsp::SLICE as f32 / RATE) {
                synth.note_on(*n, params);
            }
            let ctx = Context { sample_rate: RATE, beat, position: beat, beats_per_sample: tempo / 60.0 / RATE as f64, len: super::super::dsp::SLICE, tempo, playing: true, frame: frame * super::super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample: 4 };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        out
    }

    /// Both sides of one hit.
    fn sides(params: &[f32], seconds: f32) -> (Vec<f32>, Vec<f32>) {
        let mut synth = DrumSynth::new();
        synth.note_on(NoteOn::held(drum::ROOT, 1.0), params);
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for frame in 0..(seconds * RATE / super::super::dsp::SLICE as f32) as u64 {
            let ctx = Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: super::super::dsp::SLICE, tempo: 120.0, playing: true, frame: frame * super::super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample: 4 };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            l.extend_from_slice(&block.l);
            r.extend_from_slice(&block.r);
        }
        (l, r)
    }

    #[test]
    fn width_spreads_the_noise_and_metal_and_leaves_the_tone_in_the_middle() {
        let with = |name: &str, edits: &[(usize, f32)]| {
            let mut params = preset(name);
            for (i, v) in edits {
                params[*i] = *v;
            }
            params
        };
        let correlation = |(l, r): (Vec<f32>, Vec<f32>)| {
            let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (*x * *y) as f64).sum::<f64>();
            (dot(&l, &r) / (dot(&l, &l) * dot(&r, &r)).sqrt().max(1e-12)) as f32
        };
        let (l, r) = sides(&with("Hi-Hat", &[(drum::WIDTH, 0.0)]), 0.3);
        assert_eq!(l, r, "no width, no difference");
        for name in ["Hi-Hat", "Cymbal", "Clap"] {
            let c = correlation(sides(&with(name, &[(drum::WIDTH, 100.0)]), 0.3));
            assert!(c < 0.6, "{name} spreads: {c}");
        }
        let (l, r) = sides(&with("Tom", &[(drum::WIDTH, 100.0), (drum::NOISE_LEVEL, 0.0)]), 0.3);
        assert_eq!(l, r, "the tone and click stay in the middle");
    }

    fn crossings(x: &[f32]) -> f32 {
        x.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f32 / (x.len() as f32 / RATE)
    }

    #[test]
    fn a_tom_follows_the_keys_and_others_do_not() {
        let tom = preset("Tom");
        let body = |pitch: u8| crossings(&hit(&tom, &[(0.0, NoteOn::held(pitch, 1.0))], 0.4)[at(0.15)..at(0.35)]);
        let (root, octave_down) = (body(60), body(48));
        assert!((root - 140.0).abs() < 8.0, "C3 plays the tom at its pitch: {root}");
        assert!((octave_down - 70.0).abs() < 6.0, "an octave down: {octave_down}");
        // Without key tracking every note plays the same drum: its tone exactly, its noise (drawn
        // from the note) as loud.
        let mut snare = preset("Snare");
        let noise = snare[drum::NOISE_LEVEL];
        snare[drum::NOISE_LEVEL] = 0.0;
        let a = hit(&snare, &[(0.0, NoteOn::held(40, 1.0))], 0.1);
        let b = hit(&snare, &[(0.0, NoteOn::held(72, 1.0))], 0.1);
        assert_eq!(a, b, "the tone");
        snare[drum::NOISE_LEVEL] = noise;
        let a = rms(&hit(&snare, &[(0.0, NoteOn::held(40, 1.0))], 0.1));
        let b = rms(&hit(&snare, &[(0.0, NoteOn::held(72, 1.0))], 0.1));
        assert!((a / b - 1.0).abs() < 0.05, "the noise: {a} against {b}");
    }

    #[test]
    fn a_clap_comes_in_bursts() {
        let out = preview(&preset("Clap"), 0.1, RATE);
        // The level in each millisecond: the bursts rise and fall before the tail.
        let ms: Vec<f32> = out.chunks(48).map(rms).collect();
        let peaks = (1..40).filter(|&i| ms[i] > ms[i - 1] && ms[i] >= ms[i + 1] && ms[i] > 0.05).count();
        assert!(peaks >= 3, "bursts: {peaks} in {:?}", &ms[..40]);
    }

    #[test]
    fn a_gated_hat_is_closed_by_short_notes_and_choked_by_the_next() {
        let hat = preset("Hi-Hat");
        // At 120 bpm a beat is half a second.
        let note = |length_beats: f64| NoteOn { pitch: 42, velocity: 1.0, beat: 0.0, end: length_beats, channel: 0 };
        let closed = hit(&hat, &[(0.0, note(0.1))], 0.5);
        let open = hit(&hat, &[(0.0, note(1.0))], 0.5);
        assert!(rms(&closed[at(0.2)..at(0.3)]) < 1e-4, "a short note closes the hat");
        assert!(rms(&open[at(0.2)..at(0.3)]) > 0.01, "a long one lets it ring");
        let choked = hit(&hat, &[(0.0, note(1.0)), (0.1, NoteOn { beat: 0.2, ..note(1.0) })], 0.2);
        let mut synth_voices = DrumSynth::new();
        synth_voices.note_on(note(1.0), &hat);
        synth_voices.note_on(note(1.0), &hat);
        assert_eq!(synth_voices.voices.iter().filter(|v| v.active && !v.fading).count(), 1, "the next hit chokes the last");
        assert!(choked.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
        let cymbal = preset("Cymbal");
        let mut ringing = DrumSynth::new();
        ringing.note_on(NoteOn::held(49, 1.0), &cymbal);
        ringing.note_on(NoteOn::held(49, 1.0), &cymbal);
        assert_eq!(ringing.voices.iter().filter(|v| v.active && !v.fading).count(), 2, "without choke hits ring over each other");
    }
}
