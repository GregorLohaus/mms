//! The Pitch Shifter: the sound moved up or down (`shift`), its formants with it or by themselves, the
//! sides detuned apart, heard after a delay and sent through again. What comes out goes along two of
//! the Delay's tapes (`echo_line`): one it is heard from, as late as the Delay is set, and one that sends
//! it back in, cut a little below and above each time round. That one is shorter by as much as the
//! shifter is late, so the echoes come as far apart as the Delay says (but no closer than it is
//! late), each moved as far again as the last. The dry is held back to where the moved sound is.

use super::dsp::{Block, Context, Effect, Glides, param, peak};
use super::shift::{Shift, Shifter, Way};
use super::echo_line::{Cuts, EchoLine, HIGHEST, LOWEST, NEAREST, contain};
use crate::model::pitch_shifter as p;

/// The ways of moving it, in the order of the Mode's choices.
const WAYS: [Way; 3] = [Way::Tonal, Way::Voice, Way::Grain];
/// How long the sound takes to give way to another mode's, and that one to come in, in seconds.
const SWITCH: f64 = 0.005;

/// How late it is in `mode` at `rate`, in samples: as the shifter is, and the least a tape is.
pub fn latency(mode: usize, rate: f64) -> usize {
    WAYS[mode.min(WAYS.len() - 1)].latency(rate) + NEAREST as usize
}

/// `x` from 0 to 1 without a corner at either end.
fn eased(x: f64) -> f64 {
    x * x * (3.0 - 2.0 * x)
}

pub struct PitchShifter {
    rate: f64,
    /// The mode it is in, none before the first block, and a shifter for each.
    mode: Option<usize>,
    shifters: [Shifter; 3],
    /// How much is heard, less and less until another mode is switched to, and how much of what
    /// comes in the mode it is in takes, from nothing after a switch.
    heard: f64,
    takes: f64,
    /// What came in, by sample (a ring), and how many did.
    dry: Vec<[f64; 2]>,
    taken: usize,
    /// What it is heard from, and what sends it back in.
    echoes: EchoLine,
    back: EchoLine,
    cuts: Cuts,
    glides: Glides,
    last: Option<super::Probe>,
}

impl PitchShifter {
    pub fn new(rate: f64) -> Self {
        let most = (0..WAYS.len()).map(|mode| latency(mode, rate)).max().unwrap_or(0);
        let tape = || EchoLine::new(crate::model::delay::MAX_SECONDS as f64, rate);
        Self {
            rate,
            mode: None,
            shifters: WAYS.map(|way| Shifter::new(way, rate, 1)),
            heard: 1.0,
            takes: 1.0,
            dry: vec![[0.0; 2]; (most + 1).next_power_of_two()],
            taken: 0,
            echoes: tape(),
            back: tape(),
            cuts: Cuts::default(),
            glides: Glides::new(),
            last: None,
        }
    }
}

