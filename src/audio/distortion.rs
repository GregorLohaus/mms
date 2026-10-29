//! The Distortion: a low cut, then the signal driven into one of several shapes at up to four times
//! the sample rate (as the Oversampling setting lets it), so the harmonics a shape makes above what
//! the output holds are filtered away rather than folding back; then a tone control, mixed with the
//! dry signal held back to meet it.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use super::dsp::{Block, Context, Effect, SLICE, db_to_gain, param};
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
    last: Option<super::Probe>,
}

impl Distortion {
    pub fn new() -> Self {
        Self { channels: [Channel::default(); 2], up: Interpolator::default(), down: Decimator::default(), dry: [[0.0; LATENCY]; 2], at: 0, last: None }
    }
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0f32, |m, v| m.max(v.abs()))
}

impl Effect for Distortion {
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let rate = ctx.sample_rate as f64;
        let mode = param(params, d::MODE, 0.0).round() as usize;
        let drive_db = param(params, d::DRIVE, 12.0);
        let drive = db_to_gain(drive_db);
        let bias = param(params, d::BIAS, 0.0) / 100.0;
        let steps = crush_steps(drive_db);
        let cut = param(params, d::LOW_CUT, 20.0);
        let cut_g = coefficient(cut, rate);
        let tone = param(params, d::TONE, 12000.0);
        let tone_g = coefficient(tone, rate);
        let mix = param(params, d::MIX, 100.0) / 100.0;
        let output = db_to_gain(param(params, d::OUTPUT, 0.0));
        let dc = 1.0 - TAU * 10.0 / rate;
        let input = peak(&buf.l[..ctx.len]).max(peak(&buf.r[..ctx.len]));
        let n = ctx.len;
        // Shaped as many times faster than the output as the settings let it, so the harmonics the
        // shape makes above what the output holds are filtered away coming down, not folded back.
        let f = ctx.oversample.clamp(1, oversample::FASTEST);
        self.up.set(f);
        self.down.set(f);
        let mut driven = [[0f64; SLICE]; 2];
        for (c, data) in [&buf.l, &buf.r].into_iter().enumerate() {
            let ch = &mut self.channels[c];
            for (x, d) in data[..n].iter().zip(&mut driven[c]) {
                let x = *x as f64;
                *d = if cut > 21.0 { ch.low_cut.run(x, cut_g, std::f64::consts::SQRT_2)[2] } else { x } * drive;
            }
        }
        let mut fast = [[0f64; SLICE * oversample::FASTEST]; 2];
        let [fast_l, fast_r] = &mut fast;
        self.up.run([&driven[0][..n], &driven[1][..n]], [&mut fast_l[..n * f], &mut fast_r[..n * f]]);
        for x in fast_l[..n * f].iter_mut().chain(&mut fast_r[..n * f]) {
            *x = shape(*x, mode, bias, steps);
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
                let wet = if tone < 19999.0 { ch.tone.run(centred, tone_g, std::f64::consts::SQRT_2)[0] } else { centred };
                // The dry as late as the wet, so a mix doesn't comb.
                let k = (self.at + i) % LATENCY;
                let dry = std::mem::replace(&mut self.dry[c][k], *x as f64);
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
            let ctx = Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: super::super::dsp::SLICE, tempo: 120.0, playing: true, frame: frame * super::super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample: 4 };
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

    /// The share of the energy below 20 kHz in `x`'s last 8192 samples that is away from `freq`'s
    /// harmonics: what folded back.
    fn folded(x: &[f32], freq: f32) -> f64 {
        use rustfft::FftPlanner;
        use rustfft::num_complex::Complex;
        let n = 8192;
        let window = |i: usize| {
            let t = std::f64::consts::TAU * i as f64 / n as f64;
            0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
        };
        let mut spectrum: Vec<Complex<f64>> = x[x.len() - n..].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * window(i), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut spectrum);
        let bin = RATE / n as f32;
        let (mut on, mut off) = (0.0, 0.0);
        for (k, c) in spectrum[1..n / 2].iter().enumerate() {
            let hz = (k + 1) as f32 * bin;
            if ((hz / freq).round() * freq - hz).abs() < 6.0 * bin {
                on += c.norm_sqr();
            } else if hz < 20000.0 {
                off += c.norm_sqr();
            }
        }
        off / (on + off)
    }

    #[test]
    fn shaping_folds_back_little_and_the_mix_keeps_the_top_end() {
        // A 5 kHz tone driven 24 dB into the fold: what it makes above the output's Nyquist is
        // filtered away, not folded back (at twice the rate with a gentle filter it was −11.5 dB).
        let fold = values(&[(d::MODE, 3.0), (d::DRIVE, 24.0), (d::TONE, 20000.0)]);
        let share = folded(&run(&fold, 5000.0, 0.5), 5000.0);
        assert!(share < 1e-5, "{:.1} dB folds back", 10.0 * share.log10());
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
