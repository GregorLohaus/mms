//! The Phaser: the sound added to itself after a chain of allpass stages (see `model::phaser`), a
//! chain on each side, their frequencies swept by an LFO.
//!
//! The chain isn't run stage by stage. A chain of `n` stages turns the sound as
//! (1 − Z(s)) / (1 + Z(s)) does, Z lossless: `n` / 2 resonators in a row, one at each notch, where
//! Z is without end and the chain turns the sound over. So each notch is a resonator tuned to where
//! it belongs, there exactly at any sample rate, and the peaks between them follow from how strong
//! each one is. (Stages made digital one by one, each right at its own frequency, had a 4-stage
//! notch meant for 9.7 kHz at 8.6 kHz at 44.1 kHz and at 9.4 kHz at 96.) All of them take one
//! current, the input less what they hold against it, found at once with the loops through all of
//! them solved. The dry sound and the chain's added up are twice that current.
//!
//! Sending what comes out through the chain again, `f` of it, without a sample's delay, comes to
//! the same as resonators (1 + f) / (1 − f) times as strong: still lossless, so the chain neither
//! runs away nor gives more than it is given, whatever the Feedback and however it is swept.
//!
//! What a resonator holds is kept as it is retuned, as a stage's capacitor keeps its charge, so a
//! sweep makes no noise of its own.

use std::f64::consts::PI;

use super::dsp::{Block, Context, Effect, Glides, Ramp, STRETCH, param, peak};
use super::lfo::{Lfo, Rate};
use crate::model::phaser as p;

const NOTCHES: usize = p::MOST / 2;
/// How long a change of a setting takes to get most of the way, in seconds: a knob dragged moves
/// in steps, one a frame of the screen.
const SETTLE: f64 = 0.03;
/// The same for where the wave takes the sweep, so one that jumps doesn't click.
const JUMP: f64 = 0.004;
/// How long another number of stages takes to fade in, in seconds.
const SWITCH: f64 = 0.02;
/// Up to where a notch is where it belongs, in cycles a sample, and what those above it are
/// squeezed under.
const TOP: [f64; 2] = [0.4, 0.4995];
/// How much of what it holds a resonator squeezed all the way to the top loses a sample: hardly
/// any current goes through it, so it would ring on.
const TOP_LOSS: f64 = 0.02;

/// How far a character's stages are pulled off their frequency by the sound going through them, as
/// a share of it at full scale: as a pedal's transistors are, and more a lamp's stages, whose
/// second harmonics it adds.
fn lean(character: usize) -> f64 {
    match character {
        p::PEDAL => 0.04,
        p::LAMP => 0.06,
        _ => 0.0,
    }
}

/// The leaning over which all of the offset it makes is taken out, less of it below so none steps
/// in, and under which frequency, in Hz.
const LEAST_LEAN: f64 = 0.01;
const BLOCKED: f64 = 2.0;

/// Where a notch meant for `x` cycles a sample is put.
fn under_top(x: f64) -> f64 {
    let [from, to] = TOP;
    if x <= from { x } else { to - (to - from).powi(2) / (x + to - 2.0 * from) }
}

/// How strongly the resonators act for `feedback` of what comes out sent through again.
fn strength(feedback: f64) -> f64 {
    let feedback = feedback.clamp(-p::MOST_FEEDBACK, p::MOST_FEEDBACK);
    (1.0 + feedback) / (1.0 - feedback)
}

/// How much of the sound and how much of the current through the resonators come out at a `mix`
/// (0 to 1), as loud with `feedback` as without where a sound is spread evenly over the notches:
/// the peaks standing out, what is between them falls.
fn mixed(mix: f64, feedback: f64) -> [f64; 2] {
    let mix = mix.clamp(0.0, 1.0);
    let lost = 2.0 * mix * (1.0 - mix);
    let gain = ((1.0 - lost) / (1.0 - lost * (1.0 + feedback.clamp(0.0, p::MOST_FEEDBACK)))).sqrt();
    [(1.0 - 2.0 * mix) * gain, 2.0 * mix * gain]
}

/// A resonator: the tangent it runs at, and how much of the current it takes.
#[derive(Clone, Copy, Default)]
struct Tuned {
    g: f64,
    q: f64,
    /// How much of what it holds it keeps a sample.
    keeps: f64,
}

/// Where the notches and peaks are about the sweep, for a number of stages and their spacing.
#[derive(Clone, Copy)]
struct Shape {
    stages: usize,
    spacing: f64,
    places: [f64; p::MOST - 1],
    /// How fast Z rises from 0 Hz.
    slope: f64,
}

impl Shape {
    fn new(stages: usize, spacing: f64) -> Self {
        let mut shape = Self { stages, spacing, places: p::places(stages, spacing), slope: 1.0 };
        // Halfway from the middle to the next of them the sound is turned by a quarter turn past a
        // whole or half one, where Z is 1 or -1.
        let between = (PI * (stages + 1) as f64 / (4 * stages) as f64).tan().powf(spacing);
        shape.slope = 1.0 / shape.rise(between).abs();
        shape
    }

    /// Z at `at` times the sweep's frequency, over j, as an analog chain has it.
    fn rise(&self, at: f64) -> f64 {
        let part = |place: f64| 1.0 - (at / place).powi(2);
        self.places[..self.stages - 1].iter().enumerate().fold(self.slope * at, |z, (j, place)| if j % 2 == 0 { z / part(*place) } else { z * part(*place) })
    }

