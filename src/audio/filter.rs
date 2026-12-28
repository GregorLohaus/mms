//! The filters the Polysynth's voices and the Auto Filter go through (`model::filter::KINDS`): low,
//! band and high at 12 and 24 dB an octave, a ladder, a comb and vowel formants, with the drive
//! before them. A `Filter` is where the cutoff and resonance have one, gliding, for every channel
//! through it; a `FilterState` is what one channel's holds:
//!
//! ```ignore
//! filter.aim(kind, hz, resonance, rate, Some(16)); // there in 16 samples
//! for x in sixteen {
//!     let tuned = filter.next();
//!     *x = state.run(*x, &tuned);
//! }
//! ```
//!
//! The pieces are here for other devices too: a single pole (`Pole`), a state-variable stage (`Svf`), a
//! ladder's four poles (`Ladder`), the drive (`Drive`). `response` is what one passes, for the editors' pictures.

use std::f64::consts::{PI, TAU};

use rustfft::num_complex::Complex64;

use super::dsp::Ramp;
use super::oversample::hermite;
use crate::model::filter::{BAND_PASS, COMB, FORMANT, LADDER, STEEP};

/// A cutoff at `hz` as the filters compute with it at `rate`, its frequency where it belongs.
pub(super) fn warped(hz: f64, rate: f64) -> f64 {
    (PI * hz / rate).tan()
}

/// What a state-variable stage computes with, from its warped cutoff `g` and its damping `k`. A bank of
/// them (`filter_bank`) keeps each number of all its stages together, to run them side by side.
#[derive(Clone, Copy)]
pub(super) struct Stage {
    g: f64,
    pub(super) k: f64,
    pub(super) a1: f64,
    pub(super) a2: f64,
    pub(super) a3: f64,
}

impl Stage {
    pub(super) fn new(g: f64, k: f64) -> Self {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        Self { g, k, a1, a2, a3: g * a2 }
    }

    /// What of a tone comes out low, band and high, the tone where `turn` is `warped` of it.
    fn passes(&self, turn: f64) -> [Complex64; 3] {
        let s = Complex64::new(0.0, turn / self.g);
        let all = (s * s + s * self.k + 1.0).inv();
        [all, s * all, s * s * all]
    }
}

/// A state-variable filter stage (Zavalishin's), which gives what is low, band and high at once.
#[derive(Clone, Copy, Default)]
pub(super) struct Svf {
    ic1: f64,
    ic2: f64,
}

impl Svf {
    pub(super) fn run(&mut self, x: f64, s: &Stage) -> [f64; 3] {
        let v3 = x - self.ic2;
        let v1 = s.a1 * self.ic1 + s.a2 * v3;
        let v2 = self.ic2 + s.a2 * self.ic1 + s.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        [v2, v1, x - s.k * v1 - v2]
    }

    /// What of its band this sample is from what it holds, before anything goes in.
    pub(super) fn back(&self, s: &Stage) -> f64 {
        s.a1 * self.ic1 - s.a2 * self.ic2
    }
}

/// A one-pole lowpass (Zavalishin's), which passes what an analog one does at any rate.
#[derive(Clone, Copy, Default)]
pub(super) struct Pole(f64);

impl Pole {
    /// How much of the way to what comes in one with its corner at `hz` goes in a sample. On an output so
    /// slow that it has nothing up there (a headset's), the corner is at its top.
    pub(super) fn part(hz: f64, rate: f64) -> f64 {
        let g = warped(hz.min(rate * 0.49), rate);
        g / (1.0 + g)
    }

    pub(super) fn run(&mut self, x: f64, part: f64) -> f64 {
        let v = part * (x - self.0);
        let y = v + self.0;
        self.0 = y + v;
        y
    }

    /// What it gives this sample of what it holds, before anything goes in.
    pub(super) fn back(&self, part: f64) -> f64 {
        self.0 * (1.0 - part)
    }
}

/// The four one-pole stages of a ladder (Moog's, as Zavalishin has it), the last fed back round them
/// all: what comes back is this sample's, solved for, not the last one's. Where its limit bends the
/// sound is each synth's own.
#[derive(Clone, Copy, Default)]
pub(super) struct Ladder([Pole; 4]);

