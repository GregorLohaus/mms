//! The String Synth: a waveguide string that moves up and down and along its bridge, losing its highs
//! and stretching its partials as a string's material does, plucked, struck with a nonlinear felt
//! hammer or bowed, up to three to a note coupled at the bridge (Weinreich), through a zero-latency
//! acoustic body (or a sampled impulse response).

use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use rustfft::num_complex::Complex64;

use super::body::BodyEngine;
use super::dsp::{Biquad, Block, Context, Expression, ExpressionKind, Glides, Instrument, NoteOn, Route, Routes, db_to_gain, midi_hz, param, white};
use super::oversample::hermite;
use super::convolve::{Convolver, Found, Impulse, PARTITION};
use super::thiran::Thiran;
use crate::audio_data::AudioBuffer;
use crate::model::strings as s;

const VOICES: usize = 16;
/// The most parameters notes' expressions move, and the most keys held at once in Mono or Legato.
const ROUTES: usize = 64;
const HELD: usize = 64;
/// Room for voices taken by new notes to fade out in.
const SPARE: usize = 4;
/// The most strings a note has.
const STRANDS: usize = 3;
/// The lowest a string is tuned, for how long its delay lines are.
pub(super) const LOWEST: f64 = 20.0;
/// The shortest a stretch of string is, in samples, so its delay reads between samples it holds.
pub(super) const SHORTEST: f64 = 2.5;
/// How long a taken voice takes to fade out.
const STEAL_FADE: f64 = 0.005;
/// Pluck release duration as a share of the period, and brightness rounding range in octaves above f0.
const LET_GO: f64 = 0.08;
const ROUNDED: (f64, f64) = (1.1, 5.2);
/// How quiet a voice gets before it stops, after it is let go or rung out.
const SILENT: f64 = 1e-5;
/// Calibration constants for pluck, hammer strike, and bow velocity against bridge output.
const PLUCK: f64 = 12.8 / 48000.0;
const STRIKE: f64 = 0.70;
const BOW_SPEED: f64 = 0.20;
const CONTACT: f64 = 0.00044;
/// Reference pitch (C4) for pitch-dependent scaling.
pub(super) const MIDDLE: f64 = 261.63;
/// How much sooner a string rings out the higher it is tuned: Decay is C4's, others' go as their
/// pitch to the minus this.
pub(super) const REGISTER: f64 = 0.6;
/// How much of a pluck and of a strike moves the string along the bridge, which takes less of that,
/// so it rings on when the rest has gone, in this share of the Decay. How far apart in tune the two
/// are, and how far that varies from string to string, in cents.
const SIDEWAYS: (f64, f64) = (0.2, 0.12);
const PROMPT: f64 = 0.6;
const APART: (f64, f64) = (0.6, 0.2);
/// Allpasses in the loop that stretch its partials, and how inharmonic C4 is at full Stiffness.
pub(super) const STIFF_STAGES: usize = 4;
const STIFFEST: f64 = 1.5e-3;
/// How many of its cycles a harmonic rings for as the string's material goes (its Q), undamped and
/// at full Damping; and the harmonics the loop's two shelves start at, which lose each harmonic
/// about as much more as it is higher.
const LEAST_LOSSY: f64 = 7400.0;
const MOST_LOSSY: f64 = 32.0;
const SHELVES: [f64; 2] = [3.0, 21.0];
/// The most a loop keeps each time round, so nothing grows, DC neither.
const MOST_KEPT: f64 = 0.99998;
/// How far apart a note's strings are tuned at full Detune, in cents.
const DETUNE_CENTS: f64 = 12.0;
/// Weinreich passive bridge coupling across multiple strands of a note (in-phase mode dumps energy
/// into the soundboard slightly faster than out-of-phase modes).
const BRIDGE_COUPLE: f64 = 0.007;
/// Sympathy: how much of what the bridge takes from every string goes back into the others at full.
const SYMPATHY: f64 = 1.0;
/// Left-hand vibrato depth at full (cents), onset time (s), and rate wander.
const VIBRATO_CENTS: f64 = 30.0;
const VIBRATO_IN: f64 = 0.3;
const VIBRATO_WANDER: f64 = 0.08;
/// Tension pitch glide at full Tension when the bridge wave reaches `TENSION_AT`.
const TENSION_CENTS: f64 = 60.0;
const TENSION_AT: f64 = 0.08;
/// Pick/finger scrape and bow rosin texture constants.
const SCRAPE_T: f64 = 0.010;
const SCRAPE: f64 = 14.0;
const HAIR: f64 = 0.22;
/// Light touch at a harmonic node: fraction of transverse displacement damped each pass.
const TOUCH: f64 = 0.45;
/// Finger at the nut end: lowpass cutoff range down to this at full Finger.
const FINGER_CUT: f64 = 800.0;
const TOP: f64 = 16000.0;
/// Hammer-on push scale for slurred plucks/strikes.
const HAMMER: f64 = 0.72;
/// How slow the bow gets as it changes direction on a Mono re-bow, to come up over the Attack again.
const BOW_CHANGE: f64 = 0.1;
/// The most of what comes in that a bow the string sticks to sends back (the string rolls under it,
/// so never all), how long its hair takes to grip, and the speed its friction is as steep at as
/// Pressure has it: a slower bow's is steeper, by the root of how much, so it holds the string too.
const STICK: f64 = 0.82;
const GRIP: f64 = 0.0036;
const BOW_STEADY: f64 = 0.085;
/// Sampled body convolution gain.
const BODY_SAMPLE: f64 = 1.0;
/// Microphone level and stereo spread along the string.
const MIC_LEVEL: f64 = 0.78;
pub const MIC_SPREAD: f64 = 0.6;
/// Nonlinear hammer substeps per sample for unconditional stability at every sample rate.
const HAMMER_SUBSTEPS: usize = 4;

/// A delay line: what went in some samples ago, read between samples.
pub(super) struct Line {
    buf: Vec<f64>,
    at: usize,
}

impl Line {
    /// One holding at least `len` samples: a power of two of them, so its places wrap round by a mask.
    pub(super) fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len.next_power_of_two()], at: 0 }
    }

    pub(super) fn clear(&mut self) {
        self.buf.fill(0.0);
    }

    /// What went in `delay` samples before what goes in next: kept to between 2 (for the four
    /// samples a cubic reads around it) and the line's length, whatever asks.
    pub(super) fn read(&self, delay: f64) -> f64 {
        let len = self.buf.len() as i64;
        let delay = if delay.is_finite() { delay.clamp(2.0, (len - 3) as f64) } else { 2.0 };
        let whole = delay as i64;
        let part = delay - whole as f64;
        let whole = whole as usize;
        hermite(self.back(whole - 1), self.back(whole), self.back(whole + 1), self.back(whole + 2), part)
    }

    /// What went in `k` samples before what goes in next (1 the last), `k` under the line's length.
    pub(super) fn back(&self, k: usize) -> f64 {
        self.buf[self.at.wrapping_sub(k) & (self.buf.len() - 1)]
    }

    pub(super) fn len(&self) -> usize {
        self.buf.len()
    }

    pub(super) fn write(&mut self, x: f64) {
        self.buf[self.at] = x;
        self.at = (self.at + 1) & (self.buf.len() - 1);
    }

    /// Adds `x` to what went in `k` samples before what goes in next, as if pushed in on its way.
    fn add(&mut self, k: usize, x: f64) {
        let at = self.at.wrapping_sub(k) & (self.buf.len() - 1);
        self.buf[at] += x;
    }
}

/// A first-order allpass: `a` its coefficient, from -1 (holding the lows back most) to 0 (none).
#[derive(Clone, Copy, Default)]
pub(super) struct Allpass {
    x1: f64,
    y1: f64,
}

impl Allpass {
    #[inline]
    pub(super) fn run(&mut self, a: f64, x: f64) -> f64 {
        let y = a * x + self.x1 - a * self.y1;
        (self.x1, self.y1) = (x, y);
        y
    }

    /// How many samples one with coefficient `a` holds back `w` radians a sample.
    pub(super) fn delay(a: f64, w: f64) -> f64 {
        let z = Complex64::from_polar(1.0, -w);
        let h = (a + z) / (1.0 + a * z);
        -h.arg() / w
    }
}

/// What a string's loop loses each time round: two shelves a harmonic loses more in the higher it is,
/// each `1 - depth` of what comes in and `depth` of it through a one-pole lowpass (`pole` how much of
/// a step it takes a sample), which pass DC whole and nothing louder, and `keep` of it all, under 1,
/// vertically and horizontally.
#[derive(Clone, Copy)]
pub(super) struct Loss {
    pole: [f64; 2],
    depth: [f64; 2],
    pub(super) keep: [f64; 2],
}

impl Loss {
    /// The losses for a string of `freq` whose lowest harmonic rings for `rings` seconds (60 dB),
    /// vertically and horizontally, `damping` from 0 to 1 as lossy as its material goes; and how
    /// many samples they hold the note back by.
    pub(super) fn new(freq: f64, rings: [f64; 2], damping: f64, rate: f64) -> (Self, f64) {
        // In nepers each time round: the lowest harmonic's, and the most the shelves take of it.
        let lowest = rings.map(|t| 1000f64.ln() / (freq * t.max(0.005)));
        let most = 0.45 * lowest[0].min(lowest[1]);
        let q = LEAST_LOSSY * (MOST_LOSSY / LEAST_LOSSY).powf(damping.clamp(0.0, 1.0));
        let (mut pole, mut depth) = ([0.0; 2], [0.0; 2]);
        for (k, harmonic) in SHELVES.into_iter().enumerate() {
            // A shelf that ends `deep` nepers down takes `share / (1 + (corner / freq)²)` of the
            // lowest harmonic: one that would take too much starts higher up.
            let deep = TAU * harmonic / q;
            let share = 0.5 * (1.0 - (-2.0 * deep).exp());
            let corner = (harmonic.max((share / most).sqrt()) * freq).min(rate * 0.35);
            let share = share.min(most * (1.0 + (corner / freq).powi(2)));
            pole[k] = 1.0 - (-TAU * corner / rate).exp();
            depth[k] = 1.0 - (1.0 - 2.0 * share).sqrt();
        }
        let mut loss = Self { pole, depth, keep: [1.0; 2] };
        let (gain, delay) = loss.at(TAU * freq / rate);
        loss.keep = lowest.map(|l| ((-l).exp() / gain).min(MOST_KEPT));
        (loss, delay)
    }

