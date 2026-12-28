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

    /// Where both sides read for sample `now` on a line of `len`, `wobble` samples later than they would.
    fn place(&mut self, runs: &[Run; 2], len: usize, now: u64, wobble: [f64; 2]) -> Place {
        let late: [f64; 2] = std::array::from_fn(|side| (self.late(&runs[side], side, now) + wobble[side]).clamp(NEAREST, len as f64 - FARTHEST));
        let speed: [f64; 2] = std::array::from_fn(|side| if self.was[side] < 0.0 { 1.0 } else { (1.0 - (late[side] - self.was[side])).abs() });
        self.was = late;
        Place { now, late, speed }
    }
}

/// Where a head is at a sample: how late each side reads, and how fast it moves along what it reads.
#[derive(Clone, Copy, Default)]
struct Place {
    now: u64,
    late: [f64; 2],
    speed: [f64; 2],
}

impl Place {
    /// What `side` reads there on `line`, none of it from before sample `since`, in as many channels as
    /// `channels` finds in what is kept.
    fn read<const N: usize, T>(&self, side: usize, line: &[T], since: u64, channels: impl Fn(&T) -> [f64; N]) -> [f64; N] {
        let write = (self.now % line.len() as u64) as i64;
        let oldest = since as i64 - self.now as i64;
        super::stretch::sinc(-self.late[side], self.speed[side], |k| {
            // Not written yet, there is nothing to read.
            let at = write + k;
            if k >= 0 || k < oldest { [0.0; N] } else { channels(&line[(if at < 0 { at + line.len() as i64 } else { at }) as usize]) }
        })
    }

    /// Whether both sides read the same.
    fn even(&self) -> bool {
        self.late[0] == self.late[1] && self.speed[0] == self.speed[1]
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
    /// Where they were at the last read: the head, and one still leaving with the shares of both.
    place: Place,
    left: Option<(Place, [f64; 2])>,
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
            place: Place::default(),
            left: None,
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
        self.place = self.head.place(&self.runs, self.line.len(), self.written, wobble);
        self.left = self.leaving.map(|(mut head, left)| {
            let place = head.place(&self.runs, self.line.len(), self.written, wobble);
            let (was, is) = (FRAC_PI_2 * left).sin_cos();
            let left = left - 1.0 / (MOVE * self.rate);
            self.leaving = (left > 0.0).then_some((head, left));
            (place, [is, was])
        });
        let left = self.heard(0, &self.line, 0, |x| *x);
        if self.place.even() && self.left.is_none_or(|(place, _)| place.even()) { left } else { [left[0], self.heard(1, &self.line, 0, |x| *x)[1]] }
    }

    /// What `side`'s heads find where the last read was, on this or another `line` as long, of what is
    /// there since sample `since`.
    fn heard<const N: usize, T>(&self, side: usize, line: &[T], since: u64, channels: impl Fn(&T) -> [f64; N]) -> [f64; N] {
        let heard = self.place.read(side, line, since, &channels);
        let Some((place, [is, was])) = self.left else { return heard };
        let old = place.read(side, line, since, &channels);
        std::array::from_fn(|k| heard[k] * is + old[k] * was)
    }

    /// How many samples it is until what is sent along it now is heard on both sides.
    pub fn longest(&self) -> f64 {
        self.lengths[0].max(self.lengths[1])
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

/// What each of the first `N` times round adds to what is heard of an `EchoLine`, kept apart so that
/// each can be heard at a level of its own: lines beside it, one for what has been round once, one for
/// what has twice, read by the same heads. They hold it as loud as it was sent, and how much the
/// feedback has left of it. What is done to all that is heard at once (a curve it is bent by) is done
/// to each as the same gain, so together they are what goes round on the line itself.
/// They run only once one is wanted: what was on its way before is in none of them.
pub struct Rounds<const N: usize> {
    /// On each side all of them, and what is left of each; memory the system gives only as it is written.
    kept: Vec<[[[f32; N]; 2]; 2]>,
    /// Since which sample they run, none while they don't, how far they are open, and how long none has
    /// been wanted.
    since: Option<u64>,
    open: f64,
    idle: f64,
    cuts: [Cuts; N],
    /// On each side what is heard of each now, and how much the feedback has left of it.
    pub heard: [[f64; N]; 2],
    pub left: [[f64; N]; 2],
}

/// How long they take to open, in seconds: a sound cut in two there would click where one part is louder.
const OPENS: f64 = 0.01;

impl<const N: usize> Rounds<N> {
    /// Some beside `line`.
    pub fn new(line: &EchoLine) -> Self {
        Self { kept: vec![[[[0.0; N]; 2]; 2]; line.line.len()], since: None, open: 0.0, idle: 0.0, cuts: [Cuts::default(); N], heard: [[0.0; N]; 2], left: [[0.0; N]; 2] }
    }

    /// Before a block of `len` samples: whether they run in it, as they do while one is `wanted` and
    /// until all that is in them has gone by.
    pub fn runs(&mut self, line: &EchoLine, wanted: bool, len: usize) -> bool {
        self.idle = if wanted { 0.0 } else { self.idle + len as f64 };
        if self.since.is_none() && wanted {
            (self.since, self.cuts) = (Some(line.written), [Cuts::default(); N]);
            self.open = if line.fresh() { 1.0 } else { 0.0 };
        } else if self.idle > line.longest() * (N + 1) as f64 {
            self.since = None;
        }
        self.since.is_some()
    }

    /// Reads them where `line` was just read, what was heard there bent by `gain` on each side and cut
    /// as `cuts` cuts it.
    pub fn read(&mut self, line: &EchoLine, gain: [f64; 2], cuts: &Cuts) {
        let since = self.since.unwrap_or(line.written);
        for side in 0..2 {
            let heard = line.heard(side, &self.kept, since, |x| x[0][side].map(|x| x as f64));
            let at = line.written.saturating_sub(line.place.late[side].round() as u64);
            self.left[side] = if at < since { [0.0; N] } else { self.kept[(at % self.kept.len() as u64) as usize][1][side].map(|x| x as f64) };
            for k in 0..N {
                self.cuts[k].takes = cuts.takes;
                self.heard[side][k] = self.cuts[k].run(heard[k] * gain[side], side);
            }
        }
    }

    /// Sends them along, before `line` is written: `x` as the first time round, each as the one after
    /// it, bent by `gain`, as far on the other side as `bounce` says and the `feedback` of it left.
    pub fn write(&mut self, line: &EchoLine, x: [f64; 2], gain: [f64; 2], bounce: f64, feedback: f64) {
        self.open = (self.open + 1.0 / (OPENS * line.rate)).min(1.0);
        let at = (line.written % self.kept.len() as u64) as usize;
        let [kept, left] = &mut self.kept[at];
        for (side, other) in [(0, 1), (1, 0)] {
            (kept[side][0], left[side][0]) = ((x[side] * self.open) as f32, 1.0);
            for k in 1..N {
                let [own, across] = [side, other].map(|side| self.heard[side][k - 1] * gain[side]);
                kept[side][k] = (own + (across - own) * bounce) as f32;
                left[side][k] = ((self.left[side][k - 1] + (self.left[other][k - 1] - self.left[side][k - 1]) * bounce) * feedback) as f32;
            }
        }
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
