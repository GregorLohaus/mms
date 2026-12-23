//! The Band Split: Linkwitz-Riley crossovers split its input into up to five bands, each an output
//! for a parallel chain. Each band also goes through an allpass at every crossover above it, which
//! turns its phase as those crossovers turn the bands above, so the bands add up to the input with
//! its level at every frequency as it was. The Multiband splits its input the same way.

use super::dsp::{Block, Context, Effect, param};
use crate::model::split::{self, MOST};
use std::f64::consts::{PI, SQRT_2};

/// The most second-order sections a crossover's low half runs: two fourth-order Butterworth filters
/// in a row.
const SECTIONS: usize = 4;

/// How long each of the two stages smoothing a crossover's moves takes, in seconds, so it gets where
/// it is moved some 10 ms late: a dragged knob moves in steps, sixty a second, which would tick.
const FOLLOW: f64 = 0.005;

/// How long the bands take to become others, in seconds, when their number or the slope is changed.
const CHANGE: f64 = 0.03;

/// Each slope's Butterworth filter as second-order sections, each 1/Q; the 12 dB slope's is one
/// first-order section instead.
const BUTTERWORTH: [&[f64]; split::SLOPES.len()] = [&[], &[SQRT_2], &[0.765_366_864_730_179_9, 1.847_759_065_022_573_5]];

/// Where a crossover is, as all its filters work with it. They are state-variable filters on the
/// trapezoidal rule (Zavalishin's), which hold what passes through them whatever they are set to, so
/// moving one leaves nothing in it that was meant for another frequency. All of a crossover's move
/// alike, sample by sample, which to them is time running faster or slower: its halves add up to its
/// allpass while it moves as they do when it stands.
#[derive(Clone, Copy)]
struct Crossover {
    /// Its frequency, warped as the trapezoidal rule asks (NaN before it has one), the stage before
    /// it in smoothing its moves, and where it is going.
    g: f64,
    lag: f64,
    to: f64,
    /// What each section's input is weighed by, from `g`.
    a: [f64; 2],
}

impl Crossover {
    const UNSET: Self = Self { g: f64::NAN, lag: f64::NAN, to: f64::NAN, a: [0.0; 2] };

    /// Moves it a sample on, each stage `follow` of the way to the one before it.
    fn step(&mut self, follow: f64, sections: &[f64]) {
        if self.g == self.to {
            return;
        }
        self.lag += (self.to - self.lag) * follow;
        self.g += (self.lag - self.g) * follow;
        if self.g.is_nan() || (self.to - self.g).abs().max((self.to - self.lag).abs()) < self.to * 1e-9 {
            (self.lag, self.g) = (self.to, self.to);
        }
        self.a[0] = 1.0 / (1.0 + self.g);
        for (a, d) in self.a.iter_mut().zip(sections) {
            *a = 1.0 / (1.0 + self.g * (self.g + d));
        }
    }
}

/// One section of a crossover's filters: what it holds, for each side.
#[derive(Default, Clone, Copy)]
struct Section {
    held: [[f64; 2]; 2],
}

impl Section {
    /// `x` through a first-order section at `at`: its low half.
    #[inline]
    fn first(&mut self, x: f64, ch: usize, at: &Crossover) -> f64 {
        let held = &mut self.held[ch][0];
        let low = at.a[0] * (at.g * x + *held);
        *held = 2.0 * low - *held;
        low
    }

    /// `x` through second-order section `n` at `at`, damped by `d`: its low half, and all of it, turned.
    #[inline]
    fn second(&mut self, x: f64, ch: usize, at: &Crossover, n: usize, d: f64) -> (f64, f64) {
        let [band_held, low_held] = &mut self.held[ch];
        let band = at.a[n] * (*band_held + at.g * (x - *low_held));
        let low = *low_held + at.g * band;
        *band_held = 2.0 * band - *band_held;
        *low_held = 2.0 * low - *low_held;
        (low, x - 2.0 * d * band)
    }
}

