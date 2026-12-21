//! The Transient Shaper: a hit's attack and its tail brought up or down, each by its own gain, in
//! each part of the spectrum on its own.
//!
//! After Thoshkahna, Nsabimana and Ramakrishnan, "A transient detection algorithm for audio using
//! iterative analysis of STFT" (ISMIR 2011): a transient is a vertical edge in the spectrogram, a
//! rise of the magnitude from one frame to the next, counted together with the neighbouring
//! frequencies so that one bin's flicker doesn't count; what rose is the transient's part of the
//! spectrum, and it is put back into sound with the phase the input had.
//!
//! The sound is cut into overlapping frames (`WINDOW` long, a quarter of that apart), each a
//! spectrum. It listens to each frame through a Blackman-Harris window, as the paper does, and to the
//! input made complex (a quadrature pair of allpass chains beside it), so that a low tone's level in
//! a frame shorter than its cycle doesn't rise and fall with its phase. Each bin's level is summed
//! over its neighbours, a third of an octave around it (the paper's ±3 bins, 75 Hz, at the least),
//! and held at its highest over `HOLD`, so a noise's flicker from frame to frame holds still. A bin's
//! attack is how far that stands above a follower rising slowly behind it, its tail how far it has
//! fallen below one falling slowly behind it; each, past `THRESHOLD` (a steady sound's flicker) and
//! up to `FULL`, takes that much of the Attack or the Sustain, in dB. A bin far under the frame's
//! loudest is only that one's spill and shapes nothing. The gains multiply the frame's spectrum (both
//! sides by the same, so the picture doesn't move) and the frames are added back together. A hi-hat
//! over a bass is shaped where it is and the bass under it isn't moved; a steady tone, or Attack and
//! Sustain at 0, comes out as it went in.
//!
//! That takes a frame: the device is `latency` samples late, which it says so the mix lines up.

use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

use super::dsp::{Block, Context, Effect, Glides, SLICE, db_to_gain, peak};
use crate::model::transient as t;

/// How long a frame is, in seconds: about this, a power of two of samples.
const WINDOW: f64 = 0.02;
/// Frames start this many times a frame.
const OVERLAP: usize = 4;
/// A bin's neighbours reach a sixth of an octave either side, and `REACH` Hz at least.
const SIXTH: f64 = 1.122_462_048_309_373;
const REACH: f64 = 75.0;
/// The slow followers: the one behind a rise catches up over `RISE` and comes down over
/// `RISE_FALL`; the one behind a fall comes down over `FALL`.
const RISE: f64 = 0.012;
const RISE_FALL: f64 = 0.04;
const FALL: f64 = 0.25;
/// A bin's rise (or fall) of this many dB counts for nothing, a steady sound's flicker; by `FULL` it
/// takes the whole Attack (or Sustain).
const THRESHOLD: f64 = 1.5;
const FULL: f64 = 9.0;
/// How long a level holds its highest.
const HOLD: f64 = 0.025;
/// Under this (against a full-scale sine) is silence.
const FLOOR: f64 = 1e-7;
/// A bin this many dB under the frame's loudest is only that one's spill.
const QUIET: f64 = 80.0;
/// Where the two chains' first-order allpasses turn (Hz): what comes out of the first is 90° ahead
/// of what comes out of the second, within 2° from 18 Hz to 1.2 kHz. Above, a tone's bins are far
/// enough from its mirror image below zero that its level holds still anyway.
const IN_PHASE: [f64; 3] = [38.91, 308.23, 3347.56];
const QUADRATURE: [f64; 3] = [9.41, 112.07, 856.98];

/// How many samples late the shaper is at `sample_rate`.
pub fn latency(sample_rate: f32) -> usize {
    frame_len(sample_rate) - 1
}

fn frame_len(sample_rate: f32) -> usize {
    ((sample_rate as f64 * WINDOW).ceil() as usize).next_power_of_two().max(64)
}

