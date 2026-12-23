//! The Polysynth: up to four oscillators a voice (classic waves, wavetables, samples, grains or
//! drawn partials), each with its unison, saturation and warp, with noise and a sub under them,
//! through two filters joined in series or side by side; three envelopes, three LFOs a note and
//! a modulation matrix; one note at a time or many, chords and an arpeggiator; a chorus, a delay
//! and a reverb after the voices.

use std::f64::consts::{PI, TAU};
use std::sync::{Arc, OnceLock};

use rustfft::FftPlanner;
use rustfft::num_complex::Complex;

use super::dsp::{Block, Context, Expression, ExpressionKind, Glides, Instrument, NoteOn, Route, SLICE, midi_hz, param};
use super::oversample::{self, Decimator, hermite};
use crate::audio_data::AudioBuffer;
use crate::model::poly::{self, Target};
use crate::model::{Cycle, ParamScale};

const SIZE: usize = 2048;
const FRAMES: usize = 16;
const MIPS: usize = 10;
const UNISON: usize = poly::MOST_UNISON;
const VOICES: usize = 16;
/// Voices taken for new notes fade out in slots of their own: as many as can be taken at once, by a
/// chord over a chord.
const SPARE: usize = VOICES;
/// How long a taken voice takes to fade out, in seconds.
const STEAL_FADE: f64 = 0.005;
/// The shortest a note's release gets, in milliseconds: at none it was cut off wherever its wave was,
/// with a click.
const LEAST_RELEASE: f64 = 2.0;
/// The most grains sounding at once per oscillator of a voice: no more start in one's length.
pub const GRAINS: usize = 24;
/// What moves a voice (the knobs, its LFOs, envelopes and expression) is worked out this many output
/// samples apart, and glides from each to the next.
const STRETCH: usize = 16;
/// The most parameters notes' expressions move, and the most parameters there are to move.
const ROUTES: usize = 64;
const PARAMS: usize = 320;
const PARTIALS: usize = poly::PARTIALS;
/// The most held keys a mono synth, and the arpeggiator, remember.
const HELD: usize = 64;
/// The lowest a comb filter tunes to, in Hz: how long its line is.
const COMB_LOWEST: f64 = 40.0;
/// How far the modulation targets' pitches move at full: two octaves.
const PITCH_RANGE: f64 = 24.0;

pub struct Table {
    frames: usize,
    data: Vec<f32>,
}

impl Table {
    /// Built in 64 bit, kept in 32: what it holds is a recording, read back in 64 bit.
    fn build(frames: usize, shape: impl Fn(f64, f64) -> f64) -> Self {
        let mut planner = FftPlanner::<f64>::new();
        let forward = planner.plan_fft_forward(SIZE);
        let inverse = planner.plan_fft_inverse(SIZE);
        let mut data = vec![0.0; frames * MIPS * SIZE];
        for f in 0..frames {
            let t = if frames > 1 { f as f64 / (frames - 1) as f64 } else { 0.0 };
            let mut spectrum: Vec<Complex<f64>> = (0..SIZE).map(|i| Complex::new(shape(t, i as f64 / SIZE as f64), 0.0)).collect();
            forward.process(&mut spectrum);
            spectrum[0] = Complex::new(0.0, 0.0);
            let mut peak = 0f32;
            for m in 0..MIPS {
                let keep = (SIZE / 2) >> m;
                let mut bins = spectrum.clone();
                for (k, bin) in bins.iter_mut().enumerate() {
                    let harmonic = k.min(SIZE - k);
                    if harmonic > keep.max(1) || harmonic == SIZE / 2 {
                        *bin = Complex::new(0.0, 0.0);
                    }
                }
                inverse.process(&mut bins);
                let out = &mut data[(f * MIPS + m) * SIZE..(f * MIPS + m + 1) * SIZE];
                for (o, b) in out.iter_mut().zip(&bins) {
                    *o = (b.re / SIZE as f64) as f32;
                }
                if m == 0 {
                    peak = out.iter().fold(0f32, |p, v| p.max(v.abs()));
                }
            }
            if peak > 1e-6 {
                for v in &mut data[f * MIPS * SIZE..(f + 1) * MIPS * SIZE] {
                    *v /= peak;
                }
            }
        }
        Self { frames, data }
    }

    /// A frame's band-limited cycle at `phase`, by cubic interpolation between its points.
    fn read(&self, frame: usize, mip: usize, phase: f64) -> f64 {
        let base = (frame * MIPS + mip) * SIZE;
        let x = phase.rem_euclid(1.0) * SIZE as f64;
        let i = x as usize % SIZE;
        let at = |k: usize| self.data[base + (i + k) % SIZE] as f64;
        hermite(at(SIZE - 1), at(0), at(1), at(2), x - x.floor())
    }

    /// At a `level`: the band-limited cycle it reads, crossfaded with the next fuller one.
    fn level(&self, frame: usize, level: Level, phase: f64) -> f64 {
        let a = self.read(frame, level.mip, phase);
        if level.fuller < 1e-3 {
            return a;
        }
        a + (self.read(frame, level.mip - 1, phase) - a) * level.fuller
    }

    pub fn sample(&self, position: f64, level: Level, phase: f64) -> f64 {
        if self.frames == 1 {
            return self.level(0, level, phase);
        }
        let p = position.clamp(0.0, 1.0) * (self.frames - 1) as f64;
        let f = (p as usize).min(self.frames - 2);
        let frac = p - f as f64;
        let a = self.level(f, level, phase);
        let b = self.level(f + 1, level, phase);
        a + (b - a) * frac
    }
}

/// Which band-limited cycle of a table a pitch reads: the one with as many harmonics as fit under
/// the output's Nyquist frequency, and how much of the next fuller one (twice as many) to mix in, so
/// a sweep moves smoothly from one to the next. What the fuller one adds past Nyquist is filtered away
/// with the voice's oversampling.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Level {
    pub mip: usize,
    pub fuller: f64,
}


/// Frames in a wavetable made from a sample.
const SAMPLE_FRAMES: usize = 32;

/// The fundamental period, in samples, of the loudest stretch of a sound, if it has a steady pitch
/// between 40 Hz and 2 kHz.
fn period(mono: &[f32], rate: u32) -> Option<usize> {
    let window = 4096.min(mono.len() / 2);
    if window < 256 {
        return None;
    }
    let start = (0..(mono.len() - window) / 1024 + 1).map(|k| k * 1024).max_by(|a, b| {
        let energy = |s: usize| mono[s..s + window].iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
        energy(*a).total_cmp(&energy(*b))
    })?;
    let x = &mono[start..start + window];
    let (lo, hi) = ((rate / 2000).max(2) as usize, ((rate / 40) as usize).min(window / 2));
    let energy: f64 = x.iter().map(|v| (*v as f64).powi(2)).sum();
    if energy < 1e-6 {
        return None;
    }
    let r = |lag: usize| x[..window - lag].iter().zip(&x[lag..]).map(|(a, b)| *a as f64 * *b as f64).sum::<f64>() / energy;
    let correlations: Vec<f64> = (lo..=hi).map(r).collect();
    let dipped = correlations.iter().position(|c| *c < 0.0)?;
    let best = (dipped..correlations.len()).max_by(|a, b| correlations[*a].total_cmp(&correlations[*b]))?;
    (correlations[best] > 0.5).then_some(lo + best)
}

impl Table {
    /// A wavetable read from a sound: frames spread across it, each one cycle long when the sound has
    /// a steady pitch (starting at a rising zero crossing), or a 2048-sample window when it doesn't.
    pub fn from_sample(buffer: &AudioBuffer) -> Self {
        let mono: Vec<f32> = (0..buffer.len()).map(|i| buffer.sample(i)).collect();
        if mono.len() < 64 {
            return Self::build(1, |_, p| (TAU * p).sin());
        }
        let cycle = period(&mono, buffer.rate);
        let length = cycle.unwrap_or(SIZE).min(mono.len() - 1);
        let frames: Vec<Vec<f32>> = (0..SAMPLE_FRAMES)
            .map(|f| {
                let center = ((f as f32 + 0.5) / SAMPLE_FRAMES as f32 * mono.len() as f32) as usize;
                let mut start = center.saturating_sub(length / 2).min(mono.len() - 1 - length);
                if cycle.is_some()
                    && let Some(zero) = (start..(start + length).min(mono.len() - 1 - length)).find(|&i| mono[i] <= 0.0 && mono[i + 1] > 0.0)
                {
                    start = zero;
                }
                let raw = &mono[start..start + length];
                let mean = raw.iter().sum::<f32>() / length as f32;
                // Cross-fade the ends so a window that isn't a whole cycle doesn't click at the wrap.
                let fade = if cycle.is_some() { 0 } else { length / 16 };
                (0..length)
                    .map(|i| {
                        let v = raw[i] - mean;
                        if i < fade {
                            let t = i as f32 / fade as f32;
                            v * t + (raw[length - fade + i] - mean) * (1.0 - t)
                        } else {
                            v
                        }
                    })
                    .collect()
            })
            .collect();
        Self::build(SAMPLE_FRAMES, |t, p| {
            let frame = &frames[((t * (SAMPLE_FRAMES - 1) as f64).round() as usize).min(SAMPLE_FRAMES - 1)];
            let x = p * frame.len() as f64;
            let i = (x as usize).min(frame.len() - 1);
            let (a, b) = (frame[i] as f64, frame[(i + 1) % frame.len()] as f64);
            a + (b - a) * (x - i as f64)
        })
    }

    pub fn frames(&self) -> usize {
        self.frames
    }
}

/// Wavetables made from samples, built off the audio thread and looked up by the buffer they came from.
static SAMPLE_TABLES: std::sync::Mutex<Vec<(Arc<AudioBuffer>, Arc<Table>)>> = std::sync::Mutex::new(Vec::new());

/// Builds (or finds) the wavetable for a sample. Call from the UI or when preparing a render, never
/// from the audio thread.
pub fn ensure_sample_table(buffer: &Arc<AudioBuffer>) -> Arc<Table> {
    if let Some(table) = sample_table(buffer) {
        return table;
    }
    let table = Arc::new(Table::from_sample(buffer));
    let mut cache = SAMPLE_TABLES.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|(b, _)| Arc::strong_count(b) > 1);
    cache.push((buffer.clone(), table.clone()));
    table
}

/// The ready wavetable for a sample, without waiting: the audio thread gets None while it's being built.
pub fn sample_table(buffer: &Arc<AudioBuffer>) -> Option<Arc<Table>> {
    let cache = SAMPLE_TABLES.try_lock().ok()?;
    cache.iter().find(|(b, _)| Arc::ptr_eq(b, buffer)).map(|(_, t)| t.clone())
}

/// A sample at its own rate and at each half of it, for playing it higher without what it holds
/// above the output's Nyquist frequency folding back.
pub struct SampleMips {
    levels: Vec<[Vec<f32>; 2]>,
}

impl SampleMips {
    fn build(buffer: &AudioBuffer) -> Self {
        let mut levels = vec![[buffer.left.clone(), buffer.right.clone()]];
        while levels.len() < 7 && levels.last().is_some_and(|l| l[0].len() > 64) {
            let last = levels.last().unwrap();
            let next = [super::oversample::halve(&last[0]), super::oversample::halve(&last[1])];
            levels.push(next);
        }
        Self { levels }
    }

    /// Both sides at `pos` (in the sample's own frames) when it moves `step` of them a sample: from
    /// the halving that holds no more than a frame a step, crossfaded with the next fuller one so the
    /// choice never jumps.
    fn read(&self, pos: f64, step: f64) -> (f64, f64) {
        let x = step.max(1.0).log2().min((self.levels.len() - 1) as f64);
        let level = x.ceil() as usize;
        let fuller = (level as f64 - x).clamp(0.0, 1.0);
        let at = |l: usize| read_frames(&self.levels[l][0], &self.levels[l][1], pos / (1u64 << l) as f64);
        let (l, r) = at(level);
        if level == 0 || fuller < 1e-3 {
            return (l, r);
        }
        let (fl, fr) = at(level - 1);
        (l + (fl - l) * fuller, r + (fr - r) * fuller)
    }
}

/// How many of a sample's frames are weighed for what it holds between two of them.
const TAPS: usize = 12;
/// How many places between two frames `between` holds weights for.
const PLACES: usize = 256;

/// The weights of the frames around each place between two of them: a windowed sinc. Through the
/// four frames of a cubic, a sample played lower than recorded got the mirror image of its top over
/// it, a hat at half its speed at -22 dB, and lost 2 dB of the top itself.
fn between() -> &'static [[f64; TAPS]; PLACES + 1] {
    static BETWEEN: OnceLock<Box<[[f64; TAPS]; PLACES + 1]>> = OnceLock::new();
    BETWEEN.get_or_init(|| {
        let mut table = Box::new([[0.0; TAPS]; PLACES + 1]);
        for (place, weights) in table.iter_mut().enumerate() {
            for (k, w) in weights.iter_mut().enumerate() {
                let x = k as f64 - (TAPS / 2 - 1) as f64 - place as f64 / PLACES as f64;
                // A little under the frames' own Nyquist frequency, for the slope of so few frames.
                let turn = std::f64::consts::PI * 0.92 * x;
                let sinc = if x == 0.0 { 1.0 } else { turn.sin() / turn };
                *w = sinc * (0.5 + 0.5 * (TAU * x / TAPS as f64).cos());
            }
            let sum: f64 = weights.iter().sum();
            weights.iter_mut().for_each(|w| *w /= sum);
        }
        table
    })
}

/// Both sides of a sample at `pos`, between its frames (see `between`); silence past either end.
fn read_frames(left: &[f32], right: &[f32], pos: f64) -> (f64, f64) {
    let whole = pos.floor();
    let place = (pos - whole) * PLACES as f64;
    let (weights, next, t) = (&between()[place as usize], &between()[(place as usize + 1).min(PLACES)], place.fract());
    let weights: [f64; TAPS] = std::array::from_fn(|k| weights[k] + (next[k] - weights[k]) * t);
    let from = whole as isize - (TAPS / 2 - 1) as isize;
    let weighed = |side: &[f32]| {
        let near: [f32; TAPS] = match usize::try_from(from).ok().and_then(|from| side.get(from..from + TAPS)) {
            Some(near) => std::array::from_fn(|k| near[k]),
            None => std::array::from_fn(|k| usize::try_from(from + k as isize).ok().and_then(|i| side.get(i)).copied().unwrap_or(0.0)),
        };
        // Four sums side by side, as the processor adds them.
        let mut sums = [0.0; 4];
        for (near, weights) in near.as_chunks::<4>().0.iter().zip(weights.as_chunks::<4>().0) {
            for k in 0..4 {
                sums[k] += near[k] as f64 * weights[k];
            }
        }
        sums.iter().sum::<f64>()
    };
    (weighed(left), weighed(right))
}

static SAMPLE_MIPS: std::sync::Mutex<Vec<(Arc<AudioBuffer>, Arc<SampleMips>)>> = std::sync::Mutex::new(Vec::new());

/// Builds (or finds) a sample's halvings. Call from the UI or when preparing a render, never from the
/// audio thread.
pub fn ensure_sample_mips(buffer: &Arc<AudioBuffer>) -> Arc<SampleMips> {
    if let Some(mips) = sample_mips(buffer) {
        return mips;
    }
    let mips = Arc::new(SampleMips::build(buffer));
    let mut cache = SAMPLE_MIPS.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|(b, _)| Arc::strong_count(b) > 1);
    cache.push((buffer.clone(), mips.clone()));
    mips
}

/// A sample's ready halvings, without waiting: the audio thread gets None while they're being built.
pub fn sample_mips(buffer: &Arc<AudioBuffer>) -> Option<Arc<SampleMips>> {
    let cache = SAMPLE_MIPS.try_lock().ok()?;
    cache.iter().find(|(b, _)| Arc::ptr_eq(b, buffer)).map(|(_, m)| m.clone())
}

pub struct Tables {
    pub classic: [Table; 4],
    /// The wavetables; none for the Pulse, which is worked out from the saw (see `pulse`).
    pub tables: [Option<Table>; 6],
}

/// The Pulse among the wavetables.
const PULSE: usize = 1;
/// How far a saw's straight part reaches in its table, which its overshoot at the step takes to 1.
const SAW_REACH: f64 = 0.848;

impl Tables {
    /// Wavetable `table` (the one made from the oscillator's sample is `sampled`) at `position`.
    fn wavetable(&self, table: usize, sampled: Option<&Table>, position: f64, level: Level, phase: f64) -> f64 {
        match table {
            poly::SAMPLE_TABLE => sampled.map_or(0.0, |t| t.sample(position, level, phase)),
            PULSE => self.pulse(position, level, phase),
            t => self.tables.get(t).and_then(|t| t.as_ref()).map_or(0.0, |t| t.sample(position, level, phase)),
        }
    }

    /// A pulse from half its cycle wide to a twenty-fifth along `position`, peaking at 1: a saw less
    /// the same saw a width later, so it is a true pulse at any width. Crossfaded between cycles of
    /// set widths, each harmonic whose phase turns half round from one to the next went quiet halfway.
    fn pulse(&self, position: f64, level: Level, phase: f64) -> f64 {
        let width = 0.5 - 0.46 * position.clamp(0.0, 1.0);
        let saw = &self.classic[2];
        (saw.level(0, level, phase) - saw.level(0, level, phase - width)) / (1.0 + SAW_REACH * (1.0 - 2.0 * width))
    }
}

// Every wave's fundamental is in phase with the sine's, so waves mixed on one note, or morphed into
// each other along a table, add up instead of cancelling: a rising saw against a square loses most
// of its fundamental and sounds an octave up and hollow.

fn saw(p: f64) -> f64 {
    1.0 - 2.0 * p
}

fn square(p: f64) -> f64 {
    if p < 0.5 { 1.0 } else { -1.0 }
}

pub(super) fn triangle(p: f64) -> f64 {
    1.0 - 4.0 * ((p + 0.25).fract() - 0.5).abs()
}

fn formant(t: f64, p: f64) -> f64 {
    let vowels = [[800.0, 1150.0, 2900.0], [400.0, 1600.0, 2700.0], [300.0, 2300.0, 3000.0], [450.0, 800.0, 2830.0], [325.0, 700.0, 2530.0]];
    let x = t * (vowels.len() - 1) as f64;
    let i = (x as usize).min(vowels.len() - 2);
    let frac = x - i as f64;
    let f: Vec<f64> = (0..3).map(|k| vowels[i][k] + (vowels[i + 1][k] - vowels[i][k]) * frac).collect();
    let mut v = 0.0;
    for h in 1..=60 {
        let hz = h as f64 * 110.0;
        let amp: f64 = f.iter().zip([1.0, 0.7, 0.35]).map(|(c, g)| g * (-((hz - c) / (c * 0.12)).powi(2)).exp()).sum();
        v += (TAU * h as f64 * p).sin() * (amp + 0.02) / (h as f64).sqrt();
    }
    v
}

pub fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| Tables {
        classic: [
            Table::build(1, |_, p| (TAU * p).sin()),
            Table::build(1, |_, p| triangle(p)),
            Table::build(1, |_, p| saw(p)),
            Table::build(1, |_, p| square(p)),
        ],
        tables: [
            Some(Table::build(FRAMES, |t, p| {
                let x = t * 3.0;
                let shapes = [(TAU * p).sin(), triangle(p), saw(p), square(p)];
                let i = (x as usize).min(2);
                shapes[i] + (shapes[i + 1] - shapes[i]) * (x - i as f64)
            })),
            None,
            Some(Table::build(FRAMES, |t, p| {
                let count = 1 + (t * 31.0) as usize;
                (1..=count).map(|h| (TAU * h as f64 * p).sin() / (h as f64).powf(0.8)).sum()
            })),
            Some(Table::build(FRAMES, formant)),
            Some(Table::build(FRAMES, |t, p| saw((p * (1.0 + 4.0 * t)).fract()))),
            Some(Table::build(FRAMES, |t, p| (TAU * p + 6.0 * t * (TAU * 2.0 * p).sin()).sin())),
        ],
    })
}

/// The square table to read for `freq` at `sample_rate` without oversampling: the one holding only
/// the harmonics under its Nyquist frequency.
pub(super) fn square_level(freq: f64, sample_rate: f64) -> Level {
    Level { mip: level_for(freq, sample_rate).mip, fuller: 0.0 }
}

/// A band-limited square at `phase`, from the table `level` picks (see `square_level`), at the level
/// a ±1 square has: for instruments that play squares without oversampling, so their upper harmonics
/// don't fold back.
pub(super) fn band_limited_square(phase: f64, level: Level) -> f64 {
    static PLATEAU: OnceLock<f64> = OnceLock::new();
    let square = &tables().classic[3];
    // The tables are scaled to peak at 1, the overshoot at each step included; the flat between is lower.
    let plateau = *PLATEAU.get_or_init(|| square.read(0, 0, 0.25));
    square.level(0, level, phase) / plateau
}

/// A band-limited triangle at `phase`, from the table `level` picks, peaking at 1.
pub(super) fn band_limited_triangle(phase: f64, level: Level) -> f64 {
    tables().classic[1].level(0, level, phase)
}

pub(super) fn level_for(freq: f64, sample_rate: f64) -> Level {
    let harmonics = (0.5 * sample_rate / freq.max(1.0)).max(1.0);
    let x = ((SIZE / 2) as f64 / harmonics).log2().clamp(0.0, (MIPS - 1) as f64);
    let mip = x.ceil() as usize;
    Level { mip, fuller: if mip == 0 { 0.0 } else { (mip as f64 - x).clamp(0.0, 1.0) } }
}


/// An envelope: up over the attack from wherever it was, held, down to the sustain over the
/// decay, and let go over the release; its stages shaped by a curve (fast starts below zero, slow
/// above), and its attack and decay repeating while the note is held if it loops.
#[derive(Clone, Copy, Default)]
struct Envelope {
    level: f64,
    stage: u8,
    /// Output samples into the stage, and the level it started from.
    t: f64,
    from: f64,
}

/// An envelope's settings, its times in output samples.
#[derive(Clone, Copy)]
struct EnvShape {
    attack: f64,
    hold: f64,
    decay: f64,
    sustain: f64,
    release: f64,
    /// How its curve bends it: the power its rise takes, and how many times over its fall is an e-th.
    rise: f64,
    fall: f64,
    looping: bool,
}

impl EnvShape {
    /// Bent by `curve`: a rise toward a fast start below zero, a slow one above; a fall an
    /// exponential (60 dB down, as a decay was) at no curve, steeper above zero and nearer a straight
    /// line below.
    fn new(attack: f64, hold: f64, decay: f64, sustain: f64, release: f64, curve: f64, looping: bool) -> Self {
        Self { attack, hold, decay, sustain, release, rise: 2f64.powf(2.0 * curve), fall: 6.9 * 2f64.powf(1.5 * curve), looping }
    }

    /// A rise from 0 to 1 over `x` (0 to 1).
    fn rise(&self, x: f64) -> f64 {
        if self.rise == 1.0 { x } else { x.powf(self.rise) }
    }

    /// A fall from 1 to 0 over `x`.
    fn fall(&self, x: f64) -> f64 {
        let floor = (-self.fall).exp();
        ((-self.fall * x).exp() - floor) / (1.0 - floor)
    }
}

impl Envelope {
    fn start(&mut self) {
        self.stage = 1;
        self.t = 0.0;
        self.from = self.level;
    }

    fn release(&mut self) {
        if self.stage != 0 && self.stage != 5 {
            self.stage = 5;
            self.t = 0.0;
            self.from = self.level;
        }
    }

    /// On by `by` output samples (a part of one, or a stretch of them), through every stage that ends
    /// within them.
    fn advance(&mut self, s: &EnvShape, by: f64) -> f64 {
        self.t += by;
        loop {
            let length = match self.stage {
                1 => s.attack,
                2 => s.hold,
                3 => s.decay,
                5 => s.release,
                _ => break,
            };
            if self.t < length {
                break;
            }
            self.t -= length;
            (self.stage, self.from) = match self.stage {
                1 => (2, 1.0),
                2 => (3, 1.0),
                3 if s.looping => (1, s.sustain),
                3 => (4, s.sustain),
                _ => (0, 0.0),
            };
        }
        self.level = match self.stage {
            1 => self.from + (1.0 - self.from) * s.rise(self.t / s.attack),
            2 => 1.0,
            3 => s.sustain + (1.0 - s.sustain) * s.fall(self.t / s.decay),
            4 => s.sustain,
            5 => self.from * s.fall(self.t / s.release),
            _ => 0.0,
        };
        if self.stage == 5 && self.level < 1e-4 {
            (self.level, self.stage) = (0.0, 0);
        }
        self.level
    }
}

/// A value gliding to where it is asked to be, a sample at a time.
#[derive(Clone, Copy, Default)]
struct Ramp {
    at: f64,
    step: f64,
}

impl Ramp {
    /// To reach `to` in `samples`, or, with none given, there at once.
    fn aim(&mut self, to: f64, samples: Option<usize>) {
        match samples {
            Some(n) => self.step = (to - self.at) / n as f64,
            None => *self = Self { at: to, step: 0.0 },
        }
    }

