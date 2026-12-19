//! The Distortion: a low cut, then the signal driven into one of several shapes at up to four times
//! the sample rate (as the Oversampling setting lets it), so the harmonics a shape makes above what
//! the output holds are filtered away rather than folding back; then a tone control, mixed with the
//! dry signal held back to meet it.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use super::dsp::{Block, Context, Effect, Glides, SLICE, db_to_gain, param};
use super::oversample::{self, Decimator, Interpolator};
use crate::model::distortion as d;

/// What a shape makes of `x`, already driven: `bias` (-1 to 1) makes it lopsided, `steps` is
/// how many levels Crush keeps each side of zero.
pub fn shape(x: f64, mode: usize, bias: f64, steps: f64) -> f64 {
    let b = bias * 0.5;
    match mode {
        1 => (x + b).clamp(-1.0, 1.0) - b.clamp(-1.0, 1.0),
        2 => {
            // Shifted along the curve, so the halves of the wave bend differently: even harmonics.
            // The halves of the wave clip differently, the lower one sooner and lower, so it stays
            // lopsided however hard it is driven: even harmonics.
            let tube = |v: f64| if v >= 0.0 { v.tanh() } else { (v * 1.6).tanh() * 0.6 };
            tube(x + 0.2 + b) - tube(0.2 + b)
        }
        3 => (FRAC_PI_2 * (x + b)).sin() - (FRAC_PI_2 * b).sin(),
        4 => {
            // Full-wave at -100% bias, half-wave at +100%.
            let r = x.tanh();
            if r >= 0.0 { r } else { -r * (0.5 - b) }
        }
        5 => (x.tanh() * steps).round() / steps,
        _ => (x + b).tanh() - b.tanh(),
    }
}

/// How many levels Crush keeps at a drive of `drive_db`: 12 bits undriven, 2 at the most.
pub fn crush_steps(drive_db: f64) -> f64 {
    let bits = 12.0 - (drive_db / 48.0).clamp(0.0, 1.0) * 10.0;
    2f64.powf(bits - 1.0)
}

#[derive(Clone, Copy, Default)]
struct Svf {
    s1: f64,
    s2: f64,
}

impl Svf {
    fn run(&mut self, x: f64, g: f64, k: f64) -> [f64; 3] {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = x - self.s2;
        let v1 = a1 * self.s1 + a2 * v3;
        let v2 = self.s2 + a2 * self.s1 + a3 * v3;
        self.s1 = 2.0 * v1 - self.s1;
        self.s2 = 2.0 * v2 - self.s2;
        [v2, v1, x - k * v1 - v2]
    }
}

fn coefficient(freq: f64, rate: f64) -> f64 {
    (PI * freq.clamp(10.0, rate * 0.45) / rate).tan()
}

#[derive(Clone, Copy, Default)]
struct Channel {
    low_cut: Svf,
    tone: Svf,
    dc_in: f64,
    dc_out: f64,
    /// The clean lows' crossover: what goes round the shaper (a Linkwitz-Riley pair, so the two
    /// add back flat) and the lows held back as long as the shaper's path takes.
    lows: [super::dsp::Biquad; 2],
    highs: [super::dsp::Biquad; 2],
    held: [f64; LATENCY],
}

/// How late it is, in samples: going up to the shaping's rate and back down again.
pub const LATENCY: usize = 2 * oversample::DELAY;

pub struct Distortion {
    channels: [Channel; 2],
    up: Interpolator,
    down: Decimator,
    /// What came in, held back as long as the shaping takes, for the mix.
    dry: [[f64; LATENCY]; 2],
    at: usize,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Distortion {
    pub fn new() -> Self {
        Self { channels: [Channel::default(); 2], up: Interpolator::default(), down: Decimator::default(), dry: [[0.0; LATENCY]; 2], at: 0, glides: Glides::new(), last: None }
    }
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0f32, |m, v| m.max(v.abs()))
}

