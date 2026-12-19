//! The Time device: plays its input from another moment, as its cycle's shape says (see
//! `model::Cycle`). It keeps what it has heard since the song last jumped and reads it back at the
//! moment the shape gives for each sample: on as it comes, held, slower, or backwards. Input it
//! has not heard yet, ahead of now, holds at now; input from before the song jumped is silence.
//! Stopped, it keeps to the clock live playing keeps then, so what is played live still goes
//! through it.

use super::dsp::{Block, Context, Effect, Glides, param};
use crate::model::{AutomationPoint, Cycle, time};

/// Seconds of input kept: two cycles of four bars at 96 BPM.
const KEPT: f64 = 20.0;
/// Most points a shape is followed with.
const POINTS: usize = 512;
/// A read that lands this many samples away from where the last one was heading is a jump, and
/// fades over from the old place.
const JUMP: f64 = 32.0;

pub struct Time {
    /// What it heard, as it came (32 bit, so kept as it was).
    buffer: [Vec<f32>; 2],
    /// Samples written since the device started.
    written: u64,
    /// Samples written since the song last jumped: how far back can be played.
    heard: u64,
    /// The song's beat the next block should start at, while it plays on.
    expected: Option<f64>,
    length: f64,
    points: Vec<AutomationPoint>,
    /// Where the last sample was read, in samples written, and how far it moved.
    read: Option<(f64, f64)>,
    /// A jump fading out: where the old place has got to, how fast it moves, samples left and all.
    fade: Option<(f64, f64, u32, u32)>,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Time {
    pub fn new(sample_rate: f64) -> Self {
        let len = (sample_rate * KEPT) as usize + 4;
        let straight = Cycle::straight(4.0);
        let mut points = Vec::with_capacity(POINTS);
        points.extend_from_slice(&straight.points);
        Self { buffer: [vec![0.0; len], vec![0.0; len]], written: 0, heard: 0, expected: None, length: straight.length, points, read: None, fade: None, glides: Glides::new(), last: None }
    }

    /// What was written at `at` (counting from the start), between samples as clips are read, read
    /// moving `speed` samples a sample (faster than they came, lowpassed so nothing folds back); or
    /// silence when it was not heard since the song jumped or is not written yet. Past the newest it
    /// holds at the newest.
    fn sample(&self, at: f64, speed: f64) -> [f64; 2] {
        let (first, last) = (self.written - self.heard, self.written - 1);
        if !(first as f64..=last as f64).contains(&at) {
            return [0.0, 0.0];
        }
        let len = self.buffer[0].len() as u64;
        super::stretch::sinc(at, speed, |k| {
            if k < first as i64 {
                return [0.0; 2];
            }
            let j = ((k as u64).min(last) % len) as usize;
            [self.buffer[0][j] as f64, self.buffer[1][j] as f64]
        })
    }
}

impl Effect for Time {
    fn follow(&mut self, cycle: &Cycle) {
        self.length = cycle.length;
        if self.points[..] != cycle.points[..cycle.points.len().min(POINTS)] {
            self.points.clear();
            self.points.extend_from_slice(&cycle.points[..cycle.points.len().min(POINTS)]);
        }
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let input = super::dsp::peak(buf, ctx.len);
        let len = self.buffer[0].len() as u64;
        // Jumped elsewhere in the song, or from the song's clock to the one live playing keeps while
        // it is stopped (or back), what was heard is no longer behind the playhead.
        let jumped = self.expected.is_none_or(|e| (ctx.beat - e).abs() > ctx.beats_per_sample * 2.0 + 1e-9);
        if ctx.beats_per_sample <= 0.0 || jumped {
            self.heard = 0;
            self.read = None;
            self.fade = None;
        }
        let smooth = ((param(params, time::SMOOTH, 6.0) / 1000.0 * ctx.sample_rate as f64) as u32).max(1);
        let glide = self.glides.begin(params, ctx.len);
        for i in 0..ctx.len {
            let w = (self.written % len) as usize;
            self.buffer[0][w] = buf.l[i];
            self.buffer[1][w] = buf.r[i];
            let dry = [buf.l[i] as f64, buf.r[i] as f64];
            self.written += 1;
            self.heard = (self.heard + 1).min(len - 4);
            let beat = ctx.beat + i as f64 * ctx.beats_per_sample;
            let delay = back_at(&ctx.swing, self.length, &self.points, beat) / ctx.beats_per_sample;
            let at = self.written as f64 - 1.0 - delay;
            // A jump fades over from where the read was heading, once (a shape's steep line jumps every
            // sample down it); the read's speed is taken to go on as it was, so where it lands isn't a
            // jump again.
            let speed = match self.read {
                Some((last, speed)) if (at - (last + speed)).abs() > JUMP => {
                    if self.fade.is_none() {
                        self.fade = Some((last + speed, speed, smooth, smooth));
                    }
                    speed
                }
                Some((last, _)) => at - last,
                None => 1.0,
            };
            self.read = Some((at, speed));
            let mut wet = self.sample(at, speed.abs());
            if let Some((old, speed, left, all)) = self.fade {
                let k = left as f64 / all as f64;
                let was = self.sample(old.min(self.written as f64 - 1.0), speed.abs());
                for c in 0..2 {
                    wet[c] = wet[c] * (1.0 - k) + was[c] * k;
                }
                self.fade = (left > 1).then_some((old + speed, speed, left - 1, all));
            }
            let mix = (glide.at(time::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
            buf.l[i] = (dry[0] * (1.0 - mix) + wet[0] * mix) as f32;
            buf.r[i] = (dry[1] * (1.0 - mix) + wet[1] * mix) as f32;
        }
        self.expected = Some(ctx.beat + ctx.len as f64 * ctx.beats_per_sample);
        self.last = Some(super::Probe { input, output: super::dsp::peak(buf, ctx.len), gain: 1.0, ..Default::default() });
    }
}

/// How far back, in beats as heard, the cycle plays at `beat`: it is on the grid, so it is read
/// where the song is written (as modulators are) and the moment it reaches back to is heard
/// through the swing too.
fn back_at(swing: &crate::model::Groove, length: f64, points: &[AutomationPoint], beat: f64) -> f64 {
    let written = swing.written(beat);
    (beat - swing.heard(written - time::delay_at(length, points, written))).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(beat: f64, frame: u64) -> Context {
        // 120 BPM at 48 kHz.
        Context { sample_rate: 48000.0, beat, position: beat, beats_per_sample: 2.0 / 48000.0, len: super::super::dsp::SLICE, tempo: 120.0, playing: true, frame, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 }
    }

    /// Plays a ramp (each sample its own index) through the device for `beats`, from the song's
    /// start, and gives what came out.
    fn run(cycle: &Cycle, beats: f64) -> Vec<f32> {
        run_on(cycle, beats, true)
    }

    /// `playing`: false runs it on the clock live playing keeps while the song is stopped.
    fn run_on(cycle: &Cycle, beats: f64, playing: bool) -> Vec<f32> {
        run_input(cycle, beats, playing, 0.0, |n| n as f32)
    }

    /// The map of a built-in preset, over a bar.
    fn shaped(name: &str) -> Cycle {
        let mut device = crate::model::Device::create("Time", crate::model::Uid(0)).unwrap();
        let preset = crate::presets::built_in("Time").into_iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no {name} preset"));
        assert!(preset.apply(&mut device).is_empty());
        device.cycle.unwrap()
    }

    /// The same with jumps faded over `smooth` ms and `input` giving sample `n` of what goes in.
    fn run_input(cycle: &Cycle, beats: f64, playing: bool, smooth: f32, input: impl Fn(u64) -> f32) -> Vec<f32> {
        let mut time = Time::new(48000.0);
        time.follow(cycle);
        let params = [smooth, 100.0];
        let (mut out, mut n) = (Vec::new(), 0u64);
        let mut beat = 0.0;
        while beat < beats {
            let c = Context { playing, ..ctx(beat, n) };
            let mut block = Block::default();
            for i in 0..c.len {
                block.l[i] = input(n + i as u64);
                block.r[i] = block.l[i];
            }
            time.process(&c, &params, &mut block);
            out.extend_from_slice(&block.l[..c.len]);
            n += c.len as u64;
            beat += c.len as f64 * c.beats_per_sample;
        }
        out
    }

    #[test]
    fn the_straight_shape_plays_the_input_as_it_comes() {
        let out = run(&Cycle::straight(4.0), 9.0);
        for (i, v) in out.iter().enumerate().skip(10) {
            assert!((v - i as f32).abs() < 1.0, "sample {i}: {v}");
        }
    }

    #[test]
    fn stopped_it_shapes_what_is_played_live_as_it_does_the_song() {
        let cycle = shaped("Reverse");
        assert_eq!(run_on(&cycle, 8.0, false), run(&cycle, 8.0));
    }

    #[test]
    fn going_down_plays_the_cycle_before_backwards() {
        let out = run(&shaped("Reverse"), 8.0);
        let bar = 96000usize;
        // In the second cycle, a quarter of the way in: the cycle before, a quarter from its end.
        let at = bar + bar / 4;
        assert!((out[at] - (bar - bar / 4) as f32).abs() < 2.0, "{}", out[at]);
        assert!(out[at + 100] < out[at], "and going back");
        assert!(out[bar / 2].abs() < 1e-6, "before anything was heard there is silence");
    }

    #[test]
    fn a_flat_shape_holds_and_half_speed_slows() {
        let freeze = run(&shaped("Freeze"), 4.0);
        // The map's values are f32: read back along a slope, the place read wanders by hundredths
        // of a sample.
        let odd: Vec<_> = freeze.iter().enumerate().skip(50_000).take(45_000).filter(|(_, v)| (**v - freeze[50_000]).abs() > 0.05).take(5).collect();
        assert!(odd.is_empty(), "held at the cycle's start: {} then {odd:?}", freeze[50_000]);
        let half = run(&shaped("Half Speed"), 4.0);
        assert!((half[80_000] - 40_000.0).abs() < 2.0, "{}", half[80_000]);
    }

    #[test]
    fn half_speed_keeps_the_top_end_and_adds_nothing() {
        // A 10 kHz tone at half speed is a 5 kHz one at its level. Read by straight lines between
        // samples, every other one fell halfway and came out 2 dB down, which made copies around it.
        let tone = |n: u64| (0.5 * (std::f64::consts::TAU * 10000.0 * n as f64 / 48000.0).sin()) as f32;
        let half = run_input(&shaped("Half Speed"), 4.0, true, 0.0, tone);
        let part = &half[50_000..58_192];
        let level = (part.iter().map(|v| v * v).sum::<f32>() / part.len() as f32).sqrt() * std::f32::consts::SQRT_2;
        assert!((level - 0.5).abs() < 0.005, "at its level: {level}");
        let other = super::super::measure::folded(part, 5000.0, 48000.0);
        assert!(other < 1e-4, "{:.1} dB isn't the tone", super::super::measure::db(other));
    }

    #[test]
    fn a_jump_fades_over_from_where_the_read_was_heading() {
        let out = run_input(&shaped("Stutter"), 8.0, true, 6.0, |n| n as f32);
        // On a ramp, a fade over 6 ms (288 samples) between places at most 72000 apart moves at most
        // 250 a sample. A jump faded again from where it landed read on at its jump's speed: from
        // nowhere it had been.
        let most = out.windows(2).skip(1000).fold(0f32, |m, w| m.max((w[1] - w[0]).abs()));
        assert!(most < 300.0, "a step of {most}");
    }

    #[test]
    fn rising_catches_up_to_now() {
        // Half speed through the first half of the bar, then quicker, back at now by its end.
        let out = run(&shaped("Slow Then Catch Up"), 4.0);
        let bar = 96000usize;
        assert!((out[bar / 2] - (bar / 4) as f32).abs() < 2.0, "a quarter of a bar back half way: {}", out[bar / 2]);
        assert!((out[bar - 1] - (bar - 1) as f32).abs() < 2.0, "at now by its end: {}", out[bar - 1]);
        // Every step of the map is an eighth of a cycle back: a line one step down over the bar
        // plays at seven eighths of the pace.
        let step = Cycle { length: 4.0, points: vec![AutomationPoint::new(0.0, 1.0), AutomationPoint::new(4.0, 1.0 - 1.0 / 16.0)] };
        let out = run(&step, 4.0);
        assert!((out[bar - 1] - (bar as f32 * 7.0 / 8.0)).abs() < 2.0, "{}", out[bar - 1]);
    }

    #[test]
    fn the_cycle_is_read_and_reaches_back_through_the_swing() {
        // A sixteenth back, written, all the way through.
        let length = 4.0;
        let value = 1.0 - 0.25 / (time::REACH * length) as f32;
        let points = vec![AutomationPoint::new(0.0, value), AutomationPoint::new(length, value)];
        let straight = crate::model::Groove::default();
        assert!((back_at(&straight, length, &points, 0.25) - 0.25).abs() < 1e-9, "straight, a sixteenth back");
        // Full swing on sixteenths: the second of each pair heard a third of one late.
        let swung = crate::model::Groove { origin: 0.0, unit: 0.25, amount: 1.0 };
        let late = swung.heard(0.25);
        assert!(late > 0.25 + 1e-6, "the second sixteenth comes late");
        assert!((back_at(&swung, length, &points, late) - late).abs() < 1e-9, "from the late sixteenth a written one back is the first, heard at 0");
    }
}