    fn next(&mut self) -> f64 {
        self.at += self.step;
        self.at
    }
}

/// A state-variable filter stage (Zavalishin's), low, band or high.
#[derive(Clone, Copy, Default)]
struct Svf {
    ic1: f64,
    ic2: f64,
}

/// What a stage computes with, from its warped cutoff `g` and its damping `k`.
#[derive(Clone, Copy)]
struct Stage {
    k: f64,
    a1: f64,
    a2: f64,
    a3: f64,
}

impl Stage {
    fn new(g: f64, k: f64) -> Self {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        Self { k, a1, a2, a3: g * a2 }
    }
}

impl Svf {
    fn run(&mut self, x: f64, s: &Stage, mode: usize) -> f64 {
        let v3 = x - self.ic2;
        let v1 = s.a1 * self.ic1 + s.a2 * v3;
        let v2 = self.ic2 + s.a2 * self.ic1 + s.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        match mode {
            1 => v1,
            2 => x - s.k * v1 - v2,
            _ => v2,
        }
    }
}

/// The vowels a Formant filter moves through, each as three formants.
const VOWELS: [[f64; 3]; 5] = [[800.0, 1150.0, 2900.0], [400.0, 1600.0, 2700.0], [300.0, 2300.0, 3000.0], [450.0, 800.0, 2830.0], [325.0, 700.0, 2530.0]];

/// A voice's filter, for both its sides: its warped cutoff (each formant's), how it is damped or fed
/// back, and a comb's length in samples, each gliding to where the cutoff and resonance have it.
#[derive(Clone, Copy, Default)]
struct Filter {
    kind: usize,
    g: [Ramp; 3],
    k: Ramp,
    length: Ramp,
}

/// A filter as one sample goes through it.
enum Tuned {
    Plain(Stage, usize),
    Steep([Stage; 2], usize),
    Ladder { g: f64, k: f64 },
    Comb { length: f64, feedback: f64 },
    Formant([Stage; 3], f64),
}

impl Filter {
    /// To `kind` at `hz` with `resonance` (0 to 1) at the rate `fast`, in `samples` (see `Ramp::aim`).
    fn aim(&mut self, kind: usize, hz: f64, resonance: f64, fast: f64, samples: Option<usize>) {
        // Another kind reads its settings another way: there at once.
        let samples = samples.filter(|_| kind == self.kind);
        self.kind = kind;
        let hz = hz.clamp(20.0, fast * 0.45);
        let warped = |hz: f64| (PI * hz / fast).tan();
        match kind {
            poly::LADDER => {
                self.g[0].aim(warped(hz), samples);
                self.k.aim(resonance * 4.1, samples);
            }
            poly::COMB => {
                self.length.aim(fast / hz, samples);
                self.k.aim(resonance * 0.98, samples);
            }
            poly::FORMANT_FILTER => {
                // The cutoff moves through the vowels, A to U; the resonance narrows them.
                let t = ((hz / 20.0).ln() / 1000f64.ln()).clamp(0.0, 1.0) * (VOWELS.len() - 1) as f64;
                let (i, frac) = ((t as usize).min(VOWELS.len() - 2), t - t.floor());
                for (f, g) in self.g.iter_mut().enumerate() {
                    g.aim(warped((VOWELS[i][f] + (VOWELS[i + 1][f] - VOWELS[i][f]) * frac).min(fast * 0.45)), samples);
                }
                self.k.aim(1.0 / (2.0 + resonance * 18.0), samples);
            }
            _ => {
                self.g[0].aim(warped(hz), samples);
                // Two stages, Butterworth when the resonance is down, its peak on the second; or one.
                self.k.aim(if kind >= 3 { 0.7654 - 0.7154 * resonance } else { 2.0 - 1.95 * resonance }, samples);
            }
        }
    }

    fn next(&mut self) -> Tuned {
        let k = self.k.next();
        match self.kind {
            poly::LADDER => Tuned::Ladder { g: self.g[0].next(), k },
            poly::COMB => Tuned::Comb { length: self.length.next(), feedback: k },
            // Narrower vowels ring louder: held level.
            poly::FORMANT_FILTER => Tuned::Formant(std::array::from_fn(|f| Stage::new(self.g[f].next(), k)), 0.8 / (1.0 + (1.0 / k - 2.0) / 9.0)),
            kind => {
                let g = self.g[0].next();
                if kind >= 3 { Tuned::Steep([Stage::new(g, 1.8478), Stage::new(g, k)], kind % 3) } else { Tuned::Plain(Stage::new(g, k), kind) }
            }
        }
    }
}

/// One filter's state for one side: two stages for the 24 dB kinds, a ladder's four poles, a
/// comb's line, and a formant's three bands.
#[derive(Clone, Default)]
struct FilterState {
    svf: [Svf; 2],
    ladder: [f64; 4],
    formants: [Svf; 3],
    comb: Vec<f64>,
    comb_at: usize,
}

impl FilterState {
    fn clear(&mut self) {
        self.svf = [Svf::default(); 2];
        self.ladder = [0.0; 4];
        self.formants = [Svf::default(); 3];
        self.comb.fill(0.0);
        self.comb_at = 0;
    }

    fn run(&mut self, x: f64, tuned: &Tuned) -> f64 {
        match tuned {
            Tuned::Plain(stage, mode) => self.svf[0].run(x, stage, *mode),
            Tuned::Steep([first, second], mode) => {
                let x = self.svf[0].run(x, first, *mode);
                self.svf[1].run(x, second, *mode)
            }
            Tuned::Ladder { g, k } => {
                // A four-pole ladder (Moog's, as Zavalishin has it): the input saturated, the
                // output fed back round all four poles, singing on its own at full resonance.
                let big_g = g / (1.0 + g);
                let s = &mut self.ladder;
                let fed = ((big_g * big_g * big_g * s[0] + big_g * big_g * s[1] + big_g * s[2] + s[3]) / (1.0 + g)).tanh();
                let mut u = (x.tanh() - k * fed) / (1.0 + k * big_g.powi(4));
                for state in s.iter_mut() {
                    let v = big_g * (u - *state);
                    let y = v + *state;
                    *state = y + v;
                    u = y;
                }
                // The passband drops as the feedback rises: made up for in part.
                u * (1.0 + 0.5 * k)
            }
            Tuned::Comb { length, feedback } => {
                // A comb tuned to the cutoff, feeding back as much as the resonance.
                let len = self.comb.len();
                if len < 8 {
                    return x;
                }
                let delay = length.clamp(2.0, (len - 4) as f64);
                let back = self.comb_at as f64 + len as f64 - delay;
                let i = back as usize;
                let frac = back - i as f64;
                let at = |k: usize| self.comb[(i + k) % len];
                // By cubics: along straight lines, a string tuned with it lost its highs by where
                // between two samples its length fell, each note's elsewhere.
                let fed = hermite(at(len - 1), at(0), at(1), at(2), frac);
                let y = x + feedback * fed;
                self.comb[self.comb_at] = y;
                self.comb_at = (self.comb_at + 1) % len;
                y * (1.0 - feedback * 0.4)
            }
            Tuned::Formant(stages, level) => {
                let gains = [1.0, 0.7, 0.35];
                self.formants.iter_mut().zip(stages).zip(gains).map(|((band, stage), gain)| band.run(x, stage, 1) * gain).sum::<f64>() * level
            }
        }
    }
}

/// Where an oscillator's unison voices lie, for each number of them from one: each one's pitch
/// across the detune and its place across the width, the middle one (two of an even number) first,
/// then outward in pairs. Evenly apart in pitch they all fell back in step together as often as two
/// neighbours do, a swell over and over at one tempo; at these pitches, five or more go long without
/// doing so. And from four on both sides hear low and high ones alike, as neither did with the
/// lowest on the left and the highest on the right.
const SPREADS: [&[(f64, f64)]; UNISON] = [
    &[(0.0, 0.0)],
    &[(-1.0, -1.0), (1.0, 1.0)],
    &[(-0.12, 0.0), (-1.0, -1.0), (1.0, 1.0)],
    &[(-0.37, 1.0), (0.47, -1.0), (-1.0, -0.42), (1.0, 0.42)],
    &[(0.0, 0.0), (-0.27, 1.0), (0.4, -1.0), (-1.0, -0.35), (1.0, 0.35)],
    &[(-0.11, 0.2), (0.16, -0.2), (-0.54, 1.0), (0.49, -1.0), (-1.0, -0.55), (1.0, 0.55)],
    &[(0.0, 0.0), (-0.36, 0.3), (0.25, -0.3), (-0.53, 1.0), (0.67, -1.0), (-1.0, -0.7), (1.0, 0.7)],
    &[(-0.2, -0.14), (0.16, 0.14), (-0.51, 0.35), (0.57, -0.35), (-0.72, 0.9), (0.75, -0.9), (-1.0, -0.85), (1.0, 0.85)],
];

/// A unison voice of an oscillator: how far its cycle turns each sample a voice runs at, and how loud
/// it is on each side.
#[derive(Clone, Copy, Default)]
struct Unison {
    turn: Ramp,
    left: Ramp,
    right: Ramp,
}

/// What moves an oscillator's wave.
#[derive(Clone, Copy, Default)]
struct Moving {
    position: Ramp,
    morph: Ramp,
    warp: Ramp,
    drive: Ramp,
    /// How many times over its cycle is read under a formant shift, and how much of the window.
    times: Ramp,
    window: Ramp,
}

/// A note's LFO: where in its cycle, how long it has run (for its delay), and the value a Random
/// one holds for this cycle.
#[derive(Clone, Copy, Default)]
struct Lfo {
    phase: f64,
    t: f64,
    held: f64,
}

#[derive(Clone, Default)]
struct Voice {
    active: bool,
    releasing: bool,
    /// Whether it has played: what moves it glides on from where it was, and starts where it is.
    begun: bool,
    pitch: f64,
    target: f64,
    velocity: f64,
    end: f64,
    age: u64,
    /// The key that started it (a chord's notes share one), and whether the arpeggiator did.
    root: u8,
    arp: bool,
    phases: [[f64; UNISON]; poly::OSC_COUNT],
    positions: [[f64; UNISON]; poly::OSC_COUNT],
    /// An Additive oscillator's partials turning: each oscillator's, each unison voice's.
    partials: Vec<[f64; 2]>,
    /// Its partials' levels.
    levels: [[Ramp; PARTIALS]; poly::OSC_COUNT],
    unison: [[Unison; UNISON]; poly::OSC_COUNT],
    moving: [Moving; poly::OSC_COUNT],
    sub_phase: f64,
    sub_level: Ramp,
    amp: Envelope,
    env: Envelope,
    menv: Envelope,
    /// The noise's own decay (1 at the start, falling), its attack's samples, a pink noise's
    /// state and its colouring's.
    noise_fall: f64,
    noise_t: f64,
    pink: [f64; 3],
    color: f64,
    drive: Ramp,
    filters: [Filter; 2],
    /// Each filter's state, each side.
    states: [[FilterState; 2]; 2],
    /// Taken for a new note: it fades out over a few milliseconds, `fade` of its level left.
    stolen: bool,
    fade: f64,
    noise: u32,
    /// The member channel the note came on (0 for none) and its expression: semitones of bend,
    /// pressure, timbre relative to centre and pan; and where they are on their way there.
    channel: u8,
    expression: [f64; 4],
    expressed: [f64; 4],
    /// Each side's level, its pan in it.
    gains: [Ramp; 2],
    /// Each oscillator's latest two samples, for the oscillators that FM or ring to it.
    outputs: [[f64; 2]; poly::OSC_COUNT],
    /// Whether a looped sample has just begun again, for the oscillators that sync to it.
    looped: [bool; poly::OSC_COUNT],
    /// What rounds the step where each unison voice began again, for the sample after it; and what it
    /// last folded.
    rounding: [[f64; UNISON]; poly::OSC_COUNT],
    folded: [[f64; UNISON]; poly::OSC_COUNT],
    /// What each side last went into the drive with.
    driven: [f64; 2],
    grains: [Granulator; poly::OSC_COUNT],
    lfos: [Lfo; poly::LFO_COUNT],
    /// Its own random number, -1 to 1, for the modulation.
    random: f64,
    /// How far the note, then each oscillator, is off true, -1 to 1, and where its slow wander is.
    drift: [f64; 1 + poly::OSC_COUNT],
    wander: [f64; 1 + poly::OSC_COUNT],
}

impl Voice {
    fn new() -> Self {
        Self { partials: vec![[1.0, 0.0]; poly::OSC_COUNT * UNISON * PARTIALS], ..Default::default() }
    }
}

#[derive(Clone, Copy, Default)]
struct Grain {
    /// Where in the sample it is, in frames, and how far it moves each output sample.
    at: f64,
    step: f64,
    /// Output samples played and to play.
    age: u32,
    length: u32,
    left: f64,
    right: f64,
}

/// The grains of one oscillator of a voice, and where in the sample they are taken from.
#[derive(Clone, Copy)]
struct Granulator {
    grains: [Grain; GRAINS],
    /// Where the next grain starts, as a fraction of the sample; moved by Scan.
    scan: f64,
    started: bool,
    /// How many frames the sample it plays has.
    frames: usize,
    /// Output samples until the next grain.
    wait: f64,
    next: usize,
}

impl Default for Granulator {
    fn default() -> Self {
        Self { grains: [Grain::default(); GRAINS], scan: 0.0, started: false, frames: 0, wait: 0.0, next: 0 }
    }
}

/// The most grains a picture of an oscillator shows at once, from all its voices.
pub const SHOWN_GRAINS: usize = 64;

/// A grain as its picture shows it, in fractions of the sample: the stretch it reads over its life,
/// where it is now, and how loud its window is there.
#[derive(Clone, Copy, Default, Debug)]
pub struct ShownGrain {
    pub from: f32,
    pub to: f32,
    pub at: f32,
    pub level: f32,
}

/// What a Granular oscillator is doing, for its picture: the grains sounding in all its voices, and
/// where the newest voice's scan has got to.
#[derive(Clone, Copy, Debug)]
pub struct GrainView {
    pub grains: [ShownGrain; SHOWN_GRAINS],
    pub count: usize,
    pub scan: f32,
}

impl Granulator {
    /// Its grains sounding, as their picture shows them.
    fn shown(&self) -> impl Iterator<Item = ShownGrain> + '_ {
        let frames = self.frames.max(1) as f64;
        self.grains.iter().filter(|g| g.age < g.length).map(move |g| ShownGrain {
            from: ((g.at - g.age as f64 * g.step) / frames) as f32,
            to: ((g.at + (g.length - g.age) as f64 * g.step) / frames) as f32,
            at: (g.at / frames) as f32,
            level: (0.5 - 0.5 * (TAU * g.age as f64 / g.length as f64).cos()) as f32,
        })
    }
}

/// The settings a Granular oscillator plays with, read once per block.
#[derive(Clone, Copy)]
struct GrainSettings {
    size: f64,
    density: f64,
    spray: f64,
    scan: f64,
    jitter: f64,
}

/// A random number from 0 to 1, moving `seed` on.
fn random(seed: &mut u32) -> f64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    *seed as f64 / u32::MAX as f64
}

impl Granulator {
    /// One output sample of the grains of a sample `buffer`. `ratio` is the pitch as a playback
    /// rate of the sample, `position` where grains come from (0 to 1), `spread` how many unison
    /// voices to spread them over, with `detune` semitones and `width` of pan between them.
    #[allow(clippy::too_many_arguments)]
    fn next(&mut self, buffer: &AudioBuffer, mips: Option<&SampleMips>, settings: GrainSettings, ratio: f64, position: f64, spread: usize, detune: f64, sr: f64, seed: &mut u32) -> (f64, f64) {
        let frames = buffer.left.len();
        if frames < 2 {
            return (0.0, 0.0);
        }
        self.frames = frames;
        if !self.started {
            self.started = true;
            self.scan = position;
        }
        let seconds = frames as f64 / buffer.rate as f64;
        self.scan = (self.scan + settings.scan / seconds / sr).rem_euclid(1.0);
        // No more overlap than there is room for: one cut off halfway for the next clicked each time.
        let length = (settings.size / 1000.0 * sr).max(16.0);
        let every = (sr / settings.density.max(0.1)).max(length / GRAINS as f64);
        self.wait -= 1.0;
        if self.wait <= 0.0 {
            self.wait += every;
            let start = (self.scan + (random(seed) * 2.0 - 1.0) * settings.spray).rem_euclid(1.0);
            let unison = if spread > 1 { (random(seed) * spread as f64) as usize % spread } else { 0 };
            let place = if spread > 1 { unison as f64 / (spread - 1) as f64 * 2.0 - 1.0 } else { 0.0 };
            let cents = (random(seed) * 2.0 - 1.0) * settings.jitter + place * detune * 100.0;
            let (left, right) = pan_gains(place * 0.7);
            self.grains[self.next] = Grain {
                at: start * (frames - 1) as f64,
                step: ratio * 2f64.powf(cents / 1200.0) * buffer.rate as f64 / sr,
                age: 0,
                length: length as u32,
                left,
                right,
            };
            self.next = (self.next + 1) % GRAINS;
        }
        let (mut l, mut r) = (0f64, 0f64);
        for g in self.grains.iter_mut().filter(|g| g.age < g.length) {
            if g.at as usize + 1 >= frames {
                g.age = g.length;
                continue;
            }
            // A raised-cosine window, so grains fade in and out without clicks.
            let window = 0.5 - 0.5 * (TAU * g.age as f64 / g.length as f64).cos();
            let (sl, sr2) = match mips {
                Some(m) => m.read(g.at, g.step),
                None => read_frames(&buffer.left, &buffer.right, g.at),
            };
            l += sl * window * g.left;
            r += sr2 * window * g.right;
            g.at += g.step;
            g.age += 1;
        }
        // As many grains overlap as start in one grain's length; keep the level steady.
        let norm = 1.0 / (length / every).max(1.0).sqrt();
        (l * norm, r * norm)
    }
}


/// Folds a sample back on itself when driven past full scale: a triangle fold.
fn fold(x: f64) -> f64 {
    1.0 - ((x + 1.0).rem_euclid(4.0) - 2.0).abs()
}

/// The area under `fold` up to `x`.
fn fold_area(x: f64) -> f64 {
    let u = (x + 1.0).rem_euclid(4.0);
    if u < 2.0 { u * (0.5 * u - 1.0) } else { u * (3.0 - 0.5 * u) - 4.0 }
}

/// `x` folded, as the mean of the fold on the way from the sample before: what turns back between two
/// samples is heard, so less of it folds down in pitch as well.
fn fold_from(before: f64, x: f64) -> f64 {
    let way = x - before;
    if way.abs() < 1e-5 { fold(0.5 * (x + before)) } else { (fold_area(x) - fold_area(before)) / way }
}

/// Phase distortion: the first half of the cycle squeezed into less of it.
fn phase_bend(phase: f64, amount: f64) -> f64 {
    let knee = 0.5 - amount * 0.48;
    if phase < knee { phase * 0.5 / knee } else { 0.5 + (phase - knee) * 0.5 / (1.0 - knee) }
}

/// Fewer levels the more `amount`: transparent at none, a handful by the top of the range.
fn crush(x: f64, amount: f64) -> f64 {
    let levels = 2f64.powf(16.0 * (1.0 - amount).powi(2) + 1.0);
    (x * levels).round() / levels
}

fn expression_slot(kind: ExpressionKind) -> usize {
    match kind {
        ExpressionKind::Pitch => 0,
        ExpressionKind::Pressure => 1,
        ExpressionKind::Timbre => 2,
        ExpressionKind::Pan => 3,
    }
}

fn expression_value(e: Expression) -> f64 {
    let v = e.value as f64;
    if e.kind == ExpressionKind::Timbre { v - 0.5 } else { v }
}


/// An oscillator's settings, each parameter (by its index in the synth's) from `value`.
#[derive(Clone, Copy)]
struct Osc {
    on: bool,
    mode: usize,
    wave: usize,
    table: usize,
    table_b: usize,
    morph: f64,
    formant: f64,
    position: f64,
    transpose: f64,
    level: f64,
    pan: f64,
    unison: usize,
    detune: f64,
    width: f64,
    blend: f64,
    drive: f64,
    to: usize,
    root: f64,
    looping: bool,
    warp: usize,
    warp_amount: f64,
    source: usize,
    grain: GrainSettings,
    harmonics: usize,
    tilt: f64,
    odd_even: f64,
    stretch: f64,
}

fn read_osc(value: &dyn Fn(usize, f64) -> f64, i: usize) -> Osc {
    let p = |field: usize, fallback: f64| value(poly::osc(i, field), fallback);
    Osc {
        on: p(poly::ON, if i == 0 { 1.0 } else { 0.0 }) >= 0.5,
        mode: p(poly::MODE, 0.0).round() as usize,
        wave: p(poly::WAVE, 2.0).round() as usize,
        table: p(poly::TABLE, 0.0).round() as usize,
        table_b: p(poly::TABLE_B, 0.0).round() as usize,
        morph: (p(poly::MORPH, 0.0) / 100.0).clamp(0.0, 1.0),
        formant: (p(poly::FORMANT, 0.0) / 100.0).clamp(0.0, 1.0),
        position: p(poly::POSITION, 0.0) / 100.0,
        transpose: p(poly::OCTAVE, 0.0).round() * 12.0 + p(poly::SEMI, 0.0).round() + p(poly::FINE, 0.0) / 100.0,
        level: p(poly::LEVEL, 80.0) / 100.0,
        pan: p(poly::PAN, 0.0) / 100.0,
        unison: (p(poly::UNISON, 1.0).round() as usize).clamp(1, UNISON),
        detune: p(poly::DETUNE, 15.0) / 100.0,
        width: (p(poly::WIDTH, 70.0) / 100.0).clamp(0.0, 1.0),
        blend: (p(poly::BLEND, 100.0) / 100.0).clamp(0.0, 1.0),
        drive: (p(poly::OSC_DRIVE, 0.0) / 100.0).clamp(0.0, 1.0),
        to: (p(poly::TO, 0.0).round() as usize).min(poly::TO_DIRECT),
        root: p(poly::ROOT, 60.0).round(),
        looping: p(poly::LOOP_SAMPLE, 0.0) >= 0.5,
        warp: p(poly::WARP, 0.0).round() as usize,
        warp_amount: p(poly::WARP_AMOUNT, 0.0) / 100.0,
        source: (p(poly::WARP_SOURCE, ((i + 1) % poly::OSC_COUNT) as f64).round() as usize).min(poly::OSC_COUNT - 1),
        grain: GrainSettings {
            size: p(poly::GRAIN_SIZE, 80.0),
            density: p(poly::GRAIN_DENSITY, 30.0),
            spray: p(poly::GRAIN_SPRAY, 10.0) / 100.0,
            scan: p(poly::GRAIN_SCAN, 0.0) / 100.0,
            jitter: p(poly::GRAIN_JITTER, 0.0),
        },
        harmonics: (p(poly::HARMONICS, 16.0).round() as usize).clamp(1, PARTIALS),
        tilt: p(poly::TILT, 0.0),
        odd_even: (p(poly::ODD_EVEN, 0.0) / 100.0).clamp(-1.0, 1.0),
        stretch: (p(poly::STRETCH, 0.0) / 100.0).clamp(0.0, 1.0),
    }
}

/// The amplitude of partial `k` (from 1) of an Additive oscillator: the drawn table's, tilted,
/// odd against even.
fn partial_level(osc: &Osc, drawn: &[f32; PARTIALS], k: usize) -> f64 {
    let mut a = drawn[k - 1] as f64 * 10f64.powf(osc.tilt * (k as f64).log2() / 20.0);
    if k > 1 {
        a *= if k.is_multiple_of(2) { (1.0 + osc.odd_even).min(1.0) } else { (1.0 - osc.odd_even).min(1.0) };
    }
    a
}

/// How far partial `k` of an Additive oscillator is from `k` times the note, as a stiff string's
/// is: by `stretch`, up to a piano's bass strings and beyond.
fn stretched(k: usize, stretch: f64) -> f64 {
    k as f64 * (1.0 + 0.02 * stretch * (k * k) as f64).sqrt()
}

/// How many times faster a formant shift reads the cycle.
fn formant_times(formant: f64) -> f64 {
    2f64.powf(2.0 * formant)
}

/// Where a formant shift reads the cycle at `phase`, `times` faster, and the window over it that has
/// it still repeat with the note, as much of it as `window`.
fn formant_read(phase: f64, times: f64, window: f64) -> (f64, f64) {
    ((phase * times).fract(), 1.0 - window + window * (0.5 - 0.5 * (TAU * phase).cos()))
}

/// The arpeggiator: the keys held (each with the key that was pressed for it, a chord's notes
/// sharing one), which step it is on, its own clock while the song doesn't play, and the notes it
/// has sounding until when.
struct Arp {
    held: [(NoteOn, u8); HELD],
    count: usize,
    step: u64,
    clock: f64,
    sounding: [u8; HELD],
    sounding_count: usize,
    until: f64,
    /// The beat of the last step played.
    last_step: f64,
}