    /// The resonators with the sweep at `centre` (in cycles a sample), `strength` times as strong:
    /// with both the notches and the peaks where they belong, and Z rising from 0 Hz as it should.
    fn tuned(&self, centre: f64, strength: f64) -> [Tuned; NOTCHES] {
        let at = self.places.map(|place| under_top(centre * place));
        let squares = at.map(|x| (PI * x).tan().powi(2));
        let count = self.stages / 2;
        let notches = || (0..count).map(|k| squares[2 * k]);
        let peaks = || (0..count - 1).map(|k| squares[2 * k + 1]);
        let level = notches().product::<f64>() / peaks().product::<f64>() * self.slope * strength / (PI * centre);
        std::array::from_fn(|k| {
            if k >= count {
                return Tuned::default();
            }
            let own = squares[2 * k];
            let others: f64 = notches().enumerate().filter(|(m, _)| *m != k).map(|(_, n)| n - own).product();
            let g = own.sqrt();
            let squeezed = ((at[2 * k] - TOP[0]) / (TOP[1] - TOP[0])).max(0.0);
            Tuned { g, q: level * peaks().map(|n| n - own).product::<f64>() / others / g, keeps: 1.0 - TOP_LOSS * squeezed }
        })
    }
}

#[derive(Clone, Copy, Default)]
struct Resonator {
    g: Ramp,
    q: Ramp,
    keeps: f64,
    held: [f64; 2],
}

/// One side's resonators, what came out of the chain last, and the offset leaning leaves in it.
#[derive(Clone, Copy, Default)]
struct Side {
    resonators: [Resonator; NOTCHES],
    out: f64,
    offset: f64,
}

impl Side {
    fn aim(&mut self, tuned: [Tuned; NOTCHES], samples: Option<usize>) {
        for (r, to) in self.resonators.iter_mut().zip(tuned) {
            r.g.aim(to.g, samples);
            r.q.aim(to.q, samples);
            r.keeps = to.keeps;
        }
    }

    /// The current `x` drives through the first `count` resonators: half of it and what the chain
    /// makes of it, added up. `lean` pulls their frequency, and `blocks` is how much of an offset it
    /// takes out a sample.
    fn run(&mut self, x: f64, count: usize, lean: f64, blocks: f64) -> f64 {
        let off = 1.0 + (self.out * lean).clamp(-0.5, 0.5);
        let mut taken = [[0.0; 4]; NOTCHES];
        let (mut against, mut load) = (0.0, 1.0);
        for (r, t) in self.resonators[..count].iter_mut().zip(&mut taken) {
            let (g, q) = (r.g.next() * off, r.q.next());
            let part = 1.0 / (1.0 + g * g);
            *t = [g, q, (r.held[0] - g * r.held[1]) * part, q * g * part];
            against += t[2];
            load += t[3];
        }
        let current = (x - against) / load;
        for (r, [g, q, held, takes]) in self.resonators[..count].iter_mut().zip(taken) {
            let band = held + takes * current;
            let low = r.held[1] + g * band;
            let high = q * current - low;
            r.held = [(band + g * high) * r.keeps, (low + g * band) * r.keeps];
        }
        self.out = 2.0 * current - x;
        if lean <= 0.0 {
            return current;
        }
        // At 0 Hz the resonators hold nothing against it: what they do there is an offset, taken
        // out as a pedal's capacitors do.
        self.offset += (current - x - self.offset) * blocks;
        current - self.offset * (lean / LEAST_LEAN).min(1.0)
    }
}

#[derive(Clone, Copy)]
struct Chain {
    shape: Shape,
    sides: [Side; 2],
}

/// The settings as they settle.
#[derive(Clone, Copy)]
struct Settings {
    /// The Centre, in octaves above 1 Hz, and the Depth.
    centre: f64,
    depth: f64,
    spacing: f64,
    spread: f64,
    feedback: f64,
    mix: f64,
    lean: f64,
}

impl Settings {
    /// Goes `share` of the way to `to`.
    fn settle(&mut self, to: &Self, share: f64) {
        for (at, to) in [(&mut self.centre, to.centre), (&mut self.depth, to.depth), (&mut self.spacing, to.spacing), (&mut self.spread, to.spread), (&mut self.feedback, to.feedback), (&mut self.mix, to.mix), (&mut self.lean, to.lean)] {
            *at += (to - *at) * share;
            if (to - *at).abs() < 1e-9 {
                *at = to;
            }
        }
    }
}

pub struct Phaser {
    rate: f64,
    lfo: Lfo,
    chain: Chain,
    /// The chain before another number of stages was picked, and how much of it is left.
    leaving: Option<(Chain, f64)>,
    settings: Option<Settings>,
    /// How far from the Centre each side is swept, in octaves.
    swept: [f64; 2],
    /// How much of the sound and of the current come out.
    mix: [Ramp; 2],
    /// Samples until the sweep is worked out again.
    left: usize,
    /// How many samples late what comes in is.
    late: f64,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Phaser {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            lfo: Lfo::default(),
            chain: Chain { shape: Shape::new(2, 1.0), sides: [Side::default(); 2] },
            leaving: None,
            settings: None,
            swept: [0.0; 2],
            mix: [Ramp::default(); 2],
            left: 0,
            late: 0.0,
            glides: Glides::new(),
            last: None,
        }
    }

    /// How much of the way there `samples` take what settles in `seconds`.
    fn settle(&self, seconds: f64, samples: usize) -> f64 {
        1.0 - (-(samples as f64) / (seconds * self.rate)).exp()
    }
}