impl Ladder {
    /// What the last stage gives this sample of what they hold, before anything goes in: at the
    /// warped cutoff `g`, `part` the share of it a stage moves by (`g / (1 + g)`).
    pub(super) fn back(&self, g: f64, part: f64) -> f64 {
        let s = self.0.map(|pole| pole.0);
        (part * part * part * s[0] + part * part * s[1] + part * s[2] + s[3]) / (1.0 + g)
    }

    /// `x` through the four.
    pub(super) fn run(&mut self, x: f64, part: f64) -> f64 {
        self.0.iter_mut().fold(x, |x, pole| pole.run(x, part))
    }
}

/// The vowels a Formant filter moves through, each as three formants, and how loud each formant is.
const VOWELS: [[f64; 3]; 5] = [[800.0, 1150.0, 2900.0], [400.0, 1600.0, 2700.0], [300.0, 2300.0, 3000.0], [450.0, 800.0, 2830.0], [325.0, 700.0, 2530.0]];
const FORMANTS: [f64; 3] = [1.0, 0.7, 0.35];

/// Two stages make the 24 dB kinds, Butterworth when the resonance is down: the first one's damping.
const FIRST_OF_TWO: f64 = 1.8478;

/// The most a ladder feeds back; past 4 it sings on its own.
const LADDER_MOST: f64 = 4.1;

/// The lowest a comb tunes to, in Hz: how long its line is.
const COMB_LOWEST: f64 = 40.0;

/// How loud a ladder comes out: its passband drops as the feedback `k` rises, made up for in part.
fn ladder_level(k: f64) -> f64 {
    1.0 + 0.5 * k
}

/// How loud a comb comes out: louder the more it feeds back, made up for in part.
fn comb_level(feedback: f64) -> f64 {
    1.0 - feedback * 0.4
}

/// A filter's settings: its warped cutoff (each formant's), how it is damped or fed back, and a
/// comb's length in samples, each gliding to where the cutoff and resonance have it.
#[derive(Clone, Copy, Default)]
pub(super) struct Filter {
    kind: usize,
    g: [Ramp; 3],
    k: Ramp,
    length: Ramp,
}

/// A filter as one sample goes through it.
pub(super) enum Tuned {
    Plain(Stage, usize),
    Steep([Stage; 2], usize),
    Ladder { g: f64, k: f64 },
    Comb { length: f64, feedback: f64 },
    Formant([Stage; 3], f64),
}

impl Filter {
    /// To `kind` at `hz` with `resonance` (0 to 1) at the rate `fast`, in `samples` (see `Ramp::aim`).
    pub(super) fn aim(&mut self, kind: usize, hz: f64, resonance: f64, fast: f64, samples: Option<usize>) {
        // Another kind reads its settings another way: there at once.
        let samples = samples.filter(|_| kind == self.kind);
        self.kind = kind;
        let hz = hz.clamp(20.0, fast * 0.45);
        match kind {
            LADDER => {
                self.g[0].aim(warped(hz, fast), samples);
                self.k.aim(resonance * LADDER_MOST, samples);
            }
            COMB => {
                self.length.aim(fast / hz, samples);
                self.k.aim(resonance * 0.98, samples);
            }
            FORMANT => {
                // The cutoff moves through the vowels, A to U; the resonance narrows them.
                let t = ((hz / 20.0).ln() / 1000f64.ln()).clamp(0.0, 1.0) * (VOWELS.len() - 1) as f64;
                let (i, frac) = ((t as usize).min(VOWELS.len() - 2), t - t.floor());
                for (f, g) in self.g.iter_mut().enumerate() {
                    g.aim(warped((VOWELS[i][f] + (VOWELS[i + 1][f] - VOWELS[i][f]) * frac).min(fast * 0.45), fast), samples);
                }
                self.k.aim(1.0 / (2.0 + resonance * 18.0), samples);
            }
            _ => {
                self.g[0].aim(warped(hz, fast), samples);
                // Two stages, Butterworth when the resonance is down, its peak on the second; or one.
                self.k.aim(if kind >= STEEP { 0.7654 - 0.7154 * resonance } else { 2.0 - 1.95 * resonance }, samples);
            }
        }
    }

