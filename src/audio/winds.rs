//! The Wind Synth: physical waveguides for seven acoustic wind families — Clarinet, Saxophone,
//! Double Reed, Flute, Whistle, Trumpet, and Horn — with bore/bell/vocal-tract formants,
//! pitch-tracking edge-tone chiff, nonlinear brass wave steepening, organic breath dynamics, and
//! close-mic stereo acoustic air radiation.

use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use super::dsp::{Biquad, Block, Context, Expression, ExpressionKind, Glides, Instrument, NoteOn, Route, Routes, db_to_gain, midi_hz, param, white};
use super::strings::Line;
use super::wind_body::{WindAir, WindFormants};
use crate::audio_data::AudioBuffer;
use crate::model::winds as w;

const VOICES: usize = 8;
/// The most parameters notes' expressions move, and the most keys held at once in Mono or Legato.
const ROUTES: usize = 64;
const HELD: usize = 64;
const SPARE: usize = 2;
const LOWEST: f64 = 20.0;
const SHORTEST: f64 = 2.5;
const STEAL_FADE: f64 = 0.005;
const SILENT: f64 = 1e-5;
/// Output levels for each bore family before formant shaping.
const REED_OUT: f64 = 0.30;
const FLUTE_OUT: f64 = 0.082;
const BRASS_OUT: f64 = 2.4;
/// Reed mechanics: resting opening, pressure sensitivity range, breath pressure range, and reed
/// mechanical resonance. Double reeds sit slightly more pinched for richer upper partials.
const REED_OPEN: f64 = 0.30;
const DOUBLE_REED_OPEN: f64 = 0.25;
const REED_GIVE: (f64, f64) = (0.40, 0.56);
const REED_BREATH: (f64, f64) = (0.40, 0.90);
const REED_RESONANCE: f64 = 2500.0;
/// Wall loss in harmonics of the note (gives the fundamental priority over upper modes).
const WALL_LOSS: f64 = 10.0;
/// Conical reed mouthpiece fraction: wider for sax, narrower for double reeds.
const SAX_BLOW: f64 = 0.36;
const DOUBLE_REED_BLOW: f64 = 0.34;
/// Register hole attenuation and overblown jet shortening.
const HOLE_LOSS: f64 = 0.72;
const OVERBLOWN_JET: f64 = 0.80;
/// Register break frequencies at Tune 0 (Hz).
const CLARINET_BREAK: f64 = 415.0;
const CONE_BREAK: f64 = 350.0;
const FLUTE_BREAK: f64 = 587.0;
const BRASS_PEDAL: f64 = 130.8;
/// Air-jet constants for transverse Flute and fipple Whistle.
const JET_OFFSET_FLUTE: f64 = 0.10;
const JET_OFFSET_WHISTLE: f64 = 0.14;
const FLUTE_DRIVE: (f64, f64) = (3.0, 5.0);
const WHISTLE_DRIVE: (f64, f64) = (2.6, 4.1);
const JET_BEND: f64 = 0.60;
const JET_RESPONSE: f64 = 1.25;
const FLUTE_TRIP: f64 = 1.0;
const FLUTE_TOP: (f64, f64) = (2.2, 4.8);
const WHISTLE_TOP: (f64, f64) = (1.8, 3.6);
/// Brass lip resonator Q and steady opening.
const LIP_Q: f64 = 3.0;
const LIP_REST: f64 = 0.80;
/// Brass bell reflection parameters for Trumpet vs Horn.
const BELL_KEEP: f64 = 0.85;
const TRUMPET_BELL_CUT: f64 = 1350.0;
const HORN_BELL_CUT: f64 = 780.0;
const BELL_OVER: f64 = 1.5;
/// Brass dynamic brightness shelf and nonlinear bore wave steepening.
const BRASSY_AT: f64 = 1200.0;
const TRUMPET_BRASSY: (f64, f64) = (-6.0, 15.0);
const HORN_BRASSY: (f64, f64) = (-8.0, 10.0);
const TRUMPET_STEEP_MS: f64 = 0.13;
const HORN_STEEP_MS: f64 = 0.08;
const LOUDER: f64 = 1.2;
/// Articulation: tongue push overshoot, duration, attack shortening, and Mono re-tongue dip.
const TONGUE_PUSH: f64 = 0.85;
const TONGUE_T: f64 = 0.022;
const TONGUE_QUICK: f64 = 0.72;
const TONGUE_DIP: f64 = 0.22;
/// Flutter tongue rate (Hz) and growl modulation.
const FLUTTER_HZ: f64 = 28.0;
const GROWL_RATIO: f64 = 0.7;
/// Per-instrument growl depth, bore-in noise, direct mouth/chiff noise, and vibrato breath share.
const GROWL_DEPTH: [f64; 7] = [0.40, 0.42, 0.36, 0.38, 0.34, 0.16, 0.18];
const NOISE_IN: [f64; 7] = [0.36, 0.38, 0.30, 0.42, 0.28, 0.20, 0.16];
const NOISE_OUT: [f64; 7] = [0.09, 0.11, 0.07, 0.26, 0.16, 0.04, 0.03];
const VIBRATO_BREATH: [f64; 7] = [0.50, 0.45, 0.45, 0.85, 0.80, 0.28, 0.30];
const PUFF: f64 = 2.4;
/// Vibrato depth (cents), breath swell, onset ramp (s), and rate wander.
const VIBRATO_CENTS: f64 = 40.0;
const VIBRATO_SWELL: f64 = 0.12;
const VIBRATO_IN: f64 = 0.35;
const VIBRATO_WANDER: f64 = 0.08;

#[inline]
fn is_brass(kind: usize) -> bool {
    matches!(kind, w::TRUMPET | w::HORN)
}

#[inline]
fn is_flute(kind: usize) -> bool {
    matches!(kind, w::FLUTE | w::WHISTLE)
}

#[inline]
fn is_cone(kind: usize) -> bool {
    matches!(kind, w::SAX | w::DOUBLE_REED)
}

