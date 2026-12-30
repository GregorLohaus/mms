//! What the devices that play their input from another moment share (Time, Beat Repeat, Freeze): a
//! `Tape` of what was heard, stretches of it set `Aside`, a `Clock` that says where in the song the
//! sound coming out is, and a `Player` that plays the tape from the place it is given for each sample
//! and splices where that jumps, without a click. A sample goes through them so:
//!
//! ```ignore
//! let news = clock.follow(ctx); // at the block's start
//! tape.write([l, r]);
//! let beat = clock.beat(i); // of the sound coming out, once what is before is made up for
//! let wet = player.play(&tape, Place { at, gain: 1.0 }, fade, sink);
//! let dry = tape.dry();
//! clock.pass();
//! ```
//!
//! Where a jump is known before, `player.moved` is set and the place jumped to is given on the way
//! there, with as many samples to fade in as there are until the jump: so what starts there does so
//! with all of its attack.

use super::dsp::Context;
use crate::model::Groove;

/// How many samples after a place a sound is read between samples from: a tape is at least as late.
pub(super) const AHEAD: usize = 16;
/// How far, in samples, from where it was heading the place to play is when it jumped.
const JUMP: f64 = 4.0;
/// How far it is when it turned round: a low tone that does so at once has a corner there, which
/// ticks.
const TURN: f64 = 1.25;
/// Below this share of the speed it came at the sound sinks with its speed: it is all rumble by
/// then, four octaves down, and an offset once it is still.
const SINKS: f64 = 1.0 / 16.0;
/// How long, in seconds, it takes to fall silent and come back, and at most to turn round.
pub(super) const QUICK: f64 = 0.005;
/// With no more than this of a sample left a fade is over, so rounding doesn't have the next one wait.
const OVER: f64 = 1e-3;
/// How many samples before a stretch set aside are kept with it, to fade in over.
const BEFORE: u64 = 4096;

/// Where to play the tape from, in samples written, and how loud.
#[derive(Clone, Copy)]
pub(super) struct Place {
    pub(super) at: f64,
    pub(super) gain: f64,
}

/// A place the sound is played from.
#[derive(Clone, Copy)]
struct Head {
    /// In samples written, and how far it moves in one.
    at: f64,
    speed: f64,
    /// How loud it is of its gain: silent when held still, or at the end of what is kept.
    level: f64,
    gain: f64,
    /// The first sample it may play.
    first: u64,
}

/// What was heard, as it came (32 bit, so kept as it was).
pub(super) struct Tape {
    buffer: [Vec<f32>; 2],
    /// Samples written since the device started.
    written: u64,
    /// How many samples behind the newest the sound coming out is.
    late: usize,
    /// The first sample that may be reached back to: from when the song was started or stopped.
    pub(super) first: u64,
    /// What is set aside of it; no room for any in a tape that sets nothing aside.
    aside: Aside,
}

/// How many samples of what is set aside are copied with each one written.
const COPIED: u64 = 4;

/// A stretch of a tape set aside: it stays when the tape has long gone round, until another is.
pub(super) struct Aside {
    buffer: [Vec<f32>; 2],
    /// From which sample on, and up to where it has been copied so far.
    kept: Option<(u64, u64)>,
}

impl Aside {
    /// One with room for `len` samples.
    pub(super) fn new(len: usize) -> Self {
        Self { buffer: [vec![0.0; len], vec![0.0; len]], kept: None }
    }

    /// Sets aside what is from sample `from` on, which is still on the tape, as much as there is room
    /// for, also what is still to come.
    pub(super) fn keep(&mut self, from: u64) {
        self.kept = Some((from, from));
    }

    /// Copies some more of it from `tape`, once for each sample written.
    pub(super) fn copy(&mut self, tape: &Tape) {
        self.copy_from(&tape.buffer, tape.written);
    }

    fn copy_from(&mut self, tape: &[Vec<f32>; 2], written: u64) {
        let Some((from, to)) = self.kept else { return };
        let end = (to + COPIED).min(written).min(from + self.buffer[0].len() as u64);
        for k in to..end {
            let j = (k % tape[0].len() as u64) as usize;
            for (aside, tape) in self.buffer.iter_mut().zip(tape) {
                aside[(k - from) as usize] = tape[j];
            }
        }
        self.kept = Some((from, end));
    }