impl Effect for Distortion {
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let rate = ctx.sample_rate as f64;
        let mode = param(params, d::MODE, 0.0).round() as usize;
        let glide = self.glides.begin(params, ctx.len);
        let dc = 1.0 - TAU * 10.0 / rate;
        let input = peak(&buf.l[..ctx.len]).max(peak(&buf.r[..ctx.len]));
        let n = ctx.len;
        // Shaped as many times faster than the output as the settings let it, so the harmonics the
        // shape makes above what the output holds are filtered away coming down, not folded back.
        let f = ctx.oversample.clamp(1, oversample::FASTEST);
        self.up.set(f);
        self.down.set(f);
        // How it shapes at each sample, gliding.
        let drive_db: [f64; SLICE] = std::array::from_fn(|i| glide.at(d::DRIVE, i, 12.0));
        let clean = param(params, d::CLEAN_LOWS, 20.0);
        let cleaning = clean > 21.0;
        if cleaning {
            for ch in &mut self.channels {
                for f in &mut ch.lows {
                    f.lowpass(clean, rate);
                }
                for f in &mut ch.highs {
                    f.highpass(clean, rate);
                }
            }
        }
        let bias: [f64; SLICE] = std::array::from_fn(|i| glide.at(d::BIAS, i, 0.0) / 100.0);
        let steps = drive_db.map(crush_steps);
        let mut driven = [[0f64; SLICE]; 2];
        for (c, data) in [&buf.l, &buf.r].into_iter().enumerate() {
            let ch = &mut self.channels[c];
            for (i, (x, d)) in data[..n].iter().zip(&mut driven[c]).enumerate() {
                let mut x = *x as f64;
                if cleaning {
                    // The lows go round the shaper, held back to meet what comes out of it.
                    let low = ch.lows[0].run(x, 0);
                    let low = ch.lows[1].run(low, 0);
                    let high = ch.highs[0].run(x, 0);
                    x = ch.highs[1].run(high, 0);
                    ch.held[(self.at + i) % LATENCY] = low;
                } else {
                    ch.held[(self.at + i) % LATENCY] = 0.0;
                }
                let cut = glide.at(d::LOW_CUT, i, 20.0);
                *d = if cut > 21.0 { ch.low_cut.run(x, coefficient(cut, rate), std::f64::consts::SQRT_2)[2] } else { x } * db_to_gain(drive_db[i]);
            }
        }
        let mut fast = [[0f64; SLICE * oversample::FASTEST]; 2];
        let [fast_l, fast_r] = &mut fast;
        self.up.run([&driven[0][..n], &driven[1][..n]], [&mut fast_l[..n * f], &mut fast_r[..n * f]]);
        for fast in [&mut fast_l[..n * f], &mut fast_r[..n * f]] {
            for (j, x) in fast.iter_mut().enumerate() {
                *x = shape(*x, mode, bias[j / f], steps[j / f]);
            }
        }
        let mut shaped = [[0f64; SLICE]; 2];
        let [shaped_l, shaped_r] = &mut shaped;
        self.down.run([&fast_l[..n * f], &fast_r[..n * f]], [&mut shaped_l[..n], &mut shaped_r[..n]]);
        for (c, data) in [&mut buf.l, &mut buf.r].into_iter().enumerate() {
            let ch = &mut self.channels[c];
            for (i, x) in data[..n].iter_mut().enumerate() {
                // Lopsided shapes leave an offset; it goes before the tone, which at its top is open.
                let centred = shaped[c][i] - ch.dc_in + dc * ch.dc_out;
                ch.dc_in = shaped[c][i];
                ch.dc_out = centred;
                let tone = glide.at(d::TONE, i, 12000.0);
                let wet = if tone < 19999.0 { ch.tone.run(centred, coefficient(tone, rate), std::f64::consts::SQRT_2)[0] } else { centred };
                // The dry as late as the wet, so a mix doesn't comb; the lows held back as long join
                // the wet, as clean as they went in.
                let k = (self.at + i) % LATENCY;
                let wet = wet + ch.held[(k + 1) % LATENCY];
                let dry = std::mem::replace(&mut self.dry[c][k], *x as f64);
                let (mix, output) = (glide.at(d::MIX, i, 100.0) / 100.0, db_to_gain(glide.at(d::OUTPUT, i, 0.0)));
                *x = ((dry + (wet - dry) * mix) * output) as f32;
            }
        }
        self.at = (self.at + n) % LATENCY;
        self.last = Some(super::Probe { input, output: peak(&buf.l[..ctx.len]).max(peak(&buf.r[..ctx.len])), gain: 1.0, ..Default::default() });
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    const RATE: f32 = 48000.0;

