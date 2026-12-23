//! The Time device: plays its input from another moment, as its cycle's shape says (see
//! `model::Cycle`). It keeps what it has heard and reads it back at the moment the shape gives for
//! each sample: on as it comes, held, slower, or backwards. Where the shape jumps it is known
//! before, so the sound fades over to the place jumped to on the way there and has arrived by the
//! jump: a beat jumped to starts with all of its attack. Held still it falls silent, as a tape
//! does, rather than leave the sample it stopped on as an offset.
//!
//! Around a loop what was heard before is what comes before still. Once the song is started or
//! stopped it isn't: then what is from before that is silence. Stopped, it keeps to the clock live
//! playing keeps then, so what is played live still goes through it.

use super::dsp::{Block, Context, Effect, Glides, param};
use crate::model::{AutomationPoint, AutomationShape, Cycle, Groove, time};

/// How late it is, in samples, which it says so the mix lines up: a sound is read between samples
/// from as many after the place as before it, also where that place is now.
pub const LATENCY: usize = 16;
/// Seconds of input kept: two cycles of four bars at 60 BPM.
const KEPT: f64 = 32.0;
/// Most points a shape is followed with.
const POINTS: usize = 512;
/// A line that would be read along more times faster than it came than this is a jump to its end.
const STEEPEST: f64 = 32.0;
/// How far, in samples, from where it was heading the place to play is when it jumped.
const JUMP: f64 = 4.0;
/// How far it is when it turned round: a low tone that does so at once has a corner there, which
/// ticks.
const TURN: f64 = 1.25;
/// Below this share of the speed it came at the sound sinks with its speed: it is all rumble by
/// then, four octaves down, and an offset once it is still.
const SINKS: f64 = 1.0 / 16.0;
/// How long, in seconds, it takes to fall silent and come back, and at most to turn round.
const QUICK: f64 = 0.005;
/// How far past a jump, in beats, it is taken to have happened, so rounding can't leave a sample
/// of what was before it after it.
const PAST: f64 = 1e-9;

/// A place the sound is played from.
#[derive(Clone, Copy)]
struct Head {
    /// In samples written, and how far it moves in one.
    at: f64,
    speed: f64,
    /// How loud it is: silent when held still, or at the end of what is kept.
    level: f64,
    /// The first sample it may play.
    first: u64,
}

/// A jump on its way: the place come from, dying away.
struct Fade {
    from: Head,
    /// Samples until it is gone, and how many it was given.
    left: f64,
    all: f64,
    /// Whether what is jumped to is there from the start rather than coming up as this dies away:
    /// the song started or stopped.
    under: bool,
}

/// A stretch of the song, as written, that the shape runs through without jumping.
struct Stretch {
    from: f64,
    to: f64,
    /// Its end as heard, and how far back, in beats as heard, the sound goes on there.
    ends: f64,
    back: f64,
    /// Whether the sound is already fading over to there.
    landing: bool,
}

