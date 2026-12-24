//! The built-in note effects: what turns the notes on a track into others before its instrument.

use std::collections::VecDeque;

use super::dsp::{Context, NoteBuffer, NoteEffect, NoteOn, Score, param};

/// Beats closer than this are the same moment.
pub const SAME: f64 = 1e-9;

/// What the renderer tells of a note effect whose editor is open.
#[derive(Clone, Copy, Debug)]
pub enum Seen {
    In(NoteOn),
    Out(NoteOn),
    /// The song went round its loop, from its end to its start.
    Round(f64, f64),
    /// Where the clock its notes are on has got to, and what its arpeggio is doing if it plays one.
    Now(f64, Option<super::arp::View>),
}

/// The notes that lately went into a note effect and came out of it, for its picture.
pub struct Flow {
    /// In the order they came: whether each came out of it, and the note.
    pub notes: VecDeque<(bool, NoteOn)>,
    /// Not a number before it is known.
    pub now: f64,
    pub arpeggio: Option<super::arp::View>,
    heard: std::time::Instant,
}

impl Default for Flow {
    fn default() -> Self {
        Self { notes: VecDeque::new(), now: f64::NAN, arpeggio: None, heard: std::time::Instant::now() }
    }
}

impl Flow {
    /// How many beats of them are kept.
    pub const BEATS: f64 = 8.0;

    /// Whether anything still comes from it: not once it is switched off, or the sound is.
    pub fn live(&self) -> bool {
        self.heard.elapsed().as_secs_f32() < 0.3
    }

    /// The pitches that went in and are held now, and those sounding that came out, a bit for each.
    pub fn sounding(&self) -> [u128; 2] {
        let mut sounding = [0; 2];
        for (out, n) in self.notes.iter().filter(|(_, n)| self.live() && n.beat <= self.now && n.end > self.now) {
            sounding[*out as usize] |= 1 << (n.pitch & 127);
        }
        sounding
    }

    pub fn take(&mut self, seen: Seen) {
        self.heard = std::time::Instant::now();
        match seen {
            Seen::In(note) => self.note(false, note),
            Seen::Out(note) => self.note(true, note),
            Seen::Round(end, start) => {
                // What was heard goes on into what is, and a clip's notes end there.
                let by = start - end;
                for (_, n) in &mut self.notes {
                    if n.end.is_finite() && n.beat < end - 1e-9 {
                        n.end = n.end.min(end);
                    }
                    (n.beat, n.end) = (n.beat + by, n.end + by);
                }
                self.now += by;
            }
            Seen::Now(now, arpeggio) => {
                // The song jumped, or stopped and went on to the clock it has then.
                if now < self.now || now > self.now + 1.0 {
                    self.notes.retain(|(_, n)| (n.beat - now).abs() < 0.5);
                }
                (self.now, self.arpeggio) = (now, arpeggio);
                self.notes.retain(|(_, n)| n.end > now - Self::BEATS);
            }
        }
    }

    fn note(&mut self, out: bool, note: NoteOn) {
        if !note.is_off() {
            self.notes.push_back((out, NoteOn { beat: if note.beat.is_finite() { note.beat } else { self.now }, ..note }));
            return;
        }
        let at = if note.beat.is_finite() { note.beat } else { self.now };
        let ends = |end: f64| note.ends(end) && end > at;
        for (_, n) in self.notes.iter_mut().filter(|(o, n)| *o == out && n.pitch == note.pitch && ends(n.end)) {
            n.end = at.max(n.beat);
        }
    }
}

/// The most notes a note effect keeps at once: those of the keys held and those still to come out.
const ROOM: usize = 1024;

/// The notes a note effect plays for those it is given. Which came out of which key, so that a key
/// let go ends just those, wherever the parameters have moved since; and those that come out later,
/// each at its beat. A device has it as its `played` (see `NoteEffect`) and goes through its input in
/// three calls:
///
/// ```ignore
/// for n in input.as_slice() {
///     if self.played.ends(ctx, n) {
///         continue;
///     }
///     self.played.play(ctx, n, NoteOn { pitch: n.pitch + 12, beat: n.beat + 0.5, end: n.end + 0.5, ..*n });
/// }
/// self.played.run(ctx, output);
/// ```
///
/// A pitch sounds once, as a key of a piano does, however many keys play it: struck again it starts
/// again, and it ends with the last key that has it. Two struck at one moment are one, as loud as
/// the louder and as long as the longer. A clip's notes know their end, and need nothing to end them
/// unless they are cut short (an end that says when, see `NoteOn::end`).
pub struct Played {
    /// The keys held, a bit for each, also those that made nothing.
    keys: u128,
    /// What they and a clip's notes made that hasn't ended.
    made: Vec<Made>,
    /// What is still to come out, the next last.
    waiting: Vec<NoteOn>,
    /// How many keys each pitch sounds for, a clip's notes not among them.
    sounding: [u16; 128],
    /// The beat the last block ended at: where the clock is somewhere else, it has jumped.
    next: f64,
    /// How much sooner than they fall notes come out, in beats: a note effect after this one wants
    /// to know them (see `NoteEffect::lookahead`).
    pub early: f64,
    /// The loop the song goes round.
    round: Option<(f64, f64)>,
}