    pub(super) fn next(&mut self) -> Tuned {
        let k = self.k.next();
        match self.kind {
            LADDER => Tuned::Ladder { g: self.g[0].next(), k },
            COMB => Tuned::Comb { length: self.length.next(), feedback: k },
            // Narrower vowels ring louder: held level.
            FORMANT => Tuned::Formant(std::array::from_fn(|f| Stage::new(self.g[f].next(), k)), 0.8 / (1.0 + (1.0 / k - 2.0) / 9.0)),
            kind => {
                let g = self.g[0].next();
                if kind >= STEEP { Tuned::Steep([Stage::new(g, FIRST_OF_TWO), Stage::new(g, k)], kind % STEEP) } else { Tuned::Plain(Stage::new(g, k), kind) }
            }
        }
    }
}

impl Tuned {
    /// What of a tone at `hz` comes out at the rate `rate`, a quiet one that no limit bends: how loud
    /// against what goes in, and turned how far.
    fn passes(&self, hz: f64, rate: f64) -> Complex64 {
        let turn = warped(hz.min(rate * 0.499), rate);
        match self {
            Tuned::Plain(stage, mode) => stage.passes(turn)[*mode],
            Tuned::Steep(stages, mode) => stages[0].passes(turn)[*mode] * stages[1].passes(turn)[*mode],
            Tuned::Ladder { g, k } => (Complex64::new(1.0, turn / g).powi(4) + *k).inv() * ladder_level(*k),
            Tuned::Comb { length, feedback } => (1.0 - Complex64::from_polar(*feedback, -TAU * hz / rate * length)).inv() * comb_level(*feedback),
            Tuned::Formant(stages, level) => stages.iter().zip(FORMANTS).map(|(stage, gain)| stage.passes(turn)[BAND_PASS] * gain).sum::<Complex64>() * *level,
        }
    }
}

/// What a filter of `kind` at `cutoff` with `resonance` (0 to 1) passes of each of `freqs` at the
/// rate `rate`, for pictures of it: its `norm` how loud, its `arg` how far turned (what it adds up to
/// beside the sound itself).
pub fn response(kind: usize, cutoff: f64, resonance: f64, rate: f64, freqs: &[f32]) -> Vec<Complex64> {
    let mut filter = Filter::default();
    filter.aim(kind, cutoff, resonance, rate, None);
    let tuned = filter.next();
    freqs.iter().map(|hz| tuned.passes(*hz as f64, rate)).collect()
}

/// Whether what goes through a filter of `kind` is bent on the way (the ladder's limit), and so has
/// it run faster than the output.
pub(super) fn bends(kind: usize) -> bool {
    kind == LADDER
}

/// A filter's state for one channel: two stages for the 24 dB kinds, a ladder's poles, a comb's
/// line, and a formant's three bands.
#[derive(Clone, Default)]
pub(super) struct FilterState {
    svf: [Svf; 2],
    ladder: Ladder,
    formants: [Svf; 3],
    comb: Vec<f64>,
    comb_at: usize,
}

impl FilterState {
    /// Gives it a line for a comb at the rate `rate`, or any lower: without one a comb passes the sound
    /// as it is. Allocates only when that is another length than it has.
    pub(super) fn room(&mut self, rate: f64) {
        let len = (rate / COMB_LOWEST) as usize + 4;
        if self.comb.len() != len {
            self.comb.clear();
            self.comb.resize(len, 0.0);
            self.comb_at = 0;
        }
    }

    /// To where `other` is, all but its line: for a side that was left out while both were the same, which no
    /// comb is played like.
    pub(super) fn join(&mut self, other: &Self) {
        (self.svf, self.ladder, self.formants) = (other.svf, other.ladder, other.formants);
    }

    /// Back to silence, its line kept.
    pub(super) fn clear(&mut self) {
        self.svf = [Svf::default(); 2];
        self.ladder = Ladder::default();
        self.formants = [Svf::default(); 3];
        self.comb.fill(0.0);
        self.comb_at = 0;
    }

    pub(super) fn run(&mut self, x: f64, tuned: &Tuned) -> f64 {
        match tuned {
            Tuned::Plain(stage, mode) => self.svf[0].run(x, stage)[*mode],
            Tuned::Steep([first, second], mode) => {
                let x = self.svf[0].run(x, first)[*mode];
                self.svf[1].run(x, second)[*mode]
            }
            Tuned::Ladder { g, k } => {
                // The input saturated, the output fed back round all four poles through a limit,
                // singing on its own at full resonance.
                let part = g / (1.0 + g);
                let fed = self.ladder.back(*g, part).tanh();
                let u = (x.tanh() - k * fed) / (1.0 + k * part.powi(4));
                self.ladder.run(u, part) * ladder_level(*k)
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
                y * comb_level(*feedback)
            }
            Tuned::Formant(stages, level) => self.formants.iter_mut().zip(stages).zip(FORMANTS).map(|((band, stage), gain)| band.run(x, stage)[BAND_PASS] * gain).sum::<f64>() * level,
        }
    }
}

