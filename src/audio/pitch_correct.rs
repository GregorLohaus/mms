//! Pitch Correct: pulls a sung (or any one-voiced) line to the notes of a scale.
//!
//! It finds the pitch with YIN (de Cheveigné and Kawahara): the difference of the sound with itself
//! a period later is least at the period, and the first lag where it dips under a threshold (as a
//! share of its mean so far) is taken, so a strong second harmonic doesn't pass for the note. Where
//! nothing dips far enough (breath, consonants, noise) or it is silent, there is no pitch and the
//! sound passes as it is.
//!
//! What pitch it makes of it follows Dynamic Pitch Warping (Perrotin and d'Alessandro, ACM TOCHI
//! 23(3), 2016): the pitch is warped toward the nearest note of the scale by a curve through that
//! note and the scale's notes either side of it (its eq. 1), bent so that the pitch sung comes out
//! on the note (eq. 2, here for notes unevenly apart). The correction starts only once the pitch
//! has stayed within the Tolerance for the Humanize time (the paper's detection interval and
//! critical time), and bends in over the Speed (its transition time). Reaching the next note of
//! the scale lets the correction go, where the curve meets the line again so nothing jumps. The
//! paper warps the pitch itself; here the curve moves the pitch as it is on average over the
//! Humanize time, and the pitch with it, so a vibrato or a scoop, faster than that, is kept as it
//! was sung around a centre that is put on the note.
//!
//! It moves the pitch by pitch-synchronous overlap-add (TD-PSOLA): two-period grains taken at
//! each pulse of the voice (where it is loudest each period) and laid down a corrected period
//! apart. Each grain keeps the shape a period of the voice has, so its formants (the throat and
//! mouth) stay where they were and only the note moves. Where there is no pitch the grains are
//! 5 ms apart and laid down where they were taken, which gives the input back exactly, as does a
//! correction of nothing.
//!
//! It is late by the YIN frame's reach past the middle it finds a pitch for, a grain's reach past
//! that, and a quarter period to find the pulse in, all of the longest period it finds (that of
//! 70 Hz): 1548 samples at 48 kHz. It says so (`latency`) so the mix lines up.

use std::collections::VecDeque;
use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

use super::dsp::{Block, Context, Effect, Glides, param};
use crate::model::pitch_correct as pc;

/// The lowest and highest pitch it finds, in Hz: under a bass's low D to over a soprano's top C.
pub const LOWEST: f64 = 70.0;
pub const HIGHEST: f64 = 1100.0;
/// The share of its mean the difference must dip under for a lag to be taken as the period.
const DIP: f64 = 0.15;
/// How far it may stay above nothing at the period and still be a pitch: to start one, to go on.
const VOICED: f64 = 0.25;
const STILL_VOICED: f64 = 0.35;
/// Mean square under which it is silence (−60 dBFS).
const SILENT: f64 = 1e-6;
/// How long the window the difference sums over is, against the longest period.
const WINDOW_NUM: usize = 3;
const WINDOW_DEN: usize = 2;
/// How often the pitch is found, in seconds.
const HOP: f64 = 0.004;
/// How far apart grains are where there is no pitch, in seconds.
const UNVOICED: f64 = 0.005;
/// How many found pitches are kept: what a grain may still reach back to, and more.
const KEPT: usize = 96;
/// Room for the marks kept (six of the longest periods at the shortest period, and more), so none
/// is made while it plays.
const MARKS: usize = 256;

/// The longest period it finds, in samples at `rate`.
pub fn longest(rate: f64) -> usize {
    (rate / LOWEST).ceil() as usize
}

/// How late it is at `rate`: two and a quarter of the longest periods (the YIN frame past the
/// middle it finds a pitch for, a grain's reach past that, and a quarter period to look for the
/// voice's pulse in), and the four samples it reads between.
pub fn latency(rate: f64) -> usize {
    let longest = longest(rate);
    2 * longest + longest.div_ceil(4) + 4
}

/// A MIDI note number as a frequency's pitch, and back.
fn note(hz: f64) -> f64 {
    69.0 + 12.0 * (hz / 440.0).log2()
}

/// Finds a frame's period by YIN, its difference function computed through FFTs.
struct Yin {
    /// The shortest and longest lag looked at, and the window the difference sums over.
    shortest: usize,
    longest: usize,
    window: usize,
    forward: Arc<dyn Fft<f64>>,
    inverse: Arc<dyn Fft<f64>>,
    /// The window's weights (a Hann), and their spectrum.
    weights: Vec<f64>,
    weighted: Vec<Complex<f64>>,
    a: Vec<Complex<f64>>,
    b: Vec<Complex<f64>>,
    c: Vec<Complex<f64>>,
    scratch: Vec<Complex<f64>>,
    /// The difference at each lag, and its share of its mean so far.
    raw: Vec<f64>,
    d: Vec<f64>,
}

impl Yin {
    fn new(rate: f64) -> Self {
        let longest = longest(rate);
        let window = longest * WINDOW_NUM / WINDOW_DEN;
        let size = (window + longest).next_power_of_two();
        let mut planner = FftPlanner::new();
        let forward = planner.plan_fft_forward(size);
        let inverse = planner.plan_fft_inverse(size);
        let mut scratch = vec![Complex::new(0.0, 0.0); forward.get_inplace_scratch_len().max(inverse.get_inplace_scratch_len())];
        let weights: Vec<f64> = (0..window).map(|j| 0.5 - 0.5 * (std::f64::consts::TAU * (j as f64 + 0.5) / window as f64).cos()).collect();
        let mut weighted: Vec<Complex<f64>> = (0..size).map(|j| Complex::new(weights.get(j).copied().unwrap_or(0.0), 0.0)).collect();
        forward.process_with_scratch(&mut weighted, &mut scratch);
        Self {
            shortest: ((rate / HIGHEST).floor() as usize).max(2),
            longest,
            window,
            forward,
            inverse,
            weights,
            weighted,
            a: vec![Complex::new(0.0, 0.0); size],
            b: vec![Complex::new(0.0, 0.0); size],
            c: vec![Complex::new(0.0, 0.0); size],
            scratch,
            raw: vec![0.0; longest + 2],
            d: vec![0.0; longest + 2],
        }
    }

