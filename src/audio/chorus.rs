//! The Chorus: copies of the sound sung with it. Each copy reads a delay line as late as a slow wave
//! moves it around the Delay, by up to the Depth either way, read between the line's samples as
//! clips are read so a copy keeps its top end however it moves. Each side has its own copies, the
//! right's moved round the wave from the left's by the Spread, so they differ and the sound widens.
//! A Linkwitz-Riley crossover at the Low Cut keeps what is below it out of the copies, as it was;
//! the High Cut softens them and Feedback sends them round again.

use std::f64::consts::FRAC_PI_2;

use super::dsp::{Biquad, Block, Context, Effect, Glides, param, peak};
use crate::model::chorus as c;

/// How long a change of the Delay or Depth takes to get most of the way, in seconds: a jump would
/// bend the pitch.
const SETTLE: f64 = 0.03;
/// The fewest samples a copy is late: the read reaches this far either side of where it is.
const NEAREST: f64 = 40.0;

pub struct Chorus {
    rate: f64,
    lines: [Vec<f64>; 2],
    write: usize,
    /// Where the wave is, from 0 to 1.
    phase: f64,
    /// The Delay and Depth as they settle, in samples, and how many copies there are; negative
    /// before the first block.
    delay: f64,
    depth: f64,
    voices: f64,
    /// How late each copy was a sample ago, so a read knows how fast it moves.
    was: [[f64; c::MOST]; 2],
    /// The crossover where the Low Cut is: below it, twice; above it, twice.
    below: [Biquad; 2],
    above: [Biquad; 2],
    high_cut: Biquad,
    /// The Low Cut and High Cut the filters are set for; NaN before they are.
    cuts: [f64; 2],
    glides: Glides,
    last: Option<super::Probe>,
}

impl Chorus {
    pub fn new(rate: f64) -> Self {
        let len = (rate * (c::LATEST_MS + 4.0) / 1000.0) as usize + 2 * NEAREST as usize;
        Self {
            rate,
            lines: [vec![0.0; len], vec![0.0; len]],
            write: 0,
            phase: 0.0,
            delay: -1.0,
            depth: 0.0,
            voices: 1.0,
            was: [[-1.0; c::MOST]; 2],
            below: [Biquad::default(); 2],
            above: [Biquad::default(); 2],
            high_cut: Biquad::default(),
            cuts: [f64::NAN; 2],
            glides: Glides::new(),
            last: None,
        }
    }

    /// Moves the filters to `cuts` (the Low Cut and High Cut); they keep what they hold.
    fn tune(&mut self, cuts: [f64; 2]) {
        if cuts == self.cuts {
            return;
        }
        let sr = self.rate;
        if cuts[0] != self.cuts[0] {
            self.below.iter_mut().for_each(|b| b.lowpass(cuts[0], sr));
            self.above.iter_mut().for_each(|b| b.highpass(cuts[0], sr));
        }
        if cuts[1] != self.cuts[1] {
            self.high_cut.lowpass(cuts[1], sr);
        }
        self.cuts = cuts;
    }
}

