//! The Drum Synth: one drum, from a tuned tone, filtered noise, the metal of square waves, a
//! struck membrane, plate or bar (a physical model) and a click, each falling over its own decay.
//! The tone, the model and the click sound in the middle; Width spreads the noise, the metal and the
//! model's snares, each side its own.

use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use super::dsp::{Block, Context, Glides, Instrument, NoteOn, db_to_gain, param, white};
use super::filter::{Stage, Svf, warped};
use super::modal::{Body, Shape, Strike};
use super::synth::{Level, band_limited_square, square_level};
use crate::audio_data::AudioBuffer;
use crate::model::drum;

/// How many hits ring over each other; and room for those cut off to fade out in, as the hits after
/// them start.
const RINGING: usize = 8;
const VOICES: usize = RINGING + 4;
/// How long a choked or stolen hit takes to fade out.
const FADE: f64 = 0.004;
/// The attack of every part, just long enough not to click.
const ATTACK: f64 = 0.0003;
/// A part falls as evenly as a capacitor empties or a drum rings down: 30 dB over its decay, and is
/// over after twice that, 60 dB down.
const OVER: f64 = 2.0;
const OVER_LEVEL: f64 = 0.001;
/// The six square waves of the metal, as ratios of its pitch: the 808's.
const METAL: [f64; 6] = [1.0, 1.4826, 1.8004, 2.5459, 2.6303, 3.8968];
/// How far apart the two sides' metal is tuned at full width, as a fraction of its pitch.
const METAL_SPREAD: f64 = 0.006;
/// The two of the six an 808's cowbell sounds, and how loud they are against the six.
const COWBELL: [usize; 2] = [4, 5];
const COWBELL_LEVEL: f64 = 0.29;
/// How loud the six multiplied in pairs are against the six summed, and how high what multiplying
/// adds reaches.
const RING_LEVEL: f64 = 0.236;
const TOP_RING: f64 = 20000.0;
/// How loud the model is against its modes' own level, and its snares against it.
const MODEL_LEVEL: f64 = 0.7;
const SNARE_LEVEL: f64 = 1.0;
/// How far the head moves where the snares rattle as hard as it moves; a smaller move shakes them
/// more than that, by its square root.
const SNARE_FULL: f64 = 0.9;
/// The rate noise is as loud at: elsewhere it is scaled so its power per Hz is the same.
const NOISE_RATE: f64 = 48000.0;
/// Pink noise's poles and their gains at 44.1 kHz (P. Kellet's), then its level, so it has white's
/// power between 20 Hz and 20 kHz.
const PINK_POLES: [f64; 3] = [0.99765, 0.96300, 0.57000];
const PINK_GAINS: [f64; 3] = [0.0990460, 0.2965164, 1.0526913];
const PINK_DIRECT: f64 = 0.1848;
const PINK_LEVEL: f64 = 0.364;
/// How many grains a second Crackle has at the top of its envelope.
const GRAINS: f64 = 3000.0;
/// How quickly the snares stop rattling after the model's head stops moving them.
const SNARE_FALL: f64 = 0.02;
/// Where the snares' rattle is loudest: a wide band, about 2 to 8 kHz.
const SNARE_BAND: f64 = 4000.0;
/// How far the overtone moves the tone's phase at full FM, in turns; the cutoff envelope's reach
/// in octaves at full; how many octaves down a silent hit's cutoff goes at full Vel Cutoff; and
/// how far full Variation wanders in cents, dB (only down, so a hit tuned to full scale stays
/// under it) and octaves.
const FM_DEPTH: f64 = 0.5;
const ENV_OCTAVES: f64 = 4.0;
const VEL_OCTAVES: f64 = 2.0;
const VARY_CENTS: f64 = 50.0;
const VARY_DB: f64 = 3.0;
const VARY_OCTAVES: f64 = 0.5;
/// And how far across the model full Variation moves where it is struck, and how hard the mallet is.
const VARY_PLACE: f64 = 0.3;
/// A sample plays whole for this many of its decays, then fades over one.
const SAMPLE_HOLD: f64 = 4.0;
/// The click: how many cycles of its tone it is, and how loud at full.
const CLICK_CYCLES: f64 = 2.0;
const CLICK_GAIN: f64 = 0.4;
/// The rate Crush counts the samples it holds at, so it sounds the same at any.
const CRUSH_RATE: f64 = 48000.0;
/// How many octaves down a silent hit's metal's top goes at full Vel Cutoff.
const METAL_VEL_OCTAVES: f64 = 1.0;
/// How far the metal's top falls over its decay, in octaves: its highest partials die first.
const METAL_DULLS: f64 = 0.6;
/// How hard the wash's noise drives the model at full, and where the tone tilt turns.
const WASH: f64 = 0.02;
const TILT_HZ: f64 = 1000.0;

/// How long the end of a fall is eased out over, in seconds: one that falls late is still loud there.
const EASE: f64 = 0.004;

/// A level that rises over `attack`, stays for `hold` and falls over `decay`, bent by `curve`.
fn amp_at(t: f64, attack: f64, hold: f64, decay: f64, curve: f64) -> f64 {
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

/// How much of a fall in pitch over `time` is left `t` into it.
fn sweep_at(t: f64, time: f64, curve: f64) -> f64 {
    let x = (t / time.max(1e-6)).min(1.0);
    (1.0 - x).powf(2f64.powf(curve.clamp(-1.0, 1.0) * 3.0))
}

/// From 0 to 1 with no corner at either end.
fn ease(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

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
    noise_type: usize,
    noise_filter: usize,
    noise_cutoff: f64,
    noise_k: f64,
    noise_decay: f64,
    bursts: usize,
    burst_gap: f64,
    metal_level: f64,
    metal_type: usize,
    metal_pitch: f64,
    metal_tone: f64,
    metal_decay: f64,
    model_level: f64,
    model: Shape,
    model_pitch: f64,
    model_decay: f64,
    model_damping: f64,
    model_position: f64,
    model_hardness: f64,
    model_tension: f64,
    click_tone: f64,
    width: f64,
    choke: bool,
    gate: bool,
    release: f64,
    velocity: f64,
    /// Every part's attack.
    attack: f64,
    /// The overtone moving the tone's phase, in turns at full; the second pitch stage, in
    /// semitones, and its time.
    fm: f64,
    bend: f64,
    bend_time: f64,
    /// The noise's cutoff envelope in octaves and its time; whether its filter is run twice.
    noise_env: f64,
    noise_env_time: f64,
    noise_poles: bool,
    metal_sweep: f64,
    metal_sweep_time: f64,
    wash: f64,
    sample_level: f64,
    sample_pitch: f64,
    sample_start: f64,
    sample_decay: f64,
    flam: f64,
    flam_time: f64,
    vel_sweep: f64,
    vel_noise: f64,
    vel_cutoff: f64,
    vel_drive: f64,
    variation: f64,
    drive_type: usize,
    tone_tilt: f64,
}

impl Settings {
    fn read(params: &[f32]) -> Self {
        let p = |i: usize, fallback: f64| param(params, i, fallback);
        let length = p(drum::LENGTH, 100.0) / 100.0;
        let ms = |i: usize, fallback: f64| p(i, fallback).max(1.0) / 1000.0;
        let share = |i: usize, fallback: f64| (p(i, fallback) / 100.0).clamp(0.0, 1.0);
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
            noise_type: p(drum::NOISE_TYPE, 0.0).round() as usize,
            noise_filter: p(drum::NOISE_FILTER, 2.0).round() as usize,
            noise_cutoff: p(drum::NOISE_CUTOFF, 1800.0),
            noise_k: 2.0 - 1.9 * share(drum::NOISE_RESO, 10.0),
            noise_decay: ms(drum::NOISE_DECAY, 200.0) * length,
            bursts: p(drum::BURSTS, 1.0).round().clamp(1.0, 5.0) as usize,
            burst_gap: ms(drum::BURST_GAP, 10.0),
            metal_level: p(drum::METAL_LEVEL, 0.0) / 100.0,
            metal_type: p(drum::METAL_TYPE, 0.0).round() as usize,
            metal_pitch: p(drum::METAL_PITCH, 320.0),
            metal_tone: p(drum::METAL_TONE, 7500.0),
            metal_decay: ms(drum::METAL_DECAY, 300.0) * length,
            model_level: p(drum::MODEL_LEVEL, 0.0) / 100.0,
            model: Shape::from_index(p(drum::MODEL_TYPE, 0.0).round() as usize),
            model_pitch: p(drum::MODEL_PITCH, 180.0),
            model_decay: ms(drum::MODEL_DECAY, 600.0) * length,
            model_damping: p(drum::MODEL_DAMPING, 40.0) / 100.0,
            model_position: p(drum::MODEL_POSITION, 30.0) / 100.0,
            model_hardness: p(drum::MODEL_HARDNESS, 60.0) / 100.0,
            model_tension: p(drum::MODEL_TENSION, 0.0) / 100.0,
            click_tone: p(drum::CLICK_TONE, 6000.0),
            width: p(drum::WIDTH, 30.0) / 100.0,
            choke: p(drum::CHOKE, 0.0) >= 0.5,
            gate: p(drum::GATE, 0.0) >= 0.5,
            release: ms(drum::RELEASE, 40.0),
            velocity: p(drum::VELOCITY, 70.0) / 100.0,
            attack: (p(drum::ATTACK, 0.3) / 1000.0).max(ATTACK),
            fm: share(drum::FM, 0.0) * FM_DEPTH,
            bend: p(drum::BEND, 0.0),
            bend_time: ms(drum::BEND_TIME, 150.0),
            noise_env: (p(drum::NOISE_ENV, 0.0) / 100.0).clamp(-1.0, 1.0) * ENV_OCTAVES,
            noise_env_time: ms(drum::NOISE_ENV_TIME, 60.0),
            noise_poles: p(drum::NOISE_POLES, 0.0) >= 0.5,
            metal_sweep: p(drum::METAL_SWEEP, 0.0),
            metal_sweep_time: ms(drum::METAL_SWEEP_TIME, 30.0),
            wash: share(drum::WASH, 0.0),
            sample_level: share(drum::SAMPLE_LEVEL, 0.0),
            sample_pitch: p(drum::SAMPLE_PITCH, 0.0),
            sample_start: share(drum::SAMPLE_START, 0.0),
            sample_decay: ms(drum::SAMPLE_DECAY, 300.0) * length,
            flam: share(drum::FLAM, 0.0),
            flam_time: ms(drum::FLAM_TIME, 25.0),
            vel_sweep: share(drum::VEL_SWEEP, 0.0),
            vel_noise: share(drum::VEL_NOISE, 0.0),
            vel_cutoff: share(drum::VEL_CUTOFF, 0.0),
            vel_drive: share(drum::VEL_DRIVE, 0.0),
            variation: share(drum::VARIATION, 0.0),
            drive_type: p(drum::DRIVE_TYPE, 0.0).round() as usize,
            tone_tilt: (p(drum::TONE, 0.0) / 100.0).clamp(-1.0, 1.0),
        }
    }

    /// How long a hit lasts, its gate aside (a sample's own length added by whoever has it).
    fn length(&self) -> f64 {
        let noise = if self.noise_level > 0.0 { self.lead() + self.noise_decay * OVER } else { 0.0 };
        let tone = if self.tone_level > 0.0 { self.tone_decay * OVER } else { 0.0 };
        let metal = if self.metal_level > 0.0 { self.metal_decay * OVER } else { 0.0 };
        let model = if self.model_level > 0.0 { Body::length(&self.strike(1.0, 1.0, 1.0)) } else { 0.0 };
        let sample = if self.sample_level > 0.0 { self.sample_decay * (SAMPLE_HOLD + 6.0) } else { 0.0 };
        self.attack + tone.max(noise).max(metal).max(model).max(sample).max(0.01)
    }

    /// How the model is struck by a note that moves every frequency by `scale`, played `gain` as
    /// loud as its loudest and `softer` than that (from the velocity).
    fn strike(&self, scale: f64, gain: f64, softer: f64) -> Strike {
        Strike {
            shape: self.model,
            pitch: self.model_pitch * scale,
            decay: self.model_decay,
            damping: self.model_damping,
            position: self.model_position,
            hardness: self.model_hardness,
            softer,
            bend: self.model_tension * gain,
        }
    }

    /// The model's level, roughly: its lowest mode falling 60 dB over the decay.
    fn model_env(&self, t: f64) -> f64 {
        if t < self.attack { t / self.attack } else { (-(t - self.attack) * 1000f64.ln() / self.model_decay.max(1e-3)).exp() }
    }

    /// The time the bursts before the last take.
    fn lead(&self) -> f64 {
        (self.bursts - 1) as f64 * self.burst_gap
    }

    fn tone_env(&self, t: f64) -> f64 {
        falling(t, self.attack, self.tone_decay)
    }

    /// The noise's level: a short burst each gap, then the last one falling over the decay.
    fn noise_env(&self, t: f64) -> f64 {
        let lead = self.lead();
        if t < lead {
            let local = t % self.burst_gap;
            return amp_at(local, self.attack.min(self.burst_gap * 0.2), 0.0, self.burst_gap * 0.8, 0.6);
        }
        falling(t - lead, self.attack, self.noise_decay)
    }

    fn metal_env(&self, t: f64) -> f64 {
        falling(t, self.attack, self.metal_decay)
    }

    /// The sample's level: played whole for a few decays, then fading over one.
    fn sample_env(&self, t: f64) -> f64 {
        let hold = self.sample_decay * SAMPLE_HOLD;
        if t < self.attack { t / self.attack } else if t < hold { 1.0 } else { (-(t - hold) / self.sample_decay).exp() }
    }
}