/// A note made for a key or a clip's note.
#[derive(Clone, Copy, Debug)]
pub struct Made {
    pub key: u8,
    pitch: u8,
    channel: u8,
    /// When its key was struck.
    pub struck: f64,
    /// When it ends, for a clip's note; a key's is infinite.
    end: f64,
    /// How long after its key it comes out, in beats.
    pub wait: f64,
    /// How long its key has been held, in beats, as it is let go.
    pub held: f64,
    /// Which of its key's notes it is, as its device counts them (see `play_nth`).
    pub nth: usize,
}

impl Default for Played {
    fn default() -> Self {
        Self { keys: 0, made: Vec::with_capacity(ROOM), waiting: Vec::with_capacity(ROOM), sounding: [0; 128], next: 0.0, early: 0.0, round: None }
    }
}

impl Played {
    /// Takes from `score` what it goes by, before each block.
    pub fn heed(&mut self, score: &Score) {
        (self.early, self.round) = (score.wanted, score.round);
    }

    /// Takes `n` if it is a key let go: every note it made ends, each as much later as it came.
    /// False for a note that starts.
    pub fn ends(&mut self, ctx: &Context, n: &NoteOn) -> bool {
        self.ends_after(ctx, n, |made| made.wait)
    }

    /// As `ends`, each note ending as many beats later as `after` says, though never before it has
    /// come out.
    pub fn ends_after(&mut self, ctx: &Context, n: &NoteOn, after: impl Fn(&Made) -> f64) -> bool {
        self.follow(ctx);
        // A key struck again without having been let go lets go first.
        if !n.is_off() && n.end != f64::INFINITY {
            return false;
        }
        let now = when(ctx, n);
        let (mut i, mut found) = (0, false);
        while i < self.made.len() {
            if self.made[i].key != n.pitch || !n.ends(self.made[i].end) {
                i += 1;
                continue;
            }
            let mut made = self.made.remove(i);
            made.held = now - made.struck;
            let beat = now + after(&made).max(made.wait - made.held).max(0.0);
            let off = if made.end < f64::INFINITY { NoteOn::cut(made.pitch, beat) } else { NoteOn { beat, ..NoteOn::off(made.pitch) } };
            self.wait(off.on_channel(made.channel));
            found = true;
        }
        let key = 1 << (n.pitch & 127);
        // One it never saw struck (it was switched on since) goes on to what may still sound it.
        if n.is_off() && !found && self.keys & key == 0 && self.room(1) && !self.made.iter().any(|m| m.pitch == n.pitch) {
            self.wait(NoteOn { beat: now, ..*n });
        }
        self.keys = if n.is_off() { self.keys & !key } else { self.keys | key };
        n.is_off()
    }

    /// Plays `note`, made of `from`, at its beat: this block or one to come.
    pub fn play(&mut self, ctx: &Context, from: &NoteOn, note: NoteOn) {
        self.play_nth(ctx, from, note, 0);
    }

    /// The same, `nth` of what `from` makes, for a device that ends or gives up each its own way.
    pub fn play_nth(&mut self, ctx: &Context, from: &NoteOn, note: NoteOn, nth: usize) {
        self.follow(ctx);
        // Never so soft that it would be the end of one.
        let mut note = NoteOn { pitch: note.pitch.min(127), velocity: note.velocity.clamp(1.0 / 127.0, 1.0), ..note };
        let struck = when(ctx, from);
        if note.end == f64::INFINITY {
            // Not before its key, unless that was known beforehand (what a Quantize holds back).
            let known = struck >= ctx.beat + ctx.len as f64 * ctx.beats_per_sample;
            note.beat = note.beat.max(if known { ctx.beat } else { struck });
        }
        if self.room(2) {
            self.made.push(Made { key: from.pitch, pitch: note.pitch, channel: note.channel, struck, end: note.end, wait: note.beat - struck, held: 0.0, nth });
            self.wait(note);
        }
    }