impl Arp {
    fn new() -> Self {
        Self { held: [(NoteOn::held(0, 0.0), 0); HELD], count: 0, step: 0, clock: 0.0, sounding: [0; HELD], sounding_count: 0, until: f64::INFINITY, last_step: f64::NEG_INFINITY }
    }

    fn hold(&mut self, note: NoteOn, root: u8) {
        if self.held[..self.count].iter().any(|(h, r)| h.pitch == note.pitch && *r == root) {
            return;
        }
        if self.count == HELD {
            self.held.copy_within(1.., 0);
            self.count -= 1;
        }
        self.held[self.count] = (note, root);
        self.count += 1;
    }

    /// Lets go of every held note the key `root` started (the ones a key holds, not a clip's
    /// timed ones).
    fn unhold(&mut self, root: u8) {
        let mut i = 0;
        while i < self.count {
            if self.held[i].1 == root && self.held[i].0.end.is_infinite() {
                self.held.copy_within(i + 1..self.count, i);
                self.count -= 1;
            } else {
                i += 1;
            }
        }
    }

    /// Forgets the timed notes that have ended by `beat`.
    fn prune(&mut self, beat: f64) {
        let mut i = 0;
        while i < self.count {
            if self.held[i].0.end <= beat {
                self.held.copy_within(i + 1..self.count, i);
                self.count -= 1;
            } else {
                i += 1;
            }
        }
    }
}

pub struct Polysynth {
    rate: f64,
    /// The voices that play, and room for as many as can be fading out after being taken.
    voices: Vec<Voice>,
    counter: u64,
    last: Option<f64>,
    tables: &'static Tables,
    /// Expression per channel; channel 0 applies to every voice, the rest seed new notes.
    channels: [[f64; 4]; 16],
    chorus: Chorus,
    delay: super::delay::Delay,
    reverb: super::reverb::Reverb,
    glides: Glides,
    /// Which oscillators played grains in the last block.
    granular: [bool; poly::OSC_COUNT],
    /// The parameters each note's expressions move (room kept for `ROUTES`, so taking them
    /// allocates nothing).
    routes: Vec<Route>,
    /// Every parameter's range, for the modulation slots to move them by a share of it.
    scales: Vec<ParamScale>,
    /// Playing one note at a time: the keys held, oldest first, so a let-go note goes back to the
    /// last one still held.
    held: [u8; HELD],
    held_count: usize,
    arp: Arp,
    /// The Additive oscillators' drawn table, and the tuning from a scale file.
    drawn: [f32; PARTIALS],
    tuning: Option<Arc<Vec<f64>>>,
    /// Where the voices sound, at the rate they run at (`oversampled` times the output's), and brought
    /// down from it, before the chorus and the effects.
    fast: [[f64; SLICE * oversample::FASTEST]; 2],
    oversampled: usize,
    decimator: Decimator,
    /// How many samples no voice has sounded: silent for as long as the decimator remembers, it rests.
    quiet: usize,
    mix: [[f64; SLICE]; 2],
}

/// An LFO's wave at `phase` (0 to 1), from -1 to 1; a Random one holds `held`.
fn lfo_wave(shape: usize, phase: f64, held: f64) -> f64 {
    match shape {
        0 => (TAU * phase).sin(),
        1 => triangle(phase),
        2 => if phase < 0.5 { 1.0 } else { -1.0 },
        3 => 1.0 - 2.0 * phase,
        _ => held,
    }
}

/// An oscillator's own saturation: none at 0, a soft clip at full.
fn saturate(s: f64, drive: f64) -> f64 {
    if drive <= 0.0 { s } else { s + drive * ((s * 3.0).tanh() * 1.05 - s) }
}

/// How loud what goes into the drive is taken to be: driven, it comes out as loud.
const DRIVEN: f64 = 0.6;

/// The drive before the first filter: a soft clip up to 24 dB into, coming in over its first
/// twentieth, held at the level it went in with. (At one over the root of the gain, full drive came
/// out 6 dB quieter than none.)
///
/// The clip is the mean of it on the way from the sample `before`, as a fold is (see `fold_from`).
fn driven(before: &mut f64, s: f64, drive: f64) -> f64 {
    let gain = 1.0 + 15.0 * drive * drive;
    let x = s * gain;
    let way = x - std::mem::replace(before, x);
    if drive <= 0.0 {
        return s;
    }
    let area = |x: f64| x.abs() + (-2.0 * x.abs()).exp().ln_1p();
    let clipped = if way.abs() < 1e-3 { (x - 0.5 * way).tanh() } else { (area(x) - area(x - way)) / way };
    s + (drive * 20.0).min(1.0) * (clipped * DRIVEN / (DRIVEN * gain).tanh() - s)
}

/// White noise's level at the rate `fast`: as loud in what is heard at any (as ±1 is at twice 48 kHz),
/// spread over however much more there is above.
fn noise_level(fast: f64) -> f64 {
    (fast / 96000.0).sqrt()
}

/// Pink noise, as Paul Kellet has it, three poles on white: where each turns over, in Hz, and its
/// gain below; and how much of the white is left over them.
const PINK: [(f64, f64); 3] = [(35.9, 42.1), (576.0, 8.01), (8590.0, 2.45)];
const PINK_REST: f64 = 0.185;

/// How fast the note, then each oscillator, wanders round its drift, in Hz: none in step.
const WANDERS: [f64; 1 + poly::OSC_COUNT] = [0.3, 0.23, 0.37, 0.29, 0.41];

impl Polysynth {
    pub fn new(sample_rate: f64) -> Self {
        // Made here, not while playing.
        between();
        let scales = crate::model::Device::create("Polysynth", crate::model::Uid(0)).map_or_else(Vec::new, |d| d.params.iter().map(|p| p.scale()).collect());
        let mut drawn = [0f32; PARTIALS];
        for (k, d) in drawn.iter_mut().enumerate() {
            *d = 1.0 / (k + 1) as f32;
        }
        Self {
            rate: sample_rate,
            voices: (0..VOICES + SPARE).map(|_| Voice::new()).collect(),
            counter: 0,
            last: None,
            tables: tables(),
            channels: [[0.0; 4]; 16],
            chorus: Chorus::new(),
            delay: super::delay::Delay::new(sample_rate),
            reverb: super::reverb::Reverb::new(sample_rate),
            glides: Glides::new(),
            granular: [false; poly::OSC_COUNT],
            routes: Vec::with_capacity(ROUTES),
            scales,
            held: [0; HELD],
            held_count: 0,
            arp: Arp::new(),
            drawn,
            tuning: None,
            fast: [[0.0; SLICE * oversample::FASTEST]; 2],
            oversampled: 1,
            decimator: Decimator::default(),
            quiet: usize::MAX,
            mix: [[0.0; SLICE]; 2],
        }
    }

    /// Remembers `key` as the latest held (once), making room by forgetting the oldest.
    fn hold(&mut self, key: u8) {
        self.unhold(key);
        if self.held_count == HELD {
            self.held.copy_within(1.., 0);
            self.held_count -= 1;
        }
        self.held[self.held_count] = key;
        self.held_count += 1;
    }

    fn unhold(&mut self, key: u8) {
        if let Some(i) = self.held[..self.held_count].iter().position(|k| *k == key) {
            self.held.copy_within(i + 1..self.held_count, i);
            self.held_count -= 1;
        }
    }

    /// The last key still held, if any.
    fn last_held(&self) -> Option<u8> {
        (self.held_count > 0).then(|| self.held[self.held_count - 1])
    }

    /// Lets go of the voices the key `root` started (a key's, not a clip's timed ones), or in Mono
    /// and Legato sends the one playing back to the last key still held.
    fn release_key(&mut self, root: u8, params: &[f32], arp: bool) {
        let mode = param(params, poly::VOICES, 0.0).round() as usize;
        if matches!(mode, poly::MONO | poly::LEGATO) && !arp {
            self.unhold(root);
            let back = self.last_held();
            for v in self.voices.iter_mut().filter(|v| v.active && !v.stolen && v.root == root && v.end.is_infinite() && !v.arp) {
                match back {
                    Some(key) => (v.target, v.root) = (key as f64, key),
                    None => v.releasing = true,
                }
            }
            return;
        }
        for v in self.voices.iter_mut().filter(|v| v.active && v.root == root && v.arp == arp && (arp || v.end.is_infinite())) {
            v.releasing = true;
        }
    }

    /// Starts a voice on `pitch` for the key `root`: in Mono and Legato the one playing, started
    /// again or slid into; otherwise a free one, the oldest taken when none is.
    fn start_key(&mut self, pitch: u8, root: u8, note: NoteOn, params: &[f32], arp: bool) {
        self.counter += 1;
        let mode = param(params, poly::VOICES, 0.0).round() as usize;
        let pitch_f = pitch as f64;
        if matches!(mode, poly::MONO | poly::LEGATO) {
            if note.end.is_infinite() && !arp {
                self.hold(root);
            }
            if let Some(v) = self.voices.iter_mut().filter(|v| v.active && !v.stolen).max_by_key(|v| v.age) {
                let slides = mode == poly::LEGATO && !v.releasing;
                (v.target, v.root, v.arp, v.velocity, v.end, v.age, v.releasing, v.channel) = (pitch_f, root, arp, note.velocity as f64, note.end, self.counter, false, note.channel);
                if note.channel > 0 {
                    v.expression = self.channels[note.channel as usize & 15];
                }
                if !slides {
                    if param(params, poly::GLIDE, 0.0) <= 0.5 {
                        v.pitch = pitch_f;
                    }
                    v.amp.start();
                    v.env.start();
                    v.menv.start();
                    (v.noise_fall, v.noise_t) = (1.0, 0.0);
                    v.lfos = [Lfo::default(); poly::LFO_COUNT];
                }
                self.last = Some(pitch_f);
                return;
            }
        }
        // With every voice playing, the oldest (one already let go first) fades out to make room.
        if self.voices.iter().filter(|v| v.active && !v.stolen).count() >= VOICES
            && let Some(v) = self.voices.iter_mut().filter(|v| v.active && !v.stolen).min_by_key(|v| (!v.releasing, v.age))
        {
            v.stolen = true;
            v.fade = 1.0;
        }
        let slot = self.voices.iter().position(|v| !v.active).unwrap_or_else(|| {
            // Every slot busy fading: the one furthest faded.
            self.voices.iter().enumerate().filter(|(_, v)| v.stolen).min_by(|a, b| a.1.fade.total_cmp(&b.1.fade)).map_or(0, |(i, _)| i)
        });
        // Legato slides only from a key still held: a note on its own starts at its pitch.
        let glide = param(params, poly::GLIDE, 0.0) > 0.5 && mode != poly::LEGATO;
        let from = if glide { self.last.unwrap_or(pitch_f) } else { pitch_f };
        let expression = if note.channel > 0 { self.channels[note.channel as usize & 15] } else { [0.0; 4] };
        let v = &mut self.voices[slot];
        let partials = std::mem::take(&mut v.partials);
        let states = std::mem::take(&mut v.states);
        *v = Voice { partials, states, ..Voice::default() };
        for side in v.states.iter_mut().flatten() {
            side.clear();
        }
        (v.active, v.pitch, v.target, v.root, v.arp, v.velocity, v.end, v.age, v.channel, v.expression) = (true, from, pitch_f, root, arp, note.velocity as f64, note.end, self.counter, note.channel, expression);
        v.noise = super::dsp::note_seed(&note) ^ ((root as u32) << 24);
        let mut seed = v.noise;
        v.random = random(&mut seed) * 2.0 - 1.0;
        v.drift = std::array::from_fn(|_| random(&mut seed) * 2.0 - 1.0);
        v.wander = std::array::from_fn(|_| random(&mut seed));
        for o in 0..poly::OSC_COUNT {
            let reset = param(params, poly::osc(o, poly::PHASE), 0.0) >= 0.5;
            for u in 0..UNISON {
                v.phases[o][u] = if reset || u == 0 { 0.0 } else { random(&mut seed) };
                for k in 0..PARTIALS {
                    let angle = if reset { 0.0 } else { TAU * random(&mut seed) };
                    v.partials[(o * UNISON + u) * PARTIALS + k] = [angle.cos(), angle.sin()];
                }
            }
        }
        (v.noise_fall, v.noise_t) = (1.0, 0.0);
        v.amp.start();
        v.env.start();
        v.menv.start();
        self.last = Some(pitch_f);
    }

    /// The keys `note` plays: itself and its chord's notes over it.
    fn chord_keys(note: u8, params: &[f32]) -> impl Iterator<Item = u8> {
        let chord = (param(params, poly::CHORD, 0.0).round() as usize).min(poly::CHORDS.len() - 1);
        std::iter::once(note).chain(poly::CHORD_NOTES[chord].iter().map(move |i| (note as i32 + i).clamp(0, 127) as u8))
    }

    /// The arpeggiator's step `step` among its `count` held notes over `octaves`: which held note,
    /// how many octaves up.
    fn arp_pick(&self, mode: usize, step: u64, octaves: usize, seed: &mut u32) -> (usize, i32) {
        let count = self.arp.count;
        let span = count * octaves;
        let index = match mode {
            1 => span - 1 - (step as usize % span),
            2 => {
                let cycle = (2 * span).saturating_sub(2).max(1);
                let i = step as usize % cycle;
                if i < span { i } else { cycle - i }
            }
            3 => (random(seed) * span as f64) as usize % span,
            _ => step as usize % span,
        };
        // Up, down and up-and-down go by pitch; As Played by the order the keys came.
        let order: Vec<usize> = {
            let mut order: Vec<usize> = (0..count).collect();
            if mode != 4 {
                order.sort_by_key(|i| self.arp.held[*i].0.pitch);
            }
            order
        };
        (order[index % count], (index / count) as i32)
    }
}

impl Instrument for Polysynth {
    fn grains(&self, osc: usize) -> Option<GrainView> {
        if !self.granular.get(osc).copied().unwrap_or(false) {
            return None;
        }
        let playing = || self.voices.iter().filter(move |v| v.active && v.grains[osc].started);
        let newest = playing().max_by_key(|v| v.age)?;
        let mut view = GrainView { grains: [ShownGrain::default(); SHOWN_GRAINS], count: 0, scan: newest.grains[osc].scan as f32 };
        for grain in playing().flat_map(|v| v.grains[osc].shown()).take(SHOWN_GRAINS) {
            view.grains[view.count] = grain;
            view.count += 1;
        }
        Some(view)
    }

    fn note_on(&mut self, note: NoteOn, params: &[f32]) {
        let arp = param(params, poly::ARP, 0.0) >= 0.5;
        if note.is_off() {
            if arp {
                self.arp.unhold(note.pitch);
            }
            self.release_key(note.pitch, params, false);
            return;
        }
        let keys: Vec<u8> = Self::chord_keys(note.pitch, params).collect();
        for key in keys {
            if arp {
                self.arp.hold(NoteOn { pitch: key, ..note }, note.pitch);
            } else {
                self.start_key(key, note.pitch, note, params, false);
            }
        }
    }

    fn express(&mut self, routes: &[Route]) {
        self.routes.clear();
        self.routes.extend(routes.iter().filter(|r| r.param < PARAMS).take(ROUTES));
    }

    fn follow_cycle(&mut self, cycle: &Cycle) {
        // Each partial's level from the drawn table, read at the middle of its column.
        let columns = cycle.length.max(1.0) / PARTIALS as f64;
        for (k, d) in self.drawn.iter_mut().enumerate() {
            *d = crate::model::automation_value(&cycle.points, (k as f64 + 0.5) * columns).unwrap_or(0.0).clamp(0.0, 1.0);
        }
    }

    fn follow_tuning(&mut self, cents: Option<&Arc<Vec<f64>>>) {
        if self.tuning.as_ref().map(Arc::as_ptr) != cents.map(Arc::as_ptr) {
            self.tuning = cents.cloned();
        }
    }

    fn expression(&mut self, e: Expression) {
        let (slot, value) = (expression_slot(e.kind), expression_value(e));
        self.channels[e.channel as usize & 15][slot] = value;
        if e.channel > 0 {
            for v in self.voices.iter_mut().filter(|v| v.active && v.channel == e.channel) {
                v.expression[slot] = value;
            }
        }
    }

    fn release_all(&mut self) {
        self.held_count = 0;
        self.arp.count = 0;
        for v in &mut self.voices {
            v.releasing = true;
        }
    }

    fn release_timed(&mut self) {
        for v in self.voices.iter_mut().filter(|v| v.end.is_finite()) {
            v.releasing = true;
        }
    }

    fn kill_all(&mut self) {
        self.held_count = 0;
        self.arp.count = 0;
        for v in &mut self.voices {
            v.active = false;
        }
    }

    fn render(&mut self, ctx: &Context, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let sr = ctx.sample_rate as f64;
        self.rate = sr;
        // The knobs that move a voice's sound glide from where they were, a stretch of 16 samples at
        // a time (the volume a sample at a time), rather than stepping every block.
        let knobs = self.glides.begin(params, ctx.len);
        self.mix = [[0.0; SLICE]; 2];
        // The arpeggiator steps on the beat, the song's or its own while the song doesn't play:
        // the block is rendered up to each step, so a step falls on its sample.
        let arp_on = param(params, poly::ARP, 0.0) >= 0.5;
        let song = ctx.playing && ctx.beats_per_sample > 0.0;
        let bps = if song { ctx.beats_per_sample } else { crate::model::seconds_to_beats(1.0 / sr, ctx.tempo) };
        let beat0 = if song { ctx.beat } else { self.arp.clock };
        if !arp_on && self.arp.count > 0 {
            self.arp.count = 0;
        }
        if !arp_on || self.arp.sounding_count > 0 && self.arp.count == 0 {
            // Switched off, or nothing held any more: what it was playing lets go.
            if self.arp.sounding_count > 0 && (!arp_on || self.arp.count == 0) {
                for v in self.voices.iter_mut().filter(|v| v.active && v.arp) {
                    v.releasing = true;
                }
                self.arp.sounding_count = 0;
                self.arp.until = f64::INFINITY;
            }
        }
        let mut from = 0;
        while from < ctx.len {
            let mut to = ctx.len;
            if arp_on {
                let step_len = crate::model::note_value(param(params, poly::ARP_RATE, 4.0) as f32, 0.0).max(1e-3);
                let gate = (param(params, poly::ARP_GATE, 50.0) / 100.0).clamp(0.05, 1.0);
                let beat = beat0 + from as f64 * bps;
                self.arp.prune(beat);
                // The sounding notes' gate is up: they let go.
                if beat + 1e-9 >= self.arp.until {
                    for v in self.voices.iter_mut().filter(|v| v.active && v.arp) {
                        v.releasing = true;
                    }
                    self.arp.sounding_count = 0;
                    self.arp.until = f64::INFINITY;
                }
                // The steps are on the grid, so they swing as the Arpeggiator's do.
                let groove = ctx.swing;
                // A step falls here (within two samples of one not played yet): the next note.
                let nearest = groove.snap(beat, step_len);
                if self.arp.count > 0 && (beat - nearest).abs() <= 2.0 * bps && nearest > self.arp.last_step + 0.5 * step_len {
                    let mode = (param(params, poly::ARP_MODE, 0.0).round() as usize).min(poly::ARP_MODES.len() - 1);
                    let octaves = (param(params, poly::ARP_OCTAVES, 1.0).round() as usize).clamp(1, 4);
                    let mut seed = (self.arp.step as u32).wrapping_mul(2654435761) | 1;
                    let picks: Vec<(NoteOn, i32)> = if mode == 5 {
                        self.arp.held[..self.arp.count].iter().map(|(n, _)| (*n, 0)).collect()
                    } else {
                        let (i, octave) = self.arp_pick(mode, self.arp.step, octaves, &mut seed);
                        vec![(self.arp.held[i].0, octave)]
                    };
                    for (note, octave) in picks {
                        let pitch = (note.pitch as i32 + 12 * octave).clamp(0, 127) as u8;
                        self.start_key(pitch, pitch, NoteOn { pitch, end: f64::INFINITY, ..note }, params, true);
                        if self.arp.sounding_count < HELD {
                            self.arp.sounding[self.arp.sounding_count] = pitch;
                            self.arp.sounding_count += 1;
                        }
                    }
                    self.arp.until = super::note_fx::steps_on(nearest, step_len * gate, &groove);
                    self.arp.last_step = nearest;
                    self.arp.step += 1;
                }
                // Up to the next event: the next step (one not played) or the gate's end, a sample
                // on at least.
                let mut next_step = super::note_fx::step_after(beat, step_len, &groove);
                if next_step <= self.arp.last_step + 0.5 * step_len {
                    next_step = super::note_fx::steps_on(next_step, step_len, &groove);
                }
                let next = if self.arp.count > 0 { next_step.min(self.arp.until) } else { self.arp.until };
                if next.is_finite() {
                    let at = ((next - beat) / bps).ceil().max(1.0) as usize;
                    to = (from + at).min(ctx.len);
                }
            }
            self.render_voices(ctx, params, samples, &knobs, from, to, beat0, bps);
            from = to;
        }
        if !song {
            self.arp.clock += ctx.len as f64 * bps;
        }
        let mut voices = std::mem::replace(&mut self.mix, [[0.0; SLICE]; 2]);
        let amount = |i: usize| knobs.at(poly::CHORUS, i, 0.0) / 100.0;
        if amount(0) > 0.0 || amount(ctx.len - 1) > 0.0 {
            self.chorus.run(&mut voices, ctx.len, amount, param(params, poly::CHORUS_RATE, 0.6), sr, ctx.frame);
        }
        let mut block = Block::default();
        for (i, (l, r)) in voices[0].iter().zip(&voices[1]).enumerate().take(ctx.len) {
            block.l[i] = *l as f32;
            block.r[i] = *r as f32;
        }
        // The delay and the reverb, as the Delay and Reverb devices run them, at the settings here.
        let delay_mix = param(params, poly::DELAY_MIX, 0.0) as f32;
        if delay_mix > 0.0 {
            use crate::model::delay as d;
            let mut settings = [0f32; 8];
            settings[d::TIME] = 375.0;
            settings[d::FEEDBACK] = param(params, poly::DELAY_FEEDBACK, 40.0) as f32;
            settings[d::MIX] = delay_mix;
            settings[d::SYNC] = 1.0;
            settings[d::DIVISION] = param(params, poly::DELAY_DIVISION, 3.0) as f32;
            settings[d::MODE] = param(params, poly::DELAY_MODE, 0.0) as f32;
            settings[d::WIDTH] = 100.0;
            super::dsp::Effect::process(&mut self.delay, ctx, &settings, &mut block);
        }
        let reverb_mix = param(params, poly::REVERB_MIX, 0.0) as f32;
        if reverb_mix > 0.0 {
            use crate::model::reverb as r;
            let mut settings = [0f32; 12];
            settings[r::SIZE] = param(params, poly::REVERB_SIZE, 50.0) as f32;
            settings[r::DECAY] = param(params, poly::REVERB_DECAY, 2.5) as f32;
            settings[r::DAMPING] = param(params, poly::REVERB_DAMPING, 40.0) as f32;
            settings[r::MIX] = reverb_mix;
            settings[r::LOW_CUT] = 80.0;
            settings[r::HIGH_CUT] = 12000.0;
            settings[r::WIDTH] = 100.0;
            settings[r::MODULATION] = 30.0;
            settings[r::EARLY] = 30.0;
            settings[r::LENGTH] = 100.0;
            super::dsp::Effect::process(&mut self.reverb, ctx, &settings, &mut block);
        }
        for i in 0..ctx.len {
            out.l[i] += block.l[i];
            out.r[i] += block.r[i];
        }
    }
}