struct Voice {
    active: bool,
    age: u64,
    note: u8,
    velocity: f64,
    end: f64,
    channel: u8,
    bend: f64,
    released: bool,
    stolen: bool,
    fade: f64,
    /// Playing pitch and glide target (semitones) and glide speed (semitones/s).
    pitch: f64,
    target: f64,
    slide: f64,
    /// Main bore and flute jet / conical mouthpiece bore.
    bore: Line,
    jet: Line,
    /// Bore open-end lowpass, brass lip resonator, and flute jet response filter.
    end_filter: Biquad,
    lips: Biquad,
    jet_filter: Biquad,
    /// Brass radiation, dynamic brassy shelf, bell reflection lowpass, and brass mute.
    radiate: Biquad,
    brassy: Biquad,
    bell: Biquad,
    mute: [Biquad; 2],
    /// Register hole resonator and dual-band breath turbulence (pitch-tracking edge tone + mouth air).
    hole: Biquad,
    edge_turb: Biquad,
    air_turb: Biquad,
    /// Clarinet upper-register tone-hole even-harmonic sheen high-pass.
    clar_hi: Biquad,
    /// Acoustic formant and radiation body for this instrument family.
    formants: WindFormants,
    dc: f64,
    reed_lag: f64,
    wall: f64,
    /// Self-tuning loop ("lipping into tune") state.
    tuning: f64,
    listen: [Biquad; 3],
    heard: f64,
    rose: f64,
    measured: f64,
    /// Breath envelope (linear phase + curved breath), slow organic breath drift, elapsed time,
    /// last tongue time, and RNG seed.
    breath_raw: f64,
    breath: f64,
    breath_drift: f64,
    t: f64,
    tongued: f64,
    noise: u32,
    /// Subtle per-note organic variations and smoothed stereo pan.
    scoop_scale: f64,
    pan_sign: f64,
    pan: f64,
    /// Vibrato and growl oscillator states.
    vibrato: f64,
    wander: f64,
    growl: f64,
    level: f64,
}

impl Voice {
    fn new(len: usize) -> Self {
        Self {
            active: false,
            age: 0,
            note: 0,
            velocity: 0.0,
            end: 0.0,
            channel: 0,
            bend: 0.0,
            released: false,
            stolen: false,
            fade: 1.0,
            pitch: 60.0,
            target: 60.0,
            slide: 0.0,
            bore: Line::new(len),
            jet: Line::new(len),
            end_filter: Biquad::default(),
            lips: Biquad::default(),
            jet_filter: Biquad::default(),
            radiate: Biquad::default(),
            brassy: Biquad::default(),
            bell: Biquad::default(),
            mute: [Biquad::default(); 2],
            hole: Biquad::default(),
            edge_turb: Biquad::default(),
            air_turb: Biquad::default(),
            clar_hi: Biquad::default(),
            formants: WindFormants::default(),
            dc: 0.0,
            reed_lag: 0.0,
            wall: 0.0,
            tuning: 1.0,
            listen: [Biquad::default(); 3],
            heard: 0.0,
            rose: f64::NAN,
            measured: 0.0,
            breath_raw: 0.0,
            breath: 0.0,
            breath_drift: 0.0,
            t: 0.0,
            tongued: 0.0,
            noise: 1,
            scoop_scale: 1.0,
            pan_sign: 0.0,
            pan: 0.0,
            vibrato: 0.0,
            wander: 0.0,
            growl: 0.0,
            level: 0.0,
        }
    }

    fn slur(&mut self, note: NoteOn, bend: f64, glide: f64, tongued: bool) {
        (self.note, self.velocity, self.end, self.channel, self.bend) = (note.pitch, note.velocity as f64, note.end, note.channel, bend);
        self.target = note.pitch as f64;
        self.slide = if glide > 0.0 { (self.target - self.pitch).abs() / glide } else { f64::INFINITY };
        if self.slide == 0.0 || !self.slide.is_finite() {
            self.pitch = self.target;
        }
        if tongued {
            self.tongued = self.t;
            self.breath_raw = self.breath_raw.min(TONGUE_DIP);
            self.breath = self.breath.min(TONGUE_DIP);
        }
    }
}

pub struct WindSynth {
    rate: f64,
    voices: Vec<Voice>,
    counter: u64,
    channels: [[f64; 3]; 16],
    routes: Vec<Route>,
    held: Vec<u8>,
    /// Close-mic acoustic air/bell micro-diffuser and 24 Hz output DC high-pass.
    air: WindAir,
    /// Smoothed active voice energy for polyphonic ensemble headroom without clipping.
    voices_smooth: f64,
    glides: Glides,
}

impl WindSynth {
    pub fn new(sample_rate: f32) -> Self {
        let rate = sample_rate as f64;
        let len = ((12.0 * rate / LOWEST) as usize + 8).next_power_of_two();
        Self {
            rate,
            voices: (0..VOICES + SPARE).map(|_| Voice::new(len)).collect(),
            counter: 0,
            channels: [[0.0; 3]; 16],
            routes: Vec::with_capacity(ROUTES),
            held: Vec::with_capacity(HELD),
            air: WindAir::new(rate),
            voices_smooth: 1.0,
            glides: Glides::new(),
        }
    }

    fn start(&mut self, slot: usize, note: NoteOn) {
        let v = &mut self.voices[slot];
        v.bore.clear();
        v.jet.clear();
        let mut seed = super::dsp::note_seed(&note).wrapping_add((self.counter as u32).wrapping_mul(0x45d9_f3b));
        v.active = true;
        v.age = self.counter;
        v.note = note.pitch;
        v.velocity = note.velocity as f64;
        v.end = note.end;
        v.channel = note.channel;
        v.bend = if note.channel > 0 { self.channels[note.channel as usize & 15][0] } else { 0.0 };
        v.pitch = note.pitch as f64;
        v.target = note.pitch as f64;
        v.slide = 0.0;
        v.released = false;
        v.stolen = false;
        v.fade = 1.0;
        v.end_filter = Biquad::default();
        v.lips = Biquad::default();
        v.jet_filter = Biquad::default();
        v.radiate = Biquad::default();
        v.brassy = Biquad::default();
        v.bell = Biquad::default();
        v.mute = [Biquad::default(); 2];
        v.hole = Biquad::default();
        v.edge_turb = Biquad::default();
        v.air_turb = Biquad::default();
        v.clar_hi = Biquad::default();
        v.formants.clear();
        v.dc = 0.0;
        v.reed_lag = 0.0;
        v.wall = 0.0;
        v.tuning = 1.0;
        v.listen = [Biquad::default(); 3];
        v.heard = 0.0;
        v.rose = f64::NAN;
        v.measured = 0.0;
        v.breath_raw = 0.0;
        v.breath = 0.0;
        v.breath_drift = 0.0;
        v.t = 0.0;
        v.tongued = 0.0;
        v.scoop_scale = 0.75 + 0.5 * white(&mut seed).abs();
        v.pan_sign = if self.counter % 2 == 0 { 1.0 } else { -1.0 };
        v.pan = 0.0;
        v.noise = seed | 1;
        v.vibrato = 0.0;
        v.wander = 0.0;
        v.growl = 0.0;
        v.level = 1.0;
    }
}

/// Phase delay of a one-pole highpass (`x` less a one-pole lowpass with coefficient `cut`).
fn highpass_delay(cut: f64, w: f64) -> f64 {
    use rustfft::num_complex::Complex64;
    let z = Complex64::from_polar(1.0, -w);
    let h = (1.0 - cut) * (1.0 - z) / (1.0 - (1.0 - cut) * z);
    -h.arg() / w
}