impl Effect for Phaser {
    fn comes_late(&mut self, samples: u32) {
        self.late = samples as f64;
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let input = peak(buf, ctx.len);
        let glide = self.glides.begin(params, ctx.len);
        let stages = p::stages(param(params, p::STAGES, 2.0));
        let character = param(params, p::CHARACTER, 0.0).round() as usize;
        let blocks = 2.0 * PI * BLOCKED / self.rate;
        let wave = p::WAVES[(param(params, p::WAVE, 0.0).round() as usize).min(p::WAVES.len() - 1)];
        for i in 0..ctx.len {
            if self.left == 0 {
                // To the next frame that is a multiple of `STRETCH`, however the blocks fall.
                self.left = STRETCH - ((ctx.frame + i as u64) % STRETCH as u64) as usize;
                let end = i + self.left - 1;
                let now = |index: usize, fallback: f64| glide.at(index, end.min(ctx.len - 1), fallback);
                let to = Settings {
                    centre: now(p::CENTRE, 900.0).max(1.0).log2(),
                    depth: now(p::DEPTH, 1.5),
                    spacing: p::spacing(stages, character, now(p::STAGE_SPREAD, 0.0) / 100.0),
                    spread: now(p::SPREAD, 30.0) / 100.0,
                    feedback: now(p::FEEDBACK, 40.0) / 100.0,
                    mix: now(p::MIX, 50.0) / 100.0,
                    lean: lean(character),
                };
                let first = self.settings.is_none();
                let share = self.settle(SETTLE, self.left);
                let settings = self.settings.get_or_insert(to);
                settings.settle(&to, share);
                if stages != self.chain.shape.stages && self.leaving.is_none() {
                    self.leaving = (!first).then_some((self.chain, 1.0));
                    self.chain = Chain { shape: Shape::new(stages, to.spacing), sides: [Side::default(); 2] };
                    settings.spacing = to.spacing;
                }
                let settings = *settings;
                if settings.spacing != self.chain.shape.spacing {
                    self.chain.shape = Shape::new(self.chain.shape.stages, settings.spacing);
                }
                self.lfo.place(ctx, end, self.late, Rate::of(now(p::SYNC, 0.0) >= 0.5, now(p::DIVISION, 2.0), now(p::FEEL, 0.0), now(p::RATE, 0.3)));
                let share = if first { 1.0 } else { self.settle(JUMP, self.left) };
                let strength = strength(settings.feedback);
                for side in 0..2 {
                    let offset = side as f64 * settings.spread * 0.5;
                    let at = self.lfo.at(wave, offset + p::ahead(character, self.lfo.phase() as f64 + offset));
                    self.swept[side] += (p::sweep(character, settings.depth, at) - self.swept[side]) * share;
                    let centre = 2f64.powf(settings.centre + self.swept[side]) / self.rate;
                    for chain in std::iter::once(&mut self.chain).chain(self.leaving.as_mut().map(|(chain, _)| chain)) {
                        let samples = (chain.sides[side].resonators[0].g.at > 0.0).then_some(self.left);
                        chain.sides[side].aim(chain.shape.tuned(centre, strength), samples);
                    }
                }
                for (at, to) in self.mix.iter_mut().zip(mixed(settings.mix, settings.feedback)) {
                    at.aim(to, (!first).then_some(self.left));
                }
            }
            self.left -= 1;
            let lean = self.settings.map_or(0.0, |s| s.lean);
            let [dry, wet] = [self.mix[0].next(), self.mix[1].next()];
            let x = [buf.l[i] as f64, buf.r[i] as f64];
            let mut current = [0, 1].map(|side| self.chain.sides[side].run(x[side], self.chain.shape.stages / 2, lean, blocks));
            if let Some((chain, still)) = &mut self.leaving {
                *still -= 1.0 / (SWITCH * self.rate);
                let share = still.max(0.0);
                let share = share * share * (3.0 - 2.0 * share);
                for side in 0..2 {
                    let was = chain.sides[side].run(x[side], chain.shape.stages / 2, lean, blocks);
                    current[side] += (was - current[side]) * share;
                }
                if *still <= 0.0 {
                    self.leaving = None;
                }
            }
            buf.l[i] = (x[0] * dry + current[0] * wet) as f32;
            buf.r[i] = (x[1] * dry + current[1] * wet) as f32;
        }
        let centre = self.settings.map_or(0.0, |s| s.centre);
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: 1.0, phase: self.lfo.phase(), swept: self.swept.map(|octaves| 2f64.powf(centre + octaves) as f32), ..Default::default() });
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }
}

/// What the Phaser does with its sweep held still, for its editor to draw: worked out as it plays.
pub struct Still {
    shape: Shape,
    feedback: f64,
    mix: f64,
}

impl Still {
    pub fn read(params: &[f32]) -> Self {
        let stages = p::stages(param(params, p::STAGES, 2.0));
        let character = param(params, p::CHARACTER, 0.0).round() as usize;
        Self {
            shape: Shape::new(stages, p::spacing(stages, character, param(params, p::STAGE_SPREAD, 0.0) / 100.0)),
            feedback: param(params, p::FEEDBACK, 40.0) / 100.0,
            mix: param(params, p::MIX, 50.0) / 100.0,
        }
    }

    /// Its gain in dB at each of `freqs`, swept to `centre` Hz, at the rate it runs at.
    pub fn curve(&self, centre: f32, freqs: &[f32], rate: f32) -> Vec<f32> {
        let tuned = self.shape.tuned(centre as f64 / rate as f64, strength(self.feedback));
        let [dry, wet] = mixed(self.mix, self.feedback);
        let gain = |hz: f32| {
            let t = (PI * (hz as f64 / rate as f64).min(0.4999)).tan();
            // The current is one over 1 + jz.
            let z: f64 = tuned[..self.shape.stages / 2].iter().map(|r| r.q * r.g * t / (r.g * r.g - t * t)).sum();
            let part = if z.is_finite() { 1.0 / (1.0 + z * z) } else { 0.0 };
            let (re, im) = (dry + wet * part, if z.is_finite() { wet * part * z } else { 0.0 });
            (10.0 * (re * re + im * im).max(1e-12).log10()) as f32
        };
        freqs.iter().map(|hz| gain(*hz)).collect()
    }