impl Polysynth {
    /// The voices into `self.mix` from sample `from` to `to` of the block.
    #[allow(clippy::too_many_arguments, clippy::needless_range_loop)]
    fn render_voices(&mut self, ctx: &Context, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], knobs: &super::dsp::Glide, from: usize, to: usize, beat0: f64, bps: f64) {
        let sr = self.rate;
        let filters = [(param(params, poly::FILTER, 0.0).round() as usize).min(poly::FILTERS.len() - 1), (param(params, poly::FILTER2, 2.0).round() as usize).min(poly::FILTERS.len() - 1)];
        let series = param(params, poly::ROUTING, 0.0).round() as usize == poly::SERIES;
        let drive_at = |i: usize| (knobs.at(poly::DRIVE, i, 0.0) / 100.0).clamp(0.0, 1.0);
        let routes = super::dsp::Routes::new(&self.routes);
        let driving = drive_at(from) > 0.0 || drive_at(to - 1) > 0.0 || routes.moves(poly::DRIVE);
        let oscs: [Osc; poly::OSC_COUNT] = std::array::from_fn(|o| read_osc(&|i, fallback| param(params, i, fallback), o));
        let noise_on = param(params, poly::NOISE_LEVEL, 0.0) > 0.0;
        let sub_on = param(params, poly::SUB_LEVEL, 0.0) > 0.0;
        let active: usize = (oscs.iter().filter(|o| o.on).count() + noise_on as usize + sub_on as usize).max(1);
        // Oscillators that sound, and those that FM, sync or ring one that does, heard or not.
        let runs: [bool; poly::OSC_COUNT] = std::array::from_fn(|o| oscs[o].on || oscs.iter().enumerate().any(|(x, osc)| x != o && osc.on && osc.mode < poly::SAMPLE && matches!(osc.warp, 1 | 2 | poly::RING) && osc.source == o));
        self.granular = std::array::from_fn(|o| runs[o] && oscs[o].mode == poly::GRANULAR);
        // Every voice runs at twice the output's rate, four times with a warp, drive or saturation,
        // as far as the settings let it, so what they add above its Nyquist frequency is filtered
        // away coming down.
        let warped = oscs.iter().enumerate().any(|(o, osc)| runs[o] && (osc.mode < poly::SAMPLE && osc.warp != 0 || osc.drive > 0.0)) || filters.contains(&poly::LADDER);
        let os = if warped || driving { ctx.oversample } else { ctx.oversample.min(2) };
        let fast = sr * os as f64;
        if os != self.oversampled {
            self.oversampled = os;
            self.decimator.set(os);
            // What moves the voices counts in samples of the rate they run at: from there anew.
            self.voices.iter_mut().for_each(|v| v.begun = false);
        }
        for side in &mut self.fast {
            side[..(to - from) * os].fill(0.0);
        }
        let comb_len = (fast / COMB_LOWEST) as usize + 4;
        let shape_of = |p: &dyn Fn(usize, f64) -> f64, a: usize, h: usize, d: usize, s: usize, r: usize, c: usize, l: usize, defaults: (f64, f64, f64)| {
            EnvShape::new(ms(p(a, defaults.0), sr), p(h, 0.0) / 1000.0 * sr, ms(p(d, defaults.1), sr), p(s, defaults.2) / 100.0, ms(p(r, 300.0), sr), (p(c, 0.0) / 100.0).clamp(-1.0, 1.0), p(l, 0.0) >= 0.5)
        };
        let shapes_of = |p: &dyn Fn(usize, f64) -> f64| {
            (
                EnvShape { release: ms(p(poly::RELEASE, 300.0).max(LEAST_RELEASE), sr), ..shape_of(p, poly::ATTACK, poly::HOLD, poly::DECAY, poly::SUSTAIN, poly::RELEASE, poly::CURVE, poly::LOOP, (5.0, 400.0, 100.0)) },
                shape_of(p, poly::F_ATTACK, poly::F_HOLD, poly::F_DECAY, poly::F_SUSTAIN, poly::F_RELEASE, poly::F_CURVE, poly::F_LOOP, (5.0, 300.0, 0.0)),
                shape_of(p, poly::M_ATTACK, poly::M_HOLD, poly::M_DECAY, poly::M_SUSTAIN, poly::M_RELEASE, poly::M_CURVE, poly::M_LOOP, (5.0, 300.0, 0.0)),
            )
        };
        let unmoved = |i: usize, fallback: f64| param(params, i, fallback);
        let still = shapes_of(&unmoved);
        // The knobs that glide across the block; the rest are where the block has them.
        let glides = |i: usize| (poly::OSC_BASE..PARAMS).contains(&i) && matches!((i - poly::OSC_BASE) % poly::OSC_PARAMS, poly::LEVEL | poly::POSITION | poly::WARP_AMOUNT | poly::PAN | poly::MORPH | poly::FORMANT)
            || matches!(i, poly::VOLUME | poly::CUTOFF | poly::RESONANCE | poly::CUTOFF2 | poly::RESONANCE2 | poly::DRIVE | poly::FILTER_ENV | poly::KEY_TRACK | poly::NOISE_LEVEL | poly::SUB_LEVEL)
            || (poly::MACRO_BASE..poly::MACRO_BASE + poly::MACRO_COUNT).contains(&i);
        let fade_step = 1.0 / (STEAL_FADE * fast);
        let tables = self.tables;
        let sampled: [Option<Arc<Table>>; poly::OSC_COUNT] = std::array::from_fn(|o| {
            let osc = &oscs[o];
            (runs[o] && osc.mode == 1 && (osc.table == poly::SAMPLE_TABLE || osc.table_b == poly::SAMPLE_TABLE)).then(|| samples.get(o).and_then(|b| b.as_ref()).and_then(sample_table)).flatten()
        });
        // How many frames of its sample a Sample oscillator plays each cycle of its note.
        let per_turn: [f64; poly::OSC_COUNT] = std::array::from_fn(|o| samples.get(o).and_then(|b| b.as_ref()).map_or(0.0, |b| b.rate as f64 / midi_hz(oscs[o].root)));
        let halvings: [Option<Arc<SampleMips>>; poly::OSC_COUNT] = std::array::from_fn(|o| {
            let osc = &oscs[o];
            (runs[o] && (osc.mode == poly::SAMPLE || osc.mode == poly::GRANULAR)).then(|| samples.get(o).and_then(|b| b.as_ref()).and_then(sample_mips)).flatten()
        });
        let tuning = (param(params, poly::TUNING, 0.0).round() as usize).min(poly::TUNINGS.len() - 1);
        let root = param(params, poly::TUNING_ROOT, 0.0).round();
        let scale = self.tuning.clone();
        let drawn = self.drawn;
        let tempo = ctx.tempo.max(1.0);
        let global = self.channels[0];
        let macros: [f64; poly::MACRO_COUNT] = std::array::from_fn(|m| knobs.at(poly::MACRO_BASE + m, to - 1, 0.0) / 100.0);
        let mut mod_slots = [(0usize, 0usize, 0f64); poly::MOD_COUNT];
        for (m, slot) in mod_slots.iter_mut().enumerate() {
            *slot = ((param(params, poly::slot(m, poly::MOD_SOURCE), 0.0).round() as usize).min(poly::MOD_SOURCES.len() - 1), param(params, poly::slot(m, poly::MOD_TARGET), 0.0).round() as usize, param(params, poly::slot(m, poly::MOD_AMOUNT), 0.0) / 100.0);
        }
        // The noise: its level and its pinking and colouring at the rate the voices run at.
        let noise_type = param(params, poly::NOISE_TYPE, 0.0).round() as usize;
        let noise_to = (param(params, poly::NOISE_TO, 0.0).round() as usize).min(poly::TO_DIRECT);
        let noise_gain = noise_level(fast);
        let pink: [(f64, f64); 3] = PINK.map(|(hz, gain)| {
            let pole = (-TAU * hz / fast).exp();
            (pole, gain * (1.0 - pole))
        });
        let color_coef = 1.0 - (-TAU * 2000.0 / fast).exp();
        let sub_wave = (param(params, poly::SUB_WAVE, 0.0).round() as usize).min(2);
        let sub_octave = 1.0 + param(params, poly::SUB_OCTAVE, 0.0).round();
        let scales = &self.scales;
        let mix = &mut self.fast;
        let mut sounding = false;
        for v in self.voices.iter_mut().filter(|v| v.active) {
            sounding = true;
            for side in v.states.iter_mut().flatten() {
                if side.comb.len() != comb_len && (filters[0] == poly::COMB || filters[1] == poly::COMB) {
                    // Room for the comb, taken on the audio thread once a voice at each rate.
                    side.comb.clear();
                    side.comb.resize(comb_len, 0.0);
                    side.comb_at = 0;
                }
            }
            let mut i = from;
            while i < to {
                let n = (to - i).min(STRETCH);
                let m = n * os;
                // Where the knobs are by the end of this stretch.
                let at = i + n - 1;
                // How long what moves has to get there: a voice starts where it is.
                let glide = v.begun.then_some(m);
                // The note's expression comes a block at a time: evenly over it, to where it is now.
                let near = if v.begun { n as f64 / (ctx.len - i) as f64 } else { 1.0 };
                for (k, e) in v.expressed.iter_mut().enumerate() {
                    *e += (v.expression[k] + global[k] - *e) * near;
                }
                v.begun = true;
                let bend = v.expressed[0];
                // MPE: pressure 0 to 1, timbre -0.5 to 0.5 around its centre.
                let pressure = v.expressed[1].clamp(0.0, 1.0);
                let timbre = v.expressed[2].clamp(-0.5, 0.5);
                // How far this note's expressions move each parameter.
                let shift = routes.note(pressure, timbre * 2.0, bend);
                // A note lets go within a stretch of its end.
                if beat0 + i as f64 * bps >= v.end {
                    v.releasing = true;
                }
                if v.releasing {
                    v.amp.release();
                    v.env.release();
                    v.menv.release();
                }
                // The envelopes: the filter's and the mod one a stretch on, the amp's in it.
                let shapes = if shift.moved() { shapes_of(&|i, fallback| shift.value(i, param(params, i, fallback))) } else { still };
                let env_level = v.env.advance(&shapes.1, n as f64);
                let menv_level = v.menv.advance(&shapes.2, n as f64);
                // The note's LFOs, a stretch on: each coming in over its delay, a Random one drawing
                // a new value each cycle, synced to a note value or at its rate, following the keys.
                let mut lfo_values = [0f64; poly::LFO_COUNT];
                let (mut lfo_pitch, mut lfo_cut, mut lfo_position, mut tremolo) = (0.0, 0.0, 0.0, 1.0);
                for l in 0..poly::LFO_COUNT {
                    let p = |f: usize, fallback: f64| param(params, poly::lfo(l, f), fallback);
                    if p(poly::LFO_ON, 0.0) < 0.5 {
                        continue;
                    }
                    let sync = p(poly::LFO_SYNC, 0.0).round() as usize;
                    let rate = if sync > 0 { 1.0 / crate::model::beats_to_seconds(crate::model::note_value((sync - 1) as f32, 0.0).max(1e-3), tempo) } else { p(poly::LFO_RATE, 5.0) * 2f64.powf(p(poly::LFO_TRACK, 0.0) / 100.0 * (v.pitch - 60.0) / 12.0) };
                    let lfo = &mut v.lfos[l];
                    let was = lfo.phase;
                    lfo.phase = (lfo.phase + rate * n as f64 / sr).fract();
                    if lfo.phase < was {
                        lfo.held = random(&mut v.noise) * 2.0 - 1.0;
                    }
                    lfo.t += n as f64 / sr;
                    let delay = p(poly::LFO_DELAY, 0.0) / 1000.0;
                    let came_in = if delay > 0.0 { (lfo.t / delay).min(1.0) } else { 1.0 };
                    let value = lfo_wave(p(poly::LFO_SHAPE, 0.0).round() as usize, lfo.phase, lfo.held) * came_in;
                    lfo_values[l] = value;
                    lfo_pitch += value * p(poly::LFO_PITCH, 0.0) / 100.0;
                    lfo_cut += value * p(poly::LFO_CUTOFF, 0.0) / 100.0 * 3.0;
                    lfo_position += value * p(poly::LFO_POSITION, 0.0) / 100.0 * 0.5;
                    tremolo *= 1.0 - p(poly::LFO_LEVEL, 0.0) / 100.0 * (0.5 - 0.5 * value);
                }
                // The modulation slots: each source moving its target by its amount, a share of
                // the target's range (two octaves for a pitch).
                let mut slot_shift = [0f32; PARAMS];
                let (mut pitch_shift, mut osc_pitch) = (0.0, [0f64; poly::OSC_COUNT]);
                let mut any_shift = false;
                for (source, target, amount) in mod_slots.iter().copied() {
                    if source == 0 || amount == 0.0 {
                        continue;
                    }
                    let value = match source {
                        1..=3 => lfo_values[source - 1],
                        4 => env_level,
                        5 => v.amp.level,
                        6 => menv_level,
                        7 => v.velocity,
                        8 => ((v.pitch - 60.0) / 36.0).clamp(-1.0, 1.0),
                        9 => pressure,
                        10 => timbre * 2.0,
                        11 => v.random,
                        s => macros[(s - 12).min(poly::MACRO_COUNT - 1)],
                    };
                    match poly::mod_target(target) {
                        Target::Pitch => pitch_shift += amount * value * PITCH_RANGE,
                        Target::OscPitch(o) => osc_pitch[o] += amount * value * PITCH_RANGE,
                        Target::Param(p) if p < PARAMS => {
                            slot_shift[p] += (amount * value) as f32;
                            any_shift = true;
                        }
                        _ => {}
                    }
                }
                // A parameter for this note: where the knob is, moved by the note's expressions and
                // the modulation slots.
                let value = |i: usize, fallback: f64| {
                    let base = shift.value(i, if glides(i) { knobs.at(i, at, fallback) } else { param(params, i, fallback) });
                    match scales.get(i) {
                        Some(scale) if any_shift && slot_shift[i] != 0.0 => scale.denormalize((scale.normalize(base as f32) + slot_shift[i]).clamp(0.0, 1.0)) as f64,
                        _ => base,
                    }
                };
                // Pan places the whole voice, oscillators and their unison spread together.
                let sensitivity = value(poly::VELOCITY, 70.0) / 100.0;
                let gain = 0.3 * 10f64.powf(value(poly::VOLUME, 0.0) / 20.0) * (1.0 - sensitivity + sensitivity * v.velocity) / (active as f64).sqrt() * tremolo;
                let (pan_l, pan_r) = pan_gains(v.expressed[3]);
                v.gains[0].aim(gain * pan_l, glide);
                v.gains[1].aim(gain * pan_r, glide);
                let resonances = [(value(poly::RESONANCE, 20.0) / 100.0).clamp(0.0, 1.0), (value(poly::RESONANCE2, 0.0) / 100.0).clamp(0.0, 1.0)];
                v.drive.aim((value(poly::DRIVE, 0.0) / 100.0).clamp(0.0, 1.0), glide);
                let oscs: [Osc; poly::OSC_COUNT] = std::array::from_fn(|o| read_osc(&value, o));
                let slide = (-6.9 / ms(value(poly::GLIDE, 0.0), sr)).exp();
                v.pitch = v.target + (v.pitch - v.target) * slide.powi(n as i32);
                // The note drifts from true by its own random amount, wandering slowly round it, and
                // each oscillator by its own from there.
                let drift = value(poly::DRIFT, 0.0) / 100.0 * std::f64::consts::FRAC_1_SQRT_2;
                let drifts: [f64; 1 + poly::OSC_COUNT] = std::array::from_fn(|d| {
                    v.wander[d] = (v.wander[d] + WANDERS[d] * n as f64 / sr).fract();
                    drift * (v.drift[d] + 0.5 * (TAU * v.wander[d]).sin())
                });
                // The filter envelope moves the pitch too, as far as Env Pitch has it.
                let env_pitch = value(poly::ENV_PITCH, 0.0) * env_level;
                // The key in its tuning, bent and moved: what every oscillator plays from.
                let key = poly::tuned(v.pitch, tuning, root, scale.as_deref().map(|s| s.as_slice())) + bend + env_pitch + lfo_pitch + pitch_shift + drifts[0];
                // Played harder, the envelope opens the filters further, as far as Filter Velocity has it.
                let filter_vel = value(poly::FILTER_VEL, 0.0) / 100.0;
                let by_velocity = 1.0 - filter_vel + filter_vel * v.velocity;
                let (env1, track1) = (value(poly::FILTER_ENV, 0.0) / 100.0 * by_velocity, value(poly::KEY_TRACK, 50.0) / 100.0);
                let (env2, track2) = (value(poly::FILTER_ENV2, 0.0) / 100.0 * by_velocity, value(poly::KEY_TRACK2, 0.0) / 100.0);
                let hz = [
                    value(poly::CUTOFF, 2400.0) * 2f64.powf(env1 * env_level * 6.0 + track1 * (v.pitch - 60.0) / 12.0 + lfo_cut),
                    value(poly::CUTOFF2, 20.0) * 2f64.powf(env2 * env_level * 6.0 + track2 * (v.pitch - 60.0) / 12.0),
                ];
                for (f, filter) in v.filters.iter_mut().enumerate() {
                    filter.aim(filters[f], hz[f], resonances[f], fast, glide);
                }
                // The noise: its own decay to its sustain, coloured; and the sub under the note.
                let noise_level = value(poly::NOISE_LEVEL, 0.0) / 100.0 * noise_gain;
                let noise_color = (value(poly::NOISE_COLOR, 0.0) / 100.0).clamp(-1.0, 1.0);
                let noise_fall = (-6.9 / ms(value(poly::NOISE_DECAY, 100.0), fast)).exp();
                let noise_sustain = (value(poly::NOISE_SUSTAIN, 0.0) / 100.0).clamp(0.0, 1.0);
                v.sub_level.aim(value(poly::SUB_LEVEL, 0.0) / 100.0, glide);
                let subs = v.sub_level.at > 0.0 || v.sub_level.step != 0.0;
                let sub_hz = midi_hz(key - 12.0 * sub_octave);
                let sub_level_for = level_for(sub_hz, sr);
                // Each unison voice's cycle of its table; a sampled oscillator's frames a turn of it; an
                // Additive one's partials' turns a sample, and how many of them the rate holds.
                let mut reads = [[Level::default(); UNISON]; poly::OSC_COUNT];
                let mut centers = [0f64; poly::OSC_COUNT];
                let mut turns = [[[0f64; 2]; PARTIALS]; UNISON];
                let mut held = [0usize; UNISON];
                let mut additive_norm = 1.0;
                for (o, osc) in oscs.iter().enumerate() {
                    if !runs[o] {
                        continue;
                    }
                    let note = key + osc.transpose + osc_pitch[o] + drifts[1 + o];
                    centers[o] = midi_hz(note);
                    // Sync raises the synced oscillator's own pitch: the classic sweep.
                    let raise = if osc.warp == 2 { 1.0 + osc.warp_amount.clamp(0.0, 1.0) * 7.0 } else { 1.0 };
                    let formant = if osc.mode == 1 { osc.formant } else { 0.0 };
                    let times = formant_times(formant);
                    // The LFOs move a Classic or Wavetable oscillator's position (a pulse's width).
                    let position = (osc.position + if osc.mode < poly::SAMPLE { lfo_position } else { 0.0 }).clamp(0.0, 1.0);
                    let moving = &mut v.moving[o];
                    for (ramp, to) in [(&mut moving.position, position), (&mut moving.morph, osc.morph), (&mut moving.warp, osc.warp_amount.clamp(0.0, 1.0)), (&mut moving.drive, osc.drive), (&mut moving.times, times), (&mut moving.window, formant)] {
                        ramp.aim(to, glide);
                    }
                    // The unison voices: spread by the width, the middle one (two of an even number)
                    // against the rest by the blend, as loud together as one.
                    let spread = SPREADS[osc.unison - 1];
                    let middle = 2 - osc.unison % 2;
                    let weight = |u: usize| if u < middle { 1.0 } else { osc.blend };
                    let norm = 1.0 / (0..osc.unison).map(|u| weight(u) * weight(u)).sum::<f64>().sqrt().max(1e-6);
                    for (u, (pitch, place)) in spread.iter().enumerate() {
                        let freq = midi_hz(note + pitch * osc.detune) * raise;
                        let (l, r) = pan_gains(osc.pan + place * osc.width);
                        // One switched off runs unheard, for the oscillators it modulates.
                        let level = if osc.on { osc.level * weight(u) * norm } else { 0.0 };
                        let voice = &mut v.unison[o][u];
                        voice.turn.aim(freq / fast, glide);
                        voice.left.aim(l * level, glide);
                        voice.right.aim(r * level, glide);
                        reads[o][u] = level_for(freq * times, sr);
                    }
                    if osc.mode == poly::ADDITIVE {
                        let mut energy = 0.0;
                        for k in 1..=osc.harmonics {
                            let level = partial_level(osc, &drawn, k);
                            energy += level * level;
                            v.levels[o][k - 1].aim(level, glide);
                        }
                        additive_norm = 0.8 / energy.sqrt().max(1e-6);
                        for u in 0..osc.unison {
                            let turn = v.unison[o][u].turn.at + v.unison[o][u].turn.step * m as f64;
                            // Those past what the rate holds wait as they are for the pitch to come down.
                            held[u] = (1..=osc.harmonics).take_while(|k| turn * stretched(*k, osc.stretch) < 0.45).count();
                            for k in 1..=held[u] {
                                let w = TAU * turn * stretched(k, osc.stretch);
                                turns[u][k - 1] = [w.cos(), w.sin()];
                            }
                        }
                    }
                }
                for j in 0..m {
                    let a = v.amp.advance(&shapes.0, 1.0 / os as f64);
                    // What goes into each filter and straight out, each side.
                    let (mut in1, mut in2, mut direct) = ([0f64; 2], [0f64; 2], [0f64; 2]);
                    let mut send = |to: usize, l: f64, r: f64| match to {
                        poly::TO_FILTER1 => {
                            in1[0] += l;
                            in1[1] += r;
                        }
                        poly::TO_FILTER2 => {
                            in2[0] += l;
                            in2[1] += r;
                        }
                        poly::TO_BOTH => {
                            in1[0] += l;
                            in1[1] += r;
                            in2[0] += l;
                            in2[1] += r;
                        }
                        _ => {
                            direct[0] += l;
                            direct[1] += r;
                        }
                    };
                    // Which oscillators' cycles end before the next sample, and how much of the way
                    // to it is left then: one synced to them begins again between the two.
                    let ends: [Option<f64>; poly::OSC_COUNT] = std::array::from_fn(|o| match oscs[o].mode {
                        _ if !runs[o] => None,
                        0 | 1 => {
                            let turn = v.unison[o][0].turn;
                            let past = v.phases[o][0] + turn.at + turn.step - 1.0;
                            (past >= 0.0).then(|| (past / (turn.at + turn.step)).min(1.0))
                        }
                        poly::SAMPLE => v.looped[o].then_some(0.0),
                        _ => None,
                    });
                    for (o, osc) in oscs.iter().enumerate() {
                        if !runs[o] {
                            continue;
                        }
                        let moving = &mut v.moving[o];
                        let (position, drive) = (moving.position.next(), moving.drive.next());
                        let (mut l, mut r) = (0f64, 0f64);
                        let mut first = 0f64;
                        match osc.mode {
                            poly::SAMPLE => {
                                let Some(Some(buffer)) = samples.get(o) else { continue };
                                let len = buffer.left.len();
                                if len < 2 {
                                    continue;
                                }
                                v.looped[o] = false;
                                let start = osc.position.clamp(0.0, 0.99) * len as f64;
                                for u in 0..osc.unison {
                                    let voice = &mut v.unison[o][u];
                                    let (turn, gl, gr) = (voice.turn.next(), voice.left.next(), voice.right.next());
                                    let pos = &mut v.positions[o][u];
                                    if *pos < start {
                                        *pos = start;
                                    }
                                    if *pos >= (len - 1) as f64 {
                                        if osc.looping {
                                            *pos = start + (*pos - start) % ((len - 1) as f64 - start).max(1.0);
                                            v.looped[o] |= u == 0;
                                        } else {
                                            continue;
                                        }
                                    }
                                    let step = turn * per_turn[o];
                                    let (sl, sr2) = match &halvings[o] {
                                        Some(h) => h.read(*pos, step),
                                        None => read_frames(&buffer.left, &buffer.right, *pos),
                                    };
                                    *pos += step;
                                    if u == 0 {
                                        first = (sl + sr2) * 0.5;
                                    }
                                    l += saturate(sl, drive) * gl;
                                    r += saturate(sr2, drive) * gr;
                                }
                            }
                            poly::GRANULAR => {
                                let Some(Some(buffer)) = samples.get(o) else { continue };
                                let ratio = centers[o] / midi_hz(osc.root);
                                let (gl, gr) = pan_gains(osc.pan);
                                let (sl, sr2) = v.grains[o].next(buffer, halvings[o].as_deref(), osc.grain, ratio, position, osc.unison, osc.detune, fast, &mut v.noise);
                                first = (sl + sr2) * 0.5;
                                let level = if osc.on { osc.level } else { 0.0 };
                                l += saturate(sl, drive) * gl * level;
                                r += saturate(sr2, drive) * gr * level;
                            }
                            poly::ADDITIVE => {
                                // Each partial a phasor turning its own way, the sines summed.
                                let mut levels = [0f64; PARTIALS];
                                for (level, ramp) in levels.iter_mut().zip(&mut v.levels[o]).take(osc.harmonics) {
                                    *level = ramp.next();
                                }
                                for u in 0..osc.unison {
                                    let voice = &mut v.unison[o][u];
                                    let (gl, gr) = (voice.left.next(), voice.right.next());
                                    voice.turn.next();
                                    let base = (o * UNISON + u) * PARTIALS;
                                    let mut s = 0.0;
                                    for (z, ([c, sn], level)) in v.partials[base..].iter_mut().zip(turns[u].iter().zip(&levels)).take(held[u]) {
                                        *z = [z[0] * c - z[1] * sn, z[0] * sn + z[1] * c];
                                        s += z[1] * level;
                                    }
                                    let s = saturate(s * additive_norm, drive);
                                    if u == 0 {
                                        first = s;
                                    }
                                    l += s * gl;
                                    r += s * gr;
                                }
                            }
                            _ => {
                                let (amount, morph) = (moving.warp.next(), moving.morph.next());
                                let (times, window) = (moving.times.next(), moving.window.next());
                                let by = v.outputs[osc.source];
                                // Its own output pushes it by the mean of its last two samples: by the
                                // last alone, from a push of about a radian it jumped back and forth
                                // every sample.
                                let fm = if osc.source == o { 0.5 * (by[0] + by[1]) } else { by[0] };
                                let ended = if osc.source == o { None } else { ends[osc.source].filter(|_| osc.warp == 2) };
                                for u in 0..osc.unison {
                                    let voice = &mut v.unison[o][u];
                                    let (turn, gl, gr) = (voice.turn.next(), voice.left.next(), voice.right.next());
                                    let level = reads[o][u];
                                    let phase = v.phases[o][u];
                                    let wave = |phase: f64| match (osc.mode, osc.wave) {
                                        (1, _) => {
                                            // A formant shift reads the cycle faster under a window that
                                            // repeats with the note, so the note stays.
                                            let (read, window) = if window > 0.0 { formant_read(phase, times, window) } else { (phase, 1.0) };
                                            let from = |table: usize| tables.wavetable(table, sampled[o].as_deref(), position, level, read);
                                            let a = from(osc.table);
                                            (if morph > 0.0 { a + (from(osc.table_b) - a) * morph } else { a }) * window
                                        }
                                        (_, 4) => tables.pulse(position, level, phase),
                                        (_, w) => tables.classic[w.min(3)].level(0, level, phase),
                                    };
                                    let mut s = if osc.mode == 0 && osc.wave == 5 {
                                        (random(&mut v.noise) * 2.0 - 1.0) * noise_gain
                                    } else {
                                        wave(match osc.warp {
                                            1 => (phase + fm * amount * 2.0).rem_euclid(1.0),
                                            4 => phase_bend(phase, amount),
                                            _ => phase,
                                        })
                                    };
                                    let mut on = phase + turn;
                                    // Where a synced cycle, or one read faster than its note, begins again
                                    // the wave steps: rounded over the samples either side of it.
                                    let step = match ended {
                                        Some(past) => {
                                            on = past * turn;
                                            Some((past, wave((phase + (1.0 - past) * turn).fract())))
                                        }
                                        None if on >= 1.0 && window > 0.0 && !matches!(osc.warp, 1 | 3 | 5) => Some((((on - 1.0) / turn).min(1.0), wave(1.0 - 1e-9))),
                                        None => None,
                                    };
                                    s += std::mem::take(&mut v.rounding[o][u]);
                                    if let Some((past, left)) = step {
                                        let height = wave(0.0) - left;
                                        s += 0.5 * height * past * past;
                                        v.rounding[o][u] = -0.5 * height * (1.0 - past) * (1.0 - past);
                                    }
                                    v.phases[o][u] = on.fract();
                                    s = match osc.warp {
                                        3 => {
                                            let into = s * (1.0 + amount * 8.0);
                                            fold_from(std::mem::replace(&mut v.folded[o][u], into), into)
                                        }
                                        5 => crush(s, amount),
                                        // Ring: multiplied by its source, as much as the amount.
                                        poly::RING => s * (1.0 - amount + amount * fm),
                                        _ => s,
                                    };
                                    s = saturate(s, drive);
                                    if u == 0 {
                                        first = s;
                                    }
                                    l += s * gl;
                                    r += s * gr;
                                }
                            }
                        }
                        v.outputs[o] = [first, v.outputs[o][0]];
                        if osc.on {
                            send(osc.to, l, r);
                        }
                    }
                    if noise_level > 0.0 {
                        let white = random(&mut v.noise) * 2.0 - 1.0;
                        let x = if noise_type == 1 {
                            let mut sum = white * PINK_REST;
                            for (state, (pole, gain)) in v.pink.iter_mut().zip(&pink) {
                                *state = *state * pole + white * gain;
                                sum += *state;
                            }
                            sum * 0.25
                        } else {
                            white
                        };
                        // Coloured: toward its lows below zero, its highs above.
                        v.color += (x - v.color) * color_coef;
                        let x = if noise_color < 0.0 { x + (v.color - x) * -noise_color } else { x + (x - v.color) * noise_color };
                        // Its own envelope: in over a millisecond, down to its sustain over its decay.
                        v.noise_t += 1.0;
                        let onset = (v.noise_t / (0.001 * fast)).min(1.0);
                        v.noise_fall *= noise_fall;
                        let env = onset * (noise_sustain + (1.0 - noise_sustain) * v.noise_fall);
                        let s = x * noise_level * env;
                        send(noise_to, s, s);
                    }
                    if subs {
                        let s = match sub_wave {
                            1 => tables.classic[1].level(0, sub_level_for, v.sub_phase),
                            2 => tables.classic[3].level(0, sub_level_for, v.sub_phase),
                            _ => (TAU * v.sub_phase).sin(),
                        } * v.sub_level.next();
                        v.sub_phase = (v.sub_phase + sub_hz / fast).fract();
                        send(poly::TO_FILTER1, s, s);
                    }
                    let drive = v.drive.next();
                    // The filters: the first into the second in series, or side by side.
                    let tuned = [v.filters[0].next(), v.filters[1].next()];
                    if v.stolen {
                        v.fade = (v.fade - fade_step).max(0.0);
                    }
                    let level = if v.stolen { a * v.fade } else { a };
                    for side in 0..2 {
                        let f1 = v.states[0][side].run(driven(&mut v.driven[side], in1[side], drive), &tuned[0]);
                        let f2 = v.states[1][side].run(in2[side] + if series { f1 } else { 0.0 }, &tuned[1]);
                        let out = f2 + direct[side] + if series { 0.0 } else { f1 };
                        mix[side][(i - from) * os + j] += out * level * v.gains[side].next();
                    }
                }
                i += n;
            }
            if v.amp.stage == 0 || (v.stolen && v.fade <= 0.0) {
                v.active = false;
            }
        }
        // Down from the rate the voices run at, for as long after the last as the lowpass rings.
        self.quiet = if sounding { 0 } else { self.quiet.saturating_add(to - from) };
        if self.quiet < 4 * oversample::DELAY {
            let ([fast_l, fast_r], [left, right]) = (&self.fast, &mut self.mix);
            let n = (to - from) * os;
            self.decimator.run([&fast_l[..n], &fast_r[..n]], [&mut left[from..to], &mut right[from..to]]);
        }
    }
}

