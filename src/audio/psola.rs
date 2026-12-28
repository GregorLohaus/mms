//! A voice (or any sound of one line) as its pulses, and laid down again with them closer or further
//! apart: what Pitch Correct and the shifter's Voice way (`shift`) move pitch by.
//!
//! [`Voice`] takes the sound in and finds its pitch with YIN (de Cheveigné and Kawahara): the
//! difference of the sound with itself a period later is least at the period, and the first lag where
//! it dips (as a share of its mean so far) about as deep as at any up to four times as long is taken,
//! so neither a strong second harmonic nor twice the period of a breathy voice passes for the note.
//! Where nothing dips far enough (breath, consonants, noise) or it is silent, there is no pitch.
//!
//! [`Grains`] moves the pitch by pitch-synchronous overlap-add (TD-PSOLA): two-period grains taken a
//! period of the voice apart and laid down a moved period apart. Each is taken about the voice's
//! pulse (where it is loudest each period), so it keeps the shape a period of the voice has: its
//! formants (the throat and mouth) stay where they were and only the note moves, unless the grains
//! are read faster or slower, which moves the formants alone. How far apart they are taken is where
//! the waveform is most like itself a period on, between samples, so they go together without a
//! seam. Where there is no pitch the grains are 5 ms apart and laid down where they were taken, which
//! gives the input back exactly, as does moving nothing.
//!
//! A voice known from end to end ([`Voice::known`], a clip's) is laid down again by
//! [`Voice::relaid`]: followed out to where each stretch of it begins and ends, and back in step with
//! what is around it there, which the live one can't be, not knowing what comes.
//!
//! It is late by the YIN frame's reach past the middle it finds a pitch for, a grain's reach past
//! that, and a quarter period to find the pulse in, all of the longest period it finds (that of
//! 70 Hz): 1548 samples at 48 kHz ([`latency`]).

use std::collections::VecDeque;
use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

use super::shift::Shift;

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
/// Moved by less than this, in semitones, a voice is taken for one that isn't, and comes back into
/// step with what it is made of.
pub(super) const STILL: f64 = 0.005;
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
/// How much nearer to where it was taken each grain of a voice moved no more is laid down, as a
/// share of its period: 17 cents, for half a second at the most.
const SETTLE: f64 = 0.01;
/// How many periods from where it should be a grain may be taken before its voice's are looked for
/// again.
const LOST: f64 = 2.5;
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
pub fn note(hz: f64) -> f64 {
    69.0 + 12.0 * (hz / 440.0).log2()
}

/// Finds a frame's period by YIN, its difference function computed through FFTs.
pub struct Yin {
    /// The shortest and longest lag looked at, and the window the difference sums over.
    shortest: usize,
    pub longest: usize,
    pub window: usize,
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
    pub fn new(rate: f64) -> Self {
        Self::between(rate, LOWEST, HIGHEST)
    }

