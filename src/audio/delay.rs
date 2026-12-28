//! The Delay: echoes of the sound, each as late as its Time, or as a note value at the song's tempo.
//! They are on a tape's line (see `echo_line`), which keeps an echo to the beat it was due on whatever the
//! time and the tempo do. What its heads read is rounded off (Saturation) and cut below and above,
//! and heard and sent round again like that, each time round a little more.
//! While one of the first echoes has a level of its own, each of them is kept apart beside that too (see
//! `Rounds`), and what its level makes more or less of it is added to what is heard, not to what goes
//! round: the echoes after it stay as they are.

use std::f64::consts::TAU;

use super::dsp::{Block, Context, Effect, Glides, param, peak};
use super::stereo;
use super::echo_line::{Cuts, EchoLine, HIGHEST, LOWEST, Rounds, SETTLE, contain};
use crate::model::delay as d;

/// How long switching Ping-Pong on or off takes to get most of the way, in seconds.
const SWITCH: f64 = 0.01;
/// How long the echoes take to give way to the dry (most of the way) and how long its level takes
/// to fall once it stops, in seconds.
const DUCK_ATTACK: f64 = 0.005;
const DUCK_RELEASE: f64 = 0.15;
/// How hard full Saturation drives the curve echoes are rounded off by: they stay under one over it.
const DRIVE: f64 = 2.5;

pub struct Delay {
    rate: f64,
    tape: EchoLine,
    /// The first echoes by themselves.
    rounds: Rounds<{ d::ECHOES }>,
    /// How far Ping-Pong is on.
    bounce: f64,
    /// The wobble's depth as it settles, in samples, and its phase.
    depth: f64,
    phase: f64,
    /// How far that goes in a sample.
    pace: f64,
    cuts: Cuts,
    /// The dry's level the echoes duck under, and how much of them is heard.
    env: f64,
    heard: f64,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Delay {
    pub fn new(rate: f64) -> Self {
        let tape = EchoLine::new(d::MAX_SECONDS as f64, rate);
        Self {
            rate,
            rounds: Rounds::new(&tape),
            tape,
            bounce: 0.0,
            depth: 0.0,
            phase: 0.0,
            pace: 0.0,
            cuts: Cuts::default(),
            env: 0.0,
            heard: 1.0,
            glides: Glides::new(),
            last: None,
        }
    }

    /// How much of the way there a sample takes what settles in `seconds`.
    fn settle(&self, seconds: f64) -> f64 {
        1.0 - (-1.0 / (seconds * self.rate)).exp()
    }
}

/// How many times `was` each side `is`.
fn gains(is: [f64; 2], was: [f64; 2]) -> [f64; 2] {
    std::array::from_fn(|side| if was[side].abs() > 1e-12 { is[side] / was[side] } else { 1.0 })
}

impl Effect for Delay {
    fn rests(&self, _ctx: &Context, params: &[f32], _samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>]) -> Option<super::rest::After> {
        let feedback = (param(params, d::FEEDBACK, 35.0) / 100.0).clamp(0.0, d::MOST_FEEDBACK);
        let turn = d::lasts(d::TIMING.beats(params), param(params, d::TIME, 375.0), _ctx.tempo) * 1.5 + param(params, d::MOD_DEPTH, 0.0) / 1000.0;
        // Echoes with a level of their own sound whatever the feedback, and there may be nothing to hear
        // until the last of them.
        let own = d::last_moved(params) as f64;
        let after = super::rest::After::echoes(turn, feedback).and(super::rest::After::fed(0.5 + turn * (own + 1.0)));
        Some(after.or_silent(turn * (own + 1.0), param(params, d::MIX, 25.0) / 100.0))
    }

