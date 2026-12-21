//! The Band Split: Linkwitz-Riley crossovers split its input into up to five bands, each an output
//! for a parallel chain. Each band also goes through an allpass at every crossover above it, which
//! turns its phase as those crossovers turn the bands above, so the bands add up to the input with
//! its level at every frequency as it was. The Multiband splits its input the same way.

use super::dsp::{Biquad, Block, Context, Effect, Glides, param};
use crate::model::split::{self, MOST};

/// The most biquads one side of a crossover runs: two fourth-order Butterworth filters in a row.
const SECTIONS: usize = 4;

/// Linkwitz-Riley crossovers in a row, each parting what is above the one below it. A Linkwitz-Riley
/// crossover is a Butterworth filter twice over on each side, so its low and high halves are in phase
/// at every frequency (the 2nd order's after the high half is turned over) and add up to an allpass
/// of the Butterworth filter's order; each band below a crossover goes through that allpass too.
pub(super) struct Splitter {
    sample_rate: f64,
    /// The crossovers the filters are set for (NaN before they are), and the slope.
    freqs: [f64; MOST - 1],
    slope: usize,
    /// At each crossover, the two halves.
    low: [[Biquad; SECTIONS]; MOST - 1],
    high: [[Biquad; SECTIONS]; MOST - 1],
    /// Band `k`'s allpass at crossover `m`, for each crossover above it.
    allpass: [[[Biquad; 2]; MOST - 1]; MOST],
}

/// A fourth-order Butterworth filter's two sections, each 1/Q.
const BUTTERWORTH_4: [f64; 2] = [0.765_366_864_730_179_9, 1.847_759_065_022_573_5];

impl Splitter {
    pub(super) fn new(sample_rate: f64) -> Self {
        Self {
            sample_rate,
            freqs: [f64::NAN; MOST - 1],
            slope: split::SLOPES.len(),
            low: [[Biquad::default(); SECTIONS]; MOST - 1],
            high: [[Biquad::default(); SECTIONS]; MOST - 1],
            allpass: [[[Biquad::default(); 2]; MOST - 1]; MOST],
        }
    }

    /// How many biquads each half of a crossover runs at `slope`, and each allpass.
    fn sections(slope: usize) -> (usize, usize) {
        if slope == 2 { (4, 2) } else { (2, 1) }
    }

    /// Sets the crossovers (those past the last band infinite) and the slope. A crossover moved
    /// resets nothing: the filters keep their state and only bend. A new slope starts them over.
    pub(super) fn set(&mut self, freqs: [f64; MOST - 1], slope: usize) {
        if slope != self.slope {
            *self = Self { slope, ..Self::new(self.sample_rate) };
        }
        if freqs == self.freqs {
            return;
        }
        let sr = self.sample_rate;
        for (m, f) in freqs.iter().enumerate() {
            if *f == self.freqs[m] || !f.is_finite() {
                continue;
            }
            let (low, high) = (&mut self.low[m], &mut self.high[m]);
            match slope {
                // 12 dB an octave: a first-order filter twice; its high half is turned over to meet the low.
                0 => {
                    for b in low.iter_mut().take(2) {
                        b.analog_first([0.0, 1.0], [1.0, 1.0], *f, sr);
                    }
                    for b in high.iter_mut().take(2) {
                        b.analog_first([1.0, 0.0], [1.0, 1.0], *f, sr);
                    }
                }
                // 24 dB: a second-order Butterworth twice.
                1 => {
                    let d = std::f64::consts::SQRT_2;
                    for b in low.iter_mut().take(2) {
                        b.analog([0.0, 0.0, 1.0], [1.0, d, 1.0], *f, sr);
                    }
                    for b in high.iter_mut().take(2) {
                        b.analog([1.0, 0.0, 0.0], [1.0, d, 1.0], *f, sr);
                    }
                }
                // 48 dB: a fourth-order Butterworth twice.
                _ => {
                    for (i, d) in BUTTERWORTH_4.iter().chain(&BUTTERWORTH_4).enumerate() {
                        low[i].analog([0.0, 0.0, 1.0], [1.0, *d, 1.0], *f, sr);
                        high[i].analog([1.0, 0.0, 0.0], [1.0, *d, 1.0], *f, sr);
                    }
                }
            }
            for band in &mut self.allpass {
                let sections = &mut band[m];
                match slope {
                    0 => sections[0].analog_first([-1.0, 1.0], [1.0, 1.0], *f, sr),
                    1 => sections[0].analog([1.0, -std::f64::consts::SQRT_2, 1.0], [1.0, std::f64::consts::SQRT_2, 1.0], *f, sr),
                    _ => {
                        for (b, d) in sections.iter_mut().zip(BUTTERWORTH_4) {
                            b.analog([1.0, -d, 1.0], [1.0, d, 1.0], *f, sr);
                        }
                    }
                }
            }
        }
        self.freqs = freqs;
    }