/// Linkwitz-Riley crossovers in a row, each parting what is above the one below it. A Linkwitz-Riley
/// crossover is a Butterworth filter twice over on each side, so its low and high halves are in phase
/// at every frequency (the 2nd order's after the high half is turned over) and add up to an allpass
/// of the Butterworth filter's order. The high half is what the low one leaves of that allpass, and
/// each band below the crossover goes through that allpass too.
pub(super) struct Splitter {
    sample_rate: f64,
    /// How much of the way a crossover's stages move each sample.
    follow: f64,
    /// The crossovers asked for (NaN before they are), and the slope.
    freqs: [f64; MOST - 1],
    slope: usize,
    at: [Crossover; MOST - 1],
    /// At each crossover, the low half; its first section is the allpass's first too.
    low: [[Section; SECTIONS]; MOST - 1],
    /// The rest of each crossover's allpass, at the slopes where it has more.
    turned: [Section; MOST - 1],
    /// Band `k`'s allpass at crossover `m`, for each crossover above it.
    allpass: [[[Section; 2]; MOST - 1]; MOST],
}

impl Splitter {
    pub(super) fn new(sample_rate: f64) -> Self {
        Self {
            sample_rate,
            follow: 1.0 - (-1.0 / (FOLLOW * sample_rate)).exp(),
            freqs: [f64::NAN; MOST - 1],
            slope: split::SLOPES.len(),
            at: [Crossover::UNSET; MOST - 1],
            low: Default::default(),
            turned: Default::default(),
            allpass: Default::default(),
        }
    }

    /// Asks for the crossovers (those past the last band infinite) and the slope. A crossover starts
    /// where it is first asked for and from then on glides. A new slope starts them over.
    pub(super) fn set(&mut self, freqs: [f64; MOST - 1], slope: usize) {
        if slope != self.slope {
            *self = Self { slope, ..Self::new(self.sample_rate) };
        }
        for ((at, was), f) in self.at.iter_mut().zip(&mut self.freqs).zip(freqs) {
            if f != *was && f.is_finite() {
                at.to = (PI * f.clamp(10.0, self.sample_rate * 0.45) / self.sample_rate).tan();
            }
            *was = f;
        }
    }

    /// Side `ch`'s `x` as `bands` bands, low to high, into `out`. The left side, 0, comes first of a
    /// sample's two: the crossovers move with it.
    pub(super) fn split(&mut self, x: f64, ch: usize, bands: usize, out: &mut [f64; MOST]) {
        let sections = BUTTERWORTH[self.slope];
        let crossovers = bands - 1;
        if ch == 0 {
            for at in &mut self.at[..crossovers] {
                at.step(self.follow, sections);
            }
        }
        let mut rest = x;
        for (k, slot) in out.iter_mut().enumerate().take(bands) {
            let mut band = rest;
            if k < crossovers {
                let (at, low) = (&self.at[k], &mut self.low[k]);
                let all;
                if sections.is_empty() {
                    let half = low[0].first(rest, ch, at);
                    all = 2.0 * half - rest;
                    band = low[1].first(half, ch, at);
                } else {
                    let (mut half, mut turned) = low[0].second(rest, ch, at, 0, sections[0]);
                    if let Some(d) = sections.get(1) {
                        turned = self.turned[k].second(turned, ch, at, 1, *d).1;
                    }
                    for (i, section) in low[..2 * sections.len()].iter_mut().enumerate().skip(1) {
                        let n = i % sections.len();
                        half = section.second(half, ch, at, n, sections[n]).0;
                    }
                    (all, band) = (turned, half);
                }
                rest = all - band;
            }
            for m in k + 1..crossovers {
                let (at, allpass) = (&self.at[m], &mut self.allpass[k][m]);
                if sections.is_empty() {
                    band = 2.0 * allpass[0].first(band, ch, at) - band;
                }
                for (n, d) in sections.iter().enumerate() {
                    band = allpass[n].second(band, ch, at, n, *d).1;
                }
            }
            *slot = band;
        }
    }
}

