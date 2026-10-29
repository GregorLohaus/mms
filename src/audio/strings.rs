//! The String Synth: a string as a digital waveguide, plucked, struck or bowed at a place along it.
//! Waves run from that place to the nut and back and to the bridge and back, each end turning them
//! over; the bridge takes a little of their energy each time they reach it, more of their highs, so
//! the string rings down as the Decay and Damping have it whatever the rate. A pluck or a strike is
//! a push at that place; a bow sticks to the string and slips on it by how fast each moves (J. O.
//! Smith's bowed string, as in the STK). What reaches the bridge sounds, through a body's
//! resonances.

use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use super::dsp::{Biquad, Block, Context, Expression, ExpressionKind, Glides, Instrument, NoteOn, Route, Routes, db_to_gain, midi_hz, param};
use super::oversample::hermite;
use crate::audio_data::AudioBuffer;
use crate::model::strings as s;

const VOICES: usize = 16;
/// The most parameters notes' expressions move.
const ROUTES: usize = 64;
/// Room for voices taken by new notes to fade out in.
const SPARE: usize = 4;
/// The lowest a string is tuned, for how long its delay lines are.
const LOWEST: f64 = 20.0;
/// The shortest a stretch of string is, in samples, so its delay reads between samples it holds.
const SHORTEST: f64 = 2.5;
/// How long a taken voice takes to fade out.
const STEAL_FADE: f64 = 0.005;
/// The longest and shortest a pluck or a strike pushes: the softest and the hardest.
const SOFT: f64 = 0.004;
const HARD: f64 = 0.0001;
/// Where the bridge's loss filter starts taking the highs, as harmonics of the note: undamped, and
/// damped all the way. It is a Butterworth lowpass, flat to near there, so the note's lowest
/// harmonic rings as its Decay has it however damped.
const UNDAMPED: f64 = 60.0;
const DAMPED: f64 = 2.5;
const TOP: f64 = 16000.0;
/// How quiet a voice gets before it stops, after it is let go or rung out.
const SILENT: f64 = 1e-5;
/// How hard a pluck and a strike push and how fast a bow moves, against what reaches the bridge: a
/// push is half a sine of this area (in seconds) at `CONTACT` long, and of as much energy at any
/// other length, so a harder one is brighter, not louder (nor much taller).
const PLUCK: f64 = 19.4 / 48000.0;
const STRIKE: f64 = 6.3 / 48000.0;
const BOW_SPEED: f64 = 0.25;
const CONTACT: f64 = 0.00044;
/// The note a pluck and a strike are as loud as they are set at; others are made up toward it (a
/// pluck spreads its push over a period of its note, so a low one would come out louder).
const MIDDLE: f64 = 261.63;

/// How loud the microphones on the string are against what reaches the bridge, and how far either
/// side of the Mic Position they sit at full width, as a share of the string. Each side's body
/// resonances are as far apart, in frequency, as the mics are wide.
const MIC_LEVEL: f64 = 0.8;
pub const MIC_SPREAD: f64 = 0.6;
const BODY_SPREAD: f64 = 0.04;

/// A body's resonances: frequency, Q and how loud.
const GUITAR: [(f64, f64, f64); 5] = [(98.0, 6.0, 1.0), (196.0, 8.0, 0.8), (390.0, 7.0, 0.6), (550.0, 6.0, 0.4), (2700.0, 1.5, 0.25)];
const VIOLIN: [(f64, f64, f64); 5] = [(275.0, 10.0, 0.7), (460.0, 12.0, 1.0), (550.0, 12.0, 1.0), (1100.0, 5.0, 0.4), (2700.0, 1.2, 0.8)];
const CELLO: [(f64, f64, f64); 5] = [(100.0, 8.0, 0.8), (175.0, 10.0, 1.0), (220.0, 10.0, 0.9), (500.0, 5.0, 0.4), (1500.0, 1.5, 0.5)];

/// A delay line: what went in some samples ago, read between samples.
pub(super) struct Line {
    buf: Vec<f64>,
    at: usize,
}

impl Line {
    pub(super) fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len], at: 0 }
    }

    pub(super) fn clear(&mut self) {
        self.buf.fill(0.0);
    }

    /// What went in `delay` samples before what goes in next: kept to between 2 (for the four
    /// samples a cubic reads around it) and the line's length, whatever asks.
    pub(super) fn read(&self, delay: f64) -> f64 {
        let len = self.buf.len();
        let delay = if delay.is_finite() { delay.clamp(2.0, (len - 3) as f64) } else { 2.0 };
        let whole = delay.floor() as usize;
        let back = |k: usize| self.buf[(self.at + 2 * len - k) % len];
        hermite(back(whole - 1), back(whole), back(whole + 1), back(whole + 2), delay - delay.floor())
    }

    pub(super) fn write(&mut self, x: f64) {
        self.buf[self.at] = x;
        self.at = (self.at + 1) % self.buf.len();
    }
}

