//! A line a sound is sent along and heard late, and again each time it is sent round: the Delay's
//! echoes, and a Pitch Shifter's.
//! It works as a tape echo does. The line runs past its heads at a pace the time sets, and what is
//! on it is heard once it has gone all the way: turn the time or change the tempo and what is on its
//! way is heard sooner or later, bent in pitch by as much as the time changed (half the time, an
//! octave up), until it has gone by. So an echo keeps to the beat it was due on, whatever the tempo
//! did since it was played. Another note value moves the heads along the line instead, one place
//! fading over to the other, and bends nothing.

use std::f64::consts::{FRAC_PI_2, TAU};

/// How long a change of the time takes to get most of the way, in seconds.
pub const SETTLE: f64 = 0.03;
/// How long the heads take to fade over to another note value's place, in seconds.
const MOVE: f64 = 0.03;
/// The line keeps to one pace for this many samples at a time.
pub const STRETCH: usize = 16;
/// How far to either side of where it is a read reaches at the most, and at the line's own pace.
const FARTHEST: f64 = 64.0;
pub const NEAREST: f64 = 16.0;
/// Echoes later than this many samples come a whole number of samples late (at most a hundredth of
/// a millisecond off): read as they were written they lose nothing, however often they go round.
/// Shorter ones ring at a pitch, which rounding would put out of tune.
const WHOLE: f64 = 2000.0;
/// The ends of the cuts' ranges, in Hz, where they are open.
pub const LOWEST: f64 = 20.0;
pub const HIGHEST: f64 = 20000.0;

/// How far the line has run past one side's heads, in lengths: what is on it is heard after one.
struct Run {
    /// How far it had at the start of each stretch, for as many as the line is long.
    gone: Vec<f64>,
    /// How many samples a length takes now, 0 before the first block, and the stretch it has since.
    length: f64,
    since: u64,
}

impl Run {
    fn at(&self, stretch: u64) -> f64 {
        self.gone[(stretch % self.gone.len() as u64) as usize]
    }

    /// Runs on through `stretch`, what a length takes going `settle` of the way to `length` samples.
    fn advance(&mut self, stretch: u64, length: f64, settle: f64) {
        let kept = self.gone.len() as u64;
        if self.length == 0.0 {
            // As if it had always run at the first pace.
            self.length = length;
            for back in 0..kept - 1 {
                self.gone[((stretch - back) % kept) as usize] = -((back * STRETCH as u64) as f64) / length;
            }
        }
        let off = (length / self.length).ln();
        if off.abs() > 1e-12 {
            self.length = if off.abs() < 1e-6 { length } else { self.length * (off * settle).exp() };
            self.since = stretch;
        }
        self.gone[((stretch + 1) % kept) as usize] = self.at(stretch) + STRETCH as f64 / self.length;
    }
}

/// A head on each side of the line.
#[derive(Clone, Copy)]
struct Head {
    /// How many lengths along it is.
    reach: [f64; 2],
    /// The stretch each side read last, and how late, negative before it has.
    stretch: [u64; 2],
    was: [f64; 2],
}

impl Head {
    fn new(reach: [f64; 2], stretch: u64) -> Self {
        Self { reach, stretch: [stretch; 2], was: [-1.0; 2] }
    }

    /// How late sample `now` is read on `side`: since what was written there has the line gone as far
    /// as the head is along it.
    fn late(&mut self, run: &Run, side: usize, now: u64) -> f64 {
        const S: u64 = STRETCH as u64;
        let late = self.reach[side] * run.length;
        if (run.since * S) as f64 <= now as f64 - late {
            // It has run at this pace all along.
            self.stretch[side] = (now - late.ceil() as u64) / S;
            return if (late - late.round()).abs() < 1e-6 { late.round() } else { late };
        }
        let gone = run.at(now / S) + (now % S) as f64 / run.length - self.reach[side];
        let at = &mut self.stretch[side];
        let oldest = (now / S + 2).saturating_sub(run.gone.len() as u64);
        *at = (*at).max(oldest);
        while *at > oldest && run.at(*at) > gone {
            *at -= 1;
        }
        while *at < now / S && run.at(*at + 1) <= gone {
            *at += 1;
        }
        let (from, to) = (run.at(*at), run.at(*at + 1));
        now as f64 - (*at * S) as f64 - (gone - from) / (to - from) * STRETCH as f64
    }

    /// What both sides read for sample `now`, `wobble` samples later than they would.
    fn read(&mut self, runs: &[Run; 2], line: &[[f64; 2]], now: u64, wobble: [f64; 2]) -> [f64; 2] {
        let write = (now % line.len() as u64) as i64;
        let late: [f64; 2] = std::array::from_fn(|side| (self.late(&runs[side], side, now) + wobble[side]).clamp(NEAREST, line.len() as f64 - FARTHEST));
        let speed: [f64; 2] = std::array::from_fn(|side| if self.was[side] < 0.0 { 1.0 } else { (1.0 - (late[side] - self.was[side])).abs() });
        self.was = late;
        let read = |side: usize| {
            super::stretch::sinc(-late[side], speed[side], |k| {
                // Not written yet, there is nothing to read.
                let at = write + k;
                if k >= 0 { [0.0; 2] } else { line[(if at < 0 { at + line.len() as i64 } else { at }) as usize] }
            })
        };
        let left = read(0);
        if late[0] == late[1] && speed[0] == speed[1] { left } else { [left[0], read(1)[1]] }
    }
}

