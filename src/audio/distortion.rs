//! The Distortion: a low cut, then the signal driven into one of several shapes (`shaping`), so the
//! harmonics a shape makes above what the output holds are filtered away rather than folding back;
//! then a tone control, mixed with the dry signal held back to meet it.

use super::dsp::{Block, Context, Effect, Glides, SLICE, db_to_gain, param};
use super::filter::{Stage, Svf, warped};
use super::oversample::Held;
use super::shaping::{FOLD, HARD, SOFT, Shape, Shaper, TUBE};
use crate::model::distortion as d;

pub use super::shaping::LATENCY;

/// How a mode bends what it is given, at one setting of the knobs. `bias` is from -1 to 1.
pub fn shape(mode: usize, drive_db: f64, bias: f64) -> Shape {
    let drive = db_to_gain(drive_db);
    match mode {
        1 => Shape::along(&HARD, drive, bias * 0.5),
        // To the side that bends sooner anyway: to the other the two made up for each other, and the
        // second harmonic was 40 dB under the note.
        2 => Shape::along(&TUBE, drive, -0.2 - 0.3 * bias),
        3 => Shape::still(&FOLD, drive, bias * 0.5),
        // The bias is how much is turned up instead: all of it at -100%, none at +100%.
        4 => Shape::rectified(drive, 0.5 - bias * 0.5),
        5 => {
            // 12 bits undriven, 2 at the most, the first ones, which aren't heard, going the quickest.
            let bits = 12.0 - (drive_db / 48.0).clamp(0.0, 1.0).sqrt() * 10.0;
            // Not all of the drive goes into Crush's level, so what is between its steps is heard too:
            // with all of it nearly everything reached the outermost, and it was a Soft with a little
            // noise.
            Shape::crushed(db_to_gain(drive_db * 0.7), bias * 0.5, 2f64.powf(bits - 1.0))
        }
        _ => Shape::along(&SOFT, drive, bias * 0.5),
    }
}

fn coefficient(freq: f64, rate: f64) -> f64 {
    warped(freq.clamp(10.0, rate * 0.45), rate)
}

#[derive(Clone, Copy, Default)]
struct Channel {
    low_cut: Svf,
    tone: Svf,
    /// The clean lows' crossover: what goes round the shaper, a Linkwitz-Riley pair, so the two
    /// add back flat.
    lows: [super::dsp::Biquad; 2],
    highs: [super::dsp::Biquad; 2],
}

