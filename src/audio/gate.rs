//! The Gate: turns down what is under a threshold, by degrees as a downward expander or shut out as a
//! noise gate, and lets what is over it through as it came.
//!
//! What it hears (its key, or its own input, between its key cuts) is held at its highest over half a
//! cycle of the lowest it can hear, so a low tone is one level and not one twice a cycle. That level
//! goes through hysteresis (see `Hysteresis`) and the expander's curve, which say how far to turn
//! down; so the gate opens where the level reaches the threshold and closes once it has fallen under
//! that by the Hysteresis, and an expander half way down doesn't flutter with a dying note's beating.
//! For the Hold after it was last over the threshold it stays open whatever the curve says.
//!
//! The gain then goes there smoothly (see `Swing`), and no faster than what passes through it can
//! take: turned up or down within a small part of its cycle, a low tone clicks, however carefully.
//!
//! See docs/research/gate.md.

use std::f64::consts::FRAC_PI_2;

use super::dsp::{Block, Context, Effect, Glides, STRETCH, db_to_gain, param, peak};
use super::dynamics::{Hysteresis, KeyCuts, Lookahead, PeakHold, expansion_db, hold_above};
use crate::model::gate as g;

/// The quietest level it tells apart, in dB.
const QUIETEST: f64 = -120.0;
/// How long Listen takes to come in and go, in seconds.
const LISTEN_FADE: f64 = 0.01;

/// How far from its Threshold a gate has turned what it hears down at `over` dB over it, in dB (0 or
/// less): by the curve, the Range at most.
fn turned_down(over: f64, ratio: f64, knee: f64, range: f64) -> f64 {
    expansion_db(over, ratio, knee).max(-range)
}

/// The level in dB a gate lets a level of `input` dB out at, as its editor draws it: on its way up,
/// or, falling from over the threshold, `hysteresis` dB lower. None where it is shut.
pub fn gate_curve(input: f32, threshold: f32, hysteresis: f32, ratio: f32, knee: f32, range: f32) -> Option<f32> {
    let down = turned_down((input + hysteresis - threshold) as f64, ratio as f64, knee as f64, range as f64) as f32;
    (down > -g::SHUT).then_some(input + down)
}

/// How quickly a sound moves: how far its waveform goes from sample to sample at most, against how
/// high it reaches, both over about the last cycle of a low tone. For a tone that says its frequency;
/// where something starts, or hisses over it, it is far quicker.
#[derive(Default)]
struct Motion {
    high: f64,
    steep: f64,
    last: [f64; 2],
}

/// How quickly `Motion` forgets, as a time constant, in seconds.
const FORGETS: f64 = 0.02;
/// The longest quarter of a cycle: of 20 Hz.
const LONGEST_QUARTER: f64 = 0.0125;

impl Motion {
    fn follow(&mut self, frame: [f64; 2], keep: f64) {
        let step = (frame[0] - self.last[0]).abs().max((frame[1] - self.last[1]).abs());
        self.last = frame;
        // What is this quiet is nothing, and dies away no further.
        let next = |held: f64, now: f64| Some(now.max(held * keep)).filter(|v| *v > 1e-9).unwrap_or(0.0);
        self.high = next(self.high, frame[0].abs().max(frame[1].abs()));
        self.steep = next(self.steep, step);
    }

    /// A quarter of its cycle, in samples.
    fn quarter(&self, sample_rate: f64) -> f64 {
        let longest = LONGEST_QUARTER * sample_rate;
        if self.steep > 0.0 { (FRAC_PI_2 * self.high / self.steep).min(longest) } else { longest }
    }
}

/// How many one-pole stages the gain goes through, one after the other, alike.
const STAGES: usize = 4;
/// How many of a stage's time constants the last takes to go nine tenths of the way.
const NINE_TENTHS: f64 = 6.680_783_068_255_863;

/// A gate's gain on its way to where it is asked to be, up in its attack and down in its release: nine
/// tenths of the way in that time, or in a quarter of the cycle of what passes when that is longer.
///
/// Four one-pole stages in a row leave and arrive without a corner: at a quarter of a cycle what
/// that adds to a tone is 45 dB under it past ten times its frequency and 65 past twenty, where one
/// stage leaves 30 and 36 [measured in docs/research/gate.md]. They work on the gain itself, not on
/// dB, so what is let go dies away as a sound in a room does, as fast however deep the Range is.
struct Swing {
    stages: [f64; STAGES],
    /// Whether it is on its way up, or down; none at rest.
    way: Option<bool>,
    /// The least time this way takes, found as it sets off, in samples; and how far each stage goes a
    /// sample.
    least: f64,
    step: f64,
    /// The attack and the release, in samples.
    times: [f64; 2],
}