    /// One that finds pitches from `lowest` to `highest`, in Hz.
    pub fn between(rate: f64, lowest: f64, highest: f64) -> Self {
        let longest = (rate / lowest).ceil() as usize;
        let window = longest * WINDOW_NUM / WINDOW_DEN;
        let size = (window + longest).next_power_of_two();
        let mut planner = FftPlanner::new();
        let forward = planner.plan_fft_forward(size);
        let inverse = planner.plan_fft_inverse(size);
        let scratch = vec![Complex::new(0.0, 0.0); forward.get_inplace_scratch_len().max(inverse.get_inplace_scratch_len())];
        let weights: Vec<f64> = (0..window).map(|j| 0.5 - 0.5 * (std::f64::consts::TAU * (j as f64 + 0.5) / window as f64).cos()).collect();
        Self {
            shortest: ((rate / highest).floor() as usize).max(2),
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
    pub fn frame(&self) -> usize {
        self.window + self.longest
    }

    /// The period of `x` (a frame long) in samples, between samples; none for no pitch. `before` is
    /// the period a frame earlier (0 for none).
    pub fn period(&mut self, x: &[f64], before: f64) -> Option<f64> {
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

/// A pitch found, at the middle of what it was found in.
#[derive(Clone, Copy, Debug, Default)]
pub struct Found {
    pub at: f64,
    /// The period in samples, 0 for no pitch.
    pub period: f64,
    /// The pitch found, what is made of it, and the note it is pulled to, as MIDI note numbers.
    pub pitch: f64,
    pub out: f64,
    pub target: f64,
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

/// A voice as it comes in: its sound, its pitch as it is found, and its periods.
pub struct Voice {
    rate: f64,
    latency: usize,
    hop: usize,
    unvoiced: f64,
    /// What came in, both sides and mixed to one, by sample (a ring, a power of two long).
    input: [Vec<f64>; 3],
    ring: usize,
    /// Samples taken in.
    n: i64,
    since: usize,
    yin: Yin,
    frame: Vec<f64>,
    found: VecDeque<Found>,
    /// The last period there was.
    lag: f64,
}

impl Voice {
    pub fn new(rate: f64) -> Self {
        let yin = Yin::new(rate);
        let ring = (8 * longest(rate) + 1024).next_power_of_two();
        Self {
            rate,
            latency: latency(rate),
            hop: ((rate * HOP).round() as usize).max(1),
            unvoiced: (rate * UNVOICED).round().max(8.0),
            input: [vec![0.0; ring], vec![0.0; ring], vec![0.0; ring]],
            ring,
            n: 0,
            since: 0,
            frame: vec![0.0; yin.frame()],
            yin,
            found: VecDeque::with_capacity(KEPT + 1),
            lag: 0.0,
        }
    }

    /// All of `sound` (its sides, silent past their ends) from sample `from` to `to`, its pitch
    /// `found` before, in order, its samples counted from `from` as those taken in are.
    pub fn known(rate: f64, sound: [&[f32]; 2], from: i64, to: i64, found: impl Iterator<Item = Found>) -> Self {
        let mut voice = Self::new(rate);
        voice.n = to - from;
        voice.ring = (voice.n as usize + 1).next_power_of_two().max(voice.ring);
        let side = |c: usize| (from..to).map(|i| usize::try_from(i).ok().and_then(|i| sound[c].get(i)).map_or(0.0, |v| *v as f64)).chain(std::iter::repeat(0.0)).take(voice.ring).collect::<Vec<f64>>();
        let (left, right) = (side(0), side(1));
        let mix = left.iter().zip(&right).map(|(l, r)| 0.5 * (l + r)).collect();
        voice.input = [left, right, mix];
        voice.found = found.collect();
        voice
    }

    /// Forgets all it took in.
    pub fn clear(&mut self) {
        self.input.iter_mut().for_each(|x| x.fill(0.0));
        (self.n, self.since, self.lag) = (0, 0, 0.0);
        self.found.clear();
    }

    fn slot(&self, i: i64) -> usize {
        (i & (self.ring as i64 - 1)) as usize
    }

    /// The sample heard now, of those taken in: `latency` before the newest; below 0 before there is.
    pub fn now(&self) -> i64 {
        self.n - 1 - self.latency as i64
    }

    /// What came in that is heard now.
    pub fn dry(&self) -> [f64; 2] {
        let m = self.now();
        if m < 0 { [0.0; 2] } else { [self.input[0][self.slot(m)], self.input[1][self.slot(m)]] }
    }

    /// The pitch heard now, as a MIDI note number; none where there is none.
    pub fn pitch(&self) -> Option<f64> {
        let period = self.period(self.now() as f64);
        (period > 0.0).then(|| note(self.rate / period))
    }

    /// What was found last, which is heard a little later; none before there was any.
    pub fn last(&self) -> Option<&Found> {
        self.found.back()
    }

    /// Takes in a sample of each side. Each pitch found (a MIDI note number, between notes; none for
    /// no pitch), so many seconds after the last, is given to `make` for what to make of it and the
    /// note it is pulled to.
    pub fn take(&mut self, x: [f64; 2], make: impl FnMut(Option<f64>, f64) -> [f64; 2]) {
        let s = self.slot(self.n);
        (self.input[0][s], self.input[1][s], self.input[2][s]) = (x[0], x[1], 0.5 * (x[0] + x[1]));
        self.n += 1;
        self.since += 1;
        if self.since >= self.hop && self.n >= self.frame.len() as i64 {
            self.since = 0;
            self.find(make);
        }
    }

    /// What was found about `t` (in samples taken in), between the two either side.
    pub fn about(&self, t: f64) -> Option<(Found, Found, f64)> {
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
    pub fn period(&self, t: f64) -> f64 {
        match self.about(t) {
            Some((a, b, k)) if a.period > 0.0 && b.period > 0.0 => a.period + (b.period - a.period) * k,
            Some((a, b, k)) => if k < 0.5 { a.period } else { b.period },
            None => 0.0,
        }
    }

    /// Finds the pitch of the frame that ends with the newest sample, and what to make of it.
    fn find(&mut self, mut make: impl FnMut(Option<f64>, f64) -> [f64; 2]) {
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
        let [out, target] = make(pitch, self.hop as f64 / self.rate);
        self.found.push_back(Found { at, period, pitch: pitch.unwrap_or(0.0), out, target });
        while self.found.len() > KEPT {
            self.found.pop_front();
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
        self.beside(t, period, 1).0
    }

    /// The same after `t` (`way` 1) or before it (−1), and how alike they are: 1 for the same.
    fn beside(&self, t: f64, period: f64, way: i64) -> (f64, f64) {
        let half = (0.5 * period).ceil() as i64;
        let t = t.round() as i64;
        let reach = (SEARCH * period).ceil().max(2.0);
        let (lo, hi) = ((period - reach).floor() as i64, (period + reach).ceil() as i64);
        // A long period is compared in about 200 places, which is as good.
        let every = (half / 100).max(1) as usize;
        let like = |lag: i64| {
            let (mut both, mut all) = (0.0, 1e-12);
            for k in (t - half..=t + half).step_by(every) {
                let (a, b) = (self.input[2][self.slot(k)], self.input[2][self.slot(k + way * lag)]);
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
        let by = if best.0 <= lo || best.0 >= hi || bend >= 0.0 { period } else { best.0 as f64 + (0.5 * (about.0 - about.1) / bend).clamp(-0.5, 0.5) };
        (by, best.1)
    }

    /// The newest sample a grain may be centred on and be read from, but for its own reach.
    fn newest(&self) -> f64 {
        self.n as f64 - (TAPS / 2) as f64 - 2.0
    }
}

/// The voice's periods, one after the other, as far as they are followed. Each that lays grains has
/// its own: how a period is followed hangs on when it is asked for, the pitch there being known the
/// better the later.
struct Periods {
    marks: VecDeque<Mark>,
    /// Whether they were started on since the last grain that had a pitch.
    begun: bool,
}

impl Periods {
    fn new() -> Self {
        Self { marks: VecDeque::with_capacity(MARKS), begun: false }
    }

    fn clear(&mut self) {
        self.marks.clear();
        self.begun = false;
    }

    fn go_on_from(&mut self, other: &Self) {
        self.marks.clear();
        self.marks.extend(&other.marks);
        self.begun = other.begun;
    }

    /// Lets go of those so long before sample `m` that no grain is taken there any more.
    fn forget(&mut self, voice: &Voice, m: i64) {
        while self.marks.len() > 1 && self.marks[0].at < m as f64 - 4.0 * voice.yin.longest as f64 {
            self.marks.pop_front();
        }
    }

    /// Follows the voice's periods up to the first at `t` or later, as far as a grain on them can
    /// be read.
    fn follow(&mut self, voice: &Voice, t: f64) {
        while let Some(last) = self.marks.back().copied().filter(|m| m.at < t) {
            let period = voice.period(last.at + last.period);
            let newest = voice.newest();
            if period <= 0.0 || last.at + (1.5 + SEARCH) * period > newest {
                break;
            }
            let at = last.at + voice.next(last.at, period);
            // The pulse is where it was, and moves no faster than a tenth of a period a period as
            // the voice's sound changes; past half a period it is the next one's.
            let there = at + last.pulse;
            if there + period > newest {
                break;
            }
            let moved = voice.pulse(there, 0.25 * period, period) - there;
            let mut pulse = last.pulse + moved.clamp(-0.1 * period, (0.1 * period).min(newest - there - period));
            if pulse.abs() > 0.5 * period {
                pulse -= period * pulse.signum();
            }
            self.marks.push_back(Mark { at, pulse, period });
        }
    }

    /// The period nearest `t`.
    fn nearest(&self, t: f64) -> Option<Mark> {
        let i = self.marks.partition_point(|m| m.at < t);
        let after = self.marks.get(i).copied();
        let before = i.checked_sub(1).map(|j| self.marks[j]);
        match (before, after) {
            (Some(b), Some(a)) => Some(if t - b.at <= a.at - t { b } else { a }),
            (b, a) => b.or(a),
        }
    }

    /// Starts on the voice's periods afresh, from its pulse near `t`.
    fn start(&mut self, voice: &Voice, t: f64, period: f64) {
        let from = voice.pulse(t, 0.5 * period.min(voice.unvoiced), period).min(voice.newest() - period);
        self.marks.clear();
        self.marks.push_back(Mark { at: from, pulse: 0.0, period });
        self.begun = true;
    }
}

/// How much louder grains are laid down `close` times as close together as they were, for a voice to
/// be as loud as it was: closer than they are long they add up to more of the same, further apart to
/// less.
fn loudness(close: f64) -> f64 {
    (close.ln().abs() * 0.5).exp()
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

/// The voice laid down again, moved. Several can be made of one [`Voice`], each moved its own way.
pub struct Grains {
    /// The sides it makes: 0 the left, 1 the right.
    pub sides: std::ops::Range<usize>,
    /// Whether what is heard is always divided by how much of the grains there is over it, and a
    /// voice moved no more stays as late as it was until it ends. Else moved far down there is
    /// silence between the grains, they are as loud together as they were, and moved no more they
    /// come back into step.
    even: bool,
    /// How much of the grains there must be over a sample for it to be made whole by it, now and
    /// where that goes, as gradually as a grain with no pitch rises.
    least: f64,
    least_to: f64,
    /// The grains laid down and their windows summed, by sample (a ring).
    sum: [Vec<f64>; 3],
    /// The grain laid down last, and the sample the next one is due at.
    laid: Laid,
    due: i64,
    /// Whether it has laid none down yet, and how far it has come in since it did, from 0 to 1.
    fresh: bool,
    come: f64,
    periods: Periods,
}

impl Grains {
    pub fn new(rate: f64, sides: std::ops::Range<usize>, even: bool) -> Self {
        let ring = (8 * longest(rate) + 1024).next_power_of_two();
        Self { sides, even, least: 0.0, least_to: 0.0, sum: [vec![0.0; ring], vec![0.0; ring], vec![0.0; ring]], laid: Laid::default(), due: 0, fresh: true, come: 1.0, periods: Periods::new() }
    }

    /// Goes on from where `other` is.
    pub fn go_on_from(&mut self, other: &Self) {
        for (to, from) in self.sum.iter_mut().zip(&other.sum) {
            to.copy_from_slice(from);
        }
        self.periods.go_on_from(&other.periods);
        (self.least, self.least_to, self.laid, self.due) = (other.least, other.least_to, other.laid, other.due);
        (self.fresh, self.come) = (other.fresh, other.come);
    }

    /// Forgets what it laid down.
    pub fn clear(&mut self) {
        self.sum.iter_mut().for_each(|x| x.fill(0.0));
        self.periods.clear();
        (self.least, self.least_to, self.laid, self.due, self.fresh) = (0.0, 0.0, Laid::default(), 0, true);
    }

    /// The sample heard now of the voice moved, `shift` giving how far at each moment (in samples
    /// taken in). To be asked for once after each taken in.
    pub fn next(&mut self, voice: &Voice, shift: impl Fn(&Voice, f64) -> Shift) -> [f64; 2] {
        let m = voice.now();
        if m < 0 {
            return [0.0; 2];
        }
        if self.fresh {
            // From now on, however long the voice has been heard.
            (self.laid.at, self.due) = (m as f64, m);
        }
        self.periods.forget(voice, m);
        while m >= self.due && self.lay(voice, m, &shift) {}
        let s = voice.slot(m);
        let weight = self.sum[2][s];
        self.least += (self.least_to - self.least).clamp(-1.0 / voice.unvoiced, 1.0 / voice.unvoiced);
        let over = weight.max(self.least);
        let dry = voice.dry();
        let wet = std::array::from_fn(|c| if over > 1e-9 { self.sum[c][s] / over } else { dry[c] });
        (self.sum[0][s], self.sum[1][s], self.sum[2][s]) = (0.0, 0.0, 0.0);
        if self.come < 1.0 {
            let come = 0.5 - 0.5 * (std::f64::consts::PI * self.come).cos();
            self.come = (self.come + 1.0 / voice.unvoiced).min(1.0);
            return wet.map(|v: f64| v * come);
        }
        wet
    }

    /// Lays down a grain centred at `at`, `late` samples later than it is taken, reaching so far
    /// before and after, from sample `first` on (what is before has come out). It is read `pace`
    /// times as fast as it came in, and `gain` times as loud.
    #[allow(clippy::too_many_arguments)]
    fn grain(&mut self, voice: &Voice, at: f64, late: f64, reach: [f64; 2], pace: f64, gain: f64, first: i64) {
        let (lo, hi) = (((at - reach[0]).floor() as i64 + 1).max(first), (at + reach[1]).ceil() as i64 - 1);
        let step = reach.map(|half| std::f64::consts::PI / half);
        let window = |k: i64| 0.5 + 0.5 * ((k as f64 - at) * step[(k as f64 >= at) as usize]).cos();
        if pace != 1.0 {
            let cut = if pace > 1.0 { pace * super::shift::UNDER } else { pace };
            for k in lo..=hi {
                let (w, s) = (window(k), voice.slot(k));
                let v = super::stretch::near(at - late + (k as f64 - at) * pace, cut, |i| [voice.input[0][voice.slot(i)], voice.input[1][voice.slot(i)]]);
                for c in self.sides.clone() {
                    self.sum[c][s] += v[c] * w * gain;
                }
                self.sum[2][s] += w;
            }
            return;
        }
        // Every sample of it is read as far between two, so the windowed sinc it is read through is
        // made once.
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
        for k in lo..=hi {
            let (w, s) = (window(k), voice.slot(k));
            for c in self.sides.clone() {
                let v = if exact {
                    voice.input[c][voice.slot(k + whole + (part > 0.5) as i64)]
                } else {
                    let from = k + whole - (TAPS / 2 - 1) as i64;
                    taps.iter().enumerate().map(|(i, t)| t * voice.input[c][voice.slot(from + i as i64)]).sum()
                };
                self.sum[c][s] += v * w * gain;
            }
            self.sum[2][s] += w;
        }
    }

    /// Lays down a grain with no pitch at `at`.
    fn unvoiced(&mut self, voice: &Voice, at: f64, pace: f64, m: i64) -> bool {
        let unvoiced = self.laid.unvoiced + 1;
        let half = voice.unvoiced;
        let late = if unvoiced > UNVOICED_HELD { 0.0 } else { self.laid.late };
        if self.even {
            self.grain(voice, at, late, [half; 2], pace, 1.0, m);
        } else {
            self.least_to = 0.0;
            self.grain(voice, at, late, [half.min((at - m as f64).max(1.0)), half], pace, 1.0, m);
        }
        self.laid = Laid { at, late, unvoiced, ..Laid::default() };
        self.fresh = false;
        true
    }

    /// Lays down the grain after the last, if it reaches sample `m`; says whether it did.
    fn lay(&mut self, voice: &Voice, m: i64, shift: &impl Fn(&Voice, f64) -> Shift) -> bool {
        let last = self.laid;
        let voiced = |period: f64| period > 0.0;
        // Where it goes: a period of the pitch it is moved to after the last.
        let shift = shift(voice, last.at);
        let still = shift.pitch.abs() < STILL;
        let up = if still { 1.0 } else { 2f64.powf(shift.pitch / 12.0) };
        let pace = if shift.formant.abs() < 0.005 { 1.0 } else { 2f64.powf(shift.formant / 12.0) };
        let step = if voiced(last.period) {
            let period = voice.period(last.at);
            (if voiced(period) { period } else { last.period }) / up
        } else {
            voice.unvoiced
        };
        if self.fresh && !self.even {
            // From silence, unless it is what came in from the start on; without a pitch, for it to
            // have one from its first whole grain on.
            self.come = if pace == 1.0 && m == 0 { 1.0 } else { 0.0 };
            return self.unvoiced(voice, last.at, pace, m);
        }
        let mut at = last.at + step;
        let period = voice.period(at);
        if !voiced(period) {
            // No pitch: 5 ms after the last, as late as the voice was until it is clear that it is
            // over, then where it was taken.
            let half = voice.unvoiced;
            let at = last.at + if voiced(last.period) { step.min(half) } else { half };
            if at - half > m as f64 {
                self.due = (at - half).ceil() as i64;
                return false;
            }
            // Known late, it rises as the last falls, not from where it would be by now.
            let falls = if voiced(last.period) { last.at + last.period / pace } else { last.at + half } - m as f64;
            let at = if self.even { at } else { at.max(m as f64 + falls.clamp(1.0, half)) };
            return self.unvoiced(voice, at, pace, m);
        }
        // A grain a period either side of the voice's pulse; laid down a little before the first
        // sample it reaches comes out, as its pulse may be a tenth of a period off the last's. Read
        // slower it reaches further, as far ahead as the voice is known.
        let pulse = if voiced(last.period) { self.periods.marks.back().map_or(0.0, |m| m.pulse) } else { 0.0 };
        let ahead = 1.1 * period * (1.0 / pace).clamp(1.0, ((voice.latency as f64 / period - 1.6) / 1.1).max(1.0));
        // One that starts is looked for so early that one of its periods begins by the time the grain
        // before it is at its loudest.
        let from = if self.even || voiced(last.period) { ahead } else { ahead.max(voice.unvoiced + period) };
        if at + pulse - from > m as f64 {
            self.due = (at + pulse - from).ceil() as i64;
            return false;
        }
        if !voiced(last.period) {
            // The voice starts: on its first pulse, looked for once however long that is waited for.
            if !self.periods.begun || self.periods.marks.is_empty() {
                self.periods.start(voice, at - last.late, period);
            }
            if self.even {
                if let Some(mark) = self.periods.nearest(at - last.late) {
                    at = mark.at + last.late;
                }
            } else {
                // Its pitch is known a little after it starts, when a grain near there would come in
                // part of the way through its rise, with a step. It starts on the first that can rise
                // from nothing, when that was sung, those without a pitch going on until it is well
                // on its way.
                let rise = |k: &Mark| (k.period / pace).min(ahead / 1.1);
                self.periods.follow(voice, m as f64 + ahead + period);
                let first = self.periods.marks.iter().find(|k| k.at - rise(k) > m as f64 - 1.0).copied();
                let begins = first.map_or(f64::MAX, |k| k.at - rise(&k));
                // Where the pitch was gone again before there was one, it is looked for anew.
                self.periods.begun = first.is_some();
                if begins > last.at + 0.5 * voice.unvoiced {
                    if last.at <= m as f64 {
                        return self.unvoiced(voice, last.at + voice.unvoiced, pace, m);
                    }
                    self.due = last.at.ceil() as i64;
                    return false;
                }
                let Some(first) = first.filter(|_| begins <= m as f64) else {
                    self.due = begins.ceil() as i64;
                    return false;
                };
                at = first.at;
            }
        }
        self.periods.follow(voice, at - last.late.min(0.0));
        let mark = if still && voiced(last.period) {
            // Moving nothing, each period follows the last as it was sung.
            let before = last.at - last.late;
            let next = self.periods.marks.iter().find(|k| k.at > before + 0.5 * last.period).copied();
            if let Some(next) = next {
                let nearer = if self.even { 0.0 } else { SETTLE * next.period };
                at = next.at + last.late - last.late.clamp(-nearer, nearer);
            }
            next.or_else(|| self.periods.nearest(at))
        } else {
            self.periods.nearest(at)
        };
        let Some(mut mark) = mark else { return false };
        if (at - mark.at).abs() > LOST * period {
            // Its periods were lost where it had no pitch for less than this grain's step.
            self.periods.start(voice, at.min(voice.newest() - period), period);
            mark = self.periods.marks[0];
        }
        self.periods.begun = false;
        let late = at - mark.at;
        let half = mark.period / pace;
        let close = up / pace;
        let gain = if self.even { 1.0 } else { loudness(close) };
        self.least_to = if self.even { 0.0 } else { (1.0 - close).max(0.0) };
        // Read faster or slower about the same moment of the period each, wherever its pulse is.
        let centre = |pulse: f64| (at + pulse / pace, late + pulse * (1.0 / pace - 1.0));
        let (to, by) = centre(mark.pulse);
        // From nothing on, but in Pitch Correct, which stays as it was.
        let rises = half.min((to - m as f64).max(if self.even { mark.period.min(half) } else { 1.0 }));
        self.grain(voice, to, by, [rises, half], pace, gain, m);
        if voiced(last.period) && mark.pulse > last.pulse + 0.5 * mark.period {
            // The pulse has become the next period's: that one's before it too, so none is left out.
            let (to, by) = centre(mark.pulse - mark.period);
            let rises = if self.even { half } else { half.min((to - m as f64).max(1.0)) };
            self.grain(voice, to, by, [rises, half], pace, gain, m);
        }
        self.laid = Laid { at, late, pulse: mark.pulse, period: mark.period, unvoiced: 0 };
        self.fresh = false;
        true
    }
}

/// How far a voice laid down again may be off the pitch asked for, to come back in step where it
/// ends: as a share of it, all along (2 cents), and where nothing it must be in step with is next to it
/// (3). What that leaves goes into the glides next to parts that aren't moved.
const OFF: f64 = 0.0012;
const OFF_ENDING: f64 = 0.0017;
/// How alike two periods are for a voice to go on (or have begun) past where a pitch was found, and
/// how loud the further one must be against the nearer, as a share of its power.
const ALIKE: f64 = 0.8;
const FADED: f64 = 0.01;

/// A stretch of a voice to be laid down again (see [`Voice::relaid`]).
#[derive(Clone, Copy, Debug)]
pub struct Stretch {
    /// Where it starts and ends, a pitch found all the way between.
    pub from: f64,
    pub to: f64,
    /// How far the voice may be followed before its start and past its end, for a voice that begins
    /// or ends there; 0 where it goes on, as it was.
    pub before: f64,
    pub after: f64,
    /// How long the glides are to parts that go on.
    pub glide: f64,
}

impl Voice {
    /// The mean power over the period about `t`.
    fn power(&self, t: f64, period: f64) -> f64 {
        let half = (0.5 * period).ceil() as i64;
        let t = t.round() as i64;
        (t - half..=t + half).map(|k| self.input[2][self.slot(k)].powi(2)).sum::<f64>() / (2 * half + 1) as f64
    }

    /// Follows its periods on from `mark`, `way` 1 or −1, no further than `reach`, for as long as
    /// each is like the last.
    fn trail(&self, mark: Mark, way: i64, reach: f64) -> Vec<Mark> {
        let mut trail: Vec<Mark> = Vec::new();
        let mut last = mark;
        let loud = self.power(mark.at, mark.period);
        loop {
            let (by, alike) = self.beside(last.at, last.period, way);
            let at = last.at + way as f64 * by;
            let inside = at - 2.0 * last.period > 0.0 && at + 2.0 * last.period < self.newest();
            if !inside || (at - mark.at).abs() > reach || alike < ALIKE || self.power(at, last.period) < FADED * loud {
                return trail;
            }
            last = Mark { at, ..last };
            trail.push(last);
        }
    }

    /// `stretch` of it laid down again as `shift` moves it at each moment: from which sample on, and
    /// its sides. It is what it was at its first and last sample, and in step with it there, or as
    /// near as it can be where the voice ends. None where it has no period to go by.
    pub fn relaid(&self, stretch: Stretch, shift: impl Fn(f64) -> Shift) -> Option<(i64, [Vec<f32>; 2])> {
        let period = self.period(stretch.from);
        if period <= 0.0 {
            return None;
        }
        // Its periods, from the first whole one of it to the last, and past them.
        let mut periods = Periods::new();
        periods.start(self, stretch.from + if stretch.before > 0.0 { 0.0 } else { 0.5 * period }, period);
        periods.follow(self, stretch.to);
        if stretch.after <= 0.0 {
            while periods.marks.back().is_some_and(|m| m.at > stretch.to) {
                periods.marks.pop_back();
            }
        }
        let (first, last) = (*periods.marks.front()?, *periods.marks.back()?);
        if stretch.before > 0.0 {
            self.trail(first, -1, stretch.before).into_iter().for_each(|m| periods.marks.push_front(m));
        }
        if stretch.after > 0.0 {
            periods.marks.extend(self.trail(last, 1, stretch.after));
        }
        let (first, last) = (*periods.marks.front()?, *periods.marks.back()?);
        let up = |t: f64| 2f64.powf(shift(t).pitch / 12.0);
        // Where grains go: a moved period apart, from the first period to the last.
        let period_at = |t: f64| Some(self.period(t)).filter(|p| *p > 0.0).unwrap_or(if t < stretch.from { first.period } else { last.period });
        let mut at = vec![first.at];
        while let Some(t) = at.last().copied().filter(|t| *t < last.at) {
            at.push(t + period_at(t) / up(t));
        }
        if at.len() > 2 && at[at.len() - 1] - last.at > last.at - at[at.len() - 2] {
            at.pop();
        }
        if at.len() < 3 {
            return None;
        }
        // The last lands on the last period: each step a little longer or shorter for it, and over
        // the glides more, where that isn't enough.
        let off = last.at - at[at.len() - 1];
        let length = last.at - first.at;
        let tied = [stretch.before <= 0.0, stretch.after <= 0.0];
        let most = length * if tied == [false; 2] { OFF_ENDING } else { OFF };
        let even = off.clamp(-most, most);
        let glide = |t: f64| {
            let near = |tied: bool, from_edge: f64| if tied && from_edge < stretch.glide { 0.5 - 0.5 * (std::f64::consts::TAU * from_edge / stretch.glide).cos() } else { 0.0 };
            near(tied[0], t - first.at) + near(tied[1], last.at - t)
        };
        let steps: Vec<(f64, f64)> = at.windows(2).map(|w| (w[1] - w[0], (w[1] - w[0]) * glide(0.5 * (w[0] + w[1])))).collect();
        let (whole, glides) = steps.iter().fold((0.0, 0.0), |(a, b), s| (a + s.0, b + s.1));
        let left = if glides > 0.0 { (off - even) / glides } else { 0.0 };
        for (i, (step, glide)) in steps.iter().enumerate() {
            at[i + 1] = at[i] + step * (1.0 + even / whole) + glide * left;
        }
        // Laid down, each from the period nearest.
        let (lo, hi) = (first.at.ceil() as i64, last.at.floor() as i64);
        let mut grains = Grains::new(self.rate, 0..2, false);
        grains.sum.iter_mut().for_each(|s| *s = vec![0.0; self.ring]);
        let mut before = first.pulse;
        for &t in &at {
            let mark = periods.nearest(t)?;
            let shift = shift(t);
            let pace = 2f64.powf(shift.formant / 12.0);
            let gain = loudness(up(t) / pace);
            let (late, half) = (t - mark.at, mark.period / pace);
            grains.grain(self, t + mark.pulse / pace, late + mark.pulse * (1.0 / pace - 1.0), [half; 2], pace, gain, lo);
            if mark.pulse > before + 0.5 * mark.period {
                let pulse = mark.pulse - mark.period;
                grains.grain(self, t + pulse / pace, late + pulse * (1.0 / pace - 1.0), [half; 2], pace, gain, lo);
            }
            before = mark.pulse;
        }
        // From what it was into it over its first period, and back over its last.
        let sides = std::array::from_fn(|c| {
            let laid = (lo..=hi).map(|k| {
                let (t, s) = (k as f64, self.slot(k));
                let shift = shift(t);
                let least = (1.0 - 2f64.powf((shift.pitch - shift.formant) / 12.0)).max(0.0);
                let over = grains.sum[2][s].max(least);
                let dry = self.input[c][s];
                let wet = if over > 1e-9 { grains.sum[c][s] / over } else { dry };
                let inside = ((t - first.at) / first.period).min((last.at - t) / last.period).clamp(0.0, 1.0);
                (dry + (wet - dry) * (0.5 - 0.5 * (std::f64::consts::PI * inside).cos())) as f32
            });
            laid.collect()
        });
        Some((lo, sides))
    }
}