    /// Sample `k` when it is here.
    #[inline]
    fn sample(&self, k: u64) -> Option<[f64; 2]> {
        let (from, _) = self.kept.filter(|(from, to)| (*from..*to).contains(&k))?;
        let j = (k - from) as usize;
        Some([self.buffer[0][j] as f64, self.buffer[1][j] as f64])
    }

    /// Sample `k`, from `tape` as long as it isn't here; silence where neither has it or it is from
    /// before `first`.
    pub(super) fn heard(&self, tape: &Tape, k: i64, first: u64) -> [f64; 2] {
        if k < first as i64 {
            return [0.0; 2];
        }
        let k = k as u64;
        self.sample(k).unwrap_or_else(|| if (tape.oldest()..tape.written).contains(&k) { tape.on_tape(k) } else { [0.0; 2] })
    }
}

impl Tape {
    /// One that keeps `seconds` and comes out `late` samples after it went in (at least `AHEAD`).
    pub(super) fn new(rate: f64, seconds: f64, late: usize) -> Self {
        let len = (rate * seconds) as usize + 4;
        Self { buffer: [vec![0.0; len], vec![0.0; len]], written: 0, late, first: 0, aside: Aside::new(0) }
    }

    /// The same, able to set `seconds` aside (see `keep`).
    pub(super) fn setting_aside(self, rate: f64, seconds: f64) -> Self {
        Self { aside: Aside::new((rate * seconds) as usize), ..self }
    }

    /// Sets aside what is from `at` on (and just before it), as much as there is room for, also what
    /// is still to come: it stays when the tape has long gone round, until something else is.
    pub(super) fn keep(&mut self, at: f64) {
        self.aside.keep((at as u64).saturating_sub(BEFORE).max(self.oldest()));
    }

    pub(super) fn write(&mut self, [l, r]: [f32; 2]) {
        let w = (self.written % self.buffer[0].len() as u64) as usize;
        self.buffer[0][w] = l;
        self.buffer[1][w] = r;
        self.written += 1;
        self.aside.copy_from(&self.buffer, self.written);
    }

    /// Sample `k`, from what is set aside when it is there.
    fn sample(&self, k: u64) -> [f64; 2] {
        self.aside.sample(k).unwrap_or_else(|| self.on_tape(k))
    }

    fn on_tape(&self, k: u64) -> [f64; 2] {
        let j = (k % self.buffer[0].len() as u64) as usize;
        [self.buffer[0][j] as f64, self.buffer[1][j] as f64]
    }

    /// Goes on `samples` later, with silence until there: as much of it written as is reached back to,
    /// `reach` samples.
    pub(super) fn skip(&mut self, samples: u64, reach: u64) {
        self.written += samples;
        let len = self.buffer[0].len();
        let (to, count) = ((self.written % len as u64) as usize, samples.min(reach).min(len as u64) as usize);
        for side in &mut self.buffer {
            side[to.saturating_sub(count)..to].fill(0.0);
            side[len - count.saturating_sub(to)..].fill(0.0);
        }
    }

    /// How many samples were written: where the next one goes.
    pub(super) fn written(&self) -> u64 {
        self.written
    }

    /// The oldest sample kept.
    pub(super) fn oldest(&self) -> u64 {
        self.written.saturating_sub(self.buffer[0].len() as u64 - 4)
    }

    /// The oldest kept without a gap up to `at`: what is set aside around it, or the tape.
    fn oldest_to(&self, at: f64) -> u64 {
        match self.aside.kept {
            Some((from, to)) if (from as f64..to as f64).contains(&at) => from.min(self.oldest()),
            _ => self.oldest(),
        }
    }

    /// Whether what is from `at` on is still there.
    pub(super) fn has(&self, at: f64) -> bool {
        at >= self.oldest_to(at) as f64
    }

    /// The sample coming out as it came, once the newest is written.
    pub(super) fn now(&self) -> f64 {
        self.written as f64 - 1.0 - self.late as f64
    }

    /// The sound as it came, coming out now.
    pub(super) fn dry(&self) -> [f64; 2] {
        (self.written - 1).checked_sub(self.late as u64).map_or([0.0; 2], |at| self.sample(at))
    }

