//! Running a sound faster than the output and bringing it back down, so what a waveshaper, FM or a
//! hard sync adds above the output's Nyquist frequency is filtered away rather than folding back into
//! what is heard; and halving a sample's rate, for playing it higher without folding.

use std::sync::OnceLock;

/// How long the lowpass is, in output samples either side of its middle: every factor delays the
/// sound by this much, so voices at different factors line up.
pub const DELAY: usize = 12;
/// The highest factor.
pub const FASTEST: usize = 4;

/// 4-point cubic Hermite interpolation at `t` (0 to 1) between `x0` and `x1`.
#[inline(always)]
pub fn hermite(xm1: f64, x0: f64, x1: f64, x2: f64, t: f64) -> f64 {
    let c = (x1 - xm1) * 0.5;
    let v = x0 - x1;
    let w = c + v;
    let a = w + v + (x2 - x0) * 0.5;
    let b = w + a;
    ((a * t - b) * t + c) * t + x0
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..40 {
        term *= (x / 2.0) * (x / 2.0) / (k * k) as f64;
        sum += term;
    }
    sum
}

/// Kaiser's window with `beta`, from 1 in its middle (`x` at 0) to its edges at 1.
pub(super) fn kaiser(x: f64, beta: f64) -> f64 {
    bessel_i0(beta * (1.0 - x * x).max(0.0).sqrt()) / bessel_i0(beta)
}

/// A linear-phase lowpass `taps` long cutting at `cutoff` (cycles a sample), Kaiser-windowed with `beta`.
fn lowpass(taps: usize, cutoff: f64, beta: f64) -> Vec<f64> {
    let middle = (taps - 1) as f64 / 2.0;
    let mut h: Vec<f64> = (0..taps)
        .map(|n| {
            let x = n as f64 - middle;
            let sinc = if x == 0.0 { 2.0 * cutoff } else { (std::f64::consts::TAU * cutoff * x).sin() / (std::f64::consts::PI * x) };
            sinc * kaiser(x / middle, beta)
        })
        .collect();
    let sum: f64 = h.iter().sum();
    for v in &mut h {
        *v /= sum;
    }
    h
}

/// The lowpass for coming down from `factor` (2 or 4): flat to 0.4 of the output's rate, down about
/// 80 dB from 0.6. What lies between the output's Nyquist and 0.6 of its rate folds back above 0.4 of
/// it, past hearing at 44.1 kHz and up.
fn taps(factor: usize) -> &'static [f64] {
    static TWO: OnceLock<Vec<f64>> = OnceLock::new();
    static FOUR: OnceLock<Vec<f64>> = OnceLock::new();
    let (cell, f) = if factor >= 4 { (&FOUR, 4) } else { (&TWO, 2) };
    cell.get_or_init(|| lowpass(2 * DELAY * f + 1, 0.5 / f as f64, 7.5))
}

/// Brings a stereo sound down from `factor` times the output's rate, a block of it at a time.
#[derive(Clone, Copy)]
pub struct Decimator {
    factor: usize,
    /// The last samples in, for the lowpass to reach back over, oldest first.
    past: [[f64; PAST]; 2],
}

/// The most samples a decimator keeps: the lowpass's reach at the highest factor, and a period more.
const PAST: usize = 2 * DELAY * 4 + 4;

impl Default for Decimator {
    fn default() -> Self {
        Self { factor: 1, past: [[0.0; PAST]; 2] }
    }
}

impl Decimator {
    /// Sets the factor; a change starts over from silence.
    pub fn set(&mut self, factor: usize) {
        if factor != self.factor {
            *self = Self { factor, ..Self::default() };
        }
    }

    /// Takes `input`, `factor` samples for each of `out`'s, and adds what it makes to `out`. At a
    /// factor of 1 it adds them as they are, `DELAY` samples late like the rest.
    pub fn run(&mut self, input: [&[f64]; 2], out: [&mut [f64]; 2]) {
        for (ch, (input, out)) in input.into_iter().zip(out).enumerate() {
            self.channel(ch, input, out);
        }
    }

    /// The same for a mono sound.
    pub fn run_mono(&mut self, input: &[f64], out: &mut [f64]) {
        self.channel(0, input, out);
    }

    /// The same for one side, 0 or 1.
    pub fn channel(&mut self, ch: usize, input: &[f64], out: &mut [f64]) {
        let f = self.factor;
        let taps = if f > 1 { taps(f) } else { &[] };
        let history = 2 * DELAY * f + f;
        let past = &mut self.past[ch];
        let at = |k: isize| if k >= 0 { input[k as usize] } else { past[(history as isize + k) as usize] };
        // Each output sample from the first of its period, so the delay is the same at any factor.
        for (j, o) in out.iter_mut().enumerate() {
            let first = (j * f) as isize;
            *o += if f == 1 {
                at(first - DELAY as isize)
            } else {
                taps.iter().enumerate().map(|(t, h)| h * at(first - t as isize)).sum::<f64>()
            };
        }
        // Keep the newest `history` samples.
        let n = input.len();
        if n >= history {
            past[..history].copy_from_slice(&input[n - history..]);
        } else {
            past.copy_within(n..history, 0);
            past[history - n..history].copy_from_slice(input);
        }
    }
}