/// A chain of first-order allpasses, one side's.
#[derive(Clone, Copy, Default)]
struct Allpass {
    coef: [f64; 3],
    x: [f64; 3],
    y: [f64; 3],
}

impl Allpass {
    fn new(turns: [f64; 3], sample_rate: f64) -> Self {
        let coef = turns.map(|hz| {
            let t = (std::f64::consts::PI * hz / sample_rate).tan();
            (t - 1.0) / (t + 1.0)
        });
        Self { coef, ..Default::default() }
    }

    fn run(&mut self, mut v: f64) -> f64 {
        for s in 0..3 {
            let y = self.coef[s] * (v - self.y[s]) + self.x[s];
            self.x[s] = v;
            self.y[s] = if y.abs() < 1e-30 { 0.0 } else { y };
            v = self.y[s];
        }
        v
    }
}

/// A bin, and how it is followed.
#[derive(Clone, Copy, Default)]
struct Bin {
    /// Its neighbourhood's level, as held.
    level: f64,
    /// The follower behind a rise and the one behind a fall.
    rise: f64,
    fall: f64,
}

pub struct TransientShaper {
    n: usize,
    hop: usize,
    fft: Arc<dyn Fft<f64>>,
    ifft: Arc<dyn Fft<f64>>,
    scratch: Vec<Complex<f64>>,
    /// The frame (left real, right imaginary) through `window`: what is shaped.
    spectrum: Vec<Complex<f64>>,
    /// Each side's frame made complex, through `look`: what is listened to.
    heard: [Vec<Complex<f64>>; 2],
    /// The square root of a Hann window, for taking a frame and for putting it back; a
    /// Blackman-Harris one for listening.
    window: Vec<f64>,
    look: Vec<f64>,
    /// What the frames add up to where they overlap, times the transform's length.
    norm: f64,
    /// Each side's allpass chains: in phase and a quarter turn behind.
    chains: [[Allpass; 2]; 2],
    /// The last `n` samples in, each side, as they are and made complex; and what the shaped frames
    /// add up to, ahead of what comes out. All rings at `at`.
    input: [Vec<f64>; 2],
    complex: [Vec<Complex<f64>>; 2],
    output: [Vec<f64>; 2],
    at: usize,
    /// Samples since the last frame.
    count: usize,
    /// How many of the next samples out a shaped frame reaches; past it, what comes out is the input
    /// as it was, exactly.
    shaped: usize,
    bins: Vec<Bin>,
    /// How many bins either side each bin's neighbours reach.
    reach: Vec<usize>,
    /// The bins' levels summed up to each.
    sums: Vec<f64>,
    /// Each bin's neighbourhood's level over the last `hold` frames, a ring for each.
    held: Vec<f64>,
    hold: usize,
    frame: usize,
    /// Each bin's gain: in dB, then as it multiplies.
    gain: Vec<f64>,
    /// How far the followers move each frame: (rise up, rise down, fall down).
    rates: (f64, f64, f64),
    floor: f64,
    quiet: f64,
    /// The last frame's gain over its whole spectrum.
    overall: f64,
    glides: Glides,
    last: Option<super::Probe>,
}

