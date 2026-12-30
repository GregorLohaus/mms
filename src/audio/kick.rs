//! The Kick Synth: a sine body whose pitch sweeps down (in two stages) under an attack-hold-decay
//! envelope, a knock (a second oscillator at a ratio of the body, dying sooner, bending the body's
//! wave), a click (noise, an impulse, a tok, a zap or a sample), through a drive, a punch, a crush,
//! a tone and a low cut, with a rumble (a dark feedback tail) that makes way for each hit. Velocity moves more than the
//! level, every hit can wander a little, a note's length can gate a long kick, and a key-tracked
//! kick slides into a note played over it.

use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use super::dsp::{Biquad, Block, Context, Glides, Instrument, NoteOn, db_to_gain, param, white};
use super::stereo;
use crate::audio_data::AudioBuffer;
use crate::model::kick;

/// How long a hit another cuts off takes to fade, in seconds.
const FADE: f64 = 0.003;
/// How long the end of a decay is eased out over, in seconds: one that falls late (a curve below 0)
/// is still loud there, and stopping dead it clicks.
const EASE: f64 = 0.004;
/// The drive and the shape below which their shapers are mixed in, so leaving 0 doesn't step.
const SHAPED_IN: f64 = 0.1;
/// How far the knock moves the body's phase at full Knock FM, in turns; how much the punch adds
/// at full and how long it lasts; how far full Variation wanders in cents, dB (only down) and the
/// click's level; how much a silent hit's decay shortens at full Vel Decay.
const KNOCK_FM: f64 = 0.4;
const PUNCH: f64 = 1.5;
const PUNCH_T: f64 = 0.015;
const VARY_CENTS: f64 = 30.0;
const VARY_DB: f64 = 3.0;
const VARY_CLICK: f64 = 0.3;
const VEL_DECAY: f64 = 0.7;
/// The rumble: four delays this long in seconds, how hard the loop is rounded off, and how loud it
/// is at full. What the width puts between the sides is a second one, its delays this much longer,
/// this loud at full, and only what is above this many hertz of it: the low end stays in the middle.
const RUMBLE_LINES: [f64; 4] = [0.0531, 0.0673, 0.0797, 0.0971];
const RUMBLE_SOFT: f64 = 2.0;
const RUMBLE_APART: f64 = 1.07;
const RUMBLE_SIDES: f64 = 0.7;
const RUMBLE_SIDES_FROM: f64 = 120.0;
const RUMBLE: f64 = 1.0;
/// How far a hit at its loudest takes the rumble down, and how fast that follows it, in seconds.
const RUMBLE_DUCK: f64 = 0.85;
const RUMBLE_DUCK_T: f64 = 0.004;
/// The rate the noise click's level and the crush's steps are set at: white noise spreads thinner at
/// a higher one, and a step takes more of its samples.
const SET_AT: f64 = 48000.0;
/// The most keys held at once, for the glide.
const HELD: usize = 32;

#[derive(Clone, Copy)]
struct Settings {
    click: usize,
    click_decay: f64,
    click_tone: f64,
    pitch: f64,
    key_track: bool,
    sweep: f64,
    sweep_time: f64,
    sweep_curve: f64,
    attack: f64,
    hold: f64,
    decay: f64,
    curve: f64,
    drive_mode: usize,
    crush: f64,
    velocity: f64,
    bend: f64,
    bend_time: f64,
    knock_level: f64,
    knock_ratio: f64,
    knock_decay: f64,
    knock_fm: f64,
    vel_sweep: f64,
    vel_click: f64,
    vel_drive: f64,
    vel_decay: f64,
    variation: f64,
    gate: bool,
    release: f64,
    glide: f64,
    rumble_level: f64,
    rumble_decay: f64,
    rumble_tone: f64,
    punch: f64,
    low_cut: f64,
    width: f64,
}

impl Settings {
    fn read(params: &[f32]) -> Self {
        let p = |i: usize, fallback: f64| param(params, i, fallback);
        let share = |i: usize, fallback: f64| (p(i, fallback) / 100.0).clamp(0.0, 1.0);
        Self {
            click: p(kick::CLICK_TYPE, 1.0).round() as usize,
            click_decay: p(kick::CLICK_DECAY, 12.0).max(0.5) / 1000.0,
            click_tone: p(kick::CLICK_TONE, 4000.0),
            pitch: p(kick::PITCH, 48.0),
            key_track: p(kick::KEY_TRACK, 0.0) >= 0.5,
            sweep: p(kick::SWEEP, 30.0),
            sweep_time: p(kick::SWEEP_TIME, 45.0).max(0.5) / 1000.0,
            sweep_curve: p(kick::SWEEP_CURVE, 40.0) / 100.0,
            attack: p(kick::ATTACK, 0.5) / 1000.0,
            hold: p(kick::HOLD, 40.0) / 1000.0,
            decay: p(kick::DECAY, 380.0).max(1.0) / 1000.0,
            curve: p(kick::CURVE, 30.0) / 100.0,
            drive_mode: p(kick::DRIVE_MODE, 0.0).round() as usize,
            crush: p(kick::CRUSH, 0.0) / 100.0,
            velocity: p(kick::VELOCITY, 60.0) / 100.0,
            bend: p(kick::BEND, 0.0),
            bend_time: p(kick::BEND_TIME, 150.0).max(1.0) / 1000.0,
            knock_level: share(kick::KNOCK_LEVEL, 0.0),
            knock_ratio: p(kick::KNOCK_RATIO, 2.5).max(1.0),
            knock_decay: p(kick::KNOCK_DECAY, 30.0).max(1.0) / 1000.0,
            knock_fm: share(kick::KNOCK_FM, 0.0) * KNOCK_FM,
            vel_sweep: share(kick::VEL_SWEEP, 0.0),
            vel_click: share(kick::VEL_CLICK, 0.0),
            vel_drive: share(kick::VEL_DRIVE, 0.0),
            vel_decay: share(kick::VEL_DECAY, 0.0),
            variation: share(kick::VARIATION, 0.0),
            gate: p(kick::GATE, 0.0) >= 0.5,
            release: p(kick::RELEASE, 60.0).max(1.0) / 1000.0,
            glide: p(kick::GLIDE, 0.0) / 1000.0,
            rumble_level: share(kick::RUMBLE_LEVEL, 0.0),
            rumble_decay: p(kick::RUMBLE_DECAY, 400.0).max(10.0) / 1000.0,
            rumble_tone: p(kick::RUMBLE_TONE, 250.0),
            punch: share(kick::PUNCH, 0.0),
            low_cut: p(kick::LOW_CUT, 10.0),
            width: share(kick::WIDTH, 0.0),
        }
    }
}

pub fn amp_at(t: f64, attack: f64, hold: f64, decay: f64, curve: f64) -> f64 {
    if t < attack {
        return t / attack.max(1e-6);
    }
    let t = t - attack;
    if t < hold {
        return 1.0;
    }
    let x = (t - hold) / decay.max(1e-6);
    if x >= 1.0 {
        return 0.0;
    }
    let left = 1.0 - x;
    left.powf(2f64.powf(curve.clamp(-1.0, 1.0) * 3.0)) * ease(left * decay / EASE.min(decay * 0.5))
}