/// Room for the chorus's longest delay at the highest sample rate, a power of two.
const CHORUS_LINE: usize = 4096;

/// A stereo chorus after the voices, as on a Juno: each side through a short delay swept by one
/// slow triangle, the two sides in opposite directions, mixed with what went in. Only what is above
/// the lows goes through it, so the bass stays in the middle and in mono.
struct Chorus {
    lines: [Vec<f64>; 2],
    at: usize,
    lows: [f64; 2],
}

impl Chorus {
    fn new() -> Self {
        Self { lines: [vec![0.0; CHORUS_LINE], vec![0.0; CHORUS_LINE]], at: 0, lows: [0.0; 2] }
    }

    /// Its sweep is where the renderer's frames have it at the rate, so every copy sweeps alike
    /// (a change of rate jumps it).
    fn run(&mut self, block: &mut [[f64; SLICE]; 2], len: usize, amount: impl Fn(usize) -> f64, rate: f64, sr: f64, frame: u64) {
        let lows = 1.0 - (-TAU * 180.0 / sr).exp();
        // From 4 to 8 ms, the sides crossing in the middle.
        let (middle, depth) = ((0.006 * sr).min(CHORUS_LINE as f64 / 3.0), (0.002 * sr).min(CHORUS_LINE as f64 / 6.0));
        for i in 0..len {
            let amount = amount(i);
            let gain = 1.0 / (1.0 + amount * amount).sqrt();
            let lfo = ((frame + i as u64) as f64 * rate / sr).fract();
            let sweep = 1.0 - 4.0 * (lfo - 0.5).abs();
            let [left, right] = &mut *block;
            for (side, x) in [&mut left[i], &mut right[i]].into_iter().enumerate() {
                self.lows[side] += (*x - self.lows[side]) * lows;
                let high = *x - self.lows[side];
                let line = &mut self.lines[side];
                line[self.at] = high;
                let delay = middle + depth * if side == 0 { sweep } else { -sweep };
                let pos = (self.at + CHORUS_LINE) as f64 - delay;
                let back = pos as usize;
                let frac = pos - back as f64;
                let at = |k: usize| line[(back + k) % CHORUS_LINE];
                *x = self.lows[side] + (high + hermite(at(CHORUS_LINE - 1), at(0), at(1), at(2), frac) * amount) * gain;
            }
            self.at = (self.at + 1) % CHORUS_LINE;
        }
    }
}

fn pan_gains(pan: f64) -> (f64, f64) {
    let a = (pan.clamp(-1.0, 1.0) + 1.0) * PI / 4.0;
    (a.cos() * std::f64::consts::SQRT_2, a.sin() * std::f64::consts::SQRT_2)
}

fn ms(ms: f64, sample_rate: f64) -> f64 {
    (ms / 1000.0 * sample_rate).max(1.0)
}


/// The cycle a picture of a wave reads: its first harmonics, drawn smooth.
const PICTURE: Level = Level { mip: 2, fuller: 0.0 };

/// A Polysynth's oscillators as their pictures draw them: each one's cycle as its warp makes it.
pub struct Picture<'a> {
    oscs: [Osc; poly::OSC_COUNT],
    /// Each oscillator's table from its sample, when it has built one.
    tables: [Option<&'a Table>; poly::OSC_COUNT],
    /// The Additive oscillators' drawn partials.
    drawn: [f32; PARTIALS],
}