    /// Side `ch`'s `x` as `bands` bands, low to high, into `out`.
    pub(super) fn split(&mut self, x: f64, ch: usize, bands: usize, out: &mut [f64; MOST]) {
        let (sections, allpasses) = Self::sections(self.slope);
        let turn = if self.slope == 0 { -1.0 } else { 1.0 };
        let crossovers = bands - 1;
        let mut rest = x;
        for (k, slot) in out.iter_mut().enumerate().take(bands) {
            let mut band = if k < crossovers {
                let low = self.low[k][..sections].iter_mut().fold(rest, |v, b| b.run(v, ch));
                rest = turn * self.high[k][..sections].iter_mut().fold(rest, |v, b| b.run(v, ch));
                low
            } else {
                rest
            };
            for m in k + 1..crossovers {
                band = self.allpass[k][m][..allpasses].iter_mut().fold(band, |v, b| b.run(v, ch));
            }
            *slot = band;
        }
    }
}

pub struct BandSplit {
    splitter: Splitter,
    scratch: [Block; MOST],
    glides: Glides,
}

impl BandSplit {
    pub fn new(sample_rate: f64) -> Self {
        Self { splitter: Splitter::new(sample_rate), scratch: std::array::from_fn(|_| Block::default()), glides: Glides::new() }
    }

    /// The crossovers for `bands`, each at least a fifth above the one below, `at` giving each
    /// crossover's parameter (from its default).
    fn crossovers(at: impl Fn(usize, f64) -> f64, bands: usize) -> [f64; MOST - 1] {
        let mut freqs = [f64::INFINITY; MOST - 1];
        let mut below = 0.0f64;
        for (k, f) in freqs.iter_mut().enumerate().take(bands - 1) {
            *f = at(split::crossover(k), split::DEFAULTS[k] as f64).max(below * 1.5);
            below = *f;
        }
        freqs
    }

    /// Each band of `input` into `outs`, as many as there are bands (the rest silent).
    fn bands(&mut self, ctx: &Context, params: &[f32], input: &Block, outs: &mut [Block]) {
        let bands = ((param(params, split::BANDS, 1.0).round() as usize) + 2).clamp(2, MOST).min(outs.len().max(1));
        let slope = (param(params, split::SLOPE, 1.0).round().max(0.0) as usize).min(split::SLOPES.len() - 1);
        let glide = self.glides.begin(params, ctx.len);
        for out in outs.iter_mut() {
            out.clear();
        }
        let mut each = [0f64; MOST];
        for i in 0..ctx.len {
            // The crossovers move as they glide, a stretch of 16 samples at a time.
            if i % 16 == 0 {
                let end = (i + 16).min(ctx.len) - 1;
                self.splitter.set(Self::crossovers(|index, fallback| glide.at(index, end, fallback), bands), slope);
            }
            for (ch, x) in [input.l[i] as f64, input.r[i] as f64].into_iter().enumerate() {
                self.splitter.split(x, ch, bands, &mut each);
                for (out, band) in outs.iter_mut().zip(&each[..bands]) {
                    if ch == 0 {
                        out.l[i] = *band as f32;
                    } else {
                        out.r[i] = *band as f32;
                    }
                }
            }
        }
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
    use super::*;
    use crate::model::{Device, Uid};

    const RATE: f32 = 48000.0;
    const SLICE: usize = super::super::dsp::SLICE;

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
            let ctx = Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: b as u64 * SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            fx.split(&ctx, params, &input, &mut outs);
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
            let ctx = Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: b as u64 * SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            fx.split(&ctx, params, &input, &mut outs);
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
        // 1 / (1 + 4^(2n)), 24.6, 48.2 and 96.3 dB.
        for (slope, order) in [(0, 1), (1, 2), (2, 4)] {
            let params = values(&[(split::BANDS, 0.0), (split::SLOPE, slope as f32), (split::crossover(0), 500.0)]);
            let (cross, _) = levels(&params, 500.0);
            assert!(cross[0] > 0.49 && cross[0] < 0.51 && cross[1] > 0.49 && cross[1] < 0.51, "{}: {cross:?} at the crossover", split::SLOPES[slope]);
            let (above, _) = levels(&params, 2000.0);
            let want = -20.0 * (1.0 + 4f32.powi(2 * order)).log10();
            assert!((20.0 * above[0].log10() - want).abs() < 1.0, "{}: the low band at 2 kHz is {:.1} dB, against {want:.1}", split::SLOPES[slope], 20.0 * above[0].log10());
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
}