/// Takes a stereo sound up to `factor` times its rate, a block of it at a time, for shaping there
/// and bringing back down with a `Decimator`: the samples between are filled in by the same lowpass,
/// so nothing above the sound's own Nyquist frequency (the copies of it zeros between would make)
/// is left for the shaping to fold back. Its output is `DELAY` samples (of the slow rate) late at any
/// factor, so up and down again are `2 * DELAY` late however far up they go.
#[derive(Clone, Copy)]
pub struct Interpolator {
    factor: usize,
    /// The last samples in, oldest first: as far back as the lowpass reaches.
    past: [[f64; REACH]; 2],
}

/// How many slow samples the lowpass reaches back over: its taps at the highest factor, a period each.
const REACH: usize = 2 * DELAY + 1;

impl Default for Interpolator {
    fn default() -> Self {
        Self { factor: 1, past: [[0.0; REACH]; 2] }
    }
}

impl Interpolator {
    /// Sets the factor; a change starts over from silence.
    pub fn set(&mut self, factor: usize) {
        if factor != self.factor {
            *self = Self { factor, ..Self::default() };
        }
    }

    /// Takes `input` and writes `factor` samples for each of them into `out`.
    pub fn run(&mut self, input: [&[f64]; 2], out: [&mut [f64]; 2]) {
        for (ch, (input, out)) in input.into_iter().zip(out).enumerate() {
            self.channel(ch, input, out);
        }
    }

    /// The same for one side, 0 or 1.
    pub fn channel(&mut self, ch: usize, input: &[f64], out: &mut [f64]) {
        let f = self.factor;
        let taps = if f > 1 { taps(f) } else { &[] };
        let past = &mut self.past[ch];
        let at = |k: isize| if k >= 0 { input[k as usize] } else { past[(REACH as isize + k) as usize] };
        for (n, period) in out.chunks_mut(f).enumerate() {
            if f == 1 {
                period[0] = at(n as isize - DELAY as isize);
                continue;
            }
            // Sample `p` of the period from every `f`th tap from the `p`th, each on a sample in;
            // the zeros between them weigh nothing. Times `f`, for the level the zeros took away.
            for (p, o) in period.iter_mut().enumerate() {
                *o = f as f64 * taps.iter().skip(p).step_by(f).enumerate().map(|(k, h)| h * at(n as isize - k as isize)).sum::<f64>();
            }
        }
        let n = input.len();
        if n >= REACH {
            past.copy_from_slice(&input[n - REACH..]);
        } else {
            past.copy_within(n.., 0);
            past[REACH - n..].copy_from_slice(input);
        }
    }
}

/// A stereo sound held back for as long as going up and down again takes, or for `N` samples where more
/// is done to it, to be mixed with what was made of it there.
#[derive(Clone, Copy)]
pub struct Held<const N: usize = { 2 * DELAY }> {
    frames: [[f64; 2]; N],
    at: usize,
}

impl<const N: usize> Default for Held<N> {
    fn default() -> Self {
        Self { frames: [[0.0; 2]; N], at: 0 }
    }
}

impl<const N: usize> Held<N> {
    /// Takes a frame and gives the one that came `N` before it.
    pub fn pass(&mut self, frame: [f64; 2]) -> [f64; 2] {
        let held = std::mem::replace(&mut self.frames[self.at], frame);
        self.at = (self.at + 1) % self.frames.len();
        held
    }
}

