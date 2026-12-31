//! The Beat Repeat: catches a piece of what is playing and repeats it in time. Where it catches and
//! what it makes of it follows from where it is in the song (`model::beat_repeat`); this keeps what
//! it heard (`tape`), plays the pieces from there and splices them.
//!
//! What was caught goes on sounding as it came, as the first piece; every repeat after it plays it
//! again from its start. Where a piece starts is known before, so it fades over on the way there and
//! has arrived by its line: a beat keeps all of its attack, a repeat's and the one the sound comes
//! back on. A piece played backwards starts from what is heard just then, so that one fades over from
//! its line on.
//!
//! A hold, and what automation changes on a line, is seen no sooner than the first slice after it.
//! So this is late by a slice and as long as the shortest fade takes: what comes out has then not
//! come to the line yet, and a hold let go on a beat gives it back whole.
//!
//! Where a loop starts over in the middle of a repeat, what that repeat caught is looked for among
//! the last ones and played on from there; one it never heard the start of isn't played.

use super::dsp::{Block, Context, Effect, Glides, SLICE, db_to_gain, param, peak};
use super::filter::{Filter, FilterState};
use super::tape::{Clock, Place, Player, QUICK, Tape, faded};
use crate::model::beat_repeat::{self as b, Piece, Settings};
use crate::model::{Bars, seconds_to_beats};

/// The shortest fade, in samples: what is learned only as its line comes.
const LEAD: usize = 64;
/// How late it is, in samples, which it says so the mix lines up.
pub const LATENCY: usize = SLICE + LEAD;
/// Seconds of input kept: what was caught four bars ago at 60 BPM, and as long again for a loop.
const KEPT: f64 = 32.0;
/// Seconds of what a hold caught that are set aside, to be there however long it is held: twice a
/// dotted whole note at 60 BPM.
const HELD: f64 = 12.0;
/// How many catches it remembers, for a loop to come back into.
const CATCHES: usize = 32;
/// Most sections of a song it keeps to the bars of.
const SECTIONS: usize = 512;
/// How long before a line of the grid a hold may be pressed and still catch from there, in seconds,
/// and at most as a share of the grid.
const HASTY: f64 = 0.03;
const HASTY_SHARE: f64 = 0.25;
/// How many samples the filter goes in one line from one cutoff to the next.
const STRETCH: usize = 16;
/// How far past a line, in beats, it is taken to be over, so rounding can't leave a sample behind.
const PAST: f64 = 1e-9;
/// The same in samples: what is nearer is there.
const NEAR: f64 = 1e-3;
/// Nearer than this, in beats, two lines are one.
const APART: f64 = 2e-6;
/// How long before what it caught a repeat reads the tape at most, in seconds: to fade in over.
const BEFORE: f64 = 0.2;
/// Quieter than this, in dB, a repeat is silence.
const SILENT: f64 = -90.0;

/// A level on its way to another, as half a cosine rises, there in as many samples as it is given.
#[derive(Clone, Copy, Default)]
struct Swap {
    from: f64,
    to: f64,
    left: f64,
    all: f64,
}

impl Swap {
    fn at(level: f64) -> Self {
        Self { from: level, to: level, left: 0.0, all: 1.0 }
    }

    fn level(&self) -> f64 {
        if self.left <= 0.0 { self.to } else { self.from + (self.to - self.from) * faded(self.left, self.all) }
    }

    /// To `to` within `samples`, unless it is on its way there.
    fn aim(&mut self, to: f64, samples: f64) {
        if to != self.to {
            *self = Self { from: self.level(), to, left: samples, all: samples.max(1.0) };
        }
    }

    fn next(&mut self) -> f64 {
        let level = self.level();
        self.left -= 1.0;
        level
    }

    /// Whether there is anything of it now or to come.
    fn on(&self) -> bool {
        self.to > 0.0 || self.left > 0.0
    }
}

/// How long a fade takes with `left` samples until its line: just that, but where the line was only
/// learned of now no less than it takes not to click.
fn until(left: f64, fade: f64) -> f64 {
    left.max(fade.min(LEAD as f64) - 1.0)
}

/// A repeat going on.
struct Repeat {
    /// Where in the song it was caught, as written, and where on the tape that is.
    start: f64,
    at: f64,
    held: bool,
    /// The piece going on, where it ends, as heard, and whether the next is on its way already.
    piece: Piece,
    turns: f64,
    coming: Option<Piece>,
    /// Whether the next one was looked at once more, just before its line.
    settled: bool,
    /// Where the whole of it ends, as heard.
    ends: f64,
}

/// A piece as it is played from the tape.
#[derive(Clone, Copy)]
struct Voice {
    /// Where on the tape it is and how far it goes in a sample.
    at: f64,
    speed: f64,
    gain: f64,
    /// How far up the filter's cutoff it is, in octaves.
    cutoff: f64,
    /// Samples since its line (below 0 on its way there), after how many it falls silent, and how
    /// many it takes to fade over.
    since: f64,
    sounds: f64,
    fade: f64,
}

/// The filter the repeats go through, none or one of `filter::KINDS` after it: another fades in over
/// the one before, which has states of its own.
pub(super) struct Tone {
    kind: usize,
    filter: Filter,
    states: [FilterState; 2],
    was: Option<(usize, Filter)>,
    old: [FilterState; 2],
    fade: Swap,
    /// Whether it has been anywhere to glide from.
    begun: bool,
}

impl Tone {
    pub(super) fn new(rate: f64) -> Self {
        let states = || {
            let mut states = [FilterState::default(), FilterState::default()];
            states.iter_mut().for_each(|s| s.room(rate));
            states
        };
        Self { kind: 0, filter: Filter::default(), states: states(), was: None, old: states(), fade: Swap::at(1.0), begun: false }
    }

    pub(super) fn clear(&mut self) {
        self.states.iter_mut().for_each(FilterState::clear);
        (self.was, self.fade, self.begun) = (None, Swap::at(1.0), false);
    }

    /// To `kind` at `hz` with `resonance` (0 to 1), there after `STRETCH`
    /// samples; another kind within `fade`.
    pub(super) fn aim(&mut self, kind: usize, hz: f64, resonance: f64, rate: f64, fade: f64) {
        if kind != self.kind && self.was.is_none() {
            if self.begun {
                self.was = Some((self.kind, self.filter));
                std::mem::swap(&mut self.states, &mut self.old);
                self.states.iter_mut().for_each(FilterState::clear);
                self.fade = Swap::at(0.0);
                self.fade.aim(1.0, fade);
            }
            (self.kind, self.begun) = (kind, false);
        }
        if self.kind > 0 {
            self.filter.aim(self.kind - 1, hz, resonance, rate, self.begun.then_some(STRETCH));
        }
        self.begun = true;
    }

    pub(super) fn run(&mut self, x: [f64; 2]) -> [f64; 2] {
        let through = |kind: usize, filter: &mut Filter, states: &mut [FilterState; 2]| {
            if kind == 0 {
                return x;
            }
            let tuned = filter.next();
            [states[0].run(x[0], &tuned), states[1].run(x[1], &tuned)]
        };
        let new = through(self.kind, &mut self.filter, &mut self.states);
        let Some((kind, filter)) = &mut self.was else { return new };
        let old = through(*kind, filter, &mut self.old);
        let come = self.fade.next();
        if self.fade.left <= 0.0 {
            self.was = None;
        }
        [0, 1].map(|side| old[side] + (new[side] - old[side]) * come)
    }
}