/// Phase delay of `x - loss * filter(x)` at `freq`.
fn less_delay(at: (f64, f64), loss: f64, freq: f64, rate: f64) -> f64 {
    use rustfft::num_complex::Complex64;
    let w = TAU * freq / rate;
    let h = Complex64::new(1.0, 0.0) - loss * at.0 * Complex64::from_polar(1.0, -w * at.1);
    -h.arg() / w
}

/// Which bore mode a note at `freq` sounds in (`size = 2^(tune/12)`).
fn mode(kind: usize, register: usize, freq: f64, size: f64) -> usize {
    let (low, high) = if kind == w::CLARINET {
        (1, 3)
    } else if is_brass(kind) {
        (2, 4)
    } else {
        (1, 2)
    };
    match register {
        w::LOW => low,
        w::HIGH => high,
        _ => match kind {
            w::CLARINET => if freq > CLARINET_BREAK * size { 3 } else { 1 },
            w::SAX | w::DOUBLE_REED => if freq > CONE_BREAK * size { 2 } else { 1 },
            w::FLUTE | w::WHISTLE => if freq > FLUTE_BREAK * size { 2 } else { 1 },
            _ => ((freq / (BRASS_PEDAL * size)).round() as usize).clamp(2, 12),
        },
    }
}

#[inline]
fn reed(open: f64, difference: f64, slope: f64) -> f64 {
    (open + slope * difference).clamp(-1.0, 1.0)
}

#[inline]
fn jet(x: f64, drive: f64, offset: f64) -> f64 {
    let t = (drive * x).tanh();
    let t0 = (drive * offset).tanh();
    t - JET_BEND * (t - t0) * (t - t0)
}

/// Brass mutes: Straight, Cup, and Harmon.
fn mute(filters: &mut [Biquad; 2], kind: usize, rate: f64) {
    let peak = |f: &mut Biquad, hz: f64, db: f64, q: f64| {
        let g = 10f64.powf(db / 20.0);
        f.analog([1.0, g / q, 1.0], [1.0, 1.0 / q, 1.0], hz, rate);
    };
    match kind {
        w::STRAIGHT => {
            filters[0].highpass(480.0, rate);
            peak(&mut filters[1], 2250.0, 8.5, 2.2);
        }
        w::CUP => {
            filters[0].lowpass_q(920.0, 0.9, rate);
            peak(&mut filters[1], 560.0, 5.5, 1.5);
        }
        w::HARMON => {
            filters[0].highpass(880.0, rate);
            peak(&mut filters[1], 2650.0, 12.0, 3.1);
        }
        _ => {}
    }
}

impl Instrument for WindSynth {
    fn note_on(&mut self, note: NoteOn, params: &[f32]) {
        let voicing = param(params, w::VOICES, 0.0).round() as usize;
        if note.is_off() {
            self.held.retain(|&n| n != note.pitch);
            if matches!(voicing, w::MONO | w::LEGATO) {
                let back = self.held.last().copied();
                let glide = param(params, w::GLIDE, 30.0) / 1000.0;
                let channels = self.channels;
                if let Some(v) = self.voices.iter_mut().find(|v| v.active && !v.released && !v.stolen && v.note == note.pitch) {
                    match back {
                        Some(n) => v.slur(NoteOn::held(n, v.velocity as f32).on_channel(v.channel), if v.channel > 0 { channels[v.channel as usize & 15][0] } else { 0.0 }, glide, false),
                        None => v.released = true,
                    }
                }
                return;
            }
            for v in self.voices.iter_mut().filter(|v| v.active && v.note == note.pitch && v.end.is_infinite()) {
                v.released = true;
            }
            return;
        }
        self.counter += 1;
        if matches!(voicing, w::MONO | w::LEGATO) {
            if note.end.is_infinite() {
                self.held.retain(|&n| n != note.pitch);
                if self.held.len() == HELD {
                    self.held.remove(0);
                }
                self.held.push(note.pitch);
            }
            let glide = param(params, w::GLIDE, 30.0) / 1000.0;
            let bend = if note.channel > 0 { self.channels[note.channel as usize & 15][0] } else { 0.0 };
            if let Some(v) = self.voices.iter_mut().find(|v| v.active && !v.released && !v.stolen) {
                v.slur(note, bend, glide, voicing == w::MONO);
                return;
            }
        }
        if self.voices.iter().filter(|v| v.active && !v.stolen).count() >= VOICES
            && let Some(v) = self.voices.iter_mut().filter(|v| v.active && !v.stolen).min_by_key(|v| v.age)
        {
            (v.stolen, v.fade) = (true, 1.0);
        }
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
        self.held.clear();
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
        self.held.clear();
        for v in &mut self.voices {
            v.active = false;
        }
    }