struct Voice {
    active: bool,
    age: u64,
    note: u8,
    velocity: f64,
    /// The beat its note ends at; infinite while it is held.
    end: f64,
    channel: u8,
    /// Its member channel's pitch bend, in semitones.
    bend: f64,
    released: bool,
    stolen: bool,
    fade: f64,
    /// The waves from the place it is played to the nut and back, and to the bridge and back.
    neck: Line,
    bridge: Line,
    /// The bridge's loss filter, the pluck's tilt, and how long since it was struck.
    loss: Biquad,
    tilt: f64,
    t: f64,
    /// The bow's speed and grip from 0 to 1.
    bow: f64,
    /// What each round trip keeps, gliding to where the Decay or Release has it.
    keep: f64,
    /// Where the delays were read at the end of the last stretch, so each stretch glides on from
    /// there sample by sample (a step in where a delay is read is a step in the wave).
    delays: [f64; 2],
    /// How loud it has been lately, to know when it has rung out.
    level: f64,
}

impl Voice {
    fn new(len: usize) -> Self {
        Self { active: false, age: 0, note: 0, velocity: 0.0, end: 0.0, channel: 0, bend: 0.0, released: false, stolen: false, fade: 1.0, neck: Line::new(len), bridge: Line::new(len), loss: Biquad::default(), tilt: 0.0, t: 0.0, bow: 0.0, keep: 0.0, delays: [0.0; 2], level: 0.0 }
    }
}

/// The bow's friction: how much of the difference in speed between bow and string it passes on,
/// more the slower they slip (STK's bow table).
fn bow_table(slip: f64, slope: f64) -> f64 {
    ((slip * slope).abs() + 0.75).powi(-4).min(1.0)
}

pub struct StringSynth {
    rate: f64,
    voices: Vec<Voice>,
    counter: u64,
    /// Each member channel's pitch bend and pressure.
    /// Each member channel's pitch bend, pressure and timbre.
    channels: [[f64; 3]; 16],
    /// The parameters each note's expressions move (room kept, so taking them allocates nothing).
    routes: Vec<Route>,
    /// Each side's body resonances, and which body and width they are for.
    body: [[Biquad; 5]; 2],
    body_kind: (usize, u32),
    /// Holds back any offset a bow leaves, each side.
    dc: [f64; 2],
    glides: Glides,
}

impl StringSynth {
    pub fn new(sample_rate: f32) -> Self {
        let rate = sample_rate as f64;
        let len = ((rate / LOWEST) as usize + 8).next_power_of_two();
        Self { rate, voices: (0..VOICES + SPARE).map(|_| Voice::new(len)).collect(), counter: 0, channels: [[0.0; 3]; 16], routes: Vec::with_capacity(ROUTES), body: [[Biquad::default(); 5]; 2], body_kind: (usize::MAX, 0), dc: [0.0; 2], glides: Glides::new() }
    }
}

impl Instrument for StringSynth {
    fn note_on(&mut self, note: NoteOn, _params: &[f32]) {
        if note.is_off() {
            for v in self.voices.iter_mut().filter(|v| v.active && v.note == note.pitch && v.end.is_infinite()) {
                v.released = true;
            }
            return;
        }
        self.counter += 1;
        // With every voice playing, the oldest fades out to make room.
        if self.voices.iter().filter(|v| v.active && !v.stolen).count() >= VOICES
            && let Some(v) = self.voices.iter_mut().filter(|v| v.active && !v.stolen).min_by_key(|v| v.age)
        {
            (v.stolen, v.fade) = (true, 1.0);
        }
        // Every slot busy fading: the one furthest faded.
        let slot = self.voices.iter().position(|v| !v.active).unwrap_or_else(|| self.voices.iter().enumerate().filter(|(_, v)| v.stolen).min_by(|a, b| a.1.fade.total_cmp(&b.1.fade)).map_or(0, |(i, _)| i));
        self.start(slot, note);
    }

    fn express(&mut self, routes: &[Route]) {
        self.routes.clear();
        self.routes.extend(routes.iter().take(ROUTES));
    }

    fn expression(&mut self, e: Expression) {
        let (slot, value) = match e.kind {
            ExpressionKind::Pitch => (0, e.value as f64),
            ExpressionKind::Pressure => (1, e.value as f64),
            // Around its middle.
            ExpressionKind::Timbre => (2, e.value as f64 - 0.5),
            _ => return,
        };
        self.channels[e.channel as usize & 15][slot] = value;
        if slot == 0 && e.channel > 0 {
            for v in self.voices.iter_mut().filter(|v| v.active && v.channel == e.channel) {
                v.bend = e.value as f64;
            }
        }
    }

