//! The Distortion: a low cut, then the signal driven into one of several shapes at up to four times
//! the sample rate (as the Oversampling setting lets it), each averaged from one sample to the next, so
//! the harmonics a shape makes above what the output holds are filtered away rather than folding back;
//! then a tone control, mixed with the dry signal held back to meet it. Where on its curve a sound sits
//! moves with how far it swings, so a shape bends it the same way however hard it is driven.

use std::f64::consts::{FRAC_PI_2, LN_2, PI, TAU};

use super::dsp::{Block, Context, Effect, Glides, SLICE, db_to_gain, param};
use super::oversample::{self, Decimator, Interpolator};
use crate::model::distortion as d;

/// A curve the sound is bent along, and the area under it from 0.
struct Curve {
    value: fn(f64) -> f64,
    area: fn(f64) -> f64,
}

const SOFT: Curve = Curve { value: f64::tanh, area: ln_cosh };
const HARD: Curve = Curve {
    value: |x| x.clamp(-1.0, 1.0),
    area: |x| if x.abs() <= 1.0 { x * x * 0.5 } else { x.abs() - 0.5 },
};
/// The halves of the wave bend differently, the lower one sooner and lower.
const TUBE: Curve = Curve {
    value: |x| if x >= 0.0 { x.tanh() } else { (x * 1.6).tanh() * 0.6 },
    area: |x| if x >= 0.0 { ln_cosh(x) } else { ln_cosh(x * 1.6) * (0.6 / 1.6) },
};
const FOLD: Curve = Curve {
    value: |x| (FRAC_PI_2 * x).sin(),
    area: |x| (1.0 - (FRAC_PI_2 * x).cos()) / FRAC_PI_2,
};
/// Crush's steps, one high and one wide.
const STEPS: Curve = Curve {
    value: f64::round,
    area: |x| x.round() * (x - x.round() * 0.5),
};

/// The area under tanh.
fn ln_cosh(x: f64) -> f64 {
    x.abs() + (-2.0 * x.abs()).exp().ln_1p() - LN_2
}

/// A curve followed from one sample to the next: what comes out is its average over the way there (the
/// area under it, divided by how far that is) rather than its value at the end, so a corner or a jump
/// counts from where it is crossed, not from the next sample. What the curve makes near the shaping's
/// rate and its multiples, which would fold back lowest, is all but gone that way (Parker, Zavalishin
/// and Le Bivic, "Reducing the aliasing of nonlinear waveshaping using continuous-time convolution",
/// DAFx-16). It comes out half a sample late and duller at the top, which `Lift` makes up for.
#[derive(Clone, Copy, Default)]
struct Sweep {
    /// Where the last sample was, and the area under the curve there; none before the first.
    last: Option<(f64, f64)>,
}

impl Sweep {
    fn run(&mut self, curve: &Curve, x: f64) -> f64 {
        let area = (curve.area)(x);
        let (from, under) = self.last.replace((x, area)).unwrap_or((x, area));
        let way = x - from;
        // Over next to no way the difference of the areas is all rounding: the curve halfway.
        if way.abs() < 1e-5 { (curve.value)(from + way * 0.5) } else { (area - under) / way }
    }

    /// The same for a wave turned up below zero, `back` of it.
    fn rectify(&mut self, back: f64, x: f64) -> f64 {
        let (from, _) = self.last.replace((x, 0.0)).unwrap_or((x, 0.0));
        let up = |x: f64| if x >= 0.0 { x } else { -x * back };
        if from * x >= 0.0 { (up(from) + up(x)) * 0.5 } else { (up(x) * x - up(from) * from) / (2.0 * (x - from)) }
    }
}

/// How a mode bends what it is given, at one setting of the knobs.
pub struct Shape {
    mode: usize,
    curve: &'static Curve,
    /// How much louder the sound goes in.
    pub drive: f64,
    /// Where on the curve silence sits: off its middle the halves of the wave bend differently, which
    /// makes even harmonics.
    rest: f64,
    /// What the curve makes of silence, taken off again.
    quiet: f64,
    /// Rectify: how much of the lower half is turned up.
    back: f64,
    /// Crush: how many levels it keeps each side of zero.
    steps: f64,
}