pub struct BeatRepeat {
    rate: f64,
    bars: Bars,
    tape: Tape,
    clock: Clock,
    player: Player,
    /// The last catches: where in the song, as written, and on the tape; and where the next goes.
    catches: [(f64, f64); CATCHES],
    caught: usize,
    repeat: Option<Repeat>,
    voice: Option<Voice>,
    /// The next place it may catch, as written and as heard, and up to where that has been settled.
    line: (f64, f64),
    settled: f64,
    /// How many samples were written when a sound last came in.
    sounded: f64,
    /// The first sample heard since the song was started or stopped.
    first: f64,
    /// Whether Hold is on; where a hold just pressed catches, as written, and from which sample on
    /// one just let go is over.
    holding: bool,
    press: Option<f64>,
    release: Option<f64>,
    /// How far the repeats are in; how much of the sound itself is heard with them and without.
    inside: Swap,
    beside: Swap,
    alone: Swap,
    tone: Tone,
    /// The settings a block before, for when the grid is changed, and how long its fades are.
    was: Option<Settings>,
    smooth: f64,
    glides: Glides,
    last: Option<super::Probe>,
}

impl BeatRepeat {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            bars: Bars::with_room(SECTIONS),
            tape: Tape::new(rate, KEPT, LATENCY).setting_aside(rate, HELD),
            clock: Clock::new(LATENCY, LEAD),
            player: Player::default(),
            catches: [(f64::NAN, 0.0); CATCHES],
            caught: 0,
            repeat: None,
            voice: None,
            line: (f64::INFINITY, f64::INFINITY),
            settled: f64::NEG_INFINITY,
            sounded: f64::NEG_INFINITY,
            first: 0.0,
            holding: false,
            press: None,
            release: None,
            inside: Swap::default(),
            beside: Swap::default(),
            alone: Swap::at(1.0),
            tone: Tone::new(rate),
            was: None,
            smooth: 0.0,
            glides: Glides::new(),
            last: None,
        }
    }

    fn heard(&self, written: f64) -> f64 {
        self.clock.swing.heard(written)
    }

    /// Looks for the next place to catch after `settled`.
    fn look_on(&mut self, set: &Settings) {
        let line = set.line_from(&self.bars, self.settled + APART);
        self.line = (line, self.heard(line));
    }

    /// Looks for it at `written` or after.
    fn look_from(&mut self, set: &Settings, written: f64) {
        self.settled = written - APART * 2.0;
        self.look_on(set);
    }

    /// The repeat going on ends once its length is over, or where the next is caught.
    fn end(&mut self, set: &Settings) {
        let next = if set.fires(self.line.0) { self.line.1 } else { f64::INFINITY };
        let swing = self.clock.swing;
        if let Some(r) = &mut self.repeat {
            r.ends = if r.held { f64::INFINITY } else { swing.heard(r.start + set.length).min(next) };
        }
    }

    /// Takes in where the song's clock is and what became of the settings, at a block's start.
    fn begin(&mut self, ctx: &Context, set: &Settings) {
        let news = self.clock.follow(ctx);
        let beat = self.clock.swing.written(ctx.beat);
        if news.woke || news.started {
            // What was heard before isn't what comes before now.
            self.first = self.tape.written() as f64;
            (self.repeat, self.press, self.release, self.holding) = (None, None, None, false);
            self.catches = [(f64::NAN, 0.0); CATCHES];
            self.inside.aim(0.0, QUICK * self.rate);
            self.look_from(set, beat);
        } else {
            // Another interval or offset has its lines elsewhere.
            self.look_on(set);
        }
        if set.hold && (!self.holding || (news.jumped && self.press.is_some())) {
            self.holding = true;
            let early = seconds_to_beats(HASTY, ctx.tempo).min(set.grid * HASTY_SHARE);
            self.press = Some(set.grid_line(&self.bars, beat + early));
        } else if !set.hold && self.holding {
            // Let go within the last slice: over by its start.
            (self.holding, self.press) = (false, None);
            self.release = Some(self.tape.written() as f64 + (self.clock.late() - LATENCY) as f64 - (SLICE + LEAD) as f64);
        }
        let swing = self.clock.swing;
        if let Some(r) = &mut self.repeat {
            let other = self.was.is_some_and(|was| was.recuts(set));
            if other && r.coming.is_none() {
                set.recut(&mut r.piece, swing.written(self.clock.beat(0) + LEAD as f64 * self.clock.pace) - r.start);
            }
            r.turns = swing.heard(r.start + r.piece.end());
        }
        self.end(set);
        self.was = Some(*set);
    }

    /// Catches what is at `line`, as written, while what comes out is at `beat`.
    fn catch(&mut self, set: &Settings, line: f64, beat: f64, held: bool, smooth: f64) {
        let at = self.tape.now() + (self.heard(line) - beat) / self.clock.pace;
        if held && at < self.first - 1.0 {
            // It wasn't heard: from the next line on.
            self.press = Some(line + set.grid);
            return;
        }
        if !held {
            self.catches[self.caught % CATCHES] = (line, at);
            self.caught += 1;
        }
        if held {
            self.tape.keep(at);
        }
        self.resume(set, (line, at), held, beat, beat, smooth);
    }

    /// Goes on with the repeat caught at `line`, `at` on the tape, as it is by `to`, what comes out
    /// being at `beat`.
    fn resume(&mut self, set: &Settings, (line, at): (f64, f64), held: bool, to: f64, beat: f64, smooth: f64) {
        let mut piece = set.first(line);
        while self.heard(line + piece.end()) <= to + PAST {
            piece = set.after(line, &piece);
        }
        self.repeat = Some(Repeat { start: line, at, held, piece, turns: self.heard(line + piece.end()), coming: None, settled: false, ends: f64::INFINITY });
        if piece.index > 0 {
            self.play(set, &piece, (beat - self.heard(line + piece.from)) / self.clock.pace, smooth);
        }
        self.inside.aim(if piece.index > 0 { 1.0 } else { 0.0 }, LEAD as f64);
    }

    /// `piece` of what was caught at `start`, `at` on the tape, as it is played `since` samples after
    /// its line; faded over to in `smooth` at most.
    fn voice(&self, set: &Settings, (start, at): (f64, f64), piece: &Piece, since: f64, smooth: f64) -> Voice {
        let samples = |from: f64, to: f64| (self.heard(start + to) - self.heard(start + from)) / self.clock.pace;
        let size = samples(piece.from, piece.end());
        let speed = (piece.semitones / 12.0).exp2();
        // What had been caught of it by its line: more than that can't be played backwards, nor
        // quicker than it came.
        let there = size.min(self.tape.now() - since - at);
        let fade = smooth.min(size * 0.5);
        let mut sounds = size * set.gate;
        if speed > 1.0 || piece.backwards {
            sounds = sounds.min(there / speed);
        }
        // No gap too short to come back up from.
        if size - sounds < LEAD as f64 {
            sounds = f64::INFINITY;
        }
        let along = speed * since;
        let place = if piece.backwards { at + there - along } else { at + along };
        Voice {
            // At its own pace it is as it was heard, sample for sample.
            at: if speed == 1.0 { place.round() } else { place },
            speed: if piece.backwards { -speed } else { speed },
            gain: if piece.level < SILENT { 0.0 } else { db_to_gain(piece.level) },
            cutoff: piece.cutoff / 12.0,
            since,
            sounds,
            fade,
        }
    }

    /// Plays `piece` from now on, `since` samples after its line.
    fn play(&mut self, set: &Settings, piece: &Piece, since: f64, smooth: f64) {
        let Some(caught) = self.repeat.as_ref().map(|r| (r.start, r.at)) else { return };
        self.voice = Some(self.voice(set, caught, piece, since, smooth));
        self.player.moved = true;
        if !self.inside.on() {
            // The repeats come in as a whole, from nothing.
            self.player.reset();
            self.tone.clear();
        }
    }

    /// Goes on to `beat` of the song as heard: catches, goes from piece to piece, comes to an end.
    fn go_on(&mut self, set: &Settings, beat: f64, smooth: f64) {
        let (pace, now) = (self.clock.pace, self.tape.now());
        let lead = LEAD as f64 * pace;
        if self.release.is_some_and(|at| now >= at) {
            self.release = None;
            if self.repeat.as_ref().is_some_and(|r| r.held) {
                self.repeat = None;
                self.inside.aim(0.0, LEAD as f64);
            }
        }
        if !self.clock.behind_a_jump() {
            while beat + APART >= self.line.1 - lead {
                let line = self.line.0;
                if !self.repeat.as_ref().is_some_and(|r| r.held) && set.fires(line) {
                    self.catch(set, line, beat, false, smooth);
                }
                self.settled = line;
                self.look_on(set);
                self.end(set);
            }
            if let Some(line) = self.press.filter(|line| beat + PAST >= self.heard(*line) - lead) {
                self.press = None;
                self.catch(set, line, beat, true, smooth);
            }
        }
        // On to the piece that has come.
        while let Some(r) = self.repeat.as_ref().filter(|r| beat + PAST >= r.turns.min(r.ends)) {
            if r.ends <= r.turns + PAST {
                self.repeat = None;
                self.inside.aim(0.0, LEAD as f64);
                break;
            }
            let (start, since) = (r.start, (beat - r.turns) / pace);
            let came = r.coming.is_some();
            let piece = r.coming.unwrap_or_else(|| set.after(start, &r.piece));
            let turns = self.heard(start + piece.end());
            if let Some(r) = &mut self.repeat {
                (r.piece, r.turns, r.coming, r.settled) = (piece, turns, None, false);
            }
            if !came && turns > beat + PAST {
                self.play(set, &piece, since, smooth);
                self.inside.aim(1.0, self.voice.map_or(smooth, |v| v.fade));
            }
        }
        let Some(r) = &self.repeat else { return };
        let left = (r.turns - beat) / pace;
        let size = (r.turns - self.heard(r.start + r.piece.from)) / pace;
        let last = r.ends <= r.turns + PAST;
        if !last && r.piece.index > 0 {
            // It was coming to an end until something was turned.
            self.inside.aim(1.0, smooth);
        }
        if last || r.settled {
            // The end is known before as well.
            let left = (r.ends - beat) / pace;
            let fade = smooth.min(size * 0.5);
            if last && left <= fade + NEAR {
                self.inside.aim(0.0, until(left, fade));
            }
            return;
        }
        // While the piece going on is silent there is that long to come back up in.
        let gap = self.voice.filter(|v| r.piece.index > 0 && v.sounds.is_finite()).map_or(f64::INFINITY, |v| size - v.sounds);
        let fade = smooth.min(size * 0.5).min(gap);
        let settling = left <= LEAD as f64 + NEAR;
        if left > fade + NEAR && !settling {
            return;
        }
        let next = set.after(r.start, &r.piece);
        if next.backwards {
            // From its line on: there is nothing past it yet to play on the way there.
            if settling && r.coming.is_none_or(|c| c.backwards) {
                return;
            }
        }
        let came = r.coming;
        if let Some(r) = &mut self.repeat {
            r.settled = settling;
            r.coming = (!next.backwards).then_some(next);
        }
        if came != Some(next) && !next.backwards {
            self.play(set, &next, -left, fade);
            self.inside.aim(1.0, until(left, fade));
        }
    }

    /// What was caught at `line` last, where it still has that.
    fn last_catch(&self, line: f64) -> Option<(f64, f64)> {
        self.catches.iter().filter(|c| (c.0 - line).abs() < 1e-6 && self.tape.has(c.1)).copied().max_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// The clock went elsewhere, and what comes out is about to: `beat` is where that is, as heard,
    /// `LEAD` samples before it.
    fn rejoin(&mut self, set: &Settings, beat: f64, smooth: f64) {
        let to = self.clock.swing.written(beat + LEAD as f64 * self.clock.pace);
        self.look_from(set, to);
        if let Some(r) = self.repeat.as_mut().filter(|r| r.held) {
            // Held on: the piece going on ends here and the next starts on the grid there.
            let line = set.grid_line(&self.bars, to);
            r.start = line - r.piece.end();
            (r.turns, r.coming, r.settled) = (self.clock.swing.heard(line), None, false);
            return;
        }
        self.repeat = None;
        // Into the middle of a repeat it still has.
        let caught = set.going_on(&self.bars, to).filter(|line| *line < to - APART * 2.0).and_then(|line| self.last_catch(line));
        match caught {
            Some(caught) => {
                self.resume(set, caught, false, beat + LEAD as f64 * self.clock.pace, beat, smooth);
                self.end(set);
            }
            None => self.inside.aim(0.0, LEAD as f64),
        }
    }
}