pub struct BandSplit {
    splitter: Splitter,
    /// How many bands it is split into and at which slope, once it has been.
    shape: Option<(usize, usize)>,
    before: Option<Before>,
    scratch: [Block; MOST],
}

/// The bands as they were before their number or the slope was changed, while they fade into what
/// they are now.
struct Before {
    splitter: Splitter,
    bands: usize,
    /// How many samples of the fade have gone by.
    gone: usize,
}

impl BandSplit {
    pub fn new(sample_rate: f64) -> Self {
        Self { splitter: Splitter::new(sample_rate), shape: None, before: None, scratch: std::array::from_fn(|_| Block::default()) }
    }

    /// The crossovers for `bands`, each at least a fifth above the one below.
    fn crossovers(params: &[f32], bands: usize) -> [f64; MOST - 1] {
        let mut freqs = [f64::INFINITY; MOST - 1];
        let mut below = 0.0f64;
        for (k, f) in freqs.iter_mut().enumerate().take(bands - 1) {
            *f = param(params, split::crossover(k), split::DEFAULTS[k] as f64).max(below * 1.5);
            below = *f;
        }
        freqs
    }

    /// Each band of `input` into `outs`, as many as there are bands (the rest silent).
    fn bands(&mut self, ctx: &Context, params: &[f32], input: &Block, outs: &mut [Block]) {
        let bands = ((param(params, split::BANDS, 1.0).round() as usize) + 2).clamp(2, MOST).min(outs.len().max(1));
        let slope = (param(params, split::SLOPE, 1.0).round().max(0.0) as usize).min(split::SLOPES.len() - 1);
        // Another number of bands or slope takes other filters, which start from rest: they fade in
        // over the ones before. A change made during the fade waits for its end.
        if self.before.is_none()
            && self.shape != Some((bands, slope))
            && let Some((bands, _)) = self.shape.replace((bands, slope))
        {
            let fresh = Splitter::new(self.splitter.sample_rate);
            self.before = Some(Before { splitter: std::mem::replace(&mut self.splitter, fresh), bands, gone: 0 });
        }
        let (bands, slope) = self.shape.unwrap_or((bands, slope));
        self.splitter.set(Self::crossovers(params, bands), slope);
        for out in outs.iter_mut() {
            out.clear();
        }
        let fade = CHANGE * ctx.sample_rate as f64;
        for i in 0..ctx.len {
            // How much is still as it was before.
            let left = self.before.as_ref().map_or(0.0, |b| 0.5 + 0.5 * (PI * (b.gone as f64 / fade).min(1.0)).cos());
            for (ch, x) in [input.l[i] as f64, input.r[i] as f64].into_iter().enumerate() {
                let mut each = [0f64; MOST];
                self.splitter.split(x, ch, bands, &mut each);
                if let Some(before) = &mut self.before {
                    let mut was = [0f64; MOST];
                    before.splitter.split(x, ch, before.bands, &mut was);
                    for (band, was) in each.iter_mut().zip(was) {
                        *band += (was - *band) * left;
                    }
                }
                for (out, band) in outs.iter_mut().zip(each) {
                    if ch == 0 {
                        out.l[i] = band as f32;
                    } else {
                        out.r[i] = band as f32;
                    }
                }
            }
            if let Some(before) = &mut self.before {
                before.gone += 1;
            }
        }
        self.before.take_if(|b| b.gone as f64 >= fade);
    }
}

impl Effect for BandSplit {
    /// With no chains on its bands, they are added up again.
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let mut scratch = std::mem::replace(&mut self.scratch, std::array::from_fn(|_| Block::default()));
        self.bands(ctx, params, buf, &mut scratch);
        buf.clear();
        for band in &scratch {
            for i in 0..ctx.len {
                buf.l[i] += band.l[i];
                buf.r[i] += band.r[i];
            }
        }
        self.scratch = scratch;
    }

    fn split(&mut self, ctx: &Context, params: &[f32], input: &Block, outs: &mut [Block]) {
        self.bands(ctx, params, input, outs);
    }
}

#[cfg(test)]
mod tests {
    use super::super::dsp::Biquad;
    use super::*;
    use crate::model::{Device, Uid};

