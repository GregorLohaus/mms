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
const REED_OUT: f64 = 0.34;
const SAX_OUT: f64 = 0.55;
const DOUBLE_REED_OUT: f64 = 0.50;
const FLUTE_OUT: f64 = 0.082;
const BRASS_OUT: f64 = 1.85;
/// What is left of reeds' and flutes' level at no breath, and the power of it brass rises by: it
/// gets most of its loudness from what brightens it.
const REED_SOFT: f64 = 0.12;
const FLUTE_SOFT: f64 = 0.20;
const LOUDER: f64 = 0.6;
/// Reed mechanics: resting opening, pressure sensitivity range, breath pressure range, and reed
/// mechanical resonance. Double reeds sit slightly more pinched for richer upper partials.
const REED_OPEN: f64 = 0.30;
const DOUBLE_REED_OPEN: f64 = 0.25;
const REED_GIVE: (f64, f64) = (0.40, 0.56);
const REED_BREATH: (f64, f64) = (0.40, 0.90);
const REED_RESONANCE: f64 = 2500.0;
/// Wall loss in harmonics of the note (gives the fundamental priority over upper modes).
const WALL_LOSS: f64 = 10.0;
/// Where along a cone its reed is, low and high: the mouthpiece is a bigger part of a bore with
/// most of its holes open. It gets there between the bore's lowest tones CONE_HIGH (Hz), and is
/// there overblown, where a reed nearer the middle would rather sound the octave above.
const CONE_BLOW: (f64, f64) = (0.28, 0.36);
const CONE_HIGH: (f64, f64) = (340.0, 520.0);
/// How much of a cone is heard at its reed, the rest from its bell: at the reed the harmonics
/// with a node there, the third above all, are all but missing.
const CONE_AT_REED: f64 = 0.2;
/// Reeds' brightness with the breath: a shelf (dB, soft and loud; a clarinet's, a sax's and a
/// double reed's) above this many times the note.
const REED_BRIGHT: [(f64, f64); 3] = [(-20.0, 12.0), (-20.0, 9.0), (-18.0, 12.0)];
const REED_BRIGHT_AT: f64 = 3.0;
/// The Tone's lowpass never closes further than this many times the note, which needs it to sound.
const TONE_LEAST: f64 = 2.5;
/// Register hole attenuation and overblown jet shortening.
const HOLE_LOSS: f64 = 0.72;
const OVERBLOWN_JET: f64 = 0.80;
/// The keys above which each instrument is fingered in its upper register, halfway to the first
/// played there (a clarinet from G#4, a cone from F4, a flute from D5), and brass's fundamental.
/// A key's pitch without the Tune: a bigger instrument breaks lower by as much as it sounds lower.
const CLARINET_BREAK: f64 = 67.5;
const CONE_BREAK: f64 = 64.5;
const FLUTE_BREAK: f64 = 73.5;
const BRASS_PEDAL: f64 = 48.0;
/// How far past a break (semitones) a bend goes before the register changes under a held note.
const BREAK_GIVE: f64 = 0.35;
/// Air-jet constants for transverse Flute and fipple Whistle.
const JET_OFFSET_FLUTE: f64 = 0.10;
const JET_OFFSET_WHISTLE: f64 = 0.14;
const FLUTE_DRIVE: (f64, f64) = (3.0, 5.0);
const WHISTLE_DRIVE: (f64, f64) = (2.6, 4.1);
const JET_BEND: f64 = 0.60;
const JET_RESPONSE: f64 = 1.25;
/// The jet's length in periods at no and full Embouchure. A whistle's windway can't be moved: at
/// less it stays silent when overblown.
const FLUTE_JET: (f64, f64) = (0.35, 0.65);
const WHISTLE_JET: (f64, f64) = (0.42, 0.60);
/// The even harmonics a jet blown off the middle of its edge gives, less the higher the note.
const FLUTE_EVEN: f64 = 0.30;
const WHISTLE_EVEN: f64 = 0.15;
const FLUTE_TRIP: f64 = 1.0;
const FLUTE_TOP: (f64, f64) = (2.2, 4.8);
const WHISTLE_TOP: (f64, f64) = (1.8, 3.6);
/// Brass lip resonator Q, steady opening, and how far (octaves) the Embouchure tunes the lips.
const LIP_Q: f64 = 3.0;
const LIP_BEND: f64 = 0.34;
const LIP_REST: f64 = 0.80;
/// Brass bell reflection parameters for Trumpet vs Horn.
const BELL_KEEP: f64 = 0.85;
const TRUMPET_BELL_CUT: f64 = 1350.0;
const HORN_BELL_CUT: f64 = 780.0;
const BELL_OVER: f64 = 1.5;
/// Brass dynamic brightness shelf and nonlinear bore wave steepening.
const BRASSY_AT: f64 = 1200.0;
const TRUMPET_BRASSY: (f64, f64) = (-6.0, 17.0);
const HORN_BRASSY: (f64, f64) = (-8.0, 13.0);
const TRUMPET_STEEP_MS: f64 = 0.13;
const HORN_STEEP_MS: f64 = 0.08;
/// How much sooner (ms) a crest gets out of the bell than the wave's middle when blown hard, and
/// at most (periods), before it would overtake.
const BELL_STEEP_MS: f64 = 0.5;
const STEEPEST: f64 = 0.15;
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
/// How much of the breath noise comes in pulses, with the air the reed, lips or jet let through.
const AIR_PULSED: f64 = 0.7;
/// How strongly the breath's rise sets each bore going at its pitch.
const SPEAK: [f64; 7] = [0.5, 1.0, 1.0, 0.5, 0.6, 0.4, 0.4];
/// How fast (s) the breath gets to another note's velocity, or to another pressure.
const BREATH_GLIDE: f64 = 0.012;
/// Vibrato depth (cents), breath swell, and onset ramp (s).
const VIBRATO_CENTS: f64 = 100.0;
const VIBRATO_SWELL: f64 = 0.4;
const VIBRATO_IN: f64 = 0.35;
/// How a player drifts: how fast (Hz) the breath and the lips do, and by how much the breath's
/// pressure, the pitch (cents), and the vibrato's rate and depth.
const DRIFT_HZ: (f64, f64) = (1.6, 1.0);
const DRIFT_BREATH: f64 = 0.025;
const DRIFT_CENTS: f64 = 2.0;
const DRIFT_VIBRATO: (f64, f64) = (0.07, 0.12);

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
    /// The bore's mode it is fingered in; 0 to choose it anew.
    mode: usize,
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
    /// Dual-band breath turbulence (pitch-tracking edge tone + mouth air).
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
    /// Breath envelope (linear phase + curved breath), slow organic drift of the breath and of the
    /// lips, elapsed time, last tongue time, and RNG seed.
    breath_raw: f64,
    breath: f64,
    breath_drift: [f64; 2],
    wander: [f64; 2],
    t: f64,
    tongued: f64,
    noise: u32,
    /// Subtle per-note organic variations and smoothed stereo pan.
    scoop_scale: f64,
    pan_sign: f64,
    pan: f64,
    /// Vibrato and growl oscillator states.
    vibrato: f64,
    growl: f64,
    level: f64,
    /// How hard it is blown by its velocity and pressure, gliding; below 0 before the first.
    gain: f64,
    /// The output level and even harmonics it last got to, gliding; level below 0 before the first.
    loud: f64,
    even: f64,
    /// How far the breath has set the bore going, and where in the period.
    spoken: f64,
    phase: f64,
    /// Trips round the bore since it was let go.
    let_go: f64,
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
            mode: 0,
            bore: Line::new(len),
            jet: Line::new(len),
            end_filter: Biquad::default(),
            lips: Biquad::default(),
            jet_filter: Biquad::default(),
            radiate: Biquad::default(),
            brassy: Biquad::default(),
            bell: Biquad::default(),
            mute: [Biquad::default(); 2],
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
            breath_drift: [0.0; 2],
            wander: [0.0; 2],
            t: 0.0,
            tongued: 0.0,
            noise: 1,
            scoop_scale: 1.0,
            pan_sign: 0.0,
            pan: 0.0,
            vibrato: 0.0,
            growl: 0.0,
            level: 0.0,
            gain: -1.0,
            loud: -1.0,
            even: 0.0,
            spoken: 0.0,
            phase: 0.0,
            let_go: 0.0,
        }
    }

    fn slur(&mut self, note: NoteOn, bend: f64, glide: f64, tongued: bool) {
        (self.note, self.velocity, self.end, self.channel, self.bend) = (note.pitch, note.velocity as f64, note.end, note.channel, bend);
        self.target = note.pitch as f64;
        self.mode = 0;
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
        v.mode = 0;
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
        v.breath_drift = [0.0; 2];
        v.wander = [0.0; 2];
        v.t = 0.0;
        v.tongued = 0.0;
        v.scoop_scale = 0.75 + 0.5 * white(&mut seed).abs();
        v.pan_sign = if self.counter % 2 == 0 { 1.0 } else { -1.0 };
        v.pan = 0.0;
        v.noise = seed | 1;
        v.vibrato = 0.0;
        v.growl = 0.0;
        v.level = 1.0;
        v.gain = -1.0;
        v.loud = -1.0;
        v.even = 0.0;
        v.spoken = 0.0;
        v.phase = 0.0;
        v.let_go = 0.0;
    }
}

