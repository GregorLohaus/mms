//! The Kick Synth: a sine body whose pitch sweeps down (in two stages) under an attack-hold-decay
//! envelope, a knock (a second oscillator at a ratio of the body, dying sooner, bending the body's
//! wave), a click (noise, an impulse, a tok, a zap or a sample), through a drive, a punch, a crush,
//! a tone and a low cut, with a rumble (a dark feedback tail) that makes way for each hit. Velocity moves more than the
//! level, every hit can wander a little, a note's length can gate a long kick, and a key-tracked
//! kick slides into a note played over it.

use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use super::dsp::{Biquad, Block, Context, Glides, Instrument, NoteOn, db_to_gain, param, white};
use crate::audio_data::AudioBuffer;
use crate::model::kick;

/// How long a hit another cuts off takes to fade, in seconds.
const FADE: f64 = 0.003;
/// How long the end of a decay is eased out over, in seconds: one that falls late (a curve below 0)
/// is still loud there, and stopping dead it clicks.
const EASE: f64 = 0.004;
/// The drive below which its shaper is mixed in, so leaving 0 doesn't step.
const DRIVE_IN: f64 = 0.1;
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
/// The rumble: four delays this long in seconds, each side's apart by the width, how hard the
/// loop is rounded off, and how loud it is at full.
const RUMBLE_LINES: [f64; 4] = [0.0531, 0.0673, 0.0797, 0.0971];
const RUMBLE_SPREAD: f64 = 0.05;
const RUMBLE_SOFT: f64 = 2.0;
const RUMBLE: f64 = 1.0;
/// How far a hit at its loudest takes the rumble down, and how fast that follows it, in seconds.
const RUMBLE_DUCK: f64 = 0.85;
const RUMBLE_DUCK_T: f64 = 0.004;
/// The rate the noise click's level is set at: white noise spreads thinner at a higher one.
const NOISE_RATE: f64 = 48000.0;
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

/// The rumble: four delays each side fed back through a lossless mix (a Householder reflection:
/// what goes round comes back diffuse, not as echoes of the hit), each trip losing what makes it
/// fall 60 dB over the decay, dulled by a lowpass at the tone and rounded off, so a loud hit's
/// tail is dense and a little gritty.
struct Rumble {
    lines: [[Vec<f64>; 4]; 2],
    at: usize,
    low: [[f64; 4]; 2],
}

impl Rumble {
    fn new() -> Self {
        Self { lines: [[Vec::new(), Vec::new(), Vec::new(), Vec::new()], [Vec::new(), Vec::new(), Vec::new(), Vec::new()]], at: 0, low: [[0.0; 4]; 2] }
    }

    /// Room for the longest line at `rate`, allocated once.
    fn prepare(&mut self, rate: f64) {
        let len = (RUMBLE_LINES[3] * (1.0 + RUMBLE_SPREAD) * rate) as usize + 2;
        if self.lines[0][0].len() != len {
            for side in &mut self.lines {
                for line in side {
                    line.clear();
                    line.resize(len, 0.0);
                }
            }
            self.at = 0;
        }
    }

