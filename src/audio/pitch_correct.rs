//! Pitch Correct: pulls a sung (or any one-voiced) line to the notes of a scale.
//!
//! It finds the pitch with YIN (de Cheveigné and Kawahara): the difference of the sound with itself
//! a period later is least at the period, and the first lag where it dips (as a share of its mean
//! so far) about as deep as at any up to four times as long is taken, so neither a strong second
//! harmonic nor twice the period of a breathy voice passes for the note. Where nothing dips far
//! enough (breath, consonants, noise) or it is silent, there is no pitch and the sound passes as
//! it is.
//!
//! What pitch it makes of it follows Dynamic Pitch Warping (Perrotin and d'Alessandro, ACM TOCHI
//! 23(3), 2016): the pitch is warped toward the nearest note of the scale by a curve through that
//! note and the scale's notes either side of it (its eq. 1), bent so that the pitch sung comes out
//! on the note (eq. 2, here for notes unevenly apart). The correction starts only once the pitch
//! has stayed within the Tolerance (the paper's detection interval) for long enough (its critical
//! time): a third of the Humanize time as it is sung, or all of it on average, for one with a
//! vibrato. It bends in over the Speed (its transition time). Reaching the next note of the scale
//! lets the correction go, where the curve meets the line again so nothing jumps; coming to rest
//! nearer another note than the one it was on, the pitch is pulled to that one. The paper warps
//! the pitch itself; here the curve moves the pitch as it is on average over the Humanize time,
//! and the pitch with it, so a vibrato or a scoop, faster than that, is kept as it was sung around
//! a centre that is put on the note.
//!
//! It moves the pitch by pitch-synchronous overlap-add (TD-PSOLA): two-period grains taken a
//! period of the voice apart and laid down a corrected period apart. Each is taken about the
//! voice's pulse (where it is loudest each period), so it keeps the shape a period of the voice
//! has: its formants (the throat and mouth) stay where they were and only the note moves. How far
//! apart they are taken is where the waveform is most like itself a period on, between samples, so
//! they go together without a seam. Where there is no pitch the grains are 5 ms apart and laid
//! down where they were taken, which gives the input back exactly, as does a correction of nothing.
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
/// How far above the deepest dip of the difference (as a share of its mean) a shorter lag's may be
/// and still be taken as the period: as many times as deep, and this much more near the period
/// before, elsewhere, and an octave or more over it, which the second harmonic would pass for.
const DEEPER: f64 = 1.8;
const NEAR: f64 = 0.08;
const ABOVE: f64 = 0.04;
const LEAP: f64 = 0.02;
/// How far it may stay above nothing at the period and still be a pitch: to start one, to go on,
/// and to go on near where it was (a fast glide is less like itself a period on).
const VOICED: f64 = 0.25;
const STILL_VOICED: f64 = 0.35;
const STILL_THERE: f64 = 0.5;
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
/// How far from the period found the next pulse is looked for, as a share of it.
const SEARCH: f64 = 0.1;
/// How many grains without a pitch are laid down as late as the voice before them was, before they
/// go back to where they were taken: a pitch lost for a moment is not such a stretch.
const UNVOICED_HELD: usize = 3;
/// How many samples a read between samples goes through.
const TAPS: usize = 16;

/// The longest period it finds, in samples at `rate`.
pub fn longest(rate: f64) -> usize {
    (rate / LOWEST).ceil() as usize
}