/// A part's level `t` seconds into a hit: up over the attack, then falling evenly in dB over the
/// decay and on to nothing.
fn falling(t: f64, attack: f64, decay: f64) -> f64 {
    if t < attack {
        return t / attack;
    }
    let x = (t - attack) / (decay * OVER);
    if x >= 1.0 { 0.0 } else { ((OVER_LEVEL.ln() * x).exp() - OVER_LEVEL) / (1.0 - OVER_LEVEL) }
}

/// The level of each part `t` seconds into a hit, as the editor draws them: tone, noise, metal, model.
pub fn envelopes(params: &[f32], t: f32) -> [f32; 4] {
    let s = Settings::read(params);
    let t = t as f64;
    [s.tone_env(t) * s.tone_level, s.noise_env(t) * s.noise_level, s.metal_env(t) * s.metal_level, s.model_env(t) * s.model_level].map(|e| e as f32)
}

/// How the model is struck at the drum's own pitch, as hard as can be, for the editor to draw.
pub fn model_strike(params: &[f32]) -> Strike {
    Settings::read(params).strike(1.0, 1.0, 0.0)
}

/// How long a hit lasts, its gate aside.
pub fn length(params: &[f32]) -> f32 {
    Settings::read(params).length() as f32
}

fn coefficient(freq: f64, rate: f64) -> f64 {
    warped(freq.clamp(20.0, rate * 0.45), rate)
}

/// The pink filter at a rate: Kellet's poles moved so their frequencies stay where they are at
/// 44.1 kHz, each gain so its branch is as loud below its pole.
struct Pinking {
    pole: [f64; 3],
    gain: [f64; 3],
}

impl Pinking {
    fn at(rate: f64) -> Self {
        let pole = PINK_POLES.map(|p| p.powf(44100.0 / rate));
        let gain = std::array::from_fn(|i| PINK_GAINS[i] * (1.0 - pole[i]) / (1.0 - PINK_POLES[i]));
        Self { pole, gain }
    }
}

/// One stream of noise, white from its seed, as the noise's type has it.
#[derive(Clone, Copy, Default)]
struct Noise {
    seed: u32,
    pink: [f64; 3],
}