    fn render(&mut self, ctx: &Context, params: &[f32], _samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let rate = self.rate;
        let dt = 1.0 / rate;
        let knobs = self.glides.begin(params, ctx.len);
        let kind = (param(params, w::INSTRUMENT, 0.0).round() as usize).min(w::INSTRUMENTS.len() - 1);
        let register = param(params, w::REGISTER, 0.0).round() as usize;
        let muted = param(params, w::MUTE, 0.0).round() as usize;
        let routes = Routes::new(&self.routes);
        let bps = if ctx.playing { ctx.beats_per_sample } else { 0.0 };
        let global = self.channels[0];
        let active_count = self.voices.iter().filter(|v| v.active).count();
        let mut mix_l = [0f64; super::dsp::SLICE];
        let mut mix_r = [0f64; super::dsp::SLICE];
        let mut voice_energy = [0f64; super::dsp::SLICE];
        let drift_c = 1.0 - (-TAU * 0.65 * dt).exp();
        let wander_c = 1.0 - (-TAU * 1.0 * dt).exp();
        let reed_lag_c = 1.0 - (-TAU * REED_RESONANCE / rate).exp();
        let pan_c = 1.0 - (-dt / 0.03).exp();
        let poly_c = 1.0 - (-dt / 0.025).exp();

        for v in self.voices.iter_mut().filter(|v| v.active) {
            let channel = self.channels[v.channel as usize & 15];
            let pressure = (channel[1] + global[1]).clamp(0.0, 1.0);
            if is_brass(kind) {
                mute(&mut v.mute, muted, rate);
            }
            // Solo voices stay centered; polyphonic chords glide smoothly into gentle stereo spread.
            let target_pan = if active_count > 1 { v.pan_sign * 0.22 } else { 0.0 };

            let mut i = 0;
            while i < ctx.len {
                let n = (ctx.len - i).min(16);
                if v.pitch != v.target {
                    let step = v.slide * n as f64 * dt;
                    v.pitch = if (v.target - v.pitch).abs() <= step { v.target } else { v.pitch + step * (v.target - v.pitch).signum() };
                }
                let shift = routes.note(pressure, (channel[2] + global[2]) * 2.0, v.bend + global[0]);
                let p = |index: usize, fallback: f64| shift.value(index, param(params, index, fallback));
                let blow = (p(w::BREATH, 70.0) / 100.0).clamp(0.0, 1.0);
                let embouchure = (p(w::EMBOUCHURE, 50.0) / 100.0).clamp(0.0, 1.0);
                let tone = (p(w::TONE, 50.0) / 100.0).clamp(0.0, 1.0);
                let hiss = (p(w::NOISE, 15.0) / 100.0).clamp(0.0, 1.0);
                let tongue = (p(w::TONGUE, 30.0) / 100.0).clamp(0.0, 1.0);
                let flutter = (p(w::FLUTTER, 0.0) / 100.0).clamp(0.0, 1.0);
                let growl = (p(w::GROWL, 0.0) / 100.0).clamp(0.0, 1.0);
                let attack = p(w::ATTACK, 40.0).max(0.5) / 1000.0 * (1.0 - TONGUE_QUICK * tongue);
                let release = p(w::RELEASE, 120.0).max(1.0) / 1000.0;
                let vibrato = p(w::VIBRATO, 0.0) / 100.0;
                let vibrato_rate = p(w::VIBRATO_RATE, 5.0);
                let tune = p(w::TUNE, 0.0);
                let sensitivity = p(w::VELOCITY, 70.0) / 100.0;
                let size = 2f64.powf(tune / 12.0);
                let gain = (1.0 - sensitivity + sensitivity * v.velocity) * (0.75 + 0.5 * pressure);
                let force = (blow * gain / 0.75).clamp(0.0, 1.0);
                let end_cutoff = 1500.0 * (10000.0f64 / 1500.0).powf(tone);
                if ctx.beat + i as f64 * bps >= v.end {
                    v.released = true;
                }

                // Vibrato comes in smoothly after onset; subtle onset pitch settle simulates real
                // embouchure lock (flutes start slightly sharp on puff, reeds/brass slightly flat).
                let vib_in = (v.t / VIBRATO_IN).min(1.0) * vibrato;
                let vib = (TAU * v.vibrato).sin();
                let breath_share = VIBRATO_BREATH[kind];
                let vib_cents = vib_in * (1.0 - breath_share) * VIBRATO_CENTS * vib;
                let onset_age = (v.t - v.tongued).max(0.0);
                let scoop_base = if is_flute(kind) { 6.0 } else { -8.0 };
                let onset_cents = scoop_base * v.scoop_scale * (0.35 + 0.65 * tongue) * (-onset_age / 0.024).exp();
                let freq = midi_hz(v.pitch + tune + v.bend + global[0] + (vib_cents + onset_cents) / 100.0).clamp(LOWEST, rate * 0.2);

                let mode_n = mode(kind, register, freq, size) as f64;
                let fundamental = freq / mode_n;
                v.end_filter.lowpass_q(end_cutoff.min(rate * 0.45), std::f64::consts::FRAC_1_SQRT_2, rate);
                let (_, turned) = v.end_filter.at(freq, rate);

                // Configure instrument-specific acoustic formants and dual-band breath turbulence.
                v.formants.configure(kind, size, tone, force, rate);
                let (edge_hz, edge_q, air_hz) = match kind {
                    w::FLUTE => ((freq * 2.15).clamp(500.0, rate * 0.38), 1.8, 5200.0_f64.min(rate * 0.42)),
                    w::WHISTLE => ((freq * 2.7).clamp(700.0, rate * 0.38), 2.2, 5600.0_f64.min(rate * 0.42)),
                    w::TRUMPET | w::HORN => ((1350.0 * size.powf(0.4)).clamp(450.0, rate * 0.36), 1.0, 3200.0_f64.min(rate * 0.40)),
                    _ => ((2100.0 * size.powf(0.4)).clamp(650.0, rate * 0.38), 1.1, 4200.0_f64.min(rate * 0.42)),
                };
                v.edge_turb.bandpass(edge_hz, edge_q, rate);
                v.air_turb.bandpass(air_hz, 0.85, rate);
                if kind == w::CLARINET {
                    v.clar_hi.highpass((1450.0 * size.powf(0.55)).clamp(350.0, rate * 0.4), rate);
                }

                // Bore round-trip delay in samples.
                let trip = mode_n
                    * match kind {
                        w::CLARINET => rate / (2.0 * freq),
                        w::FLUTE | w::WHISTLE => FLUTE_TRIP * rate / freq,
                        _ => rate / freq,
                    };
                let lowest = rate / trip;
                // Flute/whistle loop DC high-pass tracks the bore's lowest mode so overblown notes
                // never motorboat below 60 Hz; brass uses 70 Hz as before.
                let flute_dc_hz = (lowest * 0.45).clamp(24.0, 90.0);
                let flute_dc_c = 1.0 - (-TAU * flute_dc_hz / rate).exp();
                let brass_dc_c = 1.0 - (-TAU * 70.0 / rate).exp();
                let blocked = if is_flute(kind) {
                    highpass_delay(flute_dc_c, TAU * lowest / rate)
                } else if is_brass(kind) {
                    highpass_delay(brass_dc_c, TAU * lowest / rate)
                } else {
                    0.0
                };
                let wall_c = 1.0 - (-TAU * (WALL_LOSS * freq).min(rate * 0.45) / rate).exp();
                let wall_delay = if kind == w::CLARINET || is_cone(kind) {
                    let w0 = TAU * freq / rate;
                    ((1.0 - wall_c) * w0.sin()).atan2(1.0 - (1.0 - wall_c) * w0.cos()) / w0
                } else {
                    0.0
                };
                let overblown = mode_n > 1.0 && !is_brass(kind);
                let hole_delay = if overblown {
                    v.hole.bandpass(fundamental, 4.0, rate);
                    less_delay(v.hole.at(freq, rate), HOLE_LOSS, freq, rate)
                } else {
                    0.0
                };
                let bell_cut = if kind == w::HORN { HORN_BELL_CUT } else { TRUMPET_BELL_CUT };
                let bell_delay = if is_brass(kind) {
                    v.bell.lowpass_q((bell_cut * size).max(BELL_OVER * freq).min(rate * 0.45), std::f64::consts::FRAC_1_SQRT_2, rate);
                    v.bell.at(freq, rate).1
                } else {
                    0.0
                };
                let bore = ((trip - blocked - wall_delay - hole_delay - bell_delay - if is_brass(kind) { 0.0 } else { turned }) * v.tuning).max(SHORTEST);
                let cone_frac = if kind == w::DOUBLE_REED { DOUBLE_REED_BLOW } else { SAX_BLOW };
                let mouth_len = if is_cone(kind) { (trip * cone_frac * v.tuning).max(SHORTEST) } else { 0.0 };
                let bore = if is_cone(kind) { (bore - mouth_len).max(SHORTEST) } else { bore };

                // Self-tuning fundamental tracker.
                v.listen[0].highpass(freq * 0.6, rate);
                v.listen[1].lowpass_q(freq * 1.15, std::f64::consts::FRAC_1_SQRT_2, rate);
                v.listen[2].lowpass_q(freq * 1.15, std::f64::consts::FRAC_1_SQRT_2, rate);
                let period = rate / freq;

                let jet_turned = if is_flute(kind) {
                    v.jet_filter.lowpass_q(freq * JET_RESPONSE, 0.5, rate);
                    v.jet_filter.at(freq, rate).1
                } else {
                    0.0
                };
                let jet_delay = (bore / mode_n * (0.35 + 0.3 * embouchure) * if overblown { OVERBLOWN_JET } else { 1.0 } - jet_turned).max(SHORTEST);
                if is_flute(kind) {
                    let top_pair = if kind == w::WHISTLE { WHISTLE_TOP } else { FLUTE_TOP };
                    v.radiate.lowpass_q((freq * (top_pair.0 + (top_pair.1 - top_pair.0) * force)).min(rate * 0.44), std::f64::consts::FRAC_1_SQRT_2, rate);
                }

                let mouth_steady = 0.3 * (0.5 + 0.5 * blow * gain);
                let steep_ms = if kind == w::HORN { HORN_STEEP_MS } else { TRUMPET_STEEP_MS };
                let steep = steep_ms * rate / 1000.0 * force * force;
                if is_brass(kind) {
                    let lip = freq * 2f64.powf((embouchure - 0.5) * 0.5) / v.tuning;
                    let (radius, theta) = ((-PI * lip / (LIP_Q * rate)).exp(), TAU * lip / rate);
                    v.lips.resonator(lip, radius, LIP_REST / mouth_steady.max(0.05) * (1.0 - 2.0 * radius * theta.cos() + radius * radius), rate);
                    v.radiate.analog([0.0, 1.0, 0.0], [0.0, 1.0, 1.0], 2.0 * freq, rate);
                    let brassy_range = if kind == w::HORN { HORN_BRASSY } else { TRUMPET_BRASSY };
                    let shelf = 10f64.powf((brassy_range.0 + (brassy_range.1 - brassy_range.0) * force * force) / 20.0);
                    v.brassy.analog([0.0, shelf, 1.0], [0.0, 1.0, 1.0], BRASSY_AT, rate);
                }

                let damp = |trip: f64| if v.released { 10f64.powf(-3.0 * trip * dt / release) } else { 1.0 };
                let (damp, jet_damp, mouth_damp) = (damp(bore), damp(jet_delay), damp(mouth_len));
                let pulse = tongue * (0.4 + 0.6 * v.velocity) * (-onset_age / TONGUE_T).exp();
                // Extra chiff burst at flute/whistle attack onset.
                let chiff_t = if kind == w::WHISTLE { 0.018 } else { 0.036 };
                let chiff = if is_flute(kind) { (0.4 + 0.6 * tongue) * (-onset_age / chiff_t).exp() } else { 0.0 };
                let puff = 1.0 + PUFF * pulse + 1.8 * chiff;
                let growl_hz = freq * GROWL_RATIO;

                for k in 0..n {
                    // Curved organic breath rise (reaches 1.0 cleanly at `attack`) and smooth release.
                    if v.released {
                        v.breath_raw = (v.breath_raw - dt / release).max(0.0);
                        v.breath = v.breath_raw;
                    } else {
                        v.breath_raw = (v.breath_raw + dt / attack).min(1.0);
                        let inv = 1.0 - v.breath_raw;
                        v.breath = 1.0 - inv * inv;
                    }
                    let r1 = white(&mut v.noise);
                    let r2 = white(&mut v.noise);
                    v.breath_drift += (r1 - v.breath_drift) * drift_c;
                    let human_breath = 1.0 + 0.025 * v.breath_drift.clamp(-1.0, 1.0);

                    v.wander += (r2 - v.wander) * wander_c;
                    v.vibrato = (v.vibrato + vibrato_rate * (1.0 + VIBRATO_WANDER * v.wander.clamp(-1.0, 1.0) * 3.0) * dt).fract();
                    v.growl = (v.growl + growl_hz * dt).fract();

                    // Dual-band breath turbulence: pitch-tracking edge tone + silky high mouth air.
                    let edge_n = v.edge_turb.run(r1, 0);
                    let air_n = v.air_turb.run(r2, 0);
                    let turb_in = 0.70 * edge_n + 0.40 * air_n;
                    let turb_out = if is_flute(kind) { 0.65 * edge_n + 0.55 * air_n } else { 0.55 * edge_n + 0.45 * air_n };

                    let flt = 1.0 - flutter * 0.5 * (0.5 + 0.5 * (TAU * FLUTTER_HZ * v.t).sin());
                    let grw = 1.0 + growl * GROWL_DEPTH[kind] * (2.0 * v.growl - 1.0);
                    let swell = ((1.0 + vib_in * breath_share * VIBRATO_SWELL * vib) * human_breath * flt * grw + hiss * NOISE_IN[kind] * turb_in * v.breath.sqrt() * puff) * (1.0 + TONGUE_PUSH * pulse);
                    let mouth = hiss * NOISE_OUT[kind] * turb_out * v.breath.powf(1.35) * puff * (0.45 + 0.55 * gain);

                    let back = if is_brass(kind) && steep > 0.0 {
                        let about = v.bore.read(bore);
                        v.bore.read(bore - steep * about.clamp(-1.0, 1.0))
                    } else {
                        v.bore.read(bore)
                    };
                    let back = if overblown && !is_cone(kind) { back - HOLE_LOSS * v.hole.run(back, 0) } else { back };

                    let raw_y = match kind {
                        w::SAX | w::DOUBLE_REED => {
                            let breath_steady = REED_BREATH.0 + (REED_BREATH.1 - REED_BREATH.0) * blow * gain;
                            let breath = breath_steady * v.breath * swell;
                            let filtered = v.end_filter.run(back, 0);
                            v.wall += (filtered - v.wall) * wall_c;
                            let from_bell = -0.95 * v.wall;
                            let from_bell = if overblown { from_bell - HOLE_LOSS * v.hole.run(from_bell, 0) } else { from_bell };
                            let from_mouth = v.jet.read(mouth_len);
                            let at_reed = from_bell - from_mouth;
                            let difference = at_reed - breath;
                            let give = REED_GIVE.0 + (REED_GIVE.1 - REED_GIVE.0) * embouchure;
                            let open = if kind == w::DOUBLE_REED { DOUBLE_REED_OPEN } else { REED_OPEN };
                            v.reed_lag += (difference - v.reed_lag) * reed_lag_c;
                            v.jet.write(from_bell * mouth_damp);
                            v.bore.write((breath + difference * reed(open, v.reed_lag, -give / breath_steady) - from_bell) * damp);
                            let bite = if kind == w::DOUBLE_REED { 1.35 * force } else { force };
                            (at_reed + bite * (back - filtered)) * REED_OUT * (0.5 + 0.5 * force)
                        }
                        w::CLARINET => {
                            let breath_steady = REED_BREATH.0 + (REED_BREATH.1 - REED_BREATH.0) * blow * gain;
                            let breath = breath_steady * v.breath * swell;
                            let filtered = v.end_filter.run(back, 0);
                            v.wall += (filtered - v.wall) * wall_c;
                            let difference = -0.95 * v.wall - breath;
                            let give = REED_GIVE.0 + (REED_GIVE.1 - REED_GIVE.0) * embouchure;
                            v.reed_lag += (difference - v.reed_lag) * reed_lag_c;
                            v.bore.write((breath + difference * reed(REED_OPEN, v.reed_lag, -give / breath_steady)) * damp);
                            let base = (back + force * (back - filtered)) * REED_OUT * (0.5 + 0.5 * force);
                            // Above the clarinet's tone-hole cutoff, gentle even harmonics emerge.
                            let hi = v.clar_hi.run(base, 0);
                            base + 0.14 * hi * hi
                        }
                        w::FLUTE | w::WHISTLE => {
                            let (drv, offset) = if kind == w::WHISTLE { (WHISTLE_DRIVE, JET_OFFSET_WHISTLE) } else { (FLUTE_DRIVE, JET_OFFSET_FLUTE) };
                            let drive = drv.0 + (drv.1 - drv.0) * force;
                            let breath = v.breath * swell;
                            let reflected = v.end_filter.run(back, 0);
                            v.dc += (reflected - v.dc) * flute_dc_c;
                            let reflected = reflected - v.dc;
                            v.jet.write(-0.5 * reflected * jet_damp);
                            let deflected = v.jet_filter.run(v.jet.read(jet_delay), 0);
                            let pushed = breath * jet(deflected + offset, drive, offset) + 0.5 * reflected;
                            v.bore.write(pushed * damp);
                            v.radiate.run(back, 0) * FLUTE_OUT * (0.38 + 0.62 * force)
                        }
                        _ => {
                            let mouth_pressure = mouth_steady * v.breath * swell;
                            let returning = BELL_KEEP * v.bell.run(back, 0);
                            let opening = v.lips.run(mouth_pressure - returning, 0).powi(2).min(1.0);
                            let into = opening * mouth_pressure + (1.0 - opening) * returning;
                            v.dc += (into - v.dc) * brass_dc_c;
                            v.bore.write((into - v.dc) * damp);
                            let bell = v.brassy.run(v.radiate.run(v.end_filter.run(back, 0), 0), 0);
                            let bell = if muted == w::OPEN {
                                bell
                            } else {
                                let cut = v.mute[0].run(bell, 0);
                                0.62 * v.mute[1].run(cut, 0)
                            };
                            bell * BRASS_OUT * force.powf(LOUDER)
                        }
                    };

                    // Project bore output through the instrument's acoustic formants & bell radiation.
                    let shaped = v.formants.run(raw_y);
                    let fade = if v.stolen {
                        v.fade = (v.fade - dt / STEAL_FADE).max(0.0);
                        v.fade
                    } else {
                        1.0
                    };
                    let voice_out = (shaped + mouth) * fade;
                    v.pan += (target_pan - v.pan) * pan_c;
                    mix_l[i + k] += voice_out * (1.0 - v.pan);
                    mix_r[i + k] += voice_out * (1.0 + v.pan);
                    voice_energy[i + k] += v.breath * fade;
                    v.level = shaped.abs().max(v.level * (1.0 - dt / 0.05));

                    // Self-tuning fundamental period detector ("lipping into tune").
                    let heard = v.listen.iter_mut().fold(back, |x, f| f.run(x, 0));
                    let now = v.t * rate;
                    if v.heard < 0.0 && heard >= 0.0 {
                        let rose = now - 1.0 + v.heard / (v.heard - heard);
                        let measured = rose - v.rose;
                        if !v.released && back.abs().max(v.level) > 1e-3 && (0.75 * period..1.33 * period).contains(&measured) && (measured / v.measured - 1.0).abs() < 0.05 {
                            v.tuning = (v.tuning * (period / measured).powf(0.1)).clamp(0.8, 1.25);
                        }
                        (v.rose, v.measured) = (rose, measured);
                    }
                    v.heard = heard;
                    v.t += dt;
                }
                i += n;
            }
            if (v.released && v.breath <= 0.0 && v.level < SILENT) || (v.stolen && v.fade <= 0.0) {
                v.active = false;
            }
        }

        // Smooth polyphonic headroom scaling, close-mic air diffusion, 24 Hz output high-pass,
        // volume, and transparent soft safety ceiling above 0.82 so dense chords never hard-clip.
        let soft_ceil = |x: f64| {
            let a = x.abs();
            if a <= 0.82 {
                x
            } else {
                x.signum() * (0.82 + 0.15 * ((a - 0.82) / 0.15).tanh())
            }
        };
        for j in 0..ctx.len {
            let target_voices = voice_energy[j].max(1.0);
            self.voices_smooth += (target_voices - self.voices_smooth) * poly_c;
            let poly_gain = 1.0 / self.voices_smooth.max(1.0).powf(0.55);
            let [l, r] = self.air.run(mix_l[j] * poly_gain, mix_r[j] * poly_gain);
            let vol = db_to_gain(knobs.at(w::VOLUME, j, 0.0));
            out.l[j] += soft_ceil(l * vol) as f32;
            out.r[j] += soft_ceil(r * vol) as f32;
        }
    }
}

