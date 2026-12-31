//! The Kick Synth: one body from beginning to end, a sine whose level and pitch go through points drawn
//! over its Length, with partials that die away over it, through a drive of its own; a click on top
//! (noise, an impulse, a tok, a zap or a sample); then a drive, a tone, a low cut and a limiter on both,
//! with a rumble (a dark feedback tail) that makes way for each hit. How a line goes between its points,
//! how partials fall and what each drive does to a wave are Sonic Academy's Kick 3's, measured from what
//! it renders (`model::kick` has the lines). Velocity moves more than the level, every hit can wander a
//! little, a note's length can gate a long kick, and a key-tracked kick slides into a note played over it.

use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};
use std::sync::Arc;

use super::dsp::{Biquad, Block, Context, Glides, Instrument, NoteOn, db_to_gain, param, white};
use super::stereo;
use crate::audio_data::AudioBuffer;
use crate::model::kick::{self, Line, PARTIALS};

/// How long a hit another cuts off takes to fade, in seconds, and how long the end of a body still loud
/// there is eased out over.
const FADE: f64 = 0.003;
const EASE: f64 = 0.004;
/// How loud a body at full is.
const FULL: f64 = FRAC_1_SQRT_2;
/// How far a partial at full Decay falls over the length, in powers of ten: 60 dB.
const PARTIAL_FALL: f64 = 3.0;
/// How loud a hit is let be by the limiter, and how long that takes to let go, in seconds.
const CEILING: f64 = 0.976;
/// How long the limiter keeps to the loudest of a hit before it lets go, in seconds: half a wave of the lowest
/// body, so that it turns the hit down as a whole rather than bend each of its waves.
const LIMIT_HOLD: f64 = 0.018;
/// How long what the filters still hold after a hit's end is let ring out over, in seconds.
const RING: f64 = 0.03;
const LETS_GO: f64 = 0.03;
/// The rate a drive's wave is taken back to the middle at, in hertz: a tube pushes it to one side.
const MIDDLE: f64 = 8.0;
/// How far full Variation wanders in cents, dB (only down) and the click's level; how much a silent
/// hit's length shortens at full Vel Decay.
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
/// How loud the noise a click leaves behind is at its loudest, against the click; and how far over its
/// Knock Pitch a knock starts, as a share of it.
const TAIL: f64 = 0.5;
const KNOCK_FALL: f64 = 1.1;
/// The rate the noise click's level is set at: white noise spreads thinner at a higher one.
const SET_AT: f64 = 48000.0;
/// The most keys held at once, for the glide.
const HELD: usize = 32;

/// A drive's curve at an amount, for samples where a body at full is `FULL`.
#[derive(Clone, Copy)]
struct Drive {
    kind: usize,
    amount: f64,
    mix: f64,
    /// What goes into the curve is turned up by the first, what comes out by the second.
    push: f64,
    out: f64,
}

/// `table`, of values by where they are, read at `x` in a straight line between them.
fn between(table: &[(f64, f64)], x: f64) -> f64 {
    let k = table.partition_point(|(at, _)| *at <= x).clamp(1, table.len() - 1);
    let ((a, from), (b, to)) = (table[k - 1], table[k]);
    from + (to - from) * ((x - a) / (b - a)).clamp(0.0, 1.0)
}

/// What each drive turns a wave up by, as the logarithm of it, by its amount; and what the clip lets
/// through, by the logarithm to 10 of what goes in. All as measured, a body at full 1.
const TAPE_PUSH: [(f64, f64); 4] = [(0.0, -1.83), (0.25, -0.755), (0.5, 0.30), (1.0, 1.36)];
const TAPE_OUT: [(f64, f64); 4] = [(0.0, 1.386), (0.25, 0.896), (0.5, 0.423), (1.0, -0.60)];
const TUBE_PUSH: [(f64, f64); 6] = [(0.0, -0.51), (0.2, -0.486), (0.4, -0.067), (0.6, 0.55), (0.8, 1.10), (1.0, 2.1)];
const CLIP: [(f64, f64); 9] = [(-0.36, 0.4365), (-0.253, 0.501), (-0.186, 0.536), (-0.128, 0.565), (-0.032, 0.607), (0.37, 0.718), (0.57, 0.752), (0.97, 0.823), (1.97, 0.975)];
/// What a wave the tube takes is bent by, to one side, and where it stops.
const TUBE_BENT: f64 = 0.09;
const TUBE_TOP: f64 = 1.414;
const WAVE_TOP: f64 = 1.38;

impl Drive {
    fn new(kind: usize, amount: f64, mix: f64) -> Self {
        let a = amount.clamp(0.0, 1.0);
        let (push, out) = match kind {
            1 => (between(&TAPE_PUSH, a).exp(), between(&TAPE_OUT, a).exp()),
            2 => (0.667 * 100f64.powf(a), WAVE_TOP),
            3 => (between(&TUBE_PUSH, a).exp(), 1.0),
            4 => (0.93 * 100f64.powf(a), 1.0),
            _ => (1.0, 1.0),
        };
        Self { kind, amount: a, mix: mix.clamp(0.0, 1.0), push, out }
    }

    fn at(&self, sample: f64) -> f64 {
        if self.mix <= 0.0 {
            return sample;
        }
        let x = sample / FULL;
        let v = x * self.push;
        let shaped = match self.kind {
            // As near as a wave through it comes to tape: soft, with room over it.
            1 => v / (1.0 + v * v).sqrt() * self.out,
            2 => v.tanh() * self.out,
            3 => {
                let bent = v * (1.0 - TUBE_BENT * x.clamp(-1.5, 1.5)) / TUBE_TOP;
                // Straight most of the way, then round.
                bent / (1.0 + bent.powi(12)).powf(1.0 / 12.0) * TUBE_TOP
            }
            4 => {
                let to = v.abs();
                if to <= 0.4365 { v } else { between(&CLIP, to.log10()) * v.signum() }
            }
            _ => {
                // All it adds is the cube, which is full where the wave is.
                let x = x.clamp(-FRAC_1_SQRT_2.recip(), FRAC_1_SQRT_2.recip());
                x + self.amount * (x - x * x * x * 0.5)
            }
        };
        sample + (shaped * FULL - sample) * self.mix
    }
}

#[derive(Clone, Copy)]
struct Partial {
    level: f64,
    ratio: f64,
    fall: f64,
}

#[derive(Clone, Copy)]
struct Settings {
    length: f64,
    amp: Line,
    pitch: Line,
    rest: f64,
    partials: [Partial; PARTIALS],
    /// How much of the whole the body is, with the partials over it as they start.
    share: f64,
    key_track: bool,
    click: usize,
    click_decay: f64,
    click_tone: f64,
    click_attack: f64,
    /// How damped its noise's filter is, and what has it as loud wherever that is and however narrow.
    click_damp: f64,
    click_loud: f64,
    knock: f64,
    knock_hz: f64,
    knock_decay: f64,
    tail: f64,
    tail_decay: f64,
    low_cut: f64,
    velocity: f64,
    vel_pitch: f64,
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
    width: f64,
    drives: [usize; 2],
}