    /// Where its notches are, in Hz, swept to `centre`.
    pub fn notches(&self, centre: f32) -> impl Iterator<Item = f32> + '_ {
        (0..self.shape.stages / 2).map(move |k| (self.shape.places[2 * k] * centre as f64) as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::SLICE;
    use rustfft::FftPlanner;
    use rustfft::num_complex::Complex;
    use std::f64::consts::TAU;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut dev = crate::model::Device::create("Phaser", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            dev.params[*i].value = dev.params[*i].normalize(*v);
        }
        dev.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// `frames` of `input` (by sample, both sides the same) through a phaser at `rate` from `beat`
    /// at 120 BPM, in blocks of `len`, with the parameters each time has.
    fn run(params: impl Fn(f64) -> Vec<f32>, rate: f64, beat: f64, len: usize, frames: usize, input: impl Fn(usize) -> f64) -> [Vec<f64>; 2] {
        let mut fx = Phaser::new(rate);
        let mut out = [Vec::new(), Vec::new()];
        let mut at = 0;
        while at < frames {
            let len = len.min(frames - at);
            let beat = beat + at as f64 * 2.0 / rate;
            let ctx = Context { sample_rate: rate as f32, beat, position: beat, beats_per_sample: 2.0 / rate, len, tempo: 120.0, playing: true, frame: at as u64, scale: 0, swing: Default::default(), oversample: 1, behind: 0.0 };
            let mut block = Block::default();
            for i in 0..len {
                let x = input(at + i) as f32;
                (block.l[i], block.r[i]) = (x, x);
            }
            fx.process(&ctx, &params(at as f64 / rate), &mut block);
            out[0].extend(block.l[..len].iter().map(|v| *v as f64));
            out[1].extend(block.r[..len].iter().map(|v| *v as f64));
            at += len;
        }
        out
    }

    /// The gain in dB of what `x`, an impulse's answer, is of, at each bin of its length.
    fn gains(x: &[f64]) -> Vec<f64> {
        let mut s: Vec<Complex<f64>> = x.iter().map(|v| Complex::new(*v, 0.0)).collect();
        FftPlanner::new().plan_fft_forward(s.len()).process(&mut s);
        s[..x.len() / 2].iter().map(|c| 20.0 * c.norm().max(1e-9).log10()).collect()
    }

    fn click(i: usize) -> f64 {
        if i == 0 { 1.0 } else { 0.0 }
    }

    fn noise(i: usize) -> f64 {
        crate::audio::dsp::scrambled(i as u64) as f64 / u32::MAX as f64 * 2.0 - 1.0
    }

    fn rms(x: &[f64]) -> f64 {
        (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt()
    }

    mod probe {
        use super::*;

        fn still(edits: &[(usize, f32)]) -> Vec<f32> {
            let mut e = vec![(p::DEPTH, 0.0), (p::SPREAD, 0.0)];
            e.extend_from_slice(edits);
            values(&e)
        }

        #[test]
        #[ignore]
        fn levels() {
            // Pink-ish music: a chord with drums' noise.
            let song = |i: usize| {
                let t = i as f64 / 48000.0;
                let saw = |hz: f64| (1..40).filter(|h| hz * (*h as f64) < 16000.0).map(|h| (TAU * hz * h as f64 * t).sin() / h as f64).sum::<f64>();
                0.12 * (saw(55.0) * 1.5 + saw(220.0) + saw(277.2) + saw(329.6)) + 0.2 * noise(i) * (-(t % 0.5) / 0.05).exp()
            };
            let dry: Vec<f64> = (0..48000 * 4).map(song).collect();
            for stages in 0..6 {
                for fb in [-95.0, -60.0, 0.0, 40.0, 60.0, 80.0, 95.0] {
                    let [l, _] = run(|_| values(&[(p::STAGES, stages as f32), (p::FEEDBACK, fb), (p::RATE, 1.0)]), 48000.0, 0.0, 64, 48000 * 4, song);
                    let [n, _] = run(|_| values(&[(p::STAGES, stages as f32), (p::FEEDBACK, fb), (p::RATE, 1.0)]), 48000.0, 0.0, 64, 48000 * 4, |i| noise(i) * 0.3);
                    let peak = |x: &[f64]| x.iter().fold(0.0f64, |m, v| m.max(v.abs()));
                    println!("stages {} fb {fb}: music {:+.1} dB (peak {:+.1}) noise {:+.1} dB", 2 * stages + 2, 20.0 * (rms(&l) / rms(&dry)).log10(), 20.0 * (peak(&l) / peak(&dry)).log10(), 20.0 * (rms(&n) / 0.1732).log10());
                }
            }
        }

        #[test]
        #[ignore]
        fn grit() {
            for character in 0..3 {
                for level in [0.03, 0.1, 0.3, 1.0] {
                    for hz in [100.0, 440.0, 900.0, 3000.0] {
                        let hz = (hz / 48000.0 * 16384.0f64).round() * 48000.0 / 16384.0;
                        let [l, _] = run(|_| still(&[(p::CHARACTER, character as f32), (p::STAGES, 1.0), (p::MIX, 100.0)]), 48000.0, 0.0, 64, 48000, |i| (TAU * hz * i as f64 / 48000.0).sin() * level);
                        let g = gains(&l[24000..24000 + 16384]);
                        let bin = (hz / 48000.0 * 16384.0).round() as usize;
                        print!("[{hz:.0}: 2nd {:.0} 3rd {:.0} dc {:.0}] ", g[bin * 2] - g[bin], g[bin * 3] - g[bin], g[0] - g[bin]);
                    }
                    println!("char {character} level {level}");
                }
            }
        }

        /// What is made by sweeping at all: a sine's sidebands far from it, and the steps of jumps.
        #[test]
        #[ignore]
        fn sweeping() {
            for (name, edits) in [
                ("slow", vec![(p::RATE, 0.3), (p::DEPTH, 2.0)]),
                ("fast", vec![(p::RATE, 8.0), (p::DEPTH, 3.0)]),
                ("fast res", vec![(p::RATE, 8.0), (p::DEPTH, 3.0), (p::FEEDBACK, 95.0)]),
                ("fast neg", vec![(p::RATE, 8.0), (p::DEPTH, 3.0), (p::FEEDBACK, -95.0)]),
                ("square", vec![(p::RATE, 2.0), (p::DEPTH, 3.0), (p::WAVE, 4.0)]),
                ("square res", vec![(p::RATE, 2.0), (p::DEPTH, 3.0), (p::WAVE, 4.0), (p::FEEDBACK, 95.0)]),
                ("ramp", vec![(p::RATE, 2.0), (p::DEPTH, 3.0), (p::WAVE, 2.0)]),
            ] {
                for stages in [1.0, 5.0] {
                    let mut e = edits.clone();
                    e.push((p::STAGES, stages));
                    let hz = 300.0;
                    let [l, _] = run(|_| values(&e), 48000.0, 0.0, 64, 96000, |i| (TAU * hz * i as f64 / 48000.0).sin() * 0.5);
                    let mut high = [crate::audio::dsp::Biquad::default(); 4];
                    high.iter_mut().for_each(|b| b.highpass(3000.0, 48000.0));
                    let far: Vec<f64> = l.iter().map(|x| high.iter_mut().fold(*x, |v, b| b.run(v, 0))).collect();
                    let most = far[4800..].iter().fold(0.0f64, |m, v| m.max(v.abs()));
                    let peak = l.iter().fold(0.0f64, |m, v| m.max(v.abs()));
                    println!("{name} {} stages: above 3 kHz at most {:.1} dB, peak {peak:.2}", 2.0 * stages + 2.0, 20.0 * (most / 0.5).log10());
                }
            }
        }

        /// How far what comes out at each rate is from what does at 192 kHz.
        #[test]
        #[ignore]
        fn rates() {
            for (name, edits) in [
                ("default", vec![]),
                ("slow", vec![(p::RATE, 0.3), (p::DEPTH, 2.0)]),
                ("fast", vec![(p::RATE, 8.0), (p::DEPTH, 3.0)]),
                ("fast res", vec![(p::RATE, 8.0), (p::DEPTH, 3.0), (p::FEEDBACK, 95.0)]),
                ("fast neg", vec![(p::RATE, 8.0), (p::DEPTH, 3.0), (p::FEEDBACK, -95.0)]),
                ("square", vec![(p::RATE, 2.0), (p::DEPTH, 3.0), (p::WAVE, 4.0)]),
                ("lamp", vec![(p::CHARACTER, 2.0), (p::RATE, 3.0), (p::DEPTH, 2.0)]),
            ] {
                let v = values(&edits);
                let at = |rate: f64| run(|_| v.clone(), rate, 0.0, 64, (rate * 1.5) as usize, |i| { let t = i as f64 / rate; [110.0, 523.0, 1567.0, 4100.0, 9000.0].iter().map(|hz| (TAU * hz * t).sin() * 0.15).sum() })[0].clone();
                let best = at(192000.0);
                let to = |rate: f64| {
                    let x = at(rate);
                    let step = 192000.0 / rate;
                    let e: Vec<f64> = x.iter().enumerate().skip(x.len() / 3).filter(|(i, _)| (*i as f64 * step).fract() == 0.0).map(|(i, v)| v - best[(i as f64 * step) as usize]).collect();
                    20.0 * (rms(&e) / rms(&x)).log10()
                };
                println!("{name}: 48k {:.1} dB, 96k {:.1} dB off", to(48000.0), to(96000.0));
            }
        }

        #[test]
        #[ignore]
        fn cost() {
            for (name, edits) in [("Phaser 4", vec![(0, 1.0)]), ("Phaser 6", vec![]), ("Phaser 12", vec![(0, 5.0)])] {
                let v = values(&edits);
                let t = std::time::Instant::now();
                run(|_| v.clone(), 48000.0, 0.0, 64, 48000 * 20, noise);
                println!("{name}: {:.2} us a block", t.elapsed().as_secs_f64() * 1e6 / (48000.0 * 20.0 / 64.0));
            }
            let mut dev = crate::model::Device::create("Chorus", crate::model::Uid(1)).unwrap();
            dev.params[0].value = dev.params[0].normalize(1.0);
            let v: Vec<f32> = dev.params.iter().map(|p| p.denormalize(p.value)).collect();
            let mut fx = crate::audio::chorus::Chorus::new(48000.0);
            let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 1, behind: 0.0 };
            let t = std::time::Instant::now();
            let mut block = Block::default();
            for b in 0..15000 {
                for i in 0..SLICE {
                    block.l[i] = noise(b * SLICE + i) as f32;
                    block.r[i] = block.l[i];
                }
                fx.process(&ctx, &v, &mut block);
            }
            println!("Chorus: {:.2} us a block", t.elapsed().as_secs_f64() * 1e6 / 15000.0);
        }
    }

    /// Every notch is where an analog chain has it, at any sample rate: an octave and more past
    /// where stages made digital one by one drift off.
    #[test]
    fn the_notches_are_where_they_belong_at_any_rate() {
        let n = 1 << 16;
        for rate in [44100.0, 48000.0, 96000.0] {
            for (stages, centre, feedback) in [(1.0, 4000.0, 0.0), (1.0, 4000.0, 80.0), (2.0, 900.0, -80.0), (5.0, 1000.0, 50.0), (0.0, 12.0e3, 0.0)] {
                let v = values(&[(p::STAGES, stages), (p::CENTRE, centre), (p::DEPTH, 0.0), (p::FEEDBACK, feedback)]);
                let [l, _] = run(|_| v.clone(), rate, 0.0, 64, n, click);
                let gain = gains(&l);
                for hz in Still::read(&v).notches(v[p::CENTRE]).filter(|hz| (*hz as f64) < rate * 0.4) {
                    let near = |hz: f64| (hz * n as f64 / rate).round() as usize;
                    let (from, to) = (near(hz as f64 * 0.94), near(hz as f64 * 1.06));
                    let lowest = (from..=to).min_by(|a, b| gain[*a].total_cmp(&gain[*b])).unwrap();
                    let cents = 1200.0 * (lowest as f64 * rate / n as f64 / hz as f64).log2();
                    assert!(cents.abs() < 6.0 && gain[lowest] < -28.0, "{stages} {centre} Hz at {rate}: a notch meant for {hz:.0} Hz is {cents:.1} cents off, {:.0} dB deep", gain[lowest]);
                }
            }
        }
    }

    /// Stages one after another, as a pedal has them, each a trapezoidal integrator, with what comes
    /// out sent through again and what went in taken off as much: at a high rate and a low sweep,
    /// where they are where they belong.
    fn stage_by_stage(stages: usize, rate: f64, feedback: f64, sweep: impl Fn(usize) -> f64, x: &[f64]) -> Vec<f64> {
        let mut held = vec![0.0; stages];
        x.iter().enumerate().map(|(i, x)| {
            let g = (PI * sweep(i) / rate).tan();
            let share = g / (1.0 + g);
            // An allpass gives 2 low - in: what comes out of all of them is a line over what goes in.
            let (mut slope, mut from) = (1.0, 0.0);
            for z in &held {
                (slope, from) = (slope * (2.0 * share - 1.0), from * (2.0 * share - 1.0) + 2.0 * (1.0 - share) * z);
            }
            let into = (x + feedback * from) / (1.0 - feedback * slope);
            let mut v = into;
            for z in &mut held {
                let step = (v - *z) * share;
                let low = step + *z;
                *z = low + step;
                v = 2.0 * low - v;
            }
            v - feedback * into
        }).collect()
    }

    /// The resonators do what the stages do, also swept: the same sound, the feedback and all.
    #[test]
    fn it_is_the_chain_of_stages() {
        let rate = 192000.0;
        for (stages, feedback) in [(0.0, 0.0), (1.0, 0.0), (1.0, 0.7), (2.0, -0.7), (5.0, 0.4)] {
            let v = values(&[(p::STAGES, stages), (p::CENTRE, 500.0), (p::DEPTH, 1.5), (p::RATE, 4.0), (p::MIX, 100.0), (p::FEEDBACK, feedback * 100.0), (p::SPREAD, 0.0)]);
            let input = |i: usize| { let t = i as f64 / rate; [110.0, 523.0, 1567.0].iter().map(|hz| (TAU * hz * t).sin() * 0.2).sum::<f64>() };
            let [l, _] = run(|_| v.clone(), rate, 0.0, 64, 192000, input);
            // The sweep comes 4 ms after its wave.
            let late = 1.0 / (1.0 + (TAU * 4.0 * JUMP).powi(2)).sqrt();
            let sweep = |i: usize| 500.0 * 2f64.powf(1.5 * late * (TAU * 4.0 * i as f64 / rate - (TAU * 4.0 * JUMP).atan()).sin());
            let x: Vec<f64> = (0..192000).map(input).collect();
            let chain = stage_by_stage(2 * stages as usize + 2, rate, feedback as f64, sweep, &x);
            let off: Vec<f64> = l.iter().zip(&chain).skip(48000).map(|(a, b)| a - b).collect();
            let off = 20.0 * (rms(&off) / rms(&l[48000..])).log10();
            assert!(off < -40.0, "{} stages at {feedback}: {off:.1} dB apart", 2.0 * stages + 2.0);
        }
    }

    /// With nothing mixed in what comes out is what went in, bit for bit, whatever else is set.
    #[test]
    fn dry_it_is_untouched() {
        for character in 0..3 {
            let v = values(&[(p::MIX, 0.0), (p::CHARACTER, character as f32), (p::FEEDBACK, 95.0), (p::STAGES, 5.0), (p::RATE, 8.0), (p::DEPTH, 4.0)]);
            let [l, r] = run(|_| v.clone(), 48000.0, 0.0, 64, 24000, noise);
            assert!((0..24000).all(|i| l[i] == noise(i) as f32 as f64 && r[i] == l[i]));
        }
    }

    /// The chain only turns a sound: alone it lets every frequency through as loud, and a notch of
    /// the two together is whole, with any feedback.
    #[test]
    fn the_chain_is_flat() {
        for feedback in [-95.0, 0.0, 95.0] {
            let v = values(&[(p::MIX, 100.0), (p::DEPTH, 0.0), (p::FEEDBACK, feedback), (p::STAGES, 3.0)]);
            let [l, _] = run(|_| v.clone(), 48000.0, 0.0, 64, 1 << 16, click);
            let most = gains(&l).iter().fold(0.0f64, |m, g| m.max(g.abs()));
            assert!(most < 0.02, "at {feedback}% it is up to {most:.3} dB off");
        }
    }

    /// The curve the editor draws is the one played.
    #[test]
    fn the_curve_is_the_one_played() {
        for (rate, edits) in [(48000.0, vec![(p::MIX, 40.0)]), (44100.0, vec![(p::STAGES, 5.0), (p::FEEDBACK, 80.0), (p::CENTRE, 6000.0)]), (96000.0, vec![(p::STAGES, 1.0), (p::CHARACTER, 2.0), (p::FEEDBACK, -60.0)])] {
            let mut edits = edits;
            edits.push((p::DEPTH, 0.0));
            let v = values(&edits);
            let n = 1 << 16;
            let [l, _] = run(|_| v.clone(), rate, 0.0, 64, n, |i| click(i) * 0.001);
            let gain = gains(&l);
            let bins: Vec<usize> = (30..n / 2 - 400).step_by(97).collect();
            let freqs: Vec<f32> = bins.iter().map(|k| (*k as f64 * rate / n as f64) as f32).collect();
            for (k, drawn) in bins.iter().zip(Still::read(&v).curve(v[p::CENTRE], &freqs, rate as f32)) {
                let played = gain[*k] + 60.0;
                assert!(played < -30.0 || (played - drawn as f64).abs() < 0.1, "at {:.0} Hz {played:.2} dB is drawn {drawn:.2}", *k as f64 * rate / n as f64);
            }
        }
    }

    /// As wild as it gets it stays a sound, and gives back no more than it was given.
    #[test]
    fn extremes_stay_sound() {
        for feedback in [-95.0, 95.0] {
            for character in 0..3 {
                for wave in [0.0, 4.0, 5.0] {
                    for (stages, centre) in [(5.0, 10000.0), (5.0, 50.0), (0.0, 1000.0)] {
                        let v = values(&[(p::MIX, 100.0), (p::FEEDBACK, feedback), (p::CHARACTER, character as f32), (p::WAVE, wave), (p::STAGES, stages), (p::CENTRE, centre), (p::RATE, 10.0), (p::DEPTH, 4.0), (p::STAGE_SPREAD, 100.0)]);
                        let sides = run(|_| v.clone(), 44100.0, 0.0, 64, 88200, |i| if i < 66150 { noise(i) } else { 0.0 });
                        for x in &sides {
                            let (loud, most) = (rms(&x[4410..66150]) / (1.0 / 3f64.sqrt()), x.iter().fold(0.0f64, |m, v| m.max(v.abs())));
                            let after = rms(&x[80000..]);
                            assert!(loud < 1.05 && most < 8.0 && after < 0.02, "{v:?}: {loud:.2} times as loud, up to {most:.1}, {after:.4} left after");
                        }
                    }
                }
            }
        }
    }

    /// A sweep adds nothing far from the sound: no steps, at its fastest.
    #[test]
    fn a_sweep_makes_no_noise() {
        for (stages, wave) in [(1.0, 0.0), (5.0, 0.0), (5.0, 1.0)] {
            let v = values(&[(p::STAGES, stages), (p::WAVE, wave), (p::RATE, 8.0), (p::DEPTH, 2.0), (p::FEEDBACK, 0.0)]);
            let [l, _] = run(|_| v.clone(), 48000.0, 0.0, 64, 96000, |i| (TAU * 300.0 * i as f64 / 48000.0).sin());
            let mut high = [crate::audio::dsp::Biquad::default(); 4];
            high.iter_mut().for_each(|b| b.highpass(4000.0, 48000.0));
            let far: Vec<f64> = l.iter().map(|x| high.iter_mut().fold(*x, |v, b| b.run(v, 0))).collect();
            let most = 20.0 * far[4800..].iter().fold(1e-9f64, |m, v| m.max(v.abs())).log10();
            assert!(most < -80.0, "{stages} {wave}: {most:.1} dB");
        }
    }

    /// Whatever is changed while it plays, it goes there without a click.
    #[test]
    fn changed_at_once_it_doesnt_click() {
        let steep = |x: &[f64]| x.windows(3).map(|w| (w[2] - 2.0 * w[1] + w[0]).abs()).fold(0.0, f64::max);
        let sine = |i: usize| (TAU * 300.0 * i as f64 / 48000.0).sin() * 0.5;
        let own = (TAU * 300.0 / 48000.0).powi(2) * 0.5;
        for (index, from, to) in [(p::STAGES, 0.0, 5.0), (p::STAGES, 5.0, 1.0), (p::CHARACTER, 0.0, 2.0), (p::CHARACTER, 2.0, 1.0), (p::WAVE, 0.0, 4.0), (p::CENTRE, 100.0, 6000.0), (p::DEPTH, 0.0, 4.0), (p::FEEDBACK, -90.0, 90.0), (p::STAGE_SPREAD, -100.0, 100.0), (p::SPREAD, 0.0, 100.0), (p::MIX, 0.0, 100.0), (p::MIX, 100.0, 0.0), (p::SYNC, 0.0, 1.0)] {
            for when in [0.5, 0.53, 0.61] {
                let [l, r] = run(|t| values(&[(index, if t < when { from } else { to })]), 48000.0, 0.0, 64, 48000, sine);
                let most = steep(&l[9600..]).max(steep(&r[9600..]));
                assert!(most < own * 6.0, "parameter {index} from {from} to {to}: {:.1} times as bent as the sound", most / own);
            }
        }
    }

    /// Synced, the sweep is where the song has it however playback got there; and the blocks may
    /// fall as they like.
    #[test]
    fn it_keeps_its_place_and_the_blocks_dont_matter() {
        let v = values(&[(p::SYNC, 1.0), (p::DIVISION, 4.0), (p::WAVE, 5.0), (p::CHARACTER, 2.0)]);
        let song = |from: usize| move |i: usize| noise(from + i) * 0.3;
        // From the start, and from two beats in: the same from three on.
        let [a, _] = run(|_| v.clone(), 48000.0, 0.0, 64, 96000, song(0));
        let [b, _] = run(|_| v.clone(), 48000.0, 2.0, 64, 48000, song(48000));
        let off: Vec<f64> = a[72000..].iter().zip(&b[24000..]).map(|(a, b)| a - b).collect();
        assert!(rms(&off) < 1e-4 * rms(&a), "{:.2e} apart", rms(&off));
        for len in [1, 17, 48] {
            let [c, _] = run(|_| v.clone(), 48000.0, 0.0, len, 96000, song(0));
            let most = a.iter().zip(&c).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
            assert!(most < 1e-5, "in blocks of {len} up to {most:.2e} apart");
        }
    }

    /// The same phaser at any rate.
    #[test]
    fn any_rate_is_the_same_phaser() {
        for edits in [vec![], vec![(p::CHARACTER, 1.0), (p::STAGES, 1.0), (p::RATE, 3.0)], vec![(p::CHARACTER, 2.0), (p::FEEDBACK, 70.0)]] {
            let v = values(&edits);
            let at = |rate: f64| {
                let [l, _] = run(|_| v.clone(), rate, 0.0, 64, (rate * 2.0) as usize, |i| [110.0, 523.0, 1567.0, 4100.0].iter().map(|hz| (TAU * hz * i as f64 / rate).sin() * 0.2).sum());
                l
            };
            let (a, b) = (at(48000.0), at(96000.0));
            let off: Vec<f64> = a.iter().zip(b.iter().step_by(2)).skip(24000).map(|(a, b)| a - b).collect();
            let off = 20.0 * (rms(&off) / rms(&a)).log10();
            assert!(off < -30.0, "{edits:?}: {off:.1} dB apart");
        }
    }

    /// Clean adds nothing of its own; a pedal's and a lamp's stages add a second harmonic, more the
    /// louder the sound, and no offset.
    #[test]
    fn the_pedal_and_the_lamp_bite() {
        let made = |character: f32, level: f64| {
            let v = values(&[(p::CHARACTER, character), (p::STAGES, 1.0), (p::DEPTH, 0.0), (p::CENTRE, 900.0)]);
            let bin = 150;
            let [l, _] = run(|_| v.clone(), 48000.0, 0.0, 64, 65536, |i| (TAU * bin as f64 * i as f64 / 16384.0).sin() * level);
            let g = gains(&l[49152..]);
            (g[2 * bin] - g[bin], g[0] - g[bin])
        };
        let (clean, pedal, quiet, lamp) = (made(0.0, 0.3), made(1.0, 0.3), made(1.0, 0.03), made(2.0, 0.3));
        assert!(clean.0 < -120.0, "clean {:.0} dB", clean.0);
        assert!((-50.0..-34.0).contains(&pedal.0) && lamp.0 > pedal.0 && (-46.0..-28.0).contains(&lamp.0) && quiet.0 < pedal.0 - 15.0, "a pedal's second harmonic {:.0} dB, {:.0} quiet, a lamp's {:.0}", pedal.0, quiet.0, lamp.0);
        assert!(pedal.1 < -60.0 && lamp.1 < -60.0, "offsets {:.0} and {:.0} dB", pedal.1, lamp.1);
    }

    /// Spread, the sides differ; not spread, they are one.
    #[test]
    fn spread_widens_it() {
        let apart = |spread: f32| {
            let v = values(&[(p::SPREAD, spread), (p::RATE, 1.0)]);
            let [l, r] = run(|_| v.clone(), 48000.0, 0.0, 64, 96000, |i| noise(i) * 0.3);
            rms(&l.iter().zip(&r).map(|(l, r)| l - r).collect::<Vec<_>>()) / rms(&l)
        };
        assert!(apart(0.0) == 0.0 && apart(100.0) > 0.4, "{} and {}", apart(0.0), apart(100.0));
    }

    /// Every preset keeps a chord over a bass about as loud, whatever it takes out of it.
    #[test]
    fn the_presets_keep_the_level() {
        let presets = crate::presets::built_in("Phaser");
        assert!(presets.len() >= 10, "{}", presets.len());
        let saw = |hz: f64, t: f64| (1..30).map(|h| (TAU * hz * h as f64 * t).sin() / h as f64).sum::<f64>();
        let chord = |i: usize| { let t = i as f64 / 48000.0; 0.15 * (1.5 * saw(55.0, t) + saw(220.0, t) + saw(277.2, t) + saw(329.6, t)) };
        let dry = rms(&(0..192000).map(chord).collect::<Vec<_>>());
        for preset in presets {
            let mut device = crate::model::Device::create("Phaser", crate::model::Uid(1)).unwrap();
            preset.apply(&mut device);
            let v: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            for side in run(|_| v.clone(), 48000.0, 0.0, 64, 192000, chord) {
                let ratio = 20.0 * (rms(&side) / dry).log10();
                assert!((-4.5..1.5).contains(&ratio), "{} comes out {ratio:.1} dB from the sound", preset.name);
            }
        }
    }
}