    /// Whether `echo`, the `nth` (from 1: a note's own, 0, are left alone) of a note, may start with no
    /// more than `most` sounding: where they all do, the one gone furthest from its note, the oldest
    /// of those, ends there for one nearer to its own.
    pub fn make_room(&mut self, echo: &NoteOn, most: usize, nth: usize) -> bool {
        let from = |m: &Made| m.struck + m.wait;
        let bit = |pitch: u8| 1u128 << (pitch & 127);
        loop {
            // The pitches held, which sound once for all of their keys (and for this one, if it is), and
            // those that sound more than once.
            let mut held = if echo.end == f64::INFINITY { bit(echo.pitch) } else { 0 };
            let (mut once, mut again, mut count) = (0, 0, 0);
            for m in self.made.iter().filter(|m| from(m) <= echo.beat + SAME && m.end > echo.beat + SAME) {
                if m.end < f64::INFINITY {
                    count += (m.nth > 0) as usize;
                } else if m.nth > 0 {
                    count += (held & bit(m.pitch) == 0) as usize;
                    held |= bit(m.pitch);
                }
                again |= once & bit(m.pitch);
                once |= bit(m.pitch);
            }
            if count < most.max(1) {
                return true;
            }
            // Not one struck at this same moment, nor one whose pitch would sound on without it.
            let gives_way = |m: &Made| m.nth >= nth.max(1) && from(m) < echo.beat - SAME && m.end > echo.beat + SAME && again & bit(m.pitch) == 0;
            let furthest = (0..self.made.len()).filter(|i| gives_way(&self.made[*i])).max_by(|a, b| {
                let (a, b) = (&self.made[*a], &self.made[*b]);
                a.nth.cmp(&b.nth).then(from(b).total_cmp(&from(a)))
            });
            let Some(i) = furthest else { return false };
            let made = self.made.remove(i);
            let off = if made.end < f64::INFINITY { NoteOn::cut(made.pitch, echo.beat) } else { NoteOn { beat: echo.beat, ..NoteOn::off(made.pitch) } };
            self.wait(off.on_channel(made.channel));
        }
    }

    /// What falls in this block (and as far past it as is wanted, `early`) comes out, in the order it
    /// falls.
    pub fn run(&mut self, ctx: &Context, output: &mut NoteBuffer) {
        self.follow(ctx);
        self.next = ctx.beat + ctx.len as f64 * ctx.beats_per_sample;
        // A loop's last block may end a little past it: what starts the next pass waits for that, or
        // it would end with this one.
        let until = if self.early > 0.0 { self.next + self.early } else { self.next.min(self.pass_end()) };
        // Two that begin as playback does are struck at one moment, though one is from before that. To a
        // note effect after this one, which draws from where each was struck, they are still two.
        let begins = if self.early > 0.0 { f64::NEG_INFINITY } else { ctx.beat };
        // With no room left for a note struck again (its end and its start), the rest come next block.
        while output.room() >= 2
            && let Some(note) = self.waiting.pop_if(|n| n.beat < until || n.beat <= ctx.beat)
        {
            // One struck at this same moment but after it doesn't sound yet.
            let still_waits = || self.waiting.iter().rev().take_while(|w| w.beat <= note.beat).any(|w| w.pitch == note.pitch && !w.is_off());
            let before = |from: f64| from < note.beat - SAME || from < note.beat + SAME && !still_waits();
            let keys = &mut self.sounding[note.pitch as usize & 127];
            if note.is_off() && note.end.is_finite() {
                let sounds = |m: &Made| m.pitch == note.pitch && m.end < f64::INFINITY && before(m.struck + m.wait) && m.end > note.beat;
                if *keys == 0 && !self.made.iter().any(sounds) {
                    output.push(note);
                }
                continue;
            }
            if note.is_off() {
                *keys = keys.saturating_sub(1);
                if *keys == 0 {
                    output.push(note);
                }
                continue;
            }
            let again = *keys > 0;
            let held = note.end == f64::INFINITY;
            *keys += held as u16;
            let last = output.as_mut_slice().iter_mut().rev().find(|o| o.pitch == note.pitch);
            // One struck again over a clip's note still ends first.
            let one = |o: &&mut NoteOn| !o.is_off() && (o.beat.max(begins) - note.beat.max(begins)).abs() < 1e-6 && !(held && again && o.end < f64::INFINITY);
            if let Some(same) = last.filter(one) {
                same.velocity = same.velocity.max(note.velocity);
                same.end = same.end.max(note.end);
                continue;
            }
            if held && again {
                output.push(NoteOn { beat: note.beat, ..NoteOn::off(note.pitch).on_channel(note.channel) });
            }
            output.push(note);
        }
        self.made.retain(|m| m.end >= self.next);
    }

    /// The song goes round its loop, where a clip's notes end; those still to come out do then.
    pub fn release_timed(&mut self) {
        let end = self.passed();
        self.made.retain(|m| m.end == f64::INFINITY || m.struck + m.wait >= end);
    }

    /// The beat all that belongs to this pass of the song's loop has been played up to.
    pub fn passed(&self) -> f64 {
        self.next.min(self.pass_end())
    }

    /// Where what belongs to this pass of the song's loop ends.
    fn pass_end(&self) -> f64 {
        self.round.map_or(f64::INFINITY, |(_, end)| end - 1e-9)
    }

    /// Ends what its keys sound and forgets what was to come: the device is switched off, and what
    /// they made is no longer theirs to end.
    pub fn let_go(&mut self, output: &mut NoteBuffer) {
        for (pitch, _) in self.sounding.iter().enumerate().filter(|(_, keys)| **keys > 0) {
            output.push(NoteOn::off(pitch as u8));
        }
        self.clear();
    }

    pub fn clear(&mut self) {
        self.keys = 0;
        self.made.clear();
        self.waiting.clear();
        self.sounding = [0; 128];
    }

    /// Whether `count` more fit, with room left for the end of every note a key holds: a note may be
    /// left out, never its end.
    fn room(&self, count: usize) -> bool {
        self.made.len() + self.waiting.len() + count <= ROOM
    }