impl TransientShaper {
    pub fn new(sample_rate: f64) -> Self {
        let n = frame_len(sample_rate as f32);
        let hop = n / OVERLAP;
        let mut planner = FftPlanner::new();
        let (fft, ifft) = (planner.plan_fft_forward(n), planner.plan_fft_inverse(n));
        let scratch = vec![Complex::new(0.0, 0.0); fft.get_inplace_scratch_len().max(ifft.get_inplace_scratch_len())];
        let turn = |j: usize| std::f64::consts::TAU * j as f64 / n as f64;
        let window: Vec<f64> = (0..n).map(|j| (0.5 - 0.5 * turn(j).cos()).sqrt()).collect();
        let look: Vec<f64> = (0..n).map(|j| 0.35875 - 0.48829 * turn(j).cos() + 0.14128 * (2.0 * turn(j)).cos() - 0.01168 * (3.0 * turn(j)).cos()).collect();
        let norm = (0..OVERLAP).map(|m| window[m * hop].powi(2)).sum::<f64>() * n as f64;
        // A full-scale sine made complex comes to the window's sum in its bin.
        let floor = FLOOR * look.iter().sum::<f64>();
        // A third of an octave around each bin, and the paper's three bins either side (75 Hz at its
        // 25 Hz bins) at least.
        let bin_hz = sample_rate / n as f64;
        let reach = (0..=n / 2).map(|k| ((k as f64 * (SIXTH - 1.0)).round() as usize).max((REACH / bin_hz).round().max(1.0) as usize)).collect();
        let coef = |seconds: f64| (-(hop as f64 / sample_rate) / seconds).exp();
        let hold = (HOLD * sample_rate / hop as f64).round().max(1.0) as usize;
        let chain = [Allpass::new(IN_PHASE, sample_rate), Allpass::new(QUADRATURE, sample_rate)];
        let zero = Complex::new(0.0, 0.0);
        Self {
            n,
            hop,
            fft,
            ifft,
            scratch,
            spectrum: vec![zero; n],
            heard: [vec![zero; n], vec![zero; n]],
            window,
            look,
            norm,
            chains: [chain, chain],
            input: [vec![0.0; n], vec![0.0; n]],
            complex: [vec![zero; n], vec![zero; n]],
            output: [vec![0.0; n], vec![0.0; n]],
            at: 0,
            count: 0,
            shaped: 0,
            bins: vec![Bin::default(); n / 2 + 1],
            reach,
            sums: vec![0.0; n / 2 + 2],
            held: vec![0.0; hold * (n / 2 + 1)],
            hold,
            frame: 0,
            gain: vec![1.0; n / 2 + 1],
            rates: (coef(RISE), coef(RISE_FALL), coef(FALL)),
            floor,
            quiet: 10f64.powf(-QUIET / 20.0),
            overall: 1.0,
            glides: Glides::new(),
            last: None,
        }
    }