/// How loud what goes into the drive is taken to be: driven, it comes out as loud.
const DRIVEN: f64 = 0.6;

/// The drive before a filter, one channel's: a soft clip up to 24 dB into, coming in over its first
/// twentieth, held at the level it went in with. (At one over the root of the gain, full drive came
/// out 6 dB quieter than none.)
///
/// The clip is the mean of it on the way from the sample before, as a fold is (see
/// `synth::fold_from`), which it holds.
#[derive(Clone, Copy, Default)]
pub(super) struct Drive(f64);

impl Drive {
    /// `s` driven by `drive` (0 to 1); at none it comes out as it is.
    pub(super) fn run(&mut self, s: f64, drive: f64) -> f64 {
        let gain = 1.0 + 15.0 * drive * drive;
        let x = s * gain;
        let way = x - std::mem::replace(&mut self.0, x);
        if drive <= 0.0 {
            return s;
        }
        let area = |x: f64| x.abs() + (-2.0 * x.abs()).exp().ln_1p();
        let clipped = if way.abs() < 1e-3 { (x - 0.5 * way).tanh() } else { (area(x) - area(x - way)) / way };
        s + (drive * 20.0).min(1.0) * (clipped * DRIVEN / (DRIVEN * gain).tanh() - s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::filter::KINDS;

    /// What of a quiet tone at `hz` comes out of a filter, measured once it has settled.
    fn measured(kind: usize, cutoff: f64, resonance: f64, rate: f64, hz: f64) -> Complex64 {
        let (mut filter, mut state) = (Filter::default(), FilterState::default());
        state.room(rate);
        filter.aim(kind, cutoff, resonance, rate, None);
        let turn = |i: usize| Complex64::from_polar(1.0, TAU * hz * i as f64 / rate);
        let (settle, n) = (rate as usize / 2, (rate / hz * (rate / 20.0 * hz / rate).round()) as usize);
        let mut sum = Complex64::default();
        for i in 0..settle + n {
            let y = state.run(turn(i).re * 1e-3, &filter.next());
            if i >= settle {
                sum += turn(i).conj() * y;
            }
        }
        sum * 2.0 / n as f64 / 1e-3
    }

    #[test]
    fn what_is_drawn_of_a_filter_is_what_it_passes() {
        for (kind, name) in KINDS.iter().enumerate() {
            for (cutoff, resonance) in [(300.0, 0.0), (1200.0, 0.6), (6000.0, 0.85)] {
                for hz in [100.0f32, 400.0, 1200.0, 3000.0, 9000.0] {
                    let drawn = response(kind, cutoff, resonance, 96000.0, &[hz])[0];
                    let heard = measured(kind, cutoff, resonance, 96000.0, hz as f64);
                    assert!((drawn - heard).norm() < 0.02 * drawn.norm().max(0.01), "{name} at {cutoff} Hz, {resonance}: {hz} Hz drawn {drawn:.4}, heard {heard:.4}");
                }
            }
        }
    }

    #[test]
    fn a_filter_glides_to_where_it_is_aimed_and_another_kind_is_there_at_once() {
        let mut filter = Filter::default();
        let g = |tuned: Tuned| match tuned {
            Tuned::Plain(stage, _) => stage.g,
            Tuned::Ladder { g, .. } => g,
            _ => f64::NAN,
        };
        filter.aim(0, 1000.0, 0.0, 48000.0, None);
        let from = g(filter.next());
        filter.aim(0, 2000.0, 0.0, 48000.0, Some(4));
        let way: Vec<f64> = (0..4).map(|_| g(filter.next())).collect();
        assert!(way.windows(2).all(|w| (w[1] - w[0] - (way[0] - from)).abs() < 1e-12) && (way[3] - warped(2000.0, 48000.0)).abs() < 1e-12, "{from} then {way:?}");
        filter.aim(LADDER, 500.0, 0.5, 48000.0, Some(4));
        assert_eq!(g(filter.next()), warped(500.0, 48000.0));
    }
}