impl Swing {
    fn new() -> Self {
        Self { stages: [f64::NAN; STAGES], way: None, least: 0.0, step: 0.0, times: [0.0; 2] }
    }

    fn set(&mut self, attack: f64, release: f64) {
        if self.times != [attack, release] {
            self.times = [attack, release];
            self.pace();
        }
    }

    fn pace(&mut self) {
        let time = self.times[if self.way == Some(true) { 0 } else { 1 }].max(self.least);
        self.step = 1.0 - (-NINE_TENTHS / time.max(1e-3)).exp();
    }

    /// The gain for the next sample, on its way to `to`; `least` says how long it takes at the least
    /// if it sets off now.
    fn next(&mut self, to: f64, least: impl Fn() -> f64) -> f64 {
        // From the start it is where it is asked to be: nothing was let through before.
        if self.stages[0].is_nan() || self.stages.iter().all(|s| (s - to).abs() < 1e-7) {
            (self.stages, self.way) = ([to; STAGES], None);
            return to;
        }
        let at = self.stages[STAGES - 1];
        let way = Some(to > at);
        if way != self.way {
            (self.way, self.least) = (way, least());
            self.pace();
            if to > at {
                // Turned round on its way down, it goes up from where it is, not first on down.
                self.stages = self.stages.map(|s| s.max(at));
            }
        }
        let mut to = to;
        for stage in &mut self.stages {
            *stage += (to - *stage) * self.step;
            to = *stage;
        }
        to
    }
}

/// See the module.
pub struct Gate {
    cuts: KeyCuts,
    hold: PeakHold,
    /// The level held last, and in dB.
    level: (f64, f64),
    hysteresis: Hysteresis,
    /// How far over the threshold it was last, and what gain that asks for.
    asked: (f64, f64),
    /// How many samples ago it was last over it.
    since: u64,
    motion: Motion,
    swing: Swing,
    /// Its input, and what it hears, held back by the lookahead.
    ahead: Lookahead<[[f64; 2]; 2]>,
    /// How far Listen is in, 0 to 1.
    listening: f64,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Gate {
    pub fn new(sample_rate: f64) -> Self {
        Self {
            cuts: KeyCuts::default(),
            hold: PeakHold::with_room(sample_rate, crate::model::lookahead::MOST as f64),
            level: (f64::NAN, QUIETEST),
            hysteresis: Hysteresis::default(),
            asked: (f64::NAN, 1.0),
            since: u64::MAX,
            motion: Motion::default(),
            swing: Swing::new(),
            ahead: Lookahead::new(sample_rate),
            listening: 0.0,
            glides: Glides::new(),
            last: None,
        }
    }
}

impl Effect for Gate {
    fn rests(&self, _ctx: &Context, params: &[f32], _samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>]) -> Option<super::rest::After> {
        Some(super::rest::After::fed(0.5 + (param(params, g::HOLD, 50.0) + 10.0 * param(params, g::RELEASE, 150.0)) / 1000.0))
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        self.process_keyed(ctx, params, buf, None);
    }