impl Effect for PitchShifter {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let input = peak(buf, ctx.len);
        let asked = (param(params, p::MODE, 0.0).round() as usize).min(WAYS.len() - 1);
        let mut mode = *self.mode.get_or_insert(asked);
        let glide = self.glides.begin(params, ctx.len);
        let (beats, ms, least) = (p::TIMING.beats(params), param(params, p::TIME, 0.0), NEAREST / self.rate);
        let late = WAYS[mode].latency(self.rate) as f64 / self.rate;
        let lasts = |beats| crate::model::delay::lasts(beats, ms, ctx.tempo);
        self.echoes.set(beats, |beats| [lasts(beats) + least; 2]);
        self.back.set(beats, |beats| [(lasts(beats) - late).max(least); 2]);
        self.shifters[mode].set_grain(param(params, p::GRAIN, 40.0) / 1000.0);
        let switch = 1.0 / (SWITCH * self.rate);
        let mask = self.dry.len() - 1;
        let mut first = [Shift::default(); 2];
        for i in 0..ctx.len {
            self.echoes.run();
            if self.back.run() {
                self.cuts.set(glide.at(p::LOW_CUT, i, LOWEST), glide.at(p::HIGH_CUT, i, HIGHEST), self.rate);
            }
            if asked == mode {
                self.heard = (self.heard + switch).min(1.0);
            } else {
                self.heard -= switch;
                if self.heard <= 0.0 {
                    mode = asked;
                    (self.mode, self.heard, self.takes) = (Some(mode), 0.0, 0.0);
                    self.shifters[mode].clear();
                    self.shifters[mode].set_grain(param(params, p::GRAIN, 40.0) / 1000.0);
                }
            }
            self.takes = (self.takes + switch).min(1.0);
            let shifts = p::shifts(
                glide.at(p::SEMITONES, i, 0.0) + glide.at(p::CENTS, i, 0.0) / 100.0,
                glide.at(p::DETUNE, i, 0.0),
                glide.at(p::KEEP, i, 0.0),
                glide.at(p::FORMANTS, i, 0.0),
            )
            .map(|[pitch, formant]| Shift { pitch, formant });
            first = shifts;
            let feedback = (glide.at(p::FEEDBACK, i, 0.0) / 100.0).clamp(0.0, 0.98);
            let mix = (glide.at(p::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let dry = [buf.l[i] as f64, buf.r[i] as f64];
            self.dry[self.taken & mask] = dry;
            let held = self.dry[self.taken.wrapping_sub(latency(mode, self.rate)) & mask];
            self.taken += 1;
            let again = self.back.read([0.0; 2]);
            let into = [0, 1].map(|side| dry[side] * eased(self.takes) + contain(self.cuts.run(again[side], side) * feedback));
            let mut moved = [[0.0; 2]];
            self.shifters[mode].tick(into, &[shifts], &mut moved);
            let echo = self.echoes.read([0.0; 2]);
            // What one mode made ends before another's starts, on the tapes too.
            let heard = eased(self.heard);
            let moved = moved[0].map(|v| v * heard);
            self.echoes.write(moved);
            self.back.write(moved);
            let out = [0, 1].map(|side| (held[side] * (1.0 - mix) + echo[side] * mix) * heard);
            (buf.l[i], buf.r[i]) = (out[0] as f32, out[1] as f32);
        }
        // The pitch it hears, and what it makes of it on each side.
        let heard = self.shifters[mode].pitch().unwrap_or(0.0);
        let pitch = [0.0, first[0].pitch, first[1].pitch].map(|by| if heard > 0.0 { (heard + by) as f32 } else { 0.0 });
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: 1.0, pitch, ..Default::default() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::{SLICE, white};
    use crate::model::{Device, Uid};
    use std::f64::consts::TAU;

    const RATE: f64 = 48000.0;

    fn device(edits: &[(usize, f32)]) -> Device {
        let mut device = Device::create("Pitch Shifter", Uid(1)).unwrap();
        for (i, v) in edits {
            device.params[*i].value = device.params[*i].normalize(*v);
        }
        device
    }

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        device(edits).params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// `x` through it in blocks of `block`, with the parameters `at` gives for each second.
    fn run(rate: f64, tempo: f64, block: usize, x: &[[f64; 2]], at: impl Fn(f64) -> Vec<f32>) -> Vec<[f64; 2]> {
        let mut fx = PitchShifter::new(rate);
        let mut out = Vec::with_capacity(x.len());
        for chunk in x.chunks(block) {
            let mut b = Block::default();
            for (i, v) in chunk.iter().enumerate() {
                (b.l[i], b.r[i]) = (v[0] as f32, v[1] as f32);
            }
            let ctx = Context { sample_rate: rate as f32, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: chunk.len(), tempo, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            fx.process(&ctx, &at(out.len() as f64 / rate), &mut b);
            out.extend((0..chunk.len()).map(|i| [b.l[i] as f64, b.r[i] as f64]));
        }
        out
    }

    fn sine(hz: f64, seconds: f64) -> Vec<[f64; 2]> {
        (0..(seconds * RATE) as usize).map(|i| [(TAU * hz * i as f64 / RATE).sin() * 0.4; 2]).collect()
    }

    /// The pitch and level of the loudest tone near `hz` in `x`, in cents from it and in dB.
    fn tone(x: &[f64], hz: f64) -> (f64, f64) {
        let level = |cents: f64| {
            let hz = hz * 2f64.powf(cents / 1200.0);
            let n = x.len() as f64;
            let (mut re, mut im) = (0.0, 0.0);
            for (i, v) in x.iter().enumerate() {
                let (s, c) = (TAU * hz * i as f64 / RATE).sin_cos();
                let w = 1.0 - (TAU * (i as f64 + 0.5) / n).cos();
                (re, im) = (re + v * w * c, im + v * w * s);
            }
            re.hypot(im) * 2.0 / n
        };
        let mut best = (0.0, 0.0);
        for (step, reach) in [(5.0, 8), (0.5, 12), (0.05, 12)] {
            let about = best.0;
            best = (-reach..=reach).map(|k| about + k as f64 * step).map(|c| (c, level(c))).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        }
        (best.0, 20.0 * best.1.max(1e-9).log10())
    }

    /// As it comes, and with none of it mixed in, the sound goes through untouched, as late as the
    /// device says it is, in every mode and at any rate.
    #[test]
    fn at_rest_it_is_untouched_and_as_late_as_it_says() {
        let mut s = 5;
        for (mode, name) in p::MODES.iter().enumerate() {
            for rate in [44100.0, 48000.0, 96000.0] {
                let late = device(&[(p::MODE, mode as f32)]).builtin_latency(rate as f32) as usize;
                assert_eq!(late, latency(mode, rate));
                let x: Vec<[f64; 2]> = (0..rate as usize).map(|_| [white(&mut s) * 0.5, white(&mut s) * 0.3].map(|v| v as f32 as f64)).collect();
                for (what, edits, most) in [("at rest", vec![], 1e-6), ("half mixed in", vec![(p::MIX, 50.0)], 1e-6), ("none mixed in", vec![(p::MIX, 0.0), (p::SEMITONES, 7.0), (p::FEEDBACK, 50.0)], 0.0)] {
                    let edits: Vec<(usize, f32)> = edits.into_iter().chain([(p::MODE, mode as f32)]).collect();
                    let y = run(rate, 120.0, SLICE, &x, |_| values(&edits));
                    let off = y[late..].iter().zip(&x).fold(0.0f64, |m, (y, x)| m.max((y[0] - x[0]).abs()).max((y[1] - x[1]).abs()));
                    assert!(off <= most, "{name} at {rate}, {what}: off by {off}");
                    assert!(y[..late].iter().all(|v| v[0].abs() < 1e-6), "{name} at {rate}, {what}: something before it");
                }
            }
        }
    }

    /// Semitones and Cents add up, and Detune moves the sides apart, half of it each, within half a
    /// cent in every mode.
    #[test]
    fn it_moves_each_side_as_far_as_it_is_set() {
        for (mode, name) in p::MODES.iter().enumerate() {
            for (semitones, cents, detune) in [(7.0, 0.0, 0.0), (-12.0, 25.0, 0.0), (0.0, 0.0, 20.0), (5.0, -10.0, 30.0)] {
                let y = run(RATE, 120.0, SLICE, &sine(330.0, 1.5), |_| values(&[(p::MODE, mode as f32), (p::SEMITONES, semitones), (p::CENTS, cents), (p::DETUNE, detune)]));
                for side in 0..2 {
                    let want = semitones as f64 * 100.0 + cents as f64 + detune as f64 * (side as f64 - 0.5);
                    let (off, level) = tone(&y[24000..64000].iter().map(|v| v[side]).collect::<Vec<_>>(), 330.0 * 2f64.powf(want / 1200.0));
                    assert!(off.abs() < 0.5, "{name}, {semitones} st {cents} ct, {detune} ct apart, side {side}: {off:+.2} ct off");
                    assert!((level - 20.0 * 0.4f64.log10()).abs() < 0.5, "{name}, {semitones} st, side {side}: {level:.2} dB");
                }
            }
        }
    }

    /// Each echo comes a Delay after the last, moved as far again and as much quieter as the Feedback
    /// says, whatever the mode is late by itself; as a note value it is as long as the tempo has it.
    #[test]
    fn echoes_climb_by_the_same_step_each() {
        let hz = 300.0;
        // A tone of 120 ms, faded in and out.
        let x: Vec<[f64; 2]> = (0..(RATE * 3.0) as usize).map(|i| {
            let t = i as f64 / RATE;
            [if t < 0.12 { (TAU * hz * t).sin() * 0.4 * (std::f64::consts::PI * t / 0.12).sin().powi(2) } else { 0.0 }; 2]
        }).collect();
        for (mode, name) in p::MODES.iter().enumerate() {
            for (tempo, timing) in [(120.0, vec![(p::TIME, 500.0)]), (90.0, vec![(p::SYNC, 1.0), (p::DIVISION, 2.0)])] {
                let edits: Vec<(usize, f32)> = timing.into_iter().chain([(p::MODE, mode as f32), (p::SEMITONES, 4.0), (p::FEEDBACK, 70.0)]).collect();
                let every = if tempo == 120.0 { 0.5 } else { 60.0 / 90.0 };
                let y: Vec<f64> = run(RATE, tempo, SLICE, &x, |_| values(&edits)).iter().map(|v| v[0]).collect();
                let late = latency(mode, RATE);
                let mut before = None;
                for k in 1..=3 {
                    let from = late + (every * k as f64 * RATE) as usize;
                    let part = &y[from - 2400..from + 8160];
                    let (cents, level) = tone(part, hz * 2f64.powf(4.0 * k as f64 / 12.0));
                    assert!(cents.abs() < 12.0, "{name}: echo {k} is {cents:+.1} ct off");
                    if let Some(before) = before {
                        let fell: f64 = level - before;
                        assert!((fell - 20.0 * 0.7f64.log10()).abs() < 1.0, "{name}: echo {k} is {fell:+.1} dB from the last");
                    }
                    before = Some(level);
                    // Its middle, by its energy.
                    let all: f64 = part.iter().map(|v| v * v).sum();
                    let middle = part.iter().enumerate().map(|(i, v)| i as f64 * v * v).sum::<f64>() / all - 2400.0 - 0.06 * RATE;
                    // A grain may be taken from a few ms before or after.
                    let most = if mode == p::GRAINS { 0.006 * k as f64 } else { 0.006 };
                    assert!(middle.abs() < most * RATE, "{name}: echo {k} is {:.1} ms off", middle / RATE * 1000.0);
                }
            }
        }
    }

    /// It sounds the same however the blocks fall.
    #[test]
    fn blocks_make_no_difference() {
        let mut s = 11;
        let x: Vec<[f64; 2]> = (0..48000).map(|i| [(TAU * 180.0 * i as f64 / RATE).sin() * 0.3 + white(&mut s) * 0.1, white(&mut s) * 0.2]).collect();
        for mode in 0..p::MODES.len() {
            let edits = [(p::MODE, mode as f32), (p::SEMITONES, 7.0), (p::KEEP, 60.0), (p::DETUNE, 12.0), (p::TIME, 90.0), (p::FEEDBACK, 60.0), (p::LOW_CUT, 200.0)];
            let whole = run(RATE, 120.0, SLICE, &x, |_| values(&edits));
            for block in [1, 37] {
                assert!(run(RATE, 120.0, block, &x, |_| values(&edits)) == whole, "in blocks of {block}");
            }
        }
    }

    /// Fed back as much as it goes, a chord that is held adds up no further than it can take, and
    /// all of it dies away after.
    #[test]
    fn feedback_never_runs_away() {
        let x: Vec<[f64; 2]> = (0..480000).map(|i| [if i < 240000 { [220.0, 277.2, 329.6].iter().map(|hz| (TAU * hz * i as f64 / RATE).sin()).sum::<f64>() * 0.3 } else { 0.0 }; 2]).collect();
        for (mode, name) in p::MODES.iter().enumerate() {
            for semitones in [-12.0, 0.0, 12.0] {
                let y = run(RATE, 120.0, SLICE, &x, |_| values(&[(p::MODE, mode as f32), (p::SEMITONES, semitones), (p::FEEDBACK, 100.0)]));
                let peak = |v: &[[f64; 2]]| v.iter().flatten().fold(0.0f64, |m, v| m.max(v.abs()));
                assert!(peak(&y) < 8.0, "{name} {semitones:+}: {:.1}", peak(&y));
                assert!(peak(&y[456000..]) < 0.5 * peak(&y[216000..240000]), "{name} {semitones:+} goes on: {:.2}", peak(&y[456000..]));
            }
        }
    }

    /// Another mode comes in without a click, wherever the sound is.
    #[test]
    fn another_mode_comes_in_without_a_click() {
        // It comes in as a step in how it goes, not in itself, and isn't to be heard as a click here.
        let mut x = sine(150.0, 3.0);
        x.iter_mut().take(2400).enumerate().for_each(|(i, v)| *v = v.map(|v| v * eased(i as f64 / 2400.0)));
        let y = run(RATE, 120.0, SLICE, &x, |t| values(&[(p::MODE, ((t / 0.31) as usize % 3) as f32), (p::SEMITONES, 3.0), (p::MIX, 70.0)]));
        // A tone this low has no steps like these.
        let own = 0.4 * (TAU * 150.0 * 2f64.powf(0.25) / RATE).powi(2);
        let bends: Vec<(usize, f64)> = y.windows(3).map(|w| (w[2][0] - 2.0 * w[1][0] + w[0][0]).abs()).enumerate().filter(|(_, bend)| *bend > 8.0 * own).collect();
        assert!(bends.is_empty(), "bent by more than {own:.5}: {:?}", bends.iter().map(|(i, bend)| format!("{:.4} s {bend:.4}", *i as f64 / RATE)).take(40).collect::<Vec<_>>());
    }
}