/// From 0 to 1 with no corner at either end.
fn ease(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

pub fn sweep_at(t: f64, time: f64, curve: f64) -> f64 {
    let x = (t / time.max(1e-6)).min(1.0);
    (1.0 - x).powf(2f64.powf(curve.clamp(-1.0, 1.0) * 3.0))
}

/// The pitch's rise over its base, in semitones, `t` into a hit: the sweep over the bend.
pub fn pitch_at(t: f64, sweep: f64, sweep_time: f64, sweep_curve: f64, bend: f64, bend_time: f64) -> f64 {
    sweep * sweep_at(t, sweep_time, sweep_curve) + bend * sweep_at(t, bend_time, 0.6)
}

#[derive(Clone, Copy, Default)]
struct Voice {
    active: bool,
    t: f64,
    gain: f64,
    /// The body's pitch at rest, and the one it slides to at this many semitones a second.
    base: f64,
    target: f64,
    slide: f64,
    note: u8,
    /// The beat its note ends at; infinite while held.
    end: f64,
    /// Whether it ends with its note.
    gated: bool,
    /// 1 until the gate closes, then falling to 0 over the release.
    gate: f64,
    closing: bool,
    phase: f64,
    knock_phase: f64,
    click_phase: f64,
    fade: f64,
    fading: bool,
    /// The noise click's filter, each side's own.
    band: [[f64; 2]; 2],
    sample_tone: f64,
    /// Its click's noise, from its note, each side's own.
    noise: [u32; 2],
    /// What this hit's velocity does to the sweep, the click, the drive and the decay; and what
    /// its variation does to its pitch, level and click.
    sweep_mul: f64,
    click_mul: f64,
    drive_mul: f64,
    decay_mul: f64,
    pitch_mul: f64,
    level_mul: f64,
}

/// A sampled click plays in full for a few decay lengths, then fades over one, so short decays still
/// keep the transient of the sample.
fn sample_click(buffer: &AudioBuffer, t: f64, decay: f64, sample_rate: f64) -> f64 {
    let pos = t * buffer.rate as f64;
    if pos as usize + 1 >= buffer.len() {
        return 0.0;
    }
    // Between its samples as clips are read, so its top end isn't dulled.
    let [l, r] = super::stretch::sinc(pos, buffer.rate as f64 / sample_rate, |k| super::stretch::frame(buffer, k));
    let x = (l + r) * 0.5;
    let hold = decay * 4.0;
    if t < hold { x } else { x * (-(t - hold) / decay).exp() }
}

/// Four delays fed back through a lossless mix (a Householder reflection: what goes round comes back
/// diffuse, not as echoes of the hit), each trip losing what makes it fall 60 dB over the decay,
/// dulled by a lowpass at the tone and rounded off, so a loud hit's tail is dense and a little gritty.
struct Tail {
    /// How much longer its delays are than `RUMBLE_LINES`.
    apart: f64,
    lines: [Vec<f64>; 4],
    at: usize,
    low: [f64; 4],
    /// Nothing is in it.
    empty: bool,
}

/// What a trip through each of a tail's delays is for a block: how many samples, how much of it is
/// left, and how much of the way its lowpass goes a sample.
struct Trips {
    long: [usize; 4],
    keep: [f64; 4],
    lowpass: f64,
}

impl Tail {
    fn new(apart: f64) -> Self {
        Self { apart, lines: std::array::from_fn(|_| Vec::new()), at: 0, low: [0.0; 4], empty: true }
    }

    /// Its trips at these settings when it is `on`, with room for the longest, allocated once. Turned
    /// off it forgets what is in it, which would be heard when it is turned on again.
    fn prepare(&mut self, on: bool, rate: f64, decay: f64, tone: f64) -> Option<Trips> {
        if !on {
            if !self.empty {
                self.lines.iter_mut().for_each(|line| line.fill(0.0));
                self.low = [0.0; 4];
                self.empty = true;
            }
            return None;
        }
        let len = (RUMBLE_LINES[3] * self.apart * rate) as usize + 2;
        if self.lines[0].len() != len {
            for line in &mut self.lines {
                line.clear();
                line.resize(len, 0.0);
            }
            self.at = 0;
        }
        self.empty = false;
        let long = RUMBLE_LINES.map(|seconds| ((seconds * self.apart * rate) as usize).clamp(1, len - 1));
        Some(Trips { long, keep: RUMBLE_LINES.map(|seconds| 10f64.powf(-3.0 * seconds * self.apart / decay)), lowpass: 1.0 - (-TAU * tone.min(rate * 0.4) / rate).exp() })
    }

    /// Feeds `x` in and returns what comes out.
    fn run(&mut self, x: f64, trips: &Trips) -> f64 {
        let len = self.lines[0].len();
        let mut back = [0.0; 4];
        for (k, line) in self.lines.iter().enumerate() {
            let from = if self.at >= trips.long[k] { self.at - trips.long[k] } else { self.at + len - trips.long[k] };
            self.low[k] += (line[from] - self.low[k]) * trips.lowpass;
            back[k] = self.low[k] * trips.keep[k];
        }
        let sum: f64 = back.iter().sum();
        for (line, back) in self.lines.iter_mut().zip(back) {
            // The reflection: each line gets the others' less its own, rounded off.
            line[self.at] = x + ((back - 0.5 * sum) * RUMBLE_SOFT).tanh() / RUMBLE_SOFT;
        }
        self.at = (self.at + 1) % len;
        sum * 0.5
    }
}

pub struct KickSynth {
    voices: [Voice; 2],
    current: usize,
    counter: u64,
    /// The keys held, for the glide.
    held: Vec<u8>,
    lowpass: [f64; 2],
    low_cut: Biquad,
    held_sample: [f64; 2],
    /// The crush's step it last held, counted from the renderer's first frame, so every copy holds
    /// the same samples.
    held_step: u64,
    /// The frame the next block starts at, unless it rests until later.
    next: u64,
    /// The rumble in the middle, and what is between its sides with its low end cut.
    rumble: Tail,
    sides: Tail,
    sides_cut: Biquad,
    /// How loud the hit over the rumble is, 0 to 1, followed smoothly.
    over: f64,
    glides: Glides,
}

impl KickSynth {
    pub fn new() -> Self {
        Self {
            voices: [Voice::default(); 2],
            current: 0,
            counter: 0,
            held: Vec::with_capacity(HELD),
            lowpass: [0.0; 2],
            low_cut: Biquad::default(),
            held_sample: [0.0; 2],
            held_step: u64::MAX,
            next: 0,
            rumble: Tail::new(1.0),
            sides: Tail::new(RUMBLE_APART),
            sides_cut: Biquad::default(),
            over: 0.0,
            glides: Glides::new(),
        }
    }
}

/// How far the drive pushes what goes into it at `amount`.
fn push(amount: f64) -> f64 {
    1.0 + amount * amount * 7.0
}

/// Shapes `x`: a body at full comes out at full in every mode and at any amount, and an amount
/// leaving 0 mixes the shaper in rather than stepping to it.
fn drive_with(x: f64, mode: usize, amount: f64, g: f64, norm: f64) -> f64 {
    if amount <= 0.0 {
        return x;
    }
    let shaped = match mode {
        1 => (x * g).clamp(-1.0, 1.0),
        kick::FOLD => (x * g * PI / 2.0).sin(),
        _ => (x * g).tanh() / norm,
    };
    x + (shaped - x) * (amount / SHAPED_IN).min(1.0)
}

/// What takes a hit at `level` (up to 1) back to it after the drive, which brings a soft one up to
/// nearly a hard one's: what velocity takes off is heard, and a soft hit is still the cleaner one.
fn undriven(level: f64, mode: usize, amount: f64, g: f64, norm: f64) -> f64 {
    if level >= 1.0 || level <= 0.0 || amount <= 0.0 {
        return 1.0;
    }
    // A fold comes back from its top: a hit that gets there is as loud as the top.
    let top = if mode == kick::FOLD { level.min(1.0 / g) } else { level };
    level / drive_with(top, mode, amount, g, norm)
}

/// A sine bent toward a square by `amount`.
fn shape(sine: f64, amount: f64, g: f64, norm: f64) -> f64 {
    if amount <= 0.0 {
        return sine;
    }
    sine + ((sine * g).tanh() / norm - sine) * (amount / SHAPED_IN).min(1.0)
}

impl Instrument for KickSynth {
    fn note_on(&mut self, note: NoteOn, params: &[f32]) {
        let s = Settings::read(params);
        if note.is_off() {
            self.held.retain(|&n| n != note.pitch);
            if s.gate {
                for v in self.voices.iter_mut().filter(|v| v.active && v.note == note.pitch && note.ends(v.end)) {
                    v.closing = true;
                }
            }
            return;
        }
        let base = if s.key_track { s.pitch * 2f64.powf((note.pitch as f64 - 36.0) / 12.0) } else { s.pitch };
        // A key-tracked kick played over a note still held, or written over one that isn't over yet,
        // slides into the new one.
        let last = &self.voices[self.current];
        let over = !self.held.is_empty() || (note.beat.is_finite() && last.end.is_finite() && last.end > note.beat + 1e-6);
        let sliding = s.key_track && s.glide > 0.0 && over && last.note != note.pitch && last.active && !last.fading && !last.closing;
        if note.end.is_infinite() {
            self.held.retain(|&n| n != note.pitch);
            if self.held.len() == HELD {
                self.held.remove(0);
            }
            self.held.push(note.pitch);
        }
        if sliding {
            let v = &mut self.voices[self.current];
            v.target = base;
            v.slide = (v.target / v.base).log2().abs() * 12.0 / s.glide;
            (v.note, v.end) = (note.pitch, note.end);
            return;
        }
        let old = self.current;
        if self.voices[old].active {
            self.voices[old].fading = true;
        }
        self.current = 1 - old;
        self.counter += 1;
        // What this hit's velocity and the drum's variation make of it.
        let soft = 1.0 - note.velocity as f64;
        let seed = super::dsp::note_seed(&note);
        let mut varying = seed ^ (self.counter as u32).wrapping_mul(0x9E37_79B9) | 1;
        let mut wander = || white(&mut varying) * s.variation;
        let (dp, dl, dc) = (wander(), wander(), wander());
        let gain = 1.0 - s.velocity + s.velocity * note.velocity as f64;
        self.voices[self.current] = Voice {
            active: true,
            gain,
            base,
            target: base,
            note: note.pitch,
            end: note.end,
            gated: s.gate,
            gate: 1.0,
            fade: 1.0,
            noise: [seed, seed.rotate_left(16) ^ 0x8765_4321 | 1],
            sweep_mul: 1.0 - s.vel_sweep * soft,
            click_mul: (1.0 - s.vel_click * soft) * (1.0 + dc * VARY_CLICK),
            drive_mul: 1.0 - s.vel_drive * soft,
            decay_mul: 1.0 - s.vel_decay * soft * VEL_DECAY,
            pitch_mul: 2f64.powf(dp * VARY_CENTS / 1200.0),
            level_mul: 10f64.powf(-dl.abs() * VARY_DB / 20.0),
            ..Voice::default()
        };
    }

    fn release_all(&mut self) {
        self.held.clear();
        for v in self.voices.iter_mut().filter(|v| v.active) {
            v.closing = true;
        }
    }

    fn release_timed(&mut self) {
        for v in self.voices.iter_mut().filter(|v| v.active && v.end.is_finite()) {
            // Its note is over; a hit that doesn't end with it rings on.
            v.end = f64::MIN;
            v.closing |= v.gated;
        }
    }

    fn choke(&mut self) {
        for v in self.voices.iter_mut().filter(|v| v.active) {
            v.fading = true;
        }
    }

    fn kill_all(&mut self) {
        self.held.clear();
        for v in &mut self.voices {
            v.active = false;
        }
    }

    fn rests(&self, _ctx: &Context, params: &[f32]) -> Option<super::rest::After> {
        let rumbles = 3.0 * param(params, kick::RUMBLE_DECAY, 800.0) / 1000.0;
        (!self.voices.iter().any(|v| v.active)).then(|| super::rest::After::fed(0.5 + rumbles))
    }

    fn render(&mut self, ctx: &Context, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let s = Settings::read(params);
        let sample = samples.first().and_then(|b| b.as_ref()).filter(|_| s.click == kick::SAMPLE_CLICK);
        let sample_end = sample.map_or(0.0, |b| b.duration()).min(s.click_decay * 10.0);
        let sample_lp = 1.0 - (-TAU * s.click_tone.min(ctx.sample_rate as f64 * 0.49) / ctx.sample_rate as f64).exp();
        if ctx.frame != self.next {
            // It rested: the crush goes on from the step this falls in, which held silence.
            (self.held_step, self.held_sample) = (u64::MAX, [0.0; 2]);
        }
        self.next = ctx.frame + ctx.len as u64;
        let sr = ctx.sample_rate as f64;
        let dt = 1.0 / sr;
        let click_g = (PI * s.click_tone.clamp(20.0, sr * 0.45) / sr).tan();
        // The levels, drive and tone glide from where they were.
        let knobs = self.glides.begin(params, ctx.len);
        let noise_level = 2.0 * (sr / SET_AT).sqrt();
        let knocking = s.knock_fm > 0.0 || s.knock_level > 0.0;
        let swept = s.sweep_time.max(if s.bend != 0.0 { s.bend_time } else { 0.0 });
        let duck = 1.0 - (-dt / RUMBLE_DUCK_T).exp();
        let bits = 2f64.powf(16.0 - s.crush * 13.0);
        let step = (1.0 + s.crush * s.crush * 15.0) * sr / SET_AT;
        let rumbling = s.rumble_level > 0.0 || knobs.at(kick::RUMBLE_LEVEL, 0, 0.0) > 0.0;
        let rumble = self.rumble.prepare(rumbling, sr, s.rumble_decay, s.rumble_tone);
        let apart = self.sides.prepare(rumbling && s.width > 0.0, sr, s.rumble_decay, s.rumble_tone);
        if apart.is_some() {
            self.sides_cut.highpass(RUMBLE_SIDES_FROM, sr);
        }
        let cutting = s.low_cut > 10.5;
        if cutting {
            self.low_cut.highpass(s.low_cut, sr);
        }
        let closing = s.gate && self.voices.iter().any(|v| v.active && v.end.is_finite());
        let lowpass_at = |i: usize| 1.0 - (-TAU * knobs.at(kick::TONE, i, 20000.0).min(sr * 0.49) / sr).exp();
        let level_at = |i: usize| db_to_gain(knobs.at(kick::OUTPUT, i, 0.0)) * 0.8;
        let gliding = knobs.moved([kick::TONE, kick::OUTPUT]);
        let (mut lp, mut level) = (lowpass_at(0), level_at(0));
        let mut shaping = (f64::NAN, 0.0, 0.0);
        let mut drives = [(f64::NAN, 0.0, 0.0, f64::NAN, 0.0); 2];
        for i in 0..ctx.len {
            // Each voice's hit, the sub, the knock and the click in the middle and the noise click
            // spread by the width, through its own drive: a hit cut off by a softer one keeps its.
            let mut driven = [0.0; 2];
            let mut over = 0.0;
            for k in 0..2 {
                if !self.voices[k].active {
                    continue;
                }
                let v = &mut self.voices[k];
                if v.fading {
                    v.fade -= dt / FADE;
                    if v.fade <= 0.0 {
                        v.active = false;
                        continue;
                    }
                }
                if closing && ctx.beat + i as f64 * ctx.beats_per_sample >= v.end {
                    v.closing = true;
                }
                if v.closing {
                    v.gate -= dt / s.release;
                    if v.gate <= 0.0 {
                        v.active = false;
                        continue;
                    }
                }
                let t = v.t;
                // Sliding to a note, in semitones a second.
                if v.base != v.target {
                    let step = v.slide * dt;
                    let apart = (v.target / v.base).log2() * 12.0;
                    v.base = if apart.abs() <= step { v.target } else { v.base * 2f64.powf(step * apart.signum() / 12.0) };
                }
                let decay = s.decay * v.decay_mul;
                let rise = if t < swept { 2f64.powf(pitch_at(t, s.sweep * v.sweep_mul, s.sweep_time, s.sweep_curve, s.bend, s.bend_time) / 12.0) } else { 1.0 };
                let freq = v.base * v.pitch_mul * rise;
                // The knock: at its ratio of the body, dying sooner, moving the body's phase.
                v.knock_phase = (v.knock_phase + freq * s.knock_ratio * dt).fract();
                let knock = if knocking { (TAU * v.knock_phase).sin() * (-t / s.knock_decay).exp() } else { 0.0 };
                v.phase = (v.phase + freq * dt).fract();
                let sine = (TAU * (v.phase + s.knock_fm * knock).fract()).sin();
                let shape_amount = knobs.at(kick::SHAPE, i, 0.0) / 100.0;
                if shape_amount != shaping.0 {
                    let g = 1.0 + shape_amount * 8.0;
                    shaping = (shape_amount, g, g.tanh());
                }
                let body = shape(sine, shape_amount, shaping.1, shaping.2);
                let amp = amp_at(t, s.attack, s.hold, decay, s.curve);
                let sub = body * amp * knobs.at(kick::SUB_LEVEL, i, 90.0) / 100.0;
                let knock = knock * s.knock_level * knobs.at(kick::KNOCK_LEVEL, i, 0.0).min(100.0) / 100.0 * (t / s.attack.max(1e-4)).min(1.0);
                let env = (-t / s.click_decay).exp();
                let mut clicks = [0.0; 2];
                // The noise click is each side's own, by the width; the rest are in the middle.
                let sides = if sample.is_none() && s.click == 0 && s.width > 0.0 { 2 } else { 1 };
                for (side, click) in clicks.iter_mut().enumerate().take(sides) {
                    *click = match (sample, s.click) {
                        (Some(buffer), _) => {
                            v.sample_tone += (sample_click(buffer, t, s.click_decay, sr) - v.sample_tone) * sample_lp;
                            v.sample_tone
                        }
                        (None, 0) => {
                            let white = white(&mut v.noise[side]);
                            let k = 1.4;
                            let a1 = 1.0 / (1.0 + click_g * (click_g + k));
                            let a2 = click_g * a1;
                            let a3 = click_g * a2;
                            let band = &mut v.band[side];
                            let v3 = white - band[1];
                            let v1 = a1 * band[0] + a2 * v3;
                            let v2 = band[1] + a2 * band[0] + a3 * v3;
                            band[0] = 2.0 * v1 - band[0];
                            band[1] = 2.0 * v2 - band[1];
                            v1 * noise_level * env
                        }
                        (None, 1) => {
                            let n = t * s.click_tone;
                            if n < 1.0 { (1.0 - n) * (PI * n * 2.0).cos() } else { 0.0 }
                        }
                        (None, 2) => {
                            v.click_phase = (v.click_phase + s.click_tone * 0.5 * dt).fract();
                            (TAU * v.click_phase).sin() * env * env
                        }
                        (None, kick::SAMPLE_CLICK) => 0.0,
                        _ => {
                            // From past hearing at a high tone, but not past what there is room for.
                            let f = (80.0 + s.click_tone * 2.0 * env * env).min(sr * 0.45);
                            v.click_phase = (v.click_phase + f * dt).fract();
                            (TAU * v.click_phase).sin() * env
                        }
                    };
                }
                if sides == 1 {
                    clicks[1] = clicks[0];
                } else {
                    // Spread by the width: each side its own noise that far, the rest shared.
                    clicks = stereo::widen(clicks, s.width);
                }
                // The punch: more at the start, after the drive, which would flatten it.
                let punch = if s.punch > 0.0 { 1.0 + s.punch * PUNCH * (-t / PUNCH_T).exp() } else { 1.0 };
                let click_level = knobs.at(kick::CLICK_LEVEL, i, 45.0) / 100.0 * v.click_mul;
                let amount = (knobs.at(kick::DRIVE, i, 20.0) / 100.0 * v.drive_mul).clamp(0.0, 1.0);
                let going = if v.fading { ease(v.fade) } else { 1.0 };
                let gate = if v.closing { ease(v.gate) } else { 1.0 };
                let level = v.gain * v.level_mul;
                let at = &mut drives[k];
                if amount != at.0 || level != at.3 {
                    let g = push(amount);
                    let norm = g.tanh();
                    *at = (amount, g, norm, level, undriven(level, s.drive_mode, amount, g, norm));
                }
                let (g, norm) = (at.1, at.2);
                let after = at.4 * punch * going;
                for side in 0..2 {
                    let x = (sub + knock + clicks[side] * click_level) * level * gate;
                    driven[side] += drive_with(x, s.drive_mode, amount, g, norm) * after;
                }
                over += amp * gate * going * v.gain;
                v.t += dt;
                if v.t > s.attack + s.hold + decay && v.t > s.click_decay * 8.0 && v.t > sample_end && v.t > s.knock_decay * 8.0 {
                    v.active = false;
                }
            }
            if s.crush > 0.0 {
                let at = ((ctx.frame + i as u64) as f64 / step) as u64;
                // Made in the middle of a step, it held the silence it had at its start.
                if self.held_step == u64::MAX {
                    self.held_step = at;
                }
                if at != self.held_step {
                    self.held_step = at;
                    self.held_sample = driven.map(|x| (x * bits).round() / bits);
                }
                driven = self.held_sample;
            }
            // The rumble, fed by the hit and coming up as it dies away, so it doesn't blur the hit's
            // low end.
            self.over += (over.min(1.0) - self.over) * duck;
            if let Some(trips) = &rumble {
                let level = knobs.at(kick::RUMBLE_LEVEL, i, 0.0) / 100.0 * RUMBLE * (1.0 - RUMBLE_DUCK * self.over);
                let hit = (driven[0] + driven[1]) * 0.5;
                let middle = self.rumble.run(hit, trips);
                let apart = apart.as_ref().map_or(0.0, |trips| self.sides_cut.run(self.sides.run(hit, trips), 0) * RUMBLE_SIDES * s.width);
                driven[0] += (middle + apart) * level;
                driven[1] += (middle - apart) * level;
            }
            if gliding {
                (lp, level) = (lowpass_at(i), level_at(i));
            }
            for (side, out_side) in [&mut out.l, &mut out.r].into_iter().enumerate() {
                self.lowpass[side] += (driven[side] - self.lowpass[side]) * lp;
                let y = if cutting { self.low_cut.run(self.lowpass[side], side) } else { self.lowpass[side] };
                let y = y * level;
                // Never past full scale: the punch, the knock, the rumble or the low cut's overshoot
                // can take a loud hit over, and only the last tenth is rounded.
                let y = if y.abs() > 0.9 { (0.9 + 0.1 * ((y.abs() - 0.9) / 0.1).tanh()) * y.signum() } else { y };
                out_side[i] += y as f32;
            }
        }
    }
}

pub fn preview(params: &[f32], samples: &[Option<Arc<AudioBuffer>>], seconds: f32, rate: f32) -> Vec<f32> {
    let mut synth = KickSynth::new();
    synth.note_on(NoteOn::held(36, 1.0), params);
    let mut out = Vec::new();
    let blocks = (seconds * rate / super::dsp::SLICE as f32).ceil() as u64;
    for frame in 0..blocks {
        let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: super::dsp::SLICE, tempo: 120.0, playing: true, frame: frame * super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
        let mut block = Block::default();
        synth.render(&ctx, params, samples, &mut block);
        out.extend_from_slice(&block.l);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::dsp::SLICE;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = crate::model::Device::create("Kick Synth", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    #[test]
    fn the_sub_follows_its_envelope_and_lands_on_pitch() {
        let rate = 48000.0;
        let dry = values(&[(kick::DRIVE, 0.0), (kick::CLICK_LEVEL, 0.0), (kick::SWEEP, 0.0), (kick::HOLD, 300.0), (kick::DECAY, 200.0)]);
        let out = preview(&dry, &[], 0.7, rate);
        let s = |t: f32| (t * rate) as usize;
        let body = &out[s(0.05)..s(0.3)];
        let crossings = body.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f32 / 0.25;
        assert!((crossings - 48.0).abs() < 3.0, "{crossings} Hz");
        assert!(rms(body) > 0.3);
        assert!(rms(&out[s(0.55)..]) < 1e-4, "tail should be silent after hold + decay");
        assert!(out.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
    }

    #[test]
    fn the_sweep_starts_high_and_the_click_adds_a_transient() {
        let rate = 48000.0;
        let swept = preview(&values(&[(kick::CLICK_LEVEL, 0.0), (kick::SWEEP, 36.0), (kick::SWEEP_TIME, 100.0)]), &[], 0.3, rate);
        let early = swept[..(0.02 * rate) as usize].windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        let late = swept[(0.2 * rate) as usize..(0.22 * rate) as usize].windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        assert!(early > late * 3, "{early} vs {late}");
        for click in 0..4 {
            let with = preview(&values(&[(kick::CLICK_TYPE, click as f32), (kick::CLICK_LEVEL, 100.0), (kick::SUB_LEVEL, 0.0)]), &[], 0.05, rate);
            assert!(rms(&with[..(0.005 * rate) as usize]) > 0.01, "click {click} silent");
        }
    }

    #[test]
    fn retriggering_chokes_the_previous_hit_without_jumps() {
        let params = values(&[]);
        let mut synth = KickSynth::new();
        synth.note_on(NoteOn::held(36, 1.0), &params);
        let mut out = Vec::new();
        for frame in 0..40 {
            if frame == 20 {
                synth.note_on(NoteOn::held(36, 1.0), &params);
            }
            let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: super::super::dsp::SLICE, tempo: 120.0, playing: true, frame: frame * super::super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, &params, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        assert!(synth.voices.iter().filter(|v| v.active).count() == 1);
        assert!(out.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn the_presets_punch_in_their_first_moments() {
        use rustfft::FftPlanner;
        use rustfft::num_complex::Complex;
        let rate = 48000.0;
        // The share of the power in the first 100 ms between 60 and 250 Hz, where a kick's punch
        // is: below it most speakers play little, so a kick all sub has no weight on them.
        let punch = |params: &[f32]| {
            let out = preview(params, &[], 0.1, rate);
            let n = out.len().next_power_of_two();
            let mut spectrum: Vec<Complex<f32>> = (0..n).map(|i| Complex::new(out.get(i).copied().unwrap_or(0.0), 0.0)).collect();
            FftPlanner::new().plan_fft_forward(n).process(&mut spectrum);
            let (mut band, mut total) = (0.0, 0.0);
            for (k, c) in spectrum[1..n / 2].iter().enumerate() {
                let hz = (k + 1) as f32 * rate / n as f32;
                total += c.norm_sqr();
                if (60.0..250.0).contains(&hz) {
                    band += c.norm_sqr();
                }
            }
            band / total
        };
        for preset in crate::presets::built_in("Kick Synth") {
            let mut device = crate::model::Device::create("Kick Synth", crate::model::Uid(1)).unwrap();
            preset.apply(&mut device);
            let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            let share = punch(&params);
            assert!(share > 0.3, "{} has {:.0}% of its first moments in the punch", preset.name, share * 100.0);
            let peak = preview(&params, &[], 1.0, rate).iter().fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(peak > 0.7 && peak <= 1.0, "{} peaks at {peak}", preset.name);
        }
    }

    #[test]
    fn a_loaded_sample_becomes_the_click() {
        let rate = 48000.0;
        let blip: Vec<f32> = (0..480).map(|i| if i < 240 { 0.8 } else { -0.8 }).collect();
        let sample = vec![Some(Arc::new(AudioBuffer::new(48000, blip.clone(), blip)))];
        let click_only = |extra: &[(usize, f32)]| {
            let mut edits = vec![(kick::SUB_LEVEL, 0.0), (kick::CLICK_LEVEL, 100.0), (kick::DRIVE, 0.0), (kick::CLICK_TONE, 16000.0)];
            edits.extend_from_slice(extra);
            preview(&values(&edits), &sample, 0.05, rate)
        };
        let off = click_only(&[]);
        let on = click_only(&[(kick::CLICK_TYPE, kick::SAMPLE_CLICK as f32)]);
        assert!(on.iter().zip(&off).any(|(a, b)| (a - b).abs() > 0.05), "switching to the sample changes the click");
        assert!(on[100] > 0.2 && on[400] < -0.2, "the click follows the sample's shape: {} {}", on[100], on[400]);
        assert!(on[2000].abs() < 1e-3, "and stops when the sample ends");
        let unloaded = preview(&values(&[(kick::SUB_LEVEL, 0.0), (kick::CLICK_LEVEL, 100.0), (kick::DRIVE, 0.0), (kick::CLICK_TYPE, kick::SAMPLE_CLICK as f32)]), &[], 0.02, rate);
        assert!(unloaded.iter().all(|v| v.abs() < 1e-6), "without a sample loaded there is no click");
    }

    /// Hits as (start s, end s, note, velocity), both sides.
    fn hits(params: &[f32], notes: &[(f32, f32, u8, f32)], seconds: f32, rate: f32) -> (Vec<f32>, Vec<f32>) {
        let mut synth = KickSynth::new();
        let (mut l, mut r) = (Vec::new(), Vec::new());
        let slice = super::super::dsp::SLICE;
        let (mut started, mut ended) = (vec![false; notes.len()], vec![false; notes.len()]);
        for frame in 0..(seconds * rate / slice as f32).ceil() as u64 {
            let t = frame as f32 * slice as f32 / rate;
            for (i, n) in notes.iter().enumerate() {
                if !started[i] && t >= n.0 {
                    started[i] = true;
                    synth.note_on(NoteOn::held(n.2, n.3), params);
                }
                if started[i] && !ended[i] && t >= n.1 {
                    ended[i] = true;
                    synth.note_on(NoteOn::off(n.2), params);
                }
            }
            let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: slice, tempo: 120.0, playing: true, frame: frame * slice as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            l.extend_from_slice(&block.l);
            r.extend_from_slice(&block.r);
        }
        (l, r)
    }

    fn hit(params: &[f32], velocity: f32, seconds: f32, rate: f32) -> Vec<f32> {
        hits(params, &[(0.0, 9.0, 36, velocity)], seconds, rate).0
    }

    /// The frequency from the upward zero crossings at or after `t` seconds, by their interval.
    fn hz_at(x: &[f32], t: f32, rate: f32) -> f32 {
        let from = (t * rate) as usize;
        let ups: Vec<usize> = (from..x.len() - 1).filter(|&i| x[i] <= 0.0 && x[i + 1] > 0.0).take(3).collect();
        let frac = |i: usize| i as f32 + x[i] / (x[i] - x[i + 1]);
        rate / ((frac(ups[2]) - frac(ups[0])) / 2.0)
    }

    fn level_db(x: &[f32]) -> f32 {
        20.0 * rms(x).max(1e-9).log10()
    }

    fn peak(x: &[f32]) -> f32 {
        x.iter().fold(0.0f32, |m, v| m.max(v.abs()))
    }

    /// The level of the spectrum at `hz` over `x`'s first 4096 samples, in dB.
    fn at_hz(x: &[f32], hz: f64, rate: f64) -> f64 {
        use rustfft::FftPlanner;
        use rustfft::num_complex::Complex;
        let n = 4096;
        let mut s: Vec<Complex<f64>> = x[..n].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let k = (hz * n as f64 / rate).round() as usize;
        20.0 * s[k - 2..=k + 2].iter().map(|c| c.norm()).fold(0.0, f64::max).max(1e-9).log10()
    }

    #[test]
    fn the_bend_is_a_second_pitch_stage_and_velocity_scales_the_sweep() {
        let rate = 48000.0;
        let plain = |more: &[(usize, f32)]| {
            let mut e = vec![(kick::CLICK_LEVEL, 0.0), (kick::DRIVE, 0.0), (kick::SWEEP, 0.0), (kick::HOLD, 500.0)];
            e.extend_from_slice(more);
            values(&e)
        };
        let bent = hit(&plain(&[(kick::BEND, 12.0), (kick::BEND_TIME, 150.0)]), 1.0, 0.8, rate);
        assert!(hz_at(&bent, 0.0, rate) > 75.0 && (hz_at(&bent, 0.4, rate) - 48.0).abs() < 0.5, "up an octave at first, settled by 400 ms: {} then {}", hz_at(&bent, 0.0, rate), hz_at(&bent, 0.4, rate));
        let down = hit(&plain(&[(kick::BEND, -12.0), (kick::BEND_TIME, 300.0)]), 1.0, 0.8, rate);
        assert!(hz_at(&down, 0.0, rate) < 34.0, "or down: {}", hz_at(&down, 0.0, rate));
        let swept = |velocity: f32| hz_at(&hit(&plain(&[(kick::SWEEP, 24.0), (kick::SWEEP_TIME, 100.0), (kick::VEL_SWEEP, 100.0)]), velocity, 0.3, rate), 0.005, rate);
        assert!(swept(0.3) < 0.6 * swept(1.0), "a soft hit sweeps less: {} against {}", swept(0.3), swept(1.0));
    }

    #[test]
    fn the_knock_rings_at_its_ratio_and_bends_the_body() {
        let rate = 48000.0;
        let knocked = |level: f32, fm: f32| hit(&values(&[(kick::CLICK_LEVEL, 0.0), (kick::DRIVE, 0.0), (kick::SWEEP, 0.0), (kick::HOLD, 300.0), (kick::KNOCK_LEVEL, level), (kick::KNOCK_RATIO, 2.5), (kick::KNOCK_DECAY, 40.0), (kick::KNOCK_FM, fm)]), 1.0, 0.3, rate);
        let (none, some, bent) = (knocked(0.0, 0.0), knocked(60.0, 0.0), knocked(60.0, 60.0));
        assert!(at_hz(&some, 120.0, rate as f64) > at_hz(&none, 120.0, rate as f64) + 25.0, "the knock at 2.5 times the body: {:.0} dB against {:.0}", at_hz(&some, 120.0, rate as f64), at_hz(&none, 120.0, rate as f64));
        assert!(at_hz(&bent, 240.0, rate as f64) > at_hz(&some, 240.0, rate as f64) + 20.0, "its FM adds the body's sidebands: {:.0} against {:.0}", at_hz(&bent, 240.0, rate as f64), at_hz(&some, 240.0, rate as f64));
        assert!(some.iter().all(|v| v.abs() <= 1.0));
    }

    #[test]
    fn velocity_moves_the_click_the_drive_and_the_decay_and_variation_wanders() {
        let rate = 48000.0;
        let clicks = |amount: f32| {
            let p = values(&[(kick::VEL_CLICK, amount), (kick::CLICK_LEVEL, 80.0), (kick::SUB_LEVEL, 0.0), (kick::DRIVE, 0.0)]);
            level_db(&hit(&p, 0.3, 0.1, rate)[..480]) - level_db(&hit(&p, 1.0, 0.1, rate)[..480])
        };
        assert!(clicks(100.0) < clicks(0.0) - 5.0, "a soft hit's click: {:.1} dB against {:.1} under a loud one's", clicks(100.0), clicks(0.0));
        let soft = |index: usize, amount: f32, from: f32, to: f32| {
            let p = values(&[(index, amount), (kick::DRIVE, 60.0)]);
            level_db(&hit(&p, 0.3, 0.8, rate)[(from * rate) as usize..(to * rate) as usize])
        };
        let third = |amount: f32| {
            let x = hit(&values(&[(kick::VEL_DRIVE, amount), (kick::DRIVE, 60.0), (kick::SWEEP, 0.0), (kick::PITCH, 60.0), (kick::HOLD, 500.0), (kick::CLICK_LEVEL, 0.0)]), 0.3, 0.2, rate);
            at_hz(&x, 180.0, rate as f64) - at_hz(&x, 60.0, rate as f64)
        };
        assert!(third(100.0) < third(0.0) - 10.0, "a soft hit drives less: its third harmonic {:.0} dB under it against {:.0}", third(100.0), third(0.0));
        assert!(soft(kick::VEL_DECAY, 100.0, 0.3, 0.4) < soft(kick::VEL_DECAY, 0.0, 0.3, 0.4) - 20.0, "a soft hit is shorter");
        let four = |variation: f32| hits(&values(&[(kick::CLICK_LEVEL, 0.0), (kick::DRIVE, 0.0), (kick::SWEEP, 0.0), (kick::HOLD, 300.0), (kick::VARIATION, variation)]), &[(0.0, 0.4, 36, 1.0), (0.5, 0.9, 36, 1.0), (1.0, 1.4, 36, 1.0), (1.5, 1.9, 36, 1.0)], 2.0, rate).0;
        let pitches = |x: &[f32]| (0..4).map(|i| hz_at(x, i as f32 * 0.5 + 0.1, rate)).collect::<Vec<_>>();
        let (same, varied) = (pitches(&four(0.0)), pitches(&four(100.0)));
        assert!(same.iter().all(|p| (p - 48.0).abs() < 0.05), "{same:?}");
        let (lo, hi) = varied.iter().fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(*p), h.max(*p)));
        assert!(1200.0 * (hi / lo).log2() > 15.0, "they wander: {varied:?}");
    }

    #[test]
    fn a_gate_cuts_the_kick_at_its_note_and_a_glide_slides_between_held_notes() {
        let rate = 48000.0;
        let gated = |gate: f32| hits(&values(&[(kick::CLICK_LEVEL, 0.0), (kick::DRIVE, 0.0), (kick::GATE, gate), (kick::RELEASE, 40.0), (kick::HOLD, 500.0), (kick::DECAY, 1000.0)]), &[(0.0, 0.2, 36, 1.0)], 0.8, rate).0;
        assert!(level_db(&gated(1.0)[(0.3 * rate) as usize..(0.4 * rate) as usize]) < -60.0 && level_db(&gated(0.0)[(0.3 * rate) as usize..(0.4 * rate) as usize]) > -12.0, "gated it is gone 100 ms after its note; ungated it rings");
        let slid = |glide: f32| hits(&values(&[(kick::CLICK_LEVEL, 0.0), (kick::DRIVE, 0.0), (kick::KEY_TRACK, 1.0), (kick::GLIDE, glide), (kick::SWEEP, 0.0), (kick::HOLD, 1000.0), (kick::DECAY, 500.0)]), &[(0.0, 1.0, 36, 1.0), (0.4, 1.0, 43, 1.0)], 1.2, rate).0;
        let (jump, slide) = (slid(0.0), slid(150.0));
        assert!((hz_at(&jump, 0.42, rate) - 71.9).abs() < 1.0, "without a glide the new note is there at once: {}", hz_at(&jump, 0.42, rate));
        let mid = hz_at(&slide, 0.48, rate);
        assert!(mid > 55.0 && mid < 70.0 && (hz_at(&slide, 0.7, rate) - 71.9).abs() < 1.0, "with one it is on its way at 80 ms ({mid}) and there by 300");
        let through = level_db(&slide[(0.38 * rate) as usize..(0.5 * rate) as usize]);
        assert!(through > -9.0, "and the kick keeps sounding through the slide: {through:.1} dB");
    }

    #[test]
    fn the_rumble_is_a_tail_and_punch_low_cut_and_width_do_what_they_say() {
        let rate = 48000.0;
        let rumbled = |level: f32| hit(&values(&[(kick::RUMBLE_LEVEL, level), (kick::RUMBLE_DECAY, 1500.0), (kick::RUMBLE_TONE, 120.0)]), 1.0, 2.0, rate);
        let (dry, wet) = (rumbled(0.0), rumbled(100.0));
        let tail = |x: &[f32]| level_db(&x[(0.6 * rate) as usize..(0.8 * rate) as usize]);
        assert!(tail(&wet) > tail(&dry) + 30.0 && tail(&wet) < level_db(&wet[..4800]) - 10.0 && peak(&wet) <= 1.0, "a tail under the hit: {:.1} dB against {:.1}, the hit {:.1}, peak {:.2}", tail(&wet), tail(&dry), level_db(&wet[..4800]), peak(&wet));
        let punched = |punch: f32| hit(&values(&[(kick::PUNCH, punch)]), 1.0, 0.3, rate);
        let (flat, punchy) = (punched(0.0), punched(100.0));
        assert!(level_db(&punchy[..480]) > level_db(&flat[..480]) + 1.5 && (level_db(&punchy[2400..4800]) - level_db(&flat[2400..4800])).abs() < 0.5, "the first 10 ms up, the rest as it was");
        let cut = |hz: f32| level_db(&hit(&values(&[(kick::LOW_CUT, hz), (kick::PITCH, 30.0), (kick::SWEEP, 0.0), (kick::HOLD, 300.0)]), 1.0, 0.5, rate)[..9600]);
        assert!(cut(60.0) < cut(10.0) - 8.0, "a 30 Hz sub loses {:.1} dB through a 60 Hz cut", cut(10.0) - cut(60.0));
        let sides = |width: f32| hits(&values(&[(kick::CLICK_TYPE, 0.0), (kick::WIDTH, width), (kick::RUMBLE_LEVEL, 60.0)]), &[(0.0, 9.0, 36, 1.0)], 0.5, rate);
        let apart = |(l, r): (Vec<f32>, Vec<f32>)| l.iter().zip(&r).map(|(a, b)| (a - b).abs()).sum::<f32>() / l.len() as f32;
        assert!(apart(sides(0.0)) < 1e-6 && apart(sides(100.0)) > 0.01, "the sides agree at no width and differ at full");
    }

    /// The highest what is above 1.5 kHz in `x` reaches from sample `from` on, in dB: where a jump
    /// in a low body is heard.
    fn clicks_db(x: &[f32], from: usize, rate: f32) -> f32 {
        let mut cut = Biquad::default();
        cut.highpass(1500.0, rate as f64);
        let mut second = cut;
        let high: Vec<f32> = x.iter().map(|v| second.run(cut.run(*v as f64, 0), 0) as f32).collect();
        20.0 * peak(&high[from..]).max(1e-9).log10()
    }

    #[test]
    fn a_decay_that_falls_late_and_a_softer_hit_over_a_hard_one_dont_click() {
        let rate = 48000.0;
        let s = |t: f32| (t * rate) as usize;
        let bare = [(kick::CLICK_LEVEL, 0.0), (kick::SWEEP, 0.0), (kick::ATTACK, 5.0)];
        // At a curve of -100 the body was still loud where the decay stopped it dead.
        let late = values(&[&bare[..], &[(kick::DRIVE, 0.0), (kick::HOLD, 50.0), (kick::DECAY, 205.0), (kick::CURVE, -100.0)]].concat());
        let end = clicks_db(&hit(&late, 1.0, 0.4, rate), s(0.1), rate);
        assert!(end < -45.0, "the decay's end clicks at {end:.1} dB");
        // The drive is each hit's own: a soft hit's took over the hard one still fading, a jump of
        // 0.39 of full scale.
        let driven = values(&[&bare[..], &[(kick::DRIVE, 80.0), (kick::VEL_DRIVE, 100.0), (kick::HOLD, 500.0)]].concat());
        let x = hits(&driven, &[(0.0, 9.0, 36, 1.0), (0.105, 9.0, 36, 0.1)], 0.3, rate).0;
        let jump = x[s(0.1)..s(0.12)].windows(2).fold(0f32, |m, w| m.max((w[1] - w[0]).abs()));
        assert!(jump < 0.05, "a jump of {jump} between the hits");
    }

    #[test]
    fn the_drive_keeps_its_level_and_the_punch_gets_through_it() {
        let rate = 48000.0;
        for mode in 0..kick::DRIVES.len() {
            let played = |drive: f32, punch: f32| hit(&values(&[(kick::DRIVE_MODE, mode as f32), (kick::DRIVE, drive), (kick::PUNCH, punch), (kick::CLICK_LEVEL, 0.0)]), 1.0, 0.3, rate);
            let clean = peak(&played(0.0, 0.0));
            // Hard at full came out 8 dB down and Fold 5 dB.
            for drive in [0.5, 10.0, 30.0, 60.0, 100.0] {
                let level = peak(&played(drive, 0.0));
                assert!(level > clean * 0.99 && level < clean * 1.15, "{} at {drive}% peaks at {level}, clean at {clean}", kick::DRIVES[mode]);
            }
            // Leaving 0 it doesn't step: the shaper came in whole.
            let step = played(0.0, 0.0).iter().zip(&played(0.5, 0.0)).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
            assert!(step < 0.02, "{} steps {step} leaving 0", kick::DRIVES[mode]);
            // The punch went into the drive, which flattened it to under 1 dB at 60%.
            let push = level_db(&played(60.0, 100.0)[..480]) - level_db(&played(60.0, 0.0)[..480]);
            assert!(push > 1.5, "{} leaves {push:.1} dB of the punch", kick::DRIVES[mode]);
        }
    }

    #[test]
    fn the_rumble_makes_way_for_the_hit_and_the_noise_click_is_as_loud_at_any_rate() {
        let rate = 48000.0;
        let notes = [(0.0, 9.0, 36, 1.0), (0.46, 9.0, 36, 1.0), (0.92, 9.0, 36, 1.0)];
        let played = |level: f32| hits(&values(&[(kick::RUMBLE_LEVEL, level), (kick::RUMBLE_DECAY, 1200.0)]), &notes, 1.4, rate).0;
        let rumble: Vec<f32> = played(70.0).iter().zip(&played(0.0)).map(|(a, b)| a - b).collect();
        let at = |t: f32| level_db(&rumble[(t * rate) as usize..((t + 0.03) * rate) as usize]);
        // It was as loud under the hit as between them, within a few dB.
        assert!(at(0.93) < at(1.22) - 12.0, "{:.1} dB under the hit, {:.1} after it", at(0.93), at(1.22));
        let noise = |rate: f32| level_db(&hit(&values(&[(kick::CLICK_TYPE, 0.0), (kick::CLICK_LEVEL, 80.0), (kick::CLICK_DECAY, 60.0), (kick::SUB_LEVEL, 0.0), (kick::DRIVE, 0.0)]), 1.0, 0.1, rate)[..(0.05 * rate) as usize]);
        assert!((noise(96000.0) - noise(48000.0)).abs() < 1.2, "{:.1} dB at 96 kHz, {:.1} at 48", noise(96000.0), noise(48000.0));
    }

    /// Written notes as (start, end, note, velocity) in beats at 120 bpm, both sides, the song going
    /// round after `around` beats.
    fn written(params: &[f32], notes: &[(f64, f64, u8, f32)], around: f64, seconds: f64, rate: f64) -> (Vec<f32>, Vec<f32>) {
        let mut synth = KickSynth::new();
        let (mut l, mut r) = (Vec::new(), Vec::new());
        let mut lap = 0.0;
        for frame in 0..(seconds * rate / SLICE as f64).ceil() as u64 {
            let bps = 2.0 / rate;
            let mut beat = frame as f64 * SLICE as f64 * bps - lap;
            if beat >= around {
                (lap, beat) = (lap + around, beat - around);
                synth.release_timed();
            }
            for n in notes.iter().filter(|n| n.0 >= beat && n.0 < beat + SLICE as f64 * bps) {
                synth.note_on(NoteOn { pitch: n.2, velocity: n.3, beat: n.0, end: n.1, channel: 0 }, params);
            }
            let ctx = Context { sample_rate: rate as f32, beat, position: beat, beats_per_sample: bps, len: SLICE, tempo: 120.0, playing: true, frame: frame * SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            l.extend_from_slice(&block.l);
            r.extend_from_slice(&block.r);
        }
        (l, r)
    }

    fn preset(name: &str) -> Vec<f32> {
        let mut device = crate::model::Device::create("Kick Synth", crate::model::Uid(1)).unwrap();
        crate::presets::built_in_named("Kick Synth", name).unwrap().apply(&mut device);
        device.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    #[test]
    fn a_line_written_in_a_clip_slides_and_its_808_is_in_tune_with_the_keys() {
        let rate = 48000.0;
        let line = |second: f64| written(&preset("Trap 808"), &[(0.0, 1.0, 36, 1.0), (second, 2.5, 43, 1.0)], 99.0, 1.2, rate as f64).0;
        // Whole octaves from the keys: it was tuned to E on C, four semitones off all else.
        let keys = |hz: f32| 12.0 * (hz / 440.0).log2() + 69.0;
        let slid = line(0.8);
        for (at, key) in [(0.2, 36.0), (0.8, 43.0)] {
            let off = (keys(hz_at(&slid, at, rate)) - key) / 12.0;
            assert!((off - off.round()).abs() < 0.01, "key {key} sounds {:.2} st from it", off * 12.0);
        }
        // Only live notes slid into one another: one written over another hit again, its sweep first.
        let on_the_way = hz_at(&slid, 0.42, rate);
        assert!(on_the_way > 32.0 && on_the_way < 49.5, "on its way 20 ms on: {on_the_way} Hz");
        let hit = hz_at(&line(1.0), 0.505, rate);
        assert!(hit > 60.0, "a note right after the last hits: {hit} Hz");
    }

    #[test]
    fn a_hit_not_gated_rings_on_over_the_songs_loop() {
        let rate = 48000.0;
        let after = |gate: f32| {
            let p = values(&[(kick::GATE, gate), (kick::RELEASE, 40.0), (kick::HOLD, 300.0), (kick::DECAY, 1500.0), (kick::CLICK_LEVEL, 0.0)]);
            let x = written(&p, &[(3.5, 3.9, 36, 1.0)], 4.0, 2.4, rate).0;
            level_db(&x[(2.1 * rate) as usize..(2.2 * rate) as usize])
        };
        // Both were gone: the loop coming round let every note go, and a hit with it.
        assert!(after(0.0) > -12.0 && after(1.0) < -80.0, "100 ms past the loop's start {:.1} dB, gated {:.1}", after(0.0), after(1.0));
    }

    #[test]
    fn a_soft_hit_is_as_much_softer_however_hard_it_is_driven() {
        let rate = 48000.0;
        for mode in 0..kick::DRIVES.len() {
            for drive in [0.0, 5.0, 30.0, 60.0, 100.0] {
                let p = values(&[(kick::DRIVE_MODE, mode as f32), (kick::DRIVE, drive), (kick::VELOCITY, 60.0), (kick::CLICK_LEVEL, 0.0), (kick::SWEEP, 0.0), (kick::HOLD, 300.0), (kick::SUB_LEVEL, 100.0)]);
                let top = |velocity: f32| peak(&hit(&p, velocity, 0.2, rate)[4800..]);
                // 0.25 of full velocity at 60% is 5.2 dB: driven hard it was 0.
                let softer = 20.0 * (top(0.25) / top(1.0)).log10();
                assert!((softer + 5.2).abs() < 0.3, "{} at {drive}%: {softer:.1} dB", kick::DRIVES[mode]);
            }
        }
    }

    #[test]
    fn a_crush_is_as_coarse_at_any_rate_and_a_shape_leaving_0_and_a_gate_dont_click() {
        let rate = 48000.0;
        // Its steps were a number of samples, half as long at 96 kHz: 6 dB less grit there.
        let grit = |rate: f32| {
            let x = hit(&values(&[(kick::CRUSH, 80.0), (kick::CLICK_LEVEL, 0.0)]), 1.0, 0.2, rate);
            let mut cut = Biquad::default();
            cut.highpass(3000.0, rate as f64);
            level_db(&x.iter().map(|v| cut.run(*v as f64, 0) as f32).collect::<Vec<_>>())
        };
        assert!((grit(96000.0) - grit(48000.0)).abs() < 1.0, "{:.1} dB of grit at 96 kHz, {:.1} at 48", grit(96000.0), grit(48000.0));
        // The shape came in whole: a jump of 0.08.
        let shaped = |amount: f32| hit(&values(&[(kick::SHAPE, amount), (kick::DRIVE, 0.0), (kick::CLICK_LEVEL, 0.0)]), 1.0, 0.3, rate);
        let step = shaped(0.0).iter().zip(&shaped(0.5)).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(step < 0.01, "the shape steps {step} leaving 0");
        // The gate shut in a straight line, a corner at each end: -50 dB.
        let shut = hits(&values(&[(kick::GATE, 1.0), (kick::RELEASE, 5.0), (kick::HOLD, 500.0), (kick::DRIVE, 0.0), (kick::CLICK_LEVEL, 0.0), (kick::SWEEP, 0.0)]), &[(0.0, 0.205, 36, 1.0)], 0.4, rate).0;
        let end = clicks_db(&shut, (0.2 * rate) as usize, rate);
        assert!(end < -58.0, "the gate clicks at {end:.1} dB");
    }

    #[test]
    fn a_zap_from_past_hearing_isnt_heard_until_it_falls_there() {
        let rate = 48000.0;
        let x = hit(&values(&[(kick::CLICK_TYPE, 3.0), (kick::CLICK_LEVEL, 100.0), (kick::CLICK_TONE, 16000.0), (kick::CLICK_DECAY, 100.0), (kick::SUB_LEVEL, 0.0), (kick::DRIVE, 0.0)]), 1.0, 0.1, rate);
        // It starts at 32 kHz, which came back from the top of the rate as a tone rising from 16.
        let hz = x[..240].windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f32 / 0.005;
        assert!(hz > 20000.0 && peak(&x[..240]) > 0.5, "its first 5 ms are at {hz} Hz");
    }

    #[test]
    fn the_rumbles_low_end_is_in_the_middle_and_none_is_left_from_before_it_was_off() {
        let rate = 48000.0;
        let notes: Vec<_> = (0..6).map(|i| (i as f32 * 0.46, 9.0, 36, 1.0)).collect();
        let sides = |width: f32, level: f32| hits(&values(&[(kick::WIDTH, width), (kick::RUMBLE_LEVEL, level), (kick::RUMBLE_DECAY, 1200.0), (kick::OUTPUT, -9.0)]), &notes, 2.76, rate);
        let dry = sides(0.0, 0.0).0;
        // Under 100 Hz, what is left of the rumble with the sides mixed to one against each alone.
        let mono = |width: f32| {
            let (l, r) = sides(width, 80.0);
            let low = |x: Vec<f32>| {
                let mut cut = Biquad::default();
                cut.lowpass(100.0, rate as f64);
                level_db(&x.iter().map(|v| cut.run(*v as f64, 0) as f32).collect::<Vec<_>>()[24000..])
            };
            let rumble = |x: &[f32]| x.iter().zip(&dry).map(|(a, b)| a - b).collect::<Vec<f32>>();
            let (l, r) = (rumble(&l), rumble(&r));
            low(l.iter().zip(&r).map(|(a, b)| (a + b) * 0.5).collect()) - low(l).max(low(r))
        };
        // Each side had a rumble of its own, and mixed to one lost 7 dB of it at half the width.
        assert!(mono(50.0) > -0.5 && mono(100.0) > -1.0, "mixed to one it loses {:.1} dB at half the width, {:.1} at full", mono(50.0), mono(100.0));
        // Turned off and on again it played what was in it, at -29 dB.
        let mut synth = KickSynth::new();
        let level = |level: f32| values(&[(kick::RUMBLE_LEVEL, level), (kick::RUMBLE_DECAY, 1500.0)]);
        let (on, off) = (level(80.0), level(0.0));
        synth.note_on(NoteOn::held(36, 1.0), &on);
        let mut out = Vec::new();
        for frame in 0..(3.0 * rate) as u64 / SLICE as u64 {
            let t = frame as f32 * SLICE as f32 / rate;
            let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: frame * SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, if t > 0.6 && t < 2.5 { &off } else { &on }, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        assert!(level_db(&out[(0.5 * rate) as usize..(0.6 * rate) as usize]) > -40.0 && peak(&out[(2.4 * rate) as usize..]) < 1e-4, "it is silent once it was off");
    }
}
