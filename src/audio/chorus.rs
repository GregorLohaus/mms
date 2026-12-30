//! The Chorus: copies of the sound sung with it. Each copy reads a delay line as late as a slow wave
//! moves it around the Delay, by up to the Depth either way, read between the line's samples as
//! clips are read so a copy keeps its top end however it moves. The copies sit a little apart round
//! the Delay, so they never all sound as one. Each side has its own, the right's moved round the
//! wave from the left's by the Spread, so they differ and the sound widens. What is below the Low
//! Cut is kept out of the copies; the sound itself is turned down for them above it only, by a
//! shelf, so its lows come out as they went in, and on time. The High Cut softens the copies and
//! Feedback sends them round again.

use std::f64::consts::{FRAC_PI_2, PI};

use super::dsp::{Biquad, Block, Context, Effect, Glides, param, peak};
use super::fm::sine;
use crate::model::chorus as c;

/// How long a change of the Delay, Depth, Spread or Shape takes to get most of the way, in seconds:
/// a jump would bend the pitch, or click.
const SETTLE: f64 = 0.03;
/// The same for a change of the Mix: how much is taken of what the shelf's halves give rises
/// steeply from nothing, and would step within a sample.
const SETTLE_MIX: f64 = 0.005;
/// How many samples the read reaches either side of where it is, for each it moves a sample.
const REACH: f64 = 16.0;
/// The poles of a fourth-order Butterworth filter, as the middle term of each half's s² + a s + 1.
const BUTTERWORTH: [f64; 2] = [0.765_366_864_730_179_5, 1.847_759_065_022_573_5];
const FOLDS_UNHEARD: f64 = 1.02;

fn wave(phase: f64, shape: usize) -> f64 {
    use crate::model::lfo::Wave;
    match c::WAVES[shape.min(c::WAVES.len() - 1)] {
        Wave::Sine => sine(phase),
        Wave::Ensemble => (sine(phase) + sine(phase * 11.0) * 0.12) / 1.12,
        other => other.at(phase, [0.0; 2]),
    }
}

/// Half of a fourth-order filter: a state-variable section (Zavalishin's), which gives what is
/// above and around its frequency from what goes in. What it holds doesn't depend on how much of
/// each is taken, so that can move without a click.
#[derive(Clone, Copy, Default)]
struct Section {
    state: [f64; 2],
}

impl Section {
    /// What of `x` is above and around the frequency `g` is the tangent of, with `a` its middle term.
    fn run(&mut self, x: f64, g: f64, a: f64) -> [f64; 2] {
        let high = (x - (g + a) * self.state[0] - self.state[1]) / (1.0 + g * (g + a));
        let band = self.state[0] + g * high;
        let low = self.state[1] + g * band;
        self.state = [band + g * high, low + g * band];
        [high, band]
    }
}

pub struct Chorus {
    rate: f64,
    lines: [Vec<f64>; 2],
    write: usize,
    /// Where the wave is, from 0 to 1.
    phase: f64,
    /// How far the phase goes in a sample.
    pace: f64,
    /// The Delay and Depth as they settle, in milliseconds, how many copies there are, the Spread
    /// (0 to 1) and how much of each shape the wave has. The Delay is negative before the first block.
    delay: f64,
    depth: f64,
    voices: f64,
    spread: f64,
    shapes: [f64; c::SHAPES.len()],
    /// The Mix as it settles: how much is taken off what each half of the shelf gives above and
    /// around the Low Cut, and how loud the copies are.
    shelf: [f64; 2],
    wet: f64,
    /// How late each copy was a sample ago, so a read knows how fast it moves.
    was: [[f64; c::MOST]; 2],
    /// Each side's sound at the Low Cut: the half both the sound itself and the copies go through,
    /// then the other half for each.
    halves: [[Section; 3]; 2],
    /// Where the Low Cut is, as the tangent the halves run at.
    low_cut: f64,
    high_cut: Biquad,
    /// The Low Cut and High Cut the filters are set for; NaN before they are.
    cuts: [f64; 2],
    glides: Glides,
    last: Option<super::Probe>,
}

