//! The pitch of a voice (or of anything one-voiced), found with YIN (de Cheveigné and Kawahara): the
//! difference of the sound with itself a period later is least at the period, and the first lag where
//! it dips (as a share of its mean so far) about as deep as at any up to four times as long is taken,
//! so neither a strong second harmonic nor twice the period of a breathy voice passes for the note.
//! Where nothing dips far enough (breath, consonants, noise) or it is silent, there is no pitch.

use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

/// The lowest and highest pitch it finds, in Hz: under a bass's low D to over a soprano's top C.
pub(super) const LOWEST: f64 = 70.0;
const HIGHEST: f64 = 1100.0;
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
pub(super) const HOP: f64 = 0.004;

/// The longest period it finds, in samples at `rate`.
pub(super) fn longest(rate: f64) -> usize {
    (rate / LOWEST).ceil() as usize
}

/// A frequency as a MIDI note number, between notes.
pub(super) fn note(hz: f64) -> f64 {
    69.0 + 12.0 * (hz / 440.0).log2()
}

/// Finds a frame's period by YIN, its difference function computed through FFTs.
pub(super) struct Yin {
    /// The shortest and longest lag looked at, and the window the difference sums over.
    shortest: usize,
    pub(super) longest: usize,
    pub(super) window: usize,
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
    pub(super) fn new(rate: f64) -> Self {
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
    pub(super) fn frame(&self) -> usize {
        self.window + self.longest
    }

    /// The period of `x` (a frame long) in samples, between samples; none for no pitch. `before` is
    /// the period a frame earlier (0 for none).
    pub(super) fn period(&mut self, x: &[f64], before: f64) -> Option<f64> {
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

/// Hears a sound as it comes and says what its pitch is, for a device that needs nothing else of it.
pub(super) struct Listener {
    yin: Yin,
    rate: f64,
    /// The last frame of it twice over, so from any place in the first there is a whole one in a row.
    heard: Vec<f64>,
    at: usize,
    hop: usize,
    since: usize,
    last: f64,
}

impl Listener {
    pub(super) fn new(rate: f64) -> Self {
        let yin = Yin::new(rate);
        Self { heard: vec![0.0; 2 * yin.frame()], yin, rate, at: 0, hop: ((rate * HOP).round() as usize).max(1), since: 0, last: 0.0 }
    }

    /// Takes the next sample; every `HOP` gives the pitch about the middle of the last frame as a
    /// MIDI note number, between notes: the inner one none where there is no pitch.
    pub(super) fn hear(&mut self, x: f64) -> Option<Option<f64>> {
        let frame = self.yin.frame();
        self.heard[self.at] = x;
        self.heard[self.at + frame] = x;
        self.at = (self.at + 1) % frame;
        self.since += 1;
        if self.since < self.hop {
            return None;
        }
        self.since = 0;
        let period = self.yin.period(&self.heard[self.at..self.at + frame], self.last);
        self.last = period.unwrap_or(0.0);
        Some(period.map(|p| note(self.rate / p)))
    }
}