    /// Among what waits, after what falls with it.
    fn wait(&mut self, note: NoteOn) {
        let at = self.waiting.partition_point(|w| w.beat > note.beat);
        self.waiting.insert(at, note);
    }

    /// Where the clock jumped (a loop went round), what is to come goes with it: by as much as this
    /// gives, for what a device keeps besides.
    pub fn follow(&mut self, ctx: &Context) -> f64 {
        let jump = ctx.beat - self.next;
        self.next = ctx.beat;
        if jump.abs() <= 1e-6 {
            return 0.0;
        }
        for n in &mut self.waiting {
            (n.beat, n.end) = (n.beat + jump, n.end + jump);
        }
        for made in &mut self.made {
            (made.struck, made.end) = (made.struck + jump, made.end + jump);
        }
        jump
    }
}

/// When `n` is: at its beat, which may be ahead of the block or, for one a device kept, before it;
/// one without a beat is now.
fn when(ctx: &Context, n: &NoteOn) -> f64 {
    if n.beat.is_finite() { n.beat } else { ctx.beat }
}

#[derive(Default)]
pub struct Transpose {
    played: Played,
}

fn transposed(params: &[f32], n: &NoteOn) -> NoteOn {
    let shift = param(params, 0, 0.0).round() as i32;
    NoteOn { pitch: (n.pitch as i32 + shift).clamp(0, 127) as u8, ..*n }
}

impl NoteEffect for Transpose {
    fn process(&mut self, ctx: &Context, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        for n in input.as_slice() {
            if !self.played.ends(ctx, n) {
                self.played.play(ctx, n, transposed(params, n));
            }
        }
        self.played.run(ctx, output);
    }

    fn recall(&mut self, _ctx: &Context, _score: &Score, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        input.as_slice().iter().for_each(|n| output.push(transposed(params, n)));
    }

    fn played(&mut self) -> Option<&mut Played> {
        Some(&mut self.played)
    }
}

#[derive(Default)]
pub struct Quantize {
    played: Played,
}

/// `length` of the grid on from the step heard at `t`, heard as `groove` swings it: where a step's
/// gate closes, or the step after it.
pub fn steps_on(t: f64, length: f64, groove: &crate::model::Groove) -> f64 {
    groove.heard(groove.written(t) + length)
}

/// The grid line (in written time, where the grid is straight) a note played live at `t` was
/// meant for: the one before it when it came no more than `forgiveness` of the grid after it, only
/// late, else the one after, which it waits for. At half the grid it is the nearest.
pub fn live_line(t: f64, grid: f64, forgiveness: f64) -> f64 {
    let steps = t / grid;
    let line = if steps - steps.floor() <= forgiveness { steps.floor() } else { steps.ceil() };
    line * grid
}

pub fn snap_length(length: f64, grid: f64, amount: f64) -> f64 {
    let snapped = (length / grid).round().max(1.0) * grid;
    length + (snapped - length) * amount
}

/// Its parameters as it plays by them: the grid in beats, the rest shares.
struct Grid {
    grid: f64,
    amount: f64,
    length: f64,
    forgiveness: f64,
}

impl Grid {
    fn read(params: &[f32]) -> Self {
        Self {
            grid: crate::model::note_value(param(params, 0, 4.0) as f32, param(params, 3, 0.0) as f32),
            amount: (param(params, 1, 100.0) / 100.0).clamp(0.0, 1.0),
            length: (param(params, 2, 0.0) / 100.0).clamp(0.0, 1.0),
            forgiveness: (param(params, 4, 10.0) / 100.0).clamp(0.0, 0.5),
        }
    }

    /// Where `n` goes, which may be before now.
    fn moved(&self, ctx: &Context, n: &NoteOn) -> NoteOn {
        let (at, swing) = (when(ctx, n), ctx.swing);
        let beat = if n.end.is_infinite() {
            // Played live, to what was heard: the line it was meant for is judged there, and one
            // already gone by (a late note's, or an early one's the output's delay has passed)
            // is as near as it gets now.
            let heard = at.max(ctx.beat) - ctx.behind;
            heard + (swing.heard(live_line(swing.written(heard), self.grid, self.forgiveness)) - heard) * self.amount
        } else {
            at + (swing.snap(at, self.grid) - at) * self.amount
        };
        let mut len = n.end - at;
        if len.is_finite() && self.length > 0.0 {
            len = snap_length(len, self.grid, self.length);
        }
        NoteOn { beat, end: beat + len.max(1e-3), ..*n }
    }
}

impl NoteEffect for Quantize {
    fn process(&mut self, ctx: &Context, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        let s = Grid::read(params);
        let (grid, length) = (s.grid, s.length);
        for n in input.as_slice() {
            let ended = self.played.ends_after(ctx, n, |made| {
                // Let go while it still waits it plays as long as its key was held, sounding it ends
                // now; or as long as that comes to on the grid.
                let waits = made.wait > made.held;
                let sounds = if waits { made.held } else { made.held - made.wait };
                let more = if length > 0.0 { snap_length(sounds, grid, length) - sounds } else { 0.0 };
                if waits { made.wait + more } else { more }
            });
            if ended {
                continue;
            }
            let note = s.moved(ctx, n);
            // One from before playback started may be over where it goes.
            if note.end > ctx.beat {
                self.played.play(ctx, n, NoteOn { beat: note.beat.max(ctx.beat), ..note });
            }
        }
        self.played.run(ctx, output);
    }