    /// Listens to the key if one is sidechained, or to its own input.
    fn process_keyed(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, key: Option<&Block>) {
        let sr = ctx.sample_rate as f64;
        let input = peak(buf, ctx.len);
        let glide = self.glides.begin(params, ctx.len);
        let ahead = param(params, g::LOOKAHEAD, 0.0);
        self.ahead.set(ahead, sr);
        // Level and Hold are timed by what comes out, which is as late as it hears ahead: it opens
        // ahead of a sound and closes behind it.
        let cycle = hold_above(param(params, g::KEY_LOW, 20.0));
        let window = (cycle * sr).round() as u64 + crate::model::lookahead::samples(ahead as f32, sr as f32) as u64;
        let hold = ((param(params, g::HOLD, 50.0) / 1000.0 - cycle).max(0.0) * sr).round() as u64;
        self.swing.set(param(params, g::ATTACK, 0.2) / 1000.0 * sr, param(params, g::RELEASE, 150.0) / 1000.0 * sr);
        let forget = (-1.0 / (FORGETS * sr)).exp();
        let listen = param(params, g::LISTEN, 0.0).round();
        let bends = glide.moved([g::RATIO, g::KNEE, g::RANGE]);
        let sweeps = glide.moved([g::KEY_LOW, g::KEY_HIGH]);
        for i in 0..ctx.len {
            if i == 0 || sweeps && i.is_multiple_of(STRETCH) {
                self.cuts.set(glide.at(g::KEY_LOW, i, 20.0), glide.at(g::KEY_HIGH, i, 20000.0), sr);
            }
            let frame = [buf.l[i] as f64, buf.r[i] as f64];
            let heard = self.cuts.hear(key.map_or(frame, |k| [k.l[i] as f64, k.r[i] as f64]));
            self.motion.follow(frame, forget);
            let level = self.hold.next(heard[0].abs().max(heard[1].abs()), window);
            if level != self.level.0 {
                self.level = (level, (20.0 * level.log10()).max(QUIETEST));
            }
            let over = self.hysteresis.next(self.level.1, glide.at(g::HYSTERESIS, i, 6.0)) - glide.at(g::THRESHOLD, i, -40.0);
            if over != self.asked.0 || bends {
                let down = turned_down(over, glide.at(g::RATIO, i, 10.0), glide.at(g::KNEE, i, 6.0), glide.at(g::RANGE, i, 40.0));
                self.asked = (over, if down > -g::SHUT as f64 { db_to_gain(down) } else { 0.0 });
            }
            self.since = if over >= 0.0 { 0 } else { self.since.saturating_add(1) };
            let to = if self.since <= hold { 1.0 } else { self.asked.1 };
            let motion = &self.motion;
            let gain = self.swing.next(to, || motion.quarter(sr));
            let [frame, heard] = self.ahead.pass([frame, heard]);
            let mut out = frame.map(|x| x * gain);
            if self.listening != listen {
                self.listening += (listen - self.listening).clamp(-1.0 / (LISTEN_FADE * sr), 1.0 / (LISTEN_FADE * sr));
            }
            if self.listening > 0.0 {
                out = std::array::from_fn(|side| out[side] + (heard[side] - out[side]) * self.listening);
            }
            (buf.l[i], buf.r[i]) = (out[0] as f32, out[1] as f32);
        }
        let gain = self.swing.stages[STAGES - 1] as f32;
        self.last = Some(super::Probe { key: self.level.0 as f32, input, output: peak(buf, ctx.len), gain, ..Default::default() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::dsp::{SLICE, white};
    use crate::model::{Device, Uid};
    use std::f64::consts::TAU;

    const RATE: f64 = 48000.0;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = Device::create("Gate", Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// `input` (both sides alike) through `gate` in blocks of `len`, keyed by `key` when there is one,
    /// with its gain after each block.
    fn run_in(gate: &mut Gate, rate: f64, len: usize, params: &[f32], input: &[f32], key: Option<&[f32]>) -> (Vec<f32>, Vec<f32>) {
        let (mut out, mut gains) = (Vec::with_capacity(input.len()), Vec::new());
        for (k, chunk) in input.chunks(len).enumerate() {
            let mut block = Block::default();
            block.l[..chunk.len()].copy_from_slice(chunk);
            block.r[..chunk.len()].copy_from_slice(chunk);
            let mut keyed = Block::default();
            if let Some(key) = key {
                keyed.l[..chunk.len()].copy_from_slice(&key[k * len..k * len + chunk.len()]);
                keyed.r = keyed.l;
            }
            let ctx = Context { sample_rate: rate as f32, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: chunk.len(), tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            gate.process_keyed(&ctx, params, &mut block, key.map(|_| &keyed));
            out.extend_from_slice(&block.l[..chunk.len()]);
            gains.push(gate.probe().unwrap().gain);
        }
        (out, gains)
    }

    fn run(params: &[f32], input: &[f32]) -> Vec<f32> {
        run_in(&mut Gate::new(RATE), RATE, SLICE, params, input, None).0
    }

    fn db(x: f64) -> f64 {
        20.0 * x.max(1e-12).log10()
    }

    fn at(seconds: f64) -> usize {
        (seconds * RATE) as usize
    }

    /// `seconds` of a sound, each sample from its time.
    fn sound(seconds: f64, f: impl Fn(f64) -> f64) -> Vec<f32> {
        (0..at(seconds)).map(|i| f(i as f64 / RATE) as f32).collect()
    }

    fn sine(hz: f64, t: f64) -> f64 {
        (TAU * hz * t).sin()
    }

    fn noise(seconds: f64, amplitude: f64) -> Vec<f32> {
        let mut state = 9u32;
        (0..at(seconds)).map(|_| (white(&mut state) * amplitude) as f32).collect()
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    /// What is over `hz` in `x`, at its loudest (24 dB an octave).
    fn over(x: &[f32], hz: f64) -> f64 {
        let mut high = [super::super::dsp::Biquad::default(); 2];
        high.iter_mut().for_each(|b| b.highpass(hz, RATE));
        x.iter().map(|x| high.iter_mut().fold(*x as f64, |v, b| b.run(v, 0)).abs()).skip(at(0.05)).fold(0.0, f64::max)
    }

    /// How often it opens: how often the gain comes up past half way.
    fn opens(gains: &[f32]) -> usize {
        gains.windows(2).filter(|w| w[0] <= 0.5 && w[1] > 0.5).count() + (gains[0] > 0.5) as usize
    }

    /// What must be open or shut at once, its curve without a knee.
    const HARD: [(usize, f32); 3] = [(g::RATIO, 100.0), (g::RANGE, 80.0), (g::KNEE, 0.0)];

    fn hard(edits: &[(usize, f32)]) -> Vec<f32> {
        values(&[&HARD, edits].concat())
    }

    #[test]
    fn what_is_open_passes_to_the_bit() {
        // Noise well over the threshold, and at a Range of 0 anything at all, whatever else is set.
        let loud = noise(0.5, 0.5);
        assert_eq!(run(&values(&[]), &loud)[at(0.01)..], loud[at(0.01)..]);
        let quiet = noise(0.5, 0.0005);
        let params = values(&[(g::RANGE, 0.0), (g::RATIO, 100.0)]);
        assert_eq!(run(&params, &quiet), quiet);
        assert!(rms(&run(&values(&[]), &quiet)) < rms(&quiet) * 0.011, "where a gate as it comes turns it down 40 dB");
    }

    #[test]
    fn steady_tones_come_out_on_the_curve_it_draws() {
        // A 1 kHz tone from -70 to -5 dB, come up to and come down to from 0 dB.
        for (ratio, knee) in [(2.0, 0.0), (4.0, 12.0), (100.0, 0.0)] {
            let params = values(&[(g::RATIO, ratio), (g::KNEE, knee), (g::RANGE, 50.0), (g::HYSTERESIS, 5.0), (g::HOLD, 0.0), (g::RELEASE, 20.0)]);
            for level in (-70..=-5).step_by(5).map(|l| l as f32) {
                for (from, hysteresis) in [(level, 0.0), (0.0, 5.0)] {
                    let x = sound(1.0, |t| db_to_gain(if t < 0.2 { from } else { level } as f64) * sine(1000.0, t));
                    let y = run(&params, &x);
                    let out = db(rms(&y[at(0.8)..])) - db(rms(&x[at(0.8)..])) + level as f64;
                    let want = gate_curve(level, -40.0, hysteresis, ratio, knee, 50.0).unwrap() as f64;
                    assert!((out - want).abs() < 0.1, "{ratio}:1, knee {knee}, {level} dB from {from}: {out:.2} dB, drawn at {want:.2}");
                }
            }
        }
    }

    #[test]
    fn it_opens_at_the_threshold_and_closes_the_hysteresis_under_it() {
        // A tone coming up and going away again by 20 dB a second.
        let level = |t: f64| -50.0 + 20.0 * if t < 2.0 { t } else { 4.0 - t };
        for hz in [50.0, 1000.0] {
            let x = sound(4.0, |t| db_to_gain(level(t)) * sine(hz, t));
            let (_, gains) = run_in(&mut Gate::new(RATE), RATE, SLICE, &hard(&[(g::THRESHOLD, -30.0), (g::HYSTERESIS, 8.0), (g::HOLD, 0.0), (g::RELEASE, 5.0)]), &x, None);
            assert_eq!(opens(&gains), 1);
            let when = |f: &dyn Fn(&f32) -> bool| gains.iter().position(f).unwrap();
            let open = when(&|g| *g > 0.5);
            let shut = open + gains[open..].iter().position(|g| *g < 0.5).unwrap();
            let [open, shut] = [open, shut].map(|block| level((block * SLICE) as f64 / RATE));
            // It falls half a dB in the 25 ms the level is held for.
            assert!((open + 30.0).abs() < 0.5 && (-39.0..-38.0).contains(&shut), "{hz} Hz: open at {open:.1} dB, shut at {shut:.1}");
        }
    }

    /// Sounds dying away through the threshold, unsteadily.
    fn dying() -> Vec<(&'static str, Vec<f32>)> {
        let mut state = 5u32;
        vec![
            ("a low note", sound(5.0, |t| 0.5 * sine(40.0, t) * (-1.2 * t).exp())),
            ("a chord beating slowly", sound(6.0, |t| 0.3 * (sine(110.0, t) + 0.5 * sine(111.5, t)) * (-t).exp())),
            ("a chord beating fast", sound(4.0, |t| 0.3 * (sine(220.0, t) + 0.5 * sine(227.0, t)) * (-1.5 * t).exp())),
            ("a tremolo", sound(4.0, |t| 0.5 * sine(330.0, t) * (1.0 + 0.2 * sine(5.0, t)) * (-1.5 * t).exp())),
            ("a low fifth", sound(4.0, |t| 0.4 * (sine(55.0, t) + sine(82.4, t)) * (-1.5 * t).exp())),
            ("a noise", (0..at(4.0)).map(|i| (white(&mut state) * 0.7 * (-2.0 * i as f64 / RATE).exp()) as f32).collect()),
        ]
    }

    #[test]
    fn what_dies_away_closes_it_once() {
        // The quickest attack and release there are, no Hold: the hysteresis and the level held do it.
        for (name, x) in dying() {
            let (_, gains) = run_in(&mut Gate::new(RATE), RATE, SLICE, &hard(&[(g::HOLD, 0.0), (g::ATTACK, 0.05), (g::RELEASE, 5.0)]), &x, None);
            assert_eq!(opens(&gains), 1, "{name}");
            assert!(gains[gains.len() - 1] == 0.0, "{name}: and it is shut in the end");
        }
        // A noise that goes on with its peaks right at the threshold is let through once and for all.
        let (_, gains) = run_in(&mut Gate::new(RATE), RATE, SLICE, &hard(&[(g::HOLD, 0.0), (g::RELEASE, 5.0)]), &noise(10.0, 0.0102), None);
        assert_eq!((opens(&gains), gains[gains.len() - 1]), (1, 1.0));
    }

    #[test]
    fn it_leaves_a_low_tone_without_a_click_at_its_fastest() {
        // A tone swelling over the threshold and dying away again, at 0.05 ms to open and 5 to close: what
        // is over ten and over twenty times its frequency, under the level it opens at.
        for hz in [40.0, 100.0, 200.0] {
            let x = sound(3.0, |t| 0.5 * sine(hz, t) * (std::f64::consts::PI * t / 3.0).sin().powi(3));
            let y = run(&hard(&[(g::THRESHOLD, -20.0), (g::HOLD, 0.0), (g::ATTACK, 0.05), (g::RELEASE, 5.0)]), &x);
            let [ten, twenty] = [10.0, 20.0].map(|k| db(over(&y, k * hz) / 0.1));
            assert!(ten < -45.0 && twenty < -65.0, "{hz} Hz: {ten:.1} and {twenty:.1} dB");
        }
        // And a tone that goes on, let through by a key of ticks.
        let x = sound(2.0, |t| 0.5 * sine(50.0, t));
        let key = sound(2.0, |t| if t % 0.37 < 0.02 { 0.8 * sine(6000.0, t) } else { 0.0 });
        let (y, gains) = run_in(&mut Gate::new(RATE), RATE, SLICE, &hard(&[(g::HOLD, 0.0), (g::ATTACK, 0.05), (g::RELEASE, 5.0)]), &x, Some(&key));
        assert_eq!(opens(&gains), 6);
        assert!(db(over(&y, 500.0) / 0.5) < -44.0, "{:.1} dB", db(over(&y, 500.0) / 0.5));
    }

    /// A snare in a room's noise, 60 dB under it, from half a second on.
    fn snare() -> Vec<f32> {
        let mut state = 3u32;
        (0..at(1.0))
            .map(|i| {
                let t = i as f64 / RATE - 0.5;
                let hit = if t >= 0.0 { (0.6 * white(&mut state) + 0.4 * sine(190.0, t)) * (-t / 0.05).exp() * 0.8 } else { 0.0 };
                (hit + white(&mut state) * 0.001) as f32
            })
            .collect()
    }

    #[test]
    fn hearing_ahead_it_loses_nothing_of_a_hit_and_closes_no_sooner() {
        let x = snare();
        let through = |ahead: f32| {
            let y = run(&hard(&[(g::LOOKAHEAD, ahead), (g::RELEASE, 5.0), (g::HOLD, 0.0)]), &x);
            y[crate::model::lookahead::samples(ahead, RATE as f32)..].to_vec()
        };
        let part = |y: &[f32], a: f64, b: f64| db(rms(&y[at(a)..at(b)]) / rms(&x[at(a)..at(b)]));
        let (now, ahead) = (through(0.0), through(1.0));
        assert!(part(&ahead, 0.5, 0.501).abs() < 0.1, "its first millisecond {:.2} dB down", part(&ahead, 0.5, 0.501));
        assert!(part(&now, 0.501, 0.503) > -0.5, "even without, what comes after that is there: {:.2} dB", part(&now, 0.501, 0.503));
        let end = |y: &[f32]| y.iter().rposition(|v| *v != 0.0).unwrap() as f64 / RATE;
        for late in [1.0, 3.0] {
            assert!((end(&through(late)) - end(&now)).abs() < 0.001, "it is shut at {:.4} s, and at {:.4} hearing nothing ahead", end(&through(late)), end(&now));
        }
    }

    #[test]
    fn attack_hold_and_release_take_as_long_as_they_say() {
        // Nine tenths of the way open, and shut, whatever the Range, at any rate; the Hold from the
        // last of the sound.
        for rate in [44100.0, 48000.0, 96000.0] {
            for (range, attack, hold, release) in [(80.0, 1.0, 100.0, 100.0), (20.0, 10.0, 40.0, 50.0)] {
                let x: Vec<f32> = (0..(2.0 * rate) as usize).map(|i| i as f64 / rate).map(|t| (if (0.5..1.0).contains(&t) { 0.5 } else { 0.001 } * (TAU * 5000.0 * t + 0.3).cos()) as f32).collect();
                let (y, _) = run_in(&mut Gate::new(rate), rate, SLICE, &hard(&[(g::RANGE, range), (g::ATTACK, attack), (g::HOLD, hold), (g::RELEASE, release)]), &x, None);
                let floor = if range < g::SHUT { db_to_gain(-range as f64) } else { 0.0 };
                // How far open it is, by a stretch of a fifth of a millisecond.
                let n = (rate / 5000.0) as usize;
                let open: Vec<f64> = y.chunks(n).zip(x.chunks(n)).map(|(y, x)| (rms(y) / rms(x) - floor) / (1.0 - floor)).collect();
                let ms = |k: usize| (k * n) as f64 / rate * 1000.0;
                let from = |t: f64| (t * rate) as usize / n;
                let up = ms(open[from(0.5)..].iter().position(|g| *g > 0.9).unwrap());
                let held = ms(open[from(1.0)..].iter().position(|g| *g < 0.999).unwrap());
                let down = ms(open[from(1.0)..].iter().position(|g| *g < 0.1).unwrap()) - held;
                assert!((up - attack as f64).abs() < 0.3, "{rate}: open in {up:.2} ms of {attack}");
                assert!((held - hold as f64).abs() < 0.1 * release as f64, "{rate}: held {held:.1} ms of {hold}");
                assert!((down / release as f64 - 1.0).abs() < 0.1, "{rate}: shut in {down:.1} ms of {release}");
            }
        }
    }

    #[test]
    fn it_does_the_same_however_the_blocks_fall() {
        let params = values(&[(g::KEY_LOW, 80.0), (g::LOOKAHEAD, 1.0), (g::RATIO, 3.0)]);
        for (name, x) in dying() {
            let whole = run_in(&mut Gate::new(RATE), RATE, SLICE, &params, &x, None).0;
            assert_eq!(run_in(&mut Gate::new(RATE), RATE, 17, &params, &x, None).0, whole, "{name}");
        }
    }

    #[test]
    fn it_listens_to_its_key_between_the_cuts_and_lets_it_be_heard() {
        let x = sound(1.0, |t| 0.3 * sine(300.0, t));
        let level = |edits: &[(usize, f32)], hz: f64| {
            let key = sound(1.0, |t| 0.5 * sine(hz, t));
            let y = run_in(&mut Gate::new(RATE), RATE, SLICE, &hard(edits), &x, Some(&key)).0;
            db(rms(&y[at(0.5)..]))
        };
        let open = db(rms(&x));
        assert!((level(&[], 80.0) - open).abs() < 0.01, "a key lets it through");
        assert!(run_in(&mut Gate::new(RATE), RATE, SLICE, &hard(&[]), &x, Some(&vec![0.0; x.len()])).0.iter().all(|v| *v == 0.0), "one that is silent doesn't, however loud its own input");
        let cuts = [(g::THRESHOLD, -20.0), (g::KEY_LOW, 400.0), (g::KEY_HIGH, 2000.0)];
        assert!(level(&cuts, 80.0) < -200.0 && level(&cuts, 12000.0) < -200.0, "one outside the cuts doesn't");
        assert!((level(&cuts, 900.0) - open).abs() < 0.01, "one between them does");
        // Listening, what comes out is the key between its cuts: 80 Hz 28 dB down.
        let heard = level(&[&cuts[..], &[(g::LISTEN, 1.0)]].concat(), 80.0) - db(0.5 / 2f64.sqrt());
        assert!((heard + 28.0).abs() < 0.5, "{heard:.1} dB");
    }

    #[test]
    fn listen_comes_in_and_goes_without_a_click() {
        let x = sound(1.0, |t| 0.4 * sine(60.0, t));
        let mut gate = Gate::new(RATE);
        let mut out = Vec::new();
        for (k, chunk) in x.chunks(SLICE * 100).enumerate() {
            out.extend(run_in(&mut gate, RATE, SLICE, &values(&[(g::KEY_LOW, 500.0), (g::THRESHOLD, -70.0), (g::LISTEN, (k % 2) as f32)]), chunk, None).0);
        }
        assert!(db(over(&out, 1500.0) / 0.4) < -45.0, "{:.1} dB", db(over(&out, 1500.0) / 0.4));
    }

    #[test]
    fn its_knobs_jump_without_a_click() {
        // A tone under the threshold and over it by turns, as the Threshold, the Range or the Ratio
        // jumps back and forth.
        let x = sound(2.0, |t| 0.05 * sine(100.0, t));
        for (index, a, b) in [(g::THRESHOLD, -40.0, -10.0), (g::RANGE, 5.0, 60.0), (g::RATIO, 1.5, 100.0)] {
            let mut gate = Gate::new(RATE);
            let mut out = Vec::new();
            for (k, chunk) in x.chunks(SLICE * 75).enumerate() {
                let jump = [(g::THRESHOLD, -20.0), (g::ATTACK, 0.05), (g::RELEASE, 5.0), (g::HOLD, 0.0), (index, if k % 2 == 0 { a } else { b })];
                out.extend(run_in(&mut gate, RATE, SLICE, &values(&jump), chunk, None).0);
            }
            let clicks = db(over(&out, 2000.0) / 0.05);
            assert!(clicks < -50.0, "{index}: {clicks:.1} dB");
        }
    }

    #[test]
    fn it_is_as_late_as_it_says() {
        for choice in 0..crate::model::lookahead::CHOICES.len() {
            let mut device = Device::create("Gate", Uid(1)).unwrap();
            assert_eq!(device.latency_params(), [g::LOOKAHEAD]);
            device.params[g::LOOKAHEAD].value = device.params[g::LOOKAHEAD].normalize(choice as f32);
            let x: Vec<f32> = (0..2048).map(|i| if i == 100 { 0.5 } else { 0.0 }).collect();
            let y = run(&values(&[(g::LOOKAHEAD, choice as f32), (g::RANGE, 0.0)]), &x);
            assert_eq!(y.iter().position(|v| *v == 0.5), Some(100 + device.builtin_latency(RATE as f32) as usize));
        }
    }

    #[test]
    fn silence_and_the_furthest_settings_leave_nothing_odd() {
        let mut x = sound(0.3, |t| sine(50.0, t));
        x.extend(noise(0.2, 1.0));
        x.resize(at(20.0), 0.0);
        for edits in [
            &[(g::RANGE, 80.0), (g::RATIO, 100.0), (g::ATTACK, 0.05), (g::RELEASE, 5.0), (g::HOLD, 0.0), (g::HYSTERESIS, 24.0), (g::THRESHOLD, 0.0), (g::LOOKAHEAD, 3.0)][..],
            &[(g::RANGE, 40.0), (g::RATIO, 1.0), (g::ATTACK, 100.0), (g::RELEASE, 2000.0), (g::HOLD, 1000.0), (g::KNEE, 24.0), (g::THRESHOLD, -80.0)],
            &[(g::RANGE, 80.0), (g::RATIO, 1.5), (g::RELEASE, 2000.0), (g::KEY_LOW, 2000.0), (g::KEY_HIGH, 50.0)],
        ] {
            let mut gate = Gate::new(RATE);
            let y = run_in(&mut gate, RATE, SLICE, &values(edits), &x, None).0;
            assert!(y.iter().all(|v| v.is_finite() && v.abs() <= 1.0 && (*v == 0.0 || v.abs() >= f32::MIN_POSITIVE)), "every sample finite, normal and no louder than it came");
            assert!(gate.motion.high == 0.0 && gate.motion.steep == 0.0 && gate.swing.way.is_none(), "and it has come to rest");
        }
    }

    #[test]
    fn its_parameters_are_where_its_names_say() {
        let device = Device::create("Gate", Uid(1)).unwrap();
        for (index, name) in [(g::THRESHOLD, "Threshold"), (g::HYSTERESIS, "Hysteresis"), (g::RATIO, "Ratio"), (g::RANGE, "Range"), (g::KNEE, "Knee"), (g::ATTACK, "Attack"), (g::HOLD, "Hold"), (g::RELEASE, "Release"), (g::KEY_LOW, "Key Low Cut"), (g::KEY_HIGH, "Key High Cut"), (g::LOOKAHEAD, "Lookahead"), (g::LISTEN, "Listen")] {
            assert_eq!(device.params[index].name, name);
        }
    }

    #[test]
    fn its_presets_do_what_they_say() {
        let preset = |name: &str| {
            let mut device = Device::create("Gate", Uid(1)).unwrap();
            crate::presets::built_in_named("Gate", name).unwrap().apply(&mut device);
            device.params.iter().map(|p| p.denormalize(p.value)).collect::<Vec<f32>>()
        };
        // Two seconds of a beat: a kick on each half second, a snare on the second and fourth, a hat
        // between, and how much of each comes through, in dB.
        let mut state = 7u32;
        let hiss: Vec<f64> = (0..at(2.0)).map(|_| white(&mut state)).collect();
        let hits = |i: usize| {
            let (beat, t) = (i / at(0.5), (i % at(0.5)) as f64 / RATE);
            let kick = (TAU * (50.0 * t + 2.1 * (1.0 - (-t / 0.03).exp()))).sin() * (-t / 0.12).exp() * if beat.is_multiple_of(2) { 0.8 } else { 0.0 };
            let snare = if beat % 2 == 1 { (0.6 * hiss[i] + 0.4 * sine(190.0, t)) * (-t / 0.06).exp() * 0.7 } else { 0.0 };
            let hat = if t >= 0.25 { hiss[i] * (-(t - 0.25) / 0.02).exp() * 0.06 } else { 0.0 };
            [kick, snare, hat]
        };
        let kit: Vec<f32> = (0..at(2.0)).map(|i| hits(i).iter().sum::<f64>() as f32).collect();
        let through = |name: &str, from: f64, to: f64| {
            let params = preset(name);
            let y = run(&params, &kit);
            let late = crate::model::lookahead::samples(params[g::LOOKAHEAD], RATE as f32);
            db(rms(&y[at(from) + late..at(to) + late]) / rms(&kit[at(from)..at(to)]))
        };
        // Each against the hat after the other drum, when its own has rung out.
        let [kick, snare, hat_after_kick, hat_after_snare] = [(1.0, 1.1), (1.5, 1.6), (1.25, 1.3), (1.75, 1.8)];
        let snare_only = [kick, snare, hat_after_kick].map(|(a, b)| through("Tight Snare", a, b));
        let kick_only = [kick, snare, hat_after_snare].map(|(a, b)| through("Kick Alone", a, b));
        assert!(snare_only[1] > -0.2 && snare_only[0] < -60.0 && snare_only[2] < -60.0, "Tight Snare: {snare_only:.1?}");
        assert!(kick_only[0] > -0.1 && kick_only[1] < -40.0 && kick_only[2] < -40.0, "Kick Alone: {kick_only:.1?}");
        // A room 50 dB down under a voice (here a tone): some dB, no more.
        let x = sound(4.0, |t| if t < 2.0 { 0.3 * sine(400.0, t) } else { 0.003 * sine(400.0, t) });
        let room = run(&preset("Between Phrases"), &x);
        let down = db(rms(&room[at(3.5)..]) / rms(&x[at(3.4)..at(3.9)]));
        assert!((-14.1..-8.0).contains(&down), "Between Phrases: {down:.1} dB");
    }
}