    /// How long a frame it takes.
    fn frame(&self) -> usize {
        self.window + self.longest
    }

    /// The period of `x` (a frame long) in samples, between samples, and how far from periodic it
    /// is there (0 for a perfectly periodic sound); none when it is silent.
    fn period(&mut self, x: &[f64]) -> Option<(f64, f64)> {
        let (w, most) = (self.window, self.longest);
        if x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64 <= SILENT {
            return None;
        }
        // The difference d(τ) = Σ h[j]·(x[j] − x[j+τ])² over the window, weighted by a Hann h so
        // what enters and leaves its edges doesn't sway it: Σ h·x² + Σ h[j]·x[j+τ]² − 2 Σ h[j]·x[j]·x[j+τ],
        // the lagged sums as correlations through FFTs (both in one inverse, as its real and
        // imaginary parts).
        for (i, v) in self.a.iter_mut().enumerate() {
            *v = Complex::new(if i < w { self.weights[i] * x[i] } else { 0.0 }, 0.0);
        }
        for (i, (b, c)) in self.b.iter_mut().zip(self.c.iter_mut()).enumerate() {
            let v = x.get(i).copied().unwrap_or(0.0);
            (*b, *c) = (Complex::new(v, 0.0), Complex::new(v * v, 0.0));
        }
        self.forward.process_with_scratch(&mut self.a, &mut self.scratch);
        self.forward.process_with_scratch(&mut self.b, &mut self.scratch);
        self.forward.process_with_scratch(&mut self.c, &mut self.scratch);
        for ((a, b), (c, h)) in self.a.iter_mut().zip(&self.b).zip(self.c.iter().zip(&self.weighted)) {
            *a = a.conj() * b + Complex::new(0.0, 1.0) * (h.conj() * c);
        }
        self.inverse.process_with_scratch(&mut self.a, &mut self.scratch);
        let n = self.a.len() as f64;
        let e0: f64 = (0..w).map(|j| self.weights[j] * x[j] * x[j]).sum();
        // d(τ), and its share of its mean up to τ (the cumulative mean normalised difference).
        let mut sum = 0.0;
        self.d[0] = 1.0;
        for tau in 1..=most {
            let (r, lagged) = (self.a[tau].re / n, self.a[tau].im / n);
            let d = (e0 + lagged - 2.0 * r).max(0.0);
            self.raw[tau] = d;
            sum += d;
            self.d[tau] = if sum > 0.0 { d * tau as f64 / sum } else { 1.0 };
        }
        let mut best = None;
        let mut tau = self.shortest;
        while tau < most {
            if self.d[tau] < DIP {
                while tau + 1 < most && self.d[tau + 1] < self.d[tau] {
                    tau += 1;
                }
                best = Some(tau);
                break;
            }
            tau += 1;
        }
        let tau = best.unwrap_or_else(|| (self.shortest..most).min_by(|a, b| self.d[*a].total_cmp(&self.d[*b])).unwrap_or(most - 1));
        // Between samples: a parabola through the difference about the dip.
        let (p, c, q) = (self.raw[tau - 1], self.raw[tau], self.raw[tau + 1]);
        let bend = p - 2.0 * c + q;
        let shift = if bend > 0.0 { (0.5 * (p - q) / bend).clamp(-1.0, 1.0) } else { 0.0 };
        Some((tau as f64 + shift, self.d[tau]))
    }
}

/// What the correction is asked for.
#[derive(Clone, Copy)]
struct Settings {
    /// The notes it pulls to, a bit for each of the twelve.
    mask: u16,
    /// How long a correction takes to bend in, and how long a pitch must hold before it starts,
    /// in seconds.
    speed: f64,
    humanize: f64,
    /// The width of the bands a pitch must hold within, in semitones.
    tolerance: f64,
    amount: f64,
}

impl Settings {
    fn has(&self, note: f64) -> bool {
        self.mask & 1 << (note.round() as i64).rem_euclid(12) != 0
    }

    /// The note of the scale nearest `x`.
    fn nearest(&self, x: f64) -> f64 {
        let base = x.round();
        (0..=12).flat_map(|d| [base - d as f64, base + d as f64]).filter(|p| self.has(*p)).min_by(|a, b| (a - x).abs().total_cmp(&(b - x).abs())).unwrap_or(base)
    }

    /// The scale's notes below and above `note`.
    fn around(&self, note: f64) -> (f64, f64) {
        let below = (1..=12).map(|d| note - d as f64).find(|p| self.has(*p)).unwrap_or(note - 12.0);
        let above = (1..=12).map(|d| note + d as f64).find(|p| self.has(*p)).unwrap_or(note + 12.0);
        (below, above)
    }
}

/// The warping curve on 0–1 (the scale's note below to the one above): bent by `c`, straight at 0.
/// It is the paper's eq. 1, `y = log((e^{2γδ} − 1)(x/δ + 1)/2 + 1)/γ − δ`, put on 0–1 with c = 2γδ.
fn warp(u: f64, c: f64) -> f64 {
    if c.abs() < 1e-9 { u } else { (c.exp_m1() * u).ln_1p() / c }
}