/// One note at C3 blown for a second and let go, `seconds` long at `rate`, both sides: for the
/// editor to draw.
pub fn preview(params: &[f32], seconds: f32, rate: f32) -> (Vec<f32>, Vec<f32>) {
    let mut synth = WindSynth::new(rate);
    synth.note_on(NoteOn::held(60, 1.0), params);
    let (mut l, mut r) = (Vec::new(), Vec::new());
    let slice = super::dsp::SLICE;
    for frame in 0..(seconds * rate / slice as f32).ceil() as u64 {
        if frame as f32 * slice as f32 / rate >= 1.0 {
            synth.note_on(NoteOn::off(60), params);
        }
        let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: slice, tempo: 120.0, playing: true, frame: frame * slice as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
        let mut block = Block::default();
        synth.render(&ctx, params, &[], &mut block);
        l.extend_from_slice(&block.l);
        r.extend_from_slice(&block.r);
    }
    (l, r)
}

/// How long the editor draws a note for: blown a second, then let go.
pub fn length(params: &[f32]) -> f32 {
    1.0 + (param(params, w::RELEASE, 120.0) / 1000.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustfft::FftPlanner;
    use rustfft::num_complex::Complex;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = crate::model::Device::create("Wind Synth", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    fn play(params: &[f32], note: u8, rate: f32, seconds: f32, release: f32) -> Vec<f32> {
        let mut synth = WindSynth::new(rate);
        synth.note_on(NoteOn::held(note, 1.0), params);
        let mut out = Vec::new();
        let slice = super::super::dsp::SLICE;
        for frame in 0..(seconds * rate / slice as f32) as u64 {
            if frame as f32 * slice as f32 / rate >= release {
                synth.note_on(NoteOn::off(note), params);
            }
            let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: slice, tempo: 120.0, playing: true, frame: frame * slice as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        out
    }

    fn play_notes(params: &[f32], notes: &[(f32, f32, u8, f32)], rate: f32, seconds: f32) -> Vec<f32> {
        let mut synth = WindSynth::new(rate);
        let mut out = Vec::new();
        let slice = super::super::dsp::SLICE;
        let (mut started, mut ended) = (vec![false; notes.len()], vec![false; notes.len()]);
        for frame in 0..(seconds * rate / slice as f32) as u64 {
            let t = frame as f32 * slice as f32 / rate;
            for (k, n) in notes.iter().enumerate() {
                if !started[k] && t >= n.0 {
                    started[k] = true;
                    synth.note_on(NoteOn::held(n.2, n.3), params);
                }
                if started[k] && !ended[k] && t >= n.1 {
                    ended[k] = true;
                    synth.note_on(NoteOn::off(n.2), params);
                }
            }
            let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: slice, tempo: 120.0, playing: true, frame: frame * slice as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        out
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    fn frequency(x: &[f32], near: f64, rate: f64) -> f64 {
        let n = x.len().next_power_of_two() / 2;
        let mut s: Vec<Complex<f64>> = x[..n].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let bin = rate / n as f64;
        let k = ((near * 0.7 / bin) as usize..(near * 1.4 / bin) as usize).max_by(|a, b| s[*a].norm().total_cmp(&s[*b].norm())).unwrap();
        let (l, c, r) = (s[k - 1].norm().ln(), s[k].norm().ln(), s[k + 1].norm().ln());
        (k as f64 + 0.5 * (l - r) / (l - 2.0 * c + r)) * bin
    }

    fn spectrum(x: &[f32]) -> Vec<f64> {
        let n = x.len();
        let mut s: Vec<Complex<f64>> = x.iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        s[..n / 2].iter().map(|c| c.norm()).collect()
    }

    fn centroid(x: &[f32], rate: f64) -> f64 {
        let n = x.len().next_power_of_two() / 2;
        let s = spectrum(&x[x.len() - n..]);
        let (w, t) = s.iter().enumerate().fold((0.0, 0.0), |(w, t), (k, c)| (w + c * c * k as f64, t + c * c));
        w / t.max(1e-12) * rate / n as f64
    }

    fn off_db(x: &[f32], f0: f32, rate: f32) -> f64 {
        super::super::measure::db(super::super::measure::folded(x, f0, rate))
    }

    fn preset(name: &str) -> Vec<f32> {
        let preset = crate::presets::built_in("Wind Synth").into_iter().find(|p| p.name == name).unwrap();
        let mut d = crate::model::Device::create("Wind Synth", crate::model::Uid(1)).unwrap();
        preset.apply(&mut d);
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    #[test]
    fn every_instrument_speaks_in_tune_holds_and_stops() {
        for (kind, name) in w::INSTRUMENTS.iter().enumerate() {
            let params = values(&[(w::INSTRUMENT, kind as f32), (w::NOISE, 0.0)]);
            for rate in [48000.0f32, 96000.0] {
                for note in [48u8, 60, 72] {
                    let x = play(&params, note, rate, 2.0, 1.2);
                    let at = |a: f32, b: f32| rms(&x[(a * rate) as usize..(b * rate) as usize]);
                    assert!(at(0.6, 0.8) > 0.02, "{name} {note} at {rate} speaks: {}", at(0.6, 0.8));
                    assert!((at(0.9, 1.1) / at(0.6, 0.8) - 1.0).abs() < 0.30, "{name} {note} holds: {} then {}", at(0.6, 0.8), at(0.9, 1.1));
                    assert!(at(1.7, 2.0) < 5e-3 * at(0.6, 0.8), "{name} {note} stops once let go: {}", at(1.7, 2.0));
                    let want = midi_hz(note as f64);
                    let got = frequency(&x[(0.45 * rate) as usize..(1.15 * rate) as usize], want, rate as f64);
                    let cents = 1200.0 * (got / want).log2();
                    assert!(cents.abs() < 12.0, "{name} {note} at {rate}: {cents:.1} cents off ({got:.2} Hz)");
                    assert!(x.iter().all(|v| v.is_finite() && v.abs() < 1.0), "{name} {note} stays under full scale");
                }
            }
        }
    }

    #[test]
    fn instrument_families_have_distinct_acoustic_timbres() {
        let rate = 48000.0;
        let c = |kind: usize| {
            let x = play(&values(&[(w::INSTRUMENT, kind as f32), (w::NOISE, 0.0)]), 60, rate, 1.2, 9.0);
            centroid(&x[(0.5 * rate) as usize..], rate as f64)
        };
        let (clar, sax, oboe, flute, trumpet, horn) = (c(w::CLARINET), c(w::SAX), c(w::DOUBLE_REED), c(w::FLUTE), c(w::TRUMPET), c(w::HORN));
        // Double reed (Oboe) is markedly brighter/more nasal than Sax and Horn; Trumpet brighter than Horn; Flute purer than Double Reed.
        assert!(oboe > sax * 1.15, "double reed brighter than sax: {oboe:.0} vs {sax:.0} Hz");
        assert!(trumpet > horn * 1.35, "trumpet brighter than horn: {trumpet:.0} vs {horn:.0} Hz");
        assert!(flute < oboe * 0.75, "flute purer than double reed: {flute:.0} vs {oboe:.0} Hz");
        // Clarinet retains strong odd harmonics in chalumeau register.
        let x = play(&values(&[(w::INSTRUMENT, w::CLARINET as f32), (w::NOISE, 0.0)]), 48, rate, 1.2, 9.0);
        let n = 32768;
        let s = spectrum(&x[x.len() - n..]);
        let level = |h: f64| {
            let k = (h * midi_hz(48.0) * n as f64 / rate as f64).round() as usize;
            s[k - 3..=k + 3].iter().cloned().fold(0.0, f64::max)
        };
        assert!(level(2.0) < 0.25 * level(1.0) && level(3.0) > level(2.0), "clarinet odd harmonics: h1={} h2={} h3={} (clar centroid {clar:.0} Hz)", level(1.0), level(2.0), level(3.0));
    }

    #[test]
    fn brass_blown_harder_is_louder_and_brighter() {
        let params = preset("Trumpet");
        let blown = |velocity: f32| {
            let mut synth = WindSynth::new(48000.0);
            synth.note_on(NoteOn::held(60, velocity), &params);
            let mut out = Vec::new();
            for frame in 0..(48000 / 64) as u64 {
                let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                let mut block = Block::default();
                synth.render(&ctx, &params, &[], &mut block);
                out.extend_from_slice(&block.l);
            }
            let x = &out[16384..32768];
            (rms(x), centroid(x, 48000.0))
        };
        let ((soft, dull), (loud, bright)) = (blown(0.3), blown(1.0));
        assert!(20.0 * (loud / soft).log10() > 8.0, "{:.1} dB louder", 20.0 * (loud / soft).log10());
        assert!(bright > 1.3 * dull, "{bright:.0} Hz against {dull:.0} Hz");
    }

    #[test]
    fn brass_mutes_colour_the_bell_and_soft_horn_speaks() {
        let rate = 48000.0;
        let base = preset("Trumpet");
        let muted = |m: usize| {
            let mut p = base.clone();
            (p[w::MUTE], p[w::NOISE]) = (m as f32, 0.0);
            let x = play(&p, 60, rate, 1.0, 9.0);
            let s = &x[(0.5 * rate) as usize..];
            (rms(s), centroid(s, rate as f64))
        };
        let (open, open_c) = muted(w::OPEN);
        let (straight, straight_c) = muted(w::STRAIGHT);
        let (cup, cup_c) = muted(w::CUP);
        let (harmon, harmon_c) = muted(w::HARMON);
        assert!(straight_c > 1.3 * open_c && straight < 0.85 * open, "straight: {straight_c:.0} vs {open_c:.0} Hz");
        assert!(harmon_c > 1.6 * open_c && harmon < 0.75 * open, "harmon: {harmon_c:.0} vs {open_c:.0} Hz");
        assert!(cup_c < open_c && cup < open, "cup: {cup_c:.0} vs {open_c:.0} Hz");
        // Soft low French Horn speaks cleanly.
        let horn = preset("French Horn");
        let x = play_notes(&horn, &[(0.0, 9.0, 48, 0.4)], rate, 1.4);
        assert!(rms(&x[(0.6 * rate) as usize..]) > 0.02, "soft C2 horn speaks");
    }

    #[test]
    fn legato_slides_and_mono_retongues() {
        let rate = 48000.0;
        let notes = [(0.0, 1.2, 60u8, 0.8f32), (0.5, 1.0, 67, 0.8)];
        let at = |x: &[f32], a: f32, b: f32| rms(&x[(a * rate) as usize..(b * rate) as usize]);
        let hz = |x: &[f32], t: f32, near: f64| frequency(&x[(t * rate) as usize..(t * rate) as usize + 4096], near, rate as f64);
        let p = values(&[(w::NOISE, 0.0), (w::GLIDE, 30.0), (w::VOICES, w::LEGATO as f32)]);
        let x = play_notes(&p, &notes, rate, 1.5);
        assert!((20.0 * (at(&x, 0.5, 0.55) / at(&x, 0.4, 0.5)).log10()).abs() < 2.0);
        assert!((hz(&x, 0.58, 392.0) - 392.0).abs() < 5.0 && (hz(&x, 1.1, 261.6) - 261.6).abs() < 4.0);
        let p_mono = values(&[(w::NOISE, 0.0), (w::GLIDE, 30.0), (w::VOICES, w::MONO as f32)]);
        let x = play_notes(&p_mono, &notes, rate, 1.5);
        let dip = x[(0.5 * rate) as usize..(0.6 * rate) as usize].chunks(480).map(rms).fold(f32::MAX, f32::min);
        assert!(20.0 * (dip / at(&x, 0.4, 0.5)).log10() < -2.0);
    }

    #[test]
    fn overblown_flute_has_no_sub_60hz_rumble_and_flutter_growl_work() {
        let rate = 48000.0;
        let ob = preset("Overblown Flute");
        let x = play(&ob, 60, rate, 1.2, 9.0);
        let s = spectrum(&x[(0.3 * rate) as usize..(0.3 * rate) as usize + 32768]);
        let bin = rate as f64 / 32768.0;
        let low: f64 = s[1..(60.0 / bin) as usize].iter().map(|v| v * v).sum();
        let total: f64 = s[1..].iter().map(|v| v * v).sum();
        assert!(low / total < 0.05, "overblown flute sub-60 Hz share {:.1}%", low / total * 100.0);

        let x = play(&values(&[(w::NOISE, 0.0), (w::FLUTTER, 100.0)]), 60, rate, 1.2, 9.0);
        let (lo, hi) = x[(0.6 * rate) as usize..].chunks(240).map(rms).fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v), h.max(v)));
        assert!(20.0 * (hi / lo).log10() > 5.0, "flutter modulation");
        let x = play(&values(&[(w::NOISE, 0.0), (w::GROWL, 100.0)]), 60, rate, 1.2, 9.0);
        assert!(off_db(&x, 261.6, rate) > -26.0, "growl roughs reed");
    }

    #[test]
    fn polyphonic_chords_stay_clean_without_clipping() {
        let rate = 48000.0;
        let chord = [(0.0, 1.5, 48u8, 1.0f32), (0.0, 1.5, 55, 1.0), (0.0, 1.5, 60, 1.0), (0.0, 1.5, 64, 1.0), (0.0, 1.5, 67, 1.0), (0.0, 1.5, 72, 1.0)];
        for (kind, name) in w::INSTRUMENTS.iter().enumerate() {
            let p = values(&[(w::INSTRUMENT, kind as f32), (w::VOICES, w::POLY as f32), (w::NOISE, 0.0)]);
            let x = play_notes(&p, &chord, rate, 1.2);
            let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(x.iter().all(|v| v.is_finite()) && peak < 0.85, "{name} 6-note chord peaks at {peak:.3}");
        }
        for p in crate::presets::built_in("Wind Synth") {
            let mut d = crate::model::Device::create("Wind Synth", crate::model::Uid(1)).unwrap();
            p.apply(&mut d);
            d.params[w::VOICES].value = d.params[w::VOICES].normalize(w::POLY as f32);
            let params: Vec<f32> = d.params.iter().map(|p| p.denormalize(p.value)).collect();
            let x = play_notes(&params, &chord, rate, 1.0);
            let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(peak < 0.96, "{} 6-note chord peaks at {peak:.3}", p.name);
        }
    }

    #[test]
    fn the_presets_speak_and_stay_under_full_scale() {
        let presets = crate::presets::built_in("Wind Synth");
        assert!(presets.len() >= 12, "{}", presets.len());
        for preset in presets {
            let mut device = crate::model::Device::create("Wind Synth", crate::model::Uid(1)).unwrap();
            preset.apply(&mut device);
            let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            for note in [48u8, 60, 72] {
                let x = play(&params, note, 48000.0, 1.5, 1.0);
                let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
                let level = rms(&x[24000..48000]);
                assert!(peak < 1.0 && level > 0.02, "{} at {note}: peak {peak}, {level}", preset.name);
            }
        }
    }
}