pub struct Distortion {
    channels: [Channel; 2],
    shaper: Shaper,
    /// What came in and the clean lows of it, held back as long as the shaping takes.
    dry: Held,
    lows: Held,
    mode: usize,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Distortion {
    pub fn new() -> Self {
        Self { channels: [Channel::default(); 2], shaper: Shaper::new(16), dry: Held::default(), lows: Held::default(), mode: 0, glides: Glides::new(), last: None }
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
        let input = peak(&buf.l[..ctx.len]).max(peak(&buf.r[..ctx.len]));
        let n = ctx.len;
        if mode != self.mode {
            self.mode = mode;
            self.shaper.restart();
        }
        // How it shapes at each sample, gliding.
        let shapes: [Shape; SLICE] = std::array::from_fn(|i| shape(mode, glide.at(d::DRIVE, i, 12.0), glide.at(d::BIAS, i, 0.0) / 100.0));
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
        let (mut whole, mut lows, mut shaped) = ([[0f64; SLICE]; 2], [[0f64; SLICE]; 2], [[0f64; SLICE]; 2]);
        for (c, data) in [&buf.l, &buf.r].into_iter().enumerate() {
            let ch = &mut self.channels[c];
            for i in 0..n {
                let mut x = data[i] as f64;
                whole[c][i] = x;
                if cleaning {
                    // The lows go round the shaper.
                    let low = ch.lows[0].run(x, 0);
                    let low = ch.lows[1].run(low, 0);
                    let high = ch.highs[0].run(x, 0);
                    x = ch.highs[1].run(high, 0);
                    lows[c][i] = low;
                    // The two add up to the sound with its phase turned at the crossover, so that is what
                    // they are mixed with: the sound as it came in would cancel them there.
                    whole[c][i] = low + x;
                }
                let cut = glide.at(d::LOW_CUT, i, 20.0);
                shaped[c][i] = if cut > 21.0 { ch.low_cut.run(x, &Stage::new(coefficient(cut, rate), std::f64::consts::SQRT_2))[2] } else { x };
            }
        }
        self.shaper.run(&shapes[..n], &mut shaped, n, rate, ctx.oversample);
        for i in 0..n {
            // The dry as late as the wet, so a mix doesn't comb; the lows held back as long join the wet,
            // as clean as they went in.
            let dry = self.dry.pass([whole[0][i], whole[1][i]]);
            let low = self.lows.pass([lows[0][i], lows[1][i]]);
            let tone = glide.at(d::TONE, i, 12000.0);
            let (mix, output) = (glide.at(d::MIX, i, 100.0) / 100.0, db_to_gain(glide.at(d::OUTPUT, i, 0.0)));
            for (c, x) in [&mut buf.l[i], &mut buf.r[i]].into_iter().enumerate() {
                let wet = if tone < 19999.0 { self.channels[c].tone.run(shaped[c][i], &Stage::new(coefficient(tone, rate), std::f64::consts::SQRT_2))[0] } else { shaped[c][i] };
                let wet = wet + low[c];
                *x = ((dry[c] + (wet - dry[c]) * mix) * output) as f32;
            }
        }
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
        run_at(4, params, freq, level)
    }

    fn run_at(oversample: usize, params: &[f32], freq: f32, level: f32) -> Vec<f32> {
        through(oversample, params, |t| (TAU * freq * t).sin() * level)
    }

    /// What it makes of `sound`, given the time in seconds.
    fn through(oversample: usize, params: &[f32], sound: impl Fn(f32) -> f32) -> Vec<f32> {
        let mut fx = Distortion::new();
        let mut out = Vec::new();
        for frame in 0..200u64 {
            let ctx = Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: super::super::dsp::SLICE, tempo: 120.0, playing: true, frame: frame * super::super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample, behind: 0.0 };
            let mut block = Block::default();
            for i in 0..super::super::dsp::SLICE {
                let t = (frame as usize * super::super::dsp::SLICE + i) as f32 / RATE;
                block.l[i] = sound(t);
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
    fn a_lopsided_note_starts_without_a_thump() {
        // How far the middle of a 1 kHz note is off in its first 30 ms, against its peak. Left to the DC
        // filter alone it was 0.2 with a Soft all lopsided and 0.69 with a wave turned up whole.
        for (mode, bias, most) in [(0.0, 100.0, 0.06), (2.0, 0.0, 0.06), (4.0, -100.0, 0.09)] {
            let y = through(4, &values(&[(d::MODE, mode), (d::BIAS, bias), (d::DRIVE, 18.0), (d::TONE, 20000.0)]), |t| (TAU * 1000.0 * t).sin() * 0.5 * ((t - 0.1) / 0.003).clamp(0.0, 1.0));
            // Over 10 ms, ten periods of it.
            let off = y[4800..6240].windows(480).map(|w| w.iter().sum::<f32>().abs() / 480.0).fold(0.0, f32::max);
            assert!(off < most * peak(&y), "{} at {bias}%: {:.3} of its peak", d::MODES[mode as usize], off / peak(&y));
        }
    }

    #[test]
    fn each_mode_adds_harmonics_and_stays_bounded() {
        for mode in 0..d::MODES.len() {
            let out = run(&values(&[(d::MODE, mode as f32), (d::DRIVE, 24.0)]), 240.0, 0.5);
            assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.2), "{} runs away", d::MODES[mode]);
            let added = harmonic(&out, 240.0, 2.0) + harmonic(&out, 240.0, 3.0);
            assert!(added > 0.05, "{} adds harmonics: {added}", d::MODES[mode]);
        }
    }

    #[test]
    fn the_presets_are_heard_and_stay_bounded() {
        let presets = crate::presets::built_in("Distortion");
        assert!(presets.len() >= 5);
        for preset in presets {
            let mut dev = crate::model::Device::create("Distortion", crate::model::Uid(1)).unwrap();
            preset.apply(&mut dev);
            let params: Vec<f32> = dev.params.iter().map(|p| p.denormalize(p.value)).collect();
            let out = run(&params, 240.0, 0.5);
            let level = peak(&out[out.len() / 2..]);
            assert!(out.iter().all(|v| v.is_finite()) && level > 0.1 && level <= 1.2, "{} peaks at {level}", preset.name);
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