    pub(super) fn run(&self, state: &mut [f64; 2], x: f64) -> f64 {
        let mut y = x;
        for ((low, pole), depth) in state.iter_mut().zip(self.pole).zip(self.depth) {
            *low += (y - *low) * pole;
            y += (*low - y) * depth;
        }
        y
    }

    /// How much the shelves pass of `w` radians a sample, and how many samples they hold it back.
    fn at(&self, w: f64) -> (f64, f64) {
        let z = Complex64::from_polar(1.0, -w);
        let h = self.pole.iter().zip(self.depth).map(|(pole, depth)| 1.0 - depth + depth * pole / (1.0 - (1.0 - pole) * z)).product::<Complex64>();
        (h.norm(), -h.arg() / w)
    }

    /// Moves `share` of the way to `to`.
    pub(super) fn glide(&mut self, to: &Self, share: f64) {
        for (from, to) in [(&mut self.pole, to.pole), (&mut self.depth, to.depth), (&mut self.keep, to.keep)] {
            for (from, to) in from.iter_mut().zip(to) {
                *from += (to - *from) * share;
            }
        }
    }
}

/// How inharmonic a string of `freq` is at `stiffness` (0 to 1): its partial n sounds at
/// n · freq · √(1 + B n²), this the B.
pub(super) fn inharmonicity(freq: f64, stiffness: f64) -> f64 {
    let up = freq / MIDDLE;
    STIFFEST * stiffness * stiffness * up.powf(if up > 1.0 { 1.5 } else { 0.8 })
}

/// The coefficient of the `STIFF_STAGES` allpasses that stretch the partials of a string `period`
/// samples long by `b` (as `inharmonicity` has it), holding it back by no more than `room` samples.
/// One that holds DC back by D samples holds w back by D (D² - 1) w² / 12 less, so for the n-th
/// partial's period to be B n² / 2 of itself shorter, D³ - D = 6 B period³ / (4 π² stages).
pub(super) fn stiff_coefficient(b: f64, period: f64, room: f64) -> f64 {
    let want = 1.5 * b * period.powi(3) / (PI * PI * STIFF_STAGES as f64);
    // Newton from above the root: the cubic is convex there.
    let mut d = 1.0 + want.cbrt();
    for _ in 0..4 {
        d -= (d * d * d - d - want) / (3.0 * d * d - 1.0);
    }
    let d = d.min(room / STIFF_STAGES as f64).max(1.0);
    (1.0 - d) / (1.0 + d)
}

/// One physical string of a note: primary (vertical) waveguide split at the excitation point,
/// secondary (horizontal) polarization loop beside it that rings longer, so the two decay in two
/// stages, dispersion stiffness, finger nut damping, and per-strand bowing state.
struct Strand {
    bridge: Line,
    neck: Line,
    /// Touched: waves between excitation point, harmonic node, and nut.
    back: Line,
    beyond: Line,
    /// The string's movement along the bridge, all the way round.
    h_line: Line,
    loss: [f64; 2],
    h_loss: [f64; 2],
    stiff: [Allpass; STIFF_STAGES],
    h_stiff: [Allpass; STIFF_STAGES],
    finger: Biquad,
    /// Allpass reads inside the vertical loop (`bridge`, `neck/da`, `beyond`, `back`) and the
    /// horizontal loop (`h_tap`).
    taps: [Thiran; 4],
    h_tap: Thiran,
    /// Glided delay targets for smooth pitch bends/vibrato without clicks.
    delays: [f64; 4],
    h_delay: f64,
    /// Per-strand bowing state so multi-strand bowed notes act as independent players: how fast the
    /// bow is drawn and how far its hair grips, of all it does.
    bow: f64,
    grip: f64,
    bow_lpf: f64,
    bow_drift: f64,
    bow_noise: u32,
    bow_rosin_mid: Biquad,
    bow_rosin_hi: Biquad,
    /// Per-strand vibrato phase and tiny horizontal polarization mistuning (cents).
    vib_phase: f64,
    h_cents: f64,
}

impl Strand {
    fn new(len: usize) -> Self {
        Self {
            bridge: Line::new(len),
            neck: Line::new(len),
            back: Line::new(len),
            beyond: Line::new(len),
            h_line: Line::new(len),
            loss: [0.0; 2],
            h_loss: [0.0; 2],
            stiff: [Allpass::default(); STIFF_STAGES],
            h_stiff: [Allpass::default(); STIFF_STAGES],
            finger: Biquad::default(),
            taps: [Thiran::default(); 4],
            h_tap: Thiran::default(),
            delays: [f64::NAN; 4],
            h_delay: f64::NAN,
            bow: 0.0,
            grip: 0.0,
            bow_lpf: 0.0,
            bow_drift: 0.0,
            bow_noise: 1,
            bow_rosin_mid: Biquad::default(),
            bow_rosin_hi: Biquad::default(),
            vib_phase: 0.0,
            h_cents: APART.0,
        }
    }

    fn clear(&mut self, seed: u32, idx: usize) {
        for line in [&mut self.bridge, &mut self.neck, &mut self.back, &mut self.beyond, &mut self.h_line] {
            line.clear();
        }
        self.loss = [0.0; 2];
        self.h_loss = [0.0; 2];
        self.stiff = [Allpass::default(); STIFF_STAGES];
        self.h_stiff = [Allpass::default(); STIFF_STAGES];
        self.finger = Biquad::default();
        self.taps = [Thiran::default(); 4];
        self.h_tap = Thiran::default();
        self.delays = [f64::NAN; 4];
        self.h_delay = f64::NAN;
        self.bow = 0.0;
        self.grip = 0.0;
        self.bow_lpf = 0.0;
        self.bow_drift = 0.0;
        let mut s = seed.wrapping_add((idx as u32 + 1).wrapping_mul(0x9e37_79b9));
        self.bow_noise = s | 1;
        self.bow_rosin_mid = Biquad::default();
        self.bow_rosin_hi = Biquad::default();
        // Spread vibrato phase across strands for lush bowed ensembles.
        self.vib_phase = (idx as f64) / (STRANDS as f64);
        self.h_cents = APART.0 + APART.1 * white(&mut s);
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
    /// The note it plays, in semitones, and the one it slides to at this many a second.
    pitch: f64,
    target: f64,
    slide: f64,
    strands: Vec<Strand>,
    /// Pluck shaping states (spectral tilt + 2-pole soft rounding).
    tilt: f64,
    soft1: f64,
    soft2: f64,
    t: f64,
    push_scale: f64,
    /// Subtle per-note organic variations seeded at note-on.
    pos_jitter: f64,
    bright_jitter: f64,
    /// Nonlinear felt hammer state for Strike exciter.
    hammer_active: bool,
    hammer_y: f64,
    hammer_v: f64,
    string_y: f64,
    hammer_m: f64,
    hammer_k: f64,
    hammer_p: f64,
    hammer_hyst: f64,
    hammer_fmax: f64,
    /// Not yet given its place in a strum.
    pending: bool,
    /// What its loops lose, gliding to where Decay, Damping or Release has it, so it doesn't click.
    loss: Option<Loss>,
    /// Whether it was touched last stretch (its lines laid out so).
    touched: bool,
    /// Activity envelope and smoothed bridge amplitude for tension pitch-glide.
    level: f64,
    tall: f64,
    /// Noise seed and transient filters (pick/finger scrape and woody body knock).
    noise: u32,
    scrape: Biquad,
    knock_lp: Biquad,
    /// Vibrato rate wander state.
    wander: f64,
    /// What the bridge took from this voice last stretch, for inter-voice sympathy.
    gave: [f64; super::dsp::SLICE],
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
            strands: (0..STRANDS).map(|_| Strand::new(len)).collect(),
            tilt: 0.0,
            soft1: 0.0,
            soft2: 0.0,
            t: 0.0,
            push_scale: 1.0,
            pos_jitter: 0.0,
            bright_jitter: 1.0,
            hammer_active: false,
            hammer_y: 0.0,
            hammer_v: f64::NAN,
            string_y: 0.0,
            hammer_m: 1.0,
            hammer_k: 0.0,
            hammer_p: 2.2,
            hammer_hyst: 0.0,
            hammer_fmax: 1.0,
            pending: false,
            loss: None,
            touched: false,
            level: 0.0,
            tall: 0.0,
            noise: 1,
            scrape: Biquad::default(),
            knock_lp: Biquad::default(),
            wander: 0.0,
            gave: [0.0; super::dsp::SLICE],
        }
    }

    /// Slurs to `note` without starting over: slides to its pitch over `glide` seconds; `again`
    /// plucks/strikes/bows afresh (Mono), otherwise hammers on softly or continues bowing (Legato).
    fn slur(&mut self, note: NoteOn, bend: f64, glide: f64, again: bool, bowed: bool) {
        (self.note, self.velocity, self.end, self.channel, self.bend) = (note.pitch, note.velocity as f64, note.end, note.channel, bend);
        self.target = note.pitch as f64;
        self.slide = if glide > 0.0 { (self.target - self.pitch).abs() / glide } else { f64::INFINITY };
        if self.slide == 0.0 || !self.slide.is_finite() {
            self.pitch = self.target;
        }
        if bowed {
            if again {
                self.t = 0.0;
                for strand in &mut self.strands {
                    strand.bow = strand.bow.min(BOW_CHANGE);
                }
            }
        } else {
            self.t = 0.0;
            self.tilt = 0.0;
            self.soft1 = 0.0;
            self.soft2 = 0.0;
            self.push_scale = if again { 1.0 } else { HAMMER };
            self.hammer_active = true;
            self.hammer_v = f64::NAN;
            self.hammer_y = 0.0;
            self.string_y = 0.0;
        }
    }
}