impl Settings {
    fn read(params: &[f32]) -> Self {
        let p = |i: usize| param(params, i, 0.0);
        let share = |i: usize| (p(i) / 100.0).clamp(0.0, 1.0);
        let harmonics = share(kick::HARMONICS);
        let partials: [Partial; PARTIALS] = std::array::from_fn(|k| {
            let at = kick::partial(k);
            Partial { level: share(at + kick::LEVEL) * harmonics, ratio: p(at + kick::RATIO), fall: share(at + kick::DECAY) * PARTIAL_FALL * std::f64::consts::LN_10 }
        });
        Self {
            length: (p(kick::LENGTH) / 1000.0).max(0.01),
            amp: Line::amp(p),
            pitch: Line::pitch(p),
            rest: p(kick::PITCH).max(1.0).log2(),
            share: 1.0 / (1.0 + partials.iter().map(|p| p.level).sum::<f64>()),
            partials,
            key_track: p(kick::KEY_TRACK) >= 0.5,
            click: p(kick::CLICK_TYPE).round() as usize,
            click_decay: p(kick::CLICK_DECAY).max(0.5) / 1000.0,
            click_tone: p(kick::CLICK_TONE).max(20.0),
            click_attack: p(kick::CLICK_ATTACK).max(0.0) / 1000.0,
            click_damp: kick::damping(share(kick::CLICK_FOCUS)),
            click_loud: (kick::CLICK_SET_AT / p(kick::CLICK_TONE).max(20.0) * kick::damping(share(kick::CLICK_FOCUS)) / 1.4).sqrt(),
            knock: share(kick::CLICK_KNOCK),
            knock_hz: p(kick::KNOCK_PITCH).max(20.0),
            knock_decay: p(kick::KNOCK_DECAY).max(0.3) / 1000.0,
            tail: share(kick::CLICK_TAIL).powi(2) * TAIL,
            tail_decay: p(kick::TAIL_DECAY).max(1.0) / 1000.0,
            low_cut: p(kick::LOW_CUT),
            velocity: share(kick::VELOCITY),
            vel_pitch: share(kick::VEL_PITCH),
            vel_click: share(kick::VEL_CLICK),
            vel_drive: share(kick::VEL_DRIVE),
            vel_decay: share(kick::VEL_DECAY),
            variation: share(kick::VARIATION),
            gate: p(kick::GATE) >= 0.5,
            release: p(kick::RELEASE).max(1.0) / 1000.0,
            glide: p(kick::GLIDE) / 1000.0,
            rumble_level: share(kick::RUMBLE_LEVEL),
            rumble_decay: p(kick::RUMBLE_DECAY).max(10.0) / 1000.0,
            rumble_tone: p(kick::RUMBLE_TONE).max(20.0),
            width: share(kick::WIDTH),
            drives: [kick::SUB_DRIVE_TYPE, kick::DRIVE_TYPE].map(|i| p(i).round().max(0.0) as usize),
        }
    }
}

/// From 0 to 1 with no corner at either end.
fn ease(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// What takes a wave back to the middle, so that what a tube leaves to one side doesn't.
#[derive(Clone, Copy, Default)]
struct Middle(f64);

impl Middle {
    fn run(&mut self, x: f64, follow: f64) -> f64 {
        self.0 += (x - self.0) * follow;
        x - self.0
    }
}

#[derive(Clone, Copy, Default)]
struct Voice {
    active: bool,
    t: f64,
    gain: f64,
    /// How far from the drawn pitch it plays, in octaves, and where that slides to at this many a second.
    shift: f64,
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
    partials: [f64; PARTIALS],
    click_phase: f64,
    knock_phase: f64,
    fade: f64,
    fading: bool,
    /// The noise click's filter, each side's own.
    band: [[f64; 2]; 2],
    sample_tone: f64,
    /// Its click's noise, from its note, each side's own.
    noise: [u32; 2],
    middle: [Middle; 3],
    low: [f64; 2],
    cut: [[f64; 4]; 2],
    /// How loud the limiter takes it to be, which is let down to the most it has been in this hold and the
    /// last, and how long this one has been.
    loud: f64,
    loudest: [f64; 2],
    loud_for: f64,
    /// What this hit's velocity does to the pitch's fall, the click, the drives and the length; and what
    /// its variation does to its pitch and click.
    fall_mul: f64,
    click_mul: f64,
    drive_mul: f64,
    length_mul: f64,
    pitch_mul: f64,
}

/// How far what falls over `decay` has come up `t` into it, that takes about `attack` to: over what it
/// loses by falling meanwhile, so it is as loud at its loudest however slowly it comes.
fn rise(t: f64, attack: f64, decay: f64) -> f64 {
    if attack <= 0.0 {
        return 1.0;
    }
    let slow = attack / (2.0 * decay);
    let most = (slow / (1.0 + slow)).powf(slow) / (1.0 + slow);
    (1.0 - (-2.0 * t / attack).exp()) / most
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
        Self { voices: [Voice::default(); 2], current: 0, counter: 0, held: Vec::with_capacity(HELD), rumble: Tail::new(1.0), sides: Tail::new(RUMBLE_APART), sides_cut: Biquad::default(), over: 0.0, glides: Glides::new() }
    }
}

/// A lowpass's or highpass's second order, kept with each hit (Zavalishin's), with no peak.
fn low_cut(state: &mut [f64; 4], x: f64, g: f64) -> f64 {
    let k = std::f64::consts::SQRT_2;
    let a1 = 1.0 / (1.0 + g * (g + k));
    let v3 = x - state[1];
    let v1 = a1 * state[0] + g * a1 * v3;
    let v2 = state[1] + g * a1 * state[0] + g * g * a1 * v3;
    state[0] = 2.0 * v1 - state[0];
    state[1] = 2.0 * v2 - state[1];
    x - k * v1 - v2
}