pub struct Time {
    /// What it heard, as it came (32 bit, so kept as it was).
    buffer: [Vec<f32>; 2],
    /// Samples written since the device started.
    written: u64,
    /// The first sample the shape may reach back to: from when the song was started or stopped.
    first: u64,
    /// The song's beat and the frame the next block should start at, while it plays on, and
    /// whether the song played.
    expected: Option<(f64, u64)>,
    playing: bool,
    /// How many samples behind the clock what comes out is, with the devices before this one.
    late: usize,
    /// After the clock jumped, for the samples still to come out from before: how far from it, in
    /// beats, theirs was, and how many there are.
    before: (f64, usize),
    length: f64,
    points: Vec<AutomationPoint>,
    /// What the shape was read by last: a swing and a tempo (beats a sample).
    swing: Groove,
    pace: f64,
    stretch: Option<Stretch>,
    head: Option<Head>,
    fade: Option<Fade>,
    /// Whether the place to play may have jumped away from where the head is going.
    moved: bool,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Time {
    pub fn new(sample_rate: f64) -> Self {
        let len = (sample_rate * KEPT) as usize + 4;
        let straight = Cycle::straight(4.0);
        let mut points = Vec::with_capacity(POINTS);
        points.extend_from_slice(&straight.points);
        Self {
            buffer: [vec![0.0; len], vec![0.0; len]],
            written: 0,
            first: 0,
            expected: None,
            playing: false,
            late: LATENCY,
            before: (0.0, 0),
            length: straight.length,
            points,
            swing: Groove::default(),
            pace: 0.0,
            stretch: None,
            head: None,
            fade: None,
            moved: false,
            glides: Glides::new(),
            last: None,
        }
    }

    /// The oldest sample kept.
    fn oldest(&self) -> u64 {
        self.written.saturating_sub(self.buffer[0].len() as u64 - 4)
    }

    /// What `head` plays: between samples as clips are read (faster than it came, lowpassed so
    /// nothing folds back), or silence where it may not reach. Past the newest it holds at the
    /// newest.
    fn read(&self, head: &Head) -> [f64; 2] {
        let (first, last) = (head.first.max(self.oldest()), self.written - 1);
        if head.level <= 0.0 || !(first as f64..=last as f64).contains(&head.at) {
            return [0.0, 0.0];
        }
        let len = self.buffer[0].len() as u64;
        super::stretch::sinc(head.at, head.speed.abs(), |k| {
            if k < first as i64 {
                return [0.0; 2];
            }
            let j = ((k as u64).min(last) % len) as usize;
            [self.buffer[0][j] as f64, self.buffer[1][j] as f64]
        })
        .map(|v| v * head.level)
    }

    /// Where `head` is a sample on, at `at`, its level on its way to what it should be there.
    fn step(&self, head: Head, at: f64, sink: f64) -> Head {
        let speed = at - head.at;
        let level = self.level(at, speed, head.first, sink);
        Head { at, speed, level: level.clamp(head.level - sink, head.level + sink), first: head.first }
    }

    /// How loud a head at `at` moving `speed` samples a sample should be, `sink` of it a sample.
    fn level(&self, at: f64, speed: f64, first: u64, sink: f64) -> f64 {
        // Going back faster than the end of what is kept does, it is silent by the time it is there.
        let oldest = self.oldest();
        let (end, closing) = if oldest > first { (oldest, 1.0 - speed) } else { (first, -speed) };
        if closing > 0.0 && at - (end as f64) < closing / sink {
            return 0.0;
        }
        (speed.abs() / SINKS).min(1.0)
    }

    /// How far back, in samples, the shape plays at `beat` of the song, and how many samples there
    /// are to its next jump once it is on its way there: within `smooth` samples of it, or from the
    /// last one when that is nearer.
    fn place(&mut self, beat: f64, smooth: f64) -> (f64, Option<f64>) {
        let written = self.swing.written(beat) + PAST;
        if !self.stretch.as_ref().is_some_and(|s| (s.from..s.to).contains(&written)) {
            // It jumped with nothing to fade over in.
            self.moved |= self.stretch.as_ref().is_none_or(|s| !s.landing);
            self.stretch = Some(match time::jump_after(self.length, &self.points, written) {
                Some(to) => Stretch { from: written, to, ends: self.swing.heard(to), back: back_at(&self.swing, self.length, &self.points, to + PAST), landing: false },
                None => Stretch { from: written, to: f64::INFINITY, ends: f64::INFINITY, back: 0.0, landing: false },
            });
        }
        if let Some(s) = &mut self.stretch {
            let left = (s.ends - beat) / self.pace;
            if s.landing || left <= smooth.min((s.to - s.from) / self.pace) {
                self.moved |= !s.landing;
                s.landing = true;
                return (s.back / self.pace, Some(left));
            }
        }
        (back_at(&self.swing, self.length, &self.points, written) / self.pace, None)
    }

    /// Takes in where the song's clock is for a block.
    fn keep_time(&mut self, ctx: &Context) {
        let on = self.expected.is_none_or(|(_, frame)| frame == ctx.frame);
        let ahead = self.expected.map_or(0.0, |(beat, _)| beat - ctx.beat);
        if !on {
            // It was off until now, and heard nothing: from the sound as it comes to what the
            // shape makes of it.
            self.first = self.written;
            self.fade = None;
            self.head = Some(Head { at: self.now(), speed: 1.0, level: 1.0, first: self.first });
            self.before = (0.0, 0);
            (self.stretch, self.moved) = (None, true);
        } else if ctx.playing != self.playing {
            self.first = self.written.saturating_sub(LATENCY as u64);
            self.before = (0.0, 0);
            (self.stretch, self.moved) = (None, true);
        } else if ahead.abs() > ctx.beats_per_sample * 2.0 + 1e-9 {
            // What was heard on the way here still comes out by the clock it came by.
            self.before = (ahead, self.late);
        }
        let pace = ctx.beats_per_sample.max(1e-12);
        if ctx.swing != self.swing || pace != self.pace {
            (self.swing, self.pace) = (ctx.swing, pace);
            (self.stretch, self.moved) = (None, true);
        }
        self.playing = ctx.playing;
        self.expected = Some((ctx.beat + ctx.len as f64 * ctx.beats_per_sample, ctx.frame + ctx.len as u64));
    }

    /// The sample coming out as it came, once the newest is written.
    fn now(&self) -> f64 {
        self.written as f64 - 1.0 - LATENCY as f64
    }

    /// Plays the next sample from `at`, fading over there within `smooth` samples when that is a
    /// jump from where it was heading, or round the corner when it turns. A jump while another is
    /// still fading waits for it.
    fn play(&mut self, at: f64, smooth: f64, sink: f64) -> [f64; 2] {
        if self.fade.is_none() {
            self.moved = false;
            if let Some(from) = self.head {
                let off = (at - from.at - from.speed).abs();
                let all = if off > JUMP { smooth } else { smooth.min(1.0 / sink) };
                if off > TURN && all > 0.0 {
                    self.fade = Some(Fade { from, left: all, all, under: from.first != self.first });
                }
                self.head = (off <= JUMP).then_some(Head { first: self.first, ..from });
            }
        }
        let now = self.now();
        let head = match self.head {
            // It jumped with a fade under way: on as it was going until that is over.
            Some(head) if self.moved => self.step(head, (head.at + head.speed).min(now), sink),
            Some(head) => self.step(head, at, sink),
            None => Head { at, speed: 1.0, level: self.level(at, 1.0, self.first, sink), first: self.first },
        };
        self.head = Some(head);
        let mut out = self.read(&head);
        if let Some(mut fade) = self.fade.take() {
            fade.from = self.step(fade.from, (fade.from.at + fade.from.speed).min(now), sink);
            let was = self.read(&fade.from);
            let old = 0.5 - 0.5 * (std::f64::consts::PI * fade.left / fade.all).cos();
            let new = if fade.under { 1.0 } else { 1.0 - old };
            out = [out[0] * new + was[0] * old, out[1] * new + was[1] * old];
            fade.left -= 1.0;
            self.fade = (fade.left > 0.0).then_some(fade);
        }
        out
    }
}

/// `points` as they are followed: a line too steep to be heard as one holds, then jumps to its end.
fn followed(points: &[AutomationPoint], length: f64) -> impl Iterator<Item = AutomationPoint> + Clone {
    points.iter().take(POINTS).enumerate().map(move |(i, p)| {
        let before = points[i.saturating_sub(1)];
        let far = (p.value - before.value).abs() as f64 * time::REACH * length;
        let steep = matches!(p.shape, AutomationShape::Curve | AutomationShape::Bezier) && far > (p.beat - before.beat) * STEEPEST;
        AutomationPoint { shape: if steep { AutomationShape::Hold } else { p.shape }, ..*p }
    })
}

/// How far back, in beats as heard, the cycle plays at `written`: it is on the grid, so it is read
/// where the song is written (as modulators are) and the moment it reaches back to is heard
/// through the swing too.
fn back_at(swing: &Groove, length: f64, points: &[AutomationPoint], written: f64) -> f64 {
    (swing.heard(written) - swing.heard(written - time::delay_at(length, points, written))).max(0.0)
}

impl Effect for Time {
    fn follow(&mut self, cycle: &Cycle, late: u32) {
        let late = late as usize + LATENCY;
        let points = followed(&cycle.points, cycle.length);
        if self.length == cycle.length && self.late == late && self.points.iter().copied().eq(points.clone()) {
            return;
        }
        (self.length, self.late) = (cycle.length, late);
        self.points.clear();
        self.points.extend(points);
        (self.stretch, self.moved) = (None, true);
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let input = super::dsp::peak(buf, ctx.len);
        let len = self.buffer[0].len() as u64;
        self.keep_time(ctx);
        let smooth = param(params, time::SMOOTH, 6.0) / 1000.0 * ctx.sample_rate as f64;
        let sink = 1.0 / (QUICK * ctx.sample_rate as f64);
        let glide = self.glides.begin(params, ctx.len);
        for i in 0..ctx.len {
            let w = (self.written % len) as usize;
            self.buffer[0][w] = buf.l[i];
            self.buffer[1][w] = buf.r[i];
            self.written += 1;
            let mut beat = ctx.beat + (i as f64 - self.late as f64) * self.pace;
            if self.before.1 > 0 {
                beat += self.before.0;
            }
            let (back, coming) = self.place(beat, smooth);
            let wet = self.play(self.now() - back, coming.unwrap_or(smooth), sink);
            if self.before.1 > 0 {
                self.before.1 -= 1;
                if self.before.1 == 0 {
                    (self.stretch, self.moved) = (None, true);
                }
            }
            let mix = (glide.at(time::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let dry = if mix < 1.0 { self.read(&Head { at: self.now(), speed: 1.0, level: 1.0, first: 0 }) } else { [0.0; 2] };
            buf.l[i] = (dry[0] * (1.0 - mix) + wet[0] * mix) as f32;
            buf.r[i] = (dry[1] * (1.0 - mix) + wet[1] * mix) as f32;
        }
        self.last = Some(super::Probe { input, output: super::dsp::peak(buf, ctx.len), gain: 1.0, ..Default::default() });
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::model::{ClipContent, ClipKind, Device, Note, Project, Uid};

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
        let mut device = Device::create("Time", Uid(0)).unwrap();
        let preset = crate::presets::built_in("Time").into_iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no {name} preset"));
        assert!(preset.apply(&mut device).is_empty());
        device.cycle.unwrap()
    }

    /// The same with jumps faded over `smooth` ms and `input` giving sample `n` of what goes in;
    /// how late the device is taken off what comes out.
    fn run_input(cycle: &Cycle, beats: f64, playing: bool, smooth: f32, input: impl Fn(u64) -> f32) -> Vec<f32> {
        let mut time = Time::new(48000.0);
        time.follow(cycle, 0);
        let params = [smooth, 100.0];
        let (mut out, mut n) = (Vec::new(), 0u64);
        let mut beat = 0.0;
        while beat < beats + LATENCY as f64 * 2.0 / 48000.0 {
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
        out.split_off(LATENCY)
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
    fn half_speed_slows() {
        let half = run(&shaped("Half Speed"), 4.0);
        assert!((half[80_000] - 40_000.0).abs() < 0.01, "{}", half[80_000]);
    }

    /// A line down over the cycle: from now, held there.
    fn held() -> Cycle {
        Cycle { length: 4.0, points: vec![AutomationPoint::new(0.0, 1.0), AutomationPoint::new(4.0, 0.5)] }
    }

    #[test]
    fn held_still_it_falls_silent() {
        // A tape that has stopped plays nothing. It left the sample it stopped on, for as long as it
        // stood: here 0.42, 7.5 dB under full scale, louder than the drums it was held on.
        let out = run_input(&held(), 4.0, true, 6.0, |n| (0.5 * (std::f64::consts::TAU * 440.0 * n as f64 / 48000.0 + 1.0).sin()) as f32);
        // Until it is on its way to the next bar.
        assert!(out[480..95_600].iter().all(|v| v.abs() < 1e-6));
        let most = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
        assert!(most < 0.03, "without a click: {most}");
    }

    #[test]
    fn a_tape_stops() {
        // Its line bent half as far as a parabola does, it slowed to a third and came back to half.
        let out = run(&shaped("Tape Stop"), 4.0);
        let speed = |beat: f64| (out[(beat * 24000.0) as usize + 480] - out[(beat * 24000.0) as usize - 480]) / 960.0;
        assert!((speed(1.0) - 1.0).abs() < 1e-2 && (speed(3.0) - 0.5).abs() < 1e-2, "{} then {}", speed(1.0), speed(3.0));
        let still = &out[95_600..95_700];
        assert!(still.iter().all(|v| v.abs() < out[90_000] / 6.0), "and nearly silent by the end");
    }

    #[test]
    fn half_speed_keeps_the_top_end_and_adds_nothing() {
        // A 10 kHz tone at half speed is a 5 kHz one at its level. Read by straight lines between
        // samples, every other one fell halfway and came out 2 dB down, which made copies around it.
        // The map read in 32 bit, the place wandered by hundredths of a sample: over a bar the noise
        // was 46 dB under the tone, over four 34 dB.
        let tone = |n: u64| (0.5 * (std::f64::consts::TAU * 10000.0 * n as f64 / 48000.0).sin()) as f32;
        for length in [4.0, 16.0] {
            let mut cycle = shaped("Half Speed");
            cycle.set_length(length);
            let half = run_input(&cycle, 4.0, true, 0.0, tone);
            let part = &half[50_000..58_192];
            let level = (part.iter().map(|v| v * v).sum::<f32>() / part.len() as f32).sqrt() * std::f32::consts::SQRT_2;
            assert!((level - 0.5).abs() < 0.005, "at its level: {level}");
            let other = super::super::measure::db(super::super::measure::folded(part, 5000.0, 48000.0));
            assert!(other < -80.0, "{other:.1} dB isn't the tone");
        }
    }

    #[test]
    fn leaving_now_and_coming_back_to_it_add_nothing() {
        // Just behind now, reading between samples needs some that were not there yet: with the
        // newest held in their place, a 10 kHz tone was 21 dB from what it should have been for the
        // first 6 ms Tape Stop slowed, and 28 dB as Slow Then Catch Up was back.
        let tone = |at: f64| 0.5 * (std::f64::consts::TAU * 10000.0 * at / 48000.0).sin();
        let stopping = |n: f64| n - (n - 48_000.0).powi(2) / 96_000.0;
        let back = |n: f64| 1.5 * n - 48_000.0;
        for (name, part, at) in [("Tape Stop", 48_000..49_300, &stopping as &dyn Fn(f64) -> f64), ("Slow Then Catch Up", 95_700..96_000, &back)] {
            let out = run_input(&shaped(name), 4.0, true, 0.0, |n| tone(n as f64) as f32);
            let most = part.map(|n| (out[n] as f64 - tone(at(n as f64))).abs()).fold(0.0, f64::max);
            assert!(most < 1e-3, "{name}: {most}");
        }
    }

    #[test]
    fn a_jump_fades_over_from_where_the_read_was_heading() {
        let out = run_input(&shaped("Stutter"), 8.0, true, 6.0, |n| n as f32);
        // On a ramp, a fade over 6 ms (288 samples) between places at most 72000 apart moves at most
        // 393 a sample. A jump faded again from where it landed read on at its jump's speed: from
        // nowhere it had been.
        let most = out.windows(2).skip(1000).fold(0f32, |m, w| m.max((w[1] - w[0]).abs()));
        assert!(most < 400.0, "a step of {most}");
    }

    #[test]
    fn a_beat_jumped_to_keeps_its_attack() {
        // Four bars: a click on the first beat of each and nothing after it, so each beat Stutter
        // plays is the click again. The fade began at the jump: a kick's first millisecond came out
        // 19 dB down with 6 ms of it, 37 dB with 50.
        let click = |n: u64| if n % 96_000 < 480 { (1.0 - (n % 96_000) as f32 / 480.0) * if n % 48 < 24 { 0.5 } else { -0.5 } } else { 0.0 };
        for smooth in [0.0, 6.0, 50.0] {
            let out = run_input(&shaped("Stutter"), 8.0, true, smooth, click);
            for beat in 0..8usize {
                for i in 0..480 {
                    let (was, is) = (click(i as u64), out[beat * 24_000 + i]);
                    assert!((was - is).abs() < 1e-4, "{smooth} ms, beat {beat}, sample {i}: {is}, not {was}");
                }
            }
        }
    }

    /// The most a 90 Hz tone moves in a sample, played through `cycle` with jumps faded over
    /// `smooth` ms: 0.006 as it comes.
    fn roughest(cycle: &Cycle, smooth: f32) -> f32 {
        let out = run_input(cycle, 12.0, true, smooth, |n| (0.5 * (std::f64::consts::TAU * 90.0 * n as f64 / 48000.0).sin()) as f32);
        out.windows(2).skip(1000).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn jumps_closer_together_than_the_fade_dont_click() {
        // 64 steps down a bar, 31 ms apart: with a fade of 50 the jumps while one was fading were
        // cuts, of up to 0.28 from one sample to the next. A square of 64 turns, 0.9.
        let step = |k: usize| AutomationPoint { shape: AutomationShape::Hold, ..AutomationPoint::new(k as f64 / 16.0, 1.0 - k as f32 * 0.006) };
        let steps = Cycle { length: 4.0, points: std::iter::once(AutomationPoint::new(0.0, 1.0)).chain((1..64).map(step)).collect() };
        let square = Cycle { length: 4.0, points: vec![AutomationPoint::new(0.0, 1.0), AutomationPoint { shape: AutomationShape::Square, tension: 1.0, ..AutomationPoint::new(4.0, 0.83) }] };
        for (name, cycle) in [("steps", steps), ("square", square)] {
            for smooth in [6.0, 20.0, 50.0] {
                let most = roughest(&cycle, smooth);
                assert!(most < 0.012, "{name}, {smooth} ms: {most}");
            }
        }
    }

    #[test]
    fn a_line_too_steep_to_hear_is_a_jump() {
        // Half a cycle in 2.5 ms was read all the way down, 688 samples a sample: 0.33 from one to
        // the next.
        let steep = Cycle { length: 4.0, points: vec![AutomationPoint::new(0.0, 1.0), AutomationPoint::new(1.9, 1.0), AutomationPoint::new(1.905, 0.57), AutomationPoint::new(4.0, 0.57)] };
        let most = roughest(&steep, 6.0);
        assert!(most < 0.012, "{most}");
    }

    #[test]
    fn turning_round_doesnt_tick() {
        // Backwards for a beat, then on at twice the speed: a low tone has a corner there.
        let turn = Cycle { length: 4.0, points: vec![AutomationPoint::new(0.0, 0.75), AutomationPoint::new(1.0, 0.5), AutomationPoint::new(2.0, 0.625)] };
        let out = run_input(&turn, 6.0, true, 6.0, |n| (0.5 * (std::f64::consts::TAU * 90.0 * n as f64 / 48000.0 + 0.7).sin()) as f32);
        // How far a line through each sample's neighbours misses it, three times over: next to
        // nothing of a 90 Hz tone's, all of a corner's, which was 0.01.
        let mut top = out[118_000..122_000].to_vec();
        for _ in 0..3 {
            top = top.windows(3).map(|w| w[1] - (w[0] + w[2]) * 0.5).collect();
        }
        let most = top.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(most < 1e-4, "{most}");
    }

    #[test]
    fn stopping_the_song_fades_what_it_played() {
        // Half speed is half a beat behind when the song stops: that was cut off, 0.5 from one
        // sample to the next.
        let mut time = Time::new(48000.0);
        time.follow(&shaped("Half Speed"), 0);
        let mut out = Vec::new();
        for k in 0..800u64 {
            let playing = k < 400;
            let beat = if playing { k as f64 * 64.0 / 24000.0 } else { 2.0 + (k - 400) as f64 * 64.0 / 24000.0 };
            let c = Context { playing, ..ctx(beat, k * 64) };
            let mut block = Block::default();
            for i in 0..64 {
                let n = k * 64 + i as u64;
                block.l[i] = if playing { (0.5 * (std::f64::consts::TAU * 91.0 * n as f64 / 48000.0).sin()) as f32 } else { 0.0 };
            }
            time.process(&c, &[6.0, 100.0], &mut block);
            out.extend_from_slice(&block.l);
        }
        let most = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
        assert!(most < 0.012, "a step of {most}");
        assert!(out[400 * 64 + 400..].iter().all(|v| *v == 0.0), "and nothing from before it stopped comes after");
    }

    #[test]
    fn a_long_cycle_in_a_slow_song_plays_all_the_way() {
        // Four bars backwards at 80 BPM reach 24 s back: with 20 kept, a sixth of them was silent.
        let mut time = Time::new(8000.0);
        let mut cycle = shaped("Reverse");
        cycle.set_length(16.0);
        time.follow(&cycle, 0);
        let pace = 80.0 / 60.0 / 8000.0;
        let mut quiet = 0;
        for k in 0..3000u64 {
            let beat = k as f64 * 64.0 * pace;
            let mut block = Block::default();
            for i in 0..64 {
                block.l[i] = (0.5 * (std::f64::consts::TAU * 440.0 * (k * 64 + i as u64) as f64 / 8000.0).sin()) as f32;
            }
            time.process(&Context { sample_rate: 8000.0, beats_per_sample: pace, tempo: 80.0, ..ctx(beat, k * 64) }, &[6.0, 100.0], &mut block);
            quiet += (beat > 16.1 && super::super::dsp::peak(&block, 64) < 0.1) as usize;
        }
        assert_eq!(quiet, 0);
    }

    /// The left side of a song at 120 BPM with a kick on each of `beats` through `devices`, from its
    /// start; with `looping`, that range of it over and over.
    fn song(beats: &[f64], devices: Vec<Device>, looping: Option<(f64, f64)>, seconds: f64) -> Vec<f32> {
        let mut project = Project::empty();
        project.tempo = 120.0;
        let drums = project.add_track("Drums");
        let mut clip = project.new_clip(ClipKind::Midi, 0.0, 16.0);
        if let ClipContent::Midi(m) = &mut clip.content {
            for beat in beats {
                m.add(Note::new(36, *beat, 0.25, 1.0));
            }
        }
        let kick = Device::create("Kick Synth", project.new_id()).unwrap();
        let track = project.track_mut(drums).unwrap();
        track.clips.push(clip);
        track.devices = std::iter::once(kick).chain(devices).collect();
        project.loop_range = looping.unwrap_or((0.0, 16.0));
        let snapshot = super::super::snapshot::build(&project, looping.is_some(), None, 48000.0, &mut HashSet::new(), None, None, &mut HashSet::new());
        let mut out = vec![0f32; (seconds * 48000.0) as usize * 2];
        super::super::offline::Offline::new(snapshot, 48000.0, 0.0).render(&mut out);
        out.into_iter().step_by(2).collect()
    }

    fn device(name: &str, id: u64, preset: Option<&str>) -> Device {
        let mut device = Device::create(name, Uid(id)).unwrap();
        if let Some(preset) = preset {
            device.cycle = Some(shaped(preset));
        }
        device
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }

    #[test]
    fn around_a_loop_it_plays_what_was_heard_before() {
        // The bar before, backwards, in a loop of one bar: what was heard was forgotten every time
        // round, which left silence.
        let beats = [0.0, 1.0, 2.0, 3.0];
        let dry = song(&beats, Vec::new(), Some((0.0, 4.0)), 8.0);
        let out = song(&beats, vec![device("Time", 900, Some("Reverse"))], Some((0.0, 4.0)), 8.0);
        for bar in 1..4 {
            let part = bar * 96_000..(bar + 1) * 96_000;
            let (was, is) = (rms(&dry[part.clone()]), rms(&out[part]));
            assert!((is / was - 1.0).abs() < 0.05, "bar {bar}: {is}, not {was}");
        }
    }

    #[test]
    fn a_loop_off_the_cycle_fades_over_where_it_comes_round() {
        // Half speed over two bars in a loop of the second: it comes round a bar back, to half a bar.
        let mut cycle = shaped("Half Speed");
        cycle.set_length(8.0);
        for late in [0, 1000] {
            let mut time = Time::new(48000.0);
            let mut out = Vec::new();
            for k in 0..6000u64 {
                let mut block = Block::default();
                for i in 0..64 {
                    block.l[i] = (0.5 * (std::f64::consts::TAU * 91.0 * (k * 64 + i as u64) as f64 / 48000.0).sin()) as f32;
                }
                time.follow(&cycle, late);
                time.process(&ctx(4.0 + (k % 1500) as f64 * 64.0 / 24_000.0, k * 64), &[6.0, 100.0], &mut block);
                out.extend_from_slice(&block.l);
            }
            let most = out[100_000..].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
            assert!(most < 0.012, "{late} late, a step of {most}");
            // A second after it came round by the clock what comes out was heard by, it is as far back
            // as the map says: a bar and an eighth of one.
            let at = 4 * 96_000 - 48_000 + late as usize + LATENCY;
            let was = (at - LATENCY) as f64 - 72_000.0;
            let should = 0.5 * (std::f64::consts::TAU * 91.0 * was / 48000.0).sin();
            assert!((out[at] as f64 - should).abs() < 1e-3, "{late} late: {} at {at}, not {should}", out[at]);
        }
    }

    #[test]
    fn it_keeps_to_the_song_after_devices_that_are_late() {
        // A Transient Shaper is 1024 samples late, and its beats came in late on the map: each
        // stuttered beat began 21 ms early and lost as much of its end.
        let beats = [0.0, 1.5, 2.25, 4.0, 5.25, 7.5];
        let stutter = |before: Vec<Device>| song(&beats, before.into_iter().chain([device("Time", 900, Some("Stutter"))]).collect(), None, 4.0);
        let (alone, after) = (stutter(Vec::new()), stutter(vec![device("Transient Shaper", 901, None)]));
        let off: Vec<f32> = alone.iter().zip(&after).map(|(a, b)| a - b).collect();
        let share = rms(&off) / rms(&alone);
        assert!(share < 1e-3, "{share} of it is elsewhere");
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
        assert!((back_at(&swung, length, &points, swung.written(late)) - late).abs() < 1e-9, "from the late sixteenth a written one back is the first, heard at 0");
    }
}