/// A slow noise around `hz`, worked out every `step` seconds: the coefficient of the two one-pole
/// lowpasses white noise goes through, and the gain that makes it about 1 at most times.
fn drifting(hz: f64, step: f64) -> (f64, f64) {
    let c = 1.0 - (-TAU * hz * step).exp();
    let keep = 1.0 - c;
    (c, (3.0 * (1.0 - keep * keep).powi(3) / (c.powi(4) * (1.0 + keep * keep))).sqrt())
}

/// Phase delay of a one-pole highpass (`x` less a one-pole lowpass with coefficient `cut`).
fn highpass_delay(cut: f64, w: f64) -> f64 {
    use rustfft::num_complex::Complex64;
    let z = Complex64::from_polar(1.0, -w);
    let h = (1.0 - cut) * (1.0 - z) / (1.0 - (1.0 - cut) * z);
    -h.arg() / w
}

/// Which bore mode the key `pitch` sounds in.
fn mode(kind: usize, register: usize, pitch: f64) -> usize {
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
            w::CLARINET => if pitch > CLARINET_BREAK { 3 } else { 1 },
            w::SAX | w::DOUBLE_REED => if pitch > CONE_BREAK { 2 } else { 1 },
            w::FLUTE | w::WHISTLE => if pitch > FLUTE_BREAK { 2 } else { 1 },
            _ => (2f64.powf((pitch - BRASS_PEDAL) / 12.0).round() as usize).clamp(2, 12),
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
            for v in self.voices.iter_mut().filter(|v| v.active && v.note == note.pitch && note.ends(v.end)) {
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

    fn rests(&self, _ctx: &Context, _params: &[f32]) -> Option<super::rest::After> {
        (!self.voices.iter().any(|v| v.active)).then(|| super::rest::After::fed(0.5))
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
        let step = 16.0 * dt;
        let gain_c = 1.0 - (-step / BREATH_GLIDE).exp();
        let (drift_c, drift_by) = drifting(DRIFT_HZ.0, step);
        let (wander_c, wander_by) = drifting(DRIFT_HZ.1, step);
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
                let asked = (1.0 - sensitivity + sensitivity * v.velocity) * (0.75 + 0.5 * pressure);
                v.gain = if v.gain < 0.0 || (asked - v.gain).abs() < 1e-4 { asked } else { v.gain + (asked - v.gain) * gain_c };
                let gain = v.gain;
                let steady = (blow * gain / 0.75).clamp(0.0, 1.0);
                if ctx.beat + i as f64 * bps >= v.end {
                    v.released = true;
                }

                // How the breath and the lips drift.
                let mut drift = |to: &mut [f64; 2], c: f64, by: f64| {
                    to[0] += (white(&mut v.noise) - to[0]) * c;
                    to[1] += (to[0] - to[1]) * c;
                    (to[1] * by).clamp(-2.5, 2.5)
                };
                let breath_drift = drift(&mut v.breath_drift, drift_c, drift_by);
                let wander = drift(&mut v.wander, wander_c, wander_by);
                let human_breath = 1.0 + DRIFT_BREATH * breath_drift;
                let vibrato_rate = vibrato_rate * (1.0 + DRIFT_VIBRATO.0 * wander);
                let vibrato = vibrato * (1.0 + DRIFT_VIBRATO.1 * breath_drift);

                // Vibrato comes in smoothly after onset; subtle onset pitch settle simulates real
                // embouchure lock (flutes start slightly sharp on puff, reeds/brass slightly flat).
                let vib_in = (v.t / VIBRATO_IN).min(1.0) * vibrato;
                let vib = (TAU * v.vibrato).sin();
                let breath_share = VIBRATO_BREATH[kind];
                let vib_cents = vib_in * (1.0 - breath_share) * VIBRATO_CENTS * vib;
                let vib_breath = vib_in * breath_share * VIBRATO_SWELL * vib;
                let force = (steady * (1.0 + vib_breath)).clamp(0.0, 1.0);
                let onset_age = (v.t - v.tongued).max(0.0);
                let scoop_base = if is_flute(kind) { 6.0 } else { -8.0 };
                let onset_cents = scoop_base * v.scoop_scale * (0.35 + 0.65 * tongue) * (-onset_age / 0.024).exp();
                let freq = midi_hz(v.pitch + tune + v.bend + global[0] + (vib_cents + onset_cents + DRIFT_CENTS * wander) / 100.0).clamp(LOWEST, rate * 0.2);

                // The register is the fingering's: chosen by the key, not by where its vibrato and
                // onset take it, and changed under it only by a bend well past the break.
                let key = v.target + v.bend + global[0];
                let fits = mode(kind, register, key - BREAK_GIVE)..=mode(kind, register, key + BREAK_GIVE);
                if v.mode == 0 || !fits.contains(&v.mode) {
                    v.mode = mode(kind, register, key);
                }
                let mode_n = v.mode as f64;
                let fundamental = freq / mode_n;
                let end_cutoff = (1500.0 * (10000.0f64 / 1500.0).powf(tone)).max(TONE_LEAST * freq);
                v.end_filter.lowpass_q(end_cutoff.min(rate * 0.45), std::f64::consts::FRAC_1_SQRT_2, rate);
                let (_, turned) = v.end_filter.at(freq, rate);

                // Configure instrument-specific acoustic formants and dual-band breath turbulence.
                v.formants.configure(kind, size, tone, steady, rate);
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
                let bell_cut = if kind == w::HORN { HORN_BELL_CUT } else { TRUMPET_BELL_CUT };
                let bell_delay = if is_brass(kind) {
                    v.bell.lowpass_q((bell_cut * size).max(BELL_OVER * freq).min(rate * 0.45), std::f64::consts::FRAC_1_SQRT_2, rate);
                    v.bell.at(freq, rate).1
                } else {
                    0.0
                };
                let bore = ((trip - blocked - wall_delay - bell_delay - if is_brass(kind) { 0.0 } else { turned }) * v.tuning).max(SHORTEST);
                let high = if overblown { 1.0 } else { ((fundamental / size - CONE_HIGH.0) / (CONE_HIGH.1 - CONE_HIGH.0)).clamp(0.0, 1.0) };
                let blown_at = CONE_BLOW.0 + (CONE_BLOW.1 - CONE_BLOW.0) * high;
                let mouth_len = if is_cone(kind) { (trip * blown_at * v.tuning).max(SHORTEST) } else { 0.0 };
                let bore = if is_cone(kind) { (bore - mouth_len).max(SHORTEST) } else { bore };
                // The register hole: part of the wave turned round a period sooner. What repeats
                // every period comes back whole; the bore's modes between lose HOLE_LOSS or more.
                let period = rate / freq;
                let sooner = bore - period * v.tuning;
                let hole = if overblown && sooner >= SHORTEST { 0.5 * HOLE_LOSS } else { 0.0 };

                // Self-tuning fundamental tracker.
                v.listen[0].highpass(freq * 0.6, rate);
                v.listen[1].lowpass_q(freq * 1.15, std::f64::consts::FRAC_1_SQRT_2, rate);
                v.listen[2].lowpass_q(freq * 1.15, std::f64::consts::FRAC_1_SQRT_2, rate);

                let jet_turned = if is_flute(kind) {
                    v.jet_filter.lowpass_q(freq * JET_RESPONSE, 0.5, rate);
                    v.jet_filter.at(freq, rate).1
                } else {
                    0.0
                };
                let jet_long = if kind == w::WHISTLE { WHISTLE_JET } else { FLUTE_JET };
                let jet_delay = (bore / mode_n * (jet_long.0 + (jet_long.1 - jet_long.0) * embouchure) * if overblown { OVERBLOWN_JET } else { 1.0 } - jet_turned).max(SHORTEST);
                if is_flute(kind) {
                    let top_pair = if kind == w::WHISTLE { WHISTLE_TOP } else { FLUTE_TOP };
                    v.radiate.lowpass_q((freq * (top_pair.0 + (top_pair.1 - top_pair.0) * force)).min(rate * 0.44), std::f64::consts::FRAC_1_SQRT_2, rate);
                }

                if kind == w::CLARINET || is_cone(kind) {
                    let (soft, hard) = REED_BRIGHT[kind];
                    let shelf = 10f64.powf((soft + (hard - soft) * force) / 20.0);
                    v.brassy.analog([shelf, (2.0 * shelf).sqrt(), 1.0], [1.0, 2f64.sqrt(), 1.0], (REED_BRIGHT_AT * freq).max(700.0 * size), rate);
                }
                // The level and the even harmonics glide over the steps they are worked out in.
                let loud = match kind {
                    w::CLARINET => REED_OUT * (REED_SOFT + (1.0 - REED_SOFT) * force),
                    w::SAX => SAX_OUT * (REED_SOFT + (1.0 - REED_SOFT) * force),
                    w::DOUBLE_REED => DOUBLE_REED_OUT * (REED_SOFT + (1.0 - REED_SOFT) * force),
                    w::FLUTE | w::WHISTLE => FLUTE_OUT * (FLUTE_SOFT + (1.0 - FLUTE_SOFT) * force),
                    _ => BRASS_OUT * force.powf(LOUDER),
                };
                // Overblown, the jet meets the edge the other way round.
                let even = match kind {
                    w::FLUTE => FLUTE_EVEN,
                    w::WHISTLE => WHISTLE_EVEN,
                    _ => 0.0,
                } * (0.4 + 0.8 * force) * (262.0 / freq).powf(0.7).min(1.6) * if overblown { -1.0 } else { 1.0 };
                let from = if v.loud < 0.0 { (loud, even) } else { (v.loud, v.even) };
                (v.loud, v.even) = (loud, even);
                let speak = SPEAK[kind] * if overblown && is_cone(kind) { 0.7 } else { 1.0 } * trip / (attack * rate).max(trip);
                let mouth_steady = 0.3 * (0.5 + 0.5 * blow * gain);
                let bell_steep = (BELL_STEEP_MS * rate / 1000.0 * force * force).min(STEEPEST * period);
                let steep_ms = if kind == w::HORN { HORN_STEEP_MS } else { TRUMPET_STEEP_MS };
                let steep = steep_ms * rate / 1000.0 * force * force;
                if is_brass(kind) {
                    let lip = freq * 2f64.powf((embouchure - 0.5) * LIP_BEND) / v.tuning;
                    let (radius, theta) = ((-PI * lip / (LIP_Q * rate)).exp(), TAU * lip / rate);
                    v.lips.resonator(lip, radius, LIP_REST / mouth_steady.max(0.05) * (1.0 - 2.0 * radius * theta.cos() + radius * radius), rate);
                    v.radiate.analog([0.0, 1.0, 0.0], [0.0, 1.0, 1.0], 2.0 * freq, rate);
                    let brassy_range = if kind == w::HORN { HORN_BRASSY } else { TRUMPET_BRASSY };
                    let shelf = 10f64.powf((brassy_range.0 + (brassy_range.1 - brassy_range.0) * force * force) / 20.0);
                    v.brassy.analog([0.0, shelf, 1.0], [0.0, 1.0, 1.0], BRASSY_AT, rate);
                }

                // Let go, the bore is damped over its first trip: at once would be a click.
                if v.released {
                    v.let_go += n as f64 / trip;
                }
                let damp = |trip: f64| if v.released { 10f64.powf(-3.0 * trip * dt / release * v.let_go.min(1.0)) } else { 1.0 };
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
                    v.vibrato = (v.vibrato + vibrato_rate * dt).fract();
                    v.growl = (v.growl + growl_hz * dt).fract();

                    // Dual-band breath turbulence: pitch-tracking edge tone + silky high mouth air.
                    let edge_n = v.edge_turb.run(r1, 0);
                    let air_n = v.air_turb.run(r2, 0);
                    let turb_in = 0.70 * edge_n + 0.40 * air_n;
                    let turb_out = if is_flute(kind) { 0.65 * edge_n + 0.55 * air_n } else { 0.55 * edge_n + 0.45 * air_n };

                    let flt = 1.0 - flutter * 0.5 * (0.5 + 0.5 * (TAU * FLUTTER_HZ * v.t).sin());
                    let grw = 1.0 + growl * GROWL_DEPTH[kind] * (2.0 * v.growl - 1.0);
                    let swell = ((1.0 + vib_breath) * human_breath * flt * grw + hiss * NOISE_IN[kind] * turb_in * v.breath.sqrt() * puff) * (1.0 + TONGUE_PUSH * pulse);
                    let mouth = hiss * NOISE_OUT[kind] * turb_out * (if v.breath < 1.0 { v.breath.powf(1.35) } else { 1.0 }) * puff * (0.45 + 0.55 * gain);

                    let back = if is_brass(kind) && steep > 0.0 {
                        let about = v.bore.read(bore);
                        v.bore.read(bore - steep * about.clamp(-1.0, 1.0))
                    } else {
                        v.bore.read(bore)
                    };
                    let back = if hole > 0.0 { back + hole * (v.bore.read(sooner) - back) } else { back };
                    // What starts the note: the breath's rise sets the bore going at its pitch.
                    let start = if v.spoken < 1.0 {
                        v.spoken += 1.0 / (attack * rate).max(trip);
                        v.phase = (v.phase + freq * dt).fract();
                        let turn = TAU * v.phase;
                        // A cone's wave is near a saw: from a sine it takes a fifth of a second to.
                        speak * if is_cone(kind) { turn.sin() + 0.5 * (2.0 * turn).sin() + (3.0 * turn).sin() / 3.0 } else { turn.sin() }
                    } else {
                        0.0
                    };
                    let along = (k + 1) as f64 / n as f64;
                    let level = from.0 + (loud - from.0) * along;

                    // The sound, and how much air is let through to make it, about 1.
                    let (raw_y, air) = match kind {
                        w::SAX | w::DOUBLE_REED => {
                            let breath_steady = REED_BREATH.0 + (REED_BREATH.1 - REED_BREATH.0) * blow * gain;
                            let breath = breath_steady * v.breath * swell;
                            let filtered = v.end_filter.run(back, 0);
                            v.wall += (filtered - v.wall) * wall_c;
                            let from_bell = -0.95 * v.wall;
                            let from_mouth = v.jet.read(mouth_len);
                            let at_reed = from_bell - from_mouth;
                            let difference = at_reed - breath;
                            let give = REED_GIVE.0 + (REED_GIVE.1 - REED_GIVE.0) * embouchure;
                            let open = if kind == w::DOUBLE_REED { DOUBLE_REED_OPEN } else { REED_OPEN };
                            v.reed_lag += (difference - v.reed_lag) * reed_lag_c;
                            v.jet.write(from_bell * mouth_damp);
                            let turned = reed(open, v.reed_lag, -give / breath_steady);
                            v.bore.write((breath + difference * turned - from_bell + breath_steady * start) * damp);
                            let bite = if kind == w::DOUBLE_REED { 1.35 * force } else { force };
                            let x = CONE_AT_REED * at_reed + (1.0 - CONE_AT_REED) * back + bite * (back - filtered);
                            (v.brassy.run(x, 0) * level, -difference * (1.0 - turned) / breath_steady * 2.5)
                        }
                        w::CLARINET => {
                            let breath_steady = REED_BREATH.0 + (REED_BREATH.1 - REED_BREATH.0) * blow * gain;
                            let breath = breath_steady * v.breath * swell;
                            let filtered = v.end_filter.run(back, 0);
                            v.wall += (filtered - v.wall) * wall_c;
                            let difference = -0.95 * v.wall - breath;
                            let give = REED_GIVE.0 + (REED_GIVE.1 - REED_GIVE.0) * embouchure;
                            v.reed_lag += (difference - v.reed_lag) * reed_lag_c;
                            let turned = reed(REED_OPEN, v.reed_lag, -give / breath_steady);
                            v.bore.write((breath + difference * turned + breath_steady * start) * damp);
                            let base = v.brassy.run(back + force * (back - filtered), 0) * level;
                            // Above the clarinet's tone-hole cutoff, gentle even harmonics emerge.
                            let hi = v.clar_hi.run(base, 0);
                            (base + 0.14 * hi * hi, -difference * (1.0 - turned) / breath_steady * 2.5)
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
                            let blown = jet(deflected + offset, drive, offset);
                            let pushed = breath * (blown + start) + 0.5 * reflected;
                            v.bore.write(pushed * damp);
                            let out = v.bore.read(bore * 0.5);
                            // Squared below, so without the steady part a jet off the middle has.
                            v.wall += (out - v.wall) * flute_dc_c;
                            let out = out - v.wall;
                            let even = from.1 + (even - from.1) * along;
                            (v.radiate.run(out + even * out * out, 0) * level, 1.0 + 0.8 * blown.clamp(-1.0, 1.0))
                        }
                        _ => {
                            let mouth_pressure = mouth_steady * v.breath * swell;
                            let returning = BELL_KEEP * v.bell.run(back, 0);
                            let opening = v.lips.run(mouth_pressure - returning, 0).powi(2).min(1.0);
                            let into = opening * mouth_pressure + (1.0 - opening) * returning;
                            v.dc += (into - v.dc) * brass_dc_c;
                            v.bore.write((into - v.dc + mouth_steady * start) * damp);
                            let out = v.bore.read(bore * 0.5);
                            let out = v.bore.read(bore * 0.5 - bell_steep * (out / mouth_steady).clamp(-1.5, 1.5));
                            let bell = v.brassy.run(v.radiate.run(v.end_filter.run(out, 0), 0), 0);
                            let bell = if muted == w::OPEN {
                                bell
                            } else {
                                let cut = v.mute[0].run(bell, 0);
                                (if muted == w::HARMON { 0.5 } else { 0.62 }) * v.mute[1].run(cut, 0)
                            };
                            (bell * level, 2.0 * opening)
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
                    let voice_out = (shaped + mouth * (1.0 - AIR_PULSED + AIR_PULSED * air)) * fade;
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

    /// `x`'s pitch in cents from `near` every 512 samples, over 2048 at a time (at 48 kHz).
    fn pitches(x: &[f32], near: f64) -> Vec<f64> {
        x.windows(2048).step_by(512).map(|x| 1200.0 * (frequency(x, near, 48000.0) / near).log2()).collect()
    }

    /// The level of `x`'s harmonic `h` of `hz` against its first (dB, at 48 kHz).
    fn harmonic(x: &[f32], hz: f64, h: f64) -> f64 {
        let n = 16384;
        let s = spectrum(&x[x.len() - n..]);
        let level = |h: f64| {
            let k = (h * hz * n as f64 / 48000.0).round() as usize;
            s[k - 3..=k + 3].iter().cloned().fold(0.0, f64::max)
        };
        20.0 * (level(h) / level(1.0)).log10()
    }

    #[test]
    fn a_note_at_a_register_break_stays_in_its_register() {
        // F4 on a cone and D5 on a flute, right above their breaks, with vibrato. Saxes and double
        // reeds went from 692 cents below to 1250 above, a trumpet's D5 ±37 and a flute's ±30, as
        // the vibrato took them over the break and back.
        for (kind, note) in [(w::CLARINET, 68u8), (w::SAX, 65), (w::DOUBLE_REED, 65), (w::FLUTE, 74), (w::WHISTLE, 74), (w::TRUMPET, 74), (w::HORN, 74)] {
            let p = values(&[(w::INSTRUMENT, kind as f32), (w::NOISE, 0.0), (w::VIBRATO, 25.0)]);
            let x = play(&p, note, 48000.0, 1.6, 9.0);
            let heard = pitches(&x[9600..], midi_hz(note as f64));
            let (low, high) = heard.iter().fold((f64::MAX, f64::MIN), |(l, h), c| (l.min(*c), h.max(*c)));
            assert!(low > -30.0 && high < 30.0, "{} at {note}: {low:.0} to {high:.0} cents", w::INSTRUMENTS[kind]);
        }
    }

    #[test]
    fn a_cone_over_its_octave_key_is_one_note() {
        // The register hole left the bore's other modes in: an oboe's G#4 had as much as -18 dB
        // of what isn't its harmonics, its D5 -23 dB.
        for note in [68u8, 74] {
            let p = values(&[(w::INSTRUMENT, w::DOUBLE_REED as f32), (w::NOISE, 0.0)]);
            let x = play(&p, note, 48000.0, 1.2, 9.0);
            let off = off_db(&x, midi_hz(note as f64) as f32, 48000.0);
            assert!(off < -38.0, "{note}: {off:.1} dB off its harmonics");
        }
    }

    #[test]
    fn every_key_sounds_at_any_embouchure_and_tone() {
        // Over 1525 settings and keys from C1 to C7 the clarinet was silent, or played another
        // note, in 86, the sax 112, double reed 133, flute 126, whistle 160, trumpet 189, horn 192.
        for (kind, name) in w::INSTRUMENTS.iter().enumerate() {
            for (embouchure, tone) in [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0)] {
                let p = values(&[(w::INSTRUMENT, kind as f32), (w::NOISE, 0.0), (w::EMBOUCHURE, embouchure), (w::TONE, tone)]);
                for note in [41u8, 53, 66, 78, 88] {
                    let x = play(&p, note, 48000.0, 0.8, 9.0);
                    let (level, want) = (rms(&x[28800..]), midi_hz(note as f64));
                    let cents = 1200.0 * (frequency(&x[x.len() - 16384..], want, 48000.0) / want).log2();
                    assert!(level > 0.01 && cents.abs() < 20.0, "{name} {note}, Embouchure {embouchure}, Tone {tone}: {level:.4}, {cents:.0} cents");
                }
            }
        }
    }

    #[test]
    fn notes_speak_as_fast_as_they_are_blown() {
        // At the Attack's 40 ms it took a clarinet 87 ms on average to get to 80% of its level, a
        // sax 109, a double reed 113, a flute 115, a whistle 180, a trumpet 125 and a horn 124.
        for (kind, name) in w::INSTRUMENTS.iter().enumerate() {
            let p = values(&[(w::INSTRUMENT, kind as f32), (w::NOISE, 0.0)]);
            let mut took = 0.0;
            for note in [48u8, 60, 72, 84] {
                let x = play(&p, note, 48000.0, 1.0, 9.0);
                let steady = rms(&x[24000..]);
                took += x.windows(960).step_by(48).position(|x| rms(x) > 0.8 * steady).unwrap() as f64 / 4.0;
            }
            assert!(took < 75.0, "{name}: {took:.0} ms");
        }
    }

    #[test]
    fn reeds_blown_harder_are_louder_and_brighter() {
        // From a velocity of 0.2 to 1 a clarinet got only 4.5 dB louder, its spectrum's middle
        // going from 364 to 384 Hz; a sax and an oboe about the same.
        for kind in [w::CLARINET, w::SAX, w::DOUBLE_REED] {
            let p = values(&[(w::INSTRUMENT, kind as f32), (w::NOISE, 0.0)]);
            let blown = |velocity: f32| {
                let x = play_notes(&p, &[(0.0, 9.0, 60, velocity)], 48000.0, 1.0);
                (rms(&x[24000..]), centroid(&x, 48000.0))
            };
            let ((soft, dull), (loud, bright)) = (blown(0.2), blown(1.0));
            let louder = 20.0 * (loud / soft).log10();
            assert!(louder > 7.0 && bright > 1.25 * dull, "{}: {louder:.1} dB, {dull:.0} to {bright:.0} Hz", w::INSTRUMENTS[kind]);
        }
    }

    #[test]
    fn cones_have_their_third_harmonic_and_flutes_their_second() {
        // Heard at the reed, a sax's third harmonic was 15 to 18 dB under its first and a double
        // reed's 20 to 32; a flute's second was 17 to 19 dB under, weaker than its third.
        for (kind, note) in [(w::SAX, 55u8), (w::SAX, 60), (w::DOUBLE_REED, 55), (w::DOUBLE_REED, 60)] {
            let x = play(&values(&[(w::INSTRUMENT, kind as f32), (w::NOISE, 0.0)]), note, 48000.0, 1.0, 9.0);
            let third = harmonic(&x, midi_hz(note as f64), 3.0);
            assert!(third > -8.0, "{} {note}: {third:.1} dB", w::INSTRUMENTS[kind]);
        }
        let x = play(&values(&[(w::INSTRUMENT, w::FLUTE as f32), (w::NOISE, 0.0)]), 60, 48000.0, 1.0, 9.0);
        let (second, third) = (harmonic(&x, midi_hz(60.0), 2.0), harmonic(&x, midi_hz(60.0), 3.0));
        assert!(second > -11.0 && second > third, "flute: {second:.1}, {third:.1} dB");
    }

    #[test]
    fn vibrato_is_heard() {
        // The presets' were 3 to 8 cents either way, and a flute's breath swelled it 0.4 dB.
        for name in ["Alto Sax", "Trumpet"] {
            let mut p = preset(name);
            p[w::NOISE] = 0.0;
            let x = play(&p, 60, 48000.0, 2.0, 9.0);
            let heard = pitches(&x[28800..], midi_hz(60.0));
            let (low, high) = heard.iter().fold((f64::MAX, f64::MIN), |(l, h), c| (l.min(*c), h.max(*c)));
            assert!((20.0..70.0).contains(&(high - low)), "{name}: {low:.0} to {high:.0} cents");
        }
        let mut p = preset("Flute");
        p[w::NOISE] = 0.0;
        let x = play(&p, 60, 48000.0, 2.0, 9.0);
        let (low, high) = x[28800..].windows(960).step_by(480).map(rms).fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v), h.max(v)));
        let swell = 20.0 * (high / low).log10();
        assert!((1.5..6.0).contains(&swell), "flute: {swell:.1} dB");
    }

    #[test]
    fn the_presets_are_as_loud_as_each_other() {
        // They were up to 10 dB apart: saxes at -13 dB, a French horn at -22.6 (K-weighted).
        let levels: Vec<(String, f32)> = crate::presets::built_in("Wind Synth")
            .into_iter()
            .map(|p| {
                let params = preset(&p.name);
                let mean = [55u8, 64, 72, 79].map(|note| rms(&play_notes(&params, &[(0.0, 9.0, note, 0.8)], 48000.0, 1.0)[24000..])).iter().map(|v| 20.0 * v.log10()).sum::<f32>() / 4.0;
                (p.name.to_string(), mean)
            })
            .collect();
        for (name, level) in &levels {
            assert!((-22.5..-15.5).contains(level), "{name}: {level:.1} dB of {levels:?}");
        }
    }
}