    fn recall(&mut self, ctx: &Context, _score: &Score, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        let s = Grid::read(params);
        input.as_slice().iter().for_each(|n| output.push(s.moved(ctx, n)));
    }

    fn played(&mut self) -> Option<&mut Played> {
        Some(&mut self.played)
    }

    fn lookahead(&self, params: &[f32], _tempo: f64) -> f64 {
        if param(params, 1, 100.0) > 0.0 { crate::model::note_value(param(params, 0, 4.0) as f32, param(params, 3, 0.0) as f32) } else { 0.0 }
    }
}

pub fn snap_to_scale(pitch: u8, mask: u16, mode: usize) -> Option<u8> {
    let inside = |p: i32| (0..=127).contains(&p) && mask & 1 << (p % 12) != 0;
    let p = pitch as i32;
    if mask == 0 || inside(p) {
        return Some(pitch);
    }
    let up = (1..12).map(|d| p + d).find(|q| inside(*q));
    let down = (1..12).map(|d| p - d).find(|q| inside(*q));
    let chosen = match mode {
        0 => match (up, down) {
            (Some(u), Some(d)) => Some(if u - p < p - d { u } else { d }),
            (u, d) => u.or(d),
        },
        1 => up.or(down),
        2 => down.or(up),
        _ => None,
    };
    chosen.map(|q| q as u8)
}

/// The next note over `pitch` (or under it) in the scale `mask`, of all twelve where the song has
/// none; None past the end of the keyboard.
pub fn scale_step(pitch: u8, mask: u16, up: bool) -> Option<u8> {
    u8::try_from(crate::model::scale::stepped(pitch as i32, if up { 1 } else { -1 }, mask)).ok().filter(|p| *p < 128)
}

/// The pitch a note plays at after Key Filters in `modes`, one after the other, with the scale
/// `mask`: None where one of them drops it.
pub fn key_filtered(pitch: u8, mask: u16, modes: &[usize]) -> Option<u8> {
    modes.iter().try_fold(pitch, |p, mode| snap_to_scale(p, mask, *mode))
}

#[derive(Default)]
pub struct KeyFilter {
    played: Played,
}

fn filtered(scale: u16, params: &[f32], n: &NoteOn) -> Option<NoteOn> {
    let mode = param(params, 0, 0.0).round().max(0.0) as usize;
    snap_to_scale(n.pitch, scale, mode).map(|pitch| NoteOn { pitch, ..*n })
}

impl NoteEffect for KeyFilter {
    fn process_in(&mut self, ctx: &Context, score: &Score, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        self.played.heed(score);
        for n in input.as_slice() {
            if self.played.ends(ctx, n) {
                continue;
            }
            if let Some(note) = filtered(score.scale(ctx, n), params, n) {
                self.played.play(ctx, n, note);
            }
        }
        self.played.run(ctx, output);
    }

    fn recall(&mut self, ctx: &Context, _score: &Score, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        input.as_slice().iter().filter_map(|n| filtered(ctx.scale, params, n)).for_each(|n| output.push(n));
    }

    fn played(&mut self) -> Option<&mut Played> {
        Some(&mut self.played)
    }
}

/// What the tests of note effects share: one run through blocks as a track runs it, and an
/// instrument that listens for what never ends.
#[cfg(test)]
pub mod rig {
    use super::*;

    pub const RATE: f32 = 48000.0;
    /// Beats a sample at 120 bpm.
    pub const STEP: f64 = 2.0 / RATE as f64;

    /// A clip's note.
    pub fn timed(beat: f64, length: f64, pitch: u8) -> NoteOn {
        NoteOn { pitch, velocity: 0.8, beat, end: beat + length, channel: 0 }
    }

    /// A key struck, and one let go.
    pub fn down(beat: f64, pitch: u8) -> NoteOn {
        NoteOn { beat, ..NoteOn::held(pitch, 0.8) }
    }

    pub fn up(beat: f64, pitch: u8) -> NoteOn {
        NoteOn { beat, ..NoteOn::off(pitch) }
    }

    pub fn context(beat: f64, len: usize, scale: u16) -> Context {
        Context { sample_rate: RATE, beat, position: beat, beats_per_sample: STEP, behind: 0.0, len, tempo: 120.0, playing: true, frame: 0, scale, swing: Default::default(), oversample: 4 }
    }