impl Shape {
    /// `bias` is from -1 to 1.
    pub fn new(mode: usize, drive_db: f64, bias: f64) -> Self {
        let curve = [&SOFT, &HARD, &TUBE, &FOLD].get(mode).copied().unwrap_or(&SOFT);
        let rest = match mode {
            // To the side that bends sooner anyway: to the other the two made up for each other, and the
            // second harmonic was 40 dB under the note.
            2 => -0.2 - 0.3 * bias,
            // The bias is how much is turned up instead.
            4 => 0.0,
            _ => bias * 0.5,
        };
        // Not all of the drive goes into Crush's level, so what is between its steps is heard too: with
        // all of it nearly everything reached the outermost, and it was a Soft with a little noise.
        let drive = db_to_gain(if mode == 5 { drive_db * 0.7 } else { drive_db });
        // 12 bits undriven, 2 at the most, the first ones, which aren't heard, going the quickest.
        let bits = 12.0 - (drive_db / 48.0).clamp(0.0, 1.0).sqrt() * 10.0;
        let steps = 2f64.powf(bits - 1.0);
        let quiet = if mode == 5 { (rest.tanh() * steps).round() / steps } else { (curve.value)(rest) };
        // All of it at -100% bias, none at +100%.
        Self { mode, curve, drive, rest, quiet, back: 0.5 - bias * 0.5, steps }
    }

    /// Where on the curve the middle of a sound swinging as far as `swing` sits. It moves with the
    /// sound once that is driven past the bend, as a tube's or a transistor's does: one that stayed
    /// put would be next to nothing against a sound driven hard, and the wave as good as even again.
    fn point(&self, swing: f64) -> f64 {
        match self.mode {
            // Folds are as far apart wherever they are.
            3 => self.rest,
            // The middle of the turned up wave rather than its foot, or driven hard it would all be at
            // the top.
            4 => -0.4 * (swing - 1.0).max(0.0),
            _ => self.rest * (swing * 0.5).max(1.0),
        }
    }

    /// How far off the middle a sound swinging as far as `swing` comes out: the average over a sine that
    /// far (at its four Chebyshev points). Taken off as the sound swings, a lopsided shape doesn't thump
    /// where a note starts and ends.
    fn offset(&self, swing: f64) -> f64 {
        if self.rest == 0.0 && self.mode != 4 {
            return 0.0;
        }
        [-0.923880, -0.382683, 0.382683, 0.923880].into_iter().map(|x| self.at(x * swing, swing)).sum::<f64>() * 0.25
    }

    /// What it makes of `x`, `drive` times as loud as it came in, in a sound swinging as far as `swing`.
    pub fn at(&self, x: f64, swing: f64) -> f64 {
        Bend::default().run(self, x, swing)
    }
}

/// A shape at work on a sound, a sample after the other.
#[derive(Clone, Copy, Default)]
struct Bend {
    first: Sweep,
    second: Sweep,
}

impl Bend {
    fn run(&mut self, shape: &Shape, x: f64, swing: f64) -> f64 {
        let point = shape.point(swing);
        match shape.mode {
            4 => {
                let foot = point.tanh();
                (self.second.run(&SOFT, self.first.rectify(shape.back, x) + point) - foot) / (1.0 - foot)
            }
            5 => self.second.run(&STEPS, self.first.run(&SOFT, x + point) * shape.steps) / shape.steps - shape.quiet,
            _ => self.first.run(shape.curve, x + point) - shape.quiet,
        }
    }
}

/// Gives back the top a `Sweep` takes away (at the output's rate, by how much faster the shaping
/// runs), flat within 0.3 dB up to 15 kHz at 48 kHz and any factor, and most of the half sample with it.
#[derive(Clone, Copy, Default)]
struct Lift(f64);

impl Lift {
    fn run(&mut self, x: f64, factor: usize) -> f64 {
        let c = match factor {
            1 => 0.7,
            2 => 0.106,
            _ => 0.024,
        };
        self.0 = (1.0 + c) * x - c * self.0;
        self.0
    }
}

/// How far a sound swings at each moment, without riding its waves: two chains of allpasses that turn
/// it to a quarter of a cycle apart (within 1° from 40 Hz up; O. Niemitalo's design), so a tone becomes
/// its sine and its cosine, and the length of the two is as far as it goes at any point of the wave.
#[derive(Clone, Copy, Default)]
struct Swing {
    chains: [[Allpass; 4]; 2],
    /// The first chain's last: it goes a sample later.
    held: f64,
    level: f64,
}

/// (a - z^-2) / (1 - a z^-2).
#[derive(Clone, Copy, Default)]
struct Allpass {
    x: [f64; 2],
    y: [f64; 2],
}

impl Swing {
    const TURNS: [[f64; 4]; 2] = [[0.479401, 0.876218, 0.976598, 0.997499], [0.161758, 0.733029, 0.945350, 0.990599]];