/// The line, both sides of it, and the heads along it.
pub struct EchoLine {
    rate: f64,
    /// Both sides of what was sent round, and how many samples were since the start (counted from
    /// the line's length, so there is always as much behind).
    line: Vec<[f64; 2]>,
    written: u64,
    runs: [Run; 2],
    /// The note value the heads were put in place for, none for a time of its own.
    beats: Option<f64>,
    head: Head,
    /// Where the heads were before another note value was picked, and how much of them is left.
    leaving: Option<(Head, f64)>,
    /// How many samples a length is to take on each side.
    lengths: [f64; 2],
    /// How much of the way to a new pace a stretch takes.
    settle: f64,
}

impl EchoLine {
    /// One with room for `seconds`.
    pub fn new(seconds: f64, rate: f64) -> Self {
        let stretches = (rate * (seconds + 0.1)) as usize / STRETCH + 1;
        let run = || Run { gone: vec![0.0; stretches + 2], length: 0.0, since: 0 };
        Self {
            rate,
            line: vec![[0.0; 2]; stretches * STRETCH],
            written: (stretches * STRETCH) as u64,
            runs: [run(), run()],
            beats: None,
            head: Head::new([1.0; 2], 0),
            leaving: None,
            lengths: [0.0; 2],
            settle: 1.0 - (-(STRETCH as f64) / (SETTLE * rate)).exp(),
        }
    }

    /// Whether nothing has been sent along it yet.
    pub fn fresh(&self) -> bool {
        self.runs[0].length == 0.0
    }

    /// Has what goes on it heard as many seconds late, on each side, as `late` gives for a note value:
    /// `beats`, or none for a time of its own. Before each block.
    pub fn set(&mut self, beats: Option<f64>, late: impl Fn(Option<f64>) -> [f64; 2]) {
        let rate = self.rate;
        let samples = |beats: Option<f64>| {
            late(beats).map(|seconds| {
                let late = seconds * rate;
                if late > WHOLE { late.round() } else { late.max(NEAREST) }
            })
        };
        let is = samples(beats);
        if self.fresh() {
            self.beats = beats;
        } else if beats != self.beats && self.leaving.is_none() {
            let was = samples(self.beats);
            self.beats = beats;
            // The heads go to their new place; one next to where they are is as well reached by the
            // line's pace.
            if (is[0] / was[0]).ln().abs() > 0.05 {
                self.leaving = Some((self.head, 1.0));
                self.head = Head::new(std::array::from_fn(|side| self.head.reach[side] * is[side] / was[side]), self.written / STRETCH as u64);
            }
        }
        let is = if beats == self.beats { is } else { samples(self.beats) };
        self.lengths = std::array::from_fn(|side| is[side] / self.head.reach[side]);
    }

    /// Before each sample: runs the line on. True on the first of every `STRETCH`.
    pub fn run(&mut self) -> bool {
        let starts = self.written.is_multiple_of(STRETCH as u64);
        if starts {
            for (run, length) in self.runs.iter_mut().zip(self.lengths) {
                run.advance(self.written / STRETCH as u64, length, self.settle);
            }
        }
        starts
    }

    /// What is heard now, `wobble` samples later than it would be.
    pub fn read(&mut self, wobble: [f64; 2]) -> [f64; 2] {
        let mut heard = self.head.read(&self.runs, &self.line, self.written, wobble);
        if let Some((mut head, left)) = self.leaving {
            let old = head.read(&self.runs, &self.line, self.written, wobble);
            let (was, is) = (FRAC_PI_2 * left).sin_cos();
            heard = [0, 1].map(|side| heard[side] * is + old[side] * was);
            let left = left - 1.0 / (MOVE * self.rate);
            self.leaving = (left > 0.0).then_some((head, left));
        }
        heard
    }

    /// Sends `x` along it, once what is heard at this sample has been read.
    pub fn write(&mut self, x: [f64; 2]) {
        let write = (self.written % self.line.len() as u64) as usize;
        self.line[write] = x;
        self.written += 1;
    }

    /// Puts `x` where the sample written `back` samples ago is: what goes round a block at a time is
    /// known only once the block has been read, and nothing nearer than that may be read before.
    pub fn amend(&mut self, back: usize, x: [f64; 2]) {
        let at = ((self.written - back as u64) % self.line.len() as u64) as usize;
        self.line[at] = x;
    }
}

/// A low and a high cut on what goes round, a little more each time.
#[derive(Clone, Copy, Default)]
pub struct Cuts {
    /// What each holds, per side, and how much of what comes in it takes on a sample.
    low: [f64; 2],
    high: [f64; 2],
    takes: [f64; 2],
}

impl Cuts {
    /// Puts them at `low` and `high` Hz.
    pub fn set(&mut self, low: f64, high: f64, rate: f64) {
        self.takes = cuts(low, high).map(|hz| 1.0 - (-TAU * hz / rate).exp());
    }

    pub fn run(&mut self, x: f64, side: usize) -> f64 {
        self.low[side] += (x - self.low[side]) * self.takes[0];
        self.high[side] += (x - self.low[side] - self.high[side]) * self.takes[1];
        self.high[side]
    }
}

/// Where the Low Cut and High Cut are when set to `low` and `high`: there, but opening the rest of
/// the way over the end of their ranges, so neither steps in as it leaves it. Open, the Low Cut is at
/// 3 Hz, under all there is to hear, and keeps an offset from piling up as it goes round.
fn cuts(low: f64, high: f64) -> [f64; 2] {
    [low * (1.0 - 0.85 * (LOWEST / low).powi(4)), high / (1.0 - (high / HIGHEST).powi(16)).max(1e-9)]
}

/// What is sent round again, as it is up to full scale, then bent toward twice that: a long
/// feedback on a held note adds up no further.
pub fn contain(x: f64) -> f64 {
    if x.abs() <= 1.0 { x } else { x.signum() * (1.0 + (x.abs() - 1.0).tanh()) }
}