/// How late it is at `rate`: two and a quarter of the longest periods (the YIN frame past the
/// middle it finds a pitch for, a grain's reach past that, and a quarter period to look for the
/// voice's pulse in), and four samples more for reading between them.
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
    /// The window's weights (a Hann).
    weights: Vec<f64>,
    a: Vec<Complex<f64>>,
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
        let scratch = vec![Complex::new(0.0, 0.0); forward.get_inplace_scratch_len().max(inverse.get_inplace_scratch_len())];
        let weights: Vec<f64> = (0..window).map(|j| 0.5 - 0.5 * (std::f64::consts::TAU * (j as f64 + 0.5) / window as f64).cos()).collect();
        Self {
            shortest: ((rate / HIGHEST).floor() as usize).max(2),
            longest,
            window,
            forward,
            inverse,
            weights,
            a: vec![Complex::new(0.0, 0.0); size],
            scratch,
            raw: vec![0.0; longest + 2],
            d: vec![0.0; longest + 2],
        }
    }

    /// How long a frame it takes.
    fn frame(&self) -> usize {
        self.window + self.longest
    }

    /// The period of `x` (a frame long) in samples, between samples; none for no pitch. `before` is
    /// the period a frame earlier (0 for none).
    fn period(&mut self, x: &[f64], before: f64) -> Option<f64> {
        let (w, most) = (self.window, self.longest);
        if x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64 <= SILENT {
            return None;
        }
        // The difference d(τ) = Σ h[j]·(x[j] − x[j+τ])² over the window, weighted by a Hann h so
        // what enters and leaves its edges doesn't sway it: Σ h·x² + Σ h[j]·x[j+τ]² − 2 Σ h[j]·x[j]·x[j+τ].
        // The last is a correlation through FFTs, h·x and x as the real and imaginary parts of one.
        for (i, v) in self.a.iter_mut().enumerate() {
            *v = Complex::new(if i < w { self.weights[i] * x[i] } else { 0.0 }, x.get(i).copied().unwrap_or(0.0));
        }
        self.forward.process_with_scratch(&mut self.a, &mut self.scratch);
        let n = self.a.len();
        for k in 0..=n / 2 {
            let (z, y) = (self.a[k], self.a[(n - k) % n].conj());
            let (a, b) = ((z + y) * 0.5, (z - y) * Complex::new(0.0, -0.5));
            let both = a.conj() * b;
            (self.a[k], self.a[(n - k) % n]) = (both, both.conj());
        }
        self.inverse.process_with_scratch(&mut self.a, &mut self.scratch);
        // The one before it from one lag to the next: a Hann is an even weight less a cosine, and
        // both slide a sample on by taking one in and letting one go.
        let turn = Complex::from_polar(1.0, -std::f64::consts::TAU / w as f64);
        let first = Complex::from_polar(1.0, 0.5 * std::f64::consts::TAU / w as f64);
        let mut even = 0.0;
        let mut wave = Complex::new(0.0, 0.0);
        for v in x[..w].iter().rev() {
            // Σ x[j]²·e^{iθ(j+½)}, by Horner from the last on.
            let p = v * v;
            even += p;
            wave = wave * turn.conj() + p;
        }
        wave *= first;
        let e0 = 0.5 * (even - wave.re);
        // d(τ), and its share of its mean up to τ (the cumulative mean normalised difference).
        let mut sum = 0.0;
        self.d[0] = 1.0;
        for tau in 1..=most {
            let (gone, come) = (x[tau - 1] * x[tau - 1], x[tau - 1 + w] * x[tau - 1 + w]);
            even += come - gone;
            wave = (wave + first * (come - gone)) * turn;
            let lagged = 0.5 * (even - wave.re);
            let d = (e0 + lagged - 2.0 * self.a[tau].re / n as f64).max(0.0);
            self.raw[tau] = d;
            sum += d;
            self.d[tau] = if sum > 0.0 { d * tau as f64 / sum } else { 1.0 };
        }
        // The first dip near as deep as any up to four times as long: twice the period dips as deep
        // as the period does (deeper by chance, in a breathy voice), and half of it nearly where
        // the second harmonic is strong. What is near the period before is taken more readily, a
        // leap of an octave up less.
        let d = &self.d;
        let tau = (self.shortest + 1..most).find(|&t| {
            let from = t as f64 / before;
            let (voiced, over) = if before <= 0.0 {
                (VOICED, ABOVE)
            } else if (from - 1.0).abs() < 0.15 {
                (STILL_THERE, NEAR)
            } else {
                (STILL_VOICED, if from < 0.6 { LEAP } else { ABOVE })
            };
            d[t] < voiced && d[t] < d[t - 1] && d[t] <= d[t + 1] && d[t..most.min(4 * t)].iter().all(|v| d[t] <= v * DEEPER + over)
        })?;
        // Between samples: a parabola through the difference about the dip.
        let (p, c, q) = (self.raw[tau - 1], self.raw[tau], self.raw[tau + 1]);
        let bend = p - 2.0 * c + q;
        let shift = if bend > 0.0 { (0.5 * (p - q) / bend).clamp(-1.0, 1.0) } else { 0.0 };
        Some(tau as f64 + shift)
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

/// How much nearer another note must be than the one it is on, in semitones, for a pitch held there
/// to be pulled to it: one right between two doesn't flicker.
const HOLD_ON: f64 = 0.1;
/// How long a pitch may be lost and still be the same note, in seconds.
const GAP: f64 = 0.03;
/// The share of the Humanize time a pitch must stay within the Tolerance as it is sung, not on
/// average, to be taken as held: longer than a vibrato stays about where it turns.
const REST: f64 = 1.0 / 3.0;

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
    /// The same of the pitch as it is sung, and how long ago it came to rest: what the average is
    /// taken over until that is the Humanize time.
    spot: f64,
    rested: f64,
    since: f64,
    /// How far the average was moved last.
    moved: f64,
    /// How long there has been no pitch.
    gone: f64,
}