/// The bend that takes `u` to `v` (the paper's eq. 2, for any two notes either side): the curve
/// rises with `c` from 0 toward 1 wherever it is, so it is found by halving.
fn bend(u: f64, v: f64) -> f64 {
    let (mut lo, mut hi) = (-60.0, 60.0);
    for _ in 0..80 {
        let mid = 0.5 * (lo + hi);
        if warp(u, mid) < v { lo = mid } else { hi = mid }
    }
    0.5 * (lo + hi)
}

/// How many pitches found a note's average is taken over at most (two seconds of them).
const HEARD: usize = 512;

/// Dynamic Pitch Warping: what pitch to give each pitch found, as the paper's algorithms 1 to 3
/// do, for the pitch as it is on average over the Humanize time.
#[derive(Default)]
struct Dpw {
    /// The pitches found since the note started, newest last (at most `HEARD`).
    heard: VecDeque<f64>,
    /// The note it pulls to and the scale's notes either side of it.
    target: f64,
    below: f64,
    above: f64,
    /// The curve's bend now; while it bends, from what toward what and for how long so far.
    bend: f64,
    from: f64,
    goal: f64,
    elapsed: f64,
    bending: bool,
    /// Where the average was when it last moved more than the Tolerance, how long it has stayed
    /// within it since, and whether that was the Humanize time, so it is held to the note.
    anchor: f64,
    held: f64,
    holding: bool,
}

impl Dpw {
    fn aim(&mut self, x: f64, s: &Settings) {
        self.target = s.nearest(x);
        (self.below, self.above) = s.around(self.target);
    }

    /// Where on the curve's span `x` is, and where the note is.
    fn place(&self, x: f64) -> (f64, f64) {
        let span = self.above - self.below;
        (((x - self.below) / span).clamp(1e-9, 1.0 - 1e-9), (self.target - self.below) / span)
    }

    /// The curve through the scale's notes either side, bent by `bend`, at `x`.
    fn curve(&self, x: f64, bend: f64) -> f64 {
        self.below + (self.above - self.below) * warp(self.place(x).0, bend)
    }

    /// The pitch found over the last `seconds` (at `dt` apart), weighted most in the middle (a
    /// triangle, which lets less of a vibrato through than an even average).
    fn average(&self, seconds: f64, dt: f64) -> f64 {
        let k = ((seconds / dt).round() as usize).clamp(1, self.heard.len());
        let (mut sum, mut weight) = (0.0, 0.0);
        for (i, x) in self.heard.iter().rev().take(k).enumerate() {
            let w = 1.0 - ((2.0 * i as f64 + 1.0) / k as f64 - 1.0).abs();
            sum += w * x;
            weight += w;
        }
        sum / weight
    }

    /// The pitch to make of `x` (a MIDI note number, between notes), found `dt` seconds after the
    /// last; none for no pitch, which lets it go.
    fn step(&mut self, x: Option<f64>, dt: f64, s: &Settings) -> f64 {
        let Some(x) = x else {
            self.heard.clear();
            return 0.0;
        };
        let fresh = self.heard.is_empty();
        if self.heard.len() == HEARD {
            self.heard.pop_front();
        }
        self.heard.push_back(x);
        let mean = self.average(s.humanize, dt);
        if fresh || !s.has(self.target) {
            // A note's start (or the scale changed under it): aimed at the note nearest, not yet
            // corrected.
            *self = Self { heard: std::mem::take(&mut self.heard), anchor: mean, ..Self::default() };
            self.aim(mean, s);
        } else if mean <= self.below || mean >= self.above {
            // Reached the next note of the scale: the curve is straight there, so letting go of it
            // and aiming at the note nearest now doesn't jump.
            self.aim(mean, s);
            (self.bend, self.bending, self.anchor, self.held, self.holding) = (0.0, false, mean, 0.0, false);
        } else if (mean - self.anchor).abs() > s.tolerance {
            (self.anchor, self.held, self.holding) = (mean, 0.0, false);
        } else {
            self.held += dt;
        }
        let (u, v) = self.place(mean);
        if !self.holding && self.held >= s.humanize {
            // Held within the Tolerance for the Humanize time: corrected, the curve bending in
            // over the Speed from where it was (the paper's trigger).
            self.holding = true;
            (self.from, self.elapsed, self.bending) = (self.bend, 0.0, true);
        }
        if self.holding {
            // While it holds, the curve follows it so it stays on the note.
            self.goal = bend(u, v);
        }
        if self.bending {
            self.elapsed += dt;
            let k = if s.speed <= 0.0 { 1.0 } else { (self.elapsed / s.speed).min(1.0) };
            self.bend = self.from + (self.goal - self.from) * k;
            self.bending = k < 1.0;
        } else if self.holding {
            self.bend = self.goal;
        }
        // The average is moved by the curve, and the pitch with it: what moves faster than the
        // Humanize time (a vibrato, a scoop) is kept as it was sung.
        x + (self.curve(mean, self.bend) - mean) * s.amount
    }
}

/// A pitch found, at the middle of what it was found in.
#[derive(Clone, Copy, Debug, Default)]
struct Found {
    at: f64,
    /// The period in samples, 0 for no pitch.
    period: f64,
    /// The pitch found, what is made of it, and the note it is pulled to, as MIDI note numbers.
    pitch: f64,
    out: f64,
    target: f64,
}