/// `x` at half its rate: lowpassed below its new Nyquist frequency, every other sample kept.
pub fn halve(x: &[f32]) -> Vec<f32> {
    static TAPS: OnceLock<Vec<f64>> = OnceLock::new();
    let taps = TAPS.get_or_init(|| lowpass(63, 0.22, 8.0));
    let middle = (taps.len() / 2) as isize;
    (0..x.len().div_ceil(2))
        .map(|j| {
            let centre = (2 * j) as isize;
            taps.iter().enumerate().map(|(t, h)| h * x.get((centre + middle - t as isize).max(-1) as usize).map_or(0.0, |v| *v as f64)).sum::<f64>() as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, rate: f64, n: usize) -> Vec<f64> {
        (0..n).map(|i| (std::f64::consts::TAU * hz * i as f64 / rate).sin()).collect()
    }

    fn down(factor: usize, x: &[f64]) -> Vec<f64> {
        let mut d = Decimator::default();
        d.set(factor);
        let mut out = vec![0.0; x.len() / factor];
        for (chunk, o) in x.chunks(16 * factor).zip(out.chunks_mut(16)) {
            let mut right = vec![0.0; o.len()];
            d.run([chunk, chunk], [o, &mut right]);
        }
        out
    }

    fn peak(x: &[f64]) -> f64 {
        x.iter().fold(0f64, |m, v| m.max(v.abs()))
    }

    fn up(factor: usize, x: &[f64]) -> Vec<f64> {
        let mut u = Interpolator::default();
        u.set(factor);
        let mut out = vec![0.0; x.len() * factor];
        for (chunk, o) in x.chunks(16).zip(out.chunks_mut(16 * factor)) {
            let mut right = vec![0.0; o.len()];
            u.run([chunk, chunk], [o, &mut right]);
        }
        out
    }

    /// How strong `hz` is in `x`, Hann-windowed.
    fn level(x: &[f64], hz: f64, rate: f64) -> f64 {
        let n = x.len();
        let (mut re, mut im, mut sum) = (0.0, 0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos();
            let a = std::f64::consts::TAU * hz * i as f64 / rate;
            (re, im, sum) = (re + v * w * a.cos(), im + v * w * a.sin(), sum + w);
        }
        2.0 * (re * re + im * im).sqrt() / sum
    }

    #[test]
    fn going_up_fills_in_the_tone_and_leaves_no_copies_above_it() {
        for factor in [2, 4] {
            let rate = 48000.0 * factor as f64;
            let y = up(factor, &tone(5000.0, 48000.0, 9600));
            let steady = &y[400 * factor..];
            assert!((level(steady, 5000.0, rate) - 1.0).abs() < 0.01, "{factor}×: the tone at its level");
            // Zeros between the samples would leave copies around the slow rate, 43 and 53 kHz.
            for copy in [43000.0, 53000.0].into_iter().filter(|c| *c < rate / 2.0) {
                assert!(level(steady, copy, rate) < 1e-4, "{factor}×: {copy} Hz left: {}", level(steady, copy, rate));
            }
        }
        // Up and down again, an impulse comes out 2 × DELAY late at any factor.
        for factor in [1, 2, 4] {
            let mut x = vec![0.0; 128];
            x[0] = 1.0;
            let y = down(factor, &up(factor, &x));
            let top = y.iter().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).unwrap().0;
            assert_eq!(top, 2 * DELAY, "{factor}×: late by {top}");
            assert!((y.iter().sum::<f64>() - 1.0).abs() < 1e-3, "{factor}×: at its level: {}", y.iter().sum::<f64>());
        }
    }

    #[test]
    fn coming_down_keeps_what_is_heard_and_drops_what_would_fold_back() {
        for factor in [2, 4] {
            let rate = 48000.0 * factor as f64;
            // A tone in the band passes at its level, DELAY output samples late.
            let kept = down(factor, &tone(5000.0, rate, 48000 * factor / 10));
            assert!((peak(&kept[200..]) - 1.0).abs() < 0.01, "{factor}×: 5 kHz passes: {}", peak(&kept[200..]));
            // One past what the output can hold, which would fold to 18 kHz, is gone.
            let gone = down(factor, &tone(30000.0, rate, 48000 * factor / 10));
            assert!(peak(&gone[200..]) < 1e-3, "{factor}×: 30 kHz is filtered away: {}", peak(&gone[200..]));
        }
        // An impulse comes out DELAY samples late at any factor, so voices line up.
        for factor in [1, 2, 4] {
            let mut x = vec![0.0; 64 * factor];
            x[0] = 1.0;
            let y = down(factor, &x);
            let top = y.iter().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).unwrap().0;
            assert_eq!(top, DELAY, "{factor}×: late by {top}");
        }
    }

    #[test]
    fn halving_keeps_the_band_below_its_new_nyquist() {
        let thirty_two = |x: Vec<f64>| x.into_iter().map(|v| v as f32).collect::<Vec<f32>>();
        let low: Vec<f64> = halve(&thirty_two(tone(3000.0, 48000.0, 9600))).into_iter().map(f64::from).collect();
        assert!((peak(&low[100..4700]) - 1.0).abs() < 0.01, "{}", peak(&low[100..4700]));
        let high: Vec<f64> = halve(&thirty_two(tone(16000.0, 48000.0, 9600))).into_iter().map(f64::from).collect();
        assert!(peak(&high[100..4700]) < 1e-3, "{}", peak(&high[100..4700]));
    }

    #[test]
    fn hermite_meets_its_points_and_follows_a_curve() {
        assert_eq!(hermite(0.0, 1.0, 2.0, 3.0, 0.0), 1.0);
        assert!((hermite(0.0, 1.0, 2.0, 3.0, 1.0) - 2.0).abs() < 1e-6);
        assert!((hermite(0.0, 1.0, 2.0, 3.0, 0.5) - 1.5).abs() < 1e-6, "a line stays a line");
    }
}