    /// Follows the frame of the last `n` samples (the oldest at `start` in the rings), shapes it by
    /// `attack` and `sustain` in dB at `mix`, and adds it to what comes out.
    fn frame(&mut self, start: usize, attack: f64, sustain: f64, mix: f64) {
        let n = self.n;
        for (side, heard) in self.heard.iter_mut().enumerate() {
            for (j, h) in heard.iter_mut().enumerate() {
                *h = self.complex[side][(start + j) % n] * self.look[j];
            }
            self.fft.process_with_scratch(heard, &mut self.scratch);
        }
        let bins = n / 2 + 1;
        // Each bin's level summed over its neighbours (eq. 5 of the paper sums the rises so), so a
        // bin counts by how much of what is around it rose or fell: one bin's flicker counts for
        // little, and a steady tone's bins aren't moved by a hit's spill beside them.
        let mut sum = 0.0;
        self.sums[0] = 0.0;
        for k in 0..bins {
            sum += self.heard[0][k].norm().max(self.heard[1][k].norm());
            self.sums[k + 1] = sum;
        }
        let slot = self.frame % self.hold;
        self.frame += 1;
        let mut loudest = 0f64;
        for k in 0..bins {
            let (from, to) = (k.saturating_sub(self.reach[k]), (k + self.reach[k] + 1).min(bins));
            let ring = &mut self.held[k * self.hold..(k + 1) * self.hold];
            ring[slot] = self.sums[to] - self.sums[from];
            // The highest over the last `HOLD`: a noise's level, which flickers frame by frame, held
            // steady, and up at once when a hit comes.
            self.bins[k].level = ring.iter().fold(0f64, |m, v| m.max(*v)) / (to - from) as f64;
            loudest = loudest.max(self.bins[k].level);
        }
        let floor = (loudest * self.quiet).max(self.floor);
        let share = |by: f64| ((by - THRESHOLD) / (FULL - THRESHOLD)).clamp(0.0, 1.0);
        let db = |x: f64| 20.0 * x.max(floor * 1e-3).log10();
        let (up, rise_down, down) = self.rates;
        let mut any = false;
        for (bin, gain) in self.bins.iter_mut().zip(&mut self.gain) {
            let level = bin.level;
            *gain = if level > floor { (attack * share(db(level) - db(bin.rise)) + sustain * share(db(bin.fall) - db(level))).clamp(-24.0, 24.0) } else { 0.0 };
            any |= *gain != 0.0;
            bin.rise = if level > bin.rise { level + up * (bin.rise - level) } else { level + rise_down * (bin.rise - level) };
            bin.fall = if level > bin.fall { level } else { level + down * (bin.fall - level) };
            for f in [&mut bin.rise, &mut bin.fall] {
                if *f < self.floor * 1e-3 {
                    *f = 0.0;
                }
            }
        }
        if !any || mix == 0.0 {
            // Nothing to shape: the frame goes back as it came.
            for (output, input) in self.output.iter_mut().zip(&self.input) {
                for j in 0..n {
                    let i = (start + j) % n;
                    output[i] += input[i] * self.window[j] * self.window[j] * n as f64 / self.norm;
                }
            }
            self.overall = 1.0;
            return;
        }
        // Both sides in one transform: the left real, the right imaginary.
        for j in 0..n {
            let i = (start + j) % n;
            self.spectrum[j] = Complex::new(self.input[0][i], self.input[1][i]) * self.window[j];
        }
        self.fft.process_with_scratch(&mut self.spectrum, &mut self.scratch);
        let (mut before, mut after) = (0.0, 0.0);
        for k in 0..=n / 2 {
            let g = 1.0 + mix * (db_to_gain(self.gain[k]) - 1.0);
            self.gain[k] = g;
            let (a, c) = (self.spectrum[k], self.spectrum[(n - k) % n]);
            let energy = a.norm_sqr() + c.norm_sqr();
            before += energy;
            after += g * g * energy;
        }
        self.overall = if before > 0.0 { (after / before).sqrt() } else { 1.0 };
        for k in 0..n {
            self.spectrum[k] *= self.gain[k.min(n - k)];
        }
        self.ifft.process_with_scratch(&mut self.spectrum, &mut self.scratch);
        for j in 0..n {
            let i = (start + j) % n;
            let y = self.spectrum[j] * (self.window[j] / self.norm);
            self.output[0][i] += y.re;
            self.output[1][i] += y.im;
        }
        self.shaped = n;
    }
}

impl Effect for TransientShaper {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let glide = self.glides.begin(params, ctx.len);
        let n = self.n;
        let (mut input, mut least) = (0f32, f64::MAX);
        for i in 0..ctx.len {
            let at = self.at;
            for (side, x) in [buf.l[i], buf.r[i]].into_iter().enumerate() {
                let x = x as f64;
                self.input[side][at] = x;
                let [real, imaginary] = &mut self.chains[side];
                self.complex[side][at] = Complex::new(real.run(x), imaginary.run(x));
            }
            let next = (at + 1) % n;
            self.count += 1;
            if self.count == self.hop {
                self.count = 0;
                let mix = (glide.at(t::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
                self.frame(next, glide.at(t::ATTACK, i, 0.0), glide.at(t::SUSTAIN, i, 0.0), mix);
            }
            // What comes out is what went in a frame ago: as it was, unless a shaped frame reaches it.
            let dry = [self.input[0][next], self.input[1][next]];
            let out = if self.shaped > 0 {
                self.shaped -= 1;
                [self.output[0][next], self.output[1][next]]
            } else {
                dry
            };
            self.output[0][next] = 0.0;
            self.output[1][next] = 0.0;
            self.at = next;
            let level = db_to_gain(glide.at(t::OUTPUT, i, 0.0));
            input = input.max(dry[0].abs().max(dry[1].abs()) as f32);
            least = least.min(self.overall);
            buf.l[i] = (out[0] * level) as f32;
            buf.r[i] = (out[1] * level) as f32;
        }
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: least.min(1.0) as f32, ..Default::default() });
    }
}