impl Effect for BeatRepeat {
    fn comes_late(&mut self, samples: u32) {
        self.clock.set_late(samples as usize + LATENCY);
    }

    fn follow_bars(&mut self, bars: &Bars) {
        self.bars.copy(bars);
    }

    fn rests(&self, ctx: &Context, params: &[f32], _samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>]) -> Option<super::rest::After> {
        // It repeats silence as it does a sound, and has where it is made up for after (`rested`). What it
        // can't is going elsewhere in the song, and a hold: it runs for those.
        let busy = self.was.is_none()
            || self.holding
            || self.press.is_some()
            || self.release.is_some()
            || param(params, b::HOLD, 0.0) >= 0.5
            || self.clock.behind_a_jump()
            || !self.clock.goes_on(ctx)
            || self.repeat.as_ref().is_some_and(|r| r.at - BEFORE * self.rate < self.sounded);
        Some(super::rest::After::fed(if busy { f64::INFINITY } else { 0.5 }))
    }

    /// Goes on `samples` later, having heard nothing: with what it would have caught until then, silence,
    /// and in the middle of what it would be repeating.
    fn rested(&mut self, samples: u32) {
        let Some(set) = self.was else { return };
        self.clock.skip(samples as u64);
        self.tape.skip(samples as u64, u64::MAX);
        let (pace, now, next) = (self.clock.pace, self.tape.now(), self.clock.beat(0));
        // What came out last, and up to where it has caught by then.
        let beat = next - pace;
        let to = self.clock.swing.written(beat + LEAD as f64 * pace);
        let kept = to - KEPT * self.rate * pace;
        if kept > self.settled {
            self.look_from(&set, kept);
        } else {
            self.look_on(&set);
        }
        while beat + APART >= self.line.1 - LEAD as f64 * pace {
            let (line, heard) = self.line;
            if set.fires(line) {
                self.catches[self.caught % CATCHES] = (line, now + (heard - beat) / pace);
                self.caught += 1;
            }
            self.settled = line;
            self.look_on(&set);
        }
        self.settled = self.settled.max(to);
        (self.repeat, self.voice, self.inside) = (None, None, Swap::at(0.0));
        if let Some(caught) = set.going_on(&self.bars, to).and_then(|line| self.last_catch(line)) {
            self.resume(&set, caught, false, next, next, self.smooth);
            self.end(&set);
            // It has been in the repeats for long, or is in the piece they are of.
            self.inside = Swap::at(self.inside.to);
        }
    }

    fn probe_resting(&self, ctx: &Context) -> Option<super::Probe> {
        let beat = ctx.beat - self.clock.late() as f64 * ctx.beats_per_sample;
        self.last.map(|last| super::Probe { input: 0.0, output: 0.0, beat: ctx.swing.written(beat), caught: None, ..last })
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let set = Settings::read(params);
        let smooth = param(params, b::SMOOTH, 5.0) / 1000.0 * self.rate;
        self.smooth = smooth;
        let sink = 1.0 / (QUICK * self.rate);
        let kind = param(params, b::FILTER, 0.0).round() as usize;
        // How much of the sound itself is heard beside the repeats, and where there are none.
        let mode = param(params, b::MODE, 1.0).round() as usize;
        let (beside, alone) = (if mode == b::MIXED { 1.0 } else { 0.0 }, if mode == b::ONLY { 0.0 } else { 1.0 });
        if self.was.is_none() {
            (self.beside, self.alone) = (Swap::at(beside), Swap::at(alone));
        }
        self.beside.aim(beside, smooth);
        self.alone.aim(alone, smooth);
        if peak(buf, ctx.len) > super::rest::SILENT {
            self.sounded = self.tape.written() as f64 + ctx.len as f64;
        }
        self.begin(ctx, &set);
        let glide = self.glides.begin(params, ctx.len);
        let mut input = 0f32;
        for i in 0..ctx.len {
            self.tape.write([buf.l[i], buf.r[i]]);
            self.go_on(&set, self.clock.beat(i), smooth);
            let dry = self.tape.dry();
            let mut wet = [0.0; 2];
            let sounding = self.inside.on();
            let inside = self.inside.next();
            if sounding && let Some(v) = &mut self.voice {
                let closing = v.sounds - v.since;
                let shuts = v.fade.min(v.sounds * 0.5);
                let (gain, fade) = if closing <= shuts + NEAR { (0.0, closing) } else if v.since < -NEAR { (v.gain, until(-v.since, v.fade)) } else { (v.gain, v.fade) };
                wet = self.player.play(&self.tape, Place { at: v.at, gain }, fade.max(1.0), sink);
                v.at += v.speed;
                v.since += 1.0;
                if self.tape.written().is_multiple_of(STRETCH as u64) || !self.tone.begun {
                    let hz = glide.at(b::CUTOFF, i, 2000.0) * v.cutoff.exp2();
                    self.tone.aim(kind, hz.clamp(20.0, 20000.0), glide.at(b::RESONANCE, i, 0.0) / 100.0, self.rate, QUICK * self.rate);
                }
                wet = self.tone.run(wet);
            }
            let through = self.beside.next() * inside + self.alone.next() * (1.0 - inside);
            let mix = (glide.at(b::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let out = [0, 1].map(|side| dry[side] + (dry[side] * through + wet[side] * inside - dry[side]) * mix);
            input = input.max(dry[0].abs().max(dry[1].abs()) as f32);
            (buf.l[i], buf.r[i]) = (out[0] as f32, out[1] as f32);
            if self.clock.pass() {
                self.rejoin(&set, self.clock.beat(i + 1), smooth);
            }
        }
        if !self.clock.behind_a_jump() {
            self.settled = self.settled.max(self.clock.swing.written(self.clock.beat(ctx.len - 1) + LEAD as f64 * self.clock.pace));
        }
        self.last = Some(super::Probe {
            input,
            output: peak(buf, ctx.len),
            gain: 1.0,
            beat: self.clock.swing.written(self.clock.beat(0)),
            caught: self.repeat.as_ref().map(|r| r.start),
            ..Default::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use super::super::measure::{self, rms, roughest};
    use super::*;
    use crate::model::{AutomationLane, AutomationPoint, AutomationShape, ClipContent, Device, ExpressionKind, Groove, ModSource, Modulation, Modulator, ParamTarget, Uid};

    const RATE: f64 = 48000.0;
    /// Samples a beat at 120 BPM.
    const BEAT: usize = 24_000;

    fn device(edits: &[(usize, f32)]) -> Device {
        let mut d = Device::create("Beat Repeat", Uid(900)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d
    }

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        device(edits).params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// How a song is played through one in a test.
    #[derive(Clone)]
    struct Play {
        rate: f64,
        /// How long each block is, over and over.
        blocks: &'static [usize],
        /// How late what comes in is.
        late: usize,
        swing: Groove,
        /// The beat a loop starts over at and the one it does so from.
        looping: Option<(f64, f64)>,
        /// The tempo from a beat on.
        then: Option<(f64, f64)>,
        playing: bool,
    }

    impl Default for Play {
        fn default() -> Self {
            Self { rate: RATE, blocks: &[SLICE], late: 0, swing: Groove::default(), looping: None, then: None, playing: true }
        }
    }

    impl Play {
        /// `seconds` of `input` (each sample by its number) from beat `from` on, at 120 BPM with the
        /// parameters `at` has at each block's beat; how late it is taken off what comes out.
        fn from(&self, from: f64, seconds: f64, at: impl Fn(f64) -> Vec<f32>, input: impl Fn(usize) -> f32) -> Vec<f32> {
            let mut fx = BeatRepeat::new(self.rate);
            let bars = Bars::new(&[]);
            let (mut out, mut n, mut beat) = (Vec::new(), 0usize, from);
            let mut tempo = 120.0;
            let total = (seconds * self.rate) as usize + LATENCY + self.late;
            for k in 0.. {
                if n >= total {
                    break;
                }
                if let Some((_, other)) = self.then.filter(|t| beat >= t.0 - 1e-9) {
                    tempo = other;
                }
                let pace = tempo / 60.0 / self.rate;
                let mut len = self.blocks[k % self.blocks.len()];
                let mut wraps = false;
                if let Some((_, end)) = self.looping {
                    let left = ((end - beat) / pace).round() as usize;
                    wraps = left <= len;
                    len = len.min(left);
                }
                let mut block = Block::default();
                for i in 0..len {
                    let v = (n + i).checked_sub(self.late).map_or(0.0, &input);
                    (block.l[i], block.r[i]) = (v, v);
                }
                let ctx = Context { sample_rate: self.rate as f32, beat, position: beat, beats_per_sample: pace, len, tempo, playing: self.playing, frame: n as u64, scale: 0, swing: self.swing, oversample: 1, behind: 0.0 };
                fx.comes_late(self.late as u32);
                fx.follow_bars(&bars);
                fx.process(&ctx, &at(beat), &mut block);
                out.extend_from_slice(&block.l[..len]);
                n += len;
                beat = if wraps { self.looping.unwrap().0 } else { beat + len as f64 * pace };
            }
            out.split_off(LATENCY + self.late)
        }
    }

    fn run(edits: &[(usize, f32)], beats: f64, input: impl Fn(usize) -> f32) -> Vec<f32> {
        let values = values(edits);
        Play::default().from(0.0, beats / 2.0, |_| values.clone(), input)
    }

    /// Each sample its own number.
    fn ramp(n: usize) -> f32 {
        n as f32
    }

    fn tone(hz: f64, rate: f64) -> impl Fn(usize) -> f32 + Clone {
        move |n| (0.5 * (TAU * hz * n as f64 / rate).sin()) as f32
    }

    /// The sample `beats` in.
    fn at(beats: f64) -> usize {
        (beats * BEAT as f64).round() as usize
    }

    /// A click on each beat, none as loud as another.
    fn clicks(n: usize) -> f32 {
        let (beat, since) = (n / BEAT, n % BEAT);
        if since < 480 { (0.3 + 0.05 * beat as f32) * (1.0 - since as f32 / 480.0) * if since % 48 < 24 { 1.0 } else { -1.0 } } else { 0.0 }
    }

    #[test]
    fn at_rest_it_passes_the_sound_as_it_is() {
        let input = tone(441.0, RATE);
        for edits in [&[(b::CHANCE, 0.0)][..], &[(b::MIX, 0.0), (b::DECAY, 3.0), (b::PITCH, -3.0), (b::FILTER, 1.0)]] {
            let out = run(edits, 9.0, &input);
            assert!(out.iter().enumerate().all(|(n, v)| *v == input(n)), "{edits:?}");
        }
        // Between repeats too.
        let out = run(&[], 9.0, &input);
        assert!((0..at(3.24)).chain(at(4.0)..at(7.24)).all(|n| out[n] == input(n)));
    }

    #[test]
    fn it_repeats_what_it_caught_sample_for_sample_on_the_grid() {
        let out = run(&[], 9.0, ramp);
        for bar in 0..2 {
            for k in 0..4 {
                let line = at(bar as f64 * 4.0 + 3.0) + k * BEAT / 4;
                // Up to where the next fades in.
                for n in line..line + BEAT / 4 - 240 {
                    assert_eq!(out[n] as usize, n - k * BEAT / 4, "bar {bar}, piece {k}");
                }
            }
        }
    }

    #[test]
    fn every_repeat_and_the_beat_after_keep_their_attack() {
        for smooth in [1.0, 5.0, 20.0] {
            let out = run(&[(b::SMOOTH, smooth), (b::LENGTH, 4.0)], 9.0, clicks);
            for (line, from) in [(3.25, 3.0), (3.5, 3.0), (3.75, 3.0), (4.0, 4.0)] {
                for i in 0..480 {
                    let (is, was) = (out[at(line) + i], clicks(at(from) + i));
                    assert!((is - was).abs() < 1e-6, "{smooth} ms, beat {line}, sample {i}: {is}, not {was}");
                }
            }
        }
    }

    #[test]
    fn nothing_it_does_clicks() {
        let settings: &[&[(usize, f32)]] = &[
            &[],
            &[(b::INTERVAL, 1.0), (b::OFFSET, 0.0), (b::LENGTH, 4.0), (b::GRID, 5.0)],
            &[(b::INTERVAL, 0.0), (b::OFFSET, 1.0), (b::LENGTH, 7.0), (b::GRID, 5.0), (b::CHANCE, 50.0)],
            &[(b::OFFSET, 4.0), (b::LENGTH, 12.0), (b::GRID, 3.0), (b::ACCELERATE, 4.0)],
            &[(b::OFFSET, 4.0), (b::LENGTH, 12.0), (b::GRID, 6.0), (b::ACCELERATE, -3.3), (b::RAMP, 1.0)],
            &[(b::LENGTH, 4.0), (b::GATE, 40.0), (b::DECAY, 4.0)],
            &[(b::OFFSET, 0.0), (b::LENGTH, 16.0), (b::GATE, 97.0), (b::PITCH, -3.0)],
            &[(b::OFFSET, 0.0), (b::LENGTH, 16.0), (b::PITCH, 1.5), (b::GRID, 3.0)],
            &[(b::OFFSET, 0.0), (b::LENGTH, 16.0), (b::REVERSE, 100.0), (b::ACCELERATE, -2.0)],
            &[(b::OFFSET, 0.0), (b::LENGTH, 16.0), (b::REVERSE, 50.0), (b::PITCH, -1.0), (b::VARIATION, 70.0), (b::GATE, 80.0)],
            &[(b::OFFSET, 0.0), (b::LENGTH, 16.0), (b::FILTER, 2.0), (b::CUTOFF, 200.0), (b::CUTOFF_STEP, 12.0)],
            &[(b::MODE, 0.0), (b::LENGTH, 4.0)],
            &[(b::MODE, 2.0), (b::LENGTH, 4.0), (b::DECAY, 6.0)],
        ];
        for edits in settings {
            let out = run(edits, 24.0, tone(90.0, RATE));
            let most = roughest(&out);
            // As it comes it moves 0.006 a sample; with its repeats over it, twice that.
            assert!(most < 0.02, "{edits:?}: {most}");
        }
    }

    #[test]
    fn it_repeats_on_the_songs_swing() {
        // Full swing on sixteenths: every second one a third of one late.
        let swing = Groove { origin: 0.0, unit: 0.25, amount: 1.0 };
        let values = values(&[]);
        let out = Play { swing, ..Default::default() }.from(0.0, 2.2, |_| values.clone(), ramp);
        for k in 0..4 {
            let line = swing.heard(3.0 + k as f64 * 0.25);
            let n = at(line);
            assert!((out[n + 4] - (at(3.0) + 4) as f32).abs() <= 1.0, "piece {k} starts at {line}: {}", out[n + 4]);
        }
        assert_eq!(out[at(4.0)] as usize, at(4.0));
    }

    #[test]
    fn it_keeps_to_the_beats_when_the_tempo_changes() {
        // From 120 to 90 BPM in the middle of the second repeat: the next starts on its beat, now
        // later, and plays what was caught at its own pace.
        let values = values(&[(b::LENGTH, 4.0)]);
        let change = 3.375;
        let out = Play { then: Some((change, 90.0)), ..Default::default() }.from(0.0, 3.0, |_| values.clone(), ramp);
        let line = |beat: f64| (change * 24000.0 + (beat - change) * 32000.0).round() as usize;
        for beat in [3.5, 3.75] {
            let n = line(beat);
            assert!((out[n + 200] - (at(3.0) + 200) as f32).abs() < 48.0, "at {beat}: {}", out[n + 200]);
        }
        let n = line(4.0);
        assert_eq!(out[n + 100] as usize, n + 100, "and the sound is back by the bar");
        assert!((out[n - 300] as usize) < n - 6000, "but not before");
    }

    #[test]
    fn it_is_the_same_however_the_blocks_fall() {
        let values = values(&[(b::INTERVAL, 1.0), (b::OFFSET, 0.0), (b::CHANCE, 70.0), (b::LENGTH, 6.0), (b::GRID, 5.0), (b::GATE, 80.0), (b::PITCH, -1.0), (b::REVERSE, 30.0), (b::VARIATION, 40.0), (b::FILTER, 1.0), (b::CUTOFF_STEP, -3.0)]);
        let input = tone(300.0, RATE);
        let whole = Play::default().from(0.0, 6.0, |_| values.clone(), &input);
        let odd = Play { blocks: &[64, 17, 1, 40, 63], ..Default::default() }.from(0.0, 6.0, |_| values.clone(), &input);
        let most = whole.iter().zip(&odd).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        assert!(most < 1e-3, "{most}");
    }

    #[test]
    fn it_does_the_same_at_any_rate() {
        for rate in [44100.0, 96000.0] {
            let values = values(&[]);
            let out = Play { rate, ..Default::default() }.from(0.0, 2.2, |_| values.clone(), ramp);
            let beat = rate / 2.0;
            for k in 0..4 {
                let n = ((3.0 + k as f64 * 0.25) * beat).round() as usize + 50;
                assert!((out[n] as f64 - (3.0 * beat + 50.0)).abs() <= 1.0, "{rate}, piece {k}: {}", out[n]);
            }
        }
    }

    #[test]
    fn it_keeps_to_the_song_after_devices_that_are_late() {
        let values = values(&[(b::VARIATION, 50.0), (b::INTERVAL, 1.0), (b::OFFSET, 1.0)]);
        let input = tone(130.0, RATE);
        let alone = Play::default().from(0.0, 6.0, |_| values.clone(), &input);
        let after = Play { late: 1500, ..Default::default() }.from(0.0, 6.0, |_| values.clone(), &input);
        let most = alone.iter().zip(&after).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        assert!(most < 1e-3, "{most}");
    }

    #[test]
    fn around_a_loop_it_does_the_same_every_time() {
        // Two beats from the middle of what was caught before the loop: it plays that on each time
        // round, as it did the first.
        let values = values(&[(b::OFFSET, 8.0), (b::LENGTH, 8.0), (b::GRID, 3.0)]);
        let play = Play { looping: Some((3.0, 6.0)), ..Default::default() };
        let out = play.from(0.0, 9.0, |_| values.clone(), ramp);
        for round in 0..4 {
            let start = at(6.0 + round as f64 * 3.0);
            for k in 0..2 {
                let n = start + k * BEAT / 2 + 100;
                assert_eq!(out[n] as usize, at(2.0) + 100, "round {round}, piece {k}");
            }
            assert_eq!(out[start + BEAT + 100] as usize, start + BEAT + 100, "then the sound itself");
        }
        // Started inside it, it never heard what was caught: the sound goes on as it comes.
        let out = play.from(3.0, 3.0, |_| values.clone(), ramp);
        assert!((0..at(6.0)).all(|n| out[n] as usize == n));
        // And no way round clicks.
        for looping in [(3.0, 6.0), (2.25, 3.4), (0.0, 3.1), (1.7, 2.9)] {
            let out = Play { looping: Some(looping), ..Default::default() }.from(0.0, 8.0, |_| values.clone(), tone(90.0, RATE));
            assert!(roughest(&out) < 0.03, "{looping:?}: {}", roughest(&out));
        }
    }

    #[test]
    fn once_the_song_is_stopped_what_was_caught_is_gone() {
        let values = values(&[(b::LENGTH, 8.0), (b::OFFSET, 8.0)]);
        let mut fx = BeatRepeat::new(RATE);
        let input = tone(91.0, RATE);
        let mut out = Vec::new();
        for k in 0..1500usize {
            // Stopped in the middle of a repeat, the clock live playing keeps goes on from another
            // beat, and what is played live goes through.
            let playing = k < 1000;
            let beat = if playing { k as f64 * 64.0 / BEAT as f64 } else { 100.0 + (k - 1000) as f64 * 64.0 / BEAT as f64 };
            let mut block = Block::default();
            for i in 0..64 {
                block.l[i] = input(k * 64 + i);
            }
            let ctx = Context { sample_rate: RATE as f32, beat, position: beat, beats_per_sample: 1.0 / BEAT as f64, len: 64, tempo: 120.0, playing, frame: k as u64 * 64, scale: 0, swing: Groove::default(), oversample: 1, behind: 0.0 };
            fx.process(&ctx, &values, &mut block);
            out.extend_from_slice(&block.l);
        }
        assert!(rms(&out[at(2.5)..at(2.6)]) > 0.3, "it was repeating");
        assert!(roughest(&out) < 0.012, "{}", roughest(&out));
        assert!((64_000 + 240..out.len()).all(|n| out[n] == input(n - LATENCY)));
    }

    #[test]
    fn each_repeat_is_lower_and_quieter_than_the_one_before() {
        let out = run(&[(b::OFFSET, 0.0), (b::LENGTH, 16.0), (b::GRID, 2.0), (b::PITCH, -5.0), (b::DECAY, 3.0)], 4.0, tone(1000.0, RATE));
        for k in 0..4 {
            let part = &out[at(k as f64) + 2000..at(k as f64) + 2000 + 16384];
            let hz = 1000.0 * (-5.0 * k as f64 / 12.0).exp2();
            let other = measure::db(measure::folded(part, hz as f32, RATE as f32));
            assert!(other < -80.0, "piece {k}: {other:.1} dB of it isn't at {hz:.1} Hz");
            let level = 20.0 * (rms(part) / 0.5 * std::f64::consts::SQRT_2).log10();
            assert!((level + 3.0 * k as f64).abs() < 0.1, "piece {k} is at {level:.2} dB");
        }
    }

    #[test]
    fn backwards_a_piece_ends_with_what_it_began_with() {
        let out = run(&[(b::REVERSE, 100.0)], 4.0, ramp);
        for k in 1..4 {
            let line = at(3.0) + k * BEAT / 4;
            let n = line + 1000;
            assert!((out[n] as f64 - (at(3.25) - 1000) as f64).abs() <= 1.0, "piece {k}: {}", out[n]);
        }
        // The last sample before the next is the first that was caught.
        let out = run(&[(b::REVERSE, 100.0), (b::LENGTH, 8.0), (b::OFFSET, 8.0)], 4.0, clicks);
        let line = at(2.25);
        let loudest = (line..at(2.5)).max_by(|a, b| out[*a].abs().total_cmp(&out[*b].abs())).unwrap();
        assert!(at(2.5) - loudest < 60, "{} before it ends", at(2.5) - loudest);
    }

    #[test]
    fn the_gate_leaves_silence_and_the_modes_say_what_is_beside_the_repeats() {
        let quiet = |out: &[f32], from: f64, to: f64| rms(&out[at(from) + 10..at(to) - 10]) < 1e-6;
        let input = tone(441.0, RATE);
        let insert = run(&[(b::GATE, 50.0)], 4.2, &input);
        assert!(quiet(&insert, 3.375, 3.4) && !quiet(&insert, 3.3, 3.37), "half of each piece");
        let only = run(&[(b::MODE, 2.0)], 4.2, &input);
        assert!(quiet(&only, 0.0, 3.23) && quiet(&only, 4.0, 4.2) && !quiet(&only, 3.3, 3.9), "nothing but repeats, not what is caught either");
        let mix = run(&[(b::MODE, 0.0)], 4.2, ramp);
        let n = at(3.5) + 1000;
        assert_eq!(mix[n] as usize, n + n - BEAT / 2, "the repeat over the sound");
        assert_eq!(mix[at(3.1)] as usize, at(3.1), "caught, it isn't there twice");
    }

    #[test]
    fn the_filter_goes_over_the_repeats_alone_and_steps_with_them() {
        let noise = |n: usize| {
            let mut seed = scrambled(n as u64);
            (super::super::dsp::white(&mut seed) * 0.3) as f32
        };
        use super::super::dsp::scrambled;
        let out = run(&[(b::OFFSET, 0.0), (b::LENGTH, 16.0), (b::GRID, 2.0), (b::FILTER, 4.0), (b::CUTOFF, 8000.0), (b::RESONANCE, 0.0), (b::CUTOFF_STEP, -12.0)], 5.0, noise);
        assert!((0..at(1.0) - 240).chain(at(4.0)..at(5.0) - 240).all(|n| out[n] == noise(n)), "the sound itself isn't filtered");
        let levels: Vec<f64> = (0..4).map(|k| 20.0 * rms(&out[at(k as f64) + 3000..at(k as f64 + 1.0) - 300]).log10()).collect();
        // Each octave down takes half of a white noise.
        for k in 1..3 {
            assert!((levels[k] - levels[k + 1] - 3.0).abs() < 1.0, "{levels:?}");
        }
        assert!(levels[0] - levels[1] > 5.0, "{levels:?}");
    }

    #[test]
    fn a_hold_catches_from_the_grid_and_lets_go_at_once() {
        let edits = [(b::CHANCE, 0.0), (b::GRID, 3.0)];
        let (off, on) = (values(&edits), values(&[edits[0], edits[1], (b::HOLD, 1.0)]));
        // Pressed a little late, and a little early, for the beat: from the beat on.
        for pressed in [2.0, 2.08, 1.96] {
            let out = Play::default().from(0.0, 4.0, |beat| if beat > pressed && beat < 5.2 { on.clone() } else { off.clone() }, ramp);
            assert!((0..at(2.5) - 240).all(|n| out[n] as usize == n), "{pressed}: until it repeats");
            for k in 1..6 {
                let n = at(2.0 + k as f64 * 0.5) + 700;
                assert_eq!(out[n] as usize, at(2.0) + 700, "{pressed}, piece {k}");
            }
            assert_eq!(out[at(5.2)] as usize, at(5.2), "{pressed}: and back");
        }
        // Over a scheduled one it catches anew, and none is caught while it holds.
        let busy = [(b::OFFSET, 0.0), (b::LENGTH, 16.0), (b::GRID, 3.0)];
        let (off, on) = (values(&busy), values(&[busy[0], busy[1], busy[2], (b::HOLD, 1.0)]));
        let out = Play::default().from(0.0, 6.0, |beat| if beat > 2.0 && beat < 6.0 { on.clone() } else { off.clone() }, ramp);
        assert_eq!(out[at(1.6)] as usize, at(0.1));
        assert_eq!(out[at(2.1)] as usize, at(2.1), "what comes in, not what it repeated");
        assert_eq!(out[at(5.1)] as usize, at(2.1), "past the next bar");
        assert_eq!(out[at(6.1)] as usize, at(6.1));
        assert_eq!(out[at(8.6)] as usize, at(8.1), "and on with the song's own");
    }

    #[test]
    fn a_hold_goes_on_around_a_loop_and_for_as_long_as_it_is_on() {
        let on = values(&[(b::CHANCE, 0.0), (b::HOLD, 1.0), (b::GRID, 3.0)]);
        // On from the start, in a loop of a beat and a half, longer than the tape is.
        let play = Play { looping: Some((0.0, 1.5)), rate: 8000.0, ..Default::default() };
        let out = play.from(0.0, 80.0, |_| on.clone(), |n| (n % 4096) as f32);
        for beat in [1.0, 1.5, 2.0, 3.0, 50.5, 90.0, 159.0] {
            let n = (beat * 4000.0) as usize + 300;
            assert_eq!(out[n], 300.0, "beat {beat}");
        }
        let play = Play { looping: Some((0.3, 1.75)), ..Default::default() };
        assert!(roughest(&play.from(0.0, 8.0, |_| on.clone(), tone(90.0, RATE))) < 0.03);
    }

    #[test]
    fn turning_the_grid_while_it_holds_takes_over_at_its_next_line() {
        let grid = |g: f32| values(&[(b::CHANCE, 0.0), (b::HOLD, 1.0), (b::GRID, g)]);
        let out = Play::default().from(0.0, 4.0, |beat| if beat < 3.1 { grid(2.0) } else { grid(4.0) }, ramp);
        assert_eq!(out[at(3.05)] as usize, at(0.05));
        for k in 0..6 {
            assert_eq!(out[at(3.25 + k as f64 * 0.25) + 500] as usize, 500, "sixteenth {k}");
        }
        for settings in [[2.0, 5.0], [6.0, 1.0]] {
            let wobble = |beat: f64| grid(settings[(beat * 1.7) as usize % 2]);
            assert!(roughest(&Play::default().from(0.0, 8.0, wobble, tone(90.0, RATE))) < 0.03);
        }
    }

    /// A lane stepping `param` to each of `steps`' values at its beat.
    fn stepped(device: &Device, param: usize, steps: &[(f64, f32)]) -> AutomationLane {
        let mut lane = AutomationLane::new(ParamTarget::Device { device: device.id, param });
        for (beat, v) in steps {
            lane.points.push(AutomationPoint { shape: AutomationShape::Hold, ..AutomationPoint::new(*beat, device.params[param].normalize(*v)) });
        }
        lane
    }

    #[test]
    fn a_hold_drawn_on_the_beat_gives_the_beat_back_whole() {
        // The bar's last kick rolled by automation, in the whole song's rendering.
        let beats = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0];
        let song = |devices: Vec<Device>, lane: Option<AutomationLane>| measure::song(&beats, devices, None, 4.0, |p, track| p.track_mut(track).unwrap().automation.extend(lane));
        let fx = device(&[(b::CHANCE, 0.0), (b::GRID, 4.0)]);
        let lane = stepped(&fx, b::HOLD, &[(0.0, 0.0), (3.0, 1.0), (4.0, 0.0)]);
        for late in [false, true] {
            let mut devices: Vec<Device> = if late { vec![Device::create("Transient Shaper", Uid(901)).unwrap()] } else { Vec::new() };
            let dry = song(devices.clone(), None);
            devices.push(fx.clone());
            let out = song(devices, Some(lane.clone()));
            for k in 1..4 {
                let (is, was) = (&out[at(3.0) + k * BEAT / 4..][..2000], &dry[at(3.0)..][..2000]);
                let off = is.iter().zip(was).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
                assert!(off < 2e-3, "late {late}, repeat {k}: {off} off the kick");
            }
            let off = out[at(4.0)..].iter().zip(&dry[at(4.0)..]).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
            assert!(off < 1e-3, "late {late}: {off} off it from the bar on");
        }
    }

    #[test]
    fn a_key_pressed_harder_holds() {
        // The beat's own key, pressed from its start and let off by the next, on a track of its notes.
        let beats = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0];
        let mut fx = device(&[(b::CHANCE, 0.0), (b::GRID, 4.0)]);
        let dry = measure::song(&beats, vec![fx.clone()], None, 4.0, |_, _| {});
        let hold = Modulation { target: ParamTarget::Device { device: fx.id, param: b::HOLD }, amount: 1.0 };
        fx.modulators.push(Modulator::expression(ModSource::Pressure, vec![hold]));
        let out = measure::song(&beats, vec![fx], None, 4.0, |p, track| {
            let ClipContent::Midi(m) = &mut p.track_mut(track).unwrap().clips[0].content else { panic!() };
            for (k, n) in m.notes.iter_mut().enumerate() {
                (n.length, n.pressure) = (1.0, ExpressionKind::Pressure.curve(if k == 3 { &[(0.0, 1.0), (1.0, 1.0)] } else { &[(0.0, 0.0), (1.0, 0.0)] }));
            }
        });
        let same = |a: usize, b: usize| (0..2000).map(|i| (out[a + i] - dry[b + i]).abs()).fold(0f32, f32::max);
        for k in 1..4 {
            let off = same(at(3.0) + k * BEAT / 4, at(3.0));
            assert!(off < 2e-3, "repeat {k}: {off} off the kick");
        }
        assert!(same(at(2.25), at(2.25)) < 1e-3 && same(at(5.0), at(5.0)) < 1e-3, "not before or after");
    }

    #[test]
    fn chance_turned_up_on_the_line_catches_there() {
        let beats = [0.0, 1.0, 2.0, 3.0, 3.5, 4.0, 5.0, 6.0, 7.0, 7.5];
        let fx = device(&[(b::CHANCE, 0.0)]);
        let lane = stepped(&fx, b::CHANCE, &[(0.0, 0.0), (3.0, 100.0), (4.0, 0.0)]);
        let out = measure::song(&beats, vec![fx], None, 4.0, |p, track| p.track_mut(track).unwrap().automation.push(lane));
        let same = |a: f64, b: f64| out[at(a)..][..2000].iter().zip(&out[at(b)..][..2000]).all(|(x, y)| (x - y).abs() < 2e-3);
        assert!(same(3.25, 3.0) && same(3.75, 3.0), "caught on the beat it was turned up on");
        assert!(!same(7.25, 7.0), "and not once it was down again");
    }

    #[test]
    fn a_song_sounds_the_same_twice_and_other_seeds_fall_otherwise() {
        let beats: Vec<f64> = (0..32).map(|k| k as f64 * 0.5).collect();
        let song = |seed: f32| measure::song(&beats, vec![device(&[(b::CHANCE, 50.0), (b::INTERVAL, 1.0), (b::OFFSET, 0.0), (b::GRID, 5.0), (b::VARIATION, 50.0), (b::REVERSE, 50.0), (b::SEED, seed)])], None, 8.0, |p, _| p.swing = 0.6);
        let first = song(0.0);
        assert_eq!(first, song(0.0));
        assert_ne!(first, song(1.0));
    }

    /// With nothing coming in it rests while the song plays, and what comes in after it does so as if it
    /// never had: in the middle of what it repeats, on a line, round a loop with a catch there still has
    /// the sound of, and with another there made of silence since.
    #[test]
    fn it_rests_while_the_song_plays_and_goes_on_as_if_it_had_not() {
        use super::super::rest::{Rest, SILENT};
        let settings: [&[(usize, f32)]; 5] = [
            &[(b::INTERVAL, 3.0), (b::OFFSET, 4.0), (b::LENGTH, 8.0), (b::GRID, 3.0)],
            &[(b::INTERVAL, 4.0), (b::OFFSET, 20.0), (b::LENGTH, 8.0), (b::GRID, 2.0), (b::REVERSE, 100.0)],
            &[(b::INTERVAL, 1.0), (b::OFFSET, 0.0), (b::LENGTH, 3.0), (b::GRID, 4.0), (b::CHANCE, 60.0)],
            &[(b::INTERVAL, 3.0), (b::OFFSET, 0.0), (b::LENGTH, 16.0), (b::GRID, 2.0), (b::MODE, 0.0), (b::PITCH, 3.0), (b::VARIATION, 50.0)],
            &[(b::INTERVAL, 3.0), (b::OFFSET, 8.0), (b::LENGTH, 6.0), (b::GRID, 3.0), (b::MODE, 2.0), (b::FILTER, 1.0)],
        ];
        // Sounds from a second on, for so long.
        let heard = [(0.3, 1.5), (7.13, 0.4), (12.5, 0.9), (55.6, 1.2), (60.01, 0.2), (75.0, 2.0)];
        let sound = |n: usize| {
            let t = n as f64 / RATE;
            heard.iter().find(|(from, long)| (*from..from + long).contains(&t)).map_or(0.0, |_| (0.4 * (TAU * 330.0 * t).sin()) as f32)
        };
        let play = |params: &[f32], swing: Groove, looping: Option<(f64, f64)>, rests: bool| {
            let mut fx = BeatRepeat::new(RATE);
            let bars = Bars::new(&[]);
            let (mut rest, mut out, mut ran, mut beat, mut jumped) = (Rest::default(), Vec::new(), 0, 0.0, 0);
            let slices = (80.0 * RATE) as usize / SLICE;
            for k in 0..slices {
                let n = k * SLICE;
                let mut block = Block::default();
                (0..SLICE).for_each(|i| (block.l[i], block.r[i]) = (sound(n + i), sound(n + i)));
                let pace = 2.0 / RATE;
                let ctx = Context { sample_rate: RATE as f32, beat, position: beat, beats_per_sample: pace, len: SLICE, tempo: 120.0, playing: true, frame: n as u64, scale: 0, swing, oversample: 1, behind: 0.0 };
                if rests && rest.rests(peak(&block, SLICE) > SILENT, fx.rests(&ctx, params, &[]), &ctx) {
                    block.clear();
                } else {
                    let slept = rest.wakes();
                    if slept > 0 {
                        fx.rested(slept);
                    }
                    ran += 1;
                    fx.follow_bars(&bars);
                    fx.process(&ctx, params, &mut block);
                    rest.ran(peak(&block, SLICE), SLICE);
                }
                // For 10 ms after a jump it may still be fading from one silent piece to the next, which what is
                // jumped to waits for: that isn't compared.
                let compared = n - jumped >= 480 || jumped == 0;
                out.extend_from_slice(&if compared { block.l } else { [0.0; SLICE] });
                beat += SLICE as f64 * pace;
                if let Some((from, to)) = looping
                    && beat >= to - 1e-9
                {
                    (beat, jumped) = (from, n + SLICE);
                }
            }
            (out, ran as f64 / slices as f64)
        };
        for edits in settings {
            let params = values(edits);
            for (swing, looping) in [(Groove::default(), None), (Groove { amount: 0.3, ..Default::default() }, None), (Groove::default(), Some((0.0, 32.0))), (Groove::default(), Some((2.0, 18.0)))] {
                let ((always, _), (resting, ran)) = (play(&params, swing, looping, false), play(&params, swing, looping, true));
                assert!(rms(&always) > 0.01, "something is heard");
                let apart = always.iter().zip(&resting).enumerate().fold((0, 0f32), |most, (n, (a, b))| if (a - b).abs() > most.1 { (n, (a - b).abs()) } else { most });
                assert!(apart.1 < 1e-3, "{edits:?}, loop {looping:?}: {} apart at {:.4} s", apart.1, apart.0 as f64 / RATE);
                assert!(ran < 0.7, "{edits:?}, loop {looping:?}: it ran {ran:.2} of the time");
            }
        }
    }
}