pub struct PitchCorrect {
    rate: f64,
    latency: usize,
    hop: usize,
    unvoiced: f64,
    /// What came in, both sides and mixed to one, by sample (a ring).
    input: [Vec<f64>; 3],
    /// The grains laid down and their windows summed, by sample (a ring).
    sum: [Vec<f64>; 3],
    ring: usize,
    /// Samples taken in.
    n: i64,
    since: usize,
    yin: Yin,
    frame: Vec<f64>,
    found: VecDeque<Found>,
    dpw: Dpw,
    /// Where grains are taken from, each with its half-width; the next to take.
    marks: VecDeque<(f64, f64)>,
    next_mark: f64,
    /// Where the next grain is laid down.
    next_grain: f64,
    /// A shift in semitones that replaces the correction, for tests.
    fixed: Option<f64>,
    glides: Glides,
    last: Option<super::Probe>,
}

impl PitchCorrect {
    pub fn new(rate: f64) -> Self {
        let yin = Yin::new(rate);
        let ring = (8 * longest(rate) + 1024).next_power_of_two();
        Self {
            rate,
            latency: latency(rate),
            hop: ((rate * HOP).round() as usize).max(1),
            unvoiced: (rate * UNVOICED).round().max(8.0),
            input: [vec![0.0; ring], vec![0.0; ring], vec![0.0; ring]],
            sum: [vec![0.0; ring], vec![0.0; ring], vec![0.0; ring]],
            ring,
            n: 0,
            since: 0,
            frame: vec![0.0; yin.frame()],
            yin,
            found: VecDeque::with_capacity(KEPT + 1),
            dpw: Dpw { heard: VecDeque::with_capacity(HEARD), ..Dpw::default() },
            marks: VecDeque::with_capacity(MARKS),
            next_mark: 0.0,
            next_grain: 0.0,
            fixed: None,
            glides: Glides::new(),
            last: None,
        }
    }

    fn slot(&self, i: i64) -> usize {
        i.rem_euclid(self.ring as i64) as usize
    }

    /// The input at `pos`, between samples by a cubic (Catmull-Rom) through the four about it.
    fn read(&self, pos: f64) -> [f64; 2] {
        let i = pos.floor();
        let f = pos - i;
        let i = i as i64;
        let at = |k: i64, c: usize| self.input[c][self.slot(k)];
        if f < 1e-12 {
            return [at(i, 0), at(i, 1)];
        }
        [0, 1].map(|c| {
            let (y0, y1, y2, y3) = (at(i - 1, c), at(i, c), at(i + 1, c), at(i + 2, c));
            y1 + 0.5 * f * (y2 - y0 + f * (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3 + f * (3.0 * (y1 - y2) + y3 - y0)))
        })
    }

    /// What was found about `t` (in samples taken in), between the two either side.
    fn about(&self, t: f64) -> Option<(Found, Found, f64)> {
        let (first, last) = (self.found.front()?, self.found.back()?);
        if t <= first.at {
            return Some((*first, *first, 0.0));
        }
        if t >= last.at {
            return Some((*last, *last, 0.0));
        }
        let i = self.found.partition_point(|f| f.at <= t);
        let (a, b) = (self.found[i - 1], self.found[i]);
        Some((a, b, (t - a.at) / (b.at - a.at)))
    }

    /// The period at `t`: between the two found either side when both are pitches, else the
    /// nearer's; 0 for no pitch.
    fn period(&self, t: f64) -> f64 {
        match self.about(t) {
            Some((a, b, k)) if a.period > 0.0 && b.period > 0.0 => a.period + (b.period - a.period) * k,
            Some((a, b, k)) => if k < 0.5 { a.period } else { b.period },
            None => 0.0,
        }
    }

    /// How far, in semitones, the pitch is moved at `t`.
    fn shift(&self, t: f64) -> f64 {
        if let Some(shift) = self.fixed {
            return if self.period(t) > 0.0 { shift } else { 0.0 };
        }
        let moved = |f: &Found| if f.period > 0.0 { f.out - f.pitch } else { 0.0 };
        self.about(t).map_or(0.0, |(a, b, k)| moved(&a) + (moved(&b) - moved(&a)) * k)
    }

    /// Finds the pitch of the frame that ends with the newest sample, and what to make of it.
    fn find(&mut self, settings: &Settings) {
        let len = self.frame.len();
        for (k, v) in self.frame.iter_mut().enumerate() {
            *v = self.input[2][(self.n - len as i64 + k as i64).rem_euclid(self.ring as i64) as usize];
        }
        let voiced = self.found.back().is_some_and(|f| f.period > 0.0);
        let found = self.yin.period(&self.frame).filter(|(_, aperiodic)| *aperiodic < if voiced { STILL_VOICED } else { VOICED });
        let period = found.map_or(0.0, |(p, _)| p);
        // The difference compares the window with itself a period on: its middle is half of both on.
        let lag = if period > 0.0 { period } else { self.yin.longest as f64 };
        let at = (self.n - len as i64) as f64 + (self.yin.window as f64 + lag) * 0.5;
        let pitch = (period > 0.0).then(|| note(self.rate / period));
        let out = self.dpw.step(pitch, self.hop as f64 / self.rate, settings);
        let target = if pitch.is_some() { self.dpw.target } else { 0.0 };
        self.found.push_back(Found { at, period, pitch: pitch.unwrap_or(0.0), out, target });
        while self.found.len() > KEPT {
            self.found.pop_front();
        }
    }