    /// What `head` plays: between samples as clips are read (faster than it came, lowpassed so
    /// nothing folds back), or silence where it may not reach. Past the newest it holds at the
    /// newest.
    fn read(&self, head: &Head) -> [f64; 2] {
        let (first, last) = (head.first.max(self.oldest_to(head.at)), self.written - 1);
        if head.level <= 0.0 || head.gain <= 0.0 || !(first as f64..=last as f64).contains(&head.at) {
            return [0.0, 0.0];
        }
        super::stretch::sinc(head.at, head.speed.abs(), |k| if k < first as i64 { [0.0; 2] } else { self.sample((k as u64).min(last)) }).map(|v| v * head.level * head.gain)
    }

    /// Where `head` is a sample on, at `at`, its level on its way to what it should be there.
    fn step(&self, head: Head, at: f64, sink: f64) -> Head {
        let speed = at - head.at;
        let level = self.level(at, speed, head.first, sink);
        Head { at, speed, level: level.clamp(head.level - sink, head.level + sink), ..head }
    }

    /// How loud a head at `at` moving `speed` samples a sample should be, `sink` of it a sample.
    fn level(&self, at: f64, speed: f64, first: u64, sink: f64) -> f64 {
        // Going back faster than the end of what is kept does, it is silent by the time it is there.
        let oldest = self.oldest_to(at);
        let (end, closing) = if oldest > first { (oldest, 1.0 - speed) } else { (first, -speed) };
        if closing > 0.0 && at - (end as f64) < closing / sink {
            return 0.0;
        }
        (speed.abs() / SINKS).min(1.0)
    }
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

/// How far a fade is, from 0 to 1, with `left` of `all` samples to go: as half a cosine rises.
pub(super) fn faded(left: f64, all: f64) -> f64 {
    0.5 + 0.5 * (std::f64::consts::PI * left / all).cos()
}

/// Plays a tape from where it is told to, sample for sample.
#[derive(Default)]
pub(super) struct Player {
    head: Option<Head>,
    fade: Option<Fade>,
    /// Whether the place to play may have jumped away from where the head is going.
    pub(super) moved: bool,
}

impl Player {
    /// Starts over at the next place it is given, with nothing to fade from.
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Goes on from the sound as it comes, which was heard until now.
    pub(super) fn go_on(&mut self, tape: &Tape) {
        *self = Self { head: Some(Head { at: tape.now(), speed: 1.0, level: 1.0, gain: 1.0, first: tape.first }), fade: None, moved: true };
    }

    /// Plays the next sample from `to`, fading over there within `smooth` samples when that is a
    /// jump from where it was heading (or as loud no more), or round the corner when it turns. A
    /// jump while another is still fading waits for it. `sink` is how much of its level it loses a
    /// sample when it is to fall silent.
    pub(super) fn play(&mut self, tape: &Tape, to: Place, smooth: f64, sink: f64) -> [f64; 2] {
        if self.fade.is_none() {
            self.moved = false;
            if let Some(from) = self.head {
                let louder = to.gain != from.gain;
                let off = if louder { f64::INFINITY } else { (to.at - from.at - from.speed).abs() };
                let all = if off > JUMP { smooth } else { smooth.min(1.0 / sink) };
                if off > TURN && all > 0.0 {
                    self.fade = Some(Fade { from, left: all, all, under: from.first != tape.first });
                }
                self.head = (off <= JUMP).then_some(Head { first: tape.first, ..from });
            }
        }
        let now = tape.now();
        let head = match self.head {
            // It jumped with a fade under way: on as it was going until that is over.
            Some(head) if self.moved => tape.step(head, (head.at + head.speed).min(now), sink),
            Some(head) => tape.step(head, to.at, sink),
            None => Head { at: to.at, speed: 1.0, level: tape.level(to.at, 1.0, tape.first, sink), gain: to.gain, first: tape.first },
        };
        self.head = Some(head);
        let mut out = tape.read(&head);
        if let Some(mut fade) = self.fade.take() {
            fade.from = tape.step(fade.from, (fade.from.at + fade.from.speed).min(now), sink);
            let was = tape.read(&fade.from);
            let come = faded(fade.left, fade.all);
            let new = if fade.under { 1.0 } else { come };
            out = [out[0] * new + was[0] * (1.0 - come), out[1] * new + was[1] * (1.0 - come)];
            fade.left -= 1.0;
            self.fade = (fade.left > OVER).then_some(fade);
        }
        out
    }
}

/// What became of the song's clock since the block before.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) struct News {
    /// The device was off until now, and heard nothing.
    pub(super) woke: bool,
    /// The song was started or stopped.
    pub(super) started: bool,
    /// It went on from elsewhere: round a loop, or to where it was sent.
    pub(super) jumped: bool,
    /// It has another swing or tempo.
    pub(super) turned: bool,
}