impl Effect for Chorus {
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let input = peak(buf, ctx.len);
        let sr = self.rate;
        let voices = (param(params, c::VOICES, 1.0).round() + 1.0).clamp(1.0, c::MOST as f64);
        let shape = param(params, c::SHAPE, 0.0).round() as usize;
        let glide = self.glides.begin(params, ctx.len);
        let synced = param(params, c::SYNC, 0.0) >= 0.5;
        let ms = sr / 1000.0;
        if self.delay < 0.0 {
            (self.delay, self.depth, self.voices) = (param(params, c::DELAY, 9.0) * ms, param(params, c::DEPTH, 2.5) * ms, voices);
        }
        let settle = 1.0 - (-1.0 / (SETTLE * sr)).exp();
        let len = self.lines[0].len();
        for i in 0..ctx.len {
            if i % 16 == 0 {
                let end = (i + 16).min(ctx.len) - 1;
                self.tune([glide.at(c::LOW_CUT, end, 150.0), glide.at(c::HIGH_CUT, end, 12000.0)]);
            }
            self.delay += (glide.at(c::DELAY, i, 9.0) * ms - self.delay) * settle;
            self.depth += (glide.at(c::DEPTH, i, 2.5) * ms - self.depth) * settle;
            self.voices += (voices - self.voices) * settle;
            // Each copy as loud as the others; together, as loud as one where they differ.
            let together = 1.0 / self.voices.sqrt();
            let sung = self.voices.ceil() as usize;
            let spread = (glide.at(c::SPREAD, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let feedback = (glide.at(c::FEEDBACK, i, 0.0) / 100.0).clamp(0.0, 0.9);
            let mix = (glide.at(c::MIX, i, 50.0) / 100.0).clamp(0.0, 1.0);
            // Sent round again, the copies hold more of themselves: as loud as without, overall.
            let (dry, wet) = ((mix * FRAC_PI_2).cos(), (mix * FRAC_PI_2).sin() * (1.0 - feedback * feedback).sqrt());
            let mut out = [0.0; 2];
            for (side, x) in [buf.l[i] as f64, buf.r[i] as f64].into_iter().enumerate() {
                let twice = |pair: &mut [Biquad; 2], x: f64| {
                    let once = pair[0].run(x, side);
                    pair[1].run(once, side)
                };
                let (low, high) = (twice(&mut self.below, x), twice(&mut self.above, x));
                let mut sum = 0.0;
                for voice in 0..sung {
                    let at = c::wave(c::phase(self.phase, voice, self.voices, side, spread), shape);
                    let late = (c::late(self.delay / ms, self.depth / ms, at) * ms).clamp(NEAREST, (len as f64) - NEAREST);
                    let was = &mut self.was[side][voice];
                    let speed = if *was < 0.0 { 1.0 } else { (1.0 - (late - *was)).abs() };
                    *was = late;
                    let line = &self.lines[side];
                    let read = self.write as f64 - late + len as f64;
                    sum += super::stretch::sinc(read, speed, |k| [line[k.rem_euclid(len as i64) as usize], 0.0])[0] * c::heard(voice, self.voices);
                }
                let copies = self.high_cut.run(sum, side);
                // Sent round again as they are on average, so however many there are it dies away.
                self.lines[side][self.write] = high + copies / self.voices * feedback;
                out[side] = low + high * dry + copies * together * wet;
            }
            buf.l[i] = out[0] as f32;
            buf.r[i] = out[1] as f32;
            self.write = (self.write + 1) % len;
            let rate = if synced { 1.0 / crate::model::beats_to_seconds(crate::model::note_value(param(params, c::DIVISION, 5.0) as f32, param(params, c::FEEL, 0.0) as f32).max(1e-3), ctx.tempo) } else { glide.at(c::RATE, i, 0.6) };
            self.phase = (self.phase + rate / sr).rem_euclid(1.0);
        }
        // Copies no longer sung start afresh when they are again.
        let sung = self.voices.ceil() as usize;
        for side in &mut self.was {
            side[sung..].fill(-1.0);
        }
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: 1.0, phase: self.phase as f32, ..Default::default() });
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::SLICE;
    use std::f64::consts::TAU;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut dev = crate::model::Device::create("Chorus", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            dev.params[*i].value = dev.params[*i].normalize(*v);
        }
        dev.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// `seconds` of `input` (both sides the same, from the time in seconds) through a chorus at `rate`.
    fn run(params: &[f32], rate: f32, seconds: f64, input: impl Fn(f64) -> f64) -> (Vec<f64>, Vec<f64>) {
        let mut fx = Chorus::new(rate as f64);
        let (mut l, mut r) = (Vec::new(), Vec::new());
        let blocks = (seconds * rate as f64 / SLICE as f64) as u64;
        for frame in 0..blocks {
            let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: frame * SLICE as u64, scale: 0, swing: Default::default(), oversample: 1, behind: 0.0 };
            let mut block = Block::default();
            for i in 0..SLICE {
                let x = input((frame as usize * SLICE + i) as f64 / rate as f64) as f32;
                (block.l[i], block.r[i]) = (x, x);
            }
            fx.process(&ctx, params, &mut block);
            l.extend(block.l.iter().map(|v| *v as f64));
            r.extend(block.r.iter().map(|v| *v as f64));
        }
        (l, r)
    }

    fn sine(freq: f64) -> impl Fn(f64) -> f64 {
        move |t| (TAU * freq * t).sin() * 0.5
    }

    fn rms(x: &[f64]) -> f64 {
        (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt()
    }

    /// How alike two signals are, from -1 to 1.
    fn correlation(a: &[f64], b: &[f64]) -> f64 {
        let ab: f64 = a.iter().zip(b).map(|(x, y)| x * y).sum();
        ab / (a.iter().map(|x| x * x).sum::<f64>() * b.iter().map(|y| y * y).sum::<f64>()).sqrt()
    }

    /// Below the Low Cut a sound comes out as loud as it went in at any Mix, the same both sides.
    #[test]
    fn the_bass_stays_where_it_was() {
        for mix in [0.0, 50.0, 100.0] {
            let (l, r) = run(&values(&[(c::MIX, mix), (c::DEPTH, 6.0)]), 48000.0, 2.0, sine(50.0));
            let (l, r) = (&l[48000..], &r[48000..]);
            assert!((rms(l) / (0.5 / 2f64.sqrt()) - 1.0).abs() < 0.03, "at {mix}% the bass is {}", rms(l));
            assert!(correlation(l, r) > 0.999, "at {mix}% the bass is {} alike either side", correlation(l, r));
        }
    }

    /// With nothing mixed in, what comes out is what went in, as loud at every frequency.
    #[test]
    fn dry_it_passes_everything() {
        for freq in [60.0, 150.0, 400.0, 2000.0, 9000.0] {
            let (l, _) = run(&values(&[(c::MIX, 0.0)]), 48000.0, 1.0, sine(freq));
            let level = rms(&l[24000..]) / (0.5 / 2f64.sqrt());
            assert!((level - 1.0).abs() < 0.02, "{freq} Hz comes out at {level}");
        }
    }

    /// Above the Low Cut the copies differ either side, so a sound in the middle widens; with no
    /// Spread they are the same.
    #[test]
    fn spread_widens_it() {
        let input = |t: f64| sine(440.0)(t) + sine(1250.0)(t) * 0.6 + sine(3100.0)(t) * 0.3;
        let (l, r) = run(&values(&[(c::MIX, 100.0), (c::SPREAD, 100.0)]), 48000.0, 3.0, input);
        let wide = correlation(&l[48000..], &r[48000..]);
        let (l, r) = run(&values(&[(c::MIX, 100.0), (c::SPREAD, 0.0)]), 48000.0, 3.0, input);
        let narrow = correlation(&l[48000..], &r[48000..]);
        assert!(wide < 0.6, "spread wide, the sides are {wide} alike");
        assert!(narrow > 0.999, "not spread, the sides are {narrow} alike");
    }

    /// The copies bend the pitch as their wave moves them, more the deeper, and come out about as
    /// loud as the sound however many there are.
    #[test]
    fn the_copies_move_and_keep_the_level() {
        let (still, _) = run(&values(&[(c::MIX, 100.0), (c::DEPTH, 0.0), (c::VOICES, 0.0)]), 48000.0, 2.0, sine(1000.0));
        let (moving, _) = run(&values(&[(c::MIX, 100.0), (c::DEPTH, 4.0), (c::VOICES, 0.0)]), 48000.0, 2.0, sine(1000.0));
        // A copy not moving is the sound, late: as loud all along.
        let windows = |x: &[f64]| x[48000..].chunks(480).map(rms).collect::<Vec<_>>();
        let spread = |w: &[f64]| w.iter().cloned().fold(0.0, f64::max) / w.iter().cloned().fold(f64::INFINITY, f64::min);
        assert!(spread(&windows(&still)) < 1.01);
        // A moving one, still as loud: it bends the pitch, it doesn't beat.
        assert!(spread(&windows(&moving)) < 1.05, "one copy moving varies {}", spread(&windows(&moving)));
        let changes = |x: &[f64]| x.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert_ne!(changes(&still[48000..]), 0);
        for voices in 0..4 {
            let input = |t: f64| sine(523.0)(t) + sine(1567.0)(t) * 0.5 + sine(4100.0)(t) * 0.25;
            let (l, _) = run(&values(&[(c::MIX, 100.0), (c::VOICES, voices as f32)]), 48000.0, 3.0, input);
            let (dry, _) = run(&values(&[(c::MIX, 0.0)]), 48000.0, 3.0, input);
            let ratio = 20.0 * (rms(&l[48000..]) / rms(&dry[48000..])).log10();
            assert!(ratio.abs() < 3.0, "{} copies come out {ratio:.1} dB from the sound", voices + 1);
        }
    }

    /// Going from one count of copies to another, they fade in or out and slide round to their
    /// new places: no jump.
    #[test]
    fn more_copies_join_smoothly() {
        let mut fx = Chorus::new(48000.0);
        let mut out = Vec::new();
        for frame in 0..400u64 {
            let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: frame * SLICE as u64, scale: 0, swing: Default::default(), oversample: 1, behind: 0.0 };
            let mut block = Block::default();
            for i in 0..SLICE {
                let x = sine(300.0)((frame as usize * SLICE + i) as f64 / 48000.0) as f32;
                (block.l[i], block.r[i]) = (x, x);
            }
            // One copy, then four, then two.
            let voices = match frame { 0..150 => 0.0, 150..280 => 3.0, _ => 1.0 };
            fx.process(&ctx, &values(&[(c::MIX, 100.0), (c::VOICES, voices)]), &mut block);
            out.extend(block.l.iter().map(|v| *v as f64));
        }
        // The steepest the output moves from one sample to the next, against a 300 Hz sine's.
        let steepest = out[2000..].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f64::max);
        let sine_steepest = TAU * 300.0 / 48000.0 * 0.5;
        assert!(steepest < sine_steepest * 2.0, "{steepest} against {sine_steepest}");
    }

    /// The chorus at 96 kHz is the chorus at 48: as late, moving as fast.
    #[test]
    fn any_rate_is_the_same_chorus() {
        let params = values(&[(c::MIX, 100.0), (c::VOICES, 0.0), (c::DEPTH, 3.0), (c::RATE, 1.0)]);
        let (a, _) = run(&params, 48000.0, 2.0, sine(700.0));
        let (b, _) = run(&params, 96000.0, 2.0, sine(700.0));
        let b: Vec<f64> = b.iter().step_by(2).copied().collect();
        let n = a.len().min(b.len());
        assert!(correlation(&a[48000..n], &b[48000..n]) > 0.99, "{}", correlation(&a[48000..n], &b[48000..n]));
    }

    /// Every preset keeps a sound about as loud as it was, the bass where it was.
    #[test]
    fn the_presets_keep_the_level() {
        let presets = crate::presets::built_in("Chorus");
        assert!(presets.len() >= 7, "{}", presets.len());
        let input = |t: f64| sine(110.0)(t) * 0.5 + sine(523.0)(t) + sine(1567.0)(t) * 0.5 + sine(4100.0)(t) * 0.25;
        let (dry, _) = run(&values(&[(c::MIX, 0.0)]), 48000.0, 3.0, input);
        for preset in presets {
            let mut device = crate::model::Device::create("Chorus", crate::model::Uid(1)).unwrap();
            preset.apply(&mut device);
            let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            let (l, r) = run(&params, 48000.0, 3.0, input);
            for side in [&l, &r] {
                let ratio = 20.0 * (rms(&side[48000..]) / rms(&dry[48000..])).log10();
                assert!(ratio.abs() < 3.0, "{} comes out {ratio:.1} dB from the sound", preset.name);
            }
        }
    }

    /// However far the Delay and Depth go, and however fast, what comes out stays a sound.
    #[test]
    fn extremes_stay_sound() {
        let params = values(&[(c::MIX, 100.0), (c::VOICES, 3.0), (c::DEPTH, 12.0), (c::DELAY, 1.0), (c::RATE, 8.0), (c::FEEDBACK, 90.0), (c::HIGH_CUT, 20000.0), (c::LOW_CUT, 20.0)]);
        let noise = |t: f64| ((t * 48000.0 * 12.9898).sin() * 43758.5453).fract() - 0.5;
        let (l, r) = run(&params, 48000.0, 2.0, noise);
        assert!(l.iter().chain(&r).all(|v| v.is_finite() && v.abs() < 4.0), "{}", l.iter().chain(&r).fold(0.0f64, |m, v| m.max(v.abs())));
    }
}