/// Passive bow-string friction reflection table (STK / Smith): maps slip velocity to reflection
/// coefficient in [0, 1], peaking at zero slip (stick) and falling smoothly during slip.
#[inline]
fn bow_table(slip: f64, slope: f64) -> f64 {
    ((slip * slope).abs() + 0.72).powi(-4).min(STICK)
}

/// How far along the string from the nut a touch is, as a share of its length.
fn touch_at(touch: usize) -> Option<f64> {
    match touch {
        1 => Some(0.5),
        2 => Some(1.0 / 3.0),
        3 => Some(0.25),
        _ => None,
    }
}

pub struct StringSynth {
    rate: f64,
    voices: Vec<Voice>,
    counter: u64,
    /// Each member channel's pitch bend, pressure and timbre.
    channels: [[f64; 3]; 16],
    /// The parameters each note's expressions move (room kept, so taking them allocates nothing).
    routes: Vec<Route>,
    /// The keys held, oldest first, in Mono or Legato.
    held: Vec<u8>,
    /// Zero-latency acoustic body resonator (16 modes + radiation shaping + woody FDN).
    body: BodyEngine,
    /// Close-mic presence softener when an acoustic body is active (avoids raw bare-string buzz).
    mic_lp: [Biquad; 2],
    /// A sampled body's convolution, and the microphones held back as long as it takes.
    convolver: Convolver,
    found: Found<Impulse>,
    mic_delay: Vec<[f64; 2]>,
    mic_at: usize,
    /// What the bridge took from every string last stretch, sample by sample, for sympathy.
    shared: [f64; super::dsp::SLICE],
    /// Holds back any static offset or sub-sonic bow-onset thump on each output channel.
    dc: [Biquad; 2],
    glides: Glides,
}

impl StringSynth {
    pub fn new(sample_rate: f32) -> Self {
        let rate = sample_rate as f64;
        let len = ((rate / LOWEST) as usize + 8).next_power_of_two();
        let mut mic_lp = [Biquad::default(); 2];
        let mut dc = [Biquad::default(); 2];
        for f in &mut mic_lp {
            f.lowpass(7200.0_f64.min(rate * 0.44), rate);
        }
        for f in &mut dc {
            f.highpass(24.0, rate);
        }
        Self {
            rate,
            voices: (0..VOICES + SPARE).map(|_| Voice::new(len)).collect(),
            counter: 0,
            channels: [[0.0; 3]; 16],
            routes: Vec::with_capacity(ROUTES),
            held: Vec::with_capacity(HELD),
            body: BodyEngine::new(rate),
            mic_lp,
            convolver: Convolver::new(),
            found: Found::default(),
            mic_delay: vec![[0.0; 2]; PARTITION],
            mic_at: 0,
            shared: [0.0; super::dsp::SLICE],
            dc,
            glides: Glides::new(),
        }
    }

    fn start(&mut self, slot: usize, note: NoteOn) {
        let v = &mut self.voices[slot];
        let mut seed = super::dsp::note_seed(&note).wrapping_add((self.counter as u32).wrapping_mul(0x45d9_f3b));
        for (idx, strand) in v.strands.iter_mut().enumerate() {
            strand.clear(seed, idx);
        }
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
        v.tilt = 0.0;
        v.soft1 = 0.0;
        v.soft2 = 0.0;
        v.t = 0.0;
        v.push_scale = 1.0;
        // Subtle natural variation per note so repeated notes don't sound identical.
        v.pos_jitter = white(&mut seed) * 0.008;
        v.bright_jitter = 1.0 + white(&mut seed) * 0.04;
        v.hammer_active = true;
        v.hammer_v = f64::NAN;
        v.hammer_y = 0.0;
        v.string_y = 0.0;
        v.pending = true;
        v.loss = None;
        v.touched = false;
        v.level = 1.0;
        v.tall = 0.0;
        v.noise = seed | 1;
        v.scrape = Biquad::default();
        v.knock_lp = Biquad::default();
        v.wander = 0.0;
        v.gave = [0.0; super::dsp::SLICE];
    }
}