impl Voice {
    /// Its click, each side's: the noise is each side's own by the width, the rest in the middle.
    fn click(&mut self, s: &Settings, sample: Option<&AudioBuffer>, sr: f64, sample_follow: f64, band_g: f64, noise_level: f64) -> [f64; 2] {
        let (t, dt) = (self.t, 1.0 / sr);
        if let Some(buffer) = sample {
            self.sample_tone += (sample_click(buffer, t, s.click_decay, sr) - self.sample_tone) * sample_follow;
            return [self.sample_tone; 2];
        }
        if s.click == kick::SAMPLE_CLICK {
            return [0.0; 2];
        }
        let env = (-t / s.click_decay).exp();
        let up = rise(t, s.click_attack, s.click_decay);
        let mut out = [0.0; 2];
        if s.click == 0 || s.tail > 0.0 {
            let falls = if s.click == 0 { env * up } else { 0.0 } + if s.tail > 0.0 { s.tail * (-t / s.tail_decay).exp() * rise(t, s.click_attack, s.tail_decay) } else { 0.0 };
            let wide = s.width > 0.0;
            let mut sides = [0.0; 2];
            for (side, out) in sides.iter_mut().enumerate().take(if wide { 2 } else { 1 }) {
                let a1 = 1.0 / (1.0 + band_g * (band_g + s.click_damp));
                let band = &mut self.band[side];
                let v3 = white(&mut self.noise[side]) - band[1];
                let v1 = a1 * band[0] + band_g * a1 * v3;
                let v2 = band[1] + band_g * a1 * band[0] + band_g * band_g * a1 * v3;
                band[0] = 2.0 * v1 - band[0];
                band[1] = 2.0 * v2 - band[1];
                *out = v1 * noise_level * s.click_loud * falls;
            }
            out = if wide { stereo::widen(sides, s.width) } else { [sides[0]; 2] };
        }
        let mut middle = match s.click {
            0 => 0.0,
            // All of it is its first moment, which nothing is to come up over.
            1 => {
                let n = t * s.click_tone;
                if n < 1.0 { (1.0 - n) * (TAU * n).cos() } else { 0.0 }
            }
            kind => {
                // A zap falls from past hearing at a high tone, but not past what there is room for.
                let hz = if kind == 2 { s.click_tone * 0.5 } else { (80.0 + s.click_tone * 2.0 * env * env).min(sr * 0.45) };
                self.click_phase = (self.click_phase + hz * dt).fract();
                (TAU * self.click_phase).sin() * if kind == 2 { env * env } else { env } * up
            }
        };
        if s.knock > 0.0 {
            let env = (-t / s.knock_decay).exp();
            self.knock_phase = (self.knock_phase + s.knock_hz * (1.0 + KNOCK_FALL * env) * dt).fract();
            middle += (TAU * self.knock_phase).sin() * env * rise(t, s.click_attack, s.knock_decay) * s.knock;
        }
        out.map(|x| x + middle)
    }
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
        let shift = if s.key_track { (note.pitch as f64 - 36.0) / 12.0 } else { 0.0 };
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
            v.target = shift;
            v.slide = (v.target - v.shift).abs() / s.glide;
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
        let gain = (1.0 - s.velocity + s.velocity * note.velocity as f64) * 10f64.powf(-dl.abs() * VARY_DB / 20.0);
        self.voices[self.current] = Voice {
            active: true,
            gain,
            shift,
            target: shift,
            note: note.pitch,
            end: note.end,
            gated: s.gate,
            gate: 1.0,
            fade: 1.0,
            noise: [seed, seed.rotate_left(16) ^ 0x8765_4321 | 1],
            fall_mul: 1.0 - s.vel_pitch * soft,
            click_mul: (1.0 - s.vel_click * soft) * (1.0 + dc * VARY_CLICK),
            drive_mul: 1.0 - s.vel_drive * soft,
            length_mul: 1.0 - s.vel_decay * soft * VEL_DECAY,
            pitch_mul: 2f64.powf(dp * VARY_CENTS / 1200.0),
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
        let rumbles = 3.0 * param(params, kick::RUMBLE_DECAY, 0.0) / 1000.0;
        (!self.voices.iter().any(|v| v.active)).then(|| super::rest::After::fed(0.5 + rumbles))
    }