impl Noise {
    /// The next sample, with white's power per Hz at any rate (`loud` scales it so): `crackle` is the
    /// chance of a grain this sample, for Crackle.
    fn next(&mut self, kind: usize, pinking: &Pinking, crackle: f64, loud: f64) -> f64 {
        match kind {
            1 => {
                let w = white(&mut self.seed);
                let mut sum = PINK_DIRECT * w;
                for i in 0..3 {
                    self.pink[i] = pinking.pole[i] * self.pink[i] + pinking.gain[i] * w;
                    sum += self.pink[i];
                }
                sum * PINK_LEVEL * loud
            }
            2 => {
                let roll = 0.5 + 0.5 * white(&mut self.seed);
                let height = white(&mut self.seed);
                if roll >= crackle || crackle <= 0.0 {
                    return 0.0;
                }
                // Grains of 0.5 to 1 either way (a mean square of 7/12), as many as the chance has
                // them: as loud as white noise all told.
                let size = height.signum() * (0.5 + 0.5 * height.abs());
                size * loud / (crackle * 7.0 / 4.0).sqrt()
            }
            _ => white(&mut self.seed) * loud,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Voice {
    active: bool,
    age: u64,
    pitch: u8,
    /// The beat its note falls on, infinite for one played by hand; whether it is a flam's grace
    /// hit; and whether what it plays at random has been drawn (in its first block, which knows
    /// where a note played by hand falls).
    beat: f64,
    grace: bool,
    drawn: bool,
    /// How far into the hit it is: less than none while a flam's main hit waits its turn.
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
    /// Where the metal's squares are in their cycles, its filters, and the noise's filters (a second
    /// set for 24 dB), for each side.
    metal: [[f64; 6]; 2],
    noise_filter: [Svf; 2],
    noise_filter2: [Svf; 2],
    metal_filter: [[Svf; 3]; 2],
    /// The noise both sides share, and the noise that sets them apart, from its note.
    noise: [Noise; 2],
    /// How much softer than the loudest the hit is, and than its hardness the model is struck, from
    /// the velocity.
    soft: f64,
    softer: f64,
    /// Whether the model has been struck yet (on the first sample it plays, which knows the rate).
    struck: bool,
    /// The snares' noise both sides share and what sets them apart, their filters, and how hard the
    /// model's head is moving them.
    snare_noise: [u32; 2],
    snare_filter: [Svf; 2],
    rattle: f64,
    /// What this hit's velocity does to the sweep, the noise, its cutoff and the drive; and what
    /// its variation does to its pitch, level and cutoff.
    sweep_mul: f64,
    noise_mul: f64,
    cutoff_mul: f64,
    drive_mul: f64,
    pitch_mul: f64,
    level_mul: f64,
    cutoff_mul_vary: f64,
    /// How far from where it is set the model is struck, and how much harder.
    astray: [f64; 2],
    /// The wash's noise, the tone tilt's state each side, and what Crush holds and for how much
    /// longer, in samples at `CRUSH_RATE`.
    wash_noise: u32,
    tilt: [f64; 2],
    crush_held: [f64; 2],
    crush_left: f64,
}

impl Voice {
    /// Draws what the hit plays at random from its note, where it falls and which of a machine's pads
    /// it is: the same every time it is played there (a copy of the track inverted cancels it), but
    /// for its variation, which wanders from hit to hit.
    fn draw(&mut self, beat: f64, pad: u32, variation: f64) {
        self.drawn = true;
        // A machine's pattern plays its steps without saying where they fall: taken as the next 96th of
        // a beat, wherever before it the block it starts in does.
        let beat = if self.beat.is_finite() { self.beat } else { (beat * 96.0 - 1e-6).ceil() / 96.0 };
        // A grace hit hisses apart from the hit it comes before, and two pads struck together.
        let part = (2 * pad + self.grace as u32).wrapping_mul(0x9E37_79B9);
        let seed = super::dsp::note_seed(&NoteOn { beat, ..NoteOn::held(self.pitch, 1.0) }) ^ part | 1;
        self.noise = [Noise { seed, ..Noise::default() }, Noise { seed: seed.rotate_left(16) ^ 0x8765_4321 | 1, ..Noise::default() }];
        self.snare_noise = [seed.rotate_left(8) ^ 0x2545_F491 | 1, seed.rotate_left(24) ^ 0x9E37_79B9 | 1];
        self.wash_noise = seed.rotate_left(4) ^ 0x1234_5678 | 1;
        // The metal's oscillators run all the time in the machines it is from, so a hit finds them
        // anywhere in their cycles, both sides' alike.
        let mut turning = seed.rotate_left(12) ^ 0x5BD1_E995 | 1;
        self.metal = [std::array::from_fn(|_| 0.5 + 0.5 * white(&mut turning)); 2];
        let mut varying = seed ^ (self.age as u32).wrapping_mul(0x9E37_79B9) | 1;
        let mut wander = || white(&mut varying) * variation;
        self.pitch_mul = 2f64.powf(wander() * VARY_CENTS / 1200.0);
        self.level_mul = 10f64.powf(-wander().abs() * VARY_DB / 20.0);
        self.cutoff_mul_vary = 2f64.powf(wander() * VARY_OCTAVES);
        self.astray = [wander() * VARY_PLACE, wander() * VARY_PLACE];
    }
}

pub struct DrumSynth {
    voices: [Voice; VOICES],
    /// Each voice's model.
    bodies: Box<[Body; VOICES]>,
    counter: u64,
    glides: Glides,
    /// Which of a machine's pads it is.
    pad: u32,
}

impl DrumSynth {
    pub fn new() -> Self {
        Self::on_pad(0)
    }

    /// The drum of a machine's pad `pad`: its noise is its own, so pads struck together don't play one
    /// noise twice.
    pub fn on_pad(pad: usize) -> Self {
        super::modal::prepare();
        super::synth::prepare();
        Self { voices: [Voice::default(); VOICES], bodies: Box::new(std::array::from_fn(|_| Body::default())), counter: 0, glides: Glides::new(), pad: pad as u32 }
    }

    /// A free voice; with as many ringing as may, the oldest fades out. Only when hits come quicker
    /// than those fade is the one that has faded most cut off.
    fn slot(&mut self) -> usize {
        if self.voices.iter().filter(|v| v.active && !v.fading).count() >= RINGING
            && let Some(oldest) = self.voices.iter_mut().filter(|v| v.active && !v.fading).min_by_key(|v| v.age)
        {
            oldest.fading = true;
        }
        let free = self.voices.iter().position(|v| !v.active);
        free.or_else(|| (0..VOICES).min_by(|a, b| self.voices[*a].fade.total_cmp(&self.voices[*b].fade))).unwrap_or(0)
    }

    /// Starts a hit of `note`, or the grace hit `grace` as loud before it, `delay` seconds from now.
    fn start(&mut self, note: NoteOn, s: &Settings, grace: Option<f64>, delay: f64) {
        let slot = self.slot();
        self.counter += 1;
        let semis = s.tune + s.key_track * (note.pitch as f64 - drum::ROOT as f64);
        // What this hit's velocity makes of it: a soft one (a grace hit as soft as it is) sweeps
        // less, has less noise and a darker one, and drives less.
        let gain = grace.unwrap_or(1.0);
        let soft = 1.0 - note.velocity as f64 * gain;
        self.voices[slot] = Voice {
            active: true,
            age: self.counter,
            pitch: note.pitch,
            beat: note.beat,
            grace: grace.is_some(),
            t: -delay,
            gain: (1.0 - s.velocity + s.velocity * note.velocity as f64) * gain,
            scale: 2f64.powf(semis / 12.0),
            end: note.end,
            gate: 1.0,
            fade: 1.0,
            soft,
            softer: s.velocity * soft,
            sweep_mul: 1.0 - s.vel_sweep * soft,
            noise_mul: 1.0 - s.vel_noise * soft,
            cutoff_mul: 2f64.powf(-VEL_OCTAVES * s.vel_cutoff * soft),
            drive_mul: 1.0 - s.vel_drive * soft,
            ..Voice::default()
        };
    }
}

fn wave(phase: f64, triangle: bool) -> f64 {
    if triangle { crate::model::lfo::triangle(phase) } else { (TAU * phase).sin() }
}

struct Drive {
    amount: f64,
    drive: f64,
    norm: f64,
    steps: f64,
}

impl Drive {
    fn new(kind: usize, amount: f64) -> Self {
        let drive = 1.0 + amount * amount * 6.0;
        // Fewer bits the harder: from 10 down to a bit and a half.
        let steps = if kind == 3 { 2f64.powf(10.0 - 8.5 * amount) } else { 1.0 };
        let norm = if kind == 1 || kind == 2 || kind == 3 { 1.0 } else { drive.tanh() };
        Self { amount, drive, norm, steps }
    }
}

/// What the drive does to `x` at `amount` (0 to 1), as loud as a clean hit at its loudest.
fn driven_with(x: f64, kind: usize, d: &Drive) -> f64 {
    let Drive { drive, norm, steps, .. } = *d;
    match kind {
        1 => (x * drive).clamp(-1.0, 1.0) * 0.8,
        2 => ((x * drive).clamp(-2.0, 2.0) * PI / 2.0).sin() * 0.8,
        3 => ((x * 1.5).clamp(-1.0, 1.0) * steps).round() / steps * 0.8,
        _ => (x * drive).tanh() * 0.8 / norm,
    }
}

impl Instrument for DrumSynth {
    fn note_on(&mut self, note: NoteOn, params: &[f32]) {
        if note.is_off() {
            for v in self.voices.iter_mut().filter(|v| v.active && v.pitch == note.pitch && note.ends(v.end)) {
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
        // A flam: a softer grace hit now, the hit itself a moment later.
        if s.flam > 0.0 {
            self.start(note, &s, Some(s.flam), 0.0);
            self.start(note, &s, None, s.flam_time);
        } else {
            self.start(note, &s, None, 0.0);
        }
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

    fn rests(&self, _ctx: &Context, _params: &[f32]) -> Option<super::rest::After> {
        (!self.voices.iter().any(|v| v.active)).then(|| super::rest::After::fed(0.5))
    }

    fn render(&mut self, ctx: &Context, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let s = Settings::read(params);
        let rate = ctx.sample_rate as f64;
        let dt = 1.0 / rate;
        let sample = samples.first().and_then(|b| b.as_ref()).filter(|_| s.sample_level > 0.0);
        let sample_end = sample.map_or(0.0, |b| b.duration() / 2f64.powf(s.sample_pitch / 12.0)).min(s.sample_decay * (SAMPLE_HOLD + 6.0));
        let length = s.length().max(sample_end);
        // The levels and drive glide from where they were; a part sounds while its level is up at
        // either end of the block.
        let knobs = self.glides.begin(params, ctx.len);
        let level_at = |index: usize, i: usize, fallback: f64| knobs.at(index, i, fallback) / 100.0;
        let sounds = |index: usize, fallback: f64| level_at(index, 0, fallback) > 0.0 || param(params, index, fallback) > 0.0;
        let (tone_on, noise_on, metal_on, click_on) = (sounds(drum::TONE_LEVEL, 65.0), sounds(drum::NOISE_LEVEL, 70.0), sounds(drum::METAL_LEVEL, 0.0), sounds(drum::CLICK_LEVEL, 35.0));
        let model_on = sounds(drum::MODEL_LEVEL, 0.0);
        let output: [f64; super::dsp::SLICE] = if knobs.moved([drum::OUTPUT]) {
            std::array::from_fn(|i| db_to_gain(knobs.at(drum::OUTPUT, i.min(ctx.len - 1), 0.0)))
        } else {
            [db_to_gain(knobs.at(drum::OUTPUT, 0, 0.0)); super::dsp::SLICE]
        };
        let pinking = Pinking::at(rate);
        // Noise as loud per Hz at any rate: more samples a second, each a little louder.
        let loud = (rate / NOISE_RATE).sqrt();
        let snare_g = coefficient(SNARE_BAND, rate);
        let fall = (-dt / SNARE_FALL).exp();
        // When each part has died away, and plays no more.
        let [tone_over, noise_over, metal_over] = [s.tone_decay, s.lead() / OVER + s.noise_decay, s.metal_decay].map(|decay| s.attack + decay * OVER);
        let bent_until = if s.bend == 0.0 { s.sweep_time } else { s.sweep_time.max(s.bend_time) };
        let crush_step = CRUSH_RATE / rate;
        let tilt_c = 1.0 - (-TAU * TILT_HZ.min(rate * 0.4) / rate).exp();
        for k in 0..VOICES {
            if !self.voices[k].active {
                continue;
            }
            if s.gate && ctx.beat >= self.voices[k].end {
                self.voices[k].closing = true;
            }
            let mut v = self.voices[k];
            if !v.drawn {
                v.draw(ctx.beat, self.pad, s.variation);
            }
            let cutoff = s.noise_cutoff * v.scale * v.cutoff_mul * v.cutoff_mul_vary;
            let mut noise_g = coefficient(cutoff, rate);
            let metal_g = coefficient(s.metal_tone * v.scale, rate);
            // The metal is a band from its tone up: the squares' highest partials are left out, more
            // of them for a soft hit, and as it dies away.
            let metal_top_at = |t: f64| {
                let dulled = METAL_DULLS * (t / s.metal_decay).clamp(0.0, OVER) + METAL_VEL_OCTAVES * s.vel_cutoff * v.soft;
                coefficient(s.metal_tone * v.scale * 2.5 * 2f64.powf(-dulled), rate)
            };
            let mut metal_top = metal_top_at(v.t);
            // The noise on each side: what they share and, by the width, what sets them apart, at
            // the level one alone has.
            let spread = 1.0 / (1.0 + s.width * s.width).sqrt();
            // Each side's six squares: how far each moves a sample, and the band-limited table it
            // reads, so their upper partials don't fold back into inharmonic ones that move with
            // the sample rate; worked out again as the metal's pitch sweeps.
            // Ring's squares go half as high, so what multiplying them adds stays under 20 kHz (and
            // the rate's Nyquist frequency) at any rate.
            let reach = if s.metal_type == 1 { TOP_RING.min(rate * 0.5) } else { rate };
            let squares_at = |t: f64| -> [[(f64, Level); 6]; 2] {
                let swept = 2f64.powf(s.metal_sweep * sweep_at(t.max(0.0), s.metal_sweep_time, 0.4) / 12.0);
                std::array::from_fn(|side| {
                    let sign = if side == 0 { -1.0 } else { 1.0 };
                    let pitch = s.metal_pitch * v.scale * v.pitch_mul * swept * (1.0 + sign * METAL_SPREAD * s.width);
                    METAL.map(|ratio| (pitch * ratio * dt, square_level(pitch * ratio, reach)))
                })
            };
            let mut squares = squares_at(v.t);
            let body = &mut self.bodies[k];
            let drive_amount = |i: usize| (level_at(drum::DRIVE, i, 20.0) * v.drive_mul).clamp(0.0, 1.0);
            let mut drive = Drive::new(s.drive_type, f64::NAN);
            for i in 0..ctx.len {
                let t = v.t;
                // A flam's main hit waits its turn.
                if t < 0.0 {
                    v.t += dt;
                    continue;
                }
                if !v.struck && model_on {
                    let strike = s.strike(v.scale * v.pitch_mul, v.gain, v.softer);
                    body.strike(&Strike { position: (strike.position + v.astray[0]).clamp(0.0, 1.0), hardness: (strike.hardness + v.astray[1]).clamp(0.0, 1.0), ..strike }, rate);
                    v.struck = true;
                }
                if s.metal_sweep > 0.0 && i % 16 == 0 && t < s.metal_sweep_time {
                    squares = squares_at(t);
                }
                let mut x = 0.0;
                let mut sides = [0.0f64; 2];
                if tone_on && t < tone_over {
                    // The sweep (less for a soft hit) and the bend under it.
                    let bent = if t < bent_until { 2f64.powf((s.sweep * v.sweep_mul * sweep_at(t, s.sweep_time, 0.4) + s.bend * sweep_at(t, s.bend_time, 0.6)) / 12.0) } else { 1.0 };
                    let freq = s.pitch * v.scale * v.pitch_mul * bent;
                    v.tone[0] = (v.tone[0] + freq * dt).fract();
                    v.tone[1] = (v.tone[1] + freq * s.overtone * dt).fract();
                    let env = s.tone_env(t);
                    // The overtone dies away before the body, and can move the tone's phase.
                    let over = wave(v.tone[1], s.triangle) * env;
                    let body = wave((v.tone[0] + s.fm * over).fract(), s.triangle) + s.overtone_level * over;
                    x += body / (1.0 + s.overtone_level) * env * level_at(drum::TONE_LEVEL, i, 65.0);
                }
                if noise_on && t < noise_over {
                    let shape = s.noise_env(t);
                    if s.noise_env != 0.0 {
                        // The cutoff's envelope: up or down by its octaves, falling over its time.
                        noise_g = coefficient(cutoff * 2f64.powf(s.noise_env * (-t / s.noise_env_time).exp()), rate);
                    }
                    // Crackle's grains thin out as the noise dies away.
                    let crackle = GRAINS * shape * dt;
                    let shared = v.noise[0].next(s.noise_type, &pinking, crackle, loud);
                    let apart = v.noise[1].next(s.noise_type, &pinking, crackle, loud) * s.width;
                    let env = shape * level_at(drum::NOISE_LEVEL, i, 70.0) * spread * v.noise_mul;
                    for (side, sign) in [1.0, -1.0].into_iter().enumerate() {
                        let which = s.noise_filter.min(2);
                        let filtered = v.noise_filter[side].run(shared + sign * apart, &Stage::new(noise_g, s.noise_k))[which];
                        let filtered = if s.noise_poles { v.noise_filter2[side].run(filtered, &Stage::new(noise_g, s.noise_k))[which] } else { filtered };
                        // A band-pass passes less of the noise the narrower it is.
                        let filtered = if s.noise_filter == 1 { filtered * (1.0 + s.noise_k) } else { filtered };
                        sides[side] += filtered * env;
                    }
                }
                if metal_on && t < metal_over {
                    if i % 16 == 0 {
                        metal_top = metal_top_at(t);
                    }
                    let env = s.metal_env(t) * level_at(drum::METAL_LEVEL, i, 0.0);
                    for side in 0..2 {
                        let mut square = [0.0; 6];
                        for (j, (phase, (step, level))) in v.metal[side].iter_mut().zip(squares[side]).enumerate() {
                            if s.metal_type != 2 || COWBELL.contains(&j) {
                                *phase = (*phase + step).fract();
                                square[j] = band_limited_square(*phase, level);
                            }
                        }
                        let filters = &mut v.metal_filter[side];
                        sides[side] += env * match s.metal_type {
                            // Two squares through a band-pass, as an 808's cowbell.
                            2 => filters[0].run((square[COWBELL[0]] + square[COWBELL[1]]) * COWBELL_LEVEL, &Stage::new(metal_g, 1.0))[1],
                            _ => {
                                // The six summed, or multiplied in pairs (as XOR gates do): a denser,
                                // clangier spectrum of their sums and differences.
                                let sum = if s.metal_type == 1 { (square[0] * square[1] + square[2] * square[3] + square[4] * square[5]) * RING_LEVEL } else { square.iter().sum::<f64>() / 6.0 };
                                let high = filters[0].run(sum, &Stage::new(metal_g, 1.2))[2];
                                let high = filters[1].run(high, &Stage::new(metal_g, 1.2))[2];
                                filters[2].run(high, &Stage::new(metal_top, 1.4))[0] * 2.2
                            }
                        };
                    }
                }
                if v.struck {
                    if i % 16 == 0 {
                        let now = Strike { pitch: knobs.at(drum::MODEL_PITCH, i, 180.0) * v.scale * v.pitch_mul, ..s.strike(v.scale * v.pitch_mul, v.gain, v.softer) };
                        body.follow(&now, t);
                    }
                    // The wash: noise driving every mode, as the model rings down.
                    if s.wash > 0.0 {
                        body.excite(white(&mut v.wash_noise) * loud * s.wash * WASH * s.model_env(t));
                    }
                    let y = body.next(t) * MODEL_LEVEL * (t / s.attack).min(1.0);
                    x += y * level_at(drum::MODEL_LEVEL, i, 0.0);
                    // The snares rattle as long as the head moves them, each side its own.
                    v.rattle = y.abs().max(v.rattle * fall);
                    let snares = level_at(drum::MODEL_SNARES, i, 0.0) * level_at(drum::MODEL_LEVEL, i, 0.0);
                    if snares > 0.0 {
                        // A small move still shakes them well, so they outlast a hard hit's crack.
                        let pushed = (SNARE_FULL * v.rattle).sqrt();
                        let (shared, apart) = (white(&mut v.snare_noise[0]) * loud, white(&mut v.snare_noise[1]) * loud * s.width);
                        for (side, sign) in [1.0, -1.0].into_iter().enumerate() {
                            let rattle = v.snare_filter[side].run(shared + sign * apart, &Stage::new(snare_g, 1.5))[1] * 1.5;
                            sides[side] += rattle * pushed * snares * spread * SNARE_LEVEL;
                        }
                    }
                }
                if click_on {
                    // Two cycles rising and falling smoothly, so the shortest attack has nothing to
                    // round off: only a longer one's ramp softens it.
                    let n = t * s.click_tone * v.scale.sqrt();
                    if n < CLICK_CYCLES {
                        let rising = (t / (s.attack - ATTACK).max(1e-9)).min(1.0);
                        x += (TAU * n).sin() * (PI * n / CLICK_CYCLES).sin().powi(2) * CLICK_GAIN * level_at(drum::CLICK_LEVEL, i, 35.0) * rising;
                    }
                }
                if let Some(buffer) = sample
                    && t < sample_end
                {
                    // The sample from its start, at its pitch (moved with the note), read between
                    // its samples as clips are.
                    let ratio = buffer.rate as f64 * 2f64.powf(s.sample_pitch / 12.0) * v.scale * v.pitch_mul / rate;
                    let pos = s.sample_start * buffer.len() as f64 + t * rate * ratio;
                    if (pos as usize) + 2 < buffer.len() {
                        let [l, r] = super::stretch::sinc(pos, ratio, |j| super::stretch::frame(buffer, j));
                        let env = s.sample_env(t) * level_at(drum::SAMPLE_LEVEL, i, 0.0);
                        sides[0] += l * env;
                        sides[1] += r * env;
                    }
                }
                if v.closing {
                    v.gate -= dt / s.release;
                }
                if v.fading {
                    v.fade -= dt / FADE;
                }
                let level = output[i] * v.level_mul * v.gate.max(0.0) * v.fade.max(0.0);
                let amount = drive_amount(i);
                if amount != drive.amount {
                    drive = Drive::new(s.drive_type, amount);
                }
                let hold = 1.0 + (amount * amount * 24.0).floor();
                let take = hold == 1.0 || v.crush_left <= 0.0;
                v.crush_left = if take { (v.crush_left + hold).min(hold) } else { v.crush_left } - crush_step;
                for (side, out_side) in [&mut out.l, &mut out.r].into_iter().enumerate() {
                    // The tilt, the highs up or down against the lows, into the drive (which
                    // keeps it under full scale).
                    let y = (x + sides[side]) * v.gain;
                    v.tilt[side] += (y - v.tilt[side]) * tilt_c;
                    let y = y + s.tone_tilt * (y - v.tilt[side]) * if s.tone_tilt > 0.0 { 2.0 } else { 1.0 };
                    let y = if s.drive_type == 3 {
                        // Crush holds each sample for a few, fewer bits the harder.
                        if take {
                            v.crush_held[side] = y;
                        }
                        v.crush_held[side]
                    } else {
                        y
                    };
                    let y = driven_with(y, s.drive_type, &drive);
                    out_side[i] += (y * level) as f32;
                }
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

/// One hit of the drum at its own pitch, both sides, for the editor to draw.
pub fn hit(params: &[f32], seconds: f32, rate: f32) -> (Vec<f32>, Vec<f32>) {
    let mut synth = DrumSynth::new();
    synth.note_on(NoteOn::held(drum::ROOT, 1.0), params);
    let (mut l, mut r) = (Vec::new(), Vec::new());
    let blocks = (seconds * rate / super::dsp::SLICE as f32).ceil() as u64;
    for frame in 0..blocks {
        let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: super::dsp::SLICE, tempo: 120.0, playing: true, frame: frame * super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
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
    use std::f32::consts::TAU;

    /// One hit's left side.
    fn preview(params: &[f32], seconds: f32, rate: f32) -> Vec<f32> {
        super::hit(params, seconds, rate).0
    }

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
                let f = pitch * *r;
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

    /// The Drum Synth's defaults with `edits`, in their units.
    fn with(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut device = crate::model::Device::create("Drum Synth", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            device.params[*i].value = device.params[*i].normalize(*v);
        }
        device.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// The mean square of `x` (at `rate`) between each pair of `edges`, in Hz.
    fn band_power(x: &[f32], rate: f32, edges: &[f32]) -> Vec<f64> {
        use rustfft::FftPlanner;
        use rustfft::num_complex::Complex;
        let n = x.len().next_power_of_two();
        let mut spectrum: Vec<Complex<f64>> = (0..n).map(|i| Complex::new(x.get(i).copied().unwrap_or(0.0) as f64, 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut spectrum);
        let hz = |k: usize| k as f32 * rate / n as f32;
        edges.windows(2).map(|e| spectrum[1..n / 2].iter().enumerate().filter(|(k, _)| (e[0]..e[1]).contains(&hz(k + 1))).map(|(_, c)| 2.0 * c.norm_sqr()).sum::<f64>() / (n as f64 * x.len() as f64)).collect()
    }

    /// The noise alone, quiet enough that the output's soft clipping leaves even Crackle's grains be.
    fn noise_only(kind: f32, filter: f32, cutoff: f32) -> Vec<f32> {
        with(&[(drum::TONE_LEVEL, 0.0), (drum::CLICK_LEVEL, 0.0), (drum::DRIVE, 0.0), (drum::WIDTH, 0.0), (drum::NOISE_LEVEL, 5.0), (drum::NOISE_TYPE, kind), (drum::NOISE_FILTER, filter), (drum::NOISE_CUTOFF, cutoff), (drum::NOISE_RESO, 0.0), (drum::NOISE_DECAY, 3000.0)])
    }

    #[test]
    fn noise_is_as_loud_at_any_rate_whatever_its_type() {
        for (kind, name) in drum::NOISES.iter().enumerate() {
            let params = noise_only(kind as f32, 0.0, 4000.0);
            let power = |rate: f32| {
                let hit = preview(&params, 2.0, rate);
                band_power(&hit[(0.05 * rate) as usize..], rate, &[20.0, 20000.0])[0]
            };
            // White noise as loud per sample at any rate spread its power over twice the band at
            // 96 kHz: 3 dB less of it under the cutoff.
            let apart = 10.0 * (power(48000.0) / power(96000.0)).log10();
            assert!(apart.abs() < 0.5, "{name}: 48 kHz against 96 kHz, {apart:.2} dB");
        }
    }

    #[test]
    fn pink_noise_has_as_much_power_in_each_octave_and_white_doubles_it() {
        let octaves = [250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0];
        let levels = |kind: f32| {
            let hit = preview(&noise_only(kind, 0.0, 18000.0), 2.0, RATE);
            band_power(&hit[at(0.05)..], RATE, &octaves).iter().map(|p| 10.0 * p.log10()).collect::<Vec<f64>>()
        };
        let pink = levels(1.0);
        let white = levels(0.0);
        for (k, (p, w)) in pink.iter().zip(&white).enumerate() {
            assert!((p - pink[0]).abs() < 1.5, "pink's octave from {} Hz: {:.1} dB against the first", octaves[k], p - pink[0]);
            assert!((w - white[0] - 3.0 * k as f64).abs() < 1.0, "white's octave from {} Hz: {:.1} dB", octaves[k], w - white[0]);
        }
    }

    #[test]
    fn crackle_is_grains_as_many_as_their_chance_and_as_loud_as_white() {
        let pinking = Pinking::at(48000.0);
        for chance in [0.05, 0.002] {
            let mut noise = Noise { seed: 12345, ..Noise::default() };
            let n = 2_000_000;
            let (mut grains, mut square) = (0usize, 0.0);
            for _ in 0..n {
                let x = noise.next(2, &pinking, chance, 1.0);
                grains += (x != 0.0) as usize;
                square += x * x;
            }
            let share = grains as f64 / n as f64;
            assert!((share / chance - 1.0).abs() < 0.05, "{share} of the samples are grains, for a chance of {chance}");
            // White noise from −1 to 1 has a mean square of 1/3.
            assert!((square / n as f64 * 3.0 - 1.0).abs() < 0.05, "mean square {} at {chance}", square / n as f64);
        }
        // A Crackle hit as loud as a White one, early and late, its grains thinning as it falls.
        let rms_at = |kind: f32, from: f32, to: f32| rms(&preview(&noise_only(kind, 2.0, 200.0), to, RATE)[at(from)..]);
        for (from, to) in [(0.0, 0.2), (1.0, 1.5)] {
            let apart = 20.0 * (rms_at(2.0, from, to) / rms_at(0.0, from, to)).log10();
            assert!(apart.abs() < 1.0, "{from}–{to} s: {apart:.2} dB");
        }
    }

    /// The metal alone, `kind`, at pitch 600 Hz: quiet, so the output's soft clipping adds nothing
    /// (it would mix the squares), and long.
    fn metal_only(kind: f32, pitch: f32, tone: f32) -> Vec<f32> {
        with(&[(drum::TONE_LEVEL, 0.0), (drum::NOISE_LEVEL, 0.0), (drum::CLICK_LEVEL, 0.0), (drum::METAL_LEVEL, 1.0), (drum::METAL_TYPE, kind), (drum::METAL_PITCH, pitch), (drum::METAL_TONE, tone), (drum::DRIVE, 0.0), (drum::WIDTH, 0.0), (drum::METAL_DECAY, 5000.0), (drum::LENGTH, 400.0)])
    }

    /// The share of the power of a hit's last 32768 samples (at `rate`) that isn't within 5 bins
    /// of a frequency `on` takes.
    fn off_share(params: &[f32], rate: f32, on: impl Fn(f64) -> bool) -> f64 {
        use rustfft::FftPlanner;
        use rustfft::num_complex::Complex;
        let n = 32768;
        let hit = preview(params, n as f32 / rate + 0.05, rate);
        // Blackman-Harris, whose leakage is under −90 dB, so it doesn't hide what isn't on a partial.
        let window = |i: usize| {
            let t = std::f64::consts::TAU * i as f64 / n as f64;
            0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
        };
        let mut spectrum: Vec<Complex<f64>> = hit[hit.len() - n..].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * window(i), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut spectrum);
        let bin = rate as f64 / n as f64;
        let near = |hz: f64| (-5..=5).any(|d| on(hz + d as f64 * bin));
        let (mut yes, mut no) = (0.0, 0.0);
        for (k, c) in spectrum[1..n / 2].iter().enumerate() {
            if near((k + 1) as f64 * bin) { yes += c.norm_sqr() } else { no += c.norm_sqr() }
        }
        no / (yes + no)
    }

    /// Whether `hz` is within half a bin of an odd harmonic of `f`, up to `top`.
    fn odd_harmonic(hz: f64, f: f64, top: f64, bin: f64) -> bool {
        let h = ((hz / f - 1.0) / 2.0).round().max(0.0) * 2.0 + 1.0;
        h * f <= top && (h * f - hz).abs() < 0.5 * bin
    }

    #[test]
    fn ring_metal_folds_nothing_back_and_reaches_no_higher_than_20_khz() {
        let pitch = 600.0;
        let bin = 48000.0 / 32768.0;
        // The products of each pair: the sums and differences of their odd harmonics, each up to 10 kHz.
        let mut lines = Vec::new();
        for pair in [[0, 1], [2, 3], [4, 5]] {
            let (a, b) = (pitch * METAL[pair[0]], pitch * METAL[pair[1]]);
            for i in (1..).step_by(2).take_while(|i| *i as f64 * a <= 10000.0) {
                for j in (1..).step_by(2).take_while(|j| *j as f64 * b <= 10000.0) {
                    lines.extend([i as f64 * a + j as f64 * b, (i as f64 * a - j as f64 * b).abs()]);
                }
            }
        }
        let off = off_share(&metal_only(1.0, pitch as f32, 2000.0), 48000.0, |hz| lines.iter().any(|l| (l - hz).abs() < 0.5 * bin));
        // Squares as high as the rate allows, multiplied, folded back 24.5 dB under the products.
        assert!(off < 1e-4, "{:.1} dB off the products", 10.0 * off.log10());
        let power = |rate: f32| {
            let hit = preview(&metal_only(1.0, pitch as f32, 2000.0), 0.5, rate);
            band_power(&hit[(0.05 * rate) as usize..], rate, &[1000.0, 16000.0])[0]
        };
        let apart = 10.0 * (power(48000.0) / power(96000.0)).log10();
        assert!(apart.abs() < 0.3, "48 kHz against 96 kHz: {apart:.2} dB");
        let over = off_share(&metal_only(1.0, pitch as f32, 2000.0), 96000.0, |hz| hz < 20500.0);
        assert!(over < 1e-10, "over 20.5 kHz at 96 kHz: {:.1} dB", 10.0 * over.log10());
    }

    #[test]
    fn a_cowbell_is_its_two_squares_and_nothing_else() {
        let pair = COWBELL.map(|k| 205.3 * METAL[k]);
        let bin = RATE as f64 / 32768.0;
        let off = off_share(&metal_only(2.0, 205.3, 1400.0), RATE, |hz| pair.iter().any(|f| odd_harmonic(hz, *f, RATE as f64 / 2.0, bin)));
        assert!(off < 1e-4, "{:.1} dB away from the pair's partials", 10.0 * off.log10());
        // The pair an 808's cowbell sounds.
        assert!((pair[0] - 540.0).abs() < 1.0 && (pair[1] - 800.0).abs() < 1.0, "{pair:?}");
    }

    #[test]
    fn a_model_plays_the_same_at_any_rate() {
        for name in ["Glockenspiel", "Gong", "Hand Drum"] {
            // Its bend follows how much it moves every few samples, fewer at a lower rate.
            let mut params = preset(name);
            params[drum::MODEL_TENSION] = 0.0;
            let low = preview(&params, 0.3, 48000.0);
            let high = preview(&params, 0.3, 96000.0);
            let apart = low.iter().zip(high.iter().step_by(2)).fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
            assert!(apart < 1e-5, "{name}: {apart} apart");
        }
    }

    #[test]
    fn the_presets_sound_like_what_they_are_named() {
        for name in ["Snare", "Hi-Hat", "Tom", "Cymbal", "Clap", "Cowbell", "Shaker", "Hand Drum", "Concert Bass Drum", "Gong", "Glockenspiel", "Acoustic Snare", "Bongo", "Timbale", "Woodblock", "Claves", "Triangle", "Agogo", "Wood Bar", "Sidestick", "Open Hat Techno", "Open Hat House", "Acoustic Tom", "909 Snare", "909 Clap", "Electronic Tom", "Simmons Tom", "Brush Snare", "Zap", "Church Bell", "Singing Bowl", "Crash", "Ride", "Flam Snare", "Crushed Snare", "Shell Tom"] {
            let out = preview(&preset(name), 2.5, RATE);
            let peak = out.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.0), "{name} clips");
            assert!(peak > 0.3, "{name} is too quiet: {peak}");
        }
        let bright = |name: &str| centroid(&preview(&preset(name), 0.05, RATE)[at(0.005)..]);
        // Where the power of each sits, roughly where a real one's does.
        for (name, low, high) in [("Tom", 80.0, 400.0), ("Concert Bass Drum", 60.0, 400.0), ("Hand Drum", 300.0, 1500.0), ("Cowbell", 600.0, 2000.0), ("Gong", 300.0, 2000.0), ("Glockenspiel", 1000.0, 4000.0), ("Clap", 1500.0, 4000.0), ("Snare", 2500.0, 6000.0), ("Acoustic Snare", 2500.0, 7000.0), ("Cymbal", 5000.0, 11000.0), ("Shaker", 5000.0, 11000.0), ("Hi-Hat", 7000.0, 13000.0), ("Bongo", 500.0, 2000.0), ("Timbale", 1000.0, 3500.0), ("Woodblock", 500.0, 1500.0), ("Claves", 1200.0, 3500.0), ("Triangle", 2500.0, 7000.0), ("Agogo", 1500.0, 6000.0), ("Wood Bar", 200.0, 700.0), ("Sidestick", 300.0, 1500.0), ("Open Hat Techno", 7000.0, 14000.0), ("Open Hat House", 6000.0, 13000.0)] {
            let b = bright(name);
            assert!(b > low && b < high, "{name} centres at {b} Hz, not {low} to {high}");
        }
        for name in ["Cymbal", "Gong", "Triangle"] {
            let ringing = preview(&preset(name), 2.5, RATE);
            assert!(rms(&ringing[at(1.0)..at(1.2)]) > 0.02, "{name} rings on");
        }
        for name in ["Open Hat Techno", "Open Hat House"] {
            let open = preview(&preset(name), 1.0, RATE);
            assert!(rms(&open[at(0.3)..at(0.4)]) > 0.005, "{name} is still open at 0.3 s: {}", rms(&open[at(0.3)..at(0.4)]));
        }
        let tom = preview(&preset("Tom"), 1.2, RATE);
        assert!(rms(&tom[at(0.9)..]) < 1e-3, "a tom is done by then");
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
            let ctx = Context { sample_rate: RATE, beat, position: beat, beats_per_sample: tempo / 60.0 / RATE as f64, len: super::super::dsp::SLICE, tempo, playing: true, frame: frame * super::super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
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
            let ctx = Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: super::super::dsp::SLICE, tempo: 120.0, playing: true, frame: frame * super::super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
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
        let (l, r) = sides(&with("Hand Drum", &[(drum::WIDTH, 100.0)]), 0.3);
        assert_eq!(l, r, "and the model");
        let c = correlation(sides(&with("Acoustic Snare", &[(drum::WIDTH, 100.0)]), 0.3));
        assert!(c < 0.9, "but not its snares: {c}");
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
        let mut snare = edited("Snare", &[(drum::VARIATION, 0.0)]);
        let (noise, snares) = (snare[drum::NOISE_LEVEL], snare[drum::MODEL_SNARES]);
        (snare[drum::NOISE_LEVEL], snare[drum::MODEL_SNARES]) = (0.0, 0.0);
        let a = hit(&snare, &[(0.0, NoteOn::held(40, 1.0))], 0.1);
        let b = hit(&snare, &[(0.0, NoteOn::held(72, 1.0))], 0.1);
        assert_eq!(a, b, "the tone and the head");
        (snare[drum::NOISE_LEVEL], snare[drum::MODEL_SNARES]) = (noise, snares);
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

    /// Hits as (start s, note, velocity), with `samples`.
    fn hits(params: &[f32], notes: &[(f32, u8, f32)], seconds: f32, samples: &[Option<Arc<AudioBuffer>>]) -> Vec<f32> {
        let mut synth = DrumSynth::new();
        let mut out = Vec::new();
        let mut started = vec![false; notes.len()];
        for frame in 0..(seconds * RATE / 64.0).ceil() as u64 {
            let t = frame as f32 * 64.0 / RATE;
            for (k, n) in notes.iter().enumerate() {
                if !started[k] && t >= n.0 {
                    started[k] = true;
                    synth.note_on(NoteOn::held(n.1, n.2), params);
                }
            }
            let ctx = Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, params, samples, &mut block);
            out.extend_from_slice(&block.l);
        }
        out
    }

    fn edited(name: &str, edits: &[(usize, f32)]) -> Vec<f32> {
        let mut device = crate::model::Device::create("Drum Synth", crate::model::Uid(1)).unwrap();
        crate::presets::built_in("Drum Synth").into_iter().find(|p| p.name == name).unwrap().apply(&mut device);
        for (i, v) in edits {
            device.params[*i].value = device.params[*i].normalize(*v);
        }
        device.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// The strongest frequency between `lo` and `hi` in `x`'s first power-of-two samples.
    fn strongest(x: &[f32], lo: f64, hi: f64) -> f64 {
        use rustfft::FftPlanner;
        use rustfft::num_complex::Complex;
        let n = x.len().next_power_of_two() / 2;
        let mut s: Vec<Complex<f64>> = x[..n].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let bin = RATE as f64 / n as f64;
        let k = (((lo / bin) as usize).max(1)..((hi / bin) as usize).min(n / 2 - 2)).max_by(|a, b| s[*a].norm().total_cmp(&s[*b].norm())).unwrap();
        let (l, c, r) = (s[k - 1].norm().ln(), s[k].norm().ln(), s[k + 1].norm().ln());
        (k as f64 + 0.5 * (l - r) / (l - 2.0 * c + r)) * bin
    }

    fn level_db(x: &[f32]) -> f32 {
        20.0 * rms(x).max(1e-9).log10()
    }

    #[test]
    fn velocity_moves_more_than_the_level_and_variation_wanders() {
        let soft_and_loud = |edits: &[(usize, f32)]| (hits(&edited("Snare", edits), &[(0.0, drum::ROOT, 0.3)], 0.3, &[]), hits(&edited("Snare", edits), &[(0.0, drum::ROOT, 1.0)], 0.3, &[]));
        let (soft, loud) = soft_and_loud(&[(drum::VEL_NOISE, 100.0)]);
        assert!(centroid(&soft[..2048]) < 0.5 * centroid(&loud[..2048]), "a soft hit has less of its noise: {:.0} against {:.0} Hz", centroid(&soft[..2048]), centroid(&loud[..2048]));
        let (soft, loud) = soft_and_loud(&[(drum::VEL_CUTOFF, 100.0)]);
        assert!(centroid(&soft[..2048]) < 0.6 * centroid(&loud[..2048]), "a soft hit is darker: {:.0} against {:.0} Hz", centroid(&soft[..2048]), centroid(&loud[..2048]));
        let (soft, loud) = soft_and_loud(&[(drum::VEL_DRIVE, 100.0), (drum::DRIVE, 60.0)]);
        let (soft0, loud0) = soft_and_loud(&[(drum::DRIVE, 60.0)]);
        assert!(level_db(&soft) - level_db(&loud) < level_db(&soft0) - level_db(&loud0) - 3.0, "a soft hit drives less");
        let tom = |vel: f32| hits(&edited("Tom", &[(drum::VEL_SWEEP, 100.0), (drum::SWEEP, 12.0), (drum::NOISE_LEVEL, 0.0)]), &[(0.0, drum::ROOT, vel)], 0.1, &[]);
        assert!(strongest(&tom(0.3)[..2048], 60.0, 400.0) < 0.85 * strongest(&tom(1.0)[..2048], 60.0, 400.0), "a soft hit sweeps less");
        let four = |variation: f32| hits(&edited("Tom", &[(drum::VARIATION, variation), (drum::NOISE_LEVEL, 0.0)]), &[(0.0, 60, 1.0), (0.5, 60, 1.0), (1.0, 60, 1.0), (1.5, 60, 1.0)], 2.0, &[]);
        let pitches = |x: &[f32]| (0..4).map(|k| strongest(&x[k * 24000 + 2400..k * 24000 + 10592], 60.0, 400.0)).collect::<Vec<_>>();
        let (same, varied) = (pitches(&four(0.0)), pitches(&four(100.0)));
        assert!(same.iter().all(|p| (p - same[0]).abs() < 0.2), "without variation every hit is the same: {same:?}");
        let spread = varied.iter().fold((f64::MAX, f64::MIN), |(l, h), p| (l.min(*p), h.max(*p)));
        assert!(1200.0 * (spread.1 / spread.0).log2() > 20.0, "with it they wander: {varied:?}");
    }

    #[test]
    fn a_sample_layers_over_the_hit_with_the_note() {
        let blip: Vec<f32> = (0..4800).map(|i| (i as f32 / 48000.0 * 1000.0 * TAU).sin() * (-(i as f32) / 1200.0).exp()).collect();
        let buffer = Arc::new(AudioBuffer::new(48000, blip.clone(), blip));
        let play = |level: f32, pitch: f32, start: f32| {
            let p = with(&[(drum::TONE_LEVEL, 0.0), (drum::NOISE_LEVEL, 0.0), (drum::CLICK_LEVEL, 0.0), (drum::SAMPLE_LEVEL, level), (drum::SAMPLE_PITCH, pitch), (drum::SAMPLE_START, start)]);
            hits(&p, &[(0.0, drum::ROOT, 1.0)], 0.3, &[Some(buffer.clone())])
        };
        assert!(play(0.0, 0.0, 0.0).iter().all(|v| v.abs() < 1e-6), "at no level it is silent");
        let x = play(70.0, 0.0, 0.0);
        assert!((strongest(&x[..4096], 500.0, 3000.0) - 1000.0).abs() < 10.0 && x.iter().any(|v| v.abs() > 0.3), "it plays as it is");
        assert!((strongest(&play(70.0, 12.0, 0.0)[..4096], 500.0, 3000.0) - 2000.0).abs() < 20.0, "an octave up");
        assert!(level_db(&play(70.0, 0.0, 50.0)[..480]) < level_db(&x[..480]) - 10.0, "started halfway in, past its loud start");
    }

    #[test]
    fn the_cutoff_envelope_and_the_attack_shape_the_hit() {
        let noise = |env: f32, poles: f32| with(&[(drum::TONE_LEVEL, 0.0), (drum::CLICK_LEVEL, 0.0), (drum::NOISE_FILTER, 0.0), (drum::NOISE_CUTOFF, 1000.0), (drum::NOISE_ENV, env), (drum::NOISE_ENV_TIME, 60.0), (drum::NOISE_POLES, poles), (drum::NOISE_DECAY, 400.0)]);
        let early_late = |p: &[f32]| {
            let x = preview(p, 0.5, RATE);
            (centroid(&x[..960]), centroid(&x[14400..16800]))
        };
        let (up, later) = early_late(&noise(100.0, 0.0));
        assert!(up > 4.0 * later, "the cutoff starts up and falls back: {up:.0} then {later:.0} Hz");
        let (down, later) = early_late(&noise(-100.0, 0.0));
        assert!(down < 0.4 * later, "or starts down: {down:.0} then {later:.0} Hz");
        assert!(early_late(&noise(0.0, 1.0)).1 < 0.7 * early_late(&noise(0.0, 0.0)).1, "24 dB takes more of the highs");
        let rise = |attack: f32| {
            let x = preview(&edited("Snare", &[(drum::ATTACK, attack), (drum::NOISE_DECAY, 400.0), (drum::TONE_DECAY, 400.0)]), 0.3, RATE);
            let top = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            x.chunks(48).position(|c| c.iter().fold(0.0f32, |m, v| m.max(v.abs())) > 0.7 * top).unwrap_or(0)
        };
        assert!(rise(0.3) <= 1 && rise(50.0) >= 20, "a 50 ms attack reaches 70% after {} ms, an instant one after {}", rise(50.0), rise(0.3));
    }

    #[test]
    fn fm_adds_sidebands_and_bend_is_a_second_pitch_stage() {
        let tom = |fm: f32| preview(&edited("Tom", &[(drum::FM, fm), (drum::NOISE_LEVEL, 0.0), (drum::CLICK_LEVEL, 0.0), (drum::OVERTONE_LEVEL, 60.0)]), 0.3, RATE);
        assert!(centroid(&tom(100.0)[..4096]) > 1.6 * centroid(&tom(0.0)[..4096]), "{:.0} against {:.0} Hz", centroid(&tom(100.0)[..4096]), centroid(&tom(0.0)[..4096]));
        let bent = |bend: f32, t: f32| {
            let x = preview(&edited("Tom", &[(drum::BEND, bend), (drum::BEND_TIME, 150.0), (drum::NOISE_LEVEL, 0.0), (drum::CLICK_LEVEL, 0.0), (drum::SWEEP, 0.0), (drum::TONE_DECAY, 600.0)]), 0.6, RATE);
            strongest(&x[(t * RATE) as usize..(t * RATE) as usize + 2048], 40.0, 800.0)
        };
        assert!(bent(12.0, 0.0) > 1.5 * bent(0.0, 0.0) && (bent(12.0, 0.4) - bent(0.0, 0.4)).abs() < 3.0, "up an octave at first, back by 400 ms: {:.0} {:.0}", bent(12.0, 0.0), bent(12.0, 0.4));
        assert!(bent(-12.0, 0.0) < 0.7 * bent(0.0, 0.0), "or down");
    }

    #[test]
    fn a_flam_is_a_grace_hit_before_and_the_metal_sweeps() {
        let flam = |level: f32, time: f32| preview(&edited("Snare", &[(drum::FLAM, level), (drum::FLAM_TIME, time)]), 0.3, RATE);
        let x = flam(50.0, 25.0);
        let (grace, main) = (level_db(&x[..480]), level_db(&x[at(0.025)..at(0.035)]));
        assert!(main > grace + 4.0, "the grace hit {grace:.1} dB, the hit {main:.1}");
        let plain = flam(0.0, 25.0);
        assert!(level_db(&plain[..480]) > level_db(&plain[at(0.025)..at(0.035)]), "without a flam the hit comes first");
        let metal = |sweep: f32| preview(&with(&[(drum::TONE_LEVEL, 0.0), (drum::NOISE_LEVEL, 0.0), (drum::CLICK_LEVEL, 0.0), (drum::METAL_LEVEL, 70.0), (drum::METAL_TYPE, 2.0), (drum::METAL_PITCH, 400.0), (drum::METAL_TONE, 1000.0), (drum::METAL_SWEEP, sweep), (drum::METAL_SWEEP_TIME, 100.0), (drum::METAL_DECAY, 400.0)]), 0.5, RATE);
        let (swept, still) = (metal(24.0), metal(0.0));
        assert!(strongest(&swept[..2048], 300.0, 8000.0) > 2.0 * strongest(&still[..2048], 300.0, 8000.0) && (strongest(&swept[12000..14048], 300.0, 8000.0) - strongest(&still[12000..14048], 300.0, 8000.0)).abs() < 30.0, "the metal starts high and comes down");
    }

    #[test]
    fn the_new_bodies_ring_at_their_tables_and_the_wash_sizzles() {
        let body = |kind: f32| preview(&with(&[(drum::TONE_LEVEL, 0.0), (drum::NOISE_LEVEL, 0.0), (drum::CLICK_LEVEL, 0.0), (drum::MODEL_LEVEL, 80.0), (drum::MODEL_TYPE, kind), (drum::MODEL_PITCH, 200.0), (drum::MODEL_DECAY, 2000.0), (drum::MODEL_DAMPING, 20.0)]), 1.0, RATE);
        for (kind, name, second, third) in [(3.0f32, "shell", 1.52, 2.0), (4.0, "bell", 2.0, 2.4), (5.0, "bowl", 2.71, 4.96)] {
            let x = body(kind);
            let x = &x[2400..2400 + 32768];
            for ratio in [1.0, second, third] {
                let got = strongest(x, 200.0 * ratio * 0.95, 200.0 * ratio * 1.05);
                assert!((got / (200.0 * ratio) - 1.0).abs() < 0.02, "{name} at {ratio}: {got:.0} Hz");
            }
        }
        let washed = |wash: f32| {
            let x = preview(&with(&[(drum::TONE_LEVEL, 0.0), (drum::NOISE_LEVEL, 0.0), (drum::CLICK_LEVEL, 0.0), (drum::MODEL_LEVEL, 80.0), (drum::MODEL_TYPE, 1.0), (drum::MODEL_PITCH, 500.0), (drum::MODEL_DECAY, 1500.0), (drum::MODEL_DAMPING, 20.0), (drum::WASH, wash)]), 1.0, RATE);
            (centroid(&x[24000..26048]), x.iter().fold(0.0f32, |m, v| m.max(v.abs())))
        };
        let ((still, _), (sizzling, peak)) = (washed(0.0), washed(100.0));
        assert!(sizzling > 3.0 * still && peak < 1.0, "the wash brightens the ring: {sizzling:.0} against {still:.0} Hz");
    }

    #[test]
    fn the_drives_shape_and_the_tone_tilts_under_full_scale() {
        let driven = |kind: f32, amount: f32| preview(&edited("Tom", &[(drum::DRIVE_TYPE, kind), (drum::DRIVE, amount)]), 0.3, RATE);
        for kind in 0..4 {
            let x = driven(kind as f32, 100.0);
            assert!(x.iter().all(|v| v.abs() <= 1.0), "{} stays under full scale", drum::DRIVES[kind]);
        }
        assert!(centroid(&driven(2.0, 100.0)[..4096]) > 3.0 * centroid(&driven(0.0, 0.0)[..4096]), "fold turns a tom's sine into harmonics");
        assert!(centroid(&driven(3.0, 100.0)[..4096]) > 1.3 * centroid(&driven(3.0, 0.0)[..4096]), "crush adds steps");
        let tilted = |tilt: f32| {
            let x = preview(&edited("Snare", &[(drum::TONE, tilt)]), 0.3, RATE);
            (centroid(&x[..4096]), x.iter().fold(0.0f32, |m, v| m.max(v.abs())))
        };
        let ((dark, _), (flat, _), (bright, peak)) = (tilted(-100.0), tilted(0.0), tilted(100.0));
        assert!(dark < 0.3 * flat && bright > 1.3 * flat && peak <= 1.0, "{dark:.0}, {flat:.0}, {bright:.0} Hz, peak {peak:.2}");
    }

    /// How alike `a` and `b` are, −1 to 1.
    fn alike(a: &[f32], b: &[f32]) -> f64 {
        let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (*x * *y) as f64).sum::<f64>();
        dot(a, b) / (dot(a, a) * dot(b, b)).sqrt().max(1e-12)
    }

    /// One part alone, undriven, in the middle, with `edits`.
    fn part(level: usize, edits: &[(usize, f32)]) -> Vec<f32> {
        let mut all = vec![(drum::TONE_LEVEL, 0.0), (drum::NOISE_LEVEL, 0.0), (drum::METAL_LEVEL, 0.0), (drum::CLICK_LEVEL, 0.0), (drum::DRIVE, 0.0), (drum::WIDTH, 0.0), (drum::SWEEP, 0.0), (level, 60.0)];
        all.extend(edits);
        with(&all)
    }

    #[test]
    fn a_part_falls_evenly_rather_than_shutting_like_a_gate() {
        for (level, decay) in [(drum::TONE_LEVEL, drum::TONE_DECAY), (drum::NOISE_LEVEL, drum::NOISE_DECAY), (drum::METAL_LEVEL, drum::METAL_DECAY)] {
            let x = preview(&part(level, &[(decay, 400.0)]), 1.0, RATE);
            let fell = |from: f32, to: f32| level_db(&x[at(from)..at(from + 0.04)]) - level_db(&x[at(to)..at(to + 0.04)]);
            let (first, second, third) = (fell(0.05, 0.2), fell(0.2, 0.35), fell(0.35, 0.5));
            // It fell 13 dB, then 35, then over 100: the last of a snare's noise went at once, its head ringing on.
            assert!((first - 11.25).abs() < 2.0, "30 dB over its decay: {first:.1} dB in 150 ms");
            assert!((second - first).abs() < 2.5 && (third - first).abs() < 2.5, "and as quickly later: {second:.1}, {third:.1} dB");
            assert!(rms(&x[at(0.81)..]) < 1e-6, "done by twice its decay");
        }
    }

    #[test]
    fn a_click_is_as_strong_whatever_its_tone() {
        let peak = |tone: f32| preview(&part(drum::CLICK_LEVEL, &[(drum::CLICK_TONE, tone)]), 0.02, RATE).iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let low = peak(1000.0);
        for tone in [2500.0, 6000.0, 12000.0] {
            let apart = 20.0 * (peak(tone) / low).log10();
            // The attack's ramp took 11 dB off a 6 kHz one and 17 off a 12 kHz one: a hat's never came through.
            assert!(apart.abs() < 1.5, "{tone} Hz: {apart:.1} dB against 1 kHz's");
        }
        assert!(peak(6000.0) > 2.0 * preview(&part(drum::CLICK_LEVEL, &[(drum::CLICK_TONE, 6000.0), (drum::ATTACK, 5.0)]), 0.02, RATE).iter().fold(0.0f32, |m, v| m.max(v.abs())), "a slow attack still softens it");
    }

    /// Hits a pad plays by hand or from a pattern, whose notes have no beat of their own: each from
    /// its first sample, `step` seconds apart, on `pad`.
    fn by_hand(params: &[f32], pad: usize, step: f32, count: usize) -> Vec<Vec<f32>> {
        const SLICE: usize = super::super::dsp::SLICE;
        let mut synth = DrumSynth::on_pad(pad);
        let every = (step * RATE) as usize / SLICE;
        (0..count * every)
            .map(|frame| {
                if frame % every == 0 {
                    synth.note_on(NoteOn::held(drum::ROOT, 1.0), params);
                }
                let beat = (frame * SLICE) as f64 / RATE as f64 * 2.0;
                let ctx = Context { sample_rate: RATE, beat, position: beat, beats_per_sample: 2.0 / RATE as f64, len: SLICE, tempo: 120.0, playing: true, frame: (frame * SLICE) as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                let mut block = Block::default();
                synth.render(&ctx, params, &[], &mut block);
                block.l
            })
            .collect::<Vec<_>>()
            .chunks(every)
            .map(|c| c.concat())
            .collect()
    }

    #[test]
    fn hits_repeated_and_pads_struck_together_each_have_their_own_noise() {
        // Each was the last over again, sample for sample (1.000): notes with no beat drew one seed,
        // and the metal's squares all started at once.
        let noise = part(drum::NOISE_LEVEL, &[(drum::NOISE_DECAY, 60.0)]);
        let cowbell = part(drum::METAL_LEVEL, &[(drum::METAL_TYPE, 2.0), (drum::METAL_PITCH, 205.3), (drum::METAL_TONE, 1400.0), (drum::METAL_DECAY, 60.0)]);
        for (name, params, most) in [("noise", &noise, 0.1), ("a cowbell", &cowbell, 0.99)] {
            let hits = by_hand(params, 0, 0.2, 4);
            for k in 1..4 {
                let same = alike(&hits[0], &hits[k]);
                assert!(same < most, "{name}: hit {k} is {same:.3} the first");
                assert!((level_db(&hits[0]) - level_db(&hits[k])).abs() < 1.5, "but as loud");
            }
        }
        let same = alike(&by_hand(&noise, 2, 0.2, 1)[0], &by_hand(&noise, 3, 0.2, 1)[0]);
        assert!(same.abs() < 0.1, "a snare and a clap on one step: {same:.3} alike");
        let drawn = |beat: f64| {
            let mut v = Voice { pitch: drum::ROOT, beat: f64::NEG_INFINITY, ..Voice::default() };
            v.draw(beat, 0, 0.0);
            v.noise[0].seed
        };
        assert!(drawn(1.75) == drawn(1.7475) && drawn(1.75) == drawn(1.75 + 1e-12), "a step plays the same wherever its block starts");
        assert_ne!(drawn(1.75), drawn(2.0), "and the next another");
    }

    #[test]
    fn variation_moves_where_a_model_is_struck() {
        let four = |variation: f32| by_hand(&edited("Bongo", &[(drum::VARIATION, variation), (drum::CLICK_LEVEL, 0.0)]), 0, 0.5, 4).iter().map(|x| centroid(x)).collect::<Vec<f32>>();
        let spread = |c: &[f32]| c.iter().fold(0.0f32, |m, v| m.max(*v)) / c.iter().fold(f32::MAX, |m, v| m.min(*v));
        assert!(spread(&four(0.0)) < 1.001, "struck alike each time without it");
        // A model's hits only moved in pitch: 1.01 at 40%.
        assert!(spread(&four(40.0)) > 1.05, "each a little brighter or duller with it: {:?}", four(40.0));
    }

    #[test]
    fn a_flams_two_hits_do_not_comb_each_other() {
        let params = part(drum::NOISE_LEVEL, &[(drum::FLAM, 60.0), (drum::FLAM_TIME, 25.0)]);
        let x = preview(&params, 0.3, RATE);
        let same = alike(&x[..x.len() - at(0.025)], &x[at(0.025)..]);
        // One noise twice, 25 ms apart, is notched every 40 Hz: 0.49 alike.
        assert!(same.abs() < 0.1, "the grace hit's noise is {same:.3} the hit's");
    }

    #[test]
    fn a_ringing_hit_fades_out_as_a_ninth_takes_its_place() {
        for name in ["Singing Bowl", "Concert Bass Drum"] {
            let params = edited(name, &[(drum::VARIATION, 0.0), (drum::VELOCITY, 100.0)]);
            // One loud hit, then seven so soft they only fill the voices, and a ninth: what it does to
            // the first, its own sound taken away.
            let notes: Vec<(f32, u8, f32)> = (0..9).map(|k| (k as f32 * 0.128, drum::ROOT, if k == 0 { 1.0 } else { 0.01 })).collect();
            let play = |notes: &[(f32, u8, f32)]| hits(&params, notes, 1.2, &[]);
            let rung = play(&notes[..8]);
            let taken: Vec<f32> = play(&notes).iter().zip(play(&notes[8..])).map(|(all, ninth)| all - ninth).collect();
            let ninth = at(8.0 * 0.128);
            let steepest = |x: &[f32]| x[ninth - 480..ninth + 480].windows(2).fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()));
            let (had, has) = (steepest(&rung), steepest(&taken));
            // Cut off there, it jumped 18 times as far as a bowl moves in a sample, and 82 a bass drum.
            assert!(has < 1.6 * had, "{name}: a step of {has} where it moves {had}");
        }
    }

    #[test]
    fn metal_dulls_as_it_dies_and_when_struck_softly() {
        let params = |vel_cutoff: f32| part(drum::METAL_LEVEL, &[(drum::METAL_TONE, 5000.0), (drum::METAL_DECAY, 500.0), (drum::VEL_CUTOFF, vel_cutoff)]);
        let x = preview(&params(0.0), 1.0, RATE);
        let (early, late) = (centroid(&x[at(0.01)..at(0.06)]), centroid(&x[at(0.42)..at(0.47)]));
        // It kept its colour to its end: 0.98 of it.
        assert!(late < 0.96 * early, "{early:.0} Hz early, {late:.0} late");
        let soft = |vel_cutoff: f32| centroid(&hits(&params(vel_cutoff), &[(0.0, drum::ROOT, 0.3)], 0.06, &[]));
        // Vel Cutoff left metal as bright however softly it was struck.
        assert!(soft(100.0) < 0.9 * soft(0.0), "{:.0} Hz against {:.0}", soft(100.0), soft(0.0));
    }

    #[test]
    fn crush_sounds_the_same_at_any_rate() {
        let params = edited("Tom", &[(drum::DRIVE_TYPE, 3.0), (drum::DRIVE, 65.0), (drum::NOISE_LEVEL, 0.0), (drum::CLICK_LEVEL, 0.0), (drum::VARIATION, 0.0)]);
        let grit = |rate: f32| {
            let bands = band_power(&preview(&params, 0.3, rate), rate, &[20.0, 3000.0, 6000.0, 10000.0, 20000.0]);
            bands.iter().map(|b| 10.0 * b.log10()).collect::<Vec<f64>>()
        };
        let (low, high) = (grit(48000.0), grit(96000.0));
        // It held as many samples at any rate, so half as long at 96 kHz: 7.5 dB less from 3 to 6 kHz.
        for (l, h) in low.iter().zip(&high) {
            assert!((l - h).abs() < 1.5, "48 kHz {low:.1?} against 96 kHz {high:.1?}");
        }
    }

    #[test]
    fn a_snares_wires_outlast_the_crack() {
        let params = edited("Acoustic Snare", &[(drum::CLICK_LEVEL, 0.0), (drum::VARIATION, 0.0)]);
        let x = preview(&params, 0.5, RATE);
        let wires = |from: f32, to: f32| 10.0 * band_power(&x[at(from)..at(to)], RATE, &[2500.0, 10000.0])[0].log10();
        let fell = wires(0.0, 0.02) - wires(0.08, 0.1);
        // Only as loud as the head's movement, they were 29.6 dB down by then, the head ringing on bare.
        assert!(fell < 21.0, "{fell:.1} dB down 80 ms on");
    }

    #[test]
    fn a_bowl_and_a_bell_beat_as_they_ring() {
        for (name, pitch) in [("Singing Bowl", 330.0f64), ("Church Bell", 880.0)] {
            let x = preview(&edited(name, &[(drum::VARIATION, 0.0)]), 3.5, RATE);
            // The level of one of its partials every 50 ms, against an even fall.
            let level: Vec<f64> = (0..60)
                .map(|k| {
                    let a = at(0.1 + k as f32 * 0.05);
                    let (re, im) = x[a..a + 4800].iter().enumerate().fold((0.0, 0.0), |(re, im), (i, v)| {
                        let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / 4800.0).cos();
                        let turn = std::f64::consts::TAU * pitch * i as f64 / RATE as f64;
                        (re + *v as f64 * w * turn.cos(), im + *v as f64 * w * turn.sin())
                    });
                    10.0 * (re * re + im * im).log10()
                })
                .collect();
            let n = level.len() as f64;
            let (mx, my) = ((n - 1.0) / 2.0, level.iter().sum::<f64>() / n);
            let slope = level.iter().enumerate().map(|(i, v)| (i as f64 - mx) * (v - my)).sum::<f64>() / level.iter().enumerate().map(|(i, _)| (i as f64 - mx).powi(2)).sum::<f64>();
            let off: Vec<f64> = level.iter().enumerate().map(|(i, v)| v - my - slope * (i as f64 - mx)).collect();
            let sway = off.iter().fold(f64::MIN, |m, v| m.max(*v)) - off.iter().fold(f64::MAX, |m, v| m.min(*v));
            // Each partial alone, falling along a straight line, it swayed under 1 dB: a sine dying away.
            assert!(sway > 5.0, "{name}'s partial sways {sway:.1} dB");
        }
    }

    #[test]
    fn a_soft_hit_on_a_preset_is_duller_and_presets_are_about_as_loud() {
        // These lost only level: 0.95 to 1.02 of the loud hit's brightness.
        for name in ["Snare", "Clap", "Hi-Hat", "Open Hat Techno", "Open Hat House", "Cymbal", "Shaker"] {
            let hit = |velocity: f32| centroid(&hits(&preset(name), &[(0.0, drum::ROOT, velocity)], 0.1, &[]));
            assert!(hit(0.3) < 0.93 * hit(1.0), "{name}: {:.0} Hz against {:.0}", hit(0.3), hit(1.0));
        }
        // The loudest 100 ms of what isn't over in a moment: 12 dB apart, a triangle over a snare.
        let loudest = |name: &str| preview(&preset(name), 0.6, RATE).chunks(4800).map(level_db).fold(f32::MIN, f32::max);
        let levels: Vec<(f32, &str)> = ["Snare", "Acoustic Snare", "909 Snare", "Brush Snare", "Clap", "909 Clap", "Tom", "Electronic Tom", "Simmons Tom", "Hi-Hat", "Open Hat House", "Open Hat Techno", "Cymbal", "Crash", "Ride", "Cowbell", "Triangle", "Glockenspiel", "Gong", "Church Bell", "Singing Bowl", "Zap"].map(|n| (loudest(n), n)).to_vec();
        let (low, high) = (levels.iter().fold(f32::MAX, |m, v| m.min(v.0)), levels.iter().fold(f32::MIN, |m, v| m.max(v.0)));
        assert!(high - low < 9.0, "{levels:?}");
    }
}