    fn rested(&mut self, samples: u32) {
        self.phase = (self.phase + self.pace * samples as f64).fract();
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let input = peak(buf, ctx.len);
        let first = self.tape.fresh();
        let glide = self.glides.begin(params, ctx.len);
        let levels = d::ECHO..d::ECHO + d::ECHOES;
        let own = self.rounds.runs(&self.tape, d::last_moved(params) > 0 || glide.moved(levels), ctx.len);
        let offset = (param(params, d::OFFSET, 0.0) / 100.0).clamp(-0.5, 0.5);
        let ms = param(params, d::TIME, 375.0);
        // The right side's is later by the Offset.
        self.tape.set(d::TIMING.beats(params), |beats| [1.0, 1.0 + offset].map(|k| (d::lasts(beats, ms, ctx.tempo) * k).min(d::MAX_SECONDS as f64)));
        let ping_pong = if param(params, d::MODE, 0.0).round() as usize == d::PING_PONG { 1.0 } else { 0.0 };
        let depth = param(params, d::MOD_DEPTH, 0.0) / 1000.0 * self.rate;
        if first {
            (self.bounce, self.depth) = (ping_pong, depth);
        }
        let (settle, switch, duck_attack) = (self.settle(SETTLE), self.settle(SWITCH), self.settle(DUCK_ATTACK));
        let duck_release = 1.0 - self.settle(DUCK_RELEASE);
        let rate = param(params, d::MOD_RATE, 0.5);
        self.pace = rate / self.rate;
        for i in 0..ctx.len {
            if self.tape.run() {
                self.cuts.set(glide.at(d::LOW_CUT, i, LOWEST), glide.at(d::HIGH_CUT, i, HIGHEST), self.rate);
            }
            let feedback = (glide.at(d::FEEDBACK, i, 35.0) / 100.0).clamp(0.0, d::MOST_FEEDBACK);
            let mix = (glide.at(d::MIX, i, 25.0) / 100.0).clamp(0.0, 1.0);
            let width = (glide.at(d::WIDTH, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let duck = (glide.at(d::DUCK, i, 0.0) / 100.0).clamp(0.0, 1.0);
            let drive = (glide.at(d::SATURATION, i, 0.0) / 100.0).clamp(0.0, 1.0).sqrt() * DRIVE;
            self.bounce += (ping_pong - self.bounce) * switch;
            self.depth += (depth - self.depth) * settle;
            self.phase = (self.phase + rate / self.rate).fract();
            // Both sides wobble a quarter turn apart.
            let wobble = if self.depth > 1e-3 { [0.0, 0.25].map(|turn| self.depth * (TAU * (self.phase + turn)).sin()) } else { [0.0; 2] };
            let mut wet = self.tape.read(wobble);
            let read = wet;
            if drive > 0.0 {
                wet = wet.map(|x| (x * drive).tanh() / drive);
            }
            let bent = wet;
            for (side, x) in wet.iter_mut().enumerate() {
                *x = self.cuts.run(*x, side);
            }
            let dry = [buf.l[i] as f64, buf.r[i] as f64];
            let fed = wet.map(|x| contain(x * feedback));
            // Bouncing, all of it goes in on the left and each side sends its echo to the other.
            let bounce = self.bounce;
            let sent = [dry[0] + ((dry[0] + dry[1]) * 0.5 - dry[0]) * bounce, dry[1] * (1.0 - bounce)];
            if own {
                self.rounds.read(&self.tape, gains(bent, read), &self.cuts);
                self.rounds.write(&self.tape, sent, gains(fed, wet.map(|x| x * feedback)), bounce, feedback);
                for k in 0..d::ECHOES {
                    let level = glide.at(d::ECHO + k, i, 0.0) / 100.0;
                    for (side, x) in wet.iter_mut().enumerate() {
                        let left = self.rounds.left[side][k];
                        *x += self.rounds.heard[side][k] * (d::heard(level, left) - left);
                    }
                }
            }
            self.tape.write([sent[0] + fed[0] + (fed[1] - fed[0]) * bounce, sent[1] + fed[1] + (fed[0] - fed[1]) * bounce]);
            // The echoes duck under the dry while it plays.
            self.env = (self.env * duck_release).max(dry[0].abs()).max(dry[1].abs());
            let heard = 1.0 - duck * ((20.0 * self.env.max(1e-6).log10() + 40.0) / 30.0).clamp(0.0, 1.0);
            self.heard += (heard - self.heard) * duck_attack;
            let wet = stereo::widen(wet, width).map(|x| x * self.heard);
            buf.l[i] = (dry[0] * (1.0 - mix) + wet[0] * mix) as f32;
            buf.r[i] = (dry[1] * (1.0 - mix) + wet[1] * mix) as f32;
        }
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: 1.0, ..Default::default() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::{Biquad, SLICE};

    const RATE: f64 = 48000.0;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut dev = crate::model::Device::create("Delay", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            dev.params[*i].value = dev.params[*i].normalize(*v);
        }
        dev.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// Only the echoes (no dry), 200 ms apart, with `edits`.
    fn echoes_only(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut e = vec![(d::SYNC, 0.0), (d::TIME, 200.0), (d::FEEDBACK, 60.0), (d::MIX, 100.0)];
        e.extend_from_slice(edits);
        values(&e)
    }

    /// `seconds` of `input` (each sample from its time) through a delay at `rate`, with the settings
    /// and tempo `at` gives for each block's time.
    fn moving(rate: f64, seconds: f64, input: impl Fn(f64) -> [f64; 2], at: impl Fn(f64) -> (Vec<f32>, f64)) -> [Vec<f64>; 2] {
        let mut delay = Delay::new(rate);
        let mut out = [Vec::new(), Vec::new()];
        for frame in (0..(seconds * rate) as u64).step_by(SLICE) {
            let mut buf = Block::default();
            for i in 0..SLICE {
                let [l, r] = input((frame + i as u64) as f64 / rate);
                (buf.l[i], buf.r[i]) = (l as f32, r as f32);
            }
            let (params, tempo) = at(frame as f64 / rate);
            let ctx = Context { sample_rate: rate as f32, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo, playing: true, frame, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            delay.process(&ctx, &params, &mut buf);
            out[0].extend(buf.l.iter().map(|v| *v as f64));
            out[1].extend(buf.r.iter().map(|v| *v as f64));
        }
        out
    }

    /// The same with the settings `params` at 120 BPM throughout.
    fn through(params: &[f32], seconds: f64, input: impl Fn(f64) -> [f64; 2]) -> [Vec<f64>; 2] {
        moving(RATE, seconds, input, |_| (params.to_vec(), 120.0))
    }

    fn click(t: f64) -> [f64; 2] {
        [if t == 0.0 { 1.0 } else { 0.0 }; 2]
    }

    /// A sine on both sides, for `length` seconds from the start, coming in and going softly.
    fn tone(hz: f64, amplitude: f64, length: f64) -> impl Fn(f64) -> [f64; 2] {
        move |t| [(TAU * hz * t).sin() * amplitude * (t.min(length - t) / 0.01).clamp(0.0, 1.0); 2]
    }

    fn rms(x: &[f64]) -> f64 {
        (x.iter().map(|v| v * v).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    fn top(x: &[f64]) -> f64 {
        x.iter().fold(0.0, |m, v| m.max(v.abs()))
    }

    fn db(x: f64) -> f64 {
        20.0 * x.max(1e-9).log10()
    }

    /// `x` from `from` to `to` seconds.
    fn cut(x: &[f64], from: f64, to: f64) -> &[f64] {
        &x[(from * RATE) as usize..(to * RATE) as usize]
    }

    /// The sample of the loudest echo between `from` and `to` seconds, and its level.
    fn echo(x: &[f64], from: f64, to: f64) -> (usize, f64) {
        let start = (from * RATE) as usize;
        cut(x, from, to).iter().enumerate().map(|(i, v)| (start + i, v.abs())).max_by(|p, q| p.1.total_cmp(&q.1)).unwrap()
    }

    /// The loudest there is above 6 kHz from `from` to `to` seconds, in dB: a click in a low tone.
    fn clicks(x: &[f64], from: f64, to: f64) -> f64 {
        let mut filters = [Biquad::default(); 3];
        filters.iter_mut().for_each(|f| f.highpass(6000.0, RATE));
        let high: Vec<f64> = x.iter().map(|v| filters.iter_mut().fold(*v, |v, f| f.run(v, 0))).collect();
        db(top(cut(&high, from, to)))
    }

    /// The lowest and highest pitch of a tone of `hz` from `from` to `to` seconds, in cents off it.
    fn bends(x: &[f64], hz: f64, from: f64, to: f64) -> (f64, f64) {
        let x = cut(x, from, to);
        let ups: Vec<f64> = (1..x.len()).filter(|&i| x[i - 1] <= 0.0 && x[i] > 0.0).map(|i| i as f64 - x[i] / (x[i] - x[i - 1])).collect();
        ups.windows(2).map(|w| 1200.0 * (RATE / (w[1] - w[0]) / hz).log2()).fold((f64::MAX, f64::MIN), |(lo, hi), c| (lo.min(c), hi.max(c)))
    }

    #[test]
    fn echoes_come_back_whole_however_often_they_go_round() {
        // Half a sample off at 44.1 kHz, 20 kHz lost 1.6 dB at every repeat.
        let rate = 44100.0;
        let params = echoes_only(&[(d::TIME, (4410.5 / rate * 1000.0) as f32), (d::FEEDBACK, 100.0)]);
        let [l, _] = moving(rate, 1.1, tone(20000.0, 0.5, 0.08), |_| (params.clone(), 120.0));
        let level = |k: usize| rms(&l[k * 4410 + 882..k * 4410 + 2646]);
        let lost = db(level(10) / level(1)) - 9.0 * db(0.98);
        assert!(lost.abs() < 0.1, "nine times round, {lost:.2} dB more than the feedback takes");
    }

    #[test]
    fn synced_echoes_follow_the_tempo_and_unsynced_ones_the_milliseconds() {
        let quarter = values(&[(d::DIVISION, 2.0), (d::MIX, 100.0), (d::FEEDBACK, 50.0)]);
        let at = |params: &[f32], tempo: f64, from: f64, to: f64| echo(&moving(RATE, 1.2, click, |_| (params.to_vec(), tempo))[0], from, to).0;
        assert_eq!(at(&quarter, 120.0, 0.4, 0.6), 24000, "a quarter at 120 bpm is half a second");
        assert_eq!(at(&quarter, 60.0, 0.9, 1.1), 48000, "and a second at 60");
        let dotted = values(&[(d::DIVISION, 3.0), (d::FEEL, 1.0), (d::MIX, 100.0)]);
        assert_eq!(at(&dotted, 120.0, 0.3, 0.45), 18000, "a dotted eighth at 120 is 0.375 s");
        let free = values(&[(d::SYNC, 0.0), (d::TIME, 100.0), (d::MIX, 100.0)]);
        assert_eq!(at(&free, 90.0, 0.05, 0.2), 4800, "unsynced it is 100 ms whatever the tempo");
    }

    #[test]
    fn another_note_value_fades_over_without_a_click_or_a_bend() {
        let to = |division: f32| values(&[(d::DIVISION, division), (d::MIX, 100.0), (d::FEEDBACK, 0.0)]);
        for (from, into) in [(2.0, 3.0), (3.0, 2.0)] {
            let [l, _] = moving(RATE, 3.0, tone(330.0, 0.4, 9.0), |t| (to(if t < 1.5 { from } else { into }), 120.0));
            // It read the line up to 24 times as fast on its way there: a chirp four octaves up and
            // clicks 22 dB under full scale.
            assert!(clicks(&l, 1.4, 2.8) < -70.0, "{from} to {into}: clicks at {:.1} dB", clicks(&l, 1.4, 2.8));
            let (low, high) = bends(&l, 330.0, 1.54, 2.8);
            assert!(low > -1.0 && high < 1.0, "{from} to {into}: once there, {low:.1} to {high:.1} cents off");
        }
        // An echo then comes where the new note value has it.
        let [l, _] = moving(RATE, 3.0, |t| click(t - 2.0), |t| (to(if t < 1.5 { 2.0 } else { 3.0 }), 120.0));
        assert_eq!(echo(&l, 2.1, 2.9).0, 108000);
    }

    #[test]
    fn turning_the_time_bends_what_is_on_its_way_by_as_much_as_it_changed() {
        let free = |ms: f32| echoes_only(&[(d::TIME, ms), (d::FEEDBACK, 0.0)]);
        for (from, to) in [(300.0, 600.0), (300.0, 330.0), (400.0, 200.0)] {
            let [l, _] = moving(RATE, 3.0, tone(330.0, 0.4, 9.0), |t| (free(if t < 1.0 { from } else { to }), 120.0));
            // From 300 to 330 ms it swung from 2150 cents under to 230 over.
            let (low, high) = bends(&l, 330.0, 0.9, 2.9);
            let asked = 1200.0 * (from as f64 / to as f64).log2();
            assert!((low - asked.min(0.0)).abs() < 5.0 && (high - asked.max(0.0)).abs() < 5.0, "{from} to {to}: {low:.0} to {high:.0} cents, asked for {asked:.0}");
            assert!(clicks(&l, 0.9, 2.9) < -70.0, "{from} to {to}: clicks at {:.1} dB", clicks(&l, 0.9, 2.9));
            // The last of what was on its way comes out after the new time, and all is as it was.
            let (low, high) = bends(&l, 330.0, 1.35 + to as f64 / 1000.0, 2.9);
            assert!(low > -1.0 && high < 1.0, "{from} to {to}: {low:.1} to {high:.1} cents off for good");
        }
    }

    #[test]
    fn a_synced_echo_falls_on_its_beat_whatever_the_tempo_does_meanwhile() {
        // A click on every beat, from 120 BPM down to 100 at 2.2 s, and up to 160 over 4 s.
        let tempos: [&dyn Fn(f64) -> f64; 2] = [&|t| if t < 2.2 { 120.0 } else { 100.0 }, &|t| 120.0 + 10.0 * t.min(4.0)];
        for (which, tempo) in tempos.into_iter().enumerate() {
            let mut beats = vec![0.0];
            for i in 0..(5.0 * RATE) as usize {
                beats.push(beats[i] + tempo((i / SLICE * SLICE) as f64 / RATE) / 60.0 / RATE);
            }
            let played = |i: usize| i == 0 || beats[i].floor() > beats[i - 1].floor();
            let quarter = values(&[(d::DIVISION, 2.0), (d::MIX, 100.0), (d::FEEDBACK, 0.0)]);
            let [l, _] = moving(RATE, 4.9, |t| [if played((t * RATE).round() as usize) { 1.0 } else { 0.0 }; 2], |t| (quarter.clone(), tempo(t)));
            for beat in 1..(beats[(4.8 * RATE) as usize]) as usize {
                let due = beats.iter().position(|b| *b >= beat as f64).unwrap();
                let (at, level) = echo(&l, due as f64 / RATE - 0.1, (due as f64 / RATE + 0.1).min(4.9));
                // The one on its way as the tempo changed came 90 ms late; up the ramp all came 7 ms early.
                let off = (at as f64 - due as f64) / RATE * 1000.0;
                assert!(level > 0.4 && off.abs() < [6.5, 1.5][which], "beat {beat}: {off:.1} ms off at {level:.2}");
            }
        }
    }

    #[test]
    fn nothing_turned_while_it_plays_clicks() {
        let quarter = |edits: &[(usize, f32)]| {
            let mut e = vec![(d::DIVISION, 2.0), (d::MIX, 100.0), (d::FEEDBACK, 30.0)];
            e.extend_from_slice(edits);
            values(&e)
        };
        // Clicks at -17 dB for the offset, -17 and -21 for Ping-Pong going on and off, -36 for the depth.
        for (what, from, to) in [
            ("the offset", vec![], vec![(d::OFFSET, 30.0)]),
            ("ping-pong on", vec![], vec![(d::MODE, 1.0)]),
            ("ping-pong off", vec![(d::MODE, 1.0)], vec![]),
            ("the wobble", vec![], vec![(d::MOD_DEPTH, 5.0)]),
            ("the high cut", vec![], vec![(d::HIGH_CUT, 19000.0)]),
            ("the low cut", vec![], vec![(d::LOW_CUT, 40.0)]),
            ("saturation", vec![], vec![(d::SATURATION, 50.0)]),
        ] {
            let [l, r] = moving(RATE, 3.0, |t| [0.4 * (TAU * 330.0 * t).sin(), 0.4 * (TAU * 330.0 * t).cos() * (t * 100.0).min(1.0)], |t| (quarter(if t < 1.5 { &from } else { &to }), 120.0));
            let worst = clicks(&l, 1.4, 2.9).max(clicks(&r, 1.4, 2.9));
            assert!(worst < -54.0, "{what}: {worst:.1} dB");
        }
    }

    #[test]
    fn ping_pong_bounces_the_echoes_between_the_sides() {
        let ping = values(&[(d::DIVISION, 2.0), (d::MIX, 100.0), (d::FEEDBACK, 60.0), (d::MODE, d::PING_PONG as f32)]);
        let [l, r] = through(&ping, 1.2, click);
        assert!(echo(&l, 0.45, 0.55).1 > 0.3 && echo(&r, 0.45, 0.55).1 < 1e-3, "the first echo is on the left");
        assert!(echo(&r, 0.95, 1.05).1 > 0.15 && echo(&l, 0.95, 1.05).1 < 1e-3, "the second on the right");
        let narrow = values(&[(d::DIVISION, 2.0), (d::MIX, 100.0), (d::FEEDBACK, 60.0), (d::MODE, d::PING_PONG as f32), (d::WIDTH, 0.0)]);
        let [l, r] = through(&narrow, 0.6, click);
        assert!((echo(&l, 0.45, 0.55).1 - echo(&r, 0.45, 0.55).1).abs() < 1e-6, "no width puts them in the middle");
        let stereo = values(&[(d::DIVISION, 2.0), (d::MIX, 100.0)]);
        let [l, r] = through(&stereo, 0.6, click);
        assert!(echo(&l, 0.45, 0.55).1 > 0.5 && echo(&r, 0.45, 0.55).1 > 0.5, "stereo echoes each side");
    }

    #[test]
    fn the_cuts_shape_every_echo_a_little_more_each() {
        let echoes = |edits: &[(usize, f32)], hz: f64| {
            let [l, _] = through(&echoes_only(edits), 0.7, tone(hz, 0.5, 0.1));
            [db(rms(cut(&l, 0.2, 0.3))), db(rms(cut(&l, 0.4, 0.5)))]
        };
        for (edit, hz) in [((d::LOW_CUT, 800.0), 100.0), ((d::HIGH_CUT, 1500.0), 6000.0)] {
            let (cut, open) = (echoes(&[edit], hz), echoes(&[], hz));
            // The first echo came through as bright and full as the dry, whatever they were set to.
            assert!(cut[0] < open[0] - 9.0, "{hz} Hz: the first echo at {:.1} dB, {:.1} uncut", cut[0], open[0]);
            assert!(cut[1] < open[1] - 18.0, "{hz} Hz: the second at {:.1} dB, {:.1} uncut", cut[1], open[1]);
        }
    }

    #[test]
    fn the_offset_wobble_and_duck_move_the_echoes() {
        // Offset: the right side's echo comes later.
        let [l, r] = through(&echoes_only(&[(d::OFFSET, 50.0), (d::FEEDBACK, 0.0)]), 0.5, click);
        assert_eq!((echo(&l, 0.1, 0.45).0, echo(&r, 0.1, 0.45).0), (9600, 14400));
        // Modulation wobbles the echo's pitch; without it the echo is a steady tone.
        let wobble = |depth: f32| {
            let [l, _] = through(&echoes_only(&[(d::MOD_DEPTH, depth), (d::MOD_RATE, 4.0), (d::FEEDBACK, 0.0)]), 0.8, tone(1000.0, 0.5, 0.5));
            let (low, high) = bends(&l, 1000.0, 0.25, 0.65);
            high - low
        };
        assert!(wobble(5.0) > 200.0 && wobble(0.0) < 0.1, "{:.1} cents with it, {:.1} without", wobble(5.0), wobble(0.0));
        // Ducked, the echoes are held down while the dry plays.
        let ducked = |duck: f32| db(rms(cut(&through(&echoes_only(&[(d::DUCK, duck)]), 1.0, tone(500.0, 0.5, 9.0))[0], 0.5, 1.0)));
        assert!(ducked(100.0) < ducked(0.0) - 15.0, "{:.1} dB ducked against {:.1}", ducked(100.0), ducked(0.0));
    }

    #[test]
    fn echoes_give_way_to_the_dry_without_a_click() {
        // A held tone's echo is playing when a low note comes in: it was shut off in a millisecond,
        // clicking at -58 dB.
        let params = echoes_only(&[(d::TIME, 500.0), (d::FEEDBACK, 0.0), (d::DUCK, 100.0)]);
        let (held, low) = (tone(200.0, 0.4, 0.45), tone(50.0, 0.5, 9.0));
        let [l, _] = through(&params, 1.2, |t| [held(t)[0] + low(t - 0.75)[0]; 2]);
        assert!(clicks(&l, 0.7, 0.85) < -90.0, "{:.1} dB", clicks(&l, 0.7, 0.85));
        assert!(db(rms(cut(&l, 0.8, 0.9))) < -90.0, "and they are out of the way: {:.1} dB", db(rms(cut(&l, 0.8, 0.9))));
    }

    #[test]
    fn saturation_rounds_echoes_off_and_leaves_how_long_they_go_on() {
        let after = |saturation: f32, from: f64| {
            let [l, _] = through(&echoes_only(&[(d::SATURATION, saturation), (d::FEEDBACK, 70.0)]), 6.0, tone(300.0, 0.9, 0.1));
            (db(rms(cut(&l, from, from + 0.1))), top(cut(&l, from, from + 0.1)))
        };
        // Loud ones are held under one over the drive.
        assert!(after(100.0, 0.2).1 < 0.4 && after(0.0, 0.2).1 > 0.8);
        // It turned the loop up by as much as twice: at a feedback of 70% they never died, but came up
        // to a drone at -13 dB and stayed. Soft, they now lose what the feedback takes each time.
        for saturation in [25.0, 100.0] {
            let lost = after(saturation, 2.0).0 - after(saturation, 5.0).0;
            assert!((lost + 15.0 * db(0.7)).abs() < 1.0, "at {saturation}% fifteen repeats lose {lost:.1} dB");
        }
    }

    #[test]
    fn a_long_feedback_neither_runs_away_nor_gathers_an_offset() {
        // A kick on every beat, 0.8 at the most, twenty seconds of it at full feedback: the echoes
        // added up to 13 times full scale.
        let kick = |t: f64| {
            let since = t % 0.5;
            [0.8 * (TAU * 55.0 * since).sin() * (-12.0 * since).exp(); 2]
        };
        let full = values(&[(d::MIX, 100.0), (d::FEEDBACK, 100.0)]);
        let [l, _] = through(&full, 20.0, kick);
        assert!(top(&l) < 2.8, "{:.1} times full scale", top(&l));
        // And what is only ever pushed one way piled up to an offset of 1.2.
        let [l, _] = through(&full, 20.0, |t| [0.3 * (-20.0 * (t % 0.5)).exp(); 2]);
        let last = cut(&l, 18.0, 20.0);
        let mean = last.iter().sum::<f64>() / last.len() as f64;
        assert!(mean.abs() < 0.001, "an offset of {mean:.3}");
        // Under full scale it is left alone.
        assert_eq!((contain(0.99), contain(-1.0)), (0.99, -1.0));
        // A deep note goes round as long as the rest: nothing to hear is taken with the offset.
        let low = through(&full, 6.0, tone(40.0, 0.5, 0.24))[0].clone();
        let lost = db(rms(cut(&low, 2.75, 3.0)) / rms(cut(&low, 0.25, 0.5))) - 10.0 * db(0.98);
        assert!(lost > -0.6, "40 Hz loses {lost:.2} dB more in ten repeats");
    }

    #[test]
    fn a_short_wobbling_echo_reads_nothing_that_is_not_there_yet() {
        // Swinging to less than the read reaches ahead, it took in what the line had from 6 s before:
        // 24 dB under full scale here, long after the tone.
        let params = echoes_only(&[(d::TIME, 1.0), (d::FEEDBACK, 0.0), (d::MOD_DEPTH, 10.0), (d::MOD_RATE, 8.0)]);
        let [l, r] = through(&params, 7.5, tone(3000.0, 0.5, 1.0));
        let left = top(cut(&l, 5.0, 7.5)).max(top(cut(&r, 5.0, 7.5)));
        assert!(left < 1e-9, "{:.1} dB of it", db(left));
    }

    /// Percent levels of the echoes from the first on.
    fn own(levels: &[f32]) -> Vec<(usize, f32)> {
        levels.iter().enumerate().map(|(k, v)| (d::ECHO + k, *v)).collect()
    }

    /// Settings with something of everything the echoes go through, `which` of them.
    fn varied(which: usize) -> Vec<(usize, f32)> {
        let all = [
            vec![],
            vec![(d::MODE, 1.0), (d::OFFSET, 20.0), (d::WIDTH, 60.0)],
            vec![(d::SATURATION, 80.0), (d::FEEDBACK, 95.0), (d::HIGH_CUT, 4000.0), (d::LOW_CUT, 150.0)],
            vec![(d::MOD_DEPTH, 3.0), (d::MOD_RATE, 2.0), (d::DUCK, 70.0), (d::MIX, 40.0)],
            vec![(d::MODE, 1.0), (d::MOD_DEPTH, 2.0), (d::SATURATION, 40.0), (d::FEEDBACK, 100.0), (d::HIGH_CUT, 8000.0)],
        ];
        all[which % all.len()].clone()
    }

    /// Hits and a held chord, loud, another on each side.
    fn busy(t: f64) -> [f64; 2] {
        let since = t % 0.17;
        let hit = 0.7 * (TAU * 90.0 * since).sin() * (-20.0 * since).exp();
        [hit + 0.3 * (TAU * 331.0 * t).sin(), hit * 0.5 + 0.3 * (TAU * 1507.0 * t).sin()]
    }

    #[test]
    fn each_echo_is_as_loud_as_its_level_says_and_leaves_the_others() {
        let plain = through(&echoes_only(&[]), 2.4, click)[0].clone();
        let level = |x: &[f64], k: usize| echo(x, 0.2 * k as f64 - 0.05, 0.2 * k as f64 + 0.05).1;
        for k in 1..=d::ECHOES {
            for (set, times) in [(-100.0, 0.0), (-50.0, 0.5), (50.0, f64::NAN), (100.0, f64::NAN)] {
                let mut levels = [0.0; d::ECHOES];
                levels[k - 1] = set;
                let one = through(&echoes_only(&own(&levels)), 2.4, click)[0].clone();
                for j in 1..=11 {
                    let was = level(&plain, j);
                    // Over the feedback's 60%, on the way to four times the sound. The low cut has a click dip a
                    // little under nothing after it, which the next is in.
                    let given = 0.6f64.powi(j as i32 - 1);
                    let should = match j == k {
                        false => was,
                        true if times.is_nan() => was * d::heard(set as f64 / 100.0, given) / given,
                        true => was * times,
                    };
                    assert!((level(&one, j) - should).abs() < 2e-3, "echo {k} at {set}%: the {j}th at {:.5}, not {should:.5}", level(&one, j));
                }
            }
        }
    }

    #[test]
    fn with_no_feedback_an_echo_turned_up_is_heard() {
        let params = echoes_only(&[vec![(d::FEEDBACK, 0.0)], own(&[-100.0, 0.0, 50.0])].concat());
        let l = &through(&params, 2.0, click)[0];
        let level = |k: usize| echo(l, 0.2 * k as f64 - 0.05, 0.2 * k as f64 + 0.05).1;
        assert!(level(1) < 1e-3 && level(2) < 1e-3 && level(4) < 1e-3, "only the third");
        assert!((level(3) - 1.0).abs() < 0.05, "half way up as loud as the sound: {:.3}", level(3));
    }

    #[test]
    fn all_echoes_turned_down_leave_nothing_whatever_they_go_through() {
        // For as long as nothing has gone round more than eight times, all of them kept apart are what is on
        // the line, bent, bounced, cut, wobbling and moved in time together.
        for which in 0..5 {
            for moves in [false, true] {
                let at = |levels: &[f32]| {
                    let edits = [varied(which), own(levels), vec![(d::DUCK, 0.0)]].concat();
                    move |t: f64| (echoes_only(&[edits.clone(), vec![(d::TIME, if moves && t > 0.5 { 230.0 } else { 200.0 }), (d::FEEDBACK, if moves && t > 0.6 { 80.0 } else { 90.0 })]].concat()), 120.0)
                };
                let wet = |levels: &[f32]| {
                    let [l, _] = moving(RATE, 1.55, |t| if t < 1.0 { busy(t) } else { [0.0; 2] }, at(levels));
                    let mix = if which == 3 { 0.4 } else { 1.0 };
                    l.iter().enumerate().map(|(i, x)| x - (1.0 - mix) * if i < RATE as usize { busy(i as f64 / RATE)[0] } else { 0.0 }).collect::<Vec<_>>()
                };
                let left = db(rms(&wet(&[-100.0; d::ECHOES])) / rms(&wet(&[])));
                println!("{which} {moves}: {left:.1} dB left");
                assert!(left < if moves { -45.0 } else { -80.0 }, "settings {which}, moving {moves}: {left:.1} dB left");
            }
        }
    }

    #[test]
    fn levels_moved_while_it_plays_dont_click() {
        for (from, to) in [(0.0, -100.0), (-100.0, 0.0), (0.0, 60.0), (60.0, -100.0)] {
            let at = |t: f64| {
                // Over 50 ms, as a dragged handle or automation moves it.
                let level = from + (to - from) * ((t - 1.5) / 0.05).clamp(0.0, 1.0) as f32;
                (echoes_only(&own(&[level, 0.0, level])), 120.0)
            };
            let [l, r] = moving(RATE, 3.0, |t| [0.2 * (TAU * 330.0 * t).sin(), 0.2 * (TAU * 330.0 * t).cos() * (t * 100.0).min(1.0)], at);
            let worst = clicks(&l, 1.4, 2.9).max(clicks(&r, 1.4, 2.9));
            println!("{from} to {to}: {worst:.1} dB");
            assert!(worst < -60.0, "{from} to {to}: {worst:.1} dB");
        }
    }

    #[test]
    fn put_back_the_echoes_are_the_very_ones_they_were() {
        let at = |own_level: f32| move |t: f64| (echoes_only(&own(&[0.0, if t < 0.5 { own_level } else { 0.0 }])), 120.0);
        let (was, is) = (moving(RATE, 5.0, busy, at(0.0)), moving(RATE, 5.0, busy, at(-100.0)));
        assert_ne!(was[0][..24000], is[0][..24000]);
        assert_eq!(was[0][24064..], is[0][24064..]);
    }
}