impl<'a> Picture<'a> {
    /// From the synth's parameter values, each oscillator's table built from its sample (if any)
    /// and the drawn partials (the device's cycle).
    pub fn new(params: &[f32], sampled: [Option<&'a Table>; poly::OSC_COUNT], cycle: Option<&Cycle>) -> Self {
        let oscs: [Osc; poly::OSC_COUNT] = std::array::from_fn(|o| read_osc(&|i, fallback| param(params, i, fallback), o));
        let mut drawn = [0f32; PARTIALS];
        for (k, d) in drawn.iter_mut().enumerate() {
            *d = match cycle {
                Some(c) => crate::model::automation_value(&c.points, (k as f64 + 0.5) * c.length.max(1.0) / PARTIALS as f64).unwrap_or(0.0).clamp(0.0, 1.0),
                None => 1.0 / (k + 1) as f32,
            };
        }
        Self { oscs, tables: sampled, drawn }
    }

    /// Oscillator `o`'s plain wave at `phase` (its table at `position`, morphed toward its
    /// second and shifted as its formant has it; an Additive one's partials summed), or None for
    /// one playing a sample.
    fn plain(&self, o: usize, phase: f64, position: f64) -> Option<f64> {
        let tables = tables();
        let osc = &self.oscs[o];
        Some(match (osc.mode, osc.wave) {
            (1, _) => {
                let (read, window) = if osc.formant > 0.0 { formant_read(phase, formant_times(osc.formant), osc.formant) } else { (phase, 1.0) };
                let from = |table: usize| tables.wavetable(table, self.tables[o], position, PICTURE, read);
                let a = from(osc.table);
                (a + (from(osc.table_b) - a) * osc.morph) * window
            }
            (poly::ADDITIVE, _) => {
                let levels: Vec<f64> = (1..=osc.harmonics).map(|k| partial_level(osc, &self.drawn, k)).collect();
                let norm = 0.8 / levels.iter().map(|a| a * a).sum::<f64>().sqrt().max(1e-6);
                levels.iter().enumerate().map(|(k, a)| a * (TAU * (k + 1) as f64 * phase).sin()).sum::<f64>() * norm
            }
            (0, 5) => (((phase * 4096.0).floor() * 12.9898).sin() * 43758.545).rem_euclid(1.0) * 2.0 - 1.0,
            (0, 4) => tables.pulse(position, PICTURE, phase),
            (0, w) => tables.classic[w.min(3)].sample(0.0, PICTURE, phase),
            _ => return None,
        })
    }

    /// Oscillator `o`'s wave at `phase` as its own warp reshapes it, without another oscillator's
    /// part in it: Bend on where it reads, Fold and Crush on what it reads.
    fn shaped(&self, o: usize, phase: f64, position: f64) -> Option<f64> {
        let osc = &self.oscs[o];
        let read = if osc.warp == 4 { phase_bend(phase, osc.warp_amount) } else { phase };
        let s = self.plain(o, read, position)?;
        Some(match osc.warp {
            3 => fold(s * (1.0 + osc.warp_amount * 8.0)),
            5 => crush(s, osc.warp_amount),
            _ => s,
        })
    }

    /// The other oscillator warping `o` (FM's or Sync's source), when there is one with a wave, and
    /// its frequency against `o`'s.
    fn source(&self, o: usize) -> Option<(usize, f64)> {
        let osc = &self.oscs[o];
        let src = osc.source;
        (matches!(osc.warp, 1 | 2 | poly::RING) && src != o && self.oscs[src].mode < poly::SAMPLE).then(|| (src, 2f64.powf((self.oscs[src].transpose - osc.transpose) / 12.0)))
    }

    /// What `o` sounds over its picture, `points` across, its table at `position`: a cycle of it, or
    /// for Sync a cycle of the oscillator restarting it. FM reads it where its source (at its pitch
    /// against this one's) pushes it, or where its own last sample does when it is its own source;
    /// Sync plays it raised as Sync raises it, starting again each time the source's cycle does;
    /// Ring multiplies it by its source.
    pub fn cycle(&self, o: usize, position: f64, points: usize) -> Vec<f32> {
        let osc = &self.oscs[o];
        let amount = osc.warp_amount;
        let at = |i: usize| i as f64 / points as f64;
        let plain = |phase: f64| self.plain(o, phase, position).unwrap_or(0.0);
        match (osc.warp, self.source(o)) {
            (1, Some((src, ratio))) => (0..points)
                .map(|i| {
                    let push = self.shaped(src, (at(i) * ratio).fract(), self.oscs[src].position).unwrap_or(0.0);
                    plain((at(i) + push * amount * 2.0).rem_euclid(1.0)) as f32
                })
                .collect(),
            (1, None) if osc.source == o => {
                // Its own last sample pushing it: a few cycles in, so it has settled.
                let mut last = 0.0;
                let mut out = vec![0f32; points];
                for lap in 0..4 {
                    for (i, v) in out.iter_mut().enumerate() {
                        last = plain((at(i) + last * amount * 2.0).rem_euclid(1.0));
                        if lap == 3 {
                            *v = last as f32;
                        }
                    }
                }
                out
            }
            (2, Some((_, ratio))) => {
                let raised = (1.0 + amount * 7.0) / ratio;
                (0..points).map(|i| plain((at(i) * raised).fract()) as f32).collect()
            }
            (poly::RING, Some((src, ratio))) => (0..points)
                .map(|i| {
                    let by = self.shaped(src, (at(i) * ratio).fract(), self.oscs[src].position).unwrap_or(0.0);
                    (plain(at(i)) * (1.0 - amount + amount * by)) as f32
                })
                .collect(),
            _ => (0..points).map(|i| self.shaped(o, at(i), position).unwrap_or(0.0) as f32).collect(),
        }
    }

    /// Whether `o`'s picture is a cycle of another oscillator (Sync's source), and which.
    pub fn synced_to(&self, o: usize) -> Option<usize> {
        (self.oscs[o].warp == 2).then(|| self.source(o)).flatten().map(|(src, _)| src)
    }

    /// `o`'s table as `rows` cycles from its start to its end, each as its warp makes it.
    pub fn frames(&self, o: usize, rows: usize, points: usize) -> Vec<Vec<f32>> {
        (0..rows).map(|r| self.cycle(o, if rows > 1 { r as f64 / (rows - 1) as f64 } else { 0.0 }, points)).collect()
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = crate::model::Device::create("Polysynth", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    fn play(params: &[f32], samples: &[Option<Arc<AudioBuffer>>], pitch: u8, seconds: f32) -> (Vec<f32>, Vec<f32>) {
        let mut synth = Polysynth::new(48000.0);
        synth.note_on(NoteOn::held(pitch, 0.9), params);
        let rate = 48000.0;
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for frame in 0..(seconds * rate / super::super::dsp::SLICE as f32) as u64 {
            let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: super::super::dsp::SLICE, tempo: 120.0, playing: true, frame: frame * super::super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, params, samples, &mut block);
            l.extend_from_slice(&block.l);
            r.extend_from_slice(&block.r);
        }
        (l, r)
    }

    /// `notes` (each at a time in seconds) played for `seconds`, the left side.
    fn play_notes(params: &[f32], notes: &[(f32, NoteOn)], seconds: f32) -> Vec<f32> {
        play_swung(params, notes, seconds, crate::model::Groove::default())
    }

    fn play_swung(params: &[f32], notes: &[(f32, NoteOn)], seconds: f32, swing: crate::model::Groove) -> Vec<f32> {
        let mut synth = Polysynth::new(48000.0);
        let rate = 48000.0;
        let mut out = Vec::new();
        let slice = super::super::dsp::SLICE;
        for frame in 0..(seconds * rate / slice as f32) as u64 {
            let (from, to) = (frame as f32 * slice as f32 / rate, (frame + 1) as f32 * slice as f32 / rate);
            for (_, note) in notes.iter().filter(|(t, _)| *t >= from && *t < to) {
                synth.note_on(*note, params);
            }
            let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: slice, tempo: 120.0, playing: true, frame: frame * slice as u64, scale: 0, swing, oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        out
    }

    fn pitch_of(signal: &[f32]) -> f32 {
        let body = &signal[signal.len() / 4..];
        body.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f32 * 48000.0 / body.len() as f32
    }

    /// The pitch of `signal` from its first rising zero crossing to its last, between samples.
    fn fine_pitch(signal: &[f32]) -> f32 {
        // Past the first eighth: a note's onset ripples about zero before it is up.
        let signal = &signal[signal.len() / 8..];
        let crossings: Vec<f32> = signal.windows(2).enumerate().filter(|(_, w)| w[0] <= 0.0 && w[1] > 0.0).map(|(i, w)| i as f32 + w[0] / (w[0] - w[1])).collect();
        if crossings.len() < 2 {
            return 0.0;
        }
        (crossings.len() - 1) as f32 * 48000.0 / (crossings[crossings.len() - 1] - crossings[0])
    }

    fn rms(signal: &[f32]) -> f32 {
        (signal.iter().map(|x| x * x).sum::<f32>() / signal.len() as f32).sqrt()
    }

    /// The amplitude of `hz` in `signal`.
    fn level_at(signal: &[f32], hz: f32) -> f32 {
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for (i, v) in signal.iter().enumerate() {
            let a = std::f64::consts::TAU * hz as f64 * i as f64 / 48000.0;
            re += *v as f64 * a.cos();
            im += *v as f64 * a.sin();
        }
        ((re * re + im * im).sqrt() * 2.0 / signal.len() as f64) as f32
    }

    fn correlation(l: &[f32], r: &[f32]) -> f32 {
        let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (*x * *y) as f64).sum::<f64>();
        (dot(l, r) / (dot(l, l) * dot(r, r)).sqrt().max(1e-12)) as f32
    }

    #[test]
    fn waves_mixed_or_morphed_add_up_rather_than_cancel() {
        let open = [(poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0)];
        let fundamental = |edits: &[(usize, f32)]| {
            let mut all = open.to_vec();
            all.extend_from_slice(edits);
            let (l, _) = play(&values(&all), &[], 57, 0.5);
            level_at(&l[12000..], 220.0)
        };
        let saw = fundamental(&[(poly::osc(0, poly::WAVE), 2.0)]);
        let both = fundamental(&[(poly::osc(0, poly::WAVE), 2.0), (poly::osc(1, poly::ON), 1.0), (poly::osc(1, poly::WAVE), 3.0)]);
        assert!(both > saw * 1.2, "a square on the saw's note adds to its fundamental: {both} against {saw}");
        for wave in [1.0, 3.0] {
            let other = fundamental(&[(poly::osc(0, poly::WAVE), wave)]);
            let mixed = fundamental(&[(poly::osc(0, poly::WAVE), 0.0), (poly::osc(1, poly::ON), 1.0), (poly::osc(1, poly::WAVE), wave)]);
            assert!(mixed > other, "a sine adds to wave {wave}'s fundamental: {mixed} against {other}");
        }
        // Along the basic table, halfway from the saw to the square keeps the fundamental.
        let table = |position: f32| fundamental(&[(poly::osc(0, poly::MODE), 1.0), (poly::osc(0, poly::TABLE), 0.0), (poly::osc(0, poly::POSITION), position)]);
        assert!(table(83.3) > table(66.7) * 0.95, "{} against {}", table(83.3), table(66.7));
    }

    #[test]
    fn the_chorus_spreads_the_voices_and_keeps_the_bass_in_the_middle() {
        let chorus = |amount: f32, wave: f32, pitch: u8| play(&values(&[(poly::CHORUS, amount), (poly::osc(0, poly::WAVE), wave), (poly::CUTOFF, 20000.0)]), &[], pitch, 0.6);
        let (l, r) = chorus(0.0, 2.0, 60);
        assert_eq!(l, r, "one voice without chorus is in the middle");
        let (l, r) = chorus(70.0, 2.0, 60);
        let c = correlation(&l[4800..], &r[4800..]);
        assert!(c < 0.9, "with the chorus the sides differ: {c}");
        assert!(l.iter().chain(&r).all(|x| x.is_finite() && x.abs() < 1.0));
        let (l, r) = chorus(70.0, 0.0, 28);
        let c = correlation(&l[4800..], &r[4800..]);
        assert!(c > 0.95, "a low sine stays in the middle: {c}");
    }

    #[test]
    fn oscillators_play_in_tune_in_every_mode() {
        let sine = values(&[(poly::osc(0, poly::WAVE), 0.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0)]);
        let (l, r) = play(&sine, &[], 69, 0.5);
        assert!((pitch_of(&l) - 440.0).abs() < 3.0, "{}", pitch_of(&l));
        assert!(l.iter().chain(&r).all(|x| x.is_finite()) && rms(&l) > 0.02);
        let up = values(&[(poly::osc(0, poly::WAVE), 0.0), (poly::osc(0, poly::OCTAVE), 1.0), (poly::CUTOFF, 20000.0)]);
        assert!((pitch_of(&play(&up, &[], 69, 0.5).0) - 880.0).abs() < 5.0);
        let n = 48000;
        let tone: Vec<f32> = (0..n).map(|i| (TAU * 220.0 * i as f32 / 48000.0).sin() * 0.8).collect();
        let buffer = Some(Arc::new(AudioBuffer::new(48000, tone.clone(), tone)));
        let sampler = values(&[(poly::osc(0, poly::MODE), 2.0), (poly::osc(0, poly::ROOT), 57.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0)]);
        let (l, _) = play(&sampler, &[buffer.clone(), None, None], 69, 0.4);
        assert!((pitch_of(&l) - 440.0).abs() < 4.0, "sample at {}", pitch_of(&l));
        let silent = play(&sampler, &[None, None, None], 69, 0.2).0;
        assert!(rms(&silent) < 1e-6);
        let table = values(&[(poly::osc(0, poly::MODE), 1.0), (poly::osc(0, poly::TABLE), 3.0), (poly::osc(0, poly::POSITION), 70.0)]);
        assert!(rms(&play(&table, &[], 48, 0.3).0) > 0.01);
        let single = rms(&play(&values(&[]), &[], 60, 0.5).0);
        let wide = play(&values(&[(poly::osc(0, poly::UNISON), 5.0), (poly::osc(0, poly::DETUNE), 30.0)]), &[], 60, 0.5);
        let ratio = rms(&wide.0) / single;
        assert!(ratio > 0.5 && ratio < 2.0, "{ratio}");
        assert!(wide.0.iter().zip(&wide.1).any(|(a, b)| (a - b).abs() > 1e-3), "unison should spread in stereo");
    }

    #[test]
    fn unison_reaches_every_voice_and_blend_sets_the_middle_ones_against_the_rest() {
        // How loud each of `count` voices is against the loudest, from the lowest: sines from a
        // semitone under the note to one over it, 7 Hz or more apart.
        let voices = |count: usize, blend: f32| -> Vec<f32> {
            let osc = |field: usize, v: f32| (poly::osc(0, field), v);
            let params = values(&[osc(poly::WAVE, 0.0), osc(poly::UNISON, count as f32), osc(poly::DETUNE, 100.0), osc(poly::WIDTH, 0.0), osc(poly::BLEND, blend), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0)]);
            let (l, _) = play(&params, &[], 81, 2.5);
            let mut pitches: Vec<f64> = SPREADS[count - 1].iter().map(|(pitch, _)| *pitch).collect();
            pitches.sort_by(f64::total_cmp);
            let levels: Vec<f32> = pitches.iter().map(|p| level_at(&l[24000..], midi_hz(81.0 + p) as f32)).collect();
            let loudest = levels.iter().cloned().fold(1e-9, f32::max);
            levels.iter().map(|v| v / loudest).collect()
        };
        // The knob stopped at five of the eight there are.
        let all = voices(poly::MOST_UNISON, 100.0);
        assert!(all.iter().all(|v| *v > 0.85), "as loud as each other: {all:?}");
        // An even number has two in the middle; it had none, and Blend did nothing until it
        // silenced them all at 0.
        for (count, middle) in [(8, 3..=4), (7, 3..=3), (4, 1..=2)] {
            for blend in [50.0, 0.0] {
                let levels = voices(count, blend);
                for (u, v) in levels.iter().enumerate() {
                    let want = if middle.contains(&u) { 1.0 } else { blend / 100.0 };
                    assert!((v - want).abs() < 0.12, "voice {u} of {count} at Blend {blend}: {levels:?}");
                }
            }
        }
    }

    #[test]
    fn wavetables_from_samples_follow_the_sound_and_play_in_tune() {
        let rate = 48000;
        let morph: Vec<f32> = (0..rate)
            .map(|i| {
                let t = i as f32 / rate as f32;
                let p = (220.0 * t).fract();
                ((TAU * p).sin() * (1.0 - t) + (2.0 * p - 1.0) * t) * 0.8
            })
            .collect();
        let detected = period(&morph, rate as u32).expect("a steady pitch");
        assert!(detected.abs_diff(218) <= 1, "48000 / 220 = 218 samples: {detected}");
        assert_eq!(period(&vec![0.0; 9000], rate as u32), None, "silence has no pitch");
        let buffer = Arc::new(AudioBuffer::new(rate as u32, morph.clone(), morph));
        let table = ensure_sample_table(&buffer);
        assert!(Arc::ptr_eq(&table, &sample_table(&buffer).unwrap()), "built once, then found");
        assert_eq!(table.frames(), SAMPLE_FRAMES);
        let roughness = |position: f64| (0..512).map(|i| (table.sample(position, Level::default(), (i + 1) as f64 / 512.0) - table.sample(position, Level::default(), i as f64 / 512.0)).abs()).fold(0f64, f64::max);
        assert!(roughness(1.0) > roughness(0.0) * 3.0, "the frames move from the sine toward the saw: {} vs {}", roughness(0.0), roughness(1.0));
        let params = values(&[(poly::osc(0, poly::MODE), 1.0), (poly::osc(0, poly::TABLE), poly::SAMPLE_TABLE as f32), (poly::osc(0, poly::POSITION), 0.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0)]);
        let (l, _) = play(&params, &[Some(buffer), None, None], 69, 0.4);
        assert!((pitch_of(&l) - 440.0).abs() < 4.0, "a sample table plays at the note's pitch: {}", pitch_of(&l));
    }

    #[test]
    fn mono_plays_one_note_at_a_time_and_goes_back_to_the_key_still_held() {
        let at = |x: &[f32], from: f32, to: f32| x[(from * 48000.0) as usize..(to * 48000.0) as usize].to_vec();
        let notes = [(0.0, NoteOn::held(60, 0.9)), (0.2, NoteOn::held(67, 0.9)), (0.4, NoteOn::off(67)), (0.6, NoteOn::off(60))];
        let sine = |mode: usize, edits: &[(usize, f32)]| {
            let mut all = vec![(poly::VOICES, mode as f32), (poly::osc(0, poly::WAVE), 0.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0), (poly::RELEASE, 20.0)];
            all.extend_from_slice(edits);
            values(&all)
        };
        for mode in [poly::MONO, poly::LEGATO] {
            let x = play_notes(&sine(mode, &[]), &notes, 1.0);
            assert!((fine_pitch(&at(&x, 0.05, 0.2)) - 261.6).abs() < 3.0, "the first note: {}", fine_pitch(&at(&x, 0.05, 0.2)));
            // The second takes over: nothing of the first sounds with it.
            assert!((fine_pitch(&at(&x, 0.25, 0.4)) - 392.0).abs() < 4.0, "the second: {}", fine_pitch(&at(&x, 0.25, 0.4)));
            assert!(level_at(&at(&x, 0.25, 0.4), 261.6) < 0.1 * level_at(&at(&x, 0.25, 0.4), 392.0), "the first is silent under the second");
            // Let go, it goes back to the first, still held; then stops.
            assert!((fine_pitch(&at(&x, 0.45, 0.6)) - 261.6).abs() < 3.0, "back to the held key: {}", fine_pitch(&at(&x, 0.45, 0.6)));
            assert!(rms(&at(&x, 0.8, 1.0)) < 1e-3, "stops once every key is up");
        }
        // Poly plays both at once.
        let both = play_notes(&sine(poly::POLY, &[]), &notes, 1.0);
        assert!(level_at(&at(&both, 0.25, 0.4), 261.6) > 0.5 * level_at(&at(&both, 0.25, 0.4), 392.0));
        // With the amp decaying to a low sustain, Mono starts the envelope again on the second note
        // and Legato doesn't; Legato slides between the notes over the Glide.
        let shaped = [(poly::DECAY, 80.0), (poly::SUSTAIN, 20.0), (poly::GLIDE, 150.0)];
        let mono = play_notes(&sine(poly::MONO, &shaped), &notes, 0.5);
        let legato = play_notes(&sine(poly::LEGATO, &shaped), &notes, 0.5);
        let swell = |x: &[f32]| rms(&at(x, 0.2, 0.24)) / rms(&at(x, 0.15, 0.19));
        assert!(swell(&mono) > 1.8, "Mono starts over: {}", swell(&mono));
        assert!(swell(&legato) < 1.2, "Legato carries on: {}", swell(&legato));
        let sliding = fine_pitch(&at(&legato, 0.22, 0.27));
        assert!(sliding > 275.0 && sliding < 380.0, "halfway through the slide: {sliding}");
        // A note on its own in Legato starts at its pitch, glide or not.
        let alone = play_notes(&sine(poly::LEGATO, &[(poly::GLIDE, 500.0)]), &[(0.0, NoteOn::held(60, 0.9)), (0.3, NoteOn::off(60)), (0.4, NoteOn::held(67, 0.9))], 0.6);
        assert!((fine_pitch(&at(&alone, 0.42, 0.5)) - 392.0).abs() < 4.0, "{}", fine_pitch(&at(&alone, 0.42, 0.5)));
    }

    #[test]
    fn the_lfo_wobbles_the_pitch_after_its_delay_and_the_level() {
        let at = |x: &[f32], from: f32, to: f32| x[(from * 48000.0) as usize..(to * 48000.0) as usize].to_vec();
        // A square LFO an octave deep at 2 Hz: up for a quarter second, then down.
        let base = [(poly::osc(0, poly::WAVE), 0.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0), (poly::lfo(0, poly::LFO_ON), 1.0), (poly::lfo(0, poly::LFO_SHAPE), 2.0), (poly::lfo(0, poly::LFO_RATE), 2.0), (poly::lfo(0, poly::LFO_PITCH), 1200.0)];
        let (l, _) = play(&values(&base), &[], 69, 0.5);
        assert!((fine_pitch(&at(&l, 0.03, 0.22)) - 880.0).abs() < 8.0, "up: {}", fine_pitch(&at(&l, 0.03, 0.22)));
        assert!((fine_pitch(&at(&l, 0.28, 0.47)) - 220.0).abs() < 4.0, "down: {}", fine_pitch(&at(&l, 0.28, 0.47)));
        let mut delayed = base.to_vec();
        delayed.push((poly::lfo(0, poly::LFO_DELAY), 2000.0));
        let (l, _) = play(&values(&delayed), &[], 69, 0.5);
        assert!((fine_pitch(&at(&l, 0.03, 0.12)) - 440.0).abs() < 25.0, "barely in yet: {}", fine_pitch(&at(&l, 0.03, 0.12)));
        // A tremolo all the way: on for the LFO's first half, off for its second.
        let tremolo = values(&[(poly::osc(0, poly::WAVE), 0.0), (poly::CUTOFF, 20000.0), (poly::lfo(0, poly::LFO_ON), 1.0), (poly::lfo(0, poly::LFO_SHAPE), 2.0), (poly::lfo(0, poly::LFO_RATE), 4.0), (poly::lfo(0, poly::LFO_LEVEL), 100.0)]);
        let (l, _) = play(&tremolo, &[], 69, 0.3);
        assert!(rms(&at(&l, 0.13, 0.24)) < 0.05 * rms(&at(&l, 0.01, 0.12)), "{} then {}", rms(&at(&l, 0.01, 0.12)), rms(&at(&l, 0.13, 0.24)));
    }

    #[test]
    fn the_filter_envelope_can_sweep_the_pitch_and_opens_further_played_harder() {
        let at = |x: &[f32], from: f32, to: f32| x[(from * 48000.0) as usize..(to * 48000.0) as usize].to_vec();
        // Two octaves down at the envelope's top, back up as it decays.
        let swept = values(&[(poly::osc(0, poly::WAVE), 0.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0), (poly::ENV_PITCH, -24.0), (poly::F_ATTACK, 0.0), (poly::F_DECAY, 400.0), (poly::F_SUSTAIN, 0.0)]);
        let (l, _) = play(&swept, &[], 69, 1.5);
        assert!(fine_pitch(&at(&l, 0.02, 0.06)) < 300.0, "{}", fine_pitch(&at(&l, 0.02, 0.06)));
        assert!((fine_pitch(&at(&l, 1.2, 1.5)) - 440.0).abs() < 4.0, "{}", fine_pitch(&at(&l, 0.7, 1.0)));
        // A saw through a closed filter the envelope opens: with Filter Velocity, a soft note opens
        // it less and is duller (its amplitude not following velocity, so only the filter differs).
        let brighter = |velocity: f32, filter_vel: f32| {
            let params = values(&[(poly::CUTOFF, 150.0), (poly::RESONANCE, 0.0), (poly::FILTER_ENV, 80.0), (poly::F_SUSTAIN, 100.0), (poly::FILTER_VEL, filter_vel), (poly::VELOCITY, 0.0)]);
            let mut synth = Polysynth::new(48000.0);
            synth.note_on(NoteOn::held(45, velocity), &params);
            let mut out = Vec::new();
            for frame in 0..(0.3 * 48000.0 / 64.0) as u64 {
                let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                let mut block = Block::default();
                synth.render(&ctx, &params, &[], &mut block);
                out.extend_from_slice(&block.l);
            }
            level_at(&out[4800..], 110.0 * 8.0)
        };
        assert!(brighter(0.2, 100.0) < 0.3 * brighter(1.0, 100.0), "{} against {}", brighter(0.2, 100.0), brighter(1.0, 100.0));
        assert!((brighter(0.2, 0.0) / brighter(1.0, 0.0) - 1.0).abs() < 0.05, "without it, the same");
    }

    /// The level of `hz` in the steady part of `signal`, in dB.
    fn db_at(signal: &[f32], hz: f32) -> f32 {
        20.0 * level_at(&signal[signal.len() / 3..], hz).max(1e-9).log10()
    }

    #[test]
    fn the_ladder_sings_on_its_own_the_comb_rings_at_its_cutoff_and_the_formant_moves_with_it() {
        // A ladder at full resonance, fed a click: a tone at the cutoff holds.
        let ladder = values(&[(poly::FILTER, poly::LADDER as f32), (poly::CUTOFF, 1000.0), (poly::RESONANCE, 100.0), (poly::KEY_TRACK, 0.0), (poly::osc(0, poly::ON), 0.0), (poly::NOISE_LEVEL, 30.0), (poly::NOISE_DECAY, 5.0), (poly::NOISE_SUSTAIN, 0.0), (poly::ATTACK, 0.0)]);
        let (l, _) = play(&ladder, &[], 60, 1.0);
        let late = &l[24000..];
        assert!(rms(late) > 0.01 && (fine_pitch(late) - 1000.0).abs() < 30.0, "sings at {} Hz, {}", fine_pitch(late), rms(late));
        // A comb at the cutoff on noise: its peaks at multiples of the cutoff.
        let comb = values(&[(poly::FILTER, poly::COMB as f32), (poly::CUTOFF, 500.0), (poly::RESONANCE, 90.0), (poly::KEY_TRACK, 0.0), (poly::osc(0, poly::WAVE), 5.0)]);
        let (l, _) = play(&comb, &[], 60, 0.5);
        assert!(db_at(&l, 500.0) > db_at(&l, 750.0) + 10.0 && db_at(&l, 1000.0) > db_at(&l, 1250.0) + 10.0, "{} {} {} {}", db_at(&l, 500.0), db_at(&l, 750.0), db_at(&l, 1000.0), db_at(&l, 1250.0));
        // A formant filter on a saw: the cutoff low sounds an A (800 Hz up), high an I (2300 Hz).
        let vowel = |cutoff: f32| play(&values(&[(poly::FILTER, poly::FORMANT_FILTER as f32), (poly::CUTOFF, cutoff), (poly::RESONANCE, 60.0), (poly::KEY_TRACK, 0.0)]), &[], 45, 0.5).0;
        let (a, i) = (vowel(20.0), vowel(2000.0));
        assert!(db_at(&a, 770.0) - db_at(&a, 2310.0) > db_at(&i, 770.0) - db_at(&i, 2310.0) + 6.0, "A against I");
        // Two filters in series cut twice; in parallel a band-pass and a high-pass add.
        let two = |routing: usize| play(&values(&[(poly::FILTER, 0.0), (poly::CUTOFF, 300.0), (poly::RESONANCE, 0.0), (poly::KEY_TRACK, 0.0), (poly::FILTER2, 0.0), (poly::CUTOFF2, 300.0), (poly::RESONANCE2, 0.0), (poly::ROUTING, routing as f32)]), &[], 45, 0.4).0;
        let (series, parallel) = (two(poly::SERIES), two(1));
        assert!(db_at(&series, 2200.0) < db_at(&parallel, 2200.0) - 6.0, "series cuts more: {} against {}", db_at(&series, 2200.0), db_at(&parallel, 2200.0));
        // An oscillator sent straight out skips the filters.
        let direct = play(&values(&[(poly::CUTOFF, 100.0), (poly::KEY_TRACK, 0.0), (poly::osc(0, poly::TO), poly::TO_DIRECT as f32)]), &[], 69, 0.3).0;
        let filtered = play(&values(&[(poly::CUTOFF, 100.0), (poly::KEY_TRACK, 0.0)]), &[], 69, 0.3).0;
        assert!(rms(&direct) > 5.0 * rms(&filtered));
    }

    #[test]
    fn envelopes_hold_curve_and_loop() {
        let at = |x: &[f32], from: f32, to: f32| rms(&x[(from * 48000.0) as usize..(to * 48000.0) as usize]);
        // Held at full for 200 ms before a quick decay to nothing.
        let held = values(&[(poly::ATTACK, 0.0), (poly::HOLD, 200.0), (poly::DECAY, 20.0), (poly::SUSTAIN, 0.0), (poly::CUTOFF, 20000.0)]);
        let (l, _) = play(&held, &[], 60, 0.5);
        assert!((at(&l, 0.15, 0.19) / at(&l, 0.01, 0.05) - 1.0).abs() < 0.05, "held: {} then {}", at(&l, 0.01, 0.05), at(&l, 0.15, 0.19));
        assert!(at(&l, 0.3, 0.4) < 0.01 * at(&l, 0.01, 0.05), "then gone");
        // A looping attack and decay: loud again after it has died away.
        let looped = values(&[(poly::ATTACK, 50.0), (poly::DECAY, 50.0), (poly::SUSTAIN, 0.0), (poly::LOOP, 1.0), (poly::CUTOFF, 20000.0)]);
        let (l, _) = play(&looped, &[], 60, 0.5);
        assert!(at(&l, 0.3, 0.4) > 0.3 * at(&l, 0.03, 0.1), "keeps coming back: {} against {}", at(&l, 0.3, 0.4), at(&l, 0.03, 0.1));
        // A slow-starting attack (curve up) is quieter a third of the way in than a fast one.
        let curved = |curve: f32| play(&values(&[(poly::ATTACK, 300.0), (poly::CURVE, curve), (poly::CUTOFF, 20000.0)]), &[], 60, 0.4).0;
        let (fast, slow) = (curved(-100.0), curved(100.0));
        assert!(at(&fast, 0.08, 0.12) > 2.0 * at(&slow, 0.08, 0.12), "{} against {}", at(&fast, 0.08, 0.12), at(&slow, 0.08, 0.12));
    }

    #[test]
    fn the_modulation_slots_move_their_targets_and_the_macros_drive_them() {
        // Macro 1 at full opens the cutoff by half its range.
        let moved = |macro1: f32| {
            let params = values(&[(poly::CUTOFF, 200.0), (poly::KEY_TRACK, 0.0), (poly::slot(0, poly::MOD_SOURCE), 12.0), (poly::slot(0, poly::MOD_TARGET), 1.0), (poly::slot(0, poly::MOD_AMOUNT), 50.0), (poly::MACRO_BASE, macro1)]);
            play(&params, &[], 45, 0.3).0
        };
        assert!(db_at(&moved(100.0), 2200.0) > db_at(&moved(0.0), 2200.0) + 20.0, "{} against {}", db_at(&moved(100.0), 2200.0), db_at(&moved(0.0), 2200.0));
        // The mod envelope pushing the pitch: two octaves up at its top, back down as it decays.
        let swept = values(&[(poly::osc(0, poly::WAVE), 0.0), (poly::CUTOFF, 20000.0), (poly::M_ATTACK, 0.0), (poly::M_DECAY, 400.0), (poly::M_SUSTAIN, 0.0), (poly::slot(0, poly::MOD_SOURCE), 6.0), (poly::slot(0, poly::MOD_TARGET), 0.0), (poly::slot(0, poly::MOD_AMOUNT), 100.0)]);
        let (l, _) = play(&swept, &[], 57, 1.5);
        let early = fine_pitch(&l[500..2000]);
        assert!(early > 500.0 && early < 900.0, "near two octaves up at first: {early}");
        assert!((fine_pitch(&l[60000..]) - 220.0).abs() < 3.0, "back to the note: {}", fine_pitch(&l[60000..]));
        // A per-note random source: two notes on the same key differ in pitch.
        let random = values(&[(poly::osc(0, poly::WAVE), 0.0), (poly::CUTOFF, 20000.0), (poly::slot(0, poly::MOD_SOURCE), 11.0), (poly::slot(0, poly::MOD_TARGET), 0.0), (poly::slot(0, poly::MOD_AMOUNT), 50.0)]);
        let notes = [(0.0, NoteOn::held(57, 0.9)), (0.3, NoteOn::off(57)), (0.5, NoteOn { beat: 7.0, ..NoteOn::held(57, 0.9) })];
        let x = play_notes(&random, &notes, 0.8);
        assert!((fine_pitch(&x[2000..12000]) - fine_pitch(&x[26000..36000])).abs() > 2.0, "{} and {}", fine_pitch(&x[2000..12000]), fine_pitch(&x[26000..36000]));
    }

    #[test]
    fn the_arpeggiator_steps_through_the_held_keys_and_a_chord_plays_its_notes() {
        let at = |x: &[f32], from: f32, to: f32| x[(from * 48000.0) as usize..(to * 48000.0) as usize].to_vec();
        // Sixteenths at 120 (an eighth of a second each), up over the held C and G.
        let arp = values(&[(poly::ARP, 1.0), (poly::ARP_MODE, 0.0), (poly::ARP_RATE, 6.0), (poly::ARP_GATE, 90.0), (poly::osc(0, poly::WAVE), 0.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0), (poly::ATTACK, 1.0), (poly::RELEASE, 5.0)]);
        let rate_index = crate::model::Device::create("Polysynth", crate::model::Uid(1)).unwrap().params[poly::ARP_RATE].labels.iter().position(|l| l == "1/16").expect("a sixteenth");
        let mut arp = arp;
        arp[poly::ARP_RATE] = rate_index as f32;
        let notes = [(0.0, NoteOn::held(60, 0.9)), (0.0, NoteOn::held(67, 0.9))];
        let x = play_notes(&arp, &notes, 1.0);
        // The first step starts at once (the song at beat 0), the next an eighth of a second on.
        assert!(rms(&at(&x, 0.0, 0.1)) > 0.02 && rms(&at(&x, 0.3, 0.37)) > 0.02);
        let (first, second) = (fine_pitch(&at(&x, 0.02, 0.1)), fine_pitch(&at(&x, 0.145, 0.22)));
        assert!((first - 261.6).abs() < 3.0 && (second - 392.0).abs() < 4.0, "{first} then {second}");
        assert!((fine_pitch(&at(&x, 0.27, 0.35)) - 261.6).abs() < 3.0, "and round again");
        // Through full swing on sixteenths, as the Arpeggiator's steps: the second comes a third of
        // a sixteenth late (at a sixth of a second), the first still sounding where it fell straight.
        let swung = play_swung(&arp, &notes, 0.5, crate::model::Groove { origin: 0.0, unit: 0.25, amount: 1.0 });
        assert!((fine_pitch(&at(&swung, 0.13, 0.148)) - 261.6).abs() < 3.0, "the first still: {}", fine_pitch(&at(&swung, 0.13, 0.148)));
        assert!((fine_pitch(&at(&swung, 0.175, 0.24)) - 392.0).abs() < 4.0, "then the second, late: {}", fine_pitch(&at(&swung, 0.175, 0.24)));
        // The gate: with it short, the note is gone before the next step.
        let mut short = arp.clone();
        short[poly::ARP_GATE] = 20.0;
        let x = play_notes(&short, &notes, 0.5);
        assert!(rms(&at(&x, 0.08, 0.12)) < 0.1 * rms(&at(&x, 0.005, 0.02)), "silent between steps: {} against {}", rms(&at(&x, 0.08, 0.12)), rms(&at(&x, 0.005, 0.02)));
        // A major chord on one key: its third and fifth sound with it.
        let chord = values(&[(poly::CHORD, 4.0), (poly::osc(0, poly::WAVE), 0.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0)]);
        let (l, _) = play(&chord, &[], 57, 0.4);
        assert!(db_at(&l, 277.2) > db_at(&l, 250.0) + 20.0 && db_at(&l, 329.6) > db_at(&l, 300.0) + 20.0, "the third and the fifth");
        // Let go, every note of it stops.
        let x = play_notes(&chord, &[(0.0, NoteOn::held(57, 0.9)), (0.2, NoteOn::off(57))], 1.0);
        assert!(rms(&at(&x, 0.8, 1.0)) < 1e-4);
    }

    #[test]
    fn additive_oscillators_sum_their_drawn_partials_stretched_apart() {
        let additive = |edits: &[(usize, f32)]| {
            let mut all = vec![(poly::osc(0, poly::MODE), poly::ADDITIVE as f32), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0), (poly::osc(0, poly::HARMONICS), 8.0)];
            all.extend_from_slice(edits);
            values(&all)
        };
        // The default table, a saw's partials: each about 6 dB under the last.
        let (l, _) = play(&additive(&[]), &[], 57, 0.4);
        let (h1, h2, h4) = (db_at(&l, 220.0), db_at(&l, 440.0), db_at(&l, 880.0));
        assert!((h1 - h2 - 6.0).abs() < 1.5 && (h2 - h4 - 6.0).abs() < 1.5, "{h1} {h2} {h4}");
        assert!(db_at(&l, 220.0 * 9.0) < h1 - 40.0, "eight partials only");
        // Odd only takes the second away; a tilt of −12 dB an octave takes the fourth down further.
        let (l, _) = play(&additive(&[(poly::osc(0, poly::ODD_EVEN), -100.0)]), &[], 57, 0.4);
        assert!(db_at(&l, 440.0) < db_at(&l, 220.0) - 40.0);
        let (l, _) = play(&additive(&[(poly::osc(0, poly::TILT), -12.0)]), &[], 57, 0.4);
        assert!(db_at(&l, 220.0) - db_at(&l, 880.0) > 25.0, "{}", db_at(&l, 220.0) - db_at(&l, 880.0));
        // Stretched, the fourth partial sits above four times the note.
        let (l, _) = play(&additive(&[(poly::osc(0, poly::STRETCH), 50.0)]), &[], 57, 0.4);
        let want = 220.0 * 4.0 * (1.0 + 0.02 * 0.5 * 16.0f32).sqrt();
        assert!(db_at(&l, want) > db_at(&l, 880.0) + 10.0, "the fourth at {want:.0} Hz, not 880: {} against {}", db_at(&l, want), db_at(&l, 880.0));
        // Drawn: the table from a cycle with only the third partial up.
        let mut synth = Polysynth::new(48000.0);
        let mut points = vec![crate::model::AutomationPoint::new(0.0, 0.0), crate::model::AutomationPoint::new(2.0, 0.0), crate::model::AutomationPoint::new(2.5, 1.0), crate::model::AutomationPoint::new(3.0, 0.0), crate::model::AutomationPoint::new(32.0, 0.0)];
        points.iter_mut().for_each(|p| p.shape = crate::model::AutomationShape::Hold);
        synth.follow_cycle(&crate::model::Cycle { length: 32.0, points });
        let params = additive(&[]);
        synth.note_on(NoteOn::held(57, 0.9), &params);
        let mut out = Vec::new();
        for frame in 0..(0.4 * 48000.0 / 64.0) as u64 {
            let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, &params, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        assert!(db_at(&out, 660.0) > db_at(&out, 220.0) + 20.0, "the third alone: {} against {}", db_at(&out, 660.0), db_at(&out, 220.0));
    }

    #[test]
    fn tunings_move_the_fifth_and_a_scala_file_reads() {
        // In just intonation from C, the G over A... from A as root, E is a pure fifth: 701.96 cents.
        let fifth = |tuning: f32| {
            let params = values(&[(poly::osc(0, poly::WAVE), 0.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0), (poly::TUNING, tuning), (poly::TUNING_ROOT, 9.0)]);
            let (a, _) = play(&params, &[], 57, 0.4);
            let (e, _) = play(&params, &[], 64, 0.4);
            1200.0 * (fine_pitch(&e) / fine_pitch(&a)).log2()
        };
        assert!((fifth(0.0) - 700.0).abs() < 1.5, "equal: {}", fifth(0.0));
        assert!((fifth(1.0) - 701.96).abs() < 1.5, "just: {}", fifth(1.0));
        assert!((fifth(3.0) - 696.58).abs() < 1.5, "meantone: {}", fifth(3.0));
        // 24-TET: a key is a quarter tone.
        let quarter = {
            let params = values(&[(poly::osc(0, poly::WAVE), 0.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0), (poly::TUNING, 7.0), (poly::TUNING_ROOT, 9.0)]);
            1200.0 * (fine_pitch(&play(&params, &[], 58, 0.4).0) / fine_pitch(&play(&params, &[], 57, 0.4).0)).log2()
        };
        assert!((quarter - 50.0).abs() < 1.5, "{quarter}");
        let scl = "! test.scl\nFive notes\n 5\n!\n 200.0\n 5/4\n 3/2\n 1000.0\n 2/1\n";
        let tuning = crate::model::Tuning::parse_scl("test", scl).expect("parses");
        assert_eq!(tuning.name, "Five notes");
        assert!((tuning.cents[1] - 386.31).abs() < 0.01 && (tuning.cents[4] - 1200.0).abs() < 1e-9, "{:?}", tuning.cents);
        assert_eq!(crate::model::Tuning::parse_scl("x", "garbage"), None);
        // Played in it, the sixth key up is an octave (five degrees round).
        let mut synth = Polysynth::new(48000.0);
        synth.follow_tuning(Some(&Arc::new(tuning.cents.clone())));
        let params = values(&[(poly::osc(0, poly::WAVE), 0.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0), (poly::TUNING, poly::SCALE_FILE as f32), (poly::TUNING_ROOT, 9.0)]);
        let mut hz = Vec::new();
        for key in [57u8, 62] {
            synth.kill_all();
            synth.note_on(NoteOn::held(key, 0.9), &params);
            let mut out = Vec::new();
            for frame in 0..(0.3 * 48000.0 / 64.0) as u64 {
                let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                let mut block = Block::default();
                synth.render(&ctx, &params, &[], &mut block);
                out.extend_from_slice(&block.l);
            }
            hz.push(fine_pitch(&out[4800..]));
        }
        assert!((hz[1] / hz[0] - 2.0).abs() < 0.01, "{hz:?}");
    }

    #[test]
    fn noise_sub_drift_effects_morph_and_formant_do_what_they_say() {
        let open = [(poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0)];
        let with = |edits: &[(usize, f32)]| {
            let mut all = open.to_vec();
            all.extend_from_slice(edits);
            values(&all)
        };
        // Noise alone, decaying: loud at first, gone by its sustain of nothing.
        let noise = with(&[(poly::osc(0, poly::ON), 0.0), (poly::NOISE_LEVEL, 100.0), (poly::NOISE_DECAY, 50.0), (poly::NOISE_SUSTAIN, 0.0)]);
        let (l, _) = play(&noise, &[], 60, 0.5);
        assert!(rms(&l[200..1200]) > 0.005 && rms(&l[20000..]) < 0.002, "{} then {}", rms(&l[200..1200]), rms(&l[20000..]));
        // A pink one has more lows than a white one.
        let pink = play(&with(&[(poly::osc(0, poly::ON), 0.0), (poly::NOISE_LEVEL, 100.0), (poly::NOISE_SUSTAIN, 100.0), (poly::NOISE_TYPE, 1.0)]), &[], 60, 0.5).0;
        let white = play(&with(&[(poly::osc(0, poly::ON), 0.0), (poly::NOISE_LEVEL, 100.0), (poly::NOISE_SUSTAIN, 100.0)]), &[], 60, 0.5).0;
        let tilt = |x: &[f32]| db_at(x, 200.0) - db_at(x, 8000.0);
        assert!(tilt(&pink) > tilt(&white) + 8.0, "{} against {}", tilt(&pink), tilt(&white));
        // The sub an octave down under a sine: its level at half the note.
        let sub = with(&[(poly::osc(0, poly::WAVE), 0.0), (poly::SUB_LEVEL, 80.0)]);
        let (l, _) = play(&sub, &[], 69, 0.4);
        assert!(db_at(&l, 220.0) > db_at(&l, 440.0) - 6.0, "{} under {}", db_at(&l, 220.0), db_at(&l, 440.0));
        // Drift takes a note off true, each its own way.
        let drift = with(&[(poly::osc(0, poly::WAVE), 0.0), (poly::DRIFT, 100.0)]);
        let notes = [(0.0, NoteOn::held(57, 0.9)), (0.3, NoteOn::off(57)), (0.5, NoteOn { beat: 3.0, ..NoteOn::held(57, 0.9) })];
        let x = play_notes(&drift, &notes, 0.8);
        let (a, b) = (fine_pitch(&x[2000..12000]), fine_pitch(&x[26000..36000]));
        assert!((a - b).abs() > 0.5 && (a - 220.0).abs() < 25.0 && (b - 220.0).abs() < 25.0, "{a} and {b}");
        // The delay repeats a short note; the reverb rings on after it.
        let short = [(poly::ATTACK, 0.0), (poly::DECAY, 30.0), (poly::SUSTAIN, 0.0), (poly::RELEASE, 10.0)];
        let dry = play(&with(&short), &[], 60, 1.5).0;
        let echoed = play(&with(&[short[0], short[1], short[2], short[3], (poly::DELAY_MIX, 50.0), (poly::DELAY_FEEDBACK, 50.0)]), &[], 60, 1.5).0;
        let hall = play(&with(&[short[0], short[1], short[2], short[3], (poly::REVERB_MIX, 50.0), (poly::REVERB_DECAY, 3.0)]), &[], 60, 1.5).0;
        let tail = |x: &[f32]| rms(&x[9600..28800]);
        assert!(tail(&dry) < 1e-4 && tail(&echoed) > 1e-3 && tail(&hall) > 1e-3, "{} {} {}", tail(&dry), tail(&echoed), tail(&hall));
        // Morphing the Basic table toward the Harmonic one changes the wave; a formant shift
        // keeps the note while moving its spectrum up.
        let table = |edits: &[(usize, f32)]| {
            let mut all = vec![(poly::osc(0, poly::MODE), 1.0), (poly::osc(0, poly::TABLE), 0.0), (poly::osc(0, poly::POSITION), 60.0)];
            all.extend_from_slice(edits);
            play(&with(&all), &[], 57, 0.4).0
        };
        let (plain, morphed, shifted) = (table(&[]), table(&[(poly::osc(0, poly::TABLE_B), 2.0), (poly::osc(0, poly::MORPH), 100.0)]), table(&[(poly::osc(0, poly::FORMANT), 60.0)]));
        let apart = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len() as f32;
        assert!(apart(&plain, &morphed) > 0.02 * rms(&plain));
        assert!(db_at(&shifted, 110.0) < db_at(&shifted, 220.0) - 20.0 && db_at(&shifted, 165.0) < db_at(&shifted, 220.0) - 20.0, "the period holds: nothing under the note: {} and {} against {}", db_at(&shifted, 110.0), db_at(&shifted, 165.0), db_at(&shifted, 220.0));
        let centroid = |x: &[f32]| (1..30).map(|h| (h as f32 * 220.0, 10f32.powf(db_at(x, h as f32 * 220.0) / 10.0))).fold((0.0, 0.0), |(w, t), (f, e)| (w + f * e, t + e));
        let (p, s) = (centroid(&plain), centroid(&shifted));
        assert!(s.0 / s.1 > 1.5 * p.0 / p.1, "brighter: {} against {}", s.0 / s.1, p.0 / p.1);
    }

    #[test]
    fn every_built_in_preset_names_only_parameters_it_has_and_plays() {
        for preset in crate::presets::built_in("Polysynth") {
            let mut device = crate::model::Device::create("Polysynth", crate::model::Uid(1)).unwrap();
            let unknown = preset.apply(&mut device);
            assert!(unknown.is_empty(), "{}: {unknown:?}", preset.name);
            let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            let (l, r) = play(&params, &[None, None, None, None], 60, 0.5);
            assert!(l.iter().chain(&r).all(|v| v.is_finite()) && rms(&l) > 1e-4, "{} sounds", preset.name);
        }
    }

    #[test]
    fn tables_are_band_limited_and_normalized() {
        let t = tables();
        for table in t.tables.iter().flatten().chain(&t.classic) {
            for f in 0..table.frames {
                let peak = (0..SIZE).map(|i| table.read(f, 0, i as f64 / SIZE as f64).abs()).fold(0f64, f64::max);
                assert!((peak - 1.0).abs() < 1e-3 || peak < 1e-3, "{peak}");
            }
        }
        let top = &t.classic[2];
        let mut spectrum: Vec<Complex<f64>> = (0..SIZE).map(|i| Complex::new(top.read(0, MIPS - 1, i as f64 / SIZE as f64), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(SIZE).process(&mut spectrum);
        let above: f64 = spectrum[4..SIZE / 2].iter().map(|c| c.norm()).sum();
        assert!(above < 1e-2, "{above}");
        assert_eq!(level_for(20.0, 48000.0).mip, 0);
        assert_eq!(level_for(12000.0, 48000.0).mip, MIPS - 1);
        // A sweep moves smoothly: just past a step to a thinner cycle, it is mostly still the fuller.
        let below = level_for(440.0 * 2f64.powf(-0.001), 48000.0);
        let above = level_for(440.0 * 2f64.powf(0.001), 48000.0);
        let mixed = |l: Level| (l.mip as f64 - l.fuller).max(0.0);
        assert!((mixed(below) - mixed(above)).abs() < 0.01, "{below:?} {above:?}");
    }

    #[test]
    fn an_oscillators_picture_shows_its_warp() {
        let points = 256;
        // Osc 1 a sine, warped by osc 2, a sine `octave`s from it.
        let picture = |warp: usize, amount: f32, octave: f32| {
            let params = values(&[(poly::osc(0, poly::WAVE), 0.0), (poly::osc(0, poly::WARP), warp as f32), (poly::osc(0, poly::WARP_AMOUNT), amount), (poly::osc(0, poly::WARP_SOURCE), 1.0), (poly::osc(1, poly::WAVE), 0.0), (poly::osc(1, poly::OCTAVE), octave)]);
            Picture::new(&params, [None; poly::OSC_COUNT], None).cycle(0, 0.0, points)
        };
        let plain = picture(0, 0.0, 0.0);
        let sine: Vec<f32> = (0..points).map(|i| (TAU * i as f32 / points as f32).sin()).collect();
        let apart = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0f32, f32::max);
        assert!(apart(&plain, &sine) < 0.02, "the plain wave is a sine");
        for (warp, name) in poly::WARPS.iter().enumerate().skip(1) {
            assert!(apart(&picture(warp, 90.0, 1.0), &plain) > 0.2, "{name} changes the picture");
        }
        // FM by a source an octave up pushes it twice a cycle: where the sine is read at its phase
        // plus the source's (amount × 2 a cycle at its loudest).
        let fm = picture(1, 50.0, 1.0);
        let pushed: Vec<f32> = (0..points).map(|i| {
            let x = i as f32 / points as f32;
            (TAU * (x + (TAU * 2.0 * x).sin() * 0.5 * 2.0)).sin()
        }).collect();
        assert!(apart(&fm, &pushed) < 0.05, "FM reads where its source pushes it");
        // Sync over a cycle of a source an octave down: two of its own, raised by the amount. A sine
        // crosses downward once a cycle, halfway through.
        let cycles = |x: &[f32]| x.windows(2).filter(|w| w[0] > 0.0 && w[1] <= 0.0).count();
        assert_eq!(cycles(&picture(2, 0.0, -1.0)), 2, "two cycles");
        assert_eq!(cycles(&picture(2, 100.0 / 7.0, -1.0)), 4, "raised an octave: four");
    }

    #[test]
    fn warps_reshape_the_wave_and_stay_bounded() {
        // Osc 1 a saw, warped by osc 2 (an octave up, silent) where a warp needs a source.
        let base = [(poly::osc(0, poly::WAVE), 2.0), (poly::osc(1, poly::ON), 1.0), (poly::osc(1, poly::WAVE), 0.0), (poly::osc(1, poly::OCTAVE), 1.0), (poly::osc(1, poly::LEVEL), 0.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0)];
        let plain = play(&values(&base), &[], 57, 0.3).0;
        for (warp, name) in poly::WARPS.iter().enumerate().skip(1) {
            let mut edits = base.to_vec();
            edits.extend([(poly::osc(0, poly::WARP), warp as f32), (poly::osc(0, poly::WARP_AMOUNT), 60.0), (poly::osc(0, poly::WARP_SOURCE), 1.0)]);
            let warped = play(&values(&edits), &[], 57, 0.3).0;
            assert!(warped.iter().all(|x| x.is_finite() && x.abs() < 4.0), "{name} stays bounded");
            assert!(rms(&warped) > 0.01, "{name} still sounds");
            let change = warped.iter().zip(&plain).map(|(a, b)| (a - b).abs()).sum::<f32>() / plain.len() as f32;
            assert!(change / rms(&plain) > 0.02, "{name} changes the wave ({change} against {})", rms(&plain));
        }
        let mut none = base.to_vec();
        none.extend([(poly::osc(0, poly::WARP), 1.0), (poly::osc(0, poly::WARP_AMOUNT), 0.0)]);
        // Only the oversampling differs (four times for a warp, twice without): next to nothing.
        let unwarped = play(&values(&none), &[], 57, 0.3).0;
        let apart: Vec<f32> = unwarped.iter().zip(&plain).map(|(a, b)| a - b).collect();
        assert!(rms(&apart) < 0.02 * rms(&plain), "FM at no amount leaves the wave alone: {} against {}", rms(&apart), rms(&plain));
        assert_eq!((fold(0.5), fold(1.0), fold(1.5), fold(-2.5)), (0.5, 1.0, 0.5, 0.5), "folding past full scale turns back");
    }

    #[test]
    fn any_oscillator_can_modulate_another_even_switched_off() {
        let fm = |source: usize, on: bool| {
            let mut edits = vec![(poly::osc(source, poly::ON), if on { 1.0 } else { 0.0 }), (poly::osc(source, poly::LEVEL), 0.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0)];
            edits.extend([(poly::osc(0, poly::WARP), 1.0), (poly::osc(0, poly::WARP_AMOUNT), 60.0), (poly::osc(0, poly::WARP_SOURCE), source as f32)]);
            play(&values(&edits), &[], 57, 0.3).0
        };
        let plain = play(&values(&[(poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0)]), &[], 57, 0.3).0;
        for source in [1, 2] {
            for on in [true, false] {
                let warped = fm(source, on);
                let change = warped.iter().zip(&plain).map(|(a, b)| (a - b).abs()).sum::<f32>() / plain.len() as f32;
                assert!(change / rms(&plain) > 0.1, "FM from osc {} ({}) changes the wave: {change}", source + 1, if on { "on" } else { "off" });
            }
        }
        assert_eq!(fm(2, false).len(), plain.len());
        let silent = values(&[(poly::osc(0, poly::ON), 0.0), (poly::osc(1, poly::WARP), 1.0), (poly::osc(1, poly::WARP_SOURCE), 0.0)]);
        assert!(rms(&play(&silent, &[], 57, 0.2).0) < 1e-6, "an oscillator that is off modulates nothing and is not heard");
    }

    #[test]
    fn granular_plays_grains_of_the_sample_at_the_note_pitch() {
        let n = 96000;
        let tone: Vec<f32> = (0..n).map(|i| (TAU * 220.0 * i as f32 / 48000.0).sin() * 0.8).collect();
        let buffer = Some(Arc::new(AudioBuffer::new(48000, tone.clone(), tone)));
        let grains = values(&[
            (poly::osc(0, poly::MODE), poly::GRANULAR as f32),
            (poly::osc(0, poly::ROOT), 57.0),
            (poly::osc(0, poly::POSITION), 30.0),
            (poly::osc(0, poly::GRAIN_SIZE), 120.0),
            (poly::osc(0, poly::GRAIN_DENSITY), 20.0),
            (poly::osc(0, poly::GRAIN_SPRAY), 0.0),
            (poly::CUTOFF, 20000.0),
            (poly::RESONANCE, 0.0),
        ]);
        let (l, r) = play(&grains, &[buffer.clone(), None, None], 69, 0.6);
        assert!(l.iter().chain(&r).all(|x| x.is_finite()));
        assert!(rms(&l) > 0.02, "grains sound: {}", rms(&l));
        assert!((pitch_of(&l) - 440.0).abs() < 25.0, "an octave above the sample's root: {}", pitch_of(&l));
        assert!(rms(&play(&grains, &[None, None, None], 69, 0.2).0) < 1e-6, "no sample, no grains");
    }

    #[test]
    fn a_granular_oscillator_shows_its_grains_where_it_takes_them_from() {
        let tone: Vec<f32> = (0..96000).map(|i| (TAU * 220.0 * i as f32 / 48000.0).sin() * 0.8).collect();
        let samples = [Some(Arc::new(AudioBuffer::new(48000, tone.clone(), tone))), None, None];
        let edits = [(poly::osc(0, poly::MODE), poly::GRANULAR as f32), (poly::osc(0, poly::ROOT), 69.0), (poly::osc(0, poly::POSITION), 30.0), (poly::osc(0, poly::GRAIN_SIZE), 100.0), (poly::osc(0, poly::GRAIN_DENSITY), 40.0), (poly::osc(0, poly::GRAIN_SPRAY), 5.0)];
        let params = values(&edits);
        let mut synth = Polysynth::new(48000.0);
        synth.note_on(NoteOn::held(69, 0.9), &params);
        let mut block = Block::default();
        for frame in 0..200u64 {
            let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: super::super::dsp::SLICE, tempo: 120.0, playing: true, frame: frame * super::super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            synth.render(&ctx, &params, &samples, &mut block);
        }
        let view = synth.grains(0).expect("grains to show");
        // 40 a second, 100 ms long: about four at once.
        assert!((3..=6).contains(&view.count), "{} grains", view.count);
        for g in &view.grains[..view.count] {
            // Taken from 30% ± 5% of the sample, each reads 100 ms of it (of two seconds) at its pitch.
            assert!((0.24..=0.36).contains(&g.from), "from {}", g.from);
            assert!((g.to - g.from - 0.05).abs() < 0.002, "{} to {}", g.from, g.to);
            assert!(g.from <= g.at && g.at <= g.to && (0.0..=1.0).contains(&g.level));
        }
        assert!(synth.grains(1).is_none(), "an oscillator not playing grains shows none");
        let classic = values(&[(poly::osc(0, poly::MODE), 0.0)]);
        synth.render(&Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 }, &classic, &samples, &mut block);
        assert!(synth.grains(0).is_none(), "nor one switched away from them");
    }

    use crate::model::ModSource;

    /// A route of a note's `source` moving `param` by `amount`.
    fn route(param: usize, source: ModSource, amount: f32) -> Route {
        let device = crate::model::Device::create("Polysynth", crate::model::Uid(1)).unwrap();
        Route { param, source, amount, scale: device.params[param].scale() }
    }

    /// `notes` (pitch, member channel, an expression on it) played together with `routes`.
    fn expressed(params: &[f32], routes: &[Route], notes: &[(u8, u8, ExpressionKind, f32)]) -> Vec<f32> {
        let mut synth = Polysynth::new(48000.0);
        synth.express(routes);
        for &(pitch, channel, kind, value) in notes {
            synth.note_on(NoteOn::held(pitch, 0.9).on_channel(channel), params);
            synth.expression(Expression { channel, kind, value });
        }
        let mut out = Vec::new();
        for frame in 0..400u64 {
            let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: super::super::dsp::SLICE, tempo: 120.0, playing: true, frame: frame * super::super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        out[out.len() / 2..].to_vec()
    }

    #[test]
    fn a_notes_expressions_move_what_they_map_for_that_note_alone() {
        // A sine, quiet: pressure brings a note up 24 dB, each by its own.
        let params = values(&[(poly::osc(0, poly::WAVE), 0.0), (poly::CUTOFF, 20000.0), (poly::VOLUME, -24.0)]);
        let pressed = expressed(&params, &[route(poly::VOLUME, ModSource::Pressure, 0.8)], &[(60, 2, ExpressionKind::Pressure, 1.0), (67, 3, ExpressionKind::Pressure, 0.0)]);
        let (c, g) = (level_at(&pressed, midi_hz(60.0) as f32), level_at(&pressed, midi_hz(67.0) as f32));
        let apart = 20.0 * (c / g).log10();
        assert!((apart - 24.0).abs() < 1.0, "the pressed note 24 dB over the other: {apart:.1} dB");
        // Timbre at its top takes a note's oscillator up an octave (Semi's range is two); in the
        // middle it leaves it be.
        let routes = [route(poly::osc(0, poly::SEMI), ModSource::Timbre, 0.5)];
        let up = expressed(&params, &routes, &[(57, 2, ExpressionKind::Timbre, 1.0)]);
        let still = expressed(&params, &routes, &[(57, 2, ExpressionKind::Timbre, 0.5)]);
        assert!((pitch_of(&up) / pitch_of(&still) - 2.0).abs() < 0.03, "{} Hz against {} Hz", pitch_of(&up), pitch_of(&still));
        // A note bent an octave up turns its oscillator's level all the way down.
        let routes = [route(poly::osc(0, poly::LEVEL), ModSource::Pitch, -1.0)];
        let bent = expressed(&params, &routes, &[(57, 2, ExpressionKind::Pitch, 12.0)]);
        let level = expressed(&params, &routes, &[(57, 2, ExpressionKind::Pitch, 0.0)]);
        assert!(rms(&bent) < 1e-4 * rms(&level), "bent {} against {}", rms(&bent), rms(&level));
    }

    #[test]
    fn a_notes_pan_places_its_voice() {
        let params = values(&[(poly::CUTOFF, 20000.0)]);
        let sides = |pan: f32| {
            let mut synth = Polysynth::new(48000.0);
            synth.note_on(NoteOn::held(60, 0.9).on_channel(3), &params);
            synth.expression(Expression { channel: 3, kind: ExpressionKind::Pan, value: pan });
            let (mut l, mut r) = (Vec::new(), Vec::new());
            for frame in 0..200u64 {
                let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: super::super::dsp::SLICE, tempo: 120.0, playing: true, frame: frame * super::super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                let mut block = Block::default();
                synth.render(&ctx, &params, &[], &mut block);
                l.extend_from_slice(&block.l);
                r.extend_from_slice(&block.r);
            }
            (rms(&l), rms(&r))
        };
        let (l, r) = sides(0.0);
        assert!(l > 0.01 && (l - r).abs() < l * 0.05, "centred: {l} {r}");
        let (l, r) = sides(-1.0);
        assert!(r < 1e-4 && l > 0.01, "hard left: {l} {r}");
        let (l, r) = sides(0.5);
        assert!(r > l * 1.5, "right of centre: {l} {r}");
    }
}

#[cfg(test)]
mod quality_tests {
    use super::*;
    use std::f32::consts::TAU;
    use crate::model::poly;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = crate::model::Device::create("Polysynth", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// The left side of `notes` (each with the block it starts in) played for `blocks` blocks.
    fn render(params: &[f32], samples: &[Option<Arc<AudioBuffer>>], notes: &[(u64, u8)], blocks: u64) -> Vec<f32> {
        render_at(4, params, samples, notes, blocks)
    }

    /// The same with the settings letting voices run at most `oversample` times the output's rate.
    fn render_at(oversample: usize, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], notes: &[(u64, u8)], blocks: u64) -> Vec<f32> {
        let mut synth = Polysynth::new(48000.0);
        let mut l = Vec::new();
        for frame in 0..blocks {
            for (at, pitch) in notes {
                if *at == frame {
                    synth.note_on(NoteOn::held(*pitch, 0.9), params);
                }
            }
            let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, params, samples, &mut block);
            l.extend_from_slice(&block.l);
        }
        l
    }

    /// The share of the last 8192 samples' energy below 18 kHz that is away from `f0`'s harmonics:
    /// what folded back.
    fn folded(x: &[f32], f0: f32) -> f32 {
        let n = 8192;
        let x = &x[x.len() - n..];
        let window = |i: usize| {
            let t = TAU * i as f32 / n as f32;
            0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
        };
        let mut spectrum: Vec<Complex<f32>> = x.iter().enumerate().map(|(i, v)| Complex::new(v * window(i), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut spectrum);
        let (mut on, mut off) = (0f64, 0f64);
        for (k, c) in spectrum[1..n / 2].iter().enumerate() {
            let hz = (k + 1) as f32 * 48000.0 / n as f32;
            if ((hz / f0).round() * f0 - hz).abs() < 6.0 * 48000.0 / n as f32 {
                on += c.norm_sqr() as f64;
            } else if hz < 18000.0 {
                off += c.norm_sqr() as f64;
            }
        }
        (off / (on + off)) as f32
    }

    fn db(x: f32) -> f32 {
        10.0 * x.max(1e-20).log10()
    }

    #[test]
    fn waveshaping_fm_sync_and_drive_fold_back_little_into_what_is_heard() {
        let base = [(poly::osc(0, poly::WAVE), 2.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0)];
        let source = [(poly::osc(0, poly::WARP_SOURCE), 1.0), (poly::osc(1, poly::ON), 1.0), (poly::osc(1, poly::WAVE), 0.0), (poly::osc(1, poly::LEVEL), 0.0)];
        // C5, and how far under the note what each folds back is kept: Fold was at -42 dB, the Formant
        // at -44, Sync at -46, Drive at -51.
        let cases: [(&str, f32, Vec<(usize, f32)>); 7] = [
            ("Fold", -60.0, vec![(poly::osc(0, poly::WARP), 3.0), (poly::osc(0, poly::WARP_AMOUNT), 60.0)]),
            ("Crush", -45.0, vec![(poly::osc(0, poly::WARP), 5.0), (poly::osc(0, poly::WARP_AMOUNT), 50.0)]),
            ("Sync", -58.0, [vec![(poly::osc(0, poly::WARP), 2.0), (poly::osc(0, poly::WARP_AMOUNT), 40.0)], source.to_vec()].concat()),
            ("FM", -40.0, [vec![(poly::osc(0, poly::WARP), 1.0), (poly::osc(0, poly::WARP_AMOUNT), 50.0)], source.to_vec()].concat()),
            ("Bend", -50.0, vec![(poly::osc(0, poly::WARP), 4.0), (poly::osc(0, poly::WARP_AMOUNT), 60.0)]),
            ("Drive", -55.0, vec![(poly::DRIVE, 80.0)]),
            ("Formant", -52.0, vec![(poly::osc(0, poly::MODE), 1.0), (poly::osc(0, poly::TABLE), 0.0), (poly::osc(0, poly::POSITION), 66.7), (poly::osc(0, poly::FORMANT), 60.0)]),
        ];
        for (name, limit, edits) in cases {
            let params = values(&[base.to_vec(), edits].concat());
            let x = render(&params, &[], &[(0, 72)], 200);
            let f = db(folded(&x, midi_hz(72.0) as f32));
            assert!(f < limit, "{name}: {f:.1} dB folds back");
        }
        // A plain saw, as high as C7, folds back nothing that can be heard.
        let x = render(&values(&base), &[], &[(0, 96)], 200);
        let f = db(folded(&x, midi_hz(96.0) as f32));
        assert!(f < -80.0, "a saw: {f:.1} dB");
    }

    #[test]
    fn less_oversampling_folds_back_more_but_sounds_at_the_same_time() {
        let fold = values(&[(poly::osc(0, poly::WAVE), 2.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0), (poly::osc(0, poly::WARP), 3.0), (poly::osc(0, poly::WARP_AMOUNT), 60.0)]);
        let f = [1, 2, 4].map(|os| db(folded(&render_at(os, &fold, &[], &[(0, 72)], 200), midi_hz(72.0) as f32)));
        assert!(f[0] > f[1] + 6.0 && f[1] > f[2] + 6.0, "Fold at C5 off, 2× and 4×: {f:?} dB");
        // A saw through a lowpass well below the output's Nyquist sounds the same with oversampling
        // off (at 4× a plain voice runs at 2×), and as late, so changing the setting moves nothing.
        let saw = values(&[(poly::osc(0, poly::WAVE), 2.0), (poly::CUTOFF, 4000.0), (poly::RESONANCE, 0.0)]);
        let [off, four] = [1, 4].map(|os| render_at(os, &saw, &[], &[(0, 48)], 40));
        let rms = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt();
        let apart: Vec<f32> = off.iter().zip(&four).map(|(a, b)| a - b).collect();
        let share = rms(&apart) / rms(&four);
        assert!(share < 0.01, "off against 4×: {share}");
    }

    #[test]
    fn a_sample_played_higher_does_not_fold_its_top_back_down() {
        // A 15 kHz tone an octave up is 30 kHz: past what 48 kHz holds, it would fold to 18 kHz.
        let tone: Vec<f32> = (0..48000).map(|i| (TAU * 15000.0 * i as f32 / 48000.0).sin() * 0.5).collect();
        let buffer = Arc::new(AudioBuffer::new(48000, tone.clone(), tone));
        ensure_sample_mips(&buffer);
        let params = values(&[(poly::osc(0, poly::MODE), 2.0), (poly::osc(0, poly::ROOT), 60.0), (poly::osc(0, poly::LOOP), 1.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0)]);
        let samples = [Some(buffer)];
        let at_root = render(&params, &samples, &[(0, 60)], 100);
        let up = render(&params, &samples, &[(0, 72)], 100);
        let rms = |x: &[f32]| (x[3200..].iter().map(|v| v * v).sum::<f32>() / (x.len() - 3200) as f32).sqrt();
        assert!(rms(&at_root) > 0.01, "at its root it plays: {}", rms(&at_root));
        assert!(rms(&up) < rms(&at_root) * 0.01, "an octave up, nothing folds back: {} against {}", rms(&up), rms(&at_root));
    }

    #[test]
    fn a_voice_taken_for_a_new_note_fades_out_rather_than_clicking() {
        // A low sine held on every voice, then one more note: the oldest gives way. Sines this low move
        // little from one sample to the next, so a voice cut off would stand out.
        let params = values(&[(poly::osc(0, poly::WAVE), 0.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0), (poly::ATTACK, 0.0)]);
        let mut notes: Vec<(u64, u8)> = (0..VOICES as u64).map(|k| (k * 4, 24 + k as u8)).collect();
        notes.push((200, 23));
        let x = render(&params, &[], &notes, 260);
        // The largest jump from one sample to the next around the new note, against the largest
        // while every voice plays.
        let jump = |range: std::ops::Range<usize>| x[range].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
        let steady = jump(150 * 64..199 * 64);
        let taken = jump(200 * 64..206 * 64);
        assert!(taken < steady * 1.5, "no click: {taken} against {steady} while steady");
    }

    /// Oscillator 1's parameters over an open filter, then `more`.
    fn plain(osc: &[(usize, f32)], more: &[(usize, f32)]) -> Vec<f32> {
        let mut edits = vec![(poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0)];
        edits.extend(osc.iter().map(|(field, v)| (poly::osc(0, *field), *v)));
        edits.extend(more);
        values(&edits)
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    /// The energy of `x`'s last 32768 samples from `lo` to `hi` Hz, in dB against all of it.
    fn share(x: &[f32], lo: f32, hi: f32) -> f32 {
        let x = &x[x.len() - 32768..];
        let window = |i: usize| {
            let t = TAU * i as f32 / 32768.0;
            0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
        };
        let mut spectrum: Vec<Complex<f32>> = x.iter().enumerate().map(|(i, v)| Complex::new(v * window(i), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(32768).process(&mut spectrum);
        let energy = |lo: f32, hi: f32| spectrum[(lo * 32768.0 / 48000.0) as usize..(hi * 32768.0 / 48000.0) as usize].iter().map(|c| c.norm_sqr()).sum::<f32>();
        db(energy(lo, hi) / energy(0.0, 24000.0))
    }

    #[test]
    fn a_chord_over_a_chord_fades_out_every_voice_it_takes() {
        // Eight notes at once with every voice playing: past the four spare voices there were, the
        // rest were cut off, a step of 0.11 where the new notes' own is 0.03.
        let params = plain(&[(poly::WAVE, 0.0)], &[(poly::ATTACK, 0.0)]);
        let mut notes: Vec<(u64, u8)> = (0..VOICES as u64).map(|k| (k * 4, 24 + k as u8)).collect();
        notes.extend((0..8).map(|k| (200, 40 + k as u8)));
        let x = render(&params, &[], &notes, 230);
        let step = x[199 * 64..206 * 64].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
        assert!(step < 0.05, "{step}");
    }

    #[test]
    fn unison_beats_no_pattern_and_leaves_both_sides_in_tune() {
        // Seven saws spread evenly beat together every 0.8 s, over and over: the level's swell a
        // while later was the same as now to 0.97.
        let params = plain(&[(poly::WAVE, 2.0), (poly::UNISON, 7.0), (poly::DETUNE, 30.0)], &[]);
        let x = render(&params, &[], &[(0, 57)], 7500);
        let swell: Vec<f32> = x[4800..].chunks(1200).map(rms).collect();
        let mean = swell.iter().sum::<f32>() / swell.len() as f32;
        let swell: Vec<f32> = swell.iter().map(|v| v - mean).collect();
        let again = |lag: usize| {
            let (a, b) = (&swell[..swell.len() - lag], &swell[lag..]);
            let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
            dot(a, b) / (dot(a, a) * dot(b, b)).sqrt()
        };
        let most = (12..160).map(again).fold(-1f32, f32::max);
        assert!(most < 0.8, "{most}");
        // Evenly spread, the left was 6 cents flat and the right as sharp at Detune 15 and the Width
        // an oscillator has.
        for (count, voices) in SPREADS.iter().enumerate().skip(3) {
            let side = |right: bool| {
                let power = |pan: f64| if right { pan_gains(pan * 0.7).1.powi(2) } else { pan_gains(pan * 0.7).0.powi(2) };
                voices.iter().map(|(pitch, pan)| pitch * power(*pan)).sum::<f64>() / voices.iter().map(|(_, pan)| power(*pan)).sum::<f64>()
            };
            assert!((side(true) - side(false)).abs() * 15.0 < 1.5, "{} voices: {} and {}", count + 1, side(false), side(true));
        }
    }

    #[test]
    fn grains_past_as_many_as_there_is_room_for_wait_rather_than_cut_others_off() {
        // A tone in grains of 200 ms, 200 a second: 40 at once, where there is room for 24. Cut off
        // halfway, they left -27 dB of clicks over the tone.
        let tone: Vec<f32> = (0..96000).map(|i| (TAU * 261.63 * i as f32 / 48000.0).sin() * 0.5).collect();
        let buffer = Arc::new(AudioBuffer::new(48000, tone.clone(), tone));
        ensure_sample_mips(&buffer);
        let params = plain(&[(poly::MODE, 3.0), (poly::ROOT, 60.0), (poly::GRAIN_SIZE, 200.0), (poly::GRAIN_DENSITY, 200.0), (poly::GRAIN_SPRAY, 20.0), (poly::POSITION, 40.0)], &[]);
        let x = render(&params, &[Some(buffer)], &[(0, 60)], 900);
        let rest = share(&x, 500.0, 24000.0);
        assert!(rest < -50.0, "{rest:.1} dB");
    }

    #[test]
    fn additive_partials_come_back_when_a_note_slides_down() {
        // C8 slid to C3: the partials above what is heard at C8 stayed silent, 121 dB down.
        let osc = [(poly::MODE, 4.0), (poly::HARMONICS, 32.0), (poly::PHASE, 1.0)];
        let slid = render(&plain(&osc, &[(poly::VOICES, poly::MONO as f32), (poly::GLIDE, 20.0)]), &[], &[(0, 108), (20, 48)], 900);
        let struck = render(&plain(&osc, &[]), &[], &[(0, 48)], 900);
        let hz = midi_hz(48.0) as f32 * 16.0;
        let (slid, struck) = (share(&slid, hz - 20.0, hz + 20.0), share(&struck, hz - 20.0, hz + 20.0));
        assert!((slid - struck).abs() < 1.0, "partial 16: {slid:.1} dB slid, {struck:.1} struck");
    }

    #[test]
    fn noise_is_as_loud_whatever_the_oversampling() {
        // -28 dB with it off, -32 at twice, -35 at four times (which Drive turns on).
        let level = |oversample: usize, drive: f32| {
            let params = values(&[(poly::osc(0, poly::LEVEL), 0.0), (poly::NOISE_LEVEL, 50.0), (poly::NOISE_SUSTAIN, 100.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0), (poly::DRIVE, drive)]);
            let x = render_at(oversample, &params, &[], &[(0, 60)], 900);
            20.0 * rms(&x[x.len() - 32768..]).log10() + share(&x, 20.0, 12000.0)
        };
        let levels = [level(1, 0.0), level(2, 0.0), level(4, 1.0)];
        assert!(levels.iter().all(|l| (l - levels[1]).abs() < 1.0), "{levels:?}");
    }

    #[test]
    fn drive_keeps_the_level_it_is_played_at() {
        // Full drive was 5.7 dB quieter than none on a saw.
        let level = |drive: f32| 20.0 * rms(&render(&plain(&[(poly::WAVE, 2.0)], &[(poly::DRIVE, drive)]), &[], &[(0, 48)], 200)[6400..]).log10();
        let none = level(0.0);
        for drive in [5.0, 20.0, 50.0, 100.0] {
            assert!((level(drive) - none).abs() < 2.5, "Drive {drive}: {:.1} dB against {none:.1}", level(drive));
        }
    }

    #[test]
    fn a_sine_modulating_itself_stays_a_tone() {
        // A saw-like wave at a sixth, where hunting from sample to sample made it hiss at -35 dB.
        let params = plain(&[(poly::WAVE, 0.0), (poly::WARP, 1.0), (poly::WARP_SOURCE, 0.0), (poly::WARP_AMOUNT, 16.0)], &[]);
        let f = db(folded(&render(&params, &[], &[(0, 57)], 200), midi_hz(57.0) as f32));
        assert!(f < -70.0, "{f:.1} dB");
    }

    #[test]
    fn what_moves_a_voice_glides() {
        // A sine moved in steps every 16 samples buzzed at 3 kHz: what there is above 2 kHz, where
        // neither the sine nor what moves it has anything.
        let sine = (poly::WAVE, 0.0);
        let lfo = |rate: f32| [(poly::lfo(0, poly::LFO_ON), 1.0), (poly::lfo(0, poly::LFO_RATE), rate)];
        let level = [lfo(8.0).to_vec(), vec![(poly::slot(0, poly::MOD_SOURCE), 1.0), (poly::slot(0, poly::MOD_TARGET), 17.0), (poly::slot(0, poly::MOD_AMOUNT), 60.0)]].concat();
        let comb = [lfo(2.0).to_vec(), vec![(poly::FILTER, poly::COMB as f32), (poly::RESONANCE, 60.0), (poly::CUTOFF, 300.0), (poly::KEY_TRACK, 0.0), (poly::lfo(0, poly::LFO_SHAPE), 1.0), (poly::lfo(0, poly::LFO_CUTOFF), 40.0)]].concat();
        // It was -51 dB for the level, -58 for the comb.
        for (name, more, limit) in [("an oscillator's level", level, -80.0), ("a comb's cutoff", comb, -78.0)] {
            let zipper = share(&render(&plain(&[sine, (poly::LEVEL, 50.0)], &more), &[], &[(0, 45)], 1200), 2000.0, 23900.0);
            assert!(zipper < limit, "{name}: {zipper:.1} dB");
        }
    }

    #[test]
    fn a_notes_pressure_glides_from_block_to_block() {
        // Pressure mapped to the volume, a new value every block, stepped it: a buzz at the blocks' rate,
        // -57 dB above 1.2 kHz.
        use super::super::dsp::Route;
        let params = plain(&[(poly::WAVE, 0.0)], &[(poly::VOLUME, -24.0)]);
        let scale = crate::model::Device::create("Polysynth", crate::model::Uid(1)).unwrap().params[poly::VOLUME].scale();
        let mut synth = Polysynth::new(48000.0);
        synth.express(&[Route { param: poly::VOLUME, source: crate::model::ModSource::Pressure, amount: 0.8, scale }]);
        synth.note_on(NoteOn::held(45, 0.9).on_channel(2), &params);
        let mut x = Vec::new();
        for frame in 0..900u64 {
            let value = 0.5 - 0.5 * (TAU * 3.0 * frame as f32 * 64.0 / 48000.0).cos();
            synth.expression(Expression { channel: 2, kind: ExpressionKind::Pressure, value });
            let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, &params, &[], &mut block);
            x.extend_from_slice(&block.l);
        }
        let buzz = share(&x, 1200.0, 23900.0);
        assert!(buzz < -85.0, "{buzz:.1} dB");
    }

    #[test]
    fn a_pluck_opens_its_filter_as_it_starts() {
        // A filter envelope without an attack was heard only after the first stretch, 16 samples late:
        // the first 2 ms were 3.4 dB under what follows.
        let params = plain(&[(poly::WAVE, 2.0)], &[(poly::CUTOFF, 200.0), (poly::KEY_TRACK, 0.0), (poly::FILTER_ENV, 80.0), (poly::F_ATTACK, 0.0), (poly::F_DECAY, 200.0), (poly::ATTACK, 0.0)]);
        let x = render(&params, &[], &[(0, 60)], 20);
        let late = 20.0 * (rms(&x[96..480]) / rms(&x[..96])).log10();
        assert!(late < 2.5, "{late:.1} dB");
    }

    #[test]
    fn drift_lets_each_oscillator_wander() {
        // Two saws on one note drifted as one, so the level never moved: 0.03 dB.
        let params = plain(&[(poly::WAVE, 2.0)], &[(poly::osc(1, poly::ON), 1.0), (poly::osc(1, poly::WAVE), 2.0), (poly::osc(1, poly::LEVEL), 80.0), (poly::DRIFT, 20.0)]);
        let x = render(&params, &[], &[(0, 57)], 6000);
        let levels: Vec<f32> = x[4800..].chunks(2400).map(|c| 20.0 * rms(c).log10()).collect();
        let mean = levels.iter().sum::<f32>() / levels.len() as f32;
        let moves = (levels.iter().map(|l| (l - mean).powi(2)).sum::<f32>() / levels.len() as f32).sqrt();
        assert!(moves > 0.7, "{moves:.2} dB");
    }

    #[test]
    fn the_chorus_keeps_the_top() {
        // Its line read in straight lines took 1.1 dB off what is about 15 kHz.
        let top = |amount: f32| share(&render(&plain(&[(poly::WAVE, 5.0)], &[(poly::CHORUS, amount)]), &[], &[(0, 60)], 3000), 14000.0, 16000.0);
        let lost = top(0.0) - top(100.0);
        assert!(lost < 0.8, "{lost:.1} dB");
    }

    #[test]
    fn a_comb_rings_as_long_at_its_top() {
        // Its line read between samples in a straight line dulled it: tuned to D sharp 4, its 16th harmonic
        // fell 60 dB in 0.30 s against its first's 0.36.
        let mut state = FilterState { comb: vec![0.0; (96000.0 / COMB_LOWEST) as usize + 4], ..Default::default() };
        let mut filter = Filter::default();
        filter.aim(poly::COMB, midi_hz(63.0), 0.8, 96000.0, None);
        let ring: Vec<f32> = (0..48000).map(|i| state.run(if i == 0 { 1.0 } else { 0.0 }, &filter.next()) as f32).collect();
        let at = |h: f64, from: usize| {
            let turn = std::f64::consts::TAU * midi_hz(63.0) * h / 96000.0;
            let (re, im) = ring[from..from + 8192].iter().enumerate().fold((0.0, 0.0), |(re, im), (i, v)| (re + *v as f64 * (turn * i as f64).cos(), im + *v as f64 * (turn * i as f64).sin()));
            10.0 * (re * re + im * im).log10()
        };
        let fall = |h: f64| at(h, 0) - at(h, 9600);
        assert!((fall(16.0) - fall(1.0)).abs() < 2.0, "over 0.1 s the first falls {:.1} dB, the sixteenth {:.1}", fall(1.0), fall(16.0));
    }

    #[test]
    fn a_pulse_is_a_true_one_at_any_width() {
        // Between two of the widths there were cycles of, harmonics up to 31 dB too quiet.
        let f = midi_hz(45.0) as f32;
        for position in [22.5, 30.0, 45.0] {
            let x = render(&plain(&[(poly::WAVE, 4.0), (poly::POSITION, position)], &[]), &[], &[(0, 45)], 900);
            let width = 0.5 - 0.46 * position / 100.0;
            let want = |h: f32| (std::f32::consts::PI * h * width).sin().abs() / h;
            let level = |h: f32| share(&x, h * f - 9.0, h * f + 9.0);
            for h in (2..=40).map(|h| h as f32).filter(|h| want(*h) * h > 0.3) {
                let off = level(h) - level(1.0) - 20.0 * (want(h) / want(1.0)).log10();
                assert!(off.abs() < 1.5, "harmonic {h} at {position} %: {off:.1} dB off");
            }
        }
    }

    #[test]
    fn a_sample_played_lower_keeps_its_top_and_gets_no_mirror_of_it() {
        // 12 kHz nineteen semitones down: its mirror image was 29 dB under it.
        let tone: Vec<f32> = (0..96000).map(|i| (TAU * 12000.0 * i as f32 / 48000.0).sin() * 0.5).collect();
        let buffer = Arc::new(AudioBuffer::new(48000, tone.clone(), tone));
        ensure_sample_mips(&buffer);
        let x = render(&plain(&[(poly::MODE, 2.0), (poly::ROOT, 60.0)], &[]), &[Some(buffer)], &[(0, 41)], 700);
        let mirror = share(&x, 5000.0, 23900.0);
        assert!(mirror < -55.0, "{mirror:.1} dB");
    }

    #[test]
    fn a_note_let_go_with_no_release_ends_without_a_click() {
        // Its steepest bend, against a note's that is held: cut off at the top of its wave, 100 times.
        let params = plain(&[(poly::WAVE, 0.0)], &[(poly::RELEASE, 0.0), (poly::ATTACK, 5.0)]);
        let bend = |off: usize| {
            let mut synth = Polysynth::new(48000.0);
            let mut x = Vec::new();
            for frame in 0..60 {
                if frame == 0 {
                    synth.note_on(NoteOn::held(40, 0.9), &params);
                }
                if frame == off {
                    synth.release_all();
                }
                let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame as u64 * 64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                let mut block = Block::default();
                synth.render(&ctx, &params, &[], &mut block);
                x.extend_from_slice(&block.l);
            }
            x[1280..].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max)
        };
        let most = (30..40).map(bend).fold(0f32, f32::max);
        assert!(most < 0.05, "a step of {most}");
    }

    #[test]
    fn the_24_db_filters_cut_twice_as_steeply() {
        // Two octaves over the cutoff, a 12 dB filter is down about 24 dB, a 24 dB one about 48.
        let level = |filter: f32| {
            let params = values(&[(poly::osc(0, poly::WAVE), 0.0), (poly::CUTOFF, 500.0), (poly::RESONANCE, 0.0), (poly::KEY_TRACK, 0.0), (poly::FILTER, filter)]);
            let x = render(&params, &[], &[(0, 84)], 120);
            let tail = &x[x.len() - 4096..];
            (tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32).sqrt()
        };
        let open = {
            let params = values(&[(poly::osc(0, poly::WAVE), 0.0), (poly::CUTOFF, 20000.0), (poly::RESONANCE, 0.0)]);
            let x = render(&params, &[], &[(0, 84)], 120);
            let tail = &x[x.len() - 4096..];
            (tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32).sqrt()
        };
        // C6 is 1047 Hz: a sine a little over an octave above the cutoff.
        let (twelve, twenty_four) = (20.0 * (level(0.0) / open).log10(), 20.0 * (level(3.0) / open).log10());
        assert!(twenty_four < twelve - 10.0, "24 dB: {twenty_four:.1} dB, 12 dB: {twelve:.1} dB");
    }

    #[test]
    fn the_output_bends_over_softly_instead_of_clipping() {
        use super::super::dsp::soft_clip;
        assert_eq!(soft_clip(0.5), 0.5, "under the knee, as it is");
        assert_eq!(soft_clip(-0.9), -0.9);
        assert!(soft_clip(1.2) < 1.0 && soft_clip(1.2) > 0.95, "{}", soft_clip(1.2));
        assert!(soft_clip(10.0) <= 1.0 && soft_clip(-10.0) >= -1.0);
        assert!((soft_clip(0.9001) - 0.9001).abs() < 1e-4, "no corner at the knee");
    }
}