/// Where in the song the sound coming out is. Stopped, the song's clock goes on for what is played
/// live, and this keeps to that.
pub(super) struct Clock {
    /// The song's beat and the frame the next block should start at, while it plays on, and
    /// whether the song played.
    expected: Option<(f64, u64)>,
    playing: bool,
    /// The beat this block started at.
    beat: f64,
    /// How many samples behind the clock what comes out is, with the devices before this one.
    late: usize,
    /// How many samples before a jump what comes out is told by the clock jumped to.
    early: usize,
    /// After the clock jumped, for the samples still to come out from before: how far from it, in
    /// beats, theirs was, and how many there are.
    before: (f64, usize),
    /// The song's swing and its tempo (beats a sample).
    pub(super) swing: Groove,
    pub(super) pace: f64,
}

impl Clock {
    /// For what comes out `late` samples after it went in, told of a jump `early` samples before it.
    pub(super) fn new(late: usize, early: usize) -> Self {
        Self { expected: None, playing: false, beat: 0.0, late, early, before: (0.0, 0), swing: Groove::default(), pace: 0.0 }
    }

    pub(super) fn late(&self) -> usize {
        self.late
    }

    /// Takes in how late what comes out is altogether, and says whether that is something new.
    pub(super) fn set_late(&mut self, late: usize) -> bool {
        std::mem::replace(&mut self.late, late) != late
    }

    /// Takes in where the song's clock is for a block.
    pub(super) fn follow(&mut self, ctx: &Context) -> News {
        let mut news = News { woke: self.expected.is_some_and(|(_, frame)| frame != ctx.frame), ..News::default() };
        let ahead = self.expected.map_or(0.0, |(beat, _)| beat - ctx.beat);
        if news.woke {
            self.before = (0.0, 0);
        } else if ctx.playing != self.playing {
            news.started = true;
            self.before = (0.0, 0);
        } else if ahead.abs() > ctx.beats_per_sample * 2.0 + 1e-9 {
            // What was heard on the way here still comes out by the clock it came by.
            news.jumped = true;
            self.before = (ahead, self.late - self.early);
        }
        let pace = ctx.beats_per_sample.max(1e-12);
        news.turned = ctx.swing != self.swing || pace != self.pace;
        (self.swing, self.pace) = (ctx.swing, pace);
        self.playing = ctx.playing;
        self.beat = ctx.beat;
        self.expected = Some((ctx.beat + ctx.len as f64 * ctx.beats_per_sample, ctx.frame + ctx.len as u64));
        news
    }

    /// Whether the song goes on to `ctx` from the last block it was told of as it did then, with those
    /// between skipped or not.
    pub(super) fn goes_on(&self, ctx: &Context) -> bool {
        let Some((beat, frame)) = self.expected.filter(|(_, frame)| *frame <= ctx.frame) else { return false };
        let ahead = beat + (ctx.frame - frame) as f64 * self.pace - ctx.beat;
        ctx.playing == self.playing && ctx.swing == self.swing && ctx.beats_per_sample.max(1e-12) == self.pace && ahead.abs() <= self.pace * 2.0 + 1e-9
    }

    /// Goes on `samples` later, as if it had been told of each block.
    pub(super) fn skip(&mut self, samples: u64) {
        if let Some((beat, frame)) = &mut self.expected {
            *beat += samples as f64 * self.pace;
            *frame += samples;
            self.beat = *beat;
        }
        self.before = (0.0, 0);
    }

    /// Where in the song the sound coming out at the block's sample `i` is, as heard.
    pub(super) fn beat(&self, i: usize) -> f64 {
        let beat = self.beat + (i as f64 - self.late as f64) * self.pace;
        if self.before.1 > 0 { beat + self.before.0 } else { beat }
    }

    /// Whether what comes out is still from before a jump.
    pub(super) fn behind_a_jump(&self) -> bool {
        self.before.1 > 0
    }

    /// Moves on a sample, and says whether the next is the first from after a jump.
    pub(super) fn pass(&mut self) -> bool {
        if self.before.1 == 0 {
            return false;
        }
        self.before.1 -= 1;
        self.before.1 == 0
    }
}