impl Chorus {
    pub fn new(rate: f64) -> Self {
        // A power of two, so a place in the line is found by masking.
        let len = ((rate * c::LATEST_MS / 1000.0) as usize + 128).next_power_of_two();
        Self {
            rate,
            lines: [vec![0.0; len + super::stretch::WINDOW], vec![0.0; len + super::stretch::WINDOW]],
            write: 0,
            phase: 0.0,
            pace: 0.0,
            delay: -1.0,
            depth: 0.0,
            voices: 1.0,
            spread: 0.0,
            shapes: [0.0; c::SHAPES.len()],
            shelf: [0.0; 2],
            wet: 0.0,
            was: [[-1.0; c::MOST]; 2],
            halves: [[Section::default(); 3]; 2],
            low_cut: 0.0,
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
        if cuts[0] != self.cuts[0] {
            self.low_cut = (PI * cuts[0].clamp(10.0, self.rate * 0.45) / self.rate).tan();
        }
        if cuts[1] != self.cuts[1] {
            self.high_cut.lowpass(cuts[1], self.rate);
        }
        self.cuts = cuts;
    }

    /// `x` on `side` turned down above the Low Cut by the shelf, and what the copies get of it.
    fn split(&mut self, x: f64, side: usize) -> [f64; 2] {
        let ([a, b], g, [high, band]) = (BUTTERWORTH, self.low_cut, self.shelf);
        let [shared, own, copied] = &mut self.halves[side];
        let [above, around] = shared.run(x, g, a);
        let half = x - above * high - around * a * band;
        let [own_above, own_around] = own.run(half, g, b);
        [half - own_above * high - own_around * b * band, copied.run(above, g, b)[0]]
    }
}

/// What the shelf takes off above and around the Low Cut at a Mix (0 to 1), and how loud the copies
/// are.
///
/// What the sound loses there is what the copies bring: x times the Low Cut, the shelf's power with
/// `dry` left above it is (1 + dry² x⁸) / (1 + x⁸) and what the copies get x⁸ / (1 + x⁸), so with
/// them √(1 - dry²) loud the two together are 1 at any frequency and Mix. At no Mix nothing is taken
/// off, and the sound comes out as it went in.
fn mixed(mix: f64) -> ([f64; 2], f64) {
    let (wet, dry) = (mix.clamp(0.0, 1.0) * FRAC_PI_2).sin_cos();
    let root = dry.max(0.0).sqrt();
    ([1.0 - root, 1.0 - root.sqrt()], wet)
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
        let share = |s: usize| if s == shape { 1.0 } else { 0.0 };
        if self.delay < 0.0 {
            (self.delay, self.depth, self.voices) = (param(params, c::DELAY, 9.0), param(params, c::DEPTH, 2.5), voices);
            (self.spread, self.shapes) = (param(params, c::SPREAD, 100.0) / 100.0, std::array::from_fn(share));
            (self.shelf, self.wet) = mixed(param(params, c::MIX, 50.0) / 100.0);
        }
        let [settle, settle_mix] = [SETTLE, SETTLE_MIX].map(|t| 1.0 - (-1.0 / (t * sr)).exp());
        let len = self.lines[0].len() - super::stretch::WINDOW;
        let mix_moves = glide.moved([c::MIX]);
        let steady_mix = mixed(glide.at(c::MIX, 0, 50.0) / 100.0);
        let synced_rate = synced.then(|| 1.0 / crate::model::beats_to_seconds(crate::model::note_value(param(params, c::DIVISION, 5.0) as f32, param(params, c::FEEL, 0.0) as f32).max(1e-3), ctx.tempo));
        for i in 0..ctx.len {
            if i % 16 == 0 {
                let end = (i + 16).min(ctx.len) - 1;
                self.tune([glide.at(c::LOW_CUT, end, 150.0), glide.at(c::HIGH_CUT, end, 12000.0)]);
            }
            self.delay += (glide.at(c::DELAY, i, 9.0) - self.delay) * settle;
            self.depth += (glide.at(c::DEPTH, i, 2.5) - self.depth) * settle;
            self.voices += (voices - self.voices) * settle;
            self.spread += ((glide.at(c::SPREAD, i, 100.0) / 100.0).clamp(0.0, 1.0) - self.spread) * settle;
            for (s, has) in self.shapes.iter_mut().enumerate() {
                *has += (share(s) - *has) * settle;
            }
            // Each copy as loud as the others; together, as loud as one where they differ.
            let together = 1.0 / self.voices.sqrt();
            let sung = self.voices.ceil() as usize;
            let feedback = (glide.at(c::FEEDBACK, i, 0.0) / 100.0).clamp(0.0, 0.9);
            let (shelf, wet) = if mix_moves { mixed(glide.at(c::MIX, i, 50.0) / 100.0) } else { steady_mix };
            for (at, to) in self.shelf.iter_mut().zip(shelf) {
                *at += (to - *at) * settle_mix;
            }
            self.wet += (wet - self.wet) * settle_mix;
            // Sent round again, the copies hold more of themselves: as loud as without, overall.
            let wet = self.wet * (1.0 - feedback * feedback).sqrt();
            let mut out = [0.0; 2];
            for (side, x) in [buf.l[i] as f64, buf.r[i] as f64].into_iter().enumerate() {
                let [dry, high] = self.split(x, side);
                let mut sum = 0.0;
                let apart = 1.0 / self.voices.max(1.0);
                let turned = self.phase + side as f64 * self.spread * 0.5 * apart;
                for voice in 0..sung {
                    let at = turned + voice as f64 * apart;
                    let at = at - at.floor();
                    // Going from one shape to another, a share of each.
                    let at = self.shapes.iter().enumerate().filter(|(_, has)| **has > 1e-6).map(|(s, has)| wave(at, s) * has).sum();
                    let late = (c::late(self.delay, self.depth, voice, at) * ms).max(REACH + 1.0);
                    let was = &mut self.was[side][voice];
                    let speed = if *was < 0.0 { 1.0 } else { (1.0 - (late - *was)).abs() };
                    *was = late;
                    let line = &self.lines[side];
                    let read = self.write as f64 - late + len as f64;
                    // Moving fast the read reaches further, but not past what there is yet.
                    let speed = speed.min((late - 1.0) / REACH);
                    let heard = if speed < FOLDS_UNHEARD {
                        let i = read as usize;
                        let frac = read - i as f64;
                        if frac < 1e-9 {
                            line[i & (len - 1)]
                        } else {
                            let start = (i + 1 + len - super::stretch::WINDOW / 2) & (len - 1);
                            super::stretch::sinc_window(line[start..start + super::stretch::WINDOW].try_into().unwrap(), frac)
                        }
                    } else {
                        super::stretch::sinc(read, speed, |k| [line[k as usize & (len - 1)]])[0]
                    };
                    sum += heard * c::heard(voice, self.voices);
                }
                let copies = self.high_cut.run(sum, side);
                // Sent round again as they are on average, so however many there are it dies away.
                let fed = high + copies / self.voices * feedback;
                self.lines[side][self.write] = fed;
                if self.write < super::stretch::WINDOW {
                    self.lines[side][len + self.write] = fed;
                }
                out[side] = dry + copies * together * wet;
            }
            buf.l[i] = out[0] as f32;
            buf.r[i] = out[1] as f32;
            self.write = (self.write + 1) & (len - 1);
            let rate = synced_rate.unwrap_or_else(|| glide.at(c::RATE, i, 0.6));
            self.pace = rate / sr;
            let phase = self.phase + self.pace;
            self.phase = phase - phase.floor();
        }
        // Copies no longer sung start afresh when they are again.
        let sung = self.voices.ceil() as usize;
        for side in &mut self.was {
            side[sung..].fill(-1.0);
        }
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: 1.0, phase: self.phase as f32, ..Default::default() });
    }

    fn rests(&self, _ctx: &Context, params: &[f32], _samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>]) -> Option<super::rest::After> {
        Some(super::rest::After::echoes(0.055, (param(params, c::FEEDBACK, 0.0) / 100.0).abs().min(0.98)))
    }

    fn rested(&mut self, samples: u32) {
        self.phase = (self.phase + self.pace * samples as f64).rem_euclid(1.0);
        self.was = [[-1.0; c::MOST]; 2];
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
        run_moving(|_| params, rate, seconds, input)
    }

    /// The same with the parameters each block has.
    fn run_moving<'a>(params: impl Fn(u64) -> &'a [f32], rate: f32, seconds: f64, input: impl Fn(f64) -> f64) -> (Vec<f64>, Vec<f64>) {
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
            fx.process(&ctx, params(frame), &mut block);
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

    /// With nothing mixed in, what comes out is what went in. A crossover's two halves added up again
    /// turned its phase: a kick came out 3.4 ms late in the lows, and what it differed by from the
    /// one that went in was 3 dB louder than it.
    #[test]
    fn dry_it_is_untouched() {
        let kick = |t: f64| {
            let t = t % 0.5;
            (TAU * (48.0 * t - 3.6 * (-t / 0.02).exp())).sin() * (-t / 0.12).exp() * 0.7
        };
        let (l, r) = run(&values(&[(c::MIX, 0.0)]), 48000.0, 2.0, kick);
        for (i, (l, r)) in l.iter().zip(&r).enumerate() {
            let x = kick(i as f64 / 48000.0);
            assert!((l - x).abs() < 1e-6 && (r - x).abs() < 1e-6, "sample {i}: {l} and {r} for {x}");
        }
    }

    /// With the copies in, the bass still comes out on time: at the usual settings it was 3.2 ms
    /// late, behind the click of a kick.
    #[test]
    fn the_bass_is_on_time() {
        let (l, _) = run(&values(&[]), 48000.0, 2.0, sine(50.0));
        let (mut a, mut b) = (0.0, 0.0);
        for (i, y) in l.iter().enumerate().skip(48000) {
            let t = TAU * 50.0 * i as f64 / 48000.0;
            (a, b) = (a + y * t.sin(), b + y * t.cos());
        }
        let late = -b.atan2(a) / (TAU * 50.0) * 1000.0;
        assert!(late.abs() < 0.4, "the bass comes out {late:.2} ms late");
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

    /// Copies not moving, or hardly, are as loud together as one: four came out 3.4 dB up, all of them
    /// equally late.
    #[test]
    fn still_copies_are_no_louder() {
        let noise = |t: f64| ((t * 48000.0 * 12.9898).sin() * 43758.5453).rem_euclid(1.0) * 0.3 - 0.15;
        let level = |voices: usize, depth: f32| rms(&run(&values(&[(c::MIX, 100.0), (c::VOICES, voices as f32), (c::DEPTH, depth), (c::HIGH_CUT, 20000.0)]), 48000.0, 3.0, noise).0[48000..]);
        for depth in [0.0, 0.1, 0.3] {
            for voices in 1..c::MOST {
                let over = 20.0 * (level(voices, depth) / level(0, depth)).log10();
                assert!(over.abs() < 1.0, "{} copies {depth} ms deep are {over:.1} dB over one", voices + 1);
            }
        }
    }

    /// A held note doesn't swell the same way over and over: with every copy round the same Delay
    /// it did each time one came where the next had been, the swells wholly alike (1.00).
    #[test]
    fn swells_dont_repeat() {
        let input = |t: f64| (1..30).map(|k| sine(220.0 * k as f64)(t) / k as f64).sum::<f64>() * 0.4;
        for voices in 2..=c::MOST {
            let rate = 0.5;
            let (l, _) = run(&values(&[(c::MIX, 100.0), (c::VOICES, voices as f32 - 1.0), (c::RATE, rate), (c::DEPTH, 3.5), (c::DELAY, 18.0)]), 48000.0, 9.0, input);
            let levels: Vec<f64> = l[48000..].chunks_exact(240).map(|w| rms(w).log10()).collect();
            let mean = levels.iter().sum::<f64>() / levels.len() as f64;
            let levels: Vec<f64> = levels.iter().map(|v| v - mean).collect();
            let later = (200.0 / rate as f64 / voices as f64).round() as usize;
            let alike = correlation(&levels[..levels.len() - later], &levels[later..]);
            assert!(alike < 0.8, "{voices} copies' swells are {alike:.2} alike");
        }
    }

    /// However deep, a copy swings all the way: a Depth past the Delay held it at its soonest,
    /// unbent, for 41% of every turn.
    #[test]
    fn a_deep_wave_never_stands_still() {
        for shape in 0..c::SHAPES.len() {
            for (delay, depth) in [(3.0, 6.0), (1.0, 12.0), (2.5, 2.0), (40.0, 12.0)] {
                for voice in 0..c::MOST {
                    let late: Vec<f64> = (0..=1000).map(|i| c::late(delay, depth, voice, c::wave(i as f64 / 1000.0, shape))).collect();
                    let still = late.windows(2).filter(|w| w[0] == w[1]).count();
                    assert!(still < 5, "at {delay} ms, {depth} deep, copy {voice} stands still for {still} thousandths of a turn");
                    let (least, most) = late.iter().fold((f64::INFINITY, 0.0f64), |(a, b), v| (a.min(*v), b.max(*v)));
                    assert!(least >= c::SOONEST_MS && most < c::LATEST_MS, "{least} to {most} ms");
                }
            }
        }
    }

    /// The nearest copy is where it should be at any sample rate, and reads nothing that isn't there
    /// yet: a click comes back once, half a millisecond on.
    #[test]
    fn the_nearest_copy_is_whole() {
        for rate in [44100.0, 48000.0, 96000.0] {
            // A tenth of a second in, the wave is three quarters round, at its lowest.
            let at = (rate as f64 * 0.1).round();
            let click = |t: f64| if (t * rate as f64).round() == at { 1.0 } else { 0.0 };
            let (l, _) = run(&values(&[(c::MIX, 100.0), (c::VOICES, 0.0), (c::DELAY, 1.0), (c::DEPTH, 0.5), (c::RATE, 7.5), (c::HIGH_CUT, 20000.0), (c::LOW_CUT, 20.0)]), rate, 1.0, click);
            let top = (0..l.len()).max_by(|a, b| l[*a].abs().total_cmp(&l[*b].abs())).unwrap();
            let late = (top as f64 - at) / rate as f64 * 1000.0;
            assert!((late - 0.5).abs() < 0.04, "at {rate} the click comes back after {late:.2} ms");
            // From one sample to the next, so what the Low Cut leaves of the click below 20 Hz isn't in it.
            let moves: Vec<f64> = l.windows(2).map(|w| w[1] - w[0]).collect();
            let rest: f64 = moves[..at as usize - 1].iter().chain(&moves[top + 400..]).map(|v| v * v).sum();
            assert!(rest < 1e-6, "at {rate} there is {rest} besides");
        }
    }

    /// The Ensemble's fast sine bends the pitch about as much as its slow one: a tone's copy wavers
    /// 11 times a turn, which a plain sine's doesn't.
    #[test]
    fn the_ensemble_shimmers() {
        let speed = |shape: usize, turns: f64| {
            let (mut a, mut b) = (0.0, 0.0);
            for i in 0..4000 {
                let at = i as f64 / 4000.0;
                let bend = (c::wave(at + 1e-4, shape) - c::wave(at, shape)) / 1e-4;
                (a, b) = (a + bend * (TAU * turns * at).cos() / 2000.0, b + bend * (TAU * turns * at).sin() / 2000.0);
            }
            a.hypot(b)
        };
        let (slow, fast) = (speed(c::ENSEMBLE, 1.0), speed(c::ENSEMBLE, 11.0));
        assert!((0.7..2.0).contains(&(fast / slow)), "the fast bends {fast:.2}, the slow {slow:.2}");
        assert!(speed(0, 11.0) < 1e-3);
        // Its copies are as evenly spread round the fast one as round the slow.
        for voices in 2..=c::MOST {
            let sum: f64 = (0..voices).map(|v| c::wave(0.07 + v as f64 / voices as f64, c::ENSEMBLE)).sum();
            assert!(sum.abs() < 1e-9, "{voices} copies together are {sum} off the middle");
        }
    }

    /// Choosing another shape or jumping the Spread or Mix moves the copies there, without a click:
    /// the first two came out 20 and 25 times as steep as the sound.
    #[test]
    fn turned_at_once_it_doesnt_click() {
        let sine_steepest = TAU * 300.0 / 48000.0 * 0.5;
        for (index, from, to) in [(c::SHAPE, 0.0, c::TRIANGLE as f32), (c::SHAPE, c::ENSEMBLE as f32, 0.0), (c::SPREAD, 0.0, 100.0), (c::MIX, 0.0, 100.0), (c::MIX, 100.0, 0.0)] {
            let at = |v: f32| values(&[(c::MIX, 100.0), (c::VOICES, 0.0), (c::DEPTH, 12.0), (c::DELAY, 15.0), (index, v)]);
            let (before, after) = (at(from), at(to));
            for block in [500, 560, 620] {
                let (l, r) = run_moving(|b| if b < block { &before } else { &after }, 48000.0, 1.2, sine(300.0));
                let steepest = l[9600..].windows(2).chain(r[9600..].windows(2)).map(|w| (w[1] - w[0]).abs()).fold(0.0, f64::max);
                assert!(steepest < sine_steepest * 3.0, "parameter {index} from {from} to {to}: {:.1} times as steep as the sound", steepest / sine_steepest);
            }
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

    /// Every preset keeps a sound about as loud as it was.
    #[test]
    fn the_presets_keep_the_level() {
        let presets = crate::presets::built_in("Chorus");
        assert!(presets.len() >= 10, "{}", presets.len());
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