    fn run(params: &[f32], freq: f32, level: f32) -> Vec<f32> {
        let mut fx = Distortion::new();
        let mut out = Vec::new();
        for frame in 0..200u64 {
            let ctx = Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: super::super::dsp::SLICE, tempo: 120.0, playing: true, frame: frame * super::super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            for i in 0..super::super::dsp::SLICE {
                let t = (frame as usize * super::super::dsp::SLICE + i) as f32 / RATE;
                block.l[i] = (TAU * freq * t).sin() * level;
                block.r[i] = block.l[i];
            }
            fx.process(&ctx, params, &mut block);
            out.extend_from_slice(&block.l);
        }
        out
    }

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut dev = crate::model::Device::create("Distortion", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            dev.params[*i].value = dev.params[*i].normalize(*v);
        }
        dev.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// How much of `x` is the `harmonic`th multiple of `freq`, against the fundamental.
    fn harmonic(x: &[f32], freq: f32, harmonic: f32) -> f32 {
        let tail = &x[x.len() / 2..];
        let amp = |f: f32| {
            let (re, im) = tail.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, v)| {
                let a = TAU * f * i as f32 / RATE;
                (re + v * a.cos(), im + v * a.sin())
            });
            (re * re + im * im).sqrt()
        };
        amp(freq * harmonic) / amp(freq).max(1e-9)
    }

    #[test]
    fn shaping_folds_back_little_and_the_mix_keeps_the_top_end() {
        // A 5 kHz tone driven 24 dB into the fold: what it makes above the output's Nyquist is
        // filtered away, not folded back (at twice the rate with a gentle filter it was −11.5 dB).
        let fold = values(&[(d::MODE, 3.0), (d::DRIVE, 24.0), (d::TONE, 20000.0)]);
        let share = super::super::measure::folded(&run(&fold, 5000.0, 0.5), 5000.0, RATE);
        assert!(share < 1e-5, "{:.1} dB folds back", super::super::measure::db(share));
        // Barely driven, half mixed: the dry waits for the wet, so they don't comb (−8.9 dB at 15 kHz
        // before), and the Tone at its top leaves the top end be.
        let half = values(&[(d::DRIVE, 0.0), (d::TONE, 20000.0), (d::MIX, 50.0)]);
        for freq in [5000.0, 15000.0, 18000.0] {
            let y = run(&half, freq, 0.01);
            let tail = &y[y.len() - 8192..];
            let rms = (tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32).sqrt();
            let db = 20.0 * (rms * std::f32::consts::SQRT_2 / 0.01).log10();
            assert!(db.abs() < 0.25, "{freq} Hz comes out at {db:.2} dB");
        }
    }

    #[test]
    fn each_mode_adds_harmonics_and_stays_bounded() {
        let clean = run(&values(&[(d::DRIVE, 0.0), (d::MIX, 0.0)]), 240.0, 0.5);
        assert!(harmonic(&clean, 240.0, 3.0) < 1e-3, "dry is clean");
        for mode in 0..d::MODES.len() {
            let out = run(&values(&[(d::MODE, mode as f32), (d::DRIVE, 24.0)]), 240.0, 0.5);
            assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.2), "{} runs away", d::MODES[mode]);
            let added = harmonic(&out, 240.0, 2.0) + harmonic(&out, 240.0, 3.0);
            assert!(added > 0.05, "{} adds harmonics: {added}", d::MODES[mode]);
        }
        // Driven moderately, where its character shows; driven flat out any shape nears a square.
        let symmetric = run(&values(&[(d::MODE, 0.0), (d::DRIVE, 6.0)]), 240.0, 0.5);
        let tube = run(&values(&[(d::MODE, 2.0), (d::DRIVE, 6.0)]), 240.0, 0.5);
        let (even, odd_only) = (harmonic(&tube, 240.0, 2.0), harmonic(&symmetric, 240.0, 2.0));
        assert!(odd_only < 1e-3 && even > 0.01, "tube is lopsided, so it has even harmonics: {even} against {odd_only}");
    }

    #[test]
    fn the_presets_change_the_sound_and_stay_bounded() {
        let presets = crate::presets::built_in("Distortion");
        assert!(presets.len() >= 5);
        for preset in presets {
            let mut dev = crate::model::Device::create("Distortion", crate::model::Uid(1)).unwrap();
            preset.apply(&mut dev);
            let params: Vec<f32> = dev.params.iter().map(|p| p.denormalize(p.value)).collect();
            let out = run(&params, 240.0, 0.5);
            let level = peak(&out[out.len() / 2..]);
            assert!(out.iter().all(|v| v.is_finite()) && level > 0.1 && level <= 1.2, "{} peaks at {level}", preset.name);
            let added = (2..=5).map(|h| harmonic(&out, 240.0, h as f32)).sum::<f32>();
            assert!(added > 0.01, "{} adds harmonics: {added}", preset.name);
        }
    }

    #[test]
    fn the_mix_and_low_cut_do_what_they_say() {
        let half = run(&values(&[(d::DRIVE, 36.0), (d::MIX, 0.0)]), 240.0, 0.5);
        assert!((peak(&half[half.len() / 2..]) - 0.5).abs() < 0.02, "no wet, no change");
        let bass = run(&values(&[(d::DRIVE, 24.0), (d::LOW_CUT, 1000.0)]), 60.0, 0.5);
        let full = run(&values(&[(d::DRIVE, 24.0)]), 60.0, 0.5);
        assert!(peak(&bass[bass.len() / 2..]) < peak(&full[full.len() / 2..]) * 0.5, "the low cut keeps the bass out of the drive");
    }
}