    /// Lays down a grain centred at `at`, taken from mark `from` with half-width `half`, from
    /// sample `first` on (what is before has come out).
    fn grain(&mut self, at: f64, from: f64, half: f64, first: i64) {
        let (lo, hi) = (((at - half).floor() as i64 + 1).max(first), (at + half).ceil() as i64 - 1);
        for k in lo..=hi {
            let u = (k as f64 - at) / half;
            if u.abs() >= 1.0 {
                continue;
            }
            let w = 0.5 + 0.5 * (std::f64::consts::PI * u).cos();
            let [l, r] = self.read(from + (k as f64 - at));
            let s = self.slot(k);
            self.sum[0][s] += l * w;
            self.sum[1][s] += r * w;
            self.sum[2][s] += w;
        }
    }

    /// Where within `reach` of `t` the sound is loudest over a tenth of a `period`: a voice's
    /// pulse, where each period starts. Grains taken there hold one pulse each, so laid down
    /// closer or further apart they give pulses that close or far apart and nothing between.
    fn pulse(&self, t: f64, reach: f64, period: f64) -> f64 {
        let span = ((0.125 * period).round() as i64).max(1);
        let energy = |c: i64| (c - span..=c + span).map(|k| self.input[2][self.slot(k)].powi(2)).sum::<f64>();
        let (lo, hi) = ((t - reach).ceil() as i64, (t + reach).floor() as i64);
        let mut best = (t, energy(t.round() as i64));
        for c in lo..=hi {
            let e = energy(c);
            if e > best.1 {
                best = (c as f64, e);
            }
        }
        best.0
    }

    /// The mark nearest `t`, with its half-width.
    fn nearest_mark(&self, t: f64) -> Option<(f64, f64)> {
        let i = self.marks.partition_point(|m| m.0 < t);
        let after = self.marks.get(i).copied();
        let before = i.checked_sub(1).map(|j| self.marks[j]);
        match (before, after) {
            (Some(b), Some(a)) => Some(if t - b.0 <= a.0 - t { b } else { a }),
            (b, a) => b.or(a),
        }
    }

    /// One sample: takes in `l` and `r` and gives what comes out `latency` samples later.
    fn tick(&mut self, l: f64, r: f64, settings: &Settings) -> [f64; 2] {
        let s = self.slot(self.n);
        (self.input[0][s], self.input[1][s], self.input[2][s]) = (l, r, 0.5 * (l + r));
        self.n += 1;
        self.since += 1;
        if self.since >= self.hop && self.n >= self.frame.len() as i64 {
            self.since = 0;
            self.find(settings);
        }
        let newest = self.n as f64;
        // Marks a period apart, each on the loudest moment within a quarter period of where it
        // would be (5 ms apart where there is no pitch), as far as a grain on them can be read.
        loop {
            let period = self.period(self.next_mark);
            let (half, reach) = if period > 0.0 { (period, 0.25 * period) } else { (self.unvoiced, 0.0) };
            if self.next_mark + reach + half + 3.0 > newest {
                break;
            }
            let at = if reach > 0.0 { self.pulse(self.next_mark, reach, period) } else { self.next_mark };
            self.marks.push_back((at, half));
            self.next_mark = at + half;
        }
        let m = self.n - 1 - self.latency as i64;
        if m < 0 {
            return [0.0, 0.0];
        }
        while self.marks.front().is_some_and(|f| f.0 < m as f64 - 4.0 * self.yin.longest as f64) {
            self.marks.pop_front();
        }
        // Grains laid down a corrected period apart, each taken from the mark nearest where it goes,
        // before the first sample they reach comes out.
        while let Some((from, half)) = self.nearest_mark(self.next_grain) {
            let at = self.next_grain;
            if at - half > m as f64 {
                break;
            }
            self.grain(at, from, half, m);
            let shift = self.shift(at);
            self.next_grain = if shift.abs() < 0.005 {
                // Moving nothing, grains are laid down as the marks were taken, drifting back to
                // where they were taken so the sound lines up with what came in again once a
                // correction is over.
                let offset = at - from;
                let follow = self.marks.iter().find(|k| k.0 > from + 1e-9).map_or(from + half, |k| k.0);
                follow + offset - (0.2 * offset).clamp(-0.01 * half, 0.01 * half)
            } else {
                // A period of the pitch it is moved to, as found now (the mark's was guessed
                // ahead of what was found).
                let period = self.period(at);
                at + if period > 0.0 { period } else { half } / 2f64.powf(shift / 12.0)
            };
        }
        let s = self.slot(m);
        let dry = [self.input[0][s], self.input[1][s]];
        let weight = self.sum[2][s];
        let wet = if weight > 1e-9 { [self.sum[0][s] / weight, self.sum[1][s] / weight] } else { dry };
        (self.sum[0][s], self.sum[1][s], self.sum[2][s]) = (0.0, 0.0, 0.0);
        wet
    }

    /// The pitch found, what is made of it and the note it is pulled to as they are heard now (MIDI
    /// note numbers, 0 for no pitch).
    fn heard(&self) -> [f32; 3] {
        let t = (self.n - 1 - self.latency as i64) as f64;
        match self.about(t) {
            Some((a, b, k)) => {
                let f = if k < 0.5 { a } else { b };
                if f.period <= 0.0 {
                    return [0.0; 3];
                }
                let shift = self.shift(t);
                let pitch = if a.period > 0.0 && b.period > 0.0 { a.pitch + (b.pitch - a.pitch) * k } else { f.pitch };
                [pitch as f32, (pitch + shift) as f32, f.target as f32]
            }
            None => [0.0; 3],
        }
    }
}