    fn release_all(&mut self) {
        for v in &mut self.voices {
            v.released = true;
        }
    }

    fn release_timed(&mut self) {
        for v in self.voices.iter_mut().filter(|v| v.end.is_finite()) {
            v.released = true;
        }
    }

    fn kill_all(&mut self) {
        for v in &mut self.voices {
            v.active = false;
        }
    }

    fn render(&mut self, ctx: &Context, params: &[f32], _samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let rate = self.rate;
        let dt = 1.0 / rate;
        let knobs = self.glides.begin(params, ctx.len);
        let exciter = param(params, s::EXCITER, 0.0).round() as usize;
        let width = (param(params, s::MIC_WIDTH, 50.0) / 100.0).clamp(0.0, 1.0);
        let mic = (param(params, s::MIC_POSITION, 30.0) / 100.0).clamp(0.02, 0.5);
        let mics = [mic * (1.0 - MIC_SPREAD * width), (mic * (1.0 + MIC_SPREAD * width)).min(0.95)];
        let routes = Routes::new(&self.routes);
        let bps = if ctx.playing { ctx.beats_per_sample } else { 0.0 };
        // What reaches the bridge, and what each microphone hears.
        let mut mix = [0f64; super::dsp::SLICE];
        let mut heard = [[0f64; super::dsp::SLICE]; 2];
        let global = self.channels[0];
        for v in self.voices.iter_mut().filter(|v| v.active) {
            let channel = self.channels[v.channel as usize & 15];
            let pressure = (channel[1] + global[1]).clamp(0.0, 1.0);
            let mut i = 0;
            while i < ctx.len {
                let n = (ctx.len - i).min(16);
                // Each setting for this note, moved by its expressions.
                let shift = routes.note(pressure, (channel[2] + global[2]) * 2.0, v.bend + global[0]);
                let p = |index: usize, fallback: f64| shift.value(index, param(params, index, fallback));
                let position = (shift.value(s::POSITION, knobs.at(s::POSITION, i + n - 1, 13.0)) / 100.0).clamp(0.02, 0.5);
                let hardness = p(s::HARDNESS, 60.0) / 100.0;
                let slope = 5.0 - 4.0 * (p(s::PRESSURE, 50.0) / 100.0).clamp(0.0, 1.0);
                let attack = p(s::BOW_ATTACK, 120.0).max(1.0) / 1000.0;
                let decay = p(s::DECAY, 4.0).max(0.01);
                let damping = (p(s::DAMPING, 40.0) / 100.0).clamp(0.0, 1.0);
                let release = p(s::RELEASE, 200.0).max(1.0) / 1000.0;
                let tune = p(s::TUNE, 0.0);
                let sensitivity = p(s::VELOCITY, 70.0) / 100.0;
                let gain = 1.0 - sensitivity + sensitivity * v.velocity;
                // A softer note pushes for longer, so it is darker as well as quieter.
                let contact = SOFT * (HARD / SOFT).powf(hardness) * (1.0 + 1.5 * sensitivity * (1.0 - v.velocity));
                if ctx.beat + i as f64 * bps >= v.end {
                    v.released = true;
                }
                // Tuned a stretch at a time: the loop's whole delay a period, less what the loss
                // filter turns the phase by at the note.
                let freq = midi_hz(v.note as f64 + tune + v.bend + global[0]).clamp(LOWEST, rate * 0.2);
                // No higher than 16 kHz, so it takes the same highs at any rate.
                v.loss.lowpass_q((freq * (DAMPED + (UNDAMPED - DAMPED) * (1.0 - damping).powi(2))).min(TOP), std::f64::consts::FRAC_1_SQRT_2, rate);
                let (magnitude, turned) = v.loss.at(freq, rate);
                let period = rate / freq - turned;
                let to_bridge = (period * position).max(SHORTEST);
                let to_nut = (period - to_bridge).max(SHORTEST);
                if v.delays[0].is_nan() {
                    v.delays = [to_bridge, to_nut];
                }
                let [bridge_from, nut_from] = v.delays;
                v.delays = [to_bridge, to_nut];
                // Each round trip loses what makes the note's lowest harmonic fall 60 dB over the
                // Decay, or the Release once let go; never more than it takes in, or the loop would
                // grow.
                let ring = if v.released { decay.min(release) } else { decay };
                let keep = (10f64.powf(-3.0 / (freq * ring)) / magnitude).min(0.99999);
                // Gliding there over a few milliseconds: a step in what the bridge reflects is a
                // step in the wave, a click.
                if v.keep.is_nan() {
                    v.keep = keep;
                }
                let glide = 1.0 - (-dt / 0.005).exp();
                let speed = BOW_SPEED * gain * (0.5 + pressure);
                for (k, sample) in mix[i..i + n].iter_mut().enumerate() {
                    let along = (k + 1) as f64 / n as f64;
                    let (to_bridge, to_nut) = (bridge_from + (to_bridge - bridge_from) * along, nut_from + (to_nut - nut_from) * along);
                    // Each microphone hears the string moving where it is: the wave going one way
                    // there and the one coming back, turned over by the end it came from. Read
                    // before this sample goes in, as the ends are.
                    let (out_bridge, out_nut) = (to_bridge / 2.0, to_nut / 2.0);
                    let [left, right] = mics.map(|at| {
                        let at = at * (out_bridge + out_nut);
                        if at <= out_bridge {
                            // No nearer the bridge than the string's stretch to it lets it be heard.
                            let at = at.min(out_bridge - SHORTEST).max(0.0);
                            v.bridge.read(out_bridge - at) - v.keep.max(0.0) * v.bridge.read(out_bridge + at)
                        } else {
                            let from = (at - out_bridge).clamp(SHORTEST, (to_nut - SHORTEST).max(SHORTEST));
                            v.neck.read(from) - v.neck.read(to_nut - from)
                        }
                    });
                    let arriving = v.bridge.read(to_bridge);
                    // What sounds is the wave as it reaches the bridge, now, as the microphones hear
                    // the string now: the round trip's end is the same wave half a trip later,
                    // and mixed with them it cancelled their note (half a period apart, plucked in
                    // the middle).
                    let at_bridge = v.bridge.read(out_bridge.max(SHORTEST));
                    v.keep += (keep - v.keep) * glide;
                    let from_bridge = -v.loss.run(arriving, 0) * v.keep;
                    let from_nut = -v.neck.read(to_nut);
                    let push = match exciter {
                        s::BOW => {
                            v.bow = if v.released { (v.bow - dt / release).max(0.0) } else { (v.bow + dt / attack).min(1.0) };
                            // Its grip on the string comes and goes with it: a bow lifted at once let
                            // go of the string at once, a click.
                            let slip = speed * v.bow - (from_bridge + from_nut);
                            slip * bow_table(slip, slope) * v.bow
                        }
                        _ if v.t < contact => {
                            let pulse = (PI * v.t / contact).sin() * PI / (2.0 * contact) * (contact / CONTACT).sqrt() * gain;
                            if exciter == s::STRIKE { pulse * STRIKE * (MIDDLE / freq).powf(0.35) } else { pulse * PLUCK * (MIDDLE / freq).powf(0.7) }
                        }
                        _ => 0.0,
                    };
                    // A pluck tilted down from the note, so its harmonics fall as a plucked string's.
                    let push = if exciter == s::PLUCK {
                        v.tilt += (push - v.tilt) * (1.0 - (-TAU * freq / rate).exp());
                        v.tilt
                    } else {
                        push
                    };
                    v.neck.write(from_bridge + push);
                    v.bridge.write(from_nut + push);
                    let fade = if v.stolen {
                        v.fade = (v.fade - dt / STEAL_FADE).max(0.0);
                        v.fade
                    } else {
                        1.0
                    };
                    *sample += at_bridge * fade;
                    heard[0][i + k] += left * fade;
                    heard[1][i + k] += right * fade;
                    v.level = arriving.abs().max(v.level * (1.0 - dt / 0.05));
                    v.t += dt;
                }
                i += n;
            }
            let rung_out = v.level < SILENT && (v.released || v.t > 0.1) && (exciter != s::BOW || v.bow <= 0.0);
            if rung_out || (v.stolen && v.fade <= 0.0) {
                v.active = false;
            }
        }
        // The body, the same for every string, each side's resonances a little apart.
        let body = param(params, s::BODY, 1.0).round() as usize;
        let modes = match body {
            1 => GUITAR,
            2 => VIOLIN,
            3 => CELLO,
            _ => [(0.0, 1.0, 0.0); 5],
        };
        if (body, width.to_bits() as u32) != self.body_kind {
            self.body_kind = (body, width.to_bits() as u32);
            for (side, sign) in [-1.0, 1.0].into_iter().enumerate() {
                for (filter, (freq, q, _)) in self.body[side].iter_mut().zip(&modes) {
                    filter.bandpass((freq * (1.0 + sign * BODY_SPREAD * width)).max(20.0), *q, rate);
                }
            }
        }
        for (j, x) in mix.iter().take(ctx.len).enumerate() {
            let amount = if body == 0 { 0.0 } else { (knobs.at(s::BODY_AMOUNT, j, 60.0) / 100.0).clamp(0.0, 1.0) };
            let blend = (knobs.at(s::MIC_MIX, j, 40.0) / 100.0).clamp(0.0, 1.0);
            let volume = db_to_gain(knobs.at(s::VOLUME, j, 0.0));
            let mut sides = [0.0; 2];
            for (side, y) in sides.iter_mut().enumerate() {
                let resonance: f64 = self.body[side].iter_mut().zip(&modes).map(|(filter, (_, _, level))| filter.run(*x, 0) * level).sum();
                let through_body = x * (1.0 - amount) + resonance * amount * 1.6;
                let mixed = through_body * (1.0 - blend) + heard[side][j] * MIC_LEVEL * blend;
                // Any offset a bow leaves goes, below 10 Hz.
                self.dc[side] += (mixed - self.dc[side]) * (1.0 - (-TAU * 10.0 / rate).exp());
                *y = (mixed - self.dc[side]) * volume;
            }
            out.l[j] += sides[0] as f32;
            out.r[j] += sides[1] as f32;
        }
    }
}