    fn run(&mut self, x: f64, rate: f64) -> f64 {
        let [a, b] = std::array::from_fn(|c| {
            self.chains[c].iter_mut().zip(Self::TURNS[c]).fold(x, |x, (s, a)| {
                let y = a * (x + s.y[1]) - s.x[1];
                (s.x, s.y) = ([x, s.x[0]], [y, s.y[0]]);
                y
            })
        });
        let level = std::mem::replace(&mut self.held, a).hypot(b);
        // Smoothed below 200 Hz, so it moves the curve's middle and isn't heard itself.
        self.level += (TAU * 200.0 / rate).min(1.0) * (level - self.level);
        self.level
    }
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
    bend: Bend,
    swing: Swing,
    /// How far it swung at the last block's end, and how far off the middle that came out.
    swung: f64,
    offset: f64,
    lifts: [Lift; 2],
    dc_in: f64,
    dc_out: f64,
    /// The clean lows' crossover: what goes round the shaper (a Linkwitz-Riley pair, so the two
    /// add back flat) and the lows held back as long as the shaper's path takes.
    lows: [super::dsp::Biquad; 2],
    highs: [super::dsp::Biquad; 2],
    held: [f64; LATENCY],
}

/// How many samples the offset of a lopsided shape is found for at a time.
const STRETCH: usize = 16;

/// How late it is, in samples: going up to the shaping's rate and back down again.
pub const LATENCY: usize = 2 * oversample::DELAY;