impl Effect for PitchCorrect {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let input = super::dsp::peak(buf, ctx.len);
        let glide = self.glides.begin(params, ctx.len);
        let choice = |i: usize| param(params, i, 0.0).round().max(0.0) as usize;
        let settings = Settings {
            mask: pc::mask(choice(pc::SCALE), choice(pc::ROOT), ctx.scale),
            speed: param(params, pc::SPEED, 60.0) / 1000.0,
            humanize: param(params, pc::HUMANIZE, 300.0) / 1000.0,
            tolerance: param(params, pc::TOLERANCE, 10.0) / 100.0,
            amount: (param(params, pc::AMOUNT, 100.0) / 100.0).clamp(0.0, 1.0),
        };
        for i in 0..ctx.len {
            let (l, r) = (buf.l[i] as f64, buf.r[i] as f64);
            let wet = self.tick(l, r, &settings);
            let m = self.n - 1 - self.latency as i64;
            let dry = if m < 0 { [0.0; 2] } else { [self.input[0][self.slot(m)], self.input[1][self.slot(m)]] };
            let mix = (glide.at(pc::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
            buf.l[i] = (dry[0] + (wet[0] - dry[0]) * mix) as f32;
            buf.r[i] = (dry[1] + (wet[1] - dry[1]) * mix) as f32;
        }
        self.last = Some(super::Probe { input, output: super::dsp::peak(buf, ctx.len), gain: 1.0, pitch: self.heard(), ..Default::default() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48000.0;

    /// A voice-like source at `hz` with a vibrato of `depth` cents at `rate` Hz: a band-limited
    /// pulse train, its phase kept exactly, and the pitch it has at each sample.
    fn source(hz: f64, seconds: f64, depth: f64, rate: f64) -> (Vec<f64>, Vec<f64>) {
        let n = (RATE * seconds) as usize;
        let (mut phase, mut x, mut f) = (0.0f64, Vec::with_capacity(n), Vec::with_capacity(n));
        for i in 0..n {
            let t = i as f64 / RATE;
            let freq = hz * 2f64.powf(depth / 1200.0 * (std::f64::consts::TAU * rate * t).sin());
            let harmonics = ((RATE * 0.45) / freq).floor() as usize;
            // A sawtooth's partials: every harmonic, each as loud as 1/k.
            let v: f64 = (1..=harmonics.min(60)).map(|k| (k as f64 * phase).sin() / k as f64).sum();
            x.push(v * 0.3);
            f.push(freq);
            phase += std::f64::consts::TAU * freq / RATE;
        }
        (x, f)
    }

    /// The same through three formants (two-pole resonators at a vowel's F1–F3), as a voice's
    /// throat and mouth shape its pulses.
    fn vowel(x: &[f64]) -> Vec<f64> {
        let mut out = x.to_vec();
        for (f, bw) in [(700.0, 110.0), (1220.0, 120.0), (2600.0, 160.0)] {
            let r = (-std::f64::consts::PI * bw / RATE).exp();
            let (a1, a2) = (2.0 * r * (std::f64::consts::TAU * f / RATE).cos(), -r * r);
            let gain = 1.0 - r;
            let (mut y1, mut y2) = (0.0, 0.0);
            let input = out.clone();
            for (o, v) in out.iter_mut().zip(&input) {
                let y = gain * v + a1 * y1 + a2 * y2;
                (y2, y1) = (y1, y);
                *o = y;
            }
        }
        let peak = out.iter().fold(0f64, |m, v| m.max(v.abs()));
        out.iter().map(|v| v / peak * 0.5).collect()
    }

    fn detect(x: &[f64]) -> Vec<(f64, Option<f64>)> {
        let mut yin = Yin::new(RATE);
        let frame = yin.frame();
        let hop = 192;
        (0..)
            .map(|k| k * hop)
            .take_while(|s| s + frame <= x.len())
            .map(|s| {
                let found = yin.period(&x[s..s + frame]).filter(|(_, a)| *a < VOICED);
                let centre = s as f64 + (yin.window as f64 + found.map_or(yin.longest as f64, |(p, _)| p)) * 0.5;
                (centre, found.map(|(p, _)| RATE / p))
            })
            .collect()
    }

    fn cents(a: f64, b: f64) -> f64 {
        1200.0 * (a / b).log2()
    }

    /// YIN finds the pitch of a sawtooth and of a vowel from 80 to 1000 Hz within 5 cents, steady
    /// and through a 5.5 Hz vibrato of ±30 cents (against the pitch at the middle of what it heard).
    #[test]
    fn the_pitch_is_found_within_five_cents() {
        for hz in [80.0, 110.0, 165.0, 220.0, 330.0, 440.0, 660.0, 1000.0] {
            for depth in [0.0, 30.0] {
                let (saw, f) = source(hz, 1.0, depth, 5.5);
                for (name, x) in [("saw", saw.clone()), ("vowel", vowel(&saw))] {
                    let found = detect(&x);
                    let mut worst = 0f64;
                    for (centre, pitch) in found.iter().skip(4) {
                        let pitch = pitch.unwrap_or_else(|| panic!("{name} {hz} Hz: no pitch at {centre}"));
                        worst = worst.max(cents(pitch, f[*centre as usize]).abs());
                    }
                    assert!(worst < 5.0, "{name} at {hz} Hz, vibrato {depth} ct: off by {worst:.2} ct");
                }
            }
        }
    }

    /// Noise and silence have no pitch.
    #[test]
    fn noise_and_silence_have_no_pitch() {
        let mut state = 99u32;
        let noise: Vec<f64> = (0..48000).map(|_| super::super::dsp::white(&mut state) * 0.3).collect();
        assert!(detect(&noise).iter().all(|(_, p)| p.is_none()), "noise found a pitch");
        let silence = vec![0.0; 48000];
        assert!(detect(&silence).iter().all(|(_, p)| p.is_none()));
        let hiss: Vec<f64> = noise.iter().map(|v| v * 1e-4).collect();
        assert!(detect(&hiss).iter().all(|(_, p)| p.is_none()), "hiss found a pitch");
    }

    fn params(values: &[(usize, f32)]) -> Vec<f32> {
        let device = crate::model::Device::create("Pitch Correct", crate::model::Uid(0)).unwrap();
        let mut p: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        for (i, v) in values {
            p[*i] = *v;
        }
        p
    }

    fn ctx(len: usize, scale: u16) -> Context {
        Context { sample_rate: RATE as f32, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len, tempo: 120.0, playing: true, frame: 0, scale, swing: Default::default(), oversample: 4, behind: 0.0 }
    }

    /// Runs `x` through a Pitch Correct with `params` (a shift instead of a correction when
    /// `fixed`), in blocks; gives what comes out with the latency taken off, and the probes.
    fn run(x: &[f64], params: &[f32], fixed: Option<f64>) -> (Vec<f64>, Vec<super::super::Probe>) {
        let mut device = PitchCorrect::new(RATE);
        device.fixed = fixed;
        let late = latency(RATE);
        let mut out = Vec::with_capacity(x.len() + late);
        let mut probes = Vec::new();
        let padded: Vec<f64> = x.iter().copied().chain(std::iter::repeat_n(0.0, late + 64)).collect();
        for chunk in padded.chunks(64) {
            let mut block = Block::default();
            for (i, v) in chunk.iter().enumerate() {
                block.l[i] = *v as f32;
                block.r[i] = *v as f32;
            }
            device.process(&ctx(chunk.len(), 0), params, &mut block);
            out.extend(block.l[..chunk.len()].iter().map(|v| *v as f64));
            probes.extend(device.probe());
        }
        (out[late..late + x.len()].to_vec(), probes)
    }

    /// The pitch found over `x` at `hz` roughly, in cents from `hz`, at each hop after the first
    /// quarter second.
    fn track(x: &[f64], hz: f64) -> Vec<f64> {
        detect(x).into_iter().filter(|(c, _)| *c > RATE * 0.25 && *c < x.len() as f64 - RATE * 0.05).filter_map(|(_, p)| p).map(|p| cents(p, hz)).collect()
    }

    /// The latency it reports is what it is: a correction of nothing (Amount 0) gives a vowel
    /// back exactly that late, and noise (no pitch) the same, to the sample.
    #[test]
    fn it_is_as_late_as_it_says() {
        let (saw, _) = source(220.0, 1.0, 0.0, 5.5);
        let x = vowel(&saw);
        let (out, _) = run(&x, &params(&[(pc::AMOUNT, 0.0)]), None);
        let err = out.iter().zip(&x).fold(0f64, |m, (a, b)| m.max((a - b).abs()));
        let worst = out.iter().zip(&x).position(|(a, b)| (a - b).abs() == err);
        assert!(err < 1e-6, "a vowel came back off by {err} at {worst:?}");
        let mut state = 7u32;
        let noise: Vec<f64> = (0..48000).map(|_| super::super::dsp::white(&mut state) * 0.3).collect();
        let (out, _) = run(&noise, &params(&[]), None);
        let err = out.iter().zip(&noise).fold(0f64, |m, (a, b)| m.max((a - b).abs()));
        assert!(err < 1e-6, "noise came back off by {err}");
        let device = crate::model::Device::create("Pitch Correct", crate::model::Uid(0)).unwrap();
        assert_eq!(device.builtin_latency(RATE as f32) as usize, latency(RATE));
        assert_eq!(latency(RATE), 1548);
    }

    /// A note sung 35 cents sharp of A comes out on A within 5 cents at full Speed and Amount (Hard
    /// Tune), and with the Natural settings once it has held; the probe says so.
    #[test]
    fn a_detuned_note_is_pulled_onto_the_scale() {
        let hz = 440.0 * 2f64.powf(35.0 / 1200.0);
        let (saw, _) = source(hz, 1.5, 0.0, 5.5);
        let x = vowel(&saw);
        let a_minor = (pc::scales().iter().position(|s| *s == "Minor").unwrap() as f32, 9.0);
        for (name, p) in [
            ("hard", params(&[(pc::SCALE, a_minor.0), (pc::ROOT, a_minor.1), (pc::SPEED, 0.0), (pc::HUMANIZE, 0.0), (pc::TOLERANCE, 1.0)])),
            ("natural", params(&[(pc::SCALE, a_minor.0), (pc::ROOT, a_minor.1)])),
        ] {
            let (out, probes) = run(&x, &p, None);
            let after = &out[(RATE * 0.5) as usize..];
            let found = track(after, 440.0);
            let mean = found.iter().sum::<f64>() / found.len() as f64;
            let worst = found.iter().fold(0f64, |m, c| m.max(c.abs()));
            assert!(worst < 5.0, "{name}: {mean:+.2} ct on average, {worst:.2} at worst");
            let last = probes[probes.len() * 2 / 3].pitch;
            assert!((last[2] - 69.0).abs() < 1e-6 && (last[1] - 69.0).abs() < 0.05 && (last[0] - 69.35).abs() < 0.05, "{name}: probe {last:?}");
        }
    }

    /// A note sung 25 cents flat with a 5.5 Hz vibrato of ±30 cents: slow settings centre it on
    /// the note and keep the vibrato (at least 80% of its depth); Hard Tune flattens it.
    #[test]
    fn slow_correction_keeps_vibrato() {
        let (saw, _) = source(220.0 * 2f64.powf(-25.0 / 1200.0), 3.0, 30.0, 5.5);
        let x = vowel(&saw);
        let depth = |c: &[f64]| {
            let mean = c.iter().sum::<f64>() / c.len() as f64;
            ((c.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / c.len() as f64).sqrt() * std::f64::consts::SQRT_2, mean)
        };
        // Once it has settled.
        let late = |x: &[f64]| x[(RATE * 1.0) as usize..].to_vec();
        let (input, _) = depth(&track(&late(&x), 220.0));
        let (out, _) = run(&x, &params(&[(pc::SPEED, 120.0), (pc::HUMANIZE, 300.0)]), None);
        let (kept, centre) = depth(&track(&late(&out), 220.0));
        let (out, _) = run(&x, &params(&[(pc::SPEED, 0.0), (pc::HUMANIZE, 0.0), (pc::TOLERANCE, 1.0)]), None);
        let (flat, flat_centre) = depth(&track(&late(&out), 220.0));
        assert!(kept > 0.8 * input && kept < 1.25 * input, "vibrato of {input:.1} ct came out {kept:.1}");
        assert!(centre.abs() < 5.0, "centred {centre:+.1} ct off");
        assert!(flat < 0.25 * input && flat_centre.abs() < 5.0, "hard tune left {flat:.1} ct of {input:.1}, {flat_centre:+.1} off");
    }

    /// The vowel's three formants' response at `f`, in dB, with the sawtooth's fall of 6 dB an
    /// octave: what a voice's harmonics at `f` are as loud as, wherever its pitch.
    fn shape(f: f64) -> f64 {
        let z = Complex::from_polar(1.0, -std::f64::consts::TAU * f / RATE);
        let h: f64 = [(700.0, 110.0), (1220.0, 120.0), (2600.0, 160.0)].iter().map(|(c, bw): &(f64, f64)| {
            let r = (-std::f64::consts::PI * bw / RATE).exp();
            let (a1, a2) = (2.0 * r * (std::f64::consts::TAU * c / RATE).cos(), -r * r);
            ((1.0 - r) / (1.0 - a1 * z - a2 * z * z)).norm()
        }).product();
        20.0 * (h / f).log10()
    }

    /// How far, in dB on average, the harmonics of `x` (at `hz`) from 300 Hz to 3.5 kHz are from
    /// following `want` (each level against the mean of both, so loudness doesn't count).
    fn off(x: &[f64], hz: f64, want: impl Fn(f64) -> f64) -> f64 {
        let n = 16384;
        let mid = x.len() / 2 - n / 2;
        let mut s: Vec<Complex<f64>> = (0..n).map(|i| Complex::new(x[mid + i] * (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let pairs: Vec<(f64, f64)> = (1..).map(|k| k as f64 * hz).skip_while(|f| *f < 300.0).take_while(|f| *f <= 3500.0).map(|f| {
            let b = (f * n as f64 / RATE).round() as usize;
            let m = (b - 3..=b + 3).map(|k| s[k].norm()).fold(0.0, f64::max);
            (20.0 * m.max(1e-12).log10(), want(f))
        }).collect();
        let mean = |i: usize| pairs.iter().map(|p| if i == 0 { p.0 } else { p.1 }).sum::<f64>() / pairs.len() as f64;
        let (ma, mb) = (mean(0), mean(1));
        pairs.iter().map(|(a, b)| ((a - ma) - (b - mb)).abs()).sum::<f64>() / pairs.len() as f64
    }

    /// Moved four semitones up or down, a vowel keeps its formants: the harmonics it comes out
    /// with follow the formants it went in with, within 2 dB on average from 300 Hz to 3.5 kHz,
    /// where a resampler's (the formants moved with the pitch) are far off.
    #[test]
    fn formants_stay_where_they_were() {
        for hz in [130.0, 220.0] {
            let (saw, _) = source(hz, 1.5, 0.0, 5.5);
            let x = vowel(&saw);
            let own = off(&x, hz, shape);
            assert!(own < 0.5, "{hz} Hz: the measure is {own:.2} dB off on the input itself");
            for shift in [-4.0, 4.0] {
                let ratio = 2f64.powf(shift / 12.0);
                let (out, _) = run(&x, &params(&[]), Some(shift));
                let moved = hz * ratio;
                let found = track(&out, moved);
                let mean = found.iter().sum::<f64>() / found.len() as f64;
                assert!(mean.abs() < 5.0, "{hz} Hz moved {shift} st: {mean:+.1} ct off");
                let kept = off(&out, moved, shape);
                let scaled = off(&out, moved, |f| shape(f / ratio));
                assert!(kept < 2.0, "{hz} Hz moved {shift} st: {kept:.2} dB off the formants");
                assert!(scaled > kept * 2.0, "{hz} Hz moved {shift} st: as near a resampler's ({scaled:.2} dB)");
            }
        }
    }

    /// Silence, full-scale noise and a full-scale square stay finite, and silence stays silent.
    #[test]
    fn extremes_stay_finite() {
        let mut state = 3u32;
        let loud: Vec<f64> = (0..48000).map(|_| super::super::dsp::white(&mut state)).collect();
        let square: Vec<f64> = (0..48000).map(|i| if (i / 100) % 2 == 0 { 1.0 } else { -1.0 }).collect();
        for x in [vec![0.0; 48000], loud, square] {
            let (out, probes) = run(&x, &params(&[(pc::SPEED, 0.0), (pc::HUMANIZE, 0.0)]), None);
            assert!(out.iter().all(|v| v.is_finite() && v.abs() < 4.0));
            assert!(probes.iter().all(|p| p.pitch.iter().all(|v| v.is_finite())));
        }
        let (out, _) = run(&vec![0.0; 48000], &params(&[]), None);
        assert!(out.iter().all(|v| *v == 0.0));
    }
}