    const RATE: f32 = 48000.0;
    const SLICE: usize = super::super::dsp::SLICE;

    fn ctx(b: usize) -> Context {
        Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: b as u64 * SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 }
    }

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = Device::create("Band Split", Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// The level of a sine at `hz` in each band, once it has settled, and of the bands added up.
    fn levels(params: &[f32], hz: f32) -> (Vec<f32>, f32) {
        let mut fx = BandSplit::new(RATE as f64);
        let mut outs: Vec<Block> = (0..MOST).map(|_| Block::default()).collect();
        let (mut peaks, mut sum) = (vec![0f32; MOST], 0f32);
        let blocks = (0.4 * RATE) as usize / SLICE;
        for b in 0..blocks {
            let mut input = Block::default();
            for i in 0..SLICE {
                // Worked out in f64: in f32 the phase is off enough by 0.4 s to leave noise at −85 dB.
                let t = (b * SLICE + i) as f64 / RATE as f64;
                input.l[i] = (std::f64::consts::TAU * hz as f64 * t).sin() as f32;
                input.r[i] = input.l[i];
            }
            fx.split(&ctx(b), params, &input, &mut outs);
            if b > blocks / 2 {
                for (p, out) in peaks.iter_mut().zip(&outs) {
                    *p = p.max(out.l[..SLICE].iter().fold(0.0, |m, v| m.max(v.abs())));
                }
                for i in 0..SLICE {
                    sum = sum.max(outs.iter().map(|o| o.l[i]).sum::<f32>().abs());
                }
            }
        }
        (peaks, sum)
    }

    /// The bands added up, by least squares on a sine and cosine at `hz`, once they have settled: its
    /// level in dB and its turn in radians.
    fn sum(params: &[f32], hz: f64) -> (f64, f64) {
        let mut fx = BandSplit::new(RATE as f64);
        let mut outs: Vec<Block> = (0..MOST).map(|_| Block::default()).collect();
        let (mut s, mut c, mut ss, mut cc, mut sc) = (0.0, 0.0, 0.0, 0.0, 0.0);
        let blocks = (0.5 * RATE) as usize / SLICE;
        for b in 0..blocks {
            let mut input = Block::default();
            let wave = |i: usize| (std::f64::consts::TAU * hz * (b * SLICE + i) as f64 / RATE as f64).sin_cos();
            for i in 0..SLICE {
                input.l[i] = wave(i).0 as f32;
                input.r[i] = input.l[i];
            }
            fx.split(&ctx(b), params, &input, &mut outs);
            if b >= blocks / 2 {
                for i in 0..SLICE {
                    let (sn, cs) = wave(i);
                    let v = outs.iter().map(|o| o.l[i] as f64).sum::<f64>();
                    (s, c, ss, cc, sc) = (s + v * sn, c + v * cs, ss + sn * sn, cc + cs * cs, sc + sn * cs);
                }
            }
        }
        let det = ss * cc - sc * sc;
        let (a, b) = ((s * cc - c * sc) / det, (c * ss - s * sc) / det);
        (20.0 * (a * a + b * b).sqrt().log10(), b.atan2(a))
    }

    #[test]
    fn the_bands_add_up_to_the_input_at_every_frequency() {
        // Within 0.01 dB from 20 Hz to 20 kHz, however many bands and however steep (measured: under
        // 1e-5 dB). Turned in phase as the crossovers' allpasses turn it, more the steeper they are.
        for slope in 0..split::SLOPES.len() {
            for bands in 2..=MOST {
                let params = values(&[(split::BANDS, (bands - 2) as f32), (split::SLOPE, slope as f32)]);
                for k in 0..=40 {
                    let hz = 20.0 * 1000f64.powf(k as f64 / 40.0);
                    let (db, _) = sum(&params, hz);
                    assert!(db.abs() < 0.01, "{} with {bands} bands at {hz:.0} Hz adds up to {db:.4} dB", split::SLOPES[slope]);
                }
            }
        }
    }

    #[test]
    fn each_slope_parts_the_bands_as_steeply_as_it_says() {
        // Two bands parted at 500 Hz: at the crossover each is half (−6 dB, a Linkwitz-Riley's), and
        // two octaves above, the low band is down as a Butterworth filter of half the order, twice:
        // 1 / (1 + 4^(2n)), 24.6, 48.2 and 96.3 dB, and so is the high band two octaves below.
        for (slope, order) in [(0, 1), (1, 2), (2, 4)] {
            let params = values(&[(split::BANDS, 0.0), (split::SLOPE, slope as f32), (split::crossover(0), 500.0)]);
            let (cross, _) = levels(&params, 500.0);
            assert!(cross[0] > 0.49 && cross[0] < 0.51 && cross[1] > 0.49 && cross[1] < 0.51, "{}: {cross:?} at the crossover", split::SLOPES[slope]);
            let (above, _) = levels(&params, 2000.0);
            let want = -20.0 * (1.0 + 4f32.powi(2 * order)).log10();
            assert!((20.0 * above[0].log10() - want).abs() < 1.0, "{}: the low band at 2 kHz is {:.1} dB, against {want:.1}", split::SLOPES[slope], 20.0 * above[0].log10());
            let (below, _) = levels(&params, 125.0);
            assert!((20.0 * below[1].log10() - want).abs() < 1.0, "{}: the high band at 125 Hz is {:.1} dB, against {want:.1}", split::SLOPES[slope], 20.0 * below[1].log10());
        }
    }

    #[test]
    fn each_band_holds_its_own_frequencies() {
        let params = values(&[]);
        let (low, _) = levels(&params, 60.0);
        assert!(low[0] > 0.95 && low[1] < 0.1 && low[2] < 0.01, "60 Hz is low: {low:?}");
        let (mid, _) = levels(&params, 700.0);
        assert!(mid[1] > 0.85 && mid[0] < 0.15 && mid[2] < 0.15, "700 Hz is mid: {mid:?}");
        let (high, _) = levels(&params, 10000.0);
        assert!(high[2] > 0.95 && high[1] < 0.05, "10 kHz is high: {high:?}");
        assert!(high[3] == 0.0 && high[4] == 0.0, "three bands leave the other outputs silent");
        let (cross, _) = levels(&params, 200.0);
        assert!((cross[0] - 0.5).abs() < 0.05 && (cross[1] - 0.5).abs() < 0.05, "a crossover splits evenly, -6 dB each: {cross:?}");
    }

    /// Each band and, last, their sum (left side) of a full-scale 100 Hz sine over 1.2 seconds, the
    /// parameters as `at` has them at each time, from 0.2 s on, once it has settled.
    fn moved(at: impl Fn(f64) -> Vec<f32>) -> Vec<Vec<f64>> {
        let mut fx = BandSplit::new(RATE as f64);
        let mut outs: Vec<Block> = (0..MOST).map(|_| Block::default()).collect();
        let mut all = vec![Vec::new(); MOST + 1];
        for b in 0..(1.2 * RATE) as usize / SLICE {
            let time = |i: usize| (b * SLICE + i) as f64 / RATE as f64;
            let mut input = Block::default();
            for i in 0..SLICE {
                input.l[i] = (std::f64::consts::TAU * 100.0 * time(i)).sin() as f32;
                input.r[i] = input.l[i];
            }
            fx.split(&ctx(b), &at(time(0)), &input, &mut outs);
            for i in 0..SLICE {
                for (band, out) in all.iter_mut().zip(&outs) {
                    band.push(out.l[i] as f64);
                }
                all[MOST].push(outs.iter().map(|o| o.l[i] as f64).sum());
            }
        }
        all
    }

    /// The highest peak over 2 kHz of any of `signals` past its first 0.2 s, in dB.
    fn ticks(signals: &[Vec<f64>]) -> f64 {
        let peaks = signals.iter().map(|signal| {
            let mut highpass: [Biquad; 4] = std::array::from_fn(|i| {
                let mut b = Biquad::default();
                b.analog([1.0, 0.0, 0.0], [1.0, BUTTERWORTH[2][i % 2], 1.0], 2000.0, RATE as f64);
                b
            });
            let over = signal.iter().map(|x| highpass.iter_mut().fold(*x, |v, b| b.run(v, 0)).abs());
            over.skip((0.2 * RATE) as usize).fold(0.0, f64::max)
        });
        20.0 * peaks.fold(1e-12, f64::max).log10()
    }

    #[test]
    fn a_crossover_moves_without_ticking() {
        // What is over 2 kHz in any band or their sum under a full-scale 100 Hz sine, the lowest of
        // three bands' crossovers moved (the next half again above it). With filters that kept state
        // meant for where they were, at 12, 24 and 48 dB an octave: dragged up from 60 to 2000 Hz in
        // sixty steps a second −58, −42 and −42 dB, by an LFO from 50 to 3200 Hz ten times a second
        // −50, −33 and −31 dB, thrown between 100 and 1000 Hz −28, −18 and −13 dB.
        let steps = |t: f64| 60.0 * 33f64.powf((t * 60.0).floor() / 60.0 / 1.2);
        let wave = |t: f64| 400.0 * 2f64.powf(3.0 * (std::f64::consts::TAU * 10.0 * t).sin());
        let thrown = |t: f64| if ((t * 8.0) as usize).is_multiple_of(2) { 100.0 } else { 1000.0 };
        for slope in 0..split::SLOPES.len() {
            for (how, at, most) in [("dragged", &steps as &dyn Fn(f64) -> f64, -120.0), ("by an LFO", &wave, -100.0), ("thrown", &thrown, -80.0)] {
                let all = moved(|t| values(&[(split::SLOPE, slope as f32), (split::crossover(0), at(t) as f32), (split::crossover(1), 1.5 * at(t) as f32)]));
                let db = ticks(&all);
                assert!(db < most, "{} {how}: {db:.1} dB", split::SLOPES[slope]);
            }
        }
    }

    #[test]
    fn crossovers_thrown_about_never_blow_up() {
        // Every crossover somewhere else in its range every block, under noise peaking at 1. An
        // allpass's output can peak over its input, a little: 2.8 at most. It was 600 to 3200.
        let mut seed = 1u32;
        let mut random = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        for slope in 0..split::SLOPES.len() {
            let mut fx = BandSplit::new(RATE as f64);
            let mut top = 0f32;
            for b in 0..10_000 {
                let mut params = values(&[(split::BANDS, 3.0), (split::SLOPE, slope as f32)]);
                for k in 0..MOST - 1 {
                    params[split::crossover(k)] = 30.0 * 600f32.powf(random());
                }
                let mut buf = Block::default();
                for i in 0..SLICE {
                    (buf.l[i], buf.r[i]) = (random() * 2.0 - 1.0, random() * 2.0 - 1.0);
                }
                fx.process(&ctx(b), &params, &mut buf);
                top = buf.l.iter().chain(&buf.r).fold(top, |m, v| m.max(v.abs()));
            }
            assert!(top < 4.0, "{}: peaks at {top}", split::SLOPES[slope]);
        }
    }

    #[test]
    fn another_number_of_bands_or_slope_fades_in() {
        // There and back every 0.4 s: over 2 kHz in any band or their sum under a full-scale 100 Hz
        // sine, −4 to −7 dB when the filters started over or took up again what they held from before
        // (−51 from five bands to two); now −106.
        for (param, from, to) in [(split::BANDS, 0.0, 1.0), (split::BANDS, 1.0, 3.0), (split::BANDS, 3.0, 0.0), (split::SLOPE, 0.0, 1.0), (split::SLOPE, 1.0, 2.0), (split::SLOPE, 2.0, 0.0)] {
            let all = moved(|t| values(&[(param, if ((t * 2.5) as usize).is_multiple_of(2) { from } else { to })]));
            let db = ticks(&all);
            assert!(db < -95.0, "parameter {param} from {from} to {to}: {db:.1} dB");
        }
    }
}