impl StringSynth {
    fn start(&mut self, slot: usize, note: NoteOn) {
        let v = &mut self.voices[slot];
        v.neck.clear();
        v.bridge.clear();
        (v.active, v.age, v.note, v.velocity, v.end, v.channel) = (true, self.counter, note.pitch, note.velocity as f64, note.end, note.channel);
        v.bend = if note.channel > 0 { self.channels[note.channel as usize & 15][0] } else { 0.0 };
        (v.released, v.stolen, v.fade, v.loss, v.tilt, v.t, v.bow, v.keep, v.delays, v.level) = (false, false, 1.0, Biquad::default(), 0.0, 0.0, 0.0, f64::NAN, [f64::NAN; 2], 1.0);
    }
}

/// How long the editor draws a note for: a pluck or a strike until it has rung down (60 dB), a bowed
/// one bowed for a second and let go.
pub fn length(params: &[f32]) -> f32 {
    (if param(params, s::EXCITER, 0.0).round() as usize == s::BOW { 1.0 + param(params, s::RELEASE, 200.0) / 1000.0 } else { param(params, s::DECAY, 4.0) }) as f32
}

/// One note at C3 for `seconds` at `rate`, both sides, a bowed one let go after a second: for the
/// editor to draw.
pub fn preview(params: &[f32], seconds: f32, rate: f32) -> (Vec<f32>, Vec<f32>) {
    let mut synth = StringSynth::new(rate);
    let bowed = param(params, s::EXCITER, 0.0).round() as usize == s::BOW;
    synth.note_on(NoteOn::held(60, 1.0), params);
    let (mut l, mut r) = (Vec::new(), Vec::new());
    let slice = super::dsp::SLICE;
    for frame in 0..(seconds * rate / slice as f32).ceil() as u64 {
        if bowed && frame as f32 * slice as f32 / rate >= 1.0 {
            synth.note_on(NoteOn::off(60), params);
        }
        let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: slice, tempo: 120.0, playing: true, frame: frame * slice as u64, scale: 0, swing: Default::default(), oversample: 4 };
        let mut block = Block::default();
        synth.render(&ctx, params, &[], &mut block);
        l.extend_from_slice(&block.l);
        r.extend_from_slice(&block.r);
    }
    (l, r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustfft::FftPlanner;
    use rustfft::num_complex::Complex;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = crate::model::Device::create("String Synth", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// `note` played at `rate` for `seconds`, let go at `release` (seconds).
    fn play(params: &[f32], note: u8, rate: f32, seconds: f32, release: f32) -> Vec<f32> {
        let mut synth = StringSynth::new(rate);
        synth.note_on(NoteOn::held(note, 1.0), params);
        let mut out = Vec::new();
        let slice = super::super::dsp::SLICE;
        for frame in 0..(seconds * rate / slice as f32) as u64 {
            if frame as f32 * slice as f32 / rate >= release {
                synth.note_on(NoteOn::off(note), params);
            }
            let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: slice, tempo: 120.0, playing: true, frame: frame * slice as u64, scale: 0, swing: Default::default(), oversample: 4 };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        out
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    /// The level of each of the first `count` harmonics of `f0` in `x` (at `rate`), in dB.
    fn harmonics(x: &[f32], f0: f64, rate: f64, count: usize) -> Vec<f64> {
        let n = x.len().next_power_of_two() / 2;
        let x = &x[..n];
        let window = |i: usize| {
            let t = TAU * i as f64 / n as f64;
            0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
        };
        let mut s: Vec<Complex<f64>> = x.iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * window(i), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let bin = rate / n as f64;
        (1..=count)
            .map(|h| {
                let k = (h as f64 * f0 / bin).round() as usize;
                let peak = s[k.saturating_sub(4)..=(k + 4).min(n / 2 - 1)].iter().map(|c| c.norm()).fold(0.0, f64::max);
                20.0 * (peak / n as f64).max(1e-12).log10()
            })
            .collect()
    }

    /// The frequency of `x`'s strongest component near `near`, to a hundredth of a cent or so: the
    /// peak bin of a long window, refined between bins.
    fn frequency(x: &[f32], near: f64, rate: f64) -> f64 {
        let n = x.len().next_power_of_two() / 2;
        let mut s: Vec<Complex<f64>> = x[..n].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let bin = rate / n as f64;
        let around = ((near * 0.9 / bin) as usize)..((near * 1.1 / bin) as usize);
        let k = around.max_by(|a, b| s[*a].norm().total_cmp(&s[*b].norm())).unwrap();
        let (l, c, r) = (s[k - 1].norm().ln(), s[k].norm().ln(), s[k + 1].norm().ln());
        (k as f64 + 0.5 * (l - r) / (l - 2.0 * c + r)) * bin
    }

    #[test]
    fn a_plucked_string_is_in_tune_at_any_rate_and_pitch() {
        let params = values(&[(s::BODY, 0.0)]);
        for rate in [44100.0f32, 48000.0, 96000.0] {
            for note in [33u8, 57, 81, 93] {
                let x = play(&params, note, rate, 1.5, 9.0);
                let want = midi_hz(note as f64);
                let got = frequency(&x[(0.2 * rate) as usize..], want, rate as f64);
                let cents = 1200.0 * (got / want).log2();
                assert!(cents.abs() < 1.0, "{note} at {rate}: {cents:.2} cents off");
            }
        }
    }

    #[test]
    fn it_rings_down_over_its_decay_and_damping_dulls_the_highs() {
        let rate = 48000.0;
        let params = values(&[(s::BODY, 0.0), (s::DECAY, 2.0), (s::DAMPING, 0.0)]);
        let x = play(&params, 57, rate, 2.8, 9.0);
        let at = |t: f32| harmonics(&x[(t * rate) as usize..(t * rate) as usize + 16384], 220.0, rate as f64, 1)[0];
        let fall = at(0.3) - at(2.3);
        assert!((fall - 60.0).abs() < 6.0, "the fundamental falls {fall:.1} dB over 2 s of a 2 s decay");
        let bright = |damping: f32| {
            let x = play(&values(&[(s::BODY, 0.0), (s::DAMPING, damping)]), 57, rate, 1.2, 9.0);
            let h = harmonics(&x[(1.0 * rate) as usize..], 220.0, rate as f64, 8);
            h[7] - h[0]
        };
        assert!(bright(0.0) > bright(90.0) + 15.0, "damping takes the eighth harmonic down: {:.1} against {:.1} dB", bright(0.0), bright(90.0));
    }

    /// Both sides of `note` played for `seconds` at 48 kHz.
    fn sides(params: &[f32], note: u8, seconds: f32) -> (Vec<f32>, Vec<f32>) {
        let mut synth = StringSynth::new(48000.0);
        synth.note_on(NoteOn::held(note, 1.0), params);
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for frame in 0..(seconds * 48000.0 / 64.0) as u64 {
            let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4 };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            l.extend_from_slice(&block.l[..64]);
            r.extend_from_slice(&block.r[..64]);
        }
        (l, r)
    }

    #[test]
    fn the_mics_spread_it_and_mix_with_the_body_without_cancelling() {
        let correlation = |(l, r): (Vec<f32>, Vec<f32>)| {
            let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (*x * *y) as f64).sum::<f64>();
            dot(&l, &r) / (dot(&l, &l) * dot(&r, &r)).sqrt()
        };
        for exciter in [s::PLUCK, s::BOW] {
            let with = |edits: &[(usize, f32)]| {
                let mut all = vec![(s::EXCITER, exciter as f32)];
                all.extend_from_slice(edits);
                values(&all)
            };
            let (l, r) = sides(&with(&[(s::MIC_WIDTH, 0.0)]), 52, 0.5);
            assert_eq!(l, r, "{}: no width, no difference", s::EXCITERS[exciter]);
            let (l, r) = sides(&with(&[(s::MIC_MIX, 0.0), (s::BODY, 0.0)]), 52, 0.5);
            assert_eq!(l, r, "{}: the body alone in the middle", s::EXCITERS[exciter]);
            let c = correlation(sides(&with(&[(s::MIC_WIDTH, 100.0), (s::MIC_MIX, 70.0)]), 52, 0.5));
            assert!(c < 0.95, "{}: wide mics spread it: {c:.3}", s::EXCITERS[exciter]);
        }
        // Plucked in the middle, the bridge and the mics a quarter period apart each way once
        // cancelled its note when mixed.
        let fundamental = |blend: f32| {
            let x = play(&values(&[(s::BODY, 0.0), (s::POSITION, 50.0), (s::MIC_MIX, blend), (s::MIC_WIDTH, 0.0)]), 45, 48000.0, 1.0, 9.0);
            harmonics(&x[14400..], midi_hz(45.0), 48000.0, 1)[0]
        };
        let (body, mics, both) = (fundamental(0.0), fundamental(100.0), fundamental(40.0));
        assert!(both > body.min(mics) - 3.0, "mixed {both:.1} dB, the body {body:.1}, the mics {mics:.1}");
    }

    #[test]
    fn plucked_at_its_middle_it_has_no_even_harmonics() {
        let rate = 48000.0;
        let h = |position: f32| {
            let x = play(&values(&[(s::BODY, 0.0), (s::POSITION, position), (s::DAMPING, 0.0)]), 45, rate, 1.0, 9.0);
            harmonics(&x[(0.3 * rate) as usize..], midi_hz(45.0), rate as f64, 4)
        };
        let (middle, near) = (h(50.0), h(13.0));
        assert!(middle[1] < middle[0] - 40.0 && middle[3] < middle[0] - 40.0, "the middle: {middle:?}");
        assert!(near[1] > near[0] - 20.0, "near the bridge: {near:?}");
    }

    #[test]
    fn a_bowed_string_sings_while_bowed_and_stops_when_let_go() {
        let rate = 48000.0;
        let params = values(&[(s::EXCITER, s::BOW as f32), (s::BODY, 0.0), (s::DECAY, 1.0), (s::RELEASE, 100.0)]);
        let x = play(&params, 55, rate, 2.0, 1.2);
        let at = |a: f32, b: f32| rms(&x[(a * rate) as usize..(b * rate) as usize]);
        assert!(at(0.6, 0.8) > 0.02 && (at(0.9, 1.1) / at(0.6, 0.8) - 1.0).abs() < 0.3, "it holds its level: {} then {}", at(0.6, 0.8), at(0.9, 1.1));
        assert!(at(1.6, 2.0) < 1e-3 * at(0.6, 0.8), "and stops once let go: {}", at(1.6, 2.0));
        // At its pitch, not squealing.
        let got = frequency(&x[(0.4 * rate) as usize..(1.15 * rate) as usize], midi_hz(55.0), rate as f64);
        assert!((1200.0 * (got / midi_hz(55.0)).log2()).abs() < 10.0, "bowed at {got} Hz");
        assert!(x.iter().all(|v| v.is_finite() && v.abs() < 1.0));
    }

    #[test]
    fn it_is_as_loud_at_any_rate_and_about_as_loud_across_the_keys() {
        for exciter in [s::PLUCK, s::STRIKE, s::BOW] {
            let params = values(&[(s::EXCITER, exciter as f32), (s::BODY, 0.0)]);
            let loud = |note: u8, rate: f32| rms(&play(&params, note, rate, 0.5, 9.0));
            for note in [40u8, 60, 84] {
                let apart = 20.0 * (loud(note, 48000.0) / loud(note, 96000.0)).log10();
                assert!(apart.abs() < 1.0, "{} {note}: {apart:.2} dB louder at 48 kHz than 96", s::EXCITERS[exciter]);
            }
            let (low, mid, high) = (loud(40, 48000.0), loud(60, 48000.0), loud(84, 48000.0));
            for (note, level) in [(40, low), (84, high)] {
                let apart = 20.0 * (level / mid).log10();
                assert!(apart.abs() < 6.0, "{} {note}: {apart:.1} dB against C3", s::EXCITERS[exciter]);
            }
            assert!(mid > 0.05 && mid < 0.3, "{} at C3: {mid}", s::EXCITERS[exciter]);
        }
    }

    /// The worst jump in the highs (above 8 kHz) of a 20 ms window (longer than a low note's
    /// period, whose highs come as a pulse each time round) over the median of the 20 around it,
    /// in dB, among windows loud enough to hear (−80 dB), and when.
    fn worst_click(x: &[f32], rate: f32) -> (f64, f64) {
        let mut hp = Biquad::default();
        hp.highpass(8000.0, rate as f64);
        let y: Vec<f64> = x.iter().map(|v| hp.run(*v as f64, 0)).collect();
        let n = (0.02 * rate) as usize;
        let e: Vec<f64> = y.chunks(n).map(|c| c.iter().map(|v| v * v).sum::<f64>() / c.len() as f64).collect();
        let mut worst = (f64::MIN, 0.0);
        for k in 10..e.len().saturating_sub(10) {
            if e[k] < 1e-8 {
                continue;
            }
            let mut around: Vec<f64> = (k - 10..k + 10).filter(|j| *j != k).map(|j| e[j] + 1e-12).collect();
            around.sort_by(f64::total_cmp);
            let jump = 10.0 * (e[k] / around[around.len() / 2]).log10();
            if jump > worst.0 {
                worst = (jump, k as f64 * 0.02);
            }
        }
        worst
    }

    #[test]
    fn no_clicks_when_let_go_or_as_the_bow_lifts() {
        for exciter in [s::PLUCK, s::STRIKE, s::BOW] {
            for note in [45u8, 60, 76] {
                let x = play(&values(&[(s::EXCITER, exciter as f32), (s::BODY, 0.0)]), note, 48000.0, 2.0, 1.0);
                // From 100 ms in, past the attack.
                let (jump, at) = worst_click(&x[4800..], 48000.0);
                // The bow let go of the string at once as it lifted: 22 dB at A2.
                assert!(jump < 10.0, "{} {note}: the highs jump {jump:.1} dB at {:.3} s", s::EXCITERS[exciter], at + 0.1);
            }
        }
    }


    #[test]
    fn a_notes_timbre_moves_what_it_maps_for_that_note_alone() {
        use crate::model::ModSource;
        let device = crate::model::Device::create("String Synth", crate::model::Uid(1)).unwrap();
        // Timbre at its top takes a note up an octave (Tune's range is four).
        let routes = [Route { param: s::TUNE, source: ModSource::Timbre, amount: 0.25, scale: device.params[s::TUNE].scale() }];
        let params = values(&[(s::EXCITER, s::BOW as f32), (s::BODY, 0.0)]);
        let note = |timbre: f32| {
            let mut synth = StringSynth::new(48000.0);
            synth.express(&routes);
            synth.note_on(NoteOn::held(57, 1.0).on_channel(2), &params);
            synth.expression(Expression { channel: 2, kind: ExpressionKind::Timbre, value: timbre });
            let mut out = Vec::new();
            for frame in 0..(1.2 * 48000.0 / 64.0) as u64 {
                let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4 };
                let mut block = Block::default();
                synth.render(&ctx, &params, &[], &mut block);
                out.extend_from_slice(&block.l);
            }
            out
        };
        let (up, middle) = (note(1.0), note(0.5));
        let hz = |x: &[f32], near: f64| frequency(&x[(0.4 * 48000.0) as usize..], near, 48000.0);
        assert!((hz(&middle, 220.0) - 220.0).abs() < 2.0, "in the middle it stays: {}", hz(&middle, 220.0));
        assert!((hz(&up, 440.0) - 440.0).abs() < 4.0, "at the top an octave up: {}", hz(&up, 440.0));
    }

    #[test]
    fn its_extremes_play_without_a_fault() {
        // At the top of the keys, played and heard at the bridge or the middle, wide or not: the
        // stretch to the bridge at its shortest once had a mic read a sample less than none back.
        for exciter in [s::PLUCK, s::BOW] {
            for (position, mic, width) in [(2.0, 2.0, 100.0), (2.0, 50.0, 100.0), (50.0, 2.0, 0.0), (50.0, 50.0, 100.0)] {
                let params = values(&[(s::EXCITER, exciter as f32), (s::POSITION, position), (s::MIC_POSITION, mic), (s::MIC_WIDTH, width), (s::MIC_MIX, 100.0), (s::TUNE, 24.0)]);
                for note in [0u8, 60, 108, 127] {
                    for rate in [22050.0f32, 48000.0, 192000.0] {
                        let x = play(&params, note, rate, 0.05, 9.0);
                        assert!(x.iter().all(|v| v.is_finite()), "{} at {note}, {rate}", s::EXCITERS[exciter]);
                    }
                }
            }
        }
    }

    #[test]
    fn the_presets_play_and_stay_under_full_scale() {
        let presets = crate::presets::built_in("String Synth");
        assert!(presets.len() >= 14, "{}", presets.len());
        for preset in presets {
            let mut device = crate::model::Device::create("String Synth", crate::model::Uid(1)).unwrap();
            preset.apply(&mut device);
            let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            for note in [36u8, 60, 84] {
                let x = play(&params, note, 48000.0, 1.5, 1.0);
                let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
                assert!(peak < 1.0 && rms(&x[..48000]) > 0.01, "{} at {note}: peak {peak}, {}", preset.name, rms(&x[..48000]));
            }
        }
    }

    #[test]
    fn a_let_go_note_is_damped_over_the_release() {
        let rate = 48000.0;
        let x = play(&values(&[(s::BODY, 0.0), (s::DECAY, 10.0), (s::RELEASE, 100.0)]), 60, rate, 1.0, 0.3);
        let before = rms(&x[(0.2 * rate) as usize..(0.3 * rate) as usize]);
        let after = rms(&x[(0.5 * rate) as usize..(0.6 * rate) as usize]);
        assert!(after < before * 1e-3, "{before} then {after}");
    }
}