    /// What `fx` makes of `notes` (in order) over `beats`, in blocks of `len` samples, its parameters
    /// as `params` gives them at each block's beat: every note that comes out, in the order an
    /// instrument gets them.
    pub fn run(fx: &mut dyn NoteEffect, params: impl Fn(f64) -> Vec<f32>, notes: &[NoteOn], scale: u16, beats: f64, len: usize) -> Vec<NoteOn> {
        let mut heard = Vec::new();
        let mut sample = 0;
        while (sample as f64) * STEP < beats {
            let (beat, end) = (sample as f64 * STEP, (sample + len) as f64 * STEP);
            let (mut input, mut output) = (NoteBuffer::default(), NoteBuffer::default());
            for n in notes.iter().filter(|n| (beat..end).contains(&n.beat)) {
                input.push(*n);
            }
            fx.process(&context(beat, len, scale), &params(beat), &input, &mut output);
            let mut block = output.as_slice().to_vec();
            block.sort_by(|a, b| a.beat.total_cmp(&b.beat));
            assert!(block.iter().all(|n| n.beat < end + 1e-9), "nothing comes out ahead of its block");
            heard.extend(block);
            sample += len;
        }
        heard
    }

    /// As `run`, for a clip's notes: given as long before they fall as `fx` wants to know them.
    pub fn run_known(fx: &mut dyn NoteEffect, params: impl Fn(f64) -> Vec<f32>, notes: &[NoteOn], scale: u16, beats: f64, len: usize) -> Vec<NoteOn> {
        let mut heard = Vec::new();
        let (mut sample, mut given) = (0, 0.0);
        while (sample as f64) * STEP < beats {
            let (beat, end) = (sample as f64 * STEP, (sample + len) as f64 * STEP);
            let params = params(beat);
            let to = (end + fx.lookahead(&params, 120.0)).max(given);
            let (mut input, mut output) = (NoteBuffer::default(), NoteBuffer::default());
            notes.iter().filter(|n| (given..to).contains(&n.beat)).for_each(|n| input.push(*n));
            fx.process(&context(beat, len, scale), &params, &input, &mut output);
            heard.extend_from_slice(output.as_slice());
            (sample, given) = (sample + len, to);
        }
        heard
    }