    /// Feeds `x` in and returns each side's rumble.
    fn run(&mut self, x: f64, rate: f64, decay: f64, tone: f64, width: f64) -> [f64; 2] {
        let len = self.lines[0][0].len();
        let lp = 1.0 - (-TAU * tone.min(rate * 0.4) / rate).exp();
        let mut out = [0.0; 2];
        for (side, sign) in [-1.0, 1.0].into_iter().enumerate() {
            let mut back = [0.0; 4];
            for (k, line) in self.lines[side].iter().enumerate() {
                let delay = RUMBLE_LINES[k] * (1.0 + sign * RUMBLE_SPREAD * width) * rate;
                let whole = (delay as usize).clamp(1, len - 1);
                let keep = 10f64.powf(-3.0 * delay / (decay * rate));
                self.low[side][k] += (line[(self.at + len - whole) % len] - self.low[side][k]) * lp;
                back[k] = self.low[side][k] * keep;
            }
            let sum: f64 = back.iter().sum();
            for (k, line) in self.lines[side].iter_mut().enumerate() {
                // The reflection: each line gets the others' less its own, rounded off.
                let mixed = back[k] - 0.5 * sum;
                line[self.at] = x + (mixed * RUMBLE_SOFT).tanh() / RUMBLE_SOFT;
            }
            out[side] = sum * 0.5;
        }
        self.at = (self.at + 1) % len;
        out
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
    rumble: Rumble,
    /// How loud the hit over the rumble is, 0 to 1, followed smoothly.
    over: f64,
    glides: Glides,
}

impl KickSynth {
    pub fn new() -> Self {
        Self { voices: [Voice::default(); 2], current: 0, counter: 0, held: Vec::with_capacity(HELD), lowpass: [0.0; 2], low_cut: Biquad::default(), held_sample: [0.0; 2], held_step: u64::MAX, rumble: Rumble::new(), over: 0.0, glides: Glides::new() }
    }
}

/// Shapes `x`: a body at full comes out at full in every mode and at any amount, and an amount
/// leaving 0 mixes the shaper in rather than stepping to it.
fn drive(x: f64, mode: usize, amount: f64) -> f64 {
    if amount <= 0.0 {
        return x;
    }
    let g = 1.0 + amount * amount * 7.0;
    let shaped = match mode {
        1 => (x * g).clamp(-1.0, 1.0),
        2 => (x * g * PI / 2.0).sin(),
        _ => (x * g).tanh() / g.tanh(),
    };
    x + (shaped - x) * (amount / DRIVE_IN).min(1.0)
}

impl Instrument for KickSynth {
    fn note_on(&mut self, note: NoteOn, params: &[f32]) {
        let s = Settings::read(params);
        if note.is_off() {
            self.held.retain(|&n| n != note.pitch);
            if s.gate {
                for v in self.voices.iter_mut().filter(|v| v.active && v.note == note.pitch && v.end.is_infinite()) {
                    v.closing = true;
                }
            }
            return;
        }
        let base = if s.key_track { s.pitch * 2f64.powf((note.pitch as f64 - 36.0) / 12.0) } else { s.pitch };
        // A key-tracked kick played over a note still held slides into the new one.
        let sliding = s.key_track && s.glide > 0.0 && !self.held.is_empty() && self.voices[self.current].active && !self.voices[self.current].fading;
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
            v.closing = true;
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

    fn render(&mut self, ctx: &Context, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let s = Settings::read(params);
        let sample = samples.first().and_then(|b| b.as_ref()).filter(|_| s.click == kick::SAMPLE_CLICK);
        let sample_end = sample.map_or(0.0, |b| b.duration()).min(s.click_decay * 10.0);
        let sample_lp = 1.0 - (-TAU * s.click_tone.min(ctx.sample_rate as f64 * 0.49) / ctx.sample_rate as f64).exp();
        let sr = ctx.sample_rate as f64;
        let dt = 1.0 / sr;
        let click_g = (PI * s.click_tone.clamp(20.0, sr * 0.45) / sr).tan();
        // The levels, drive and tone glide from where they were.
        let knobs = self.glides.begin(params, ctx.len);
        let noise_level = 2.0 * (sr / NOISE_RATE).sqrt();
        let duck = 1.0 - (-dt / RUMBLE_DUCK_T).exp();
        let bits = 2f64.powf(16.0 - s.crush * 13.0);
        let step = 1.0 + s.crush * s.crush * 15.0;
        let rumbling = s.rumble_level > 0.0 || knobs.at(kick::RUMBLE_LEVEL, 0, 0.0) > 0.0;
        if rumbling {
            self.rumble.prepare(sr);
        }
        let cutting = s.low_cut > 10.5;
        if cutting {
            self.low_cut.highpass(s.low_cut, sr);
        }
        let closing = s.gate && self.voices.iter().any(|v| v.active && v.end.is_finite());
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
                let freq = v.base * v.pitch_mul * 2f64.powf(pitch_at(t, s.sweep * v.sweep_mul, s.sweep_time, s.sweep_curve, s.bend, s.bend_time) / 12.0);
                // The knock: at its ratio of the body, dying sooner, moving the body's phase.
                v.knock_phase = (v.knock_phase + freq * s.knock_ratio * dt).fract();
                let knock_env = (-t / s.knock_decay).exp();
                let knock = (TAU * v.knock_phase).sin() * knock_env;
                v.phase = (v.phase + freq * dt).fract();
                let sine = (TAU * (v.phase + s.knock_fm * knock).fract()).sin();
                let shape = knobs.at(kick::SHAPE, i, 0.0) / 100.0;
                let body = if shape > 0.0 { (sine * (1.0 + shape * 8.0)).tanh() / (1.0 + shape * 8.0).tanh() } else { sine };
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
                            let f = 80.0 + s.click_tone * 2.0 * env * env;
                            v.click_phase = (v.click_phase + f * dt).fract();
                            (TAU * v.click_phase).sin() * env
                        }
                    };
                }
                if sides == 1 {
                    clicks[1] = clicks[0];
                } else {
                    // Spread by the width: each side its own noise that far, the rest shared.
                    let (shared, apart) = ((clicks[0] + clicks[1]) * 0.5, (clicks[0] - clicks[1]) * 0.5 * s.width);
                    clicks = [shared + apart, shared - apart];
                }
                // The punch: more at the start, after the drive, which would flatten it.
                let punch = 1.0 + s.punch * PUNCH * (-t / PUNCH_T).exp();
                let click_level = knobs.at(kick::CLICK_LEVEL, i, 45.0) / 100.0 * v.click_mul;
                let amount = (knobs.at(kick::DRIVE, i, 20.0) / 100.0 * v.drive_mul).clamp(0.0, 1.0);
                let going = if v.fading { ease(v.fade) } else { 1.0 };
                let gate = if v.closing { v.gate.max(0.0) } else { 1.0 };
                for side in 0..2 {
                    let x = (sub + knock + clicks[side] * click_level) * v.gain * v.level_mul * gate;
                    driven[side] += drive(x, s.drive_mode, amount) * punch * going;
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
            // The rumble, fed by the hit (both sides alike, spread by the width) and coming up as it
            // dies away, so it doesn't blur the hit's low end.
            self.over += (over.min(1.0) - self.over) * duck;
            if rumbling {
                let level = knobs.at(kick::RUMBLE_LEVEL, i, 0.0) / 100.0 * RUMBLE * (1.0 - RUMBLE_DUCK * self.over);
                let tail = self.rumble.run((driven[0] + driven[1]) * 0.5, sr, s.rumble_decay, s.rumble_tone, s.width);
                driven[0] += tail[0] * level;
                driven[1] += tail[1] * level;
            }
            let lp = 1.0 - (-TAU * knobs.at(kick::TONE, i, 20000.0).min(sr * 0.49) / sr).exp();
            let level = db_to_gain(knobs.at(kick::OUTPUT, i, 0.0)) * 0.8;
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
        assert!(soft(kick::VEL_DRIVE, 100.0, 0.0, 0.2) < soft(kick::VEL_DRIVE, 0.0, 0.0, 0.2) - 3.0, "a soft hit drives less");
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
}
