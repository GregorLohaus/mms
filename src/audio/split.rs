//! The Band Split: Linkwitz-Riley crossovers split its input into up to five bands, each an output
//! for a parallel chain. Each band also goes through an allpass at every crossover above it, which
//! turns its phase as those crossovers turn the bands above, so the bands add up to the input with
//! its level at every frequency as it was.

use super::dsp::{Biquad, Block, Context, Effect, Glides, param};
use crate::model::split::{self, MOST};

pub struct BandSplit {
    sample_rate: f64,
    /// The crossovers the filters are set for; NaN before they are.
    freqs: [f64; MOST - 1],
    /// At each crossover, the two halves: two Butterworth sections in a row each.
    low: [[Biquad; 2]; MOST - 1],
    high: [[Biquad; 2]; MOST - 1],
    /// Band `k`'s allpass at crossover `m`, for each crossover above it.
    allpass: [[Biquad; MOST - 1]; MOST],
    scratch: [Block; MOST],
    glides: Glides,
}

impl BandSplit {
    pub fn new(sample_rate: f64) -> Self {
        Self {
            sample_rate,
            freqs: [f64::NAN; MOST - 1],
            low: [[Biquad::default(); 2]; MOST - 1],
            high: [[Biquad::default(); 2]; MOST - 1],
            allpass: [[Biquad::default(); MOST - 1]; MOST],
            scratch: std::array::from_fn(|_| Block::default()),
            glides: Glides::new(),
        }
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

    fn update(&mut self, freqs: [f64; MOST - 1]) {
        if freqs == self.freqs {
            return;
        }
        let sr = self.sample_rate;
        for (m, f) in freqs.iter().enumerate() {
            // A crossover moved resets nothing: the filters keep their state and only bend.
            if *f == self.freqs[m] || !f.is_finite() {
                continue;
            }
            self.low[m].iter_mut().for_each(|b| b.lowpass(*f, sr));
            self.high[m].iter_mut().for_each(|b| b.highpass(*f, sr));
            for band in &mut self.allpass {
                band[m].allpass(*f, sr);
            }
        }
        self.freqs = freqs;
    }

    /// Each band of `input` into `outs`, as many as there are bands (the rest silent).
    fn bands(&mut self, ctx: &Context, params: &[f32], input: &Block, outs: &mut [Block]) {
        let bands = ((param(params, split::BANDS, 1.0).round() as usize) + 2).clamp(2, MOST).min(outs.len().max(1));
        let glide = self.glides.begin(params, ctx.len);
        for out in outs.iter_mut() {
            out.clear();
        }
        let crossovers = bands - 1;
        for i in 0..ctx.len {
            // The crossovers move as they glide, a stretch of 16 samples at a time.
            if i % 16 == 0 {
                let end = (i + 16).min(ctx.len) - 1;
                self.update(Self::crossovers(|index, fallback| glide.at(index, end, fallback), bands));
            }
            for (ch, x) in [input.l[i] as f64, input.r[i] as f64].into_iter().enumerate() {
                let mut rest = x;
                for k in 0..bands {
                    let mut band = if k < crossovers {
                        let low = self.low[k].iter_mut().fold(rest, |v, b| b.run(v, ch));
                        rest = self.high[k].iter_mut().fold(rest, |v, b| b.run(v, ch));
                        low
                    } else {
                        rest
                    };
                    for m in k + 1..crossovers {
                        band = self.allpass[k][m].run(band, ch);
                    }
                    let Some(out) = outs.get_mut(k) else { continue };
                    if ch == 0 {
                        out.l[i] = band as f32;
                    } else {
                        out.r[i] = band as f32;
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
                let t = (b * SLICE + i) as f32 / RATE;
                input.l[i] = (std::f32::consts::TAU * hz * t).sin();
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

    #[test]
    fn the_bands_add_up_to_the_input_at_every_frequency() {
        for bands in 2..=MOST {
            let params = values(&[(split::BANDS, (bands - 2) as f32)]);
            for hz in [40.0, 150.0, 200.0, 700.0, 2500.0, 5000.0, 9000.0, 15000.0] {
                let (_, sum) = levels(&params, hz);
                assert!((sum - 1.0).abs() < 0.02, "{bands} bands at {hz} Hz add up to {sum}");
            }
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