    /// The keys still down after `heard`, as an instrument has them: a start presses one, an end
    /// lifts it. One that ends without having started is an error, as is one started twice; a cut may
    /// be of a clip's note, which ends by itself.
    pub fn hanging(heard: &[NoteOn]) -> Vec<u8> {
        let mut down = std::collections::BTreeSet::new();
        for n in heard {
            if n.is_off() {
                assert!(down.remove(&n.pitch) || n.end.is_finite(), "{} ends, which isn't sounding: {n:?}", n.pitch);
            } else if n.end == f64::INFINITY {
                assert!(down.insert(n.pitch), "{} starts while it sounds: {n:?}", n.pitch);
            }
        }
        down.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::rig::*;
    use super::*;

    /// Each note twice more, later and higher by its parameters: what an echo or a strum does.
    #[derive(Default)]
    struct Later(Played);

    impl NoteEffect for Later {
        fn process(&mut self, ctx: &Context, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
            let (shift, by) = (params[0] as u8, params[1] as f64);
            for n in input.as_slice() {
                if self.0.ends(ctx, n) {
                    continue;
                }
                for k in 0..3u8 {
                    let later = by * k as f64;
                    self.0.play(ctx, n, NoteOn { pitch: n.pitch + shift * k, beat: n.beat + later, end: n.end + later, ..*n });
                }
            }
            self.0.run(ctx, output);
        }

        fn played(&mut self) -> Option<&mut Played> {
            Some(&mut self.0)
        }
    }

    fn shown(heard: &[NoteOn]) -> Vec<(f64, u8, bool)> {
        heard.iter().map(|n| ((n.beat * 1e4).round() / 1e4, n.pitch, !n.is_off())).collect()
    }

    #[test]
    fn what_went_in_and_came_out_is_kept_for_the_picture() {
        let mut flow = Flow::default();
        for seen in [Seen::In(down(1.0, 60)), Seen::Out(down(1.0, 72)), Seen::Out(timed(1.2, 0.25, 67)), Seen::Now(1.5, None), Seen::In(up(1.6, 60)), Seen::Out(up(1.7, 72))] {
            flow.take(seen);
        }
        let kept: Vec<(bool, u8, f64, f64)> = flow.notes.iter().map(|(out, n)| (*out, n.pitch, n.beat, n.end)).collect();
        assert_eq!(kept, [(false, 60, 1.0, 1.6), (true, 72, 1.0, 1.7), (true, 67, 1.2, 1.45)], "each side's notes end with that side's ends");
        let bits = |pitches: &[u8]| pitches.iter().fold(0u128, |b, p| b | 1 << p);
        flow.take(Seen::Now(1.4, None));
        assert_eq!(flow.sounding(), [bits(&[60]), bits(&[72, 67])]);
        flow.take(Seen::Now(1.65, None));
        assert_eq!(flow.sounding(), [0, bits(&[72])]);
        flow.take(Seen::Now(2.0, None));
        assert_eq!((flow.notes.len(), flow.sounding()), (3, [0; 2]));
        // The last beats of them, and none from before a jump.
        (3..11).for_each(|b| flow.take(Seen::Now(b as f64 - 0.35, None)));
        assert_eq!(flow.notes.len(), 1, "{:?}", flow.notes);
        flow.take(Seen::Now(0.0, None));
        assert!(flow.notes.is_empty());
        // Round a loop from 4 to 2 it goes on: a key held is still down, a clip's note ends there, and
        // what was given ahead is what the loop starts with.
        for seen in [Seen::Now(3.2, None), Seen::In(down(3.3, 60)), Seen::Out(timed(3.5, 2.0, 67)), Seen::Out(timed(4.25, 0.5, 72)), Seen::Now(3.99, None)] {
            flow.take(seen);
        }
        assert_eq!(flow.sounding(), [bits(&[60]), bits(&[67])]);
        flow.take(Seen::Round(4.0, 2.0));
        flow.take(Seen::Now(2.01, None));
        assert_eq!(flow.sounding(), [bits(&[60]), 0]);
        flow.take(Seen::Now(2.3, None));
        assert_eq!(flow.sounding(), [bits(&[60]), bits(&[72])]);
    }

    #[test]
    fn a_key_ends_what_it_started_wherever_the_parameters_are_by_then() {
        let moving = |beat: f64| vec![if beat < 0.5 { 12.0 } else { -3.0 }];
        let heard = run(&mut Transpose::default(), moving, &[down(0.25, 60), up(1.0, 60), down(1.25, 60), up(1.5, 60)], 0, 2.0, 64);
        assert_eq!(shown(&heard), [(0.25, 72, true), (1.0, 72, false), (1.25, 57, true), (1.5, 57, false)]);
        // A Key Filter whose mode and whose scale change under a held key.
        let mut fx = KeyFilter::default();
        let c_major = 0b1010_1011_0101;
        let mut heard = run(&mut fx, |_| vec![1.0], &[down(0.25, 61)], c_major, 0.5, 64);
        heard.extend(run(&mut fx, |_| vec![2.0], &[up(0.25, 61)], c_major << 1 & 0xFFF, 0.5, 64));
        assert_eq!(heard.iter().map(|n| (n.pitch, n.is_off())).collect::<Vec<_>>(), [(62, false), (62, true)]);
    }

    #[test]
    fn a_pitch_two_keys_play_starts_again_and_ends_with_the_last_of_them() {
        // Both past the top: 127.
        let heard = run(&mut Transpose::default(), |_| vec![12.0], &[down(0.0, 120), down(0.5, 125), up(0.75, 120), up(1.0, 125)], 0, 2.0, 64);
        assert_eq!(shown(&heard), [(0.0, 127, true), (0.5, 127, false), (0.5, 127, true), (1.0, 127, false)]);
        // Struck at one moment they are one, as loud as the louder.
        let soft = NoteOn { velocity: 0.3, ..down(0.0, 120) };
        let heard = run(&mut Transpose::default(), |_| vec![12.0], &[soft, down(0.0, 125), up(0.75, 125), up(1.0, 120)], 0, 2.0, 64);
        assert_eq!(shown(&heard), [(0.0, 127, true), (1.0, 127, false)]);
        assert_eq!(heard[0].velocity, 0.8);
        // A clip's, as long as the longer.
        let heard = run(&mut Transpose::default(), |_| vec![12.0], &[timed(0.0, 2.0, 120), timed(0.0, 1.0, 125)], 0, 2.0, 64);
        assert_eq!(heard.iter().map(|n| (n.pitch, n.end)).collect::<Vec<_>>(), [(127, 2.0)]);
    }

    #[test]
    fn a_key_struck_again_before_its_quantized_end_plays_on() {
        // A beat's grid, lengths too, and any amount of lateness forgiven up to half of it: held for
        // 1.6 beats the first ends at 2, the second was struck at 1.9 and plays from 2 on.
        let heard = run(&mut Quantize::default(), |_| vec![2.0, 100.0, 100.0, 0.0, 50.0], &[down(0.0, 60), up(1.6, 60), down(1.9, 60), up(2.7, 60)], 0, 5.0, 64);
        assert_eq!(shown(&heard), [(0.0, 60, true), (2.0, 60, false), (2.0, 60, true), (3.0, 60, false)]);
        // Let go in the block it was struck in, it is still a note.
        let heard = run(&mut Quantize::default(), |_| vec![2.0, 100.0, 0.0, 0.0, 10.0], &[down(0.5, 60), up(0.5 + 8.0 * STEP, 60)], 0, 2.0, 64);
        assert!(hanging(&heard).is_empty());
        assert!(heard.len() == 2 && heard[1].beat > heard[0].beat, "{heard:?}");
    }

    #[test]
    fn notes_played_later_fall_on_their_beat_and_end_as_much_later() {
        let notes = [down(0.1, 60), up(0.3, 60), timed(0.4, 0.05, 40)];
        let one = run(&mut Later::default(), |_| vec![12.0, 0.25], &notes, 0, 3.0, 64);
        let of = |p: u8| one.iter().filter(|n| n.pitch == p).map(|n| ((n.beat * 1e6).round() / 1e6, n.end)).collect::<Vec<_>>();
        assert_eq!(of(72)[0].0, 0.35);
        assert_eq!(of(72)[1].0, 0.55);
        assert_eq!(of(64), [(0.9, 0.95)]);
        assert!(hanging(&one).is_empty());
        // However the blocks fall, to the last bit: what a note plays at random comes from its beat.
        for len in [1, 17, 63] {
            let other = run(&mut Later::default(), |_| vec![12.0, 0.25], &notes, 0, 3.0, len);
            assert_eq!(one.len(), other.len());
            for (a, b) in one.iter().zip(&other).filter(|(a, _)| a.end.is_finite() && !a.is_off()) {
                assert_eq!((a.pitch, a.beat.to_bits(), a.end.to_bits()), (b.pitch, b.beat.to_bits(), b.end.to_bits()));
            }
        }
    }

    #[test]
    fn what_is_still_to_come_goes_round_a_loop_with_the_song() {
        let mut fx = Later::default();
        let params = [0.0, 0.5];
        let mut heard = Vec::new();
        // A key struck at 3.9 of a loop from 2 to 4, held, and let go at 2.2 the next time round.
        let mut play = |beat: f64, note: Option<NoteOn>| {
            let (mut input, mut output) = (NoteBuffer::default(), NoteBuffer::default());
            note.into_iter().for_each(|n| input.push(n));
            fx.process(&context(beat, 64, 0), &params, &input, &mut output);
            heard.extend_from_slice(output.as_slice());
        };
        let blocks = |from: f64, to: f64| (0..((to - from) / (64.0 * STEP)).round() as usize).map(move |k| from + k as f64 * 64.0 * STEP);
        for beat in blocks(3.9, 4.0) {
            play(beat, (beat == 3.9).then(|| down(beat, 60)));
        }
        fx.release_timed();
        let mut play = |beat: f64, note: Option<NoteOn>| {
            let (mut input, mut output) = (NoteBuffer::default(), NoteBuffer::default());
            note.into_iter().for_each(|n| input.push(n));
            fx.process(&context(beat, 64, 0), &params, &input, &mut output);
            heard.extend_from_slice(output.as_slice());
        };
        for (k, beat) in blocks(2.0, 4.0).enumerate() {
            play(beat, (k == 75).then(|| up(beat, 60)));
        }
        let ons: Vec<f64> = heard.iter().filter(|n| !n.is_off()).map(|n| (n.beat * 100.0).round() / 100.0).collect();
        // Half a beat and a whole one after 3.9, less the loop's two; one at 2.2 is an end that
        // another echo still holds.
        assert_eq!(ons, [3.9, 2.4, 2.9]);
        assert_eq!(heard.last().map(|n| (n.is_off(), (n.beat * 100.0).round() / 100.0)), Some((true, 3.2)));
        assert!(hanging(&heard).is_empty());
    }

    #[test]
    fn a_note_cut_short_is_cut_with_all_it_made() {
        // What another note plays on the same pitch plays on.
        let cuts = |other: u8| {
            let heard = run(&mut Later::default(), |_| vec![12.0, 0.25], &[timed(0.0, 1.0, 60), timed(0.5, 1.0, other), NoteOn::cut(60, 0.6)], 0, 3.0, 64);
            heard.iter().filter(|n| n.is_off()).map(|n| ((n.end * 1e6).round() / 1e6, n.pitch)).collect::<Vec<_>>()
        };
        assert_eq!(cuts(74), [(0.6, 60), (0.85, 72), (1.1, 84)]);
        assert_eq!(cuts(72), [(0.6, 60)], "72 and 84 are the other's too by then");
    }

    #[test]
    fn nothing_ever_hangs() {
        // Keys at random over few pitches, so they repeat and overlap, through everything at once
        // with every parameter moving, each ended by its key.
        let mut seed = 1u32;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f64 / u32::MAX as f64
        };
        for round in 0..60 {
            let mut notes = Vec::new();
            let mut held = std::collections::BTreeSet::new();
            let mut beat = 0.0;
            for _ in 0..60 {
                beat += random() * random() * 0.3;
                let pitch = 58 + (random() * 6.0) as u8;
                if held.remove(&pitch) {
                    notes.push(up(beat, pitch));
                } else {
                    held.insert(pitch);
                    notes.push(down(beat, pitch));
                }
                if random() < 0.2 {
                    notes.push(timed(beat, random(), pitch));
                }
            }
            notes.extend(held.iter().map(|p| up(beat + 0.1, *p)));
            let wobble = |beat: f64| ((beat * 7.0 + round as f64).sin() * 6.0) as f32;
            let mut through = run(&mut Transpose::default(), |b| vec![wobble(b)], &notes, 0, beat + 1.0, 64);
            through = run(&mut KeyFilter::default(), |b| vec![wobble(b).abs() % 3.0], &through, 0b1010_1011_0101, beat + 1.0, 64);
            through = run(&mut Later::default(), |b| vec![2.0, wobble(b).abs() * 0.05], &through, 0, beat + 3.0, 64);
            through = run(&mut Quantize::default(), |b| vec![4.0, 50.0 + 8.0 * wobble(b), 60.0, 0.0, 20.0], &through, 0, beat + 6.0, 64);
            assert!(hanging(&through).is_empty(), "round {round}");
        }
    }
}