impl Dpw {
    fn aim(&mut self, x: f64, s: &Settings) {
        self.target = s.nearest(x);
        (self.below, self.above) = s.around(self.target);
    }

    /// Whether `x` is clearly nearer another note of the scale than the one it pulls to.
    fn nearer(&self, x: f64, s: &Settings) -> bool {
        (s.nearest(x) - x).abs() + HOLD_ON < (self.target - x).abs()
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

    /// The pitch as it was on average over the last `seconds`, but no longer than `since` (found
    /// `dt` apart): weighted most in the middle (a triangle, which lets the least of a vibrato
    /// through, to tell whether it holds), and weighted most now, a third as long ago e times less.
    /// The second is what is moved: what is left of a vibrato about it is never more than was sung,
    /// where about the first, which lags it by half the time, it can be half as much again.
    fn average(&self, seconds: f64, since: f64, dt: f64) -> (f64, f64) {
        let k = ((seconds.min(since) / dt).round() as usize).clamp(1, self.heard.len());
        let fade = (-3.0 * dt / seconds.max(1e-6)).exp();
        let (mut even, mut even_weight, mut now, mut now_weight, mut w) = (0.0, 0.0, 0.0, 0.0, 1.0);
        for (i, x) in self.heard.iter().rev().take(k).enumerate() {
            let middle = 1.0 - ((2.0 * i as f64 + 1.0) / k as f64 - 1.0).abs();
            even += middle * x;
            even_weight += middle;
            now += w * x;
            now_weight += w;
            w *= fade;
        }
        (even / even_weight, now / now_weight)
    }

    /// The pitch to make of `x` (a MIDI note number, between notes), found `dt` seconds after the
    /// last; none for no pitch, which lets it go.
    fn step(&mut self, x: Option<f64>, dt: f64, s: &Settings) -> f64 {
        let Some(x) = x else {
            self.gone += dt;
            if self.gone > GAP {
                self.heard.clear();
            }
            return 0.0;
        };
        self.gone = 0.0;
        let fresh = self.heard.is_empty();
        if self.heard.len() == HEARD {
            self.heard.pop_front();
        }
        self.heard.push_back(x);
        if fresh || (x - self.spot).abs() > s.tolerance {
            (self.spot, self.rested) = (x, 0.0);
        } else {
            self.rested += dt;
        }
        self.since += dt;
        // A pitch at rest is taken for the note sooner than one that moves about it, by its average
        // since then: what came before (a scoop, the note before) is no part of it.
        let rests = !self.holding && self.rested >= s.humanize * REST;
        if rests && !fresh {
            self.since = self.rested + dt;
        }
        // What is moved stays by what tells whether it holds: a pitch leaving for another note
        // would else be held back by the way it has gone until that shows it.
        let (mean, centre) = self.average(s.humanize, self.since, dt);
        let centre = centre.clamp(mean - s.tolerance, mean + s.tolerance);
        if fresh || !s.has(self.target) {
            // A note's start (or the scale changed under it): aimed at the note nearest, not yet
            // corrected.
            *self = Self { heard: std::mem::take(&mut self.heard), anchor: mean, spot: self.spot, rested: self.rested, since: f64::MAX, ..Self::default() };
            self.aim(centre, s);
        } else if rests {
            (self.anchor, self.held) = (mean, s.humanize);
        } else if centre <= self.below || centre >= self.above {
            // Reached the next note of the scale: the curve is straight there, so letting go of it
            // and aiming at the note nearest now doesn't jump.
            self.aim(centre, s);
            (self.bend, self.bending, self.anchor, self.held, self.holding, self.moved) = (0.0, false, mean, 0.0, false, 0.0);
        } else if (mean - self.anchor).abs() > s.tolerance {
            (self.anchor, self.held, self.holding) = (mean, 0.0, false);
        } else {
            self.held += dt;
        }
        if !self.holding && self.held >= s.humanize {
            // Held within the Tolerance for the Humanize time: corrected, the curve bending in
            // over the Speed from where it was (the paper's trigger). It may have come to rest
            // short of the next note of the scale, nearer it than the note it was on: then it is
            // aimed at that one, from where the last curve had put it.
            if self.nearer(centre, s) {
                self.aim(centre, s);
            }
            self.bend = bend(self.place(centre).0, self.place(centre + self.moved).0);
            self.holding = true;
            (self.from, self.elapsed, self.bending) = (self.bend, 0.0, true);
        }
        if self.holding {
            // While it holds, the curve follows it so it stays on the note.
            let (u, v) = self.place(centre);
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
        self.moved = self.curve(centre, self.bend) - centre;
        x + self.moved * s.amount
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

/// A period of the voice.
#[derive(Clone, Copy, Debug)]
struct Mark {
    /// The same moment of every period (its waveform there is what the last one's was at its own),
    /// between samples.
    at: f64,
    /// How far from there it is loudest: the voice's pulse, which a grain is centred on.
    pulse: f64,
    /// The period.
    period: f64,
}

/// A grain laid down.
#[derive(Clone, Copy, Debug, Default)]
struct Laid {
    /// Where it went, and how much later that is than where it was taken.
    at: f64,
    late: f64,
    /// How far from there its pulse was, the period it was taken from (0 for no pitch), and how
    /// many grains with no pitch there were up to it.
    pulse: f64,
    period: f64,
    unvoiced: usize,
}

pub struct PitchCorrect {
    rate: f64,
    latency: usize,
    hop: usize,
    unvoiced: f64,
    /// What came in, both sides and mixed to one, by sample (a ring, a power of two long).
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
    /// The last period there was.
    lag: f64,
    dpw: Dpw,
    /// The voice's periods, one after the other, as far as they are followed.
    marks: VecDeque<Mark>,
    /// The grain laid down last, and the sample the next one is due at.
    laid: Laid,
    due: i64,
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
            lag: 0.0,
            dpw: Dpw { heard: VecDeque::with_capacity(HEARD), ..Dpw::default() },
            marks: VecDeque::with_capacity(MARKS),
            laid: Laid::default(),
            due: 0,
            fixed: None,
            glides: Glides::new(),
            last: None,
        }
    }

    fn slot(&self, i: i64) -> usize {
        (i & (self.ring as i64 - 1)) as usize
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
        let moved = |f: &Found| (f.period > 0.0).then_some(f.out - f.pitch);
        self.about(t).map_or(0.0, |(a, b, k)| match (moved(&a), moved(&b)) {
            (Some(a), Some(b)) => a + (b - a) * k,
            (a, b) => a.or(b).unwrap_or(0.0),
        })
    }

    /// Finds the pitch of the frame that ends with the newest sample, and what to make of it.
    fn find(&mut self, settings: &Settings) {
        let len = self.frame.len();
        for (k, v) in self.frame.iter_mut().enumerate() {
            *v = self.input[2][(self.n - len as i64 + k as i64).rem_euclid(self.ring as i64) as usize];
        }
        let last = self.found.back().copied().unwrap_or_default();
        let period = self.yin.period(&self.frame, last.period).unwrap_or(0.0);
        // The difference compares the window with itself a period on: its middle is half of both on
        // (with no pitch, half of the period there was; never before what was found last).
        self.lag = if period > 0.0 { period } else { self.lag };
        let at = ((self.n - len as i64) as f64 + (self.yin.window as f64 + self.lag) * 0.5).max(last.at + 1.0);
        let pitch = (period > 0.0).then(|| note(self.rate / period));
        let out = self.dpw.step(pitch, self.hop as f64 / self.rate, settings);
        let target = if pitch.is_some() { self.dpw.target } else { 0.0 };
        self.found.push_back(Found { at, period, pitch: pitch.unwrap_or(0.0), out, target });
        while self.found.len() > KEPT {
            self.found.pop_front();
        }
    }

    /// Lays down a grain centred at `at`, `late` samples later than it is taken, with half-width
    /// `half`, from sample `first` on (what is before has come out). Every sample of it is read as
    /// far between two, so the windowed sinc it is read through is made once.
    fn grain(&mut self, at: f64, late: f64, half: f64, first: i64) {
        let (lo, hi) = (((at - half).floor() as i64 + 1).max(first), (at + half).ceil() as i64 - 1);
        let whole = (-late).floor();
        let part = -late - whole;
        let whole = whole as i64;
        let exact = !(1e-9..1.0 - 1e-9).contains(&part);
        let mut taps: [f64; TAPS] = std::array::from_fn(|i| {
            let x = std::f64::consts::PI * (i as f64 - (TAPS / 2 - 1) as f64 - part);
            if exact { 1.0 } else { x.sin() / x * (0.5 + 0.5 * (x / (TAPS / 2) as f64).cos()) }
        });
        let all: f64 = taps.iter().sum();
        taps.iter_mut().for_each(|t| *t /= all);
        let step = std::f64::consts::PI / half;
        for k in lo..=hi {
            let w = 0.5 + 0.5 * ((k as f64 - at) * step).cos();
            let s = self.slot(k);
            for c in 0..2 {
                let v = if exact {
                    self.input[c][self.slot(k + whole + (part > 0.5) as i64)]
                } else {
                    let from = k + whole - (TAPS / 2 - 1) as i64;
                    taps.iter().enumerate().map(|(i, t)| t * self.input[c][self.slot(from + i as i64)]).sum()
                };
                self.sum[c][s] += v * w;
            }
            self.sum[2][s] += w;
        }
    }

    /// Where within `reach` of `t` the sound is a tenth of a `period` past where it is loudest over
    /// a quarter of one: a voice's pulse, where each period starts, and the throat ringing after
    /// it. Grains taken there hold one pulse each, so laid down closer or further apart they give
    /// pulses that close or far apart and nothing between.
    fn pulse(&self, t: f64, reach: f64, period: f64) -> f64 {
        let span = ((0.125 * period).round() as i64).max(1);
        let past = (0.1 * period).round() as i64;
        let power = |k: i64| self.input[2][self.slot(k - past)].powi(2);
        let (lo, hi) = ((t - reach).ceil() as i64, (t + reach).floor() as i64);
        let mut energy: f64 = (lo - span..=lo + span).map(power).sum();
        let mut best = (t, energy);
        for c in lo..=hi {
            if energy > best.1 || c == lo {
                best = (c as f64, energy);
            }
            energy += power(c + span + 1) - power(c - span);
        }
        best.0
    }

    /// How far after `t` the sound is most like it is about `t`, near a `period` on: the period
    /// there, between samples, as the waveform has it.
    fn next(&self, t: f64, period: f64) -> f64 {
        let half = (0.5 * period).ceil() as i64;
        let t = t.round() as i64;
        let reach = (SEARCH * period).ceil().max(2.0);
        let (lo, hi) = ((period - reach).floor() as i64, (period + reach).ceil() as i64);
        // A long period is compared in about 200 places, which is as good.
        let every = (half / 100).max(1) as usize;
        let like = |lag: i64| {
            let (mut both, mut all) = (0.0, 1e-12);
            for k in (t - half..=t + half).step_by(every) {
                let (a, b) = (self.input[2][self.slot(k)], self.input[2][self.slot(k + lag)]);
                both += a * b;
                all += a * a + b * b;
            }
            // Of two as like, the one nearer the period found.
            2.0 * both / all - 0.5 * ((lag as f64 - period) / period).powi(2)
        };
        let mut best = (lo, f64::MIN);
        let (mut before, mut last) = (0.0, f64::MIN);
        let mut about = (0.0, 0.0);
        for lag in lo..=hi {
            let r = like(lag);
            if last > best.1 {
                best = (lag - 1, last);
                about = (before, r);
            }
            (before, last) = (last, r);
        }
        let bend = about.0 - 2.0 * best.1 + about.1;
        if best.0 <= lo || best.0 >= hi || bend >= 0.0 { period } else { best.0 as f64 + (0.5 * (about.0 - about.1) / bend).clamp(-0.5, 0.5) }
    }

    /// Follows the voice's periods up to the first at `t` or later, as far as a grain on them can
    /// be read.
    fn follow(&mut self, t: f64) {
        while let Some(last) = self.marks.back().copied().filter(|m| m.at < t) {
            let period = self.period(last.at + last.period);
            let newest = self.n as f64 - (TAPS / 2) as f64 - 2.0;
            if period <= 0.0 || last.at + (1.5 + SEARCH) * period > newest {
                break;
            }
            let at = last.at + self.next(last.at, period);
            // The pulse is where it was, and moves no faster than a tenth of a period a period as
            // the voice's sound changes; past half a period it is the next one's.
            let there = at + last.pulse;
            if there + period > newest {
                break;
            }
            let moved = self.pulse(there, 0.25 * period, period) - there;
            let mut pulse = last.pulse + moved.clamp(-0.1 * period, (0.1 * period).min(newest - there - period));
            if pulse.abs() > 0.5 * period {
                pulse -= period * pulse.signum();
            }
            self.marks.push_back(Mark { at, pulse, period });
        }
    }

    /// The period nearest `t`.
    fn nearest_mark(&self, t: f64) -> Option<Mark> {
        let i = self.marks.partition_point(|m| m.at < t);
        let after = self.marks.get(i).copied();
        let before = i.checked_sub(1).map(|j| self.marks[j]);
        match (before, after) {
            (Some(b), Some(a)) => Some(if t - b.at <= a.at - t { b } else { a }),
            (b, a) => b.or(a),
        }
    }

    /// Lays down the grain after the last, if it reaches sample `m`; says whether it did.
    fn lay(&mut self, m: i64) -> bool {
        let last = self.laid;
        let voiced = |period: f64| period > 0.0;
        // Where it goes: a period of the pitch it is moved to after the last.
        let shift = self.shift(last.at);
        let still = shift.abs() < 0.005;
        let step = if voiced(last.period) {
            let period = self.period(last.at);
            (if voiced(period) { period } else { last.period }) / if still { 1.0 } else { 2f64.powf(shift / 12.0) }
        } else {
            self.unvoiced
        };
        let mut at = last.at + step;
        let period = self.period(at);
        if !voiced(period) {
            // No pitch: 5 ms after the last, as late as the voice was until it is clear that it is
            // over, then where it was taken.
            let half = self.unvoiced;
            let at = last.at + if voiced(last.period) { step.min(half) } else { half };
            if at - half > m as f64 {
                self.due = (at - half).ceil() as i64;
                return false;
            }
            self.marks.clear();
            let unvoiced = last.unvoiced + 1;
            let late = if unvoiced > UNVOICED_HELD { 0.0 } else { last.late };
            self.grain(at, late, half, m);
            self.laid = Laid { at, late, unvoiced, ..Laid::default() };
            return true;
        }
        // A grain a period either side of the voice's pulse; laid down a little before the first
        // sample it reaches comes out, as its pulse may be a tenth of a period off the last's.
        let pulse = self.marks.back().map_or(0.0, |m| m.pulse);
        if at + pulse - 1.1 * period > m as f64 {
            self.due = (at + pulse - 1.1 * period).ceil() as i64;
            return false;
        }
        if self.marks.is_empty() {
            // The voice starts: on its first pulse.
            let newest = self.n as f64 - (TAPS / 2) as f64 - 2.0;
            let from = self.pulse(at - last.late, 0.5 * period.min(self.unvoiced), period).min(newest - period);
            self.marks.push_back(Mark { at: from, pulse: 0.0, period });
            at = from + last.late;
        }
        self.follow(at - last.late.min(0.0));
        let mark = if still && voiced(last.period) {
            // Moving nothing, each period follows the last as it was sung.
            let before = last.at - last.late;
            let next = self.marks.iter().find(|k| k.at > before + 0.5 * last.period).copied();
            if let Some(next) = next {
                at = next.at + last.late;
            }
            next.or_else(|| self.nearest_mark(at))
        } else {
            self.nearest_mark(at)
        };
        let Some(mark) = mark else { return false };
        let late = at - mark.at;
        self.grain(at + mark.pulse, late, mark.period, m);
        if voiced(last.period) && mark.pulse > last.pulse + 0.5 * mark.period {
            // The pulse has become the next period's: that one's before it too, so none is left out.
            self.grain(at + mark.pulse - mark.period, late, mark.period, m);
        }
        self.laid = Laid { at, late, pulse: mark.pulse, period: mark.period, unvoiced: 0 };
        true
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
        let m = self.n - 1 - self.latency as i64;
        if m < 0 {
            return [0.0, 0.0];
        }
        while self.marks.len() > 1 && self.marks[0].at < m as f64 - 4.0 * self.yin.longest as f64 {
            self.marks.pop_front();
        }
        while m >= self.due && self.lay(m) {}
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
            mask: crate::model::scale::mask(choice(pc::SCALE), choice(pc::ROOT), ctx.scale),
            speed: param(params, pc::SPEED, 60.0) / 1000.0,
            humanize: param(params, pc::HUMANIZE, 300.0) / 1000.0,
            tolerance: param(params, pc::TOLERANCE, 15.0) / 100.0,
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
        sung(seconds, |t| hz * 2f64.powf(depth / 1200.0 * (std::f64::consts::TAU * rate * t).sin()), 1.0)
    }

    /// The same at the pitch `hz` has at each moment, the lowest partial `first` times as loud.
    fn sung(seconds: f64, hz: impl Fn(f64) -> f64, first: f64) -> (Vec<f64>, Vec<f64>) {
        let n = (RATE * seconds) as usize;
        let (mut phase, mut x, mut f) = (0.0f64, Vec::with_capacity(n), Vec::with_capacity(n));
        for i in 0..n {
            let freq = hz(i as f64 / RATE);
            let harmonics = ((RATE * 0.45) / freq).floor() as usize;
            // A sawtooth's partials: every harmonic, each as loud as 1/k.
            let v: f64 = (1..=harmonics.min(60)).map(|k| (k as f64 * phase).sin() / k as f64 * if k == 1 { first } else { 1.0 }).sum();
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
                let found = yin.period(&x[s..s + frame], 0.0);
                let centre = s as f64 + (yin.window as f64 + found.unwrap_or(yin.longest as f64)) * 0.5;
                (centre, found.map(|p| RATE / p))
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
        let a_minor = (crate::model::scale::choices().iter().position(|s| *s == "Minor").unwrap() as f32, 9.0);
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

    /// A note sung 25 cents flat with a 5.5 Hz vibrato of ±30 cents, and one that reaches past half
    /// way to the notes either side: slow settings centre it on the note and keep the vibrato (at
    /// least 80% of its depth); Hard Tune flattens the first.
    #[test]
    fn slow_correction_keeps_vibrato() {
        let depth = |c: &[f64]| {
            let mean = c.iter().sum::<f64>() / c.len() as f64;
            ((c.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / c.len() as f64).sqrt() * std::f64::consts::SQRT_2, mean)
        };
        // Once it has settled.
        let late = |x: &[f64]| x[(RATE * 1.0) as usize..].to_vec();
        let sung = |wide: f64| vowel(&source(220.0 * 2f64.powf(-25.0 / 1200.0), 3.0, wide, 5.5).0);
        for wide in [30.0, 80.0] {
            let x = sung(wide);
            let (input, _) = depth(&track(&late(&x), 220.0));
            let (out, _) = run(&x, &params(&[(pc::SPEED, 120.0), (pc::HUMANIZE, 300.0)]), None);
            let (kept, centre) = depth(&track(&late(&out), 220.0));
            assert!(kept > 0.8 * input && kept < 1.25 * input, "vibrato of {input:.1} ct came out {kept:.1}");
            assert!(centre.abs() < 5.0, "centred {centre:+.1} ct off");
        }
        let x = sung(30.0);
        let (input, _) = depth(&track(&late(&x), 220.0));
        let (out, _) = run(&x, &params(&[(pc::SPEED, 0.0), (pc::HUMANIZE, 0.0), (pc::TOLERANCE, 1.0)]), None);
        let (flat, flat_centre) = depth(&track(&late(&out), 220.0));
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

    /// A voice glides from one note to the next and stays 30 cents short of it: it is pulled to
    /// that one, a step up or down, by Hard Tune and by Natural. It was held to the note it came
    /// from, 200 cents off, for as long as it lasted.
    #[test]
    fn a_note_short_of_the_next_is_pulled_to_that_one() {
        let major = crate::model::scale::choices().iter().position(|s| *s == "Major").unwrap() as f32;
        for (from, to, off) in [(60.0, 62.0, -0.3), (62.0, 60.0, 0.3), (60.0, 64.0, -0.3)] {
            let (saw, _) = sung(1.6, |t| 440.0 * 2f64.powf((from + (to + off - from) * ((t - 0.6) / 0.07).clamp(0.0, 1.0) - 69.0) / 12.0), 1.0);
            for (name, p) in [("hard", params(&[(pc::SCALE, major), (pc::SPEED, 0.0), (pc::HUMANIZE, 0.0), (pc::TOLERANCE, 1.0)])), ("natural", params(&[(pc::SCALE, major)]))] {
                let (_, probes) = run(&vowel(&saw), &p, None);
                for t in [1.0, 1.5] {
                    let [_, out, target] = probes[((t * RATE) as usize + latency(RATE)) / 64].pitch;
                    assert!((target - to as f32).abs() < 1e-6 && (out - to as f32).abs() < 0.05, "{name}, {from} to {to}: {out} at {t} s, pulled to {target}");
                }
            }
        }
    }

    /// The first formant on the second harmonic of a voice with little of the first: it is that far
    /// louder than the note, and was taken for it, an octave up, all through.
    #[test]
    fn a_strong_second_harmonic_is_not_taken_for_the_note() {
        for hz in [330.0, 350.0, 370.0] {
            let (saw, _) = sung(0.6, |_| hz, 0.35);
            let (_, probes) = run(&vowel(&saw), &params(&[]), None);
            let found: Vec<f64> = probes.iter().map(|p| p.pitch[0] as f64).filter(|p| *p > 0.0).collect();
            let up = found.iter().filter(|p| (*p - note(hz)).abs() > 0.5).count();
            assert!(up * 50 < found.len(), "{hz} Hz: another note {up} times of {}", found.len());
        }
    }

    /// The share of the energy of `x` (at `hz`) from half of that up to 16 kHz that is away from
    /// its harmonics, in dB.
    fn between(x: &[f64], hz: f64) -> f64 {
        let n = 32768;
        let mid = x.len() / 2 - n / 2;
        let window = |i: usize| {
            let t = std::f64::consts::TAU * i as f64 / n as f64;
            0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
        };
        let mut s: Vec<Complex<f64>> = (0..n).map(|i| Complex::new(x[mid + i] * window(i), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let bin = RATE / n as f64;
        let (mut on, mut off) = (0.0, 0.0);
        for (k, c) in s.iter().enumerate().take((16000.0 / bin) as usize).skip((0.5 * hz / bin) as usize) {
            let f = k as f64 * bin;
            *if ((f / hz).round() * hz - f).abs() < 6.0 * bin { &mut on } else { &mut off } += c.norm_sqr();
        }
        super::super::measure::db(off / (on + off))
    }

    /// A vowel moved by a third of a semitone is as clean as it was: next to nothing between its
    /// harmonics. Grains taken at whole samples, a little to and fro about its pulses, and read by
    /// a cubic, left −30 to −40 dB there.
    #[test]
    fn a_moved_vowel_stays_clean() {
        for hz in [75.0, 110.0, 220.0, 440.0, 800.0] {
            let (saw, _) = source(hz, 1.2, 0.0, 5.5);
            let x = vowel(&saw);
            for shift in [-0.35, 0.35] {
                let (out, _) = run(&x, &params(&[]), Some(shift));
                let off = between(&out, hz * 2f64.powf(shift / 12.0));
                assert!(off < -58.0, "{hz} Hz moved {shift} st: {off:.1} dB between its harmonics");
            }
        }
    }

    /// What follows a corrected note (a sibilant) comes out as it went in from 25 ms after it on.
    /// It came back into step a hundredth of a grain at a time, which combed the first 313 ms.
    #[test]
    fn a_sibilant_after_a_moved_note_is_as_it_was() {
        let (saw, _) = source(220.0 * 2f64.powf(0.35 / 12.0), 0.5, 0.0, 5.5);
        let mut state = 5u32;
        let x: Vec<f64> = vowel(&saw).into_iter().chain((0..24000).map(|_| super::super::dsp::white(&mut state) * 0.1)).collect();
        let (out, probes) = run(&x, &params(&[(pc::SPEED, 0.0), (pc::HUMANIZE, 0.0)]), None);
        let moved = probes[(24000 / 2 + latency(RATE)) / 64].pitch;
        assert!((moved[1] - 57.0).abs() < 0.05, "it isn't moved: {moved:?}");
        let from = 24000 + (0.025 * RATE) as usize;
        let last = (from..x.len()).rev().find(|i| (out[*i] - x[*i]).abs() > 1e-6);
        assert!(last.is_none(), "still off {:.0} ms after the note", (last.unwrap() - 24000) as f64 / RATE * 1000.0);
    }

    /// Natural settings on a note sung 22 cents sharp after a scoop from 50 cents under, a vibrato
    /// growing on it: on the note within a third of a second. It took 0.65 s, longer than most
    /// notes last, and was 14 cents off until then.
    #[test]
    fn a_note_at_rest_is_corrected_soon() {
        let cents_at = |t: f64| 22.0 - 50.0 * (1.0 - t / 0.08).max(0.0) + 30.0 * ((t - 0.25) / 0.4).clamp(0.0, 1.0) * (std::f64::consts::TAU * 5.5 * t).sin();
        let (saw, _) = sung(1.2, |t| 261.626 * 2f64.powf(cents_at(t) / 1200.0), 1.0);
        let (_, probes) = run(&vowel(&saw), &params(&[(pc::SCALE, 2.0)]), None);
        for (from, to) in [(0.33, 0.5), (0.5, 0.86), (0.7, 1.06)] {
            let within: Vec<f64> = probes[((from * RATE) as usize + latency(RATE)) / 64..((to * RATE) as usize + latency(RATE)) / 64].iter().map(|p| (p.pitch[1] as f64 - 60.0) * 100.0).collect();
            let mean = within.iter().sum::<f64>() / within.len() as f64;
            assert!(mean.abs() < 6.0, "{mean:+.1} ct off from {from} to {to} s");
        }
    }

    /// The shorter Humanize, the less is left of a vibrato, and never more than was sung: what was
    /// moved lagged it, so that it came out 1.15 times as deep at 80 ms.
    #[test]
    fn humanize_never_deepens_a_vibrato() {
        let (saw, _) = source(261.626, 2.0, 30.0, 5.5);
        let x = vowel(&saw);
        let mut least = 0.0;
        for humanize in [0.0, 40.0, 80.0, 120.0, 200.0, 300.0, 600.0] {
            let (_, probes) = run(&x, &params(&[(pc::SCALE, 2.0), (pc::SPEED, 10.0), (pc::HUMANIZE, humanize), (pc::TOLERANCE, 50.0)]), None);
            let late: Vec<[f32; 3]> = probes[(RATE as usize + latency(RATE)) / 64..(1.9 * RATE) as usize / 64].iter().map(|p| p.pitch).collect();
            let depth = |i: usize| {
                let mean = late.iter().map(|p| p[i] as f64).sum::<f64>() / late.len() as f64;
                (late.iter().map(|p| (p[i] as f64 - mean).powi(2)).sum::<f64>() / late.len() as f64).sqrt()
            };
            let kept = depth(1) / depth(0);
            assert!(kept < 1.02 && kept > least - 0.05, "Humanize {humanize} ms leaves {kept:.2} of the vibrato, {least:.2} with less");
            least = kept.max(least);
        }
        assert!(least > 0.9, "never more than {least:.2} of it");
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