pub struct Distortion {
    channels: [Channel; 2],
    up: Interpolator,
    down: Decimator,
    /// What came in, held back as long as the shaping takes, for the mix.
    dry: [[f64; LATENCY]; 2],
    at: usize,
    mode: usize,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Distortion {
    pub fn new() -> Self {
        Self { channels: [Channel::default(); 2], up: Interpolator::default(), down: Decimator::default(), dry: [[0.0; LATENCY]; 2], at: 0, mode: 0, glides: Glides::new(), last: None }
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
        if mode != self.mode {
            self.mode = mode;
            self.channels.iter_mut().for_each(|ch| ch.bend = Bend::default());
        }
        // How it shapes at each sample, gliding.
        let shapes: [Shape; SLICE] = std::array::from_fn(|i| Shape::new(mode, glide.at(d::DRIVE, i, 12.0), glide.at(d::BIAS, i, 0.0) / 100.0));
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
        let (mut whole, mut lows, mut driven, mut swings, mut offsets) = ([[0f64; SLICE]; 2], [[0f64; SLICE]; 2], [[0f64; SLICE]; 2], [[0f64; SLICE]; 2], [[0f64; SLICE]; 2]);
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
                driven[c][i] = if cut > 21.0 { ch.low_cut.run(x, coefficient(cut, rate), std::f64::consts::SQRT_2)[2] } else { x } * shapes[i].drive;
                swings[c][i] = ch.swing.run(driven[c][i], rate);
            }
            for start in (0..n).step_by(STRETCH) {
                let end = (start + STRETCH).min(n);
                let from = std::mem::replace(&mut ch.offset, shapes[end - 1].offset(swings[c][end - 1]));
                for (i, offset) in offsets[c][start..end].iter_mut().enumerate() {
                    *offset = from + (ch.offset - from) * (i + 1) as f64 / (end - start) as f64;
                }
            }
        }
        let mut fast = [[0f64; SLICE * oversample::FASTEST]; 2];
        let [fast_l, fast_r] = &mut fast;
        self.up.run([&driven[0][..n], &driven[1][..n]], [&mut fast_l[..n * f], &mut fast_r[..n * f]]);
        for (c, fast) in [&mut fast_l[..n * f], &mut fast_r[..n * f]].into_iter().enumerate() {
            let ch = &mut self.channels[c];
            for (i, period) in fast.chunks_mut(f).enumerate() {
                let from = std::mem::replace(&mut ch.swung, swings[c][i]);
                for (p, x) in period.iter_mut().enumerate() {
                    *x = ch.bend.run(&shapes[i], *x, from + (ch.swung - from) * (p + 1) as f64 / f as f64);
                }
            }
        }
        let mut shaped = [[0f64; SLICE]; 2];
        let [shaped_l, shaped_r] = &mut shaped;
        self.down.run([&fast_l[..n * f], &fast_r[..n * f]], [&mut shaped_l[..n], &mut shaped_r[..n]]);
        // One for each `Sweep` the shape goes through.
        let lifts = if mode >= 4 { 2 } else { 1 };
        for (c, data) in [&mut buf.l, &mut buf.r].into_iter().enumerate() {
            let ch = &mut self.channels[c];
            for (i, x) in data[..n].iter_mut().enumerate() {
                let shaped = ch.lifts[..lifts].iter_mut().fold(shaped[c][i], |x, lift| lift.run(x, f));
                let shaped = shaped - offsets[c][i];
                // What is left of a lopsided shape's offset goes before the tone, which at its top is open.
                let centred = shaped - ch.dc_in + dc * ch.dc_out;
                ch.dc_in = shaped;
                ch.dc_out = centred;
                let tone = glide.at(d::TONE, i, 12000.0);
                let wet = if tone < 19999.0 { ch.tone.run(centred, coefficient(tone, rate), std::f64::consts::SQRT_2)[0] } else { centred };
                // The dry as late as the wet, so a mix doesn't comb; the lows held back as long join
                // the wet, as clean as they went in.
                let k = (self.at + i) % LATENCY;
                let wet = wet + std::mem::replace(&mut ch.held[k], lows[c][i]);
                let dry = std::mem::replace(&mut self.dry[c][k], whole[c][i]);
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

    /// How loud a steady tone comes out, in dB against how it went in.
    fn gain(y: &[f32], level: f32) -> f32 {
        let tail = &y[y.len() - 8192..];
        let rms = (tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32).sqrt();
        20.0 * (rms * std::f32::consts::SQRT_2 / level).log10()
    }

    #[test]
    fn driven_flat_out_it_folds_back_little_at_any_oversampling() {
        // What folds back of a 1760 Hz tone driven 48 dB. With each curve's value at the samples rather
        // than its average between them it was -32 to -33 dB at 4×, -24 for Rectify, -25 at 2×, -18 at 1×.
        for (mode, oversample, most) in [(0.0, 4, -50.0), (1.0, 4, -50.0), (2.0, 4, -50.0), (4.0, 4, -50.0), (5.0, 4, -48.0), (0.0, 2, -38.0), (0.0, 1, -21.0)] {
            let y = run_at(oversample, &values(&[(d::MODE, mode), (d::DRIVE, 48.0), (d::TONE, 20000.0)]), 1760.0, 0.5);
            let share = super::super::measure::db(super::super::measure::folded(&y, 1760.0, RATE));
            assert!(share < most, "{} at {oversample}×: {share:.1} dB folds back", d::MODES[mode as usize]);
        }
        // Barely driven, the top end stays, also without any oversampling, where the averaging alone
        // would take 5 dB off 15 kHz.
        for oversample in [1, 2, 4] {
            for mode in [0.0, 1.0] {
                let at = gain(&run_at(oversample, &values(&[(d::MODE, mode), (d::DRIVE, 0.0), (d::TONE, 20000.0)]), 15000.0, 0.01), 0.01);
                assert!(at.abs() < 0.4, "{} at {oversample}×: 15 kHz comes out at {at:.2} dB", d::MODES[mode as usize]);
            }
        }
    }

    #[test]
    fn a_lopsided_shape_stays_lopsided_however_hard_it_is_driven() {
        let second = |mode: f32, bias: f32, drive: f32, level: f32| 20.0 * harmonic(&run(&values(&[(d::MODE, mode), (d::BIAS, bias), (d::DRIVE, drive), (d::TONE, 20000.0)]), 240.0, level), 240.0, 2.0).log10();
        // The second harmonic faded by 12 dB for every 12 dB of drive: to -36 dB (Soft, all the bias), -46
        // (Hard, a third) and -53 (Tube, none) at 36 dB.
        for (mode, bias, least) in [(0.0, 100.0, -14.0), (1.0, 30.0, -25.0), (2.0, 0.0, -22.0)] {
            for drive in [24.0, 36.0, 48.0] {
                let h = second(mode, bias, drive, 0.5);
                assert!(h > least, "{} at {drive} dB: the second harmonic at {h:.1} dB", d::MODES[mode as usize]);
            }
        }
        // The Tube's own lopsidedness adds up: at 12 dB its two halves had cancelled down to -40 dB.
        for (drive, level) in [(6.0, 0.1), (6.0, 0.5), (12.0, 0.5)] {
            let h = second(2.0, 0.0, drive, level);
            assert!(h > -28.0, "the Tube at {drive} dB, {level}: {h:.1} dB");
        }
    }

    #[test]
    fn a_rectified_octave_stays_as_it_is_driven() {
        // Turned up whole, the wave is an octave higher. Driven, all of it was at the top but where it
        // touches zero, so the octave sank to -19 dB at a drive of 24 and -31 at 36.
        for drive in [12.0, 24.0, 36.0, 48.0] {
            let y = run(&values(&[(d::MODE, 4.0), (d::BIAS, -100.0), (d::DRIVE, drive), (d::TONE, 20000.0)]), 240.0, 0.5);
            let level = gain(&y, 1.0);
            assert!(level > -10.0 && harmonic(&y, 240.0, 2.0) > 100.0, "at {drive} dB: {level:.1} dB");
        }
    }

    #[test]
    fn crush_is_heard_as_steps_and_its_bias_does_something() {
        // How much Crush differs from Soft driven as hard. With the whole drive in its level a wave was
        // nearly always at the outermost step: 39 dB under it at the Bitcrush preset's 34 dB.
        let crushed = run(&values(&[(d::MODE, 5.0), (d::DRIVE, 34.0), (d::TONE, 20000.0)]), 240.0, 0.25);
        let soft = run(&values(&[(d::DRIVE, 17.0), (d::TONE, 20000.0)]), 240.0, 0.25);
        let rms = |x: &mut dyn Iterator<Item = f32>| x.map(|v| v * v).sum::<f32>().sqrt();
        let apart = 20.0 * (rms(&mut crushed.iter().zip(&soft).skip(2000).map(|(a, b)| a - b)) / rms(&mut crushed.iter().skip(2000).copied())).log10();
        assert!(apart > -24.0, "the steps are {apart:.1} dB under the sound");
        let biased = run(&values(&[(d::MODE, 5.0), (d::DRIVE, 34.0), (d::BIAS, 50.0), (d::TONE, 20000.0)]), 240.0, 0.25);
        assert!(harmonic(&crushed, 240.0, 2.0) < 1e-3 && harmonic(&biased, 240.0, 2.0) > 0.05);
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
    fn the_clean_lows_stay_clean_and_join_the_dry_in_phase() {
        // They were read out of a ring shorter than a block, in the wrong order: a buzz 16 dB under them.
        let low = run(&values(&[(d::MODE, 1.0), (d::DRIVE, 0.0), (d::CLEAN_LOWS, 500.0), (d::TONE, 20000.0)]), 187.5, 0.3);
        let buzz = super::super::measure::db(super::super::measure::folded(&low, 187.5, RATE));
        assert!(buzz < -90.0, "a buzz at {buzz:.1} dB");
        // The crossover turns the phase half round at its frequency, where a half mix cancelled out.
        for mix in [0.0, 50.0, 100.0] {
            for freq in [50.0, 100.0, 150.0, 200.0, 300.0, 600.0, 2000.0] {
                let at = gain(&run(&values(&[(d::DRIVE, 0.0), (d::CLEAN_LOWS, 200.0), (d::MIX, mix), (d::TONE, 20000.0)]), freq, 0.01), 0.01);
                assert!(at.abs() < 0.4, "{freq} Hz, {mix}% mixed: {at:.2} dB");
            }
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
        let chord = |t: f32| [130.8, 196.0, 261.6, 329.6].iter().map(|f| (1..8).map(|h| (TAU * f * h as f32 * t).sin() / h as f32).sum::<f32>()).sum::<f32>() * 0.09;
        let loudness = |x: &[f32]| {
            // Gated blocks of 0.4 s: the quarter second there is, twice.
            let mut meter = super::super::meter::Loudness::new(RATE);
            x.iter().chain(x).for_each(|v| meter.feed([*v, *v]));
            meter.integrated().unwrap()
        };
        let dry = loudness(&through(4, &values(&[(d::MIX, 0.0)]), chord));
        for preset in presets {
            let mut dev = crate::model::Device::create("Distortion", crate::model::Uid(1)).unwrap();
            preset.apply(&mut dev);
            let params: Vec<f32> = dev.params.iter().map(|p| p.denormalize(p.value)).collect();
            let out = run(&params, 240.0, 0.5);
            let level = peak(&out[out.len() / 2..]);
            assert!(out.iter().all(|v| v.is_finite()) && level > 0.1 && level <= 1.2, "{} peaks at {level}", preset.name);
            let added = (2..=5).map(|h| harmonic(&out, 240.0, h as f32)).sum::<f32>();
            assert!(added > 0.01, "{} adds harmonics: {added}", preset.name);
            // Going through them doesn't jump: they were from as loud as the chord to 9 dB louder.
            let louder = loudness(&through(4, &params, chord)) - dry;
            assert!((-1.0..7.0).contains(&louder), "{} is {louder:.1} dB louder than what goes in", preset.name);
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
