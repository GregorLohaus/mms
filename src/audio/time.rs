//! The Time device: plays its input from another moment, as its cycle's shape says (see
//! `model::Cycle`). It keeps what it has heard since the song last jumped and reads it back at the
//! moment the shape gives for each sample: on as it comes, held, slower, or backwards. Input it
//! has not heard yet, ahead of now, holds at now; input from before the song jumped is silence.
//! Stopped, it keeps to the clock live playing keeps then, so what is played live still goes
//! through it.

use super::dsp::{Block, Context, Effect, param};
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
    last: Option<super::Probe>,
}

impl Time {
    pub fn new(sample_rate: f64) -> Self {
        let len = (sample_rate * KEPT) as usize + 4;
        let straight = Cycle::straight(4.0);
        let mut points = Vec::with_capacity(POINTS);
        points.extend_from_slice(&straight.points);
        Self { buffer: [vec![0.0; len], vec![0.0; len]], written: 0, heard: 0, expected: None, length: straight.length, points, read: None, fade: None, last: None }
    }

    /// The sample written at `at` (counting from the start, fractions between), or silence when it
    /// was not heard since the song jumped or is not written yet.
    fn sample(&self, at: f64) -> [f64; 2] {
        let newest = self.written as f64 - 1.0;
        let oldest = (self.written - self.heard) as f64;
        if !(oldest..=newest).contains(&at) {
            return [0.0, 0.0];
        }
        let len = self.buffer[0].len() as u64;
        let (i, frac) = (at.floor() as u64, at - at.floor());
        let next = (i + 1).min(newest as u64);
        std::array::from_fn(|c| {
            let (a, b) = (self.buffer[c][(i % len) as usize] as f64, self.buffer[c][(next % len) as usize] as f64);
            a + (b - a) * frac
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
        let mix = (param(params, time::MIX, 100.0) / 100.0).clamp(0.0, 1.0);
        for i in 0..ctx.len {
            let w = (self.written % len) as usize;
            self.buffer[0][w] = buf.l[i];
            self.buffer[1][w] = buf.r[i];
            let dry = [buf.l[i] as f64, buf.r[i] as f64];
            self.written += 1;
            self.heard = (self.heard + 1).min(len - 4);
            let beat = ctx.beat + i as f64 * ctx.beats_per_sample;
            let delay = time::delay_at(self.length, &self.points, beat) / ctx.beats_per_sample;
            let at = self.written as f64 - 1.0 - delay;
            if let Some((last, speed)) = self.read
                && (at - (last + speed)).abs() > JUMP
            {
                self.fade = Some((last + speed, speed, smooth, smooth));
            }
            self.read = Some((at, self.read.map_or(1.0, |(last, _)| at - last)));
            let mut wet = self.sample(at);
            if let Some((old, speed, left, all)) = self.fade {
                let k = left as f64 / all as f64;
                let was = self.sample(old.min(self.written as f64 - 1.0));
                for c in 0..2 {
                    wet[c] = wet[c] * (1.0 - k) + was[c] * k;
                }
                self.fade = (left > 1).then_some((old + speed, speed, left - 1, all));
            }
            buf.l[i] = (dry[0] * (1.0 - mix) + wet[0] * mix) as f32;
            buf.r[i] = (dry[1] * (1.0 - mix) + wet[1] * mix) as f32;
        }
        self.expected = Some(ctx.beat + ctx.len as f64 * ctx.beats_per_sample);
        self.last = Some(super::Probe { input, output: super::dsp::peak(buf, ctx.len), gain: 1.0, ..Default::default() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(beat: f64, frame: u64) -> Context {
        // 120 BPM at 48 kHz.
        Context { sample_rate: 48000.0, beat, position: beat, beats_per_sample: 2.0 / 48000.0, len: super::super::dsp::SLICE, tempo: 120.0, playing: true, frame, scale: 0, swing: Default::default(), oversample: 4 }
    }

    /// Plays a ramp (each sample its own index) through the device for `beats`, from the song's
    /// start, and gives what came out.
    fn run(cycle: &Cycle, beats: f64) -> Vec<f32> {
        run_on(cycle, beats, true)
    }

    /// `playing`: false runs it on the clock live playing keeps while the song is stopped.
    fn run_on(cycle: &Cycle, beats: f64, playing: bool) -> Vec<f32> {
        let mut time = Time::new(48000.0);
        time.follow(cycle);
        let params = [0.0, 100.0];
        let (mut out, mut n) = (Vec::new(), 0u64);
        let mut beat = 0.0;
        while beat < beats {
            let c = Context { playing, ..ctx(beat, n) };
            let mut block = Block::default();
            for i in 0..c.len {
                block.l[i] = (n + i as u64) as f32;
                block.r[i] = (n + i as u64) as f32;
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
        let cycle = Cycle { length: 4.0, points: time::preset("Reverse", 4.0) };
        assert_eq!(run_on(&cycle, 8.0, false), run(&cycle, 8.0));
    }

    #[test]
    fn going_down_plays_the_cycle_before_backwards() {
        let cycle = Cycle { length: 4.0, points: time::preset("Reverse", 4.0) };
        let out = run(&cycle, 8.0);
        let bar = 96000usize;
        // In the second cycle, a quarter of the way in: the cycle before, a quarter from its end.
        let at = bar + bar / 4;
        assert!((out[at] - (bar - bar / 4) as f32).abs() < 2.0, "{}", out[at]);
        assert!(out[at + 100] < out[at], "and going back");
        assert!(out[bar / 2].abs() < 1e-6, "before anything was heard there is silence");
    }

    #[test]
    fn a_flat_shape_holds_and_half_speed_slows() {
        let freeze = run(&Cycle { length: 4.0, points: time::preset("Freeze", 4.0) }, 4.0);
        let odd: Vec<_> = freeze.iter().enumerate().skip(50_000).take(45_000).filter(|(_, v)| (**v - freeze[50_000]).abs() > 1e-3).take(5).collect();
        assert!(odd.is_empty(), "held at the cycle's start: {} then {odd:?}", freeze[50_000]);
        let half = run(&Cycle { length: 4.0, points: time::preset("Half Speed", 4.0) }, 4.0);
        assert!((half[80_000] - 40_000.0).abs() < 2.0, "{}", half[80_000]);
    }

    #[test]
    fn ahead_of_now_holds_at_now() {
        // A shape that would play the end of the cycle from its start.
        let ahead = Cycle { length: 4.0, points: vec![AutomationPoint::new(0.0, 1.0), AutomationPoint::new(4.0, 1.0)] };
        let out = run(&ahead, 4.0);
        assert!((out[30_000] - 30_000.0).abs() < 1.0, "{}", out[30_000]);
    }
}