impl Instrument for StringSynth {
    fn note_on(&mut self, note: NoteOn, params: &[f32]) {
        let voicing = param(params, s::VOICES, 0.0).round() as usize;
        let bowed = param(params, s::EXCITER, 0.0).round() as usize == s::BOW;
        if note.is_off() {
            self.held.retain(|&n| n != note.pitch);
            if matches!(voicing, s::MONO | s::LEGATO) {
                let back = self.held.last().copied();
                let glide = param(params, s::GLIDE, 40.0) / 1000.0;
                let channels = self.channels;
                if let Some(v) = self.voices.iter_mut().find(|v| v.active && !v.released && !v.stolen && v.note == note.pitch) {
                    match back {
                        Some(n) => v.slur(NoteOn::held(n, v.velocity as f32).on_channel(v.channel), if v.channel > 0 { channels[v.channel as usize & 15][0] } else { 0.0 }, glide, false, bowed),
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
        if matches!(voicing, s::MONO | s::LEGATO) {
            if note.end.is_infinite() {
                self.held.retain(|&n| n != note.pitch);
                if self.held.len() == HELD {
                    self.held.remove(0);
                }
                self.held.push(note.pitch);
            }
            let glide = param(params, s::GLIDE, 40.0) / 1000.0;
            let bend = if note.channel > 0 { self.channels[note.channel as usize & 15][0] } else { 0.0 };
            if let Some(v) = self.voices.iter_mut().find(|v| v.active && !v.released && !v.stolen) {
                v.slur(note, bend, glide, voicing == s::MONO, bowed);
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
        (!self.voices.iter().any(|v| v.active)).then(|| super::rest::After::fed(3.0))
    }

    fn render(&mut self, ctx: &Context, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let rate = self.rate;
        let dt = 1.0 / rate;
        let knobs = self.glides.begin(params, ctx.len);
        let exciter = param(params, s::EXCITER, 0.0).round() as usize;
        let body = param(params, s::BODY, 1.0).round() as usize;
        let width = (param(params, s::MIC_WIDTH, 50.0) / 100.0).clamp(0.0, 1.0);
        let mic = (param(params, s::MIC_POSITION, 30.0) / 100.0).clamp(0.02, 0.5);
        let mics = [mic * (1.0 - MIC_SPREAD * width), (mic * (1.0 + MIC_SPREAD * width)).min(0.95)];
        let strands = (param(params, s::STRINGS, 1.0).round() as usize).clamp(1, STRANDS);
        let touch = touch_at(param(params, s::TOUCH, 0.0).round() as usize);
        let strum = param(params, s::STRUM, 0.0) / 1000.0;
        let sympathy = (param(params, s::SYMPATHY, 0.0) / 100.0).clamp(0.0, 1.0) * SYMPATHY;
        let routes = Routes::new(&self.routes);
        let bps = if ctx.playing { ctx.beats_per_sample } else { 0.0 };

        // A chord's notes take their places in the strum, low to high.
        let mut pending = [(0u8, 0usize); VOICES + SPARE];
        let mut waiting = 0;
        for (i, v) in self.voices.iter().enumerate().filter(|(_, v)| v.active && v.pending) {
            pending[waiting] = (v.note, i);
            waiting += 1;
        }
        pending[..waiting].sort_unstable();
        for (rank, (_, i)) in pending[..waiting].iter().enumerate() {
            let v = &mut self.voices[*i];
            v.pending = false;
            v.t = -(rank as f64) * strum;
        }

        // Bridge signal, mechanical knock into the body, stereo microphones, and bridge sympathy.
        let mut mix = [0f64; super::dsp::SLICE];
        let mut knock = [0f64; super::dsp::SLICE];
        let mut heard = [[0f64; super::dsp::SLICE]; 2];
        let mut shared = [0f64; super::dsp::SLICE];
        let global = self.channels[0];
        let others = self.voices.iter().filter(|v| v.active).count().saturating_sub(1).max(1) as f64;

        let drift_c = 1.0 - (-TAU * 0.75 * dt).exp();
        let glide_c = 1.0 - (-dt / 0.005).exp();
        let wander_c = 1.0 - (-TAU * dt).exp();
        let tall_c = 1.0 - (-dt / 0.01).exp();

        for v in self.voices.iter_mut().filter(|v| v.active) {
            let channel = self.channels[v.channel as usize & 15];
            let pressure = (channel[1] + global[1]).clamp(0.0, 1.0);
            let each = 1.0 / (strands as f64).sqrt();
            let mut i = 0;
            while i < ctx.len {
                let n = (ctx.len - i).min(16);
                if v.pitch != v.target {
                    let step = v.slide * n as f64 * dt;
                    v.pitch = if (v.target - v.pitch).abs() <= step { v.target } else { v.pitch + step * (v.target - v.pitch).signum() };
                }
                let shift = routes.note(pressure, (channel[2] + global[2]) * 2.0, v.bend + global[0]);
                let p = |index: usize, fallback: f64| shift.value(index, param(params, index, fallback));
                let raw_position = (shift.value(s::POSITION, knobs.at(s::POSITION, i + n - 1, 13.0)) / 100.0).clamp(0.02, 0.5);
                // Taper subtle per-note position jitter to zero at the exact middle (0.5).
                let jitter_scale = ((0.5 - raw_position) * 2.0).clamp(0.0, 1.0);
                let position = (raw_position + v.pos_jitter * jitter_scale).clamp(0.02, 0.5);
                let hardness = p(s::HARDNESS, 60.0).clamp(0.0, 100.0) / 100.0;
                let bow_pressure = (p(s::PRESSURE, 50.0) / 100.0).clamp(0.0, 1.0);
                let slope = 4.4 - 2.27 * bow_pressure;
                let attack = p(s::BOW_ATTACK, 120.0).max(5.0) / 1000.0;
                let decay = p(s::DECAY, 4.0).max(0.01);
                let damping = (p(s::DAMPING, 40.0) / 100.0).clamp(0.0, 1.0);
                let release = p(s::RELEASE, 200.0).max(1.0) / 1000.0;
                let tune = p(s::TUNE, 0.0);
                let sensitivity = p(s::VELOCITY, 70.0) / 100.0;
                let stiffness = (p(s::STIFFNESS, 0.0) / 100.0).clamp(0.0, 1.0);
                let detune = (p(s::DETUNE, 20.0) / 100.0).clamp(0.0, 1.0);
                let vibrato = (p(s::VIBRATO, 0.0) / 100.0).clamp(0.0, 1.0);
                let vibrato_rate = p(s::VIBRATO_RATE, 5.5);
                let tension = (p(s::TENSION, 0.0) / 100.0).clamp(0.0, 1.0);
                let noise = (p(s::NOISE, 15.0) / 100.0).clamp(0.0, 1.0);
                let finger = (p(s::FINGER, 0.0) / 100.0).clamp(0.0, 1.0);
                let gain = (1.0 - sensitivity + sensitivity * v.velocity) * v.push_scale;
                let softer = 1.0 + 1.5 * sensitivity * (1.0 - v.velocity);
                if ctx.beat + i as f64 * bps >= v.end {
                    v.released = true;
                }

                // Pick/finger scrape frequency follows hardness (warm thumb -> crisp pick).
                let scrape_hz = (900.0 + 3400.0 * hardness).min(rate * 0.42);
                v.scrape.bandpass(scrape_hz, 0.9, rate);
                v.knock_lp.lowpass((320.0 + 420.0 * hardness).min(rate * 0.42), rate);
                if exciter == s::BOW {
                    let mid_hz = 1350.0_f64.min(rate * 0.4);
                    let hi_hz = 5200.0_f64.min(rate * 0.42);
                    for strand in v.strands.iter_mut().take(strands) {
                        strand.bow_rosin_mid.bandpass(mid_hz, 1.1, rate);
                        strand.bow_rosin_hi.bandpass(hi_hz, 0.9, rate);
                    }
                }

                let sharp = tension * TENSION_CENTS * (v.tall / TENSION_AT).powi(2).min(4.0);
                let vib_depth = (v.t.max(0.0) / VIBRATO_IN).min(1.0) * vibrato * VIBRATO_CENTS;
                let base_freq = midi_hz(v.pitch + tune + v.bend + global[0] + sharp / 100.0).clamp(LOWEST, rate * 0.2);

                let finger_cut = if finger > 0.0 { Some((TOP * (FINGER_CUT / TOP).powf(finger)).min(rate * 0.45)) } else { None };

                // Pluck contact and brightness rounding.
                let contact = (LET_GO / base_freq).max(0.00012);
                let rounded = base_freq * 2f64.powf(ROUNDED.0 + (ROUNDED.1 - ROUNDED.0) * hardness) * v.bright_jitter / softer;
                let soft_cut = 1.0 - (-TAU * rounded.min(rate * 0.44) / rate).exp();

                // When a plucked or struck note is let go, felt dampers / muting fingers absorb
                // upper harmonics faster than the fundamental.
                let decay = decay * (MIDDLE / base_freq).powf(REGISTER);
                let ring = if v.released { decay.min(release) } else { decay };
                let eff_damping = if v.released && exciter != s::BOW { (damping + 0.35).min(1.0) } else { damping };

                let touched = touch.is_some();
                if touched != v.touched {
                    v.touched = touched;
                    for strand in &mut v.strands {
                        strand.delays = [f64::NAN; 4];
                        strand.h_delay = f64::NAN;
                        for tap in &mut strand.taps {
                            tap.clear();
                        }
                        strand.h_tap.clear();
                    }
                }

                // A plucked or struck string also moves along the bridge.
                let dual_polar = exciter != s::BOW && !touched;
                let sideways = if !dual_polar { 0.0 } else if exciter == s::STRIKE { SIDEWAYS.1 } else { SIDEWAYS.0 };
                // It has fallen 60 dB at the end of its ring, all but the horizontal part long gone.
                let rings = if dual_polar && !v.released { [ring * PROMPT, ring * 3.0 / (3.0 + sideways.log10())] } else { [ring; 2] };

                // Compute per-strand tuned delays.
                let mut lengths = [[0.0; 4]; STRANDS];
                let mut froms = [[0.0; 4]; STRANDS];
                let mut h_lengths = [0.0; STRANDS];
                let mut h_froms = [0.0; STRANDS];
                // The same losses and stretch for all a note's strings, a few cents apart.
                let (target, loss_delay) = Loss::new(base_freq, rings, eff_damping, rate);
                let mut loss = v.loss.unwrap_or(target);
                let period = rate / base_freq;
                let stiff_a = if stiffness > 0.0 { stiff_coefficient(inharmonicity(base_freq, stiffness), period, period - loss_delay - 2.5 * SHORTEST) } else { 0.0 };

                for (k, strand) in v.strands.iter_mut().take(strands).enumerate() {
                    let detune_cents = DETUNE_CENTS * detune * match k { 1 => 1.0, 2 => -1.0, _ => 0.0 };
                    let vib_cents = vib_depth * (TAU * strand.vib_phase).sin();
                    let apart = if dual_polar { strand.h_cents } else { 0.0 };
                    let f = (base_freq * 2f64.powf((detune_cents + vib_cents - apart / 2.0) / 1200.0)).clamp(LOWEST, rate * 0.22);
                    let w = TAU * f / rate;
                    let stiff_turned = if stiffness > 0.0 { STIFF_STAGES as f64 * Allpass::delay(stiff_a, w) } else { 0.0 };
                    let finger_turned = match finger_cut {
                        Some(c) => {
                            strand.finger.lowpass_q(c, std::f64::consts::FRAC_1_SQRT_2, rate);
                            strand.finger.at(f, rate).1
                        }
                        None => 0.0,
                    };
                    let period = rate / f - loss_delay - stiff_turned - finger_turned;
                    let to_bridge = (period * position).max(SHORTEST);
                    let to_nut = (period - to_bridge).max(SHORTEST);
                    let (da, db2) = match touch {
                        Some(at) => (((1.0 - position - at) * period / 2.0).max(SHORTEST), (at * period).max(SHORTEST)),
                        None => (0.0, 0.0),
                    };
                    let [bridge_tap, nut_tap, beyond_tap, back_tap] = &strand.taps;
                    let now = match touch {
                        Some(_) => [to_bridge - bridge_tap.error(to_bridge, w), to_nut, da - 0.5 * (nut_tap.error(da, w) + back_tap.error(da, w)), db2 - beyond_tap.error(db2, w)],
                        None => [to_bridge - bridge_tap.error(to_bridge, w), to_nut - nut_tap.error(to_nut, w), da, db2],
                    };
                    if strand.delays[0].is_nan() {
                        strand.delays = now;
                    }
                    froms[k] = strand.delays;
                    strand.delays = now;
                    lengths[k] = now;

                    // Horizontal polarization loop: slightly mistuned for natural internal shimmer,
                    // the two either side of the note.
                    let fh = (f * 2f64.powf(strand.h_cents / 1200.0)).clamp(LOWEST, rate * 0.22);
                    let wh = TAU * fh / rate;
                    let h_per = (rate / fh - loss_delay - stiff_turned - finger_turned).max(SHORTEST);
                    let h_now = (h_per - strand.h_tap.error(h_per, wh)).max(SHORTEST);
                    if strand.h_delay.is_nan() {
                        strand.h_delay = h_now;
                    }
                    h_froms[k] = strand.h_delay;
                    strand.h_delay = h_now;
                    h_lengths[k] = h_now;
                }

                // Initialize nonlinear felt hammer parameters on the first active stretch of a Strike.
                // Mass scales with pitch (not hardness), while hardness controls felt stiffness and
                // contact time — so hard hammers keep full fundamental punch alongside crisp highs.
                if exciter == s::STRIKE && v.hammer_active && v.hammer_v.is_nan() {
                    let pitch_scale = (MIDDLE / base_freq).powf(0.45);
                    let tau_base = 0.0036_f64 * (0.00028_f64 / 0.0036).powf(hardness);
                    let tau_c = (tau_base * pitch_scale).min(0.5 / base_freq + 0.0001).max(0.00020);
                    let p_exp = 2.5 - 0.75 * hardness;
                    let c_p = PI - 0.14 * (p_exp - 1.0);
                    // Constant hammer mass at a given pitch (slightly lighter only at very high hardness).
                    let m_h = 0.00052 * pitch_scale * (1.15 - 0.25 * hardness);
                    // Harder up the keys, whose notes die away sooner.
                    let v_ref = STRIKE * (MIDDLE / base_freq).powf(if base_freq < MIDDLE { 0.14 } else { -0.05 });
                    let delta0 = (v_ref * tau_c / c_p).max(1e-7);
                    let k_felt = (p_exp + 1.0) * m_h * v_ref * v_ref / (2.0 * delta0.powf(p_exp + 1.0));
                    v.hammer_m = m_h;
                    v.hammer_k = k_felt;
                    v.hammer_p = p_exp;
                    v.hammer_hyst = 0.25 * tau_c;
                    v.hammer_v = v_ref * gain.max(0.03);
                    v.hammer_fmax = 3.2 * m_h * v.hammer_v / tau_c;
                    v.hammer_y = 0.0;
                    v.string_y = 0.0;
                }

                // Torsional / finite-bow-width rounding filter softens synthetic sawtooth buzz, less
                // under a bow drawn faster.
                let bow_lpf_hz = ((base_freq * (3.4 + 3.9 * bow_pressure)).clamp(860.0, 5200.0) * 2f64.powf(2.4 * (gain - 0.85))).min(rate * 0.42);
                let bow_lpf_c = 1.0 - (-TAU * bow_lpf_hz / rate).exp();
                let speed = BOW_SPEED * gain * (0.5 + pressure);
                let grip_c = 1.0 - (-dt / GRIP).exp();
                let slopes: [f64; STRANDS] = std::array::from_fn(|k| slope * (BOW_STEADY / (speed * v.strands[k].bow).max(0.01)).sqrt());
                let tilt_c = 1.0 - (-TAU * (base_freq * 1.35).min(rate * 0.44) / rate).exp();

                for (k, sample) in mix[i..i + n].iter_mut().enumerate() {
                    let along = (k + 1) as f64 / n as f64;
                    v.wander += (white(&mut v.noise) - v.wander) * wander_c;
                    let vib_mult = 1.0 + VIBRATO_WANDER * 3.0 * v.wander.clamp(-1.0, 1.0);
                    loss.glide(&target, glide_c);
                    let scrape_raw = white(&mut v.noise);
                    let scrape = v.scrape.run(scrape_raw, 0);
                    let playing = v.t >= 0.0;

                    // Read every strand's waveguides before injecting this sample.
                    let mut reads = [(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0); STRANDS];
                    for (sk, strand) in v.strands.iter_mut().take(strands).enumerate() {
                        // Slightly offset vibrato rate across strands in multi-strand ensembles.
                        let strand_vib_rate = vibrato_rate * (1.0 + 0.045 * match sk { 1 => 1.0, 2 => -1.0, _ => 0.0 });
                        strand.vib_phase = (strand.vib_phase + strand_vib_rate * vib_mult * dt).fract();
                        let d0 = froms[sk][0] + (lengths[sk][0] - froms[sk][0]) * along;
                        let d1 = froms[sk][1] + (lengths[sk][1] - froms[sk][1]) * along;
                        let d2 = froms[sk][2] + (lengths[sk][2] - froms[sk][2]) * along;
                        let d3 = froms[sk][3] + (lengths[sk][3] - froms[sk][3]) * along;
                        let [to_bridge, to_nut, da, db2] = [d0, d1, d2, d3];
                        let (out_bridge, out_nut) = (to_bridge / 2.0, to_nut / 2.0);
                        let [left, right] = mics.map(|at| {
                            let at = at * (out_bridge + out_nut);
                            if at <= out_bridge {
                                let at = at.min(out_bridge - SHORTEST).max(0.0);
                                strand.bridge.read(out_bridge - at) - loss.keep[0] * strand.bridge.read(out_bridge + at)
                            } else if !touched {
                                let from = (at - out_bridge).clamp(SHORTEST, (to_nut - SHORTEST).max(SHORTEST));
                                strand.neck.read(from) - strand.neck.read(to_nut - from)
                            } else {
                                let from = at - out_bridge;
                                if from < da {
                                    let from = from.clamp(SHORTEST, (da - SHORTEST).max(SHORTEST));
                                    strand.neck.read(from) + strand.back.read((da - from).max(SHORTEST))
                                } else {
                                    let from = (from - da).clamp(SHORTEST, (db2 - SHORTEST).max(SHORTEST));
                                    strand.beyond.read(from) - strand.beyond.read((db2 - from).max(SHORTEST))
                                }
                            }
                        });
                        let arriving = strand.taps[0].read(&strand.bridge, to_bridge);
                        let at_bridge_v = strand.bridge.read(out_bridge.max(SHORTEST));
                        let lost_v = loss.run(&mut strand.loss, arriving);
                        let stiff_v = if stiffness > 0.0 { strand.stiff.iter_mut().fold(lost_v, |x, ap| ap.run(stiff_a, x)) } else { lost_v };
                        let from_bridge = -stiff_v * loss.keep[0];

                        // The horizontal loop, on its own but for sounding through the same bridge.
                        let level = if dual_polar {
                            let hd = h_froms[sk] + (h_lengths[sk] - h_froms[sk]) * along;
                            let level = strand.h_tap.read(&strand.h_line, hd);
                            let lost = loss.run(&mut strand.h_loss, level);
                            let stiff = if stiffness > 0.0 { strand.h_stiff.iter_mut().fold(lost, |x, ap| ap.run(stiff_a, x)) } else { lost };
                            let sent = stiff * loss.keep[1];
                            strand.h_line.write(if finger_cut.is_some() { strand.finger.run(sent, 1) } else { sent });
                            level
                        } else {
                            0.0
                        };

                        let from_nut = if touched {
                            let toward_nut = strand.taps[1].read(&strand.neck, da);
                            let from_beyond = -strand.taps[2].read(&strand.beyond, db2);
                            let from_beyond = match finger_cut {
                                Some(_) => strand.finger.run(from_beyond, 0),
                                None => from_beyond,
                            };
                            let taken = TOUCH * (toward_nut + from_beyond);
                            strand.beyond.write(toward_nut - taken);
                            strand.back.write(from_beyond - taken);
                            strand.taps[3].read(&strand.back, da)
                        } else {
                            let back = -strand.taps[1].read(&strand.neck, to_nut);
                            match finger_cut {
                                Some(_) => strand.finger.run(back, 0),
                                None => back,
                            }
                        };
                        reads[sk] = (arriving, from_bridge, from_nut, at_bridge_v + level, left + level, right + level, level);
                    }

                    // Passive Weinreich bridge coupling across multiple strands of the same note.
                    let mean_ref = if strands > 1 && exciter != s::BOW {
                        reads[..strands].iter().map(|r| r.1).sum::<f64>() / strands as f64
                    } else {
                        0.0
                    };

                    // Inter-voice bridge sympathy.
                    let symp = sympathy * (self.shared[i + k] - v.gave[i + k]) / others * each / 2.0;

                    // Compute excitation push (shared for Pluck/Strike, per-strand for Bow) and
                    // direct woody body knock transient.
                    let mut body_thump = 0.0;
                    let shared_push = match exciter {
                        s::BOW => 0.0,
                        s::STRIKE => {
                            if playing && v.hammer_active {
                                let v_in = reads[0].1 + reads[0].2;
                                let h_dt = dt / HAMMER_SUBSTEPS as f64;
                                let mut force_sum = 0.0;
                                for _ in 0..HAMMER_SUBSTEPS {
                                    let delta = v.hammer_y - v.string_y;
                                    let force = if delta > 0.0 {
                                        let d_vel = v.hammer_v - v_in;
                                        let hyst = (1.0 + v.hammer_hyst * d_vel).clamp(0.2, 2.2);
                                        (v.hammer_k * delta.powf(v.hammer_p) * hyst).min(v.hammer_fmax)
                                    } else {
                                        0.0
                                    };
                                    v.hammer_v -= (force / v.hammer_m) * h_dt;
                                    v.hammer_y += v.hammer_v * h_dt;
                                    v.string_y += (v_in + 0.5 * force) * h_dt;
                                    force_sum += force;
                                }
                                let avg_force = force_sum / HAMMER_SUBSTEPS as f64;
                                if (v.hammer_y < v.string_y && v.hammer_v < 0.0) || v.t > 0.045 {
                                    v.hammer_active = false;
                                }
                                // Subtle woody hammer/felt mechanical thump into the body.
                                if v.t < 0.010 {
                                    let env = (v.t / 0.0012).min(1.0) * (-v.t / 0.0032).exp();
                                    body_thump = v.knock_lp.run(scrape_raw, 0) * env * noise * gain * 0.09;
                                }
                                0.5 * avg_force
                            } else {
                                0.0
                            }
                        }
                        _ => {
                            // Pluck: smooth raised-cosine release shaped by spectral tilt + 2-pole
                            // pick/finger softness, plus hardness-tracked pick scrape & body knock.
                            let raw_pulse = if playing && v.t < contact {
                                (1.0 - (TAU * v.t / contact).cos()) / contact * gain * PLUCK * (MIDDLE / base_freq).powf(0.68)
                            } else {
                                0.0
                            };
                            v.tilt += (raw_pulse - v.tilt) * tilt_c;
                            v.soft1 += (v.tilt - v.soft1) * soft_cut;
                            v.soft2 += (v.soft1 - v.soft2) * soft_cut;
                            let scraped = if playing && v.t < SCRAPE_T * 2.5 {
                                // Smooth rise & decay (no click at t=0).
                                let u = v.t / SCRAPE_T;
                                let env = (u * 4.0).min(1.0) * (-u).exp();
                                let s_amp = noise * SCRAPE * gain * (0.25 + 0.85 * hardness) * PLUCK * (MIDDLE / base_freq).powf(0.68) / CONTACT * 0.11;
                                body_thump = v.knock_lp.run(scrape_raw, 0) * env * noise * gain * 0.075;
                                scrape * env * s_amp
                            } else {
                                0.0
                            };
                            v.soft2 + scraped
                        }
                    };

                    let mut at_bridge_sum = 0.0;
                    let mut arriving_sum = 0.0;
                    let mut gave = 0.0;
                    let mut left_sum = 0.0;
                    let mut right_sum = 0.0;

                    for (sk, strand) in v.strands.iter_mut().take(strands).enumerate() {
                        let (arriving, from_bridge, from_nut, at_bridge, left, right, level) = reads[sk];
                        // Weinreich bridge coupling: in-phase energy transfers slightly faster.
                        let from_bridge = if strands > 1 && exciter != s::BOW {
                            from_bridge - BRIDGE_COUPLE * mean_ref
                        } else {
                            from_bridge
                        };
                        let strand_push = if exciter == s::BOW {
                            if playing {
                                // Staggered smooth bow attack across strands in multi-strand ensembles.
                                let stagger = sk as f64 * (attack * 0.14).min(0.035);
                                let bt = v.t - stagger;
                                if bt >= 0.0 {
                                    if v.released {
                                        strand.bow = (strand.bow - dt / release).max(0.0);
                                        strand.grip = strand.grip.min(strand.bow);
                                    } else {
                                        let target_env = 1.0 - (-bt * 9.5 / attack).exp();
                                        strand.bow += (target_env - strand.bow) * (1.0 - (-dt / (attack * 0.064).max(0.004)).exp());
                                        strand.grip += (1.0 - strand.grip) * grip_c;
                                    }
                                    // Gentle organic bow-arm velocity drift.
                                    let r = white(&mut strand.bow_noise);
                                    strand.bow_drift += (r - strand.bow_drift) * drift_c;
                                    let drift = 1.0 + 0.035 * strand.bow_drift.clamp(-1.0, 1.0);
                                    // Slight initial rosin bite over the first ~35 ms helps speak cleanly.
                                    let bite = 1.0 + 0.25 * (-bt / 0.035).exp();
                                    let rosin_mid = strand.bow_rosin_mid.run(r, 0);
                                    let rosin_hi = strand.bow_rosin_hi.run(white(&mut strand.bow_noise), 0);
                                    let rosin = 0.7 * rosin_mid + 0.35 * rosin_hi;
                                    let hair = 1.0 + noise * HAIR * (0.45 + bow_pressure) * (0.85 + 2.2 * (1.0 - strand.bow)) * rosin;
                                    let strand_speed = speed * drift * (1.0 + 0.03 * match sk { 1 => 1.0, 2 => -1.0, _ => 0.0 });
                                    let slip = strand_speed * hair * strand.bow - (from_bridge + from_nut);
                                    let raw_push = slip * bow_table(slip, slopes[sk] / bite) * strand.grip;
                                    // Torsional / finite-bow-width rounding softens synthetic sawtooth buzz.
                                    strand.bow_lpf += (raw_push - strand.bow_lpf) * bow_lpf_c;
                                    strand.bow_lpf
                                } else {
                                    0.0
                                }
                            } else {
                                0.0
                            }
                        } else {
                            shared_push
                        };

                        let push = strand_push + symp;
                        strand.neck.write(from_bridge + push);
                        strand.bridge.write(from_nut + push);
                        if dual_polar && strand_push.abs() > 1e-9 {
                            // Pushed where the string is played, a wave going each way: the one to the
                            // bridge gets there first, the other from the nut, turned over.
                            let there = (h_lengths[sk] * position / 2.0).max(2.0);
                            let push = strand_push * sideways;
                            strand.h_line.add((h_lengths[sk] - there).round() as usize, push);
                            strand.h_line.add(there.round() as usize, -push);
                        }
                        at_bridge_sum += at_bridge;
                        arriving_sum += arriving.abs() + level.abs();
                        gave += arriving * (1.0 - loss.keep[0]);
                        // In multi-strand bowed ensembles, gently pan outer strands across stereo.
                        if exciter == s::BOW && strands > 1 {
                            let pan = 0.35 * width * match sk { 1 => -1.0, 2 => 1.0, _ => 0.0 };
                            left_sum += left * (1.0 - pan);
                            right_sum += right * (1.0 + pan);
                        } else {
                            left_sum += left;
                            right_sum += right;
                        }
                    }

                    let fade = if v.stolen {
                        v.fade = (v.fade - dt / STEAL_FADE).max(0.0);
                        v.fade
                    } else {
                        1.0
                    };
                    *sample += at_bridge_sum * each * fade;
                    knock[i + k] += body_thump * fade;
                    heard[0][i + k] += left_sum * each * fade;
                    heard[1][i + k] += right_sum * each * fade;
                    let gave = gave * each * fade;
                    shared[i + k] += gave;
                    v.gave[i + k] = gave;
                    let arriving = arriving_sum * each;
                    v.level = arriving.max(v.level * (1.0 - dt / 0.05));
                    v.tall += (arriving - v.tall) * tall_c;
                    v.t += dt;
                }
                v.loss = Some(loss);
                i += n;
            }
            let bow_done = exciter != s::BOW || v.strands.iter().take(strands).all(|st| st.bow <= 0.0);
            let rung_out = v.level < SILENT && (v.released || v.t > 0.1) && bow_done;
            if rung_out || (v.stolen && v.fade <= 0.0) {
                v.active = false;
            }
        }
        self.shared = shared;

        // Body engine (zero-latency acoustic body / pickup) or sampled impulse response.
        let built_in_body = body > 0 && body != s::SAMPLE_BODY;
        if built_in_body {
            self.body.select(body);
        }
        let impulse = if body == s::SAMPLE_BODY { samples.first().and_then(|b| b.as_ref()).and_then(|b| self.found.find(b, rate as u32)) } else { None };
        if let Some(impulse) = &impulse {
            self.convolver.prepare(impulse);
        }
        for (j, x) in mix.iter().take(ctx.len).enumerate() {
            let amount = if body == 0 { 0.0 } else { (knobs.at(s::BODY_AMOUNT, j, 75.0) / 100.0).clamp(0.0, 1.0) };
            let blend = (knobs.at(s::MIC_MIX, j, 30.0) / 100.0).clamp(0.0, 1.0);
            let volume = db_to_gain(knobs.at(s::VOLUME, j, 0.0));
            let bridge_with_knock = *x + knock[j];
            let (dry, through, mics_heard) = match &impulse {
                Some(impulse) => {
                    let wet = self.convolver.next(impulse, [bridge_with_knock as f32, bridge_with_knock as f32], impulse.partitions());
                    let dry = self.convolver.delay_dry([*x as f32, *x as f32]);
                    let late = self.mic_delay[self.mic_at];
                    self.mic_delay[self.mic_at] = [heard[0][j], heard[1][j]];
                    self.mic_at = (self.mic_at + 1) % PARTITION;
                    ([dry[0] as f64, dry[1] as f64], [wet[0] as f64 * BODY_SAMPLE, wet[1] as f64 * BODY_SAMPLE], late)
                }
                None if built_in_body => {
                    let res = self.body.run(bridge_with_knock, width);
                    // Close mics over an acoustic body capture warm string presence rather than
                    // raw unfiltered waveguide buzz, plus radiated body ambience.
                    let m0 = self.mic_lp[0].run(heard[0][j], 0) * 0.65 + res[0] * 0.45;
                    let m1 = self.mic_lp[1].run(heard[1][j], 0) * 0.65 + res[1] * 0.45;
                    ([*x; 2], res, [m0, m1])
                }
                None => ([*x; 2], [0.0; 2], [heard[0][j], heard[1][j]]),
            };
            let mut sides = [0.0; 2];
            for (side, y) in sides.iter_mut().enumerate() {
                let through_body = dry[side] * (1.0 - amount) + through[side] * amount;
                let mixed = through_body * (1.0 - blend) + mics_heard[side] * MIC_LEVEL * blend;
                *y = self.dc[side].run(mixed, 0) * volume;
            }
            out.l[j] += sides[0] as f32;
            out.r[j] += sides[1] as f32;
        }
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
        let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: slice, tempo: 120.0, playing: true, frame: frame * slice as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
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

    fn play(params: &[f32], note: u8, rate: f32, seconds: f32, release: f32) -> Vec<f32> {
        let mut synth = StringSynth::new(rate);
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

    fn sides(params: &[f32], note: u8, seconds: f32) -> (Vec<f32>, Vec<f32>) {
        let mut synth = StringSynth::new(48000.0);
        synth.note_on(NoteOn::held(note, 1.0), params);
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for frame in 0..(seconds * 48000.0 / 64.0) as u64 {
            let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            l.extend_from_slice(&block.l[..64]);
            r.extend_from_slice(&block.r[..64]);
        }
        (l, r)
    }

    fn play_notes(params: &[f32], notes: &[(f32, f32, u8, f32)], rate: f32, seconds: f32, samples: &[Option<Arc<AudioBuffer>>]) -> Vec<f32> {
        let mut synth = StringSynth::new(rate);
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
            synth.render(&ctx, params, samples, &mut block);
            out.extend_from_slice(&block.l);
        }
        out
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    fn level_db(x: &[f32]) -> f32 {
        20.0 * rms(x).max(1e-9).log10()
    }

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

    fn frequency(x: &[f32], near: f64, rate: f64) -> f64 {
        peak(x, near, 0.1, rate)
    }

    /// The loudest frequency no more than `within` of itself from `near`.
    fn peak(x: &[f32], near: f64, within: f64, rate: f64) -> f64 {
        let n = x.len().next_power_of_two() / 2;
        let mut s: Vec<Complex<f64>> = x[..n].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let bin = rate / n as f64;
        let around = ((near * (1.0 - within) / bin) as usize)..((near * (1.0 + within) / bin) as usize);
        let k = around.max_by(|a, b| s[*a].norm().total_cmp(&s[*b].norm())).unwrap();
        let (l, c, r) = (s[k - 1].norm().ln(), s[k].norm().ln(), s[k + 1].norm().ln());
        (k as f64 + 0.5 * (l - r) / (l - 2.0 * c + r)) * bin
    }

    fn stretch(x: &[f32], f0: f64, h: usize, rate: f64) -> f64 {
        let got = peak(x, h as f64 * f0, 0.45 / h as f64, rate);
        1200.0 * (got / (h as f64 * f0)).log2()
    }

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
    fn a_plucked_string_is_in_tune_at_any_rate_and_pitch() {
        let params = values(&[(s::BODY, 0.0)]);
        for rate in [44100.0f32, 48000.0, 96000.0] {
            for note in [33u8, 57, 81, 93] {
                let x = play(&params, note, rate, 1.5, 9.0);
                let want = midi_hz(note as f64);
                let got = frequency(&x[(0.2 * rate) as usize..], want, rate as f64);
                let cents = 1200.0 * (got / want).log2();
                assert!(cents.abs() < 2.0, "{note} at {rate}: {cents:.2} cents off");
            }
        }
    }

    #[test]
    fn it_rings_down_over_its_decay_and_damping_dulls_the_highs() {
        let rate = 48000.0;
        let params = values(&[(s::BODY, 0.0), (s::DECAY, 2.0), (s::DAMPING, 0.0)]);
        let x = play(&params, 60, rate, 2.8, 9.0);
        let at = |t: f32| harmonics(&x[(t * rate) as usize..(t * rate) as usize + 8192], midi_hz(60.0), rate as f64, 1)[0];
        let fall = at(0.0) - at(2.0);
        assert!((fall - 60.0).abs() < 6.0, "the fundamental falls {fall:.1} dB over 2 s of a 2 s decay");
        let bright = |damping: f32| {
            let x = play(&values(&[(s::BODY, 0.0), (s::DAMPING, damping)]), 57, rate, 1.2, 9.0);
            let h = harmonics(&x[(0.5 * rate) as usize..], 220.0, rate as f64, 8);
            h[7] - h[0]
        };
        assert!(bright(0.0) > bright(80.0) + 15.0, "damping takes the eighth harmonic down: {:.1} against {:.1} dB", bright(0.0), bright(80.0));
    }

    #[test]
    fn a_note_falls_in_two_stages_and_sooner_up_the_keys() {
        let rate = 48000.0;
        for exciter in [s::PLUCK, s::STRIKE] {
            let falls = |note: u8, from: f32, to: f32| {
                let x = play(&values(&[(s::EXCITER, exciter as f32), (s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::DECAY, 4.0)]), note, rate, to + 0.2, 9.0);
                let at = |t: f32| harmonics(&x[(t * rate) as usize..(t * rate) as usize + 8192], midi_hz(note as f64), rate as f64, 1)[0];
                (at(from) - at(to)) / (to - from) as f64
            };
            // It fell 16.5 dB a second at first and 11 later, and 17 at every key.
            let (early, late) = (falls(60, 0.05, 0.55), falls(60, 2.5, 3.0));
            assert!(early > 1.7 * late, "{}: {early:.1} dB a second at first, then {late:.1}", s::EXCITERS[exciter]);
            let (low, high) = (falls(48, 0.05, 1.05), falls(84, 0.05, 1.05));
            assert!(high > 2.0 * low, "{}: C3 falls {low:.1} dB a second, C6 {high:.1}", s::EXCITERS[exciter]);
        }
    }

    #[test]
    fn the_highs_ring_as_their_damping_has_them() {
        // Damped a third, the tenth harmonic of C4 fell 60 dB in 0.3 s, as soon as damped fully.
        let rate = 48000.0;
        let ring = |damping: f32| {
            let x = play(&values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::NOISE, 0.0), (s::HARDNESS, 90.0), (s::DECAY, 5.5), (s::DAMPING, damping)]), 60, rate, 0.6, 9.0);
            let at = |t: f32| harmonics(&x[(t * rate) as usize..(t * rate) as usize + 8192], midi_hz(60.0), rate as f64, 10)[9];
            60.0 * 0.2 / (at(0.05) - at(0.25)).max(0.1)
        };
        let (none, some, full) = (ring(0.0), ring(32.0), ring(100.0));
        assert!((0.45..1.2).contains(&some), "damped a third: {some:.2} s");
        assert!(none > 2.0 * some && full < 0.4 * some, "undamped {none:.2} s, a third {some:.2} s, fully {full:.2} s");
    }

    #[test]
    fn the_mics_and_body_spread_stereo_and_collapse_to_mono_at_zero_width() {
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
            assert_eq!(l, r, "{}: zero width is exact mono", s::EXCITERS[exciter]);
            let c = correlation(sides(&with(&[(s::MIC_WIDTH, 100.0), (s::MIC_MIX, 70.0)]), 52, 0.5));
            assert!(c < 0.96, "{}: wide mics/body spread stereo: {c:.3}", s::EXCITERS[exciter]);
        }
    }

    #[test]
    fn plucked_at_its_middle_it_has_no_even_harmonics() {
        let rate = 48000.0;
        let h = |position: f32| {
            let x = play(&values(&[(s::BODY, 0.0), (s::POSITION, position), (s::DAMPING, 0.0), (s::NOISE, 0.0)]), 45, rate, 1.0, 9.0);
            harmonics(&x[(0.3 * rate) as usize..], midi_hz(45.0), rate as f64, 4)
        };
        let (middle, near) = (h(50.0), h(13.0));
        assert!(middle[1] < middle[0] - 40.0 && middle[3] < middle[0] - 40.0, "the middle: {middle:?}");
        assert!(near[1] > near[0] - 20.0, "near the bridge: {near:?}");
    }

    #[test]
    fn a_bowed_string_sings_while_bowed_and_stops_when_let_go() {
        let rate = 48000.0;
        for strands in [1.0f32, 3.0] {
            let params = values(&[(s::EXCITER, s::BOW as f32), (s::BODY, 0.0), (s::DECAY, 1.0), (s::RELEASE, 100.0), (s::STRINGS, strands), (s::DETUNE, 25.0)]);
            let x = play(&params, 55, rate, 2.0, 1.2);
            let at = |a: f32, b: f32| rms(&x[(a * rate) as usize..(b * rate) as usize]);
            assert!(at(0.6, 0.8) > 0.02 && (at(0.9, 1.1) / at(0.6, 0.8) - 1.0).abs() < 0.55, "{strands} strands hold level: {} then {}", at(0.6, 0.8), at(0.9, 1.1));
            assert!(at(1.6, 2.0) < 1e-2 * at(0.6, 0.8), "{strands} strands stop once let go: {}", at(1.6, 2.0));
            let got = frequency(&x[(0.4 * rate) as usize..(1.15 * rate) as usize], midi_hz(55.0), rate as f64);
            assert!((1200.0 * (got / midi_hz(55.0)).log2()).abs() < 12.0, "{strands} strands bowed at {got} Hz");
            assert!(x.iter().all(|v| v.is_finite() && v.abs() < 1.0));
        }
    }

    #[test]
    fn a_bowed_string_slips_once_a_round_and_is_brighter_the_harder_it_is_bowed() {
        let rate = 48000.0;
        let steady = |params: &[f32], note: u8, hz: f64, velocity: f32, count: usize| {
            let x = play_notes(params, &[(0.0, 9.0, note, velocity)], rate, 1.05, &[]);
            harmonics(&x[(0.68 * rate) as usize..(0.68 * rate) as usize + 16385], hz, rate as f64, count)
        };
        // Sticking and slipping once a round makes a sawtooth. Slipping twice, or late to settle, 9 of
        // these 57 notes on a viola, 9 of 57 on a cello and 13 of 45 on a double bass were far off one.
        for (name, notes, tune) in [("Viola", 48..=84u8, 0.0), ("Cello", 48..=84, -12.0), ("Double Bass", 52..=81, -24.0)] {
            let mut d = crate::model::Device::create("String Synth", crate::model::Uid(1)).unwrap();
            crate::presets::built_in_named("String Synth", name).unwrap().apply(&mut d);
            for (i, v) in [(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::VIBRATO, 0.0)] {
                d.params[i].value = d.params[i].normalize(v);
            }
            let params: Vec<f32> = d.params.iter().map(|p| p.denormalize(p.value)).collect();
            let (mut bad, mut all) = (Vec::new(), 0);
            for note in notes.step_by(2) {
                for velocity in [0.4, 0.7, 1.0] {
                    let h = steady(&params, note, midi_hz(note as f64 + tune), velocity, 5);
                    let off = ((1..5).map(|k| (h[k] - h[0] + 20.0 * (k as f64 + 1.0).log10()).powi(2)).sum::<f64>() / 4.0).sqrt();
                    all += 1;
                    if off > 4.0 {
                        bad.push((note, velocity, off.round()));
                    }
                }
            }
            assert!(bad.len() * 15 <= all, "{name}: {} of {all} notes aren't sawtooths: {bad:?}", bad.len());
        }
        // Harder was only louder, and duller if anything.
        let params = values(&[(s::EXCITER, s::BOW as f32), (s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::NOISE, 0.0), (s::POSITION, 12.0)]);
        let tilt = |velocity: f32| {
            let h = steady(&params, 62, midi_hz(62.0), velocity, 14);
            h[9..14].iter().map(|l| 10f64.powf(l / 10.0)).sum::<f64>().log10() * 10.0 - h[0]
        };
        assert!(tilt(1.0) > tilt(0.3) + 2.0, "the tenth harmonic up: {:.1} dB bowed hard, {:.1} softly", tilt(1.0), tilt(0.3));
    }

    #[test]
    fn it_is_as_loud_at_any_rate_and_about_as_loud_across_the_keys() {
        for exciter in [s::PLUCK, s::STRIKE, s::BOW] {
            let params = values(&[(s::EXCITER, exciter as f32), (s::BODY, 0.0)]);
            let loud = |note: u8, rate: f32| level_db(&play(&params, note, rate, 0.8, 9.0));
            let mid = loud(60, 48000.0);
            for note in [40u8, 60, 84] {
                let apart = loud(note, 48000.0) - loud(note, 96000.0);
                assert!(apart.abs() < 1.5, "{} {note}: {apart:.2} dB louder at 48 kHz than 96", s::EXCITERS[exciter]);
                assert!((loud(note, 48000.0) - mid).abs() < 6.0, "{} {note}: {:.1} dB against C4", s::EXCITERS[exciter], loud(note, 48000.0) - mid);
            }
            assert!((-26.0..-10.0).contains(&mid), "{} at C4: {mid:.1} dB", s::EXCITERS[exciter]);
        }
    }

    #[test]
    fn nonlinear_hammer_is_warmer_when_soft_and_brighter_when_hard() {
        let rate = 48000.0;
        let params = values(&[(s::EXCITER, s::STRIKE as f32), (s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::HARDNESS, 50.0), (s::DAMPING, 25.0)]);
        let render = |vel: f32| play_notes(&params, &[(0.0, 9.0, 60, vel)], rate, 0.5, &[]);
        let soft = harmonics(&render(0.25)[1200..], midi_hz(60.0), rate as f64, 8);
        let hard = harmonics(&render(1.0)[1200..], midi_hz(60.0), rate as f64, 8);
        let soft_tilt = soft[5] - soft[0];
        let hard_tilt = hard[5] - hard[0];
        assert!(hard_tilt > soft_tilt + 4.0, "hard strike brighter than soft: {hard_tilt:.1} dB vs {soft_tilt:.1} dB");
    }

    #[test]
    fn no_clicks_when_let_go_or_as_the_bow_lifts() {
        for exciter in [s::PLUCK, s::STRIKE, s::BOW] {
            for note in [45u8, 60, 76] {
                let x = play(&values(&[(s::EXCITER, exciter as f32), (s::BODY, 0.0)]), note, 48000.0, 2.0, 1.0);
                let (jump, at) = worst_click(&x[4800..], 48000.0);
                assert!(jump < 10.0, "{} {note}: the highs jump {jump:.1} dB at {:.3} s", s::EXCITERS[exciter], at + 0.1);
            }
        }
    }

    #[test]
    fn its_extremes_stay_finite_and_bounded_held_long() {
        for exciter in [s::PLUCK, s::STRIKE, s::BOW] {
            let params = values(&[
                (s::EXCITER, exciter as f32),
                (s::BODY, 1.0),
                (s::BODY_AMOUNT, 100.0),
                (s::DECAY, 30.0),
                (s::DAMPING, 0.0),
                (s::STRINGS, 3.0),
                (s::DETUNE, 100.0),
                (s::SYMPATHY, 100.0),
                (s::STIFFNESS, 100.0),
                (s::TENSION, 100.0),
                (s::VIBRATO, 100.0),
                (s::PRESSURE, 100.0),
                (s::HARDNESS, 100.0),
            ]);
            for note in [12u8, 36, 60, 96, 120] {
                let x = play(&params, note, 48000.0, 6.0, 9.0);
                let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
                assert!(x.iter().all(|v| v.is_finite()) && peak < 4.0, "{} {note}: peak {peak}", s::EXCITERS[exciter]);
                let loudest = |x: &[f32]| x.chunks(24000).map(rms).fold(0.0f32, f32::max);
                if exciter != s::BOW {
                    let (early, late) = (loudest(&x[..3 * 48000]), loudest(&x[4 * 48000..]));
                    assert!(late <= early * 1.2 + 1e-6, "{} {note}: {early} then {late}", s::EXCITERS[exciter]);
                }
            }
        }
    }

    #[test]
    fn a_stiff_string_stretches_its_upper_partials() {
        let rate = 48000.0;
        let stretched = |note: u8, stiffness: f32, rate: f32, h: usize| {
            let x = play(&values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::STIFFNESS, stiffness), (s::DAMPING, 10.0)]), note, rate, 1.0, 9.0);
            stretch(&x[(0.05 * rate) as usize..(0.05 * rate) as usize + 32768], midi_hz(note as f64), h, rate as f64)
        };
        assert!(stretched(60, 0.0, rate, 8).abs() < 3.0, "none: {:.1}", stretched(60, 0.0, rate, 8));
        // By n² as a stiff string's are: at full C4's eighth partial was 23 cents sharp, and a
        // piano's (at half) 3.
        for (note, stiffness, h) in [(60u8, 100.0f32, 4usize), (60, 100.0, 8), (60, 50.0, 8), (36, 100.0, 8), (84, 50.0, 3)] {
            let b = inharmonicity(midi_hz(note as f64), stiffness as f64 / 100.0);
            let cents = |n: usize| 600.0 * (1.0 + b * (n * n) as f64).log2();
            let (want, got) = (cents(h) - cents(1), stretched(note, stiffness, rate, h));
            assert!((got / want - 1.0).abs() < 0.4, "{note} at {stiffness}: partial {h} is {got:.1} cents sharp, a stiff string's {want:.1}");
        }
        let eighth = stretched(60, 100.0, rate, 8);
        assert!((stretched(60, 100.0, 96000.0, 8) - eighth).abs() < 6.0, "same at 96 kHz: {:.1}", stretched(60, 100.0, 96000.0, 8));
    }

    #[test]
    fn chords_held_and_let_go_never_grow_on_each_other() {
        let rate = 48000.0;
        let chords: [&[u8]; 4] = [&[60, 67], &[60, 72], &[48, 52, 55], &[36, 43, 48, 52, 55, 60, 64, 67]];
        for body in [0.0f32, 1.0, 4.0] {
            let params = values(&[(s::BODY, body), (s::STRINGS, 3.0), (s::DETUNE, 30.0), (s::SYMPATHY, 100.0), (s::DECAY, 10.0), (s::RELEASE, 150.0)]);
            for chord in chords {
                let notes: Vec<(f32, f32, u8, f32)> = chord.iter().map(|&n| (0.0, 2.0, n, 0.8)).collect();
                let x = play_notes(&params, &notes, rate, 4.0, &[]);
                let peak = |a: f32, b: f32| x[(a * rate) as usize..(b * rate) as usize].iter().fold(0.0f32, |m, v| if v.is_finite() { m.max(v.abs()) } else { f32::INFINITY });
                let first = peak(0.0, 0.5);
                let (held, after) = (peak(1.5, 2.0), peak(3.0, 4.0));
                assert!(held < first, "body {body} {chord:?} held: {first} then {held}");
                assert!(after < 0.05 * first, "body {body} {chord:?} let go: {first} then {after}");
            }
        }
    }

    #[test]
    fn legato_slides_and_mono_retriggers() {
        let rate = 48000.0;
        let notes = [(0.0, 1.2, 60u8, 0.8f32), (0.5, 1.0, 67, 0.8)];
        let hz = |x: &[f32], t: f32, near: f64| frequency(&x[(t * rate) as usize..(t * rate) as usize + 4096], near, rate as f64);
        let at = |x: &[f32], a: f32, b: f32| level_db(&x[(a * rate) as usize..(b * rate) as usize]);
        let played = |exciter: usize, voicing: usize| play_notes(&values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::EXCITER, exciter as f32), (s::VOICES, voicing as f32), (s::GLIDE, 40.0)]), &notes, rate, 1.5, &[]);
        let x = played(s::PLUCK, s::LEGATO);
        assert!((hz(&x, 0.6, 392.0) - 392.0).abs() < 5.0 && (hz(&x, 1.1, 261.6) - 261.6).abs() < 4.0);
        let x = played(s::BOW, s::LEGATO);
        assert!((at(&x, 0.5, 0.6) - at(&x, 0.4, 0.5)).abs() < 2.0 && (hz(&x, 0.7, 392.0) - 392.0).abs() < 5.0);
        let x = played(s::BOW, s::MONO);
        let dip = x[(0.5 * rate) as usize..(0.65 * rate) as usize].chunks(480).map(level_db).fold(f32::MAX, f32::min) - at(&x, 0.4, 0.5);
        assert!(dip < -3.0, "a bow change is heard: {dip:.1} dB");
    }

    #[test]
    fn touch_harmonics_and_sampled_body_convolution_work() {
        let rate = 48000.0;
        for (touch, h) in [(1usize, 2usize), (2, 3), (3, 4)] {
            let x = play(&values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::TOUCH, touch as f32), (s::POSITION, 13.0)]), 48, rate, 1.2, 9.0);
            let l = harmonics(&x[(0.1 * rate) as usize..(0.1 * rate) as usize + 32768], midi_hz(48.0), rate as f64, 6);
            assert!(l[h - 1] > l[0] + 25.0, "touch {}: harmonic {h} {:.0} dB over fundamental", s::TOUCHES[touch], l[h - 1] - l[0]);
        }
        // The finger dulls the string both ways it moves.
        let fingered = |finger: f32| {
            let x = play(&values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::DAMPING, 0.0), (s::FINGER, finger)]), 48, rate, 0.9, 9.0);
            harmonics(&x[(0.1 * rate) as usize..(0.1 * rate) as usize + 32768], midi_hz(48.0), rate as f64, 9)
        };
        let (open, under) = (fingered(0.0), fingered(100.0));
        assert!(under[8] < open[8] - 30.0 && (under[0] - open[0]).abs() < 3.0, "the ninth harmonic {:.0} dB down, the note {:.0}", open[8] - under[8], under[0] - open[0]);
        let mut seed = 7u32;
        let ir: Vec<f32> = (0..4800).map(|i| super::super::dsp::white(&mut seed) as f32 * (-(i as f32) / 800.0).exp()).collect();
        let buffer = Arc::new(AudioBuffer::new(48000, ir.clone(), ir));
        <Impulse as super::super::convolve::Response>::ensure(&buffer, 48000);
        let x = play_notes(&values(&[(s::BODY, s::SAMPLE_BODY as f32), (s::MIC_MIX, 0.0), (s::BODY_AMOUNT, 60.0)]), &[(0.0, 9.0, 48, 1.0)], rate, 1.2, &[Some(buffer)]);
        let dry = play_notes(&values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0)]), &[(0.0, 9.0, 48, 1.0)], rate, 1.2, &[]);
        let starts = |x: &[f32]| x.iter().position(|v| v.abs() > 1e-4).unwrap_or(0);
        assert!((starts(&x) as i64 - starts(&dry) as i64 - PARTITION as i64).abs() <= 4);
        assert!(x.iter().all(|v| v.is_finite() && v.abs() < 1.5));
    }

    #[test]
    fn every_built_in_body_is_balanced_and_finite() {
        let rate = 48000.0;
        for body in 0..s::SAMPLE_BODY {
            let params = values(&[(s::BODY, body as f32), (s::BODY_AMOUNT, 100.0), (s::MIC_MIX, 0.0)]);
            let x = play(&params, 55, rate, 1.0, 9.0);
            let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            let level = rms(&x[..24000]);
            assert!(x.iter().all(|v| v.is_finite()) && peak < 1.0 && level > 0.02, "body {}: peak {peak:.3}, rms {level:.4}", s::BODIES[body]);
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
}