    fn render(&mut self, ctx: &Context, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let s = Settings::read(params);
        let sample = samples.first().and_then(|b| b.as_deref()).filter(|_| s.click == kick::SAMPLE_CLICK);
        let click_end = match sample {
            Some(b) => b.duration().min(s.click_decay * 10.0),
            None => s.click_attack + 8.0 * s.click_decay.max(if s.knock > 0.0 { s.knock_decay } else { 0.0 }).max(if s.tail > 0.0 { s.tail_decay } else { 0.0 }),
        };
        let sr = ctx.sample_rate as f64;
        let dt = 1.0 / sr;
        let follow = |hz: f64| 1.0 - (-TAU * hz.min(sr * 0.49) / sr).exp();
        let (sample_follow, middle) = (follow(s.click_tone), follow(MIDDLE));
        let band_g = (PI * s.click_tone.clamp(20.0, sr * 0.45) / sr).tan();
        let noise_level = 2.0 * (sr / SET_AT).sqrt();
        let cut_g = (PI * s.low_cut / sr).tan();
        let cutting = s.low_cut > 10.5;
        let duck = 1.0 - (-dt / RUMBLE_DUCK_T).exp();
        let lets_go = (-dt / LETS_GO).exp();
        // The levels, drives and tone glide from where they were.
        let knobs = self.glides.begin(params, ctx.len);
        let share_at = |k: usize, i: usize| (knobs.at(k, i, 0.0) / 100.0).clamp(0.0, 1.0);
        let rumbling = s.rumble_level > 0.0 || knobs.at(kick::RUMBLE_LEVEL, 0, 0.0) > 0.0;
        let rumble = self.rumble.prepare(rumbling, sr, s.rumble_decay, s.rumble_tone);
        let apart = self.sides.prepare(rumbling && s.width > 0.0, sr, s.rumble_decay, s.rumble_tone);
        if apart.is_some() {
            self.sides_cut.highpass(RUMBLE_SIDES_FROM, sr);
        }
        let closing = s.gate && self.voices.iter().any(|v| v.active && v.end.is_finite());
        let gliding = knobs.moved([kick::TONE, kick::OUTPUT, kick::LIMIT]);
        let level_at = |i: usize| (db_to_gain(knobs.at(kick::OUTPUT, i, 0.0)), db_to_gain(knobs.at(kick::LIMIT, i, 0.0)));
        let open_at = |i: usize| if knobs.at(kick::TONE, i, 20000.0) >= 19999.0 { 1.0 } else { follow(knobs.at(kick::TONE, i, 20000.0)) };
        let (mut tone, (mut level, mut limit)) = (open_at(0), level_at(0));
        let driving = knobs.moved([kick::SUB_DRIVE, kick::SUB_MIX, kick::DRIVE, kick::DRIVE_MIX]);
        let drives_at = |i: usize, mul: f64| [Drive::new(s.drives[0], share_at(kick::SUB_DRIVE, i) * mul, share_at(kick::SUB_MIX, i)), Drive::new(s.drives[1], share_at(kick::DRIVE, i) * mul, share_at(kick::DRIVE_MIX, i))];
        // Each hit's own: one cut off by a softer one keeps its.
        let mut drives = self.voices.map(|v| drives_at(0, v.drive_mul));
        let has_partials = s.partials.iter().any(|p| p.level > 0.0);
        for i in 0..ctx.len {
            let mut hit = [0.0; 2];
            let mut over = 0.0;
            if gliding {
                (tone, (level, limit)) = (open_at(i), level_at(i));
            }
            for (v, drives) in self.voices.iter_mut().zip(&mut drives).filter(|(v, _)| v.active) {
                if v.fading {
                    v.fade -= dt / FADE;
                    if v.fade <= 0.0 {
                        v.active = false;
                        continue;
                    }
                }
                v.closing |= closing && ctx.beat + i as f64 * ctx.beats_per_sample >= v.end;
                if v.closing {
                    v.gate -= dt / s.release;
                    if v.gate <= 0.0 {
                        v.active = false;
                        continue;
                    }
                }
                if driving {
                    *drives = drives_at(i, v.drive_mul);
                }
                // Sliding to a note.
                if v.shift != v.target {
                    let (step, apart) = (v.slide * dt, v.target - v.shift);
                    v.shift = if apart.abs() <= step { v.target } else { v.shift + step * apart.signum() };
                }
                let t = v.t;
                let length = s.length * v.length_mul;
                let ends = length.max(click_end) + RING;
                let x = t / length;
                let mut body = 0.0;
                let mut amp = 0.0;
                if x < 1.0 {
                    let fall = s.pitch.at(t / s.length);
                    let hz = (s.rest + (fall - s.rest) * v.fall_mul + v.shift).exp2() * v.pitch_mul;
                    body = (TAU * v.phase).sin();
                    v.phase = (v.phase + hz.min(sr * 0.49) * dt).fract();
                    if has_partials {
                        let gone = kick::along(x);
                        for (p, phase) in s.partials.iter().zip(&mut v.partials) {
                            let hz = hz * p.ratio;
                            // One past what there is room for would come back from the top.
                            if p.level > 0.0 && hz < sr * 0.49 {
                                body += (TAU * *phase).sin() * p.level * (-p.fall * gone).exp();
                            }
                            *phase = (*phase + hz.min(sr * 0.49) * dt).fract();
                        }
                        body *= s.share;
                    }
                    amp = s.amp.at(x) * ease((1.0 - x) * length / EASE);
                    body = v.middle[0].run(drives[0].at(body * amp * FULL * share_at(kick::SUB_LEVEL, i)), if drives[0].kind == 3 { middle } else { 0.0 });
                }
                let clicks = if t < click_end { v.click(&s, sample, sr, sample_follow, band_g, noise_level) } else { [0.0; 2] };
                let click_level = share_at(kick::CLICK_LEVEL, i) * v.click_mul * FULL;
                let mut sides = [0.0; 2];
                for (side, y) in sides.iter_mut().enumerate() {
                    let x = v.middle[1 + side].run(drives[1].at(body + clicks[side] * click_level), if drives[1].kind == 3 { middle } else { 0.0 });
                    v.low[side] += (x - v.low[side]) * tone;
                    *y = if cutting { low_cut(&mut v.cut[side], v.low[side], cut_g) } else { v.low[side] } * limit;
                }
                // The limiter: brought down at once to what it may be, and let go as fast as a low wave is long.
                let now = sides[0].abs().max(sides[1].abs());
                v.loudest[0] = v.loudest[0].max(now);
                v.loud_for += dt;
                if v.loud_for >= LIMIT_HOLD {
                    (v.loudest, v.loud_for) = ([now, v.loudest[0]], 0.0);
                }
                let most = v.loudest[0].max(v.loudest[1]);
                v.loud = most.max(most + (v.loud - most) * lets_go);
                let held = if v.loud > CEILING { CEILING / v.loud } else { 1.0 };
                let after = held * v.gain * if v.fading { ease(v.fade) } else { 1.0 } * if v.closing { ease(v.gate) } else { 1.0 } * ease((ends - v.t) / RING);
                for (hit, y) in hit.iter_mut().zip(sides) {
                    *hit += y * after;
                }
                over += amp * v.gain * if v.fading { v.fade } else { 1.0 };
                v.t += dt;
                if v.t >= ends {
                    v.active = false;
                }
            }
            // The rumble, fed by the hit and coming up as it dies away, so it doesn't blur the hit's
            // low end.
            self.over += (over.min(1.0) - self.over) * duck;
            if let Some(trips) = &rumble {
                let level = share_at(kick::RUMBLE_LEVEL, i) * RUMBLE * (1.0 - RUMBLE_DUCK * self.over);
                let fed = (hit[0] + hit[1]) * 0.5;
                let middle = self.rumble.run(fed, trips);
                let apart = apart.as_ref().map_or(0.0, |trips| self.sides_cut.run(self.sides.run(fed, trips), 0) * RUMBLE_SIDES * s.width);
                hit[0] += (middle + apart) * level;
                hit[1] += (middle - apart) * level;
            }
            for (out, y) in [&mut out.l, &mut out.r].into_iter().zip(hit) {
                // Never past full scale: two hits over each other or the rumble can take it there, and
                // only the last hundredth or so is rounded.
                let y = if y.abs() > CEILING { (CEILING + (1.0 - CEILING) * ((y.abs() - CEILING) / (1.0 - CEILING)).tanh()) * y.signum() } else { y };
                out[i] += (y * level) as f32;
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
    use crate::model::kick::{BEND, DECAY, LEVEL, RATIO, TIME, VALUE};

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut params = kick::params();
        for (i, v) in edits {
            params[*i].value = params[*i].normalize(*v);
        }
        params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// A body alone, at full over `length` ms, at `hz` all along: no click, drive or limiter.
    fn plain(length: f32, hz: f32, more: &[(usize, f32)]) -> Vec<f32> {
        let mut edits = vec![
            (kick::LENGTH, length), (kick::PITCH, hz), (kick::PITCH_START, hz), (kick::PITCH_POINTS, 0.0), (kick::AMP_START, 100.0), (kick::AMP_POINTS, 1.0), (kick::amp(0) + TIME, 100.0), (kick::amp(0) + VALUE, 100.0),
            (kick::CLICK_LEVEL, 0.0), (kick::SUB_MIX, 0.0), (kick::DRIVE_MIX, 0.0), (kick::LIMIT, 0.0),
        ];
        edits.extend_from_slice(more);
        values(&edits)
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    fn level_db(x: &[f32]) -> f32 {
        20.0 * rms(x).max(1e-9).log10()
    }

    fn peak(x: &[f32]) -> f32 {
        x.iter().fold(0.0f32, |m, v| m.max(v.abs()))
    }

    /// Hits as (start s, end s, note, velocity), both sides.
    fn hits(params: &[f32], notes: &[(f32, f32, u8, f32)], seconds: f32, rate: f32) -> (Vec<f32>, Vec<f32>) {
        let mut synth = KickSynth::new();
        let (mut l, mut r) = (Vec::new(), Vec::new());
        let (mut started, mut ended) = (vec![false; notes.len()], vec![false; notes.len()]);
        for frame in 0..(seconds * rate / SLICE as f32).ceil() as u64 {
            let t = frame as f32 * SLICE as f32 / rate;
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
            let mut block = Block::default();
            synth.render(&context(rate, frame), params, &[], &mut block);
            l.extend_from_slice(&block.l);
            r.extend_from_slice(&block.r);
        }
        (l, r)
    }

    fn context(rate: f32, frame: u64) -> Context {
        Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: frame * SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 }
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

    /// The level of `x` at `hz`, a sine at full 0 dB: a whole number of its waves is to be in it.
    fn at_hz(x: &[f32], hz: f64, rate: f64) -> f64 {
        let (s, c) = x.iter().enumerate().fold((0.0, 0.0), |(s, c), (i, v)| {
            let p = TAU * hz * i as f64 / rate;
            (s + *v as f64 * p.sin(), c + *v as f64 * p.cos())
        });
        20.0 * ((s * s + c * c as f64).sqrt() * 2.0 / x.len() as f64).max(1e-9).log10()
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
    fn a_body_goes_through_its_points() {
        let rate = 48000.0;
        let p = plain(800.0, 50.0, &[(kick::PITCH_START, 400.0), (kick::PITCH_POINTS, 1.0), (kick::pitch(0) + TIME, 25.0), (kick::pitch(0) + VALUE, 100.0), (kick::PITCH_TIME, 50.0), (kick::amp(0) + TIME, 50.0), (kick::amp(0) + VALUE, 40.0), (kick::pitch(0) + BEND, 30.0)]);
        let x = hit(&p, 1.0, 1.0, rate);
        assert!((peak(&x[..480]) - 0.707).abs() < 0.01, "it starts at full: {}", peak(&x[..480]));
        let (at, end) = (hz_at(&x, 0.195, rate), hz_at(&x, 0.45, rate));
        assert!((at - 97.0).abs() < 6.0 && (end - 50.0).abs() < 0.2, "{at} Hz at the point, {end} where it rests");
        let level = peak(&x[(0.39 * rate) as usize..(0.41 * rate) as usize]) / 0.7071;
        assert!((level - 0.4).abs() < 0.03, "{level} at the point");
        assert!(peak(&x[((0.8 + RING as f32) * rate) as usize + SLICE..]) == 0.0, "and it is over at its length");
        assert!(clicks_db(&x, (0.7 * rate) as usize, rate) < -70.0);
    }

    /// Kick 3 renders of partials: the gain, how much of the whole each is at its start, how a partial at
    /// these Decays falls.
    #[test]
    fn partials_are_as_loud_and_fall_as_kick_3s() {
        let rate = 48000.0;
        let x = |all: f32, decay: f32| hit(&plain(1000.0, 200.0, &[(kick::HARMONICS, all), (kick::partial(0) + LEVEL, 100.0), (kick::partial(0) + RATIO, 3.0), (kick::partial(0) + DECAY, decay)]), 1.0, 1.0, rate);
        // Of a body at full, in windows of 50 ms from each time.
        let levels = |x: &[f32], t: f32| [200.0, 600.0].map(|hz| 10f64.powf(at_hz(&x[(t * rate) as usize..][..2400], hz, rate as f64) / 20.0) / FULL);
        for (all, body, partial) in [(0.0, 1.0, 0.0), (50.0, 0.667, 0.333), (100.0, 0.5, 0.5)] {
            let [b, p] = levels(&x(all, 0.0), 0.1);
            assert!((b - body).abs() < 0.01 && (p - partial).abs() < 0.01, "{all} %: {b:.3} and {p:.3}");
        }
        for (decay, at) in [(25.0, [(0.05, 0.246), (0.2, 0.163), (0.6, 0.108)]), (50.0, [(0.05, 0.121), (0.2, 0.053), (0.6, 0.023)]), (100.0, [(0.05, 0.029), (0.2, 0.006), (0.6, 0.001)])] {
            for (t, there) in at {
                let is = levels(&x(100.0, decay), t)[1];
                assert!((is - there).abs() < 0.012, "{decay} % at {t} s: {is:.3}, there {there}");
            }
        }
    }

    /// What Kick 3 makes of a sine at full through each of its drives, at these shares of it.
    #[test]
    fn the_drives_shape_a_wave_as_kick_3s_do() {
        let shares = [0.1, 0.3, 0.5, 0.7, 1.0];
        let there: [(usize, f64, [f64; 5], f64); 16] = [
            (0, 0.0, [0.100, 0.300, 0.500, 0.700, 1.000], 0.002), (0, 0.2, [0.120, 0.357, 0.588, 0.806, 1.100], 0.003), (0, 0.4, [0.140, 0.415, 0.675, 0.911, 1.200], 0.003),
            (1, 0.0, [0.064, 0.191, 0.318, 0.443, 0.630], 0.02), (1, 0.25, [0.115, 0.339, 0.555, 0.756, 1.031], 0.05), (1, 0.5, [0.206, 0.567, 0.834, 1.016, 1.198], 0.05), (1, 1.0, [0.177, 0.413, 0.497, 0.525, 0.541], 0.05),
            (2, 0.0, [0.092, 0.275, 0.448, 0.608, 0.815], 0.02), (2, 0.1, [0.146, 0.427, 0.676, 0.880, 1.100], 0.02), (2, 0.25, [0.288, 0.781, 1.099, 1.268, 1.357], 0.03), (2, 1.0, [1.380; 5], 0.002),
            (4, 0.0, [0.092, 0.278, 0.446, 0.536, 0.607], 0.02), (4, 0.1, [0.146, 0.426, 0.563, 0.624, 0.669], 0.03), (4, 0.3, [0.356, 0.635, 0.692, 0.723, 0.752], 0.03), (4, 0.5, [0.679, 0.758, 0.792, 0.812, 0.823], 0.03), (4, 1.0, [0.859, 0.918, 0.947, 0.966, 0.975], 0.03),
        ];
        for (kind, amount, out, near) in there {
            let drive = Drive::new(kind, amount, 1.0);
            // A soft wave into a hard Clip comes out up to 1 dB under what it does there.
            let near = if kind == 4 && amount >= 0.5 { 0.08 } else { near };
            for (x, there) in shares.into_iter().zip(out) {
                let is = drive.at(x * FULL) / FULL;
                assert!((is - there).abs() < near, "{} at {amount}: {x} comes to {is:.3}, there {there}", kick::DRIVES[kind]);
                assert!((drive.at(-x * FULL) / FULL + is).abs() < 1e-9);
            }
        }
        // The tube's is to one side; its two together are what it makes of a wave there.
        for (amount, there) in [(0.2, [0.061, 0.184, 0.307, 0.430, 0.615]), (0.4, [0.093, 0.279, 0.465, 0.651, 0.935]), (0.6, [0.191, 0.574, 0.947, 1.316, 1.414])] {
            let drive = Drive::new(3, amount, 1.0);
            for (x, there) in shares.into_iter().zip(there) {
                let is = (drive.at(x * FULL) - drive.at(-x * FULL)) / 2.0 / FULL;
                assert!((is - there).abs() < 0.16, "Tube at {amount}: {x} comes to {is:.3}, there {there}");
            }
        }
        for kind in 0..kick::DRIVES.len() {
            assert_eq!(Drive::new(kind, 0.7, 0.0).at(0.3), 0.3, "none of it at no mix");
            let mut last = f64::MIN;
            for k in -200..=200 {
                let y = Drive::new(kind, 0.6, 1.0).at(k as f64 / 200.0);
                assert!(y.is_finite() && (kind == 0 || y >= last - 1e-9), "{} turns back at {k}", kick::DRIVES[kind]);
                last = y;
            }
        }
    }

    #[test]
    fn the_limiter_brings_a_hit_up_to_its_ceiling_and_no_further() {
        let rate = 48000.0;
        let at = |limit: f32| hit(&plain(600.0, 60.0, &[(kick::LIMIT, limit), (kick::AMP_POINTS, 2.0), (kick::amp(0) + TIME, 10.0), (kick::amp(1) + VALUE, 25.0), (kick::amp(1) + TIME, 40.0)]), 1.0, 0.6, rate);
        for limit in [0.0, 3.0, 6.0, 12.0] {
            let x = at(limit);
            let top = (0.7071 * 10f32.powf(limit / 20.0)).min(CEILING as f32);
            assert!((peak(&x) - top).abs() < 0.01, "{limit} dB peaks at {}", peak(&x));
            // What is under the ceiling comes up by as much.
            let tail = peak(&x[(0.32 * rate) as usize..(0.37 * rate) as usize]);
            assert!((tail / peak(&at(0.0)[(0.32 * rate) as usize..(0.37 * rate) as usize]) - 10f32.powf(limit / 20.0)).abs() < 0.02 * 10f32.powf(limit / 20.0), "{limit} dB: {tail}");
        }
    }

    #[test]
    fn a_limited_hit_has_no_buzz_in_it_and_no_tick_at_its_end() {
        let rate = 48000.0;
        // Low cut and brought up 7 dB, as Bass House is: what is above 1.5 kHz once it has fallen, and as it ends.
        let x = hit(&plain(420.0, 47.0, &[(kick::LIMIT, 7.0), (kick::LOW_CUT, 28.0)]), 1.0, 0.6, rate);
        let above = |from: f32, to: f32| clicks_db(&x[..(to * rate) as usize], (from * rate) as usize, rate);
        assert!(above(0.06, 0.38) < -60.0, "{:.0} dB in the body", above(0.06, 0.38));
        assert!(above(0.4, 0.6) < -55.0, "{:.0} dB as it ends", above(0.4, 0.6));
    }

    #[test]
    fn a_new_hit_takes_over_the_last_without_a_jump() {
        let rate = 48000.0;
        let x = hits(&plain(900.0, 48.0, &[]), &[(0.0, 9.0, 36, 1.0), (0.105, 9.0, 36, 0.4)], 0.3, rate).0;
        let jump = x[(0.1 * rate) as usize..(0.12 * rate) as usize].windows(2).fold(0f32, |m, w| m.max((w[1] - w[0]).abs()));
        assert!(jump < 0.05, "a jump of {jump} between the hits");
    }

    #[test]
    fn velocity_moves_what_it_is_asked_to_and_variation_wanders() {
        let rate = 48000.0;
        // 0.25 of full velocity at 60% is 5.2 dB, however hard it is driven.
        for kind in 0..kick::DRIVES.len() {
            for drive in [0.0, 30.0, 100.0] {
                let p = plain(500.0, 60.0, &[(kick::DRIVE_TYPE, kind as f32), (kick::DRIVE, drive), (kick::DRIVE_MIX, 100.0), (kick::LIMIT, 6.0), (kick::VELOCITY, 60.0)]);
                let softer = 20.0 * (peak(&hit(&p, 0.25, 0.2, rate)) / peak(&hit(&p, 1.0, 0.2, rate))).log10();
                assert!((softer + 5.2).abs() < 0.1, "{} at {drive}%: {softer:.1} dB", kick::DRIVES[kind]);
            }
        }
        let swept = |velocity: f32| hz_at(&hit(&plain(600.0, 50.0, &[(kick::PITCH_START, 400.0), (kick::PITCH_TIME, 50.0), (kick::VEL_PITCH, 100.0)]), velocity, 0.3, rate), 0.005, rate);
        assert!(swept(0.3) < 0.7 * swept(1.0), "a soft hit falls less far: {} against {}", swept(0.3), swept(1.0));
        let clicks = |amount: f32| {
            let p = plain(300.0, 50.0, &[(kick::VEL_CLICK, amount), (kick::CLICK_LEVEL, 80.0), (kick::SUB_LEVEL, 0.0)]);
            level_db(&hit(&p, 0.3, 0.1, rate)[..480]) - level_db(&hit(&p, 1.0, 0.1, rate)[..480])
        };
        assert!(clicks(100.0) < clicks(0.0) - 5.0);
        let third = |amount: f32| {
            let x = hit(&plain(1000.0, 60.0, &[(kick::VEL_DRIVE, amount), (kick::DRIVE, 80.0), (kick::DRIVE_MIX, 100.0)]), 0.3, 0.2, rate);
            at_hz(&x[..8000], 180.0, rate as f64) - at_hz(&x[..8000], 60.0, rate as f64)
        };
        assert!(third(100.0) < third(0.0) - 6.0, "a soft hit drives less: {:.0} dB against {:.0}", third(100.0), third(0.0));
        let late = |amount: f32| level_db(&hit(&plain(500.0, 60.0, &[(kick::VEL_DECAY, amount)]), 0.1, 0.5, rate)[(0.25 * rate) as usize..(0.4 * rate) as usize]);
        assert!(late(100.0) < late(0.0) - 20.0, "and is shorter");
        let four = |variation: f32| hits(&plain(450.0, 48.0, &[(kick::VARIATION, variation)]), &[(0.0, 0.4, 36, 1.0), (0.5, 0.9, 36, 1.0), (1.0, 1.4, 36, 1.0), (1.5, 1.9, 36, 1.0)], 2.0, rate).0;
        let pitches = |x: &[f32]| (0..4).map(|i| hz_at(x, i as f32 * 0.5 + 0.1, rate)).collect::<Vec<_>>();
        let (same, varied) = (pitches(&four(0.0)), pitches(&four(100.0)));
        assert!(same.iter().all(|p| (p - 48.0).abs() < 0.05), "{same:?}");
        let (lo, hi) = varied.iter().fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(*p), h.max(*p)));
        assert!(1200.0 * (hi / lo).log2() > 15.0, "they wander: {varied:?}");
    }

    #[test]
    fn a_gate_cuts_the_kick_at_its_note_and_a_glide_slides_between_held_notes() {
        let rate = 48000.0;
        let gated = |gate: f32| hits(&plain(1500.0, 50.0, &[(kick::GATE, gate), (kick::RELEASE, 40.0)]), &[(0.0, 0.2, 36, 1.0)], 0.8, rate).0;
        let after = |x: &[f32]| level_db(&x[(0.3 * rate) as usize..(0.4 * rate) as usize]);
        assert!(after(&gated(1.0)) < -60.0 && after(&gated(0.0)) > -12.0, "gated it is gone 100 ms after its note; ungated it rings");
        assert!(clicks_db(&gated(1.0), (0.19 * rate) as usize, rate) < -58.0);
        let slid = |glide: f32| hits(&plain(1500.0, 48.0, &[(kick::KEY_TRACK, 1.0), (kick::GLIDE, glide)]), &[(0.0, 1.0, 36, 1.0), (0.4, 1.0, 43, 1.0)], 1.2, rate).0;
        let (jump, slide) = (slid(0.0), slid(150.0));
        assert!((hz_at(&jump, 0.42, rate) - 71.9).abs() < 1.0, "without a glide the new note is there at once: {}", hz_at(&jump, 0.42, rate));
        let mid = hz_at(&slide, 0.48, rate);
        assert!(mid > 55.0 && mid < 70.0 && (hz_at(&slide, 0.7, rate) - 71.9).abs() < 1.0, "with one it is on its way at 80 ms ({mid}) and there by 300");
        assert!(level_db(&slide[(0.38 * rate) as usize..(0.5 * rate) as usize]) > -9.0, "and it keeps sounding through the slide");
    }

    #[test]
    fn a_low_cut_and_a_tone_take_out_what_is_past_them() {
        let rate = 48000.0;
        let low = |hz: f32| at_hz(&hit(&plain(1000.0, 30.0, &[(kick::LOW_CUT, hz)]), 1.0, 0.6, rate)[9600..19200], 30.0, rate as f64);
        assert!(low(60.0) < low(10.0) - 11.0 && low(60.0) > low(10.0) - 14.0, "{:.1} dB", low(60.0) - low(10.0));
        let high = |hz: f32| at_hz(&hit(&plain(1000.0, 200.0, &[(kick::TONE, hz)]), 1.0, 0.6, rate)[9600..19200], 200.0, rate as f64);
        assert!((high(200.0) - high(20000.0) + 3.0).abs() < 0.3 && (high(20000.0) + 3.01).abs() < 0.02, "{:.1} dB", high(200.0) - high(20000.0));
    }

    #[test]
    fn a_click_comes_up_knocks_and_leaves_a_tail() {
        let rate = 48000.0;
        let click = |more: &[(usize, f32)]| {
            let bare = [(kick::SUB_LEVEL, 0.0), (kick::CLICK_LEVEL, 80.0), (kick::CLICK_TYPE, 0.0), (kick::CLICK_DECAY, 4.0), (kick::CLICK_TONE, 1000.0), (kick::CLICK_ATTACK, 0.0), (kick::CLICK_KNOCK, 0.0), (kick::CLICK_TAIL, 0.0)];
            hit(&plain(300.0, 50.0, &[&bare, more].concat()), 1.0, 0.3, rate)
        };
        let ms = |x: &[f32], from: f32, to: f32| level_db(&x[(from * 48.0) as usize..(to * 48.0) as usize]);
        let (at_once, slow) = (click(&[]), click(&[(kick::CLICK_ATTACK, 8.0)]));
        assert!(ms(&slow, 0.0, 1.0) < ms(&at_once, 0.0, 1.0) - 6.0 && ms(&slow, 3.0, 9.0) > ms(&at_once, 3.0, 9.0), "it comes up over its attack, and no softer");
        let (short, tail) = (click(&[]), click(&[(kick::CLICK_TAIL, 50.0), (kick::TAIL_DECAY, 40.0)]));
        assert!(ms(&short, 40.0, 60.0) < -75.0, "{:.0} dB", ms(&short, 40.0, 60.0));
        assert!((-55.0..-20.0).contains(&ms(&tail, 40.0, 60.0)), "{:.0} dB", ms(&tail, 40.0, 60.0));
        // A long knock in a click with no noise to speak of comes to rest at its pitch.
        let knock = click(&[(kick::CLICK_KNOCK, 100.0), (kick::KNOCK_PITCH, 400.0), (kick::KNOCK_DECAY, 40.0), (kick::CLICK_DECAY, 0.4)]);
        let hz = hz_at(&knock, 0.18, rate);
        assert!((hz - 400.0).abs() < 8.0, "{hz} Hz");
        // As loud however narrow, near enough.
        let narrow = |focus: f32| level_db(&click(&[(kick::CLICK_FOCUS, focus), (kick::CLICK_DECAY, 60.0)])[..4800]);
        assert!((narrow(20.0) - narrow(70.0)).abs() < 3.0, "{:.1} and {:.1} dB", narrow(20.0), narrow(70.0));
    }

    #[test]
    fn a_loaded_sample_becomes_the_click() {
        let rate = 48000.0;
        let blip: Vec<f32> = (0..480).map(|i| if i < 240 { 0.8 } else { -0.8 }).collect();
        let sample = vec![Some(Arc::new(AudioBuffer::new(48000, blip.clone(), blip)))];
        let click = |kind: f32, samples: &[Option<Arc<AudioBuffer>>]| preview(&plain(100.0, 50.0, &[(kick::SUB_LEVEL, 0.0), (kick::CLICK_LEVEL, 100.0), (kick::CLICK_TONE, 16000.0), (kick::CLICK_TYPE, kind)]), samples, 0.05, rate);
        let on = click(kick::SAMPLE_CLICK as f32, &sample);
        assert!(on[100] > 0.2 && on[400] < -0.2, "the click follows the sample's shape: {} {}", on[100], on[400]);
        assert!(on[2000].abs() < 1e-3, "and stops when the sample ends");
        assert!(click(kick::SAMPLE_CLICK as f32, &[]).iter().all(|v| v.abs() < 1e-6), "without a sample loaded there is no click");
        for kind in 0..kick::SAMPLE_CLICK {
            assert!(peak(&click(kind as f32, &sample)) > 0.1, "{} is heard", kick::CLICKS[kind]);
        }
        let noise = |rate: f32| level_db(&hit(&plain(300.0, 50.0, &[(kick::CLICK_TYPE, 0.0), (kick::CLICK_LEVEL, 80.0), (kick::CLICK_DECAY, 60.0), (kick::SUB_LEVEL, 0.0)]), 1.0, 0.1, rate)[..(0.05 * rate) as usize]);
        assert!((noise(96000.0) - noise(48000.0)).abs() < 1.2, "{:.1} dB at 96 kHz, {:.1} at 48", noise(96000.0), noise(48000.0));
    }

    #[test]
    fn the_rumble_makes_way_for_the_hit_stays_in_the_middle_and_is_forgotten_once_off() {
        let rate = 48000.0;
        let notes = [(0.0, 9.0, 36, 1.0), (0.46, 9.0, 36, 1.0), (0.92, 9.0, 36, 1.0)];
        let kick = |more: &[(usize, f32)]| plain(300.0, 50.0, &[&[(kick::amp(0) + TIME, 60.0), (kick::OUTPUT, -9.0), (kick::RUMBLE_DECAY, 1200.0)], more].concat());
        let dry = hits(&kick(&[]), &notes, 1.4, rate).0;
        let rumble = |more: &[(usize, f32)]| {
            let (l, r) = hits(&kick(&[&[(kick::RUMBLE_LEVEL, 70.0)], more].concat()), &notes, 1.4, rate);
            [l, r].map(|x| x.iter().zip(&dry).map(|(a, b)| a - b).collect::<Vec<f32>>())
        };
        let [middle, right] = rumble(&[]);
        assert_eq!(middle, right);
        let at = |t: f32| level_db(&middle[(t * rate) as usize..((t + 0.03) * rate) as usize]);
        assert!(at(0.96) < at(1.25) - 9.0 && at(1.25) > -50.0, "{:.1} dB under the hit, {:.1} after it", at(0.96), at(1.25));
        let low = |x: &[f32]| {
            let mut cut = Biquad::default();
            cut.lowpass(100.0, rate as f64);
            level_db(&x.iter().map(|v| cut.run(*v as f64, 0) as f32).collect::<Vec<_>>()[24000..])
        };
        let [l, r] = rumble(&[(kick::WIDTH, 100.0)]);
        assert_ne!(l, r);
        let mono: Vec<f32> = l.iter().zip(&r).map(|(a, b)| (a + b) * 0.5).collect();
        assert!(low(&mono) > low(&l).max(low(&r)) - 1.0, "mixed to one it keeps its low end");
        // Turned off and on again it doesn't play what was in it.
        let mut synth = KickSynth::new();
        let (on, off) = (kick(&[(kick::RUMBLE_LEVEL, 80.0)]), kick(&[]));
        synth.note_on(NoteOn::held(36, 1.0), &on);
        let mut out = Vec::new();
        for frame in 0..(3.0 * rate) as u64 / SLICE as u64 {
            let t = frame as f32 * SLICE as f32 / rate;
            let mut block = Block::default();
            synth.render(&context(rate, frame), if t > 0.6 && t < 2.5 { &off } else { &on }, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        assert!(level_db(&out[(0.5 * rate) as usize..(0.58 * rate) as usize]) > -50.0 && peak(&out[(2.4 * rate) as usize..]) < 1e-4);
    }

    /// Written notes as (start, end, note, velocity) in beats at 120 bpm, the song going round after
    /// `around` beats.
    fn written(params: &[f32], notes: &[(f64, f64, u8, f32)], around: f64, seconds: f64, rate: f64) -> Vec<f32> {
        let mut synth = KickSynth::new();
        let mut out = Vec::new();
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
            let ctx = Context { beat, position: beat, beats_per_sample: bps, ..context(rate as f32, frame) };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        out
    }

    fn preset(name: &str) -> Vec<f32> {
        let mut device = crate::model::Device::create("Kick Synth", crate::model::Uid(1)).unwrap();
        crate::presets::built_in_named("Kick Synth", name).unwrap().apply(&mut device);
        device.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    #[test]
    fn a_line_written_in_a_clip_slides_and_its_808_is_in_tune_with_the_keys() {
        let rate = 48000.0;
        let line = |second: f64| written(&preset("Trap 808"), &[(0.0, 1.0, 36, 1.0), (second, 2.5, 43, 1.0)], 99.0, 1.2, rate as f64);
        let keys = |hz: f32| 12.0 * (hz / 440.0).log2() + 69.0;
        let slid = line(0.8);
        for (at, key) in [(0.3, 36.0), (0.8, 43.0)] {
            let off = (keys(hz_at(&slid, at, rate)) - key) / 12.0;
            assert!((off - off.round()).abs() < 0.02, "key {key} sounds {:.2} st from it", off * 12.0);
        }
        let on_the_way = hz_at(&slid, 0.42, rate);
        assert!(on_the_way > 32.0 && on_the_way < 49.5, "on its way 20 ms on: {on_the_way} Hz");
        let hit = hz_at(&line(1.0), 0.503, rate);
        assert!(hit > 60.0, "a note right after the last hits: {hit} Hz");
    }

    #[test]
    fn a_hit_not_gated_rings_on_over_the_songs_loop() {
        let rate = 48000.0;
        let after = |gate: f32| {
            let x = written(&plain(1500.0, 50.0, &[(kick::GATE, gate), (kick::RELEASE, 40.0)]), &[(3.5, 3.9, 36, 1.0)], 4.0, 2.4, rate);
            level_db(&x[(2.1 * rate) as usize..(2.2 * rate) as usize])
        };
        assert!(after(0.0) > -12.0 && after(1.0) < -80.0, "100 ms past the loop's start {:.1} dB, gated {:.1}", after(0.0), after(1.0));
    }

    #[test]
    fn the_presets_punch_in_their_first_moments() {
        let rate = 48000.0;
        // The share of the power in the first 100 ms between 60 and 250 Hz, where a kick's punch
        // is: below it most speakers play little, so a kick all sub has no weight on them.
        let punch = |x: &[f32]| {
            let mut cuts = [Biquad::default(); 2];
            cuts[0].highpass(60.0, rate as f64);
            cuts[1].lowpass(250.0, rate as f64);
            let band: Vec<f32> = x.iter().map(|v| {
                let high = cuts[0].run(*v as f64, 0);
                cuts[1].run(high, 0) as f32
            }).collect();
            (rms(&band) / rms(x)).powi(2)
        };
        for made in crate::presets::built_in("Kick Synth") {
            let x = preview(&preset(&made.name), &[], 1.0, rate);
            let share = punch(&x[..4800]);
            assert!(share > 0.3, "{} has {:.0}% of its first moments in the punch", made.name, share * 100.0);
            assert!(peak(&x) > 0.7 && peak(&x) <= 1.0, "{} peaks at {}", made.name, peak(&x));
        }
    }
}