/// A hit (a low sine dying away) and what a Transient Shaper set to `params` makes of it, each as its
/// level over `points` steps of `seconds`, for the editor to draw; what comes out is moved back by
/// the shaper's latency, to line up with what went in.
pub fn preview(params: &[f32], seconds: f32, points: usize) -> (Vec<f32>, Vec<f32>) {
    let rate = 48000.0;
    let late = latency(rate);
    let total = (seconds * rate) as usize;
    let mut shaper = TransientShaper::new(rate as f64);
    let hit: Vec<f32> = (0..total)
        .map(|i| {
            let t = i as f32 / rate;
            (std::f32::consts::TAU * 90.0 * t).sin() * (-t / 0.09).exp() * (t / 0.002).min(1.0)
        })
        .collect();
    let (mut before, mut after) = (vec![0f32; points], vec![0f32; points]);
    let mut n = 0;
    while n < total + late {
        let len = SLICE.min(total + late - n);
        let mut block = Block::default();
        for i in 0..len {
            let x = hit.get(n + i).copied().unwrap_or(0.0);
            (block.l[i], block.r[i]) = (x, x);
        }
        let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len, tempo: 120.0, playing: true, frame: n as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
        shaper.process(&ctx, params, &mut block);
        for i in 0..len {
            if let Some(at) = (n + i).checked_sub(late).filter(|at| *at < total) {
                let p = at * points / total;
                before[p] = before[p].max(hit[at].abs());
                after[p] = after[p].max(block.l[i].abs());
            }
        }
        n += len;
    }
    (before, after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustfft::FftPlanner;

    const RATE: f32 = 48000.0;

    fn at(seconds: f64) -> usize {
        (seconds * RATE as f64) as usize
    }

    fn params(attack: f32, sustain: f32) -> Vec<f32> {
        vec![attack, sustain, 0.0, 100.0]
    }

    /// `l` and `r` through a shaper set to `params`, what comes out moved back by its latency.
    fn run(params: &[f32], l: &[f32], r: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let mut shaper = TransientShaper::new(RATE as f64);
        let late = latency(RATE);
        let (mut ol, mut or) = (Vec::new(), Vec::new());
        let total = l.len() + late;
        let mut n = 0;
        while n < total {
            let len = SLICE.min(total - n);
            let mut b = Block::default();
            for i in 0..len {
                (b.l[i], b.r[i]) = (l.get(n + i).copied().unwrap_or(0.0), r.get(n + i).copied().unwrap_or(0.0));
            }
            let ctx = Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len, tempo: 120.0, playing: true, frame: n as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            shaper.process(&ctx, params, &mut b);
            ol.extend_from_slice(&b.l[..len]);
            or.extend_from_slice(&b.r[..len]);
            n += len;
        }
        (ol.split_off(late), or.split_off(late))
    }

    fn mono(params: &[f32], x: &[f32]) -> Vec<f32> {
        run(params, x, x).0
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| (v * v) as f64).sum::<f64>() / x.len().max(1) as f64).sqrt() as f32
    }

    fn db(x: f32) -> f32 {
        20.0 * x.max(1e-12).log10()
    }

    /// How much louder `y` is than `x` from `a` to `b` seconds, in dB.
    fn gain(x: &[f32], y: &[f32], a: f64, b: f64) -> f32 {
        db(rms(&y[at(a)..at(b)])) - db(rms(&x[at(a)..at(b)]))
    }

    fn sine(seconds: f64, hz: f64, amplitude: f64) -> Vec<f32> {
        (0..at(seconds)).map(|i| ((std::f64::consts::TAU * hz * i as f64 / RATE as f64).sin() * amplitude) as f32).collect()
    }

    fn noise(len: usize, seed: u32) -> Vec<f32> {
        let mut s = seed.max(1);
        (0..len)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                s as f32 / u32::MAX as f32 * 2.0 - 1.0
            })
            .collect()
    }

    /// What of `x` is between `low` and `high` Hz, cut by its spectrum.
    fn band(x: &[f32], low: f32, high: f32) -> Vec<f32> {
        let n = x.len().next_power_of_two() * 2;
        let mut s: Vec<Complex<f64>> = (0..n).map(|i| Complex::new(x.get(i).copied().unwrap_or(0.0) as f64, 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        for (k, c) in s.iter_mut().enumerate() {
            let hz = k.min(n - k) as f32 * RATE / n as f32;
            if hz < low || hz > high {
                *c = Complex::new(0.0, 0.0);
            }
        }
        FftPlanner::new().plan_fft_inverse(n).process(&mut s);
        s[..x.len()].iter().map(|c| (c.re / n as f64) as f32).collect()
    }

    /// The editor's hit, starting at 50 ms: 90 Hz dying over 90 ms.
    fn hit() -> Vec<f32> {
        (0..at(0.5))
            .map(|i| {
                let t = i as f32 / RATE - 0.05;
                if t < 0.0 { 0.0 } else { (std::f32::consts::TAU * 90.0 * t).sin() * (-t / 0.09).exp() * (t / 0.002).min(1.0) }
            })
            .collect()
    }

    /// Hi-hats: noise above 5 kHz dying over 20 ms, every 250 ms from 100 ms.
    fn hats(len: usize, amplitude: f32) -> Vec<f32> {
        let high = band(&noise(len, 7), 5000.0, 20000.0);
        let peak = high.iter().fold(0f32, |m, v| m.max(v.abs()));
        (0..len)
            .map(|i| {
                let t = i as f32 / RATE - 0.1;
                if t < 0.0 { 0.0 } else { high[i] / peak * amplitude * (-(t % 0.25) / 0.02).exp() }
            })
            .collect()
    }

    #[test]
    fn a_steady_tone_passes_as_it_came() {
        // It shapes a frame at a time; a tone's level in a frame shorter than its cycle rises and
        // falls with its phase, which listening to the input made complex leaves out.
        for hz in [20.0, 30.0, 40.0, 60.0, 100.0, 220.0, 1000.0, 3000.0, 10000.0] {
            for (attack, sustain) in [(24.0, 24.0), (-24.0, -24.0)] {
                let tone: Vec<f32> = sine(1.5, hz, 0.5).iter().enumerate().map(|(i, v)| v * (i as f32 / at(0.02) as f32).min(1.0)).collect();
                let out = mono(&params(attack, sustain), &tone);
                let step = at(1.0 / hz).max(at(0.01));
                let mut i = at(0.6);
                while i + step < at(1.4) {
                    let apart = gain(&tone[i..i + step], &out[i..i + step], 0.0, step as f64 / RATE as f64);
                    assert!(apart.abs() < 0.05, "{hz} Hz at {attack:+}/{sustain:+}: {apart:+.3} dB at {:.2} s", i as f32 / RATE);
                    i += step;
                }
            }
        }
    }

    #[test]
    fn the_attack_and_the_sustain_take_their_gain() {
        let x = hit();
        // The hit starts at 50 ms: its first 5 ms take the Attack, its tail from 100 ms after it on
        // the Sustain, each by as much as it is set to.
        for set in [12.0, -12.0, 24.0] {
            let up = mono(&params(set, 0.0), &x);
            let onset = gain(&x, &up, 0.05, 0.055);
            assert!((onset - set).abs() < 0.2 * set.abs(), "attack {set}: the onset {onset:+.2} dB");
            assert!(gain(&x, &up, 0.15, 0.35).abs() < 0.05, "attack {set}: the tail as it was");
            let tail = mono(&params(0.0, set), &x);
            let late = gain(&x, &tail, 0.2, 0.35);
            assert!((late - set).abs() < 0.05 * set.abs(), "sustain {set}: the tail {late:+.2} dB");
            assert!(gain(&x, &tail, 0.05, 0.06).abs() < 0.05, "sustain {set}: the onset as it was");
        }
        // Nothing comes before the hit.
        assert!(rms(&mono(&params(12.0, 0.0), &x)[..at(0.05)]) < 2e-3);
    }

    #[test]
    fn a_steady_noise_is_left_nearly_alone() {
        // Each bin's level is summed over its neighbours and held over 25 ms: one bin's level from
        // frame to frame flickers by several dB, which with Attack and Sustain at +12 took white
        // noise up 5 dB.
        let x: Vec<f32> = noise(at(3.0), 11).iter().map(|v| v * 0.2).collect();
        let y = mono(&params(12.0, 12.0), &x);
        let mut i = at(1.0);
        while i + at(0.02) < at(2.9) {
            let moved = gain(&x[i..], &y[i..], 0.0, 0.02);
            assert!(moved.abs() < 0.6, "{moved:+.2} dB at {:.2} s", i as f32 / RATE);
            i += at(0.02);
        }
    }

    #[test]
    fn a_hi_hat_over_a_bass_is_shaped_and_the_bass_is_not() {
        // Before, the level was the whole sound's: hats at 0.15 under a 0.5 bass weren't heard as
        // hits at all (+0.5 dB at +100%, alone +19 dB), and louder ones (0.6) pumped the bass by
        // 2.5 dB.
        let len = at(1.6);
        for amplitude in [0.15, 0.6] {
            let bass = sine(1.6, 50.0, 0.5);
            let hats = hats(len, amplitude);
            let x: Vec<f32> = bass.iter().zip(&hats).map(|(a, b)| a + b).collect();
            let y = mono(&params(12.0, 0.0), &x);
            let alone = mono(&params(12.0, 0.0), &hats);
            let (low_in, low_out) = (band(&x, 0.0, 400.0), band(&y, 0.0, 400.0));
            let mut i = at(0.3);
            while i + at(0.02) < at(1.5) {
                let moved = gain(&low_in[i..], &low_out[i..], 0.0, 0.02);
                assert!(moved.abs() < 0.1, "hats at {amplitude}: the bass moved {moved:+.2} dB at {:.2} s", i as f32 / RATE);
                i += at(0.02);
            }
            let onsets = |v: &[f32]| (0..5).map(|k| rms(&v[at(0.35 + 0.25 * k as f64)..at(0.36 + 0.25 * k as f64)])).sum::<f32>();
            let (high_in, high_out) = (band(&x, 3000.0, 24000.0), band(&y, 3000.0, 24000.0));
            let over = db(onsets(&high_out)) - db(onsets(&high_in));
            let own = db(onsets(&band(&alone, 3000.0, 24000.0))) - db(onsets(&band(&hats, 3000.0, 24000.0)));
            assert!(over > 8.0 && (over - own).abs() < 0.5, "hats at {amplitude}: {over:+.2} dB over the bass, {own:+.2} dB alone");
        }
    }

    #[test]
    fn a_low_tone_with_hits_over_it_stays_clean() {
        // Before, its gain followed the whole sound, the 40 Hz with the rest: what that made of the
        // tone between 55 and 600 Hz was 26 dB under it.
        let tone = sine(1.6, 40.0, 0.5);
        let hats = hats(at(1.6), 0.8);
        let x: Vec<f32> = tone.iter().zip(&hats).map(|(a, b)| a + b).collect();
        for (attack, sustain) in [(12.0, 0.0), (0.0, 12.0), (-12.0, -12.0)] {
            let y = mono(&params(attack, sustain), &x);
            let made: Vec<f32> = band(&y[at(0.3)..], 55.0, 600.0).iter().zip(band(&x[at(0.3)..], 55.0, 600.0)).map(|(a, b)| a - b).collect();
            let under = db(rms(&tone)) - db(rms(&made));
            assert!(under > 45.0, "{attack:+}/{sustain:+}: made {under:.1} dB under the tone");
        }
    }

    #[test]
    fn it_is_as_late_as_it_says_and_exact_at_rest() {
        let late = latency(RATE);
        let device = crate::model::Device::create("Transient Shaper", crate::model::Uid(1)).unwrap();
        assert_eq!(device.builtin_latency(RATE) as usize, late);
        assert_eq!(late, 1023);
        let mut x = vec![0f32; at(0.2)];
        x[1000] = 1.0;
        for p in [params(0.0, 0.0), params(12.0, 12.0)] {
            let mut shaper = TransientShaper::new(RATE as f64);
            let mut out = Vec::new();
            for (k, chunk) in x.chunks(SLICE).enumerate() {
                let mut b = Block::default();
                b.l.copy_from_slice(chunk);
                b.r.copy_from_slice(chunk);
                let ctx = Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: (k * SLICE) as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                shaper.process(&ctx, &p, &mut b);
                out.extend_from_slice(&b.l);
            }
            let top = out.iter().enumerate().fold((0, 0f32), |m, (i, v)| if v.abs() > m.1 { (i, v.abs()) } else { m }).0;
            assert_eq!(top, 1000 + late, "{p:?}");
        }
        // At rest, or at no Mix, what comes out is what went in, sample for sample; and the output
        // level is its own.
        let x = hit();
        assert_eq!(mono(&params(0.0, 0.0), &x), x);
        assert_eq!(mono(&[24.0, 24.0, 0.0, 0.0], &x), x);
        let quieter = mono(&[0.0, 0.0, -6.0, 100.0], &x);
        assert!(x.iter().zip(&quieter).all(|(a, b)| (a * db_to_gain(-6.0) as f32 - b).abs() < 1e-6));
        // Half the Mix is half the hit's gain, in amplitude.
        let full = gain(&x, &mono(&params(12.0, 0.0), &x), 0.05, 0.055);
        let half = gain(&x, &mono(&[12.0, 0.0, 0.0, 50.0], &x), 0.05, 0.055);
        assert!((db_to_gain(half as f64) - (1.0 + db_to_gain(full as f64)) / 2.0).abs() < 0.1, "{half:+.2} dB at half against {full:+.2} at full");
    }

    #[test]
    fn a_hit_on_one_side_leaves_a_tone_on_the_other() {
        // Before, its level was both sides' together: a hit on the left took a steady 1 kHz on the
        // right up 7.4 dB.
        let l = hit();
        let r = sine(0.5, 1000.0, 0.3);
        let (_, out) = run(&params(12.0, 12.0), &l, &r);
        let mut i = at(0.02);
        while i + at(0.005) < at(0.45) {
            let moved = gain(&r[i..], &out[i..], 0.0, 0.005);
            assert!(moved.abs() < 2.5, "the right moved {moved:+.2} dB at {:.3} s", i as f32 / RATE);
            i += at(0.005);
        }
    }

    #[test]
    fn silence_and_extremes_stay_finite() {
        let mut x = vec![0f32; at(0.3)];
        x.extend(noise(at(0.3), 3).iter().map(|v| v * 1e4));
        x.extend(vec![1e-30f32; at(0.3)]);
        x.extend(vec![0f32; at(1.0)]);
        for p in [params(24.0, 24.0), params(-24.0, -24.0), vec![24.0, 24.0, 24.0, 100.0]] {
            let y = mono(&p, &x);
            assert!(y.iter().all(|v| v.is_finite()), "{p:?}");
            // Silence comes out as silence, and nothing it keeps has gone below the normal floats.
            assert!(y[y.len() - at(0.5)..].iter().all(|v| *v == 0.0 || v.is_normal()), "{p:?}");
            assert!(y[y.len() - at(0.1)..].iter().all(|v| v.abs() < 1e-20), "{p:?}");
        }
    }

    #[test]
    fn the_editor_draws_the_hit_lined_up() {
        let (before, after) = preview(&params(0.0, 0.0), 0.4, 400);
        assert_eq!(before, after);
        let (before, after) = preview(&params(12.0, -12.0), 0.4, 400);
        assert!(after[2] > before[2] * 2.0 && after[300] < before[300] * 0.5, "{} against {}, {} against {}", after[2], before[2], after[300], before[300]);
    }
}
