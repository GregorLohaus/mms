//! The arpeggiator, the Arpeggiator device's and the Polysynth's own: it plays the keys held one
//! after another on the song's grid, each step of a row as hard and as often as it says.
//!
//! What a step plays follows from the settings, the steps, the keys held and where the arpeggio
//! began, never from what it played before (`Line`): so it is the same wherever playback starts,
//! live and rendered, and its editor can draw what is to come.
//!
//! Its notes are sent as a key's are, their ends after them, since the keys may be let go of before a
//! step is over.

use super::dsp::{Context, NoteBuffer, NoteEffect, NoteOn, Score, note_seed, param};
use super::note_fx::live_line;
use super::voices::HELD;
use crate::model::pattern::{Play, Row, Step};
use crate::model::{Groove, Pattern, arp};

/// The most notes it takes in for a block, and has sounding: every pitch once.
const NOTES: usize = 128;
/// How late a first key may be for a step, in steps and at most in beats, to still start on it: it
/// plays at once, and the next step is on the grid again. A key later than that waits.
const LATE: f64 = 0.25;
const LATEST: f64 = 0.1;
/// Beats closer than this are the same moment.
const SAME: f64 = 1e-6;
/// How long, in beats, a key pressed and let go of within one block is held.
const TAP: f64 = 0.02;
/// The grid the first key starts the arpeggio on, a sixteenth, where its own steps are longer.
const START_GRID: f64 = 0.25;

/// How it plays, as its parameters have it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    /// Of `arp::PATTERNS`, `arp::ORDERS` and `arp::RESTARTS`.
    pub pattern: usize,
    pub order: usize,
    pub restart: usize,
    /// A step in beats, and the same note value played straight.
    pub step: f64,
    pub straight: f64,
    /// How late every second step comes, before the song's own swing: 1 is a triplet's feel.
    pub swing: f64,
    /// How long a note sounds, in steps.
    pub gate: f64,
    pub octaves: usize,
    pub repeats: u64,
    pub hold: bool,
}

impl Settings {
    /// An arpeggio with nothing but its pattern, rate (a note value's index), gate and octaves.
    pub fn plain(pattern: usize, rate: f32, gate: f64, octaves: usize) -> Self {
        Self { pattern: pattern.min(arp::PATTERNS.len() - 1), step: crate::model::note_value(rate, 0.0), straight: crate::model::note_value(rate, 0.0), gate: gate.clamp(0.01, 2.0), octaves: octaves.clamp(1, arp::MOST_OCTAVES), ..Self::read(&[]) }
    }

    pub fn read(params: &[f32]) -> Self {
        let p = |i: usize, fallback: f64| param(params, i, fallback);
        let choice = |i: usize, fallback: usize, count: usize| (p(i, fallback as f64).round().max(0.0) as usize).min(count - 1);
        let rate = p(arp::RATE, 4.0) as f32;
        Self {
            pattern: choice(arp::PATTERN, arp::UP, arp::PATTERNS.len()),
            order: choice(arp::ORDER, arp::OCTAVES_UP, arp::ORDERS.len()),
            restart: choice(arp::RESTART, arp::KEYS, arp::RESTARTS.len()),
            step: crate::model::note_value(rate, p(arp::FEEL, 0.0) as f32),
            straight: crate::model::note_value(rate, 0.0),
            swing: (p(arp::SWING, 0.0) / 100.0).clamp(0.0, 1.0),
            gate: (p(arp::GATE, 60.0) / 100.0).clamp(0.01, 2.0),
            octaves: (p(arp::OCTAVES, 1.0).round().max(1.0) as usize).min(arp::MOST_OCTAVES),
            repeats: (p(arp::REPEATS, 1.0).round().max(1.0) as u64).min(arp::MOST_REPEATS as u64),
            hold: p(arp::HOLD, 0.0) >= 0.5,
        }
    }
}

/// A key it plays.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Key {
    pub pitch: u8,
    pub velocity: f32,
    channel: u8,
    /// The key pressed for it: itself, or the one whose chord it is in.
    root: u8,
    /// Where it ends; a key held down has no end.
    end: f64,
    /// Let go of, it is only held while Hold holds it.
    down: bool,
}

impl Key {
    /// One to draw an arpeggio with.
    pub fn shown(pitch: u8, velocity: f32) -> Self {
        Self { pitch, velocity, channel: 0, root: pitch, end: f64::INFINITY, down: true }
    }

    const NONE: Self = Self { pitch: 0, velocity: 0.0, channel: 0, root: 0, end: 0.0, down: false };
}

/// What an arpeggio plays, its steps counted from where it began.
pub struct Line<'a> {
    settings: &'a Settings,
    pattern: &'a Pattern,
    keys: &'a [Key],
    /// Which key each rung is: from the lowest, or as they were pressed; no pitch twice.
    rungs: [u8; HELD],
    count: usize,
    seed: u64,
}

impl<'a> Line<'a> {
    /// `keys` in the order they were pressed; `seed` is what its random notes are drawn from.
    pub fn new(settings: &'a Settings, pattern: &'a Pattern, keys: &'a [Key], seed: u64) -> Self {
        let (mut rungs, mut count) = ([0u8; HELD], 0);
        for (i, key) in keys.iter().enumerate().take(HELD) {
            if rungs[..count].iter().any(|r| keys[*r as usize].pitch == key.pitch) {
                continue;
            }
            let mut at = count;
            while settings.pattern != arp::AS_PLAYED && at > 0 && keys[rungs[at - 1] as usize].pitch > key.pitch {
                rungs[at] = rungs[at - 1];
                at -= 1;
            }
            rungs[at] = i as u8;
            count += 1;
        }
        Self { settings, pattern, keys, rungs, count, seed }
    }

    fn steps(&self) -> i64 {
        self.pattern.length() as i64
    }

    fn at(&self, step: i64) -> Step {
        self.pattern.steps[step.rem_euclid(self.steps()) as usize]
    }

    /// The step whose note sounds in `step`: its own, or the one the ties up to it hold on.
    pub fn head(&self, step: i64) -> Option<i64> {
        for k in (0..=step).rev().take(self.pattern.length()) {
            match self.at(k).play {
                Play::Note => return Some(k),
                Play::Rest => return None,
                Play::Tie => {}
            }
        }
        None
    }

    /// How many ties after `head` hold its note on.
    pub fn tied(&self, head: i64) -> i64 {
        (1..self.steps()).take_while(|n| self.at(head + n).play == Play::Tie).count() as i64
    }

    /// How many times `head` strikes.
    pub fn hits(&self, head: i64) -> i64 {
        self.at(head).ratchet.clamp(1, Step::MOST_RATCHET) as i64
    }

    /// Where hit `hit` of `head` starts and ends, in steps, the last one held on over `tied` ties.
    pub fn hit(&self, head: i64, hit: i64, tied: i64) -> (f64, f64) {
        let (n, gate) = (self.hits(head), self.settings.gate);
        let start = head as f64 + hit as f64 / n as f64;
        let end = if hit + 1 < n {
            start + gate.min(1.0) / n as f64
        } else if tied > 0 {
            (head + tied) as f64 + gate
        } else {
            start + gate / n as f64
        };
        (start, end)
    }

    /// The notes `head` strikes: each one's pitch and velocity, and the key it is of.
    pub fn notes(&self, head: i64, mut each: impl FnMut(u8, f32, Key)) {
        if self.count == 0 {
            return;
        }
        let step = self.at(head);
        let (n, steps) = (self.steps(), &self.pattern.steps[..self.pattern.length()]);
        let struck = |steps: &[Step]| steps.iter().filter(|s| s.play == Play::Note).count() as u64;
        // Only the steps that strike go on to the next note, so a rest leaves none out.
        let strikes = head.div_euclid(n).max(0) as u64 * struck(steps) + struck(&steps[..head.rem_euclid(n) as usize]);
        let ladder = arp::Ladder { keys: self.count, octaves: self.settings.octaves, order: self.settings.order };
        let (rung, octave) = ladder.note(self.settings.pattern, strikes / self.settings.repeats.max(1), self.seed);
        let rungs = if self.settings.pattern == arp::CHORD { &self.rungs[..self.count] } else { &self.rungs[rung..=rung] };
        for r in rungs {
            let key = self.keys[*r as usize];
            // What is past MIDI's range comes back into it by octaves.
            let mut pitch = key.pitch as i32 + 12 * octave as i32 + step.semitones();
            while pitch > 127 {
                pitch -= 12;
            }
            while pitch < 0 {
                pitch += 12;
            }
            each(pitch as u8, (key.velocity * step.velocity as f32 / 100.0).clamp(1.0 / 127.0, 1.0), key);
        }
    }
}

/// Where its steps fall: from `origin`, as written, through its own swing and then the song's.
#[derive(Clone, Copy)]
struct Clock {
    /// Where the song's time starts on the clock the block is on: at 0, but at the first key while
    /// the song is stopped.
    base: f64,
    song: Groove,
    own: Groove,
    origin: f64,
    /// How far from `origin` it goes: to the bar's end, when it starts again there.
    room: f64,
    step: f64,
}

impl Clock {
    fn heard(&self, steps: f64) -> f64 {
        self.base + self.song.heard(self.origin + self.own.heard(steps * self.step))
    }

    fn steps(&self, beat: f64) -> f64 {
        self.own.written(self.song.written(beat - self.base) - self.origin) / self.step
    }

    fn has(&self, steps: f64) -> bool {
        steps >= 0.0 && self.own.heard(steps * self.step) < self.room - SAME
    }

    /// What its random notes are drawn from: where it began.
    fn seed(&self) -> u64 {
        note_seed(&NoteOn { beat: self.base + self.origin, ..NoteOn::held(0, 1.0) }) as u64
    }
}

/// A note it has sent, still sounding.
#[derive(Clone, Copy)]
struct Sounding {
    pitch: u8,
    /// The key it is of, and the step that struck it (`i64::MIN` once the steps count anew).
    key: (u8, u8),
    head: i64,
    channel: u8,
    /// Where its own step's gate closes, and where it ends, which is later when it is tied on.
    gate: f64,
    end: f64,
}

/// A strike to come: a hit of `head` on `clock`, heard at `at`, its note lasting to `end`.
#[derive(Clone, Copy)]
struct Strike {
    clock: Clock,
    head: i64,
    at: f64,
    end: f64,
    gate: f64,
}

/// Where the first of the keys held was pressed.
#[derive(Clone, Copy)]
struct Began {
    /// On the clock, as heard when it was pressed.
    at: f64,
    /// The line of the grid it starts the arpeggio on, as written.
    line: f64,
}

/// What its editor shows of an arpeggio playing.
#[derive(Clone, Copy, Debug)]
pub struct View {
    /// Each key's pitch and velocity, in the order they were pressed.
    keys: [(u8, f32); View::KEYS],
    count: usize,
    pub seed: u64,
    /// How far it is, in steps since it began.
    pub place: f64,
}

impl View {
    pub const KEYS: usize = 16;

    pub fn keys(&self) -> impl Iterator<Item = Key> {
        self.keys[..self.count].iter().map(|(pitch, velocity)| Key::shown(*pitch, *velocity))
    }
}

pub struct Arpeggio {
    /// The keys held, in the order they were pressed.
    keys: [Key; HELD],
    count: usize,
    /// Notes given since the last block, each with the key pressed for it.
    waiting: [(NoteOn, u8); NOTES],
    waits: usize,
    sounding: [Sounding; NOTES],
    sounds: usize,
    began: Option<Began>,
    /// Where the next block starts, unless the clock jumps, and whether the song played.
    next: f64,
    playing: bool,
    /// Playback has just started (or come round its loop), so what would be sounding by now is
    /// struck, not only what starts here.
    fresh: bool,
    /// The song went round its loop: the keys still down are taken along.
    looped: bool,
    view: Option<View>,
}

impl Default for Arpeggio {
    fn default() -> Self {
        Self {
            keys: [Key::NONE; HELD],
            count: 0,
            waiting: [(NoteOn::off(0), 0); NOTES],
            waits: 0,
            sounding: [Sounding { pitch: 0, key: (0, 0), head: 0, channel: 0, gate: 0.0, end: 0.0 }; NOTES],
            sounds: 0,
            began: None,
            next: f64::NAN,
            playing: false,
            fresh: true,
            looped: false,
            view: None,
        }
    }
}

impl Arpeggio {
    /// Takes a note's start or end into its next block; `root` is the key it was pressed with.
    pub fn give(&mut self, note: NoteOn, root: u8) {
        if self.waits < self.waiting.len() {
            self.waiting[self.waits] = (note, root);
            self.waits += 1;
        }
    }

    /// Ends what sounds into `out`, and lets go of everything: it is switched off or taken away.
    pub fn let_go(&mut self, out: &mut NoteBuffer) {
        for s in &self.sounding[..self.sounds] {
            out.push(NoteOn::off(s.pitch).on_channel(s.channel));
        }
        self.reset();
    }

    /// Forgets everything, what sounds left to whoever plays it.
    pub fn reset(&mut self) {
        (self.count, self.waits, self.sounds, self.began) = (0, 0, 0, None);
        (self.next, self.fresh, self.looped, self.view) = (f64::NAN, true, false, None);
    }

    /// Lets go of the clips' notes, as the song goes round its loop; keys held down stay.
    pub fn release_timed(&mut self) {
        self.retain_keys(|k| k.end.is_infinite());
        self.end_all();
        (self.fresh, self.looped) = (true, true);
        if self.count == 0 {
            self.began = None;
        }
    }

    /// Whether it has keys to play, or notes to end.
    pub fn busy(&self) -> bool {
        self.count + self.waits + self.sounds > 0
    }

    pub fn view(&self) -> Option<View> {
        self.view
    }

    /// Has everything that sounds end as the next block starts: the clock its ends were on is gone.
    fn end_all(&mut self) {
        self.sounding[..self.sounds].iter_mut().for_each(|s| s.end = f64::NEG_INFINITY);
    }

    fn retain_keys(&mut self, keep: impl Fn(&Key) -> bool) {
        let mut kept = 0;
        for i in 0..self.count {
            if keep(&self.keys[i]) {
                self.keys[kept] = self.keys[i];
                kept += 1;
            }
        }
        self.count = kept;
    }

    fn press(&mut self, key: Key) {
        if let Some(held) = self.keys[..self.count].iter_mut().find(|k| (k.pitch, k.root) == (key.pitch, key.root)) {
            *held = key;
            return;
        }
        if self.count == HELD {
            self.keys.copy_within(1.., 0);
            self.count -= 1;
        }
        self.keys[self.count] = key;
        self.count += 1;
    }

    /// Playback is about to start at `ctx.beat`, and `note` is one from before that, given in the order
    /// they fall: what is still held then began where it would have, and Hold holds what it would.
    pub fn recall(&mut self, ctx: &Context, settings: &Settings, note: &NoteOn) {
        self.arrive(ctx, settings);
        let down = |k: &Key| k.end > note.beat + SAME;
        if !self.keys[..self.count].iter().any(down) {
            self.count = 0;
            self.began = Some(begin(ctx, settings, note.beat));
        } else if !settings.hold {
            self.retain_keys(down);
        }
        self.press(Key { pitch: note.pitch, velocity: note.velocity, channel: note.channel, root: note.pitch, end: note.end, down: note.end > ctx.beat + SAME });
    }

    /// The next block is at `ctx.beat`: where that isn't where the last one ended, what it has is
    /// taken along or let go of.
    fn arrive(&mut self, ctx: &Context, settings: &Settings) {
        let by = ctx.beat - self.next;
        if ctx.playing != self.playing {
            // Counted in: keys held through it start with the song.
            if self.count > 0 {
                self.began = Some(begin(ctx, settings, ctx.beat));
            }
            self.fresh = true;
            self.end_all();
        } else if by.abs() > ctx.beats_per_sample.max(SAME) {
            if self.looped {
                self.began = self.began.map(|b| begin(ctx, settings, b.at + by));
            } else {
                // It missed what happened meanwhile: switched off, say.
                (self.count, self.began) = (0, None);
                self.end_all();
            }
        }
        // Going on where the last block ended it starts at that very number, however this one's was
        // worked out, so a step on the line between them is played once.
        if ctx.playing != self.playing || by.is_nan() || by.abs() > SAME {
            self.next = ctx.beat;
        }
        (self.playing, self.looped) = (ctx.playing, false);
    }

    /// Plays a block into `out`. `bar` is the bar the block starts in, from and to, as written, and
    /// `end` where the song goes round its loop.
    pub fn run(&mut self, ctx: &Context, settings: &Settings, pattern: &Pattern, bar: (f64, f64), end: f64, out: &mut NoteBuffer) {
        self.arrive(ctx, settings);
        let (from, to) = (self.next, ctx.beat + ctx.len as f64 * ctx.beats_per_sample);
        self.next = to;
        // A loop's last block may end a little past it: what is there is struck as the loop starts.
        let to = to.min(end - SAME);
        self.end_through(from, out);
        if !settings.hold && self.keys[..self.count].iter().any(|k| !k.down) {
            self.retain_keys(|k| k.down);
            self.settle(from, out);
        }
        let run = Run { ctx, settings, pattern, bar };
        // Hits from here on are to come; the one here too, unless it was `struck`.
        let (mut at, mut struck) = (from, false);
        if std::mem::take(&mut self.fresh) && ctx.playing {
            self.take_in(&run, from, out);
            if self.count > 0 {
                struck = self.catch_up(&run, from, out);
            }
        }
        // With no room for a note struck again (its end and its start), the rest waits.
        while out.room() >= 2 {
            let key = self.next_key(from);
            let end = self.sounding[..self.sounds].iter().map(|s| s.end).fold(f64::INFINITY, f64::min);
            let strike = self.next_strike(&run, at, struck, to);
            let hit = strike.map_or(f64::INFINITY, |s| s.at);
            if key.min(end).min(hit) >= to {
                break;
            }
            if end <= key.min(hit) + SAME {
                self.end_through(end, out);
            } else if key <= hit + SAME {
                let live = self.take_in(&run, key, out);
                if self.began.is_none() && self.count > 0 {
                    // The song's time when it was pressed: what was heard then, for a key.
                    let heard = if live && ctx.playing { key - ctx.behind } else { key };
                    self.began = Some(begin(ctx, settings, heard));
                    (at, struck) = (key, self.start_late(&run, heard, key, out));
                }
            } else if let Some(strike) = strike {
                self.strike(&run, strike, strike.at, out);
                (at, struck) = (strike.at, true);
            }
        }
        self.show(&run, to);
    }

    /// Where the next key is pressed or let go of, not before `from`.
    fn next_key(&self, from: f64) -> f64 {
        let ends = self.keys[..self.count].iter().filter(|k| k.down).map(|k| k.end);
        let given = self.waiting[..self.waits].iter().map(|(n, _)| n.beat);
        ends.chain(given).fold(f64::INFINITY, f64::min).max(from)
    }

    /// Takes in the keys let go of and pressed at `beat`, those that end there first. Whether the
    /// first pressed was a key held down, not a clip's note.
    fn take_in(&mut self, run: &Run, beat: f64, out: &mut NoteBuffer) -> bool {
        let hold = run.settings.hold;
        let mut live = None;
        for k in self.keys[..self.count].iter_mut().filter(|k| k.down && k.end <= beat + SAME) {
            k.down = false;
        }
        let mut later = 0;
        // The keys pressed here, a bit for each.
        let mut pressed = 0u128;
        for i in 0..self.waits {
            let (note, root) = self.waiting[i];
            if note.beat > beat + SAME {
                self.waiting[later] = (note, root);
                later += 1;
                continue;
            }
            if note.is_off() {
                for k in self.keys[..self.count].iter_mut().filter(|k| k.root == root && k.down && note.ends(k.end)) {
                    // One pressed only just now is still heard.
                    if pressed >> (root & 127) & 1 == 1 {
                        k.end = k.end.min(beat + TAP);
                    } else {
                        k.down = false;
                    }
                }
                continue;
            }
            if !self.keys[..self.count].iter().any(|k| k.down) {
                // The first of a new chord: what was held on goes, and the steps count anew.
                self.count = 0;
                self.began = None;
                for s in &mut self.sounding[..self.sounds] {
                    (s.key, s.head) = ((u8::MAX, u8::MAX), i64::MIN);
                }
            }
            pressed |= 1 << (root & 127);
            live.get_or_insert(note.end.is_infinite());
            self.press(Key { pitch: note.pitch, velocity: note.velocity, channel: note.channel, root, end: note.end, down: note.end > beat + SAME });
        }
        self.waits = later;
        if !hold {
            self.retain_keys(|k| k.down);
        }
        self.settle(beat, out);
        live.unwrap_or(false)
    }

    /// Ends what sounds of keys no longer held at `beat`: with none held at once, otherwise where its
    /// own step's gate closes, so only ties let go of it.
    fn settle(&mut self, beat: f64, out: &mut NoteBuffer) {
        if self.count == 0 {
            self.began = None;
        }
        for s in &mut self.sounding[..self.sounds] {
            if !self.keys[..self.count].iter().any(|k| (k.pitch, k.root) == s.key) {
                s.end = s.end.min(if self.count == 0 { beat } else { s.gate.max(beat) });
            }
        }
        self.end_through(beat, out);
    }

    /// Sends the ends due by `beat`.
    fn end_through(&mut self, beat: f64, out: &mut NoteBuffer) {
        let mut i = 0;
        while i < self.sounds && out.room() > 0 {
            let s = self.sounding[i];
            if s.end <= beat + SAME {
                out.push(NoteOn { beat: s.end.max(beat), ..NoteOn::off(s.pitch).on_channel(s.channel) });
                self.sounds -= 1;
                self.sounding[i] = self.sounding[self.sounds];
            } else {
                i += 1;
            }
        }
    }

    /// The next hit heard from `at` on, or after it when the one there is `struck`, before `to`.
    fn next_strike(&self, run: &Run, at: f64, struck: bool, to: f64) -> Option<Strike> {
        let began = self.began?;
        let score = Line::new(run.settings, run.pattern, &self.keys[..self.count], 0);
        run.clocks(began).into_iter().flatten().find_map(|clock| {
            let mut k = (clock.steps(at).floor() as i64 - 1).max(0);
            loop {
                if !clock.has(k as f64) || clock.heard(k as f64) >= to {
                    return None;
                }
                for hit in 0..score.hits(k) {
                    let Some(strike) = self.hit(&score, clock, k, hit) else { break };
                    if strike.at > at || (strike.at == at && !struck) {
                        return Some(strike).filter(|s| s.at < to);
                    }
                }
                k += 1;
            }
        })
    }

    /// Hit `hit` of step `k`: its own, or in a tie, which strikes nothing itself, the note it would
    /// hold on when that isn't sounding, as after a change of keys.
    fn hit(&self, score: &Line, clock: Clock, k: i64, hit: i64) -> Option<Strike> {
        let head = score.head(k)?;
        let tied = score.tied(head);
        // Ties hold a note on up to where the bar starts it all again.
        let tied = (1..=tied).take_while(|n| clock.has((head + n) as f64)).count() as i64;
        let last = score.hits(head) - 1;
        let gate = |hit: i64| clock.heard(score.hit(head, hit, 0).1);
        if head == k {
            let (start, end) = score.hit(head, hit, if hit == last { tied } else { 0 });
            return clock.has(start).then(|| Strike { clock, head, at: clock.heard(start), end: clock.heard(end), gate: gate(hit) });
        }
        let at = clock.heard(k as f64);
        let held = self.sounding[..self.sounds].iter().any(|s| s.head == head && s.end > at + SAME);
        (hit == 0 && !held).then(|| Strike { clock, head, at, end: clock.heard(score.hit(head, last, tied).1), gate: at })
    }

    /// The first key came at `beat`, `heard` in the song: when that is a little after a step, it was
    /// meant for it, which is struck now. Whether it was.
    fn start_late(&mut self, run: &Run, heard: f64, beat: f64, out: &mut NoteBuffer) -> bool {
        let Some(began) = self.began.filter(|_| run.ctx.playing) else { return false };
        let late = LATE.min(LATEST / run.settings.step);
        let score = Line::new(run.settings, run.pattern, &self.keys[..self.count], 0);
        let strike = run.clocks(began).into_iter().flatten().find_map(|clock| {
            let k = live_line(clock.steps(heard), 1.0, late).max(0.0);
            clock.has(k).then(|| self.hit(&score, clock, k as i64, 0))
        });
        match strike.flatten().filter(|s| s.at <= beat) {
            Some(s) => {
                // At least half as long as it would have been.
                let end = s.end.max(beat + 0.5 * (s.end - s.at));
                self.strike(run, Strike { end, ..s }, beat, out);
                true
            }
            None => false,
        }
    }

    /// Strikes what would be sounding at `beat` had the song played up to there, for as long as is
    /// left of it. Whether anything that starts right there is among it.
    fn catch_up(&mut self, run: &Run, beat: f64, out: &mut NoteBuffer) -> bool {
        let began = *self.began.get_or_insert(begin(run.ctx, run.settings, beat));
        let score = Line::new(run.settings, run.pattern, &self.keys[..self.count], 0);
        let last = run.clocks(began).into_iter().flatten().next().and_then(|clock| {
            let k = (clock.steps(beat) + SAME).floor() as i64;
            let head = score.head(k)?;
            (0..score.hits(head)).rev().find_map(|hit| self.hit(&score, clock, head, hit).filter(|s| s.at <= beat + SAME))
        });
        let Some(strike) = last else { return false };
        if strike.end > beat + SAME {
            self.strike(run, strike, beat, out);
        }
        strike.at >= beat
    }

    /// Strikes at `beat`.
    fn strike(&mut self, run: &Run, strike: Strike, beat: f64, out: &mut NoteBuffer) {
        let keys = self.keys;
        let score = Line::new(run.settings, run.pattern, &keys[..self.count], strike.clock.seed());
        let first = out.as_slice().len();
        score.notes(strike.head, |pitch, velocity, key| {
            // A pitch sounds once: struck again it ends first, and two keys on it are one.
            if out.room() < 2 || out.as_slice()[first..].iter().any(|n| n.pitch == pitch && !n.is_off()) {
                return;
            }
            if let Some(i) = self.sounding[..self.sounds].iter().position(|s| s.pitch == pitch) {
                out.push(NoteOn { beat, ..NoteOn::off(pitch).on_channel(self.sounding[i].channel) });
                self.sounds -= 1;
                self.sounding[i] = self.sounding[self.sounds];
            }
            out.push(NoteOn { pitch, velocity, beat, end: f64::INFINITY, channel: key.channel });
            // As many as there are pitches at the most, so there is room for it.
            self.sounding[self.sounds] = Sounding { pitch, key: (key.pitch, key.root), head: strike.head, channel: key.channel, gate: strike.gate, end: strike.end.max(beat + 1e-3) };
            self.sounds += 1;
        });
    }

    /// Keeps what the editor shows of where it is at `beat`.
    fn show(&mut self, run: &Run, beat: f64) {
        let shown = self.count.min(View::KEYS);
        self.view = self.began.and_then(|b| run.clocks(b).into_iter().flatten().rfind(|c| c.steps(beat) >= 0.0)).filter(|_| shown > 0).map(|clock| {
            let keys = std::array::from_fn(|i| if i < shown { (self.keys[i].pitch, self.keys[i].velocity) } else { (0, 0.0) });
            View { keys, count: shown, seed: clock.seed(), place: clock.steps(beat) }
        });
    }
}

/// An arpeggio whose first key was pressed at `beat`: it starts on the nearest sixteenth, or finer
/// step, that a key a little late was meant for or an early one waits for.
fn begin(ctx: &Context, settings: &Settings, beat: f64) -> Began {
    let grid = settings.straight.min(START_GRID);
    Began { at: beat, line: live_line(ctx.swing.written(beat), grid, LATE.min(LATEST / grid)) }
}

/// What a block is played with.
struct Run<'a> {
    ctx: &'a Context,
    settings: &'a Settings,
    pattern: &'a Pattern,
    bar: (f64, f64),
}

impl Run<'_> {
    /// The clock its steps are on, and when they start again at the bar's end, the one after.
    fn clocks(&self, began: Began) -> [Option<Clock>; 2] {
        let s = self.settings;
        let own = Groove { origin: 0.0, unit: s.step, amount: s.swing };
        let clock = Clock { base: 0.0, song: self.ctx.swing, own, origin: 0.0, room: f64::INFINITY, step: s.step };
        if !self.ctx.playing {
            // Stopped, there is no grid to be on: it starts with the first key.
            return [Some(Clock { base: began.at, song: Groove { origin: 0.0, ..self.ctx.swing }, ..clock }), None];
        }
        match s.restart {
            arp::KEYS => [Some(Clock { origin: began.line, ..clock }), None],
            arp::BAR => [Some(Clock { origin: self.bar.0, room: self.bar.1 - self.bar.0, ..clock }), Some(Clock { origin: self.bar.1, ..clock })],
            arp::SONG.. => [Some(clock), None],
        }
    }
}

/// The Arpeggiator: an arpeggio of the notes on the track.
#[derive(Default)]
pub struct Arpeggiator {
    arpeggio: Arpeggio,
    pattern: Pattern,
}

impl NoteEffect for Arpeggiator {
    fn follow(&mut self, pattern: Option<&Pattern>) {
        self.pattern = pattern.copied().unwrap_or(Pattern::even());
    }

    fn process_in(&mut self, ctx: &Context, score: &Score, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        for n in input.as_slice() {
            self.arpeggio.give(*n, n.pitch);
        }
        let bar = score.bars.group_at(ctx.swing.written(ctx.beat), 1);
        self.arpeggio.run(ctx, &Settings::read(params), &self.pattern, bar, score.round.map_or(f64::INFINITY, |(_, end)| end), output);
    }

    fn looks_back(&self, _params: &[f32]) -> bool {
        true
    }

    fn recall(&mut self, ctx: &Context, _score: &Score, params: &[f32], input: &NoteBuffer, _output: &mut NoteBuffer) {
        let settings = Settings::read(params);
        input.as_slice().iter().for_each(|n| self.arpeggio.recall(ctx, &settings, n));
    }

    fn reset(&mut self) {
        self.arpeggio.reset();
    }

    fn release_timed(&mut self) {
        self.arpeggio.release_timed();
    }

    fn let_go(&mut self, output: &mut NoteBuffer) {
        self.arpeggio.let_go(output);
    }

    fn arpeggio(&self) -> Option<View> {
        self.arpeggio.view()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Device;

    /// Beats a sample at 48 kHz and 120 BPM.
    const BPS: f64 = 2.0 / 48000.0;

    fn params(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut values: Vec<f32> = Device::create("Arpeggiator", crate::model::Uid(1)).unwrap().params.iter().map(|p| p.denormalize(p.value)).collect();
        edits.iter().for_each(|(i, v)| values[*i] = *v);
        values
    }

    fn note(pitch: u8, beat: f64, end: f64) -> NoteOn {
        NoteOn { beat, end, ..NoteOn::held(pitch, 0.8) }
    }

    /// C, E and G from `beat` to `end`.
    fn chord(beat: f64, end: f64) -> Vec<NoteOn> {
        [60, 64, 67].map(|p| note(p, beat, end)).into()
    }

    /// An Arpeggiator and the clock it is on, as the renderer runs it.
    struct Played {
        fx: Arpeggiator,
        params: Vec<f32>,
        pattern: Pattern,
        swing: Groove,
        playing: bool,
        behind: f64,
        /// What came out, each note's end where it really ended.
        out: Vec<NoteOn>,
    }

    impl Played {
        fn new(edits: &[(usize, f32)], pattern: Pattern) -> Self {
            Self { fx: Arpeggiator::default(), params: params(edits), pattern, swing: Groove::default(), playing: true, behind: 0.0, out: Vec::new() }
        }

        fn context(&self, beat: f64, len: usize) -> Context {
            Context { sample_rate: 48000.0, beat, position: beat, beats_per_sample: BPS, len, tempo: 120.0, playing: self.playing, frame: 0, scale: 0, swing: self.swing, oversample: 1, behind: self.behind }
        }

        fn block(&mut self, beat: f64, len: usize, input: &[NoteOn]) {
            let ctx = self.context(beat, len);
            let (mut a, mut b) = (NoteBuffer::default(), NoteBuffer::default());
            input.iter().for_each(|n| a.push(*n));
            self.fx.follow(Some(&self.pattern));
            self.fx.process(&ctx, &self.params, &a, &mut b);
            for n in b.as_slice() {
                if n.is_off() {
                    self.out.iter_mut().filter(|o| o.pitch == n.pitch && o.end.is_infinite()).for_each(|o| o.end = n.beat);
                } else {
                    assert!(!self.out.iter().any(|o| o.pitch == n.pitch && o.end.is_infinite()), "{n:?} struck again before it ended");
                    assert!(n.beat >= beat - 1e-9 && n.beat < beat + len as f64 * BPS, "{n:?} outside its block at {beat}");
                    self.out.push(*n);
                }
            }
        }

        /// Plays `clip` from beat `from` to `to` in blocks of `len`, chased and recalled as playback
        /// starts.
        fn clip(&mut self, clip: &[NoteOn], from: f64, to: f64, len: usize) {
            let ctx = self.context(from, len);
            for n in clip.iter().filter(|n| n.beat < from - 1e-6) {
                self.fx.arpeggio.recall(&ctx, &Settings::read(&self.params), n);
            }
            let mut input: Vec<NoteOn> = clip.iter().filter(|n| n.beat < from && n.end > from + 1e-6).copied().collect();
            let blocks = ((to - from) / (len as f64 * BPS)).round() as usize;
            for b in 0..blocks {
                let at = from + (b * len) as f64 * BPS;
                let next = from + ((b + 1) * len) as f64 * BPS;
                input.extend(clip.iter().filter(|n| n.beat >= at && n.beat < next));
                self.block(at, len, &input);
                input.clear();
            }
        }
    }

    fn played(edits: &[(usize, f32)], pattern: Pattern, clip: &[NoteOn], to: f64) -> Vec<NoteOn> {
        let mut p = Played::new(edits, pattern);
        p.clip(clip, 0.0, to, 64);
        p.out
    }

    fn pitches(notes: &[NoteOn]) -> Vec<u8> {
        notes.iter().map(|n| n.pitch).collect()
    }

    /// Where notes start and how long they last, in thousandths of a beat.
    fn times(notes: &[NoteOn]) -> Vec<(i64, i64)> {
        notes.iter().map(|n| ((n.beat * 1000.0).round() as i64, ((n.end - n.beat) * 1000.0).round() as i64)).collect()
    }

    fn row(steps: &[Step]) -> Pattern {
        Pattern { length: steps.len(), ..Pattern::from_steps(steps) }
    }

    const ON: Step = Step::note(Pattern::ROOT);
    const REST: Step = Step::rest(Pattern::ROOT);
    const TIE: Step = Step { play: Play::Tie, ..ON };

    #[test]
    fn a_clips_note_is_left_out_once_it_is_cut_but_not_as_a_key_on_its_pitch_is_let_go() {
        let with = |end: NoteOn| pitches(&played(&[], Pattern::even(), &[chord(0.0, 2.0), vec![end]].concat(), 2.0));
        assert_eq!(with(NoteOn { beat: 1.0, ..NoteOn::off(64) }), [60, 64, 67, 60, 64, 67, 60, 64]);
        assert_eq!(with(NoteOn::cut(64, 1.0)), [60, 64, 67, 60, 60, 67, 60, 67]);
    }

    #[test]
    fn it_steps_through_the_held_keys_on_the_grid() {
        let out = played(&[], Pattern::even(), &chord(0.0, 2.0), 3.0);
        assert_eq!(pitches(&out), [60, 64, 67, 60, 64, 67, 60, 64]);
        assert_eq!(times(&out), (0..8).map(|i| (i * 250, 150)).collect::<Vec<_>>(), "sixteenths, their gate 60%");
        // Octaves, each note struck twice, an octave up after the keys' own.
        let out = played(&[(arp::OCTAVES, 2.0), (arp::REPEATS, 2.0)], Pattern::even(), &chord(0.0, 3.0), 3.0);
        assert_eq!(pitches(&out), [60, 60, 64, 64, 67, 67, 72, 72, 76, 76, 79, 79]);
        // A chord's keys all at once, and none twice when two keys are the same.
        let mut doubled = chord(0.0, 0.5);
        doubled.push(note(60, 0.0, 0.5));
        assert_eq!(pitches(&played(&[(arp::PATTERN, arp::CHORD as f32)], Pattern::even(), &doubled, 1.0)), [60, 64, 67, 60, 64, 67]);
        // As they were pressed.
        let pressed = [note(67, 0.0, 1.0), note(60, 0.01, 1.0), note(64, 0.02, 1.0)];
        assert_eq!(pitches(&played(&[(arp::PATTERN, arp::AS_PLAYED as f32)], Pattern::even(), &pressed, 1.0)), [67, 60, 64, 67]);
        // What would be over the highest note there is comes back into range, still the same note.
        assert_eq!(pitches(&played(&[(arp::OCTAVES, 3.0)], Pattern::even(), &[note(110, 0.0, 0.75)], 1.0)), [110, 122, 122]);
    }

    #[test]
    fn each_step_plays_as_the_row_says() {
        let steps = row(&[
            Step { velocity: 50, ..ON },
            REST,
            Step { ratchet: 2, ..Step::note(Pattern::ROOT + 12) },
            ON,
            TIE,
            Step { velocity: 200, ..ON },
        ]);
        let out = played(&[], steps, &chord(0.0, 1.5), 1.5);
        assert_eq!(pitches(&out), [60, 76, 76, 67, 60], "a rest leaves none of the keys out");
        assert_eq!(times(&out), [(0, 150), (500, 75), (625, 75), (750, 400), (1250, 150)], "a ratchet halves its step, a tie holds on");
        assert!((out[0].velocity - 0.4).abs() < 1e-6 && out[4].velocity == 1.0, "{} {}", out[0].velocity, out[4].velocity);
        // The gate past a step: each note lasts into the next, but one on the same key ends there.
        let out = played(&[(arp::GATE, 150.0)], row(&[ON]), &[note(60, 0.0, 1.0), note(64, 0.0, 1.0)], 1.1);
        assert_eq!(times(&out), [(0, 375), (250, 375), (500, 375), (750, 250)], "the last ends with its keys");
        assert_eq!(times(&played(&[(arp::GATE, 150.0)], row(&[ON]), &[note(60, 0.0, 1.0)], 1.1)), [(0, 250), (250, 250), (500, 250), (750, 250)]);
        // Nothing but rests plays nothing, a tie with nothing before it neither.
        assert!(played(&[], row(&[REST, TIE]), &chord(0.0, 1.0), 1.0).is_empty());
        // Steps tied over the row's end hold the first of it on.
        assert_eq!(times(&played(&[], row(&[TIE, ON, ON]), &chord(0.0, 1.5), 1.5)), [(250, 150), (500, 400), (1000, 150), (1250, 250)]);
    }

    #[test]
    fn it_swings_by_itself_and_then_as_the_song_does() {
        let starts = |own: f32, song: f64, rate: f32| {
            let mut p = Played::new(&[(arp::SWING, own), (arp::RATE, rate)], Pattern::even());
            p.swing = Groove { origin: 0.0, unit: 0.25, amount: song };
            p.clip(&chord(0.0, 2.0), 0.0, 1.0, 64);
            p.out.iter().map(|n| (n.beat * 1000.0).round() as i64).collect::<Vec<_>>()
        };
        assert_eq!(starts(0.0, 0.0, 4.0), [0, 250, 500, 750]);
        assert_eq!(starts(100.0, 0.0, 4.0), [0, 333, 500, 833], "a triplet's feel");
        assert_eq!(starts(0.0, 1.0, 4.0), [0, 333, 500, 833], "the song's is as much");
        assert_eq!(starts(100.0, 0.0, 3.0), [0, 667], "eighths swing as eighths");
        // Both: late by its own, and heard as late as the song has what is written there.
        let song = Groove { origin: 0.0, unit: 0.25, amount: 1.0 };
        assert_eq!(starts(100.0, 1.0, 4.0)[1], (song.heard(1.0 / 3.0) * 1000.0).round() as i64);
    }

    #[test]
    fn where_the_steps_begin_is_the_songs_the_first_keys_or_the_bars() {
        // Five steps, only the first of them an octave up, so where the row begins can be told.
        let steps = row(&[Step::note(Pattern::ROOT + 12), ON, ON, ON, ON]);
        let marks = |restart: usize, clip: &[NoteOn], to: f64| {
            let out = played(&[(arp::RESTART, restart as f32)], steps, clip, to);
            out.iter().filter(|n| n.pitch >= 72).map(|n| (n.beat * 4.0).round() as i64).collect::<Vec<_>>()
        };
        let clip = [note(60, 0.75, 2.0), note(60, 3.0, 6.0)];
        assert_eq!(marks(arp::SONG, &clip, 6.0), [5, 15, 20], "every fifth sixteenth of the song");
        assert_eq!(marks(arp::KEYS, &clip, 6.0), [3, 12, 17, 22], "from each first key");
        assert_eq!(marks(arp::BAR, &clip, 6.0), [5, 15, 16, 21], "from every bar line");
        // Keys pressed while others are held don't begin it again; ones on their heels do.
        let over = [note(60, 0.0, 1.0), note(64, 0.5, 2.5)];
        assert_eq!(marks(arp::KEYS, &over, 2.5), [0, 5]);
        assert_eq!(marks(arp::KEYS, &[note(60, 0.0, 0.75), note(64, 0.75, 1.5)], 1.5), [0, 3]);
        // A first key a little late is for the sixteenth it missed, one a little early for the next.
        let out = played(&[], Pattern::even(), &chord(1.04, 2.0), 2.0);
        assert_eq!(times(&out)[..2], [(1040, 110), (1250, 150)], "struck at once, and on the grid from there");
        assert_eq!(times(&played(&[], Pattern::even(), &chord(0.97, 2.0), 2.0))[0], (1000, 150));
        // Quarters begin on a sixteenth all the same.
        assert_eq!(times(&played(&[(arp::RATE, 2.0)], Pattern::even(), &chord(0.25, 3.0), 3.0)), [(250, 600), (1250, 600), (2250, 600)]);
    }

    #[test]
    fn hold_plays_on_until_new_keys_are_pressed() {
        let clip = [note(60, 0.0, 0.5), note(64, 0.0, 0.25), note(72, 2.0, 2.25)];
        let out = played(&[(arp::HOLD, 1.0)], Pattern::even(), &clip, 3.0);
        assert_eq!(pitches(&out), [60, 64, 60, 64, 60, 64, 60, 64, 72, 72, 72, 72]);
        // Switched off, it lets go at once.
        let mut p = Played::new(&[(arp::HOLD, 1.0), (arp::GATE, 100.0)], Pattern::even());
        p.clip(&clip[..2], 0.0, 1.125, 60);
        p.params[arp::HOLD] = 0.0;
        for b in 0..100 {
            p.block(1.125 + (b * 60) as f64 * BPS, 60, &[]);
        }
        assert_eq!(p.out.len(), 5);
        assert!((p.out[4].end - 1.125).abs() < 1e-6, "{:?}", p.out[4]);
    }

    /// Settings, steps and a clip that use everything at once.
    fn everything() -> Vec<(Vec<(usize, f32)>, Pattern, Vec<NoteOn>)> {
        let mut clip = chord(0.0, 3.0);
        clip.extend([note(71, 1.1, 2.6), note(74, 2.0, 4.0), note(57, 4.0, 5.9), note(62, 4.3, 7.0), note(65, 7.5, 9.0), note(69, 7.5, 8.2)]);
        let mut all = Vec::new();
        for restart in 0..3 {
            for (k, pattern) in [arp::UP_DOWN, arp::SHUFFLE, arp::RANDOM, arp::CHORD].into_iter().enumerate() {
                let mut steps = Pattern::even();
                steps.vary(3 + k as u64);
                steps.length = 11 + k;
                let edits = vec![(arp::PATTERN, pattern as f32), (arp::RESTART, restart as f32), (arp::SWING, 35.0), (arp::GATE, 40.0 + 45.0 * k as f32), (arp::OCTAVES, 3.0), (arp::ORDER, k as f32 + 1.0), (arp::HOLD, (k % 2) as f32), (arp::REPEATS, 1.0 + (k == 3) as u8 as f32)];
                all.push((edits, steps, clip.clone()));
            }
        }
        all
    }

    /// The notes of `p` that start before beat 8.9, as they are up to there.
    fn before_the_end(p: Played) -> Vec<NoteOn> {
        p.out.into_iter().filter(|n| n.beat < 8.9).map(|n| NoteOn { end: n.end.min(8.9), ..n }).collect()
    }

    fn same(a: &[NoteOn], b: &[NoteOn], what: &str) {
        assert_eq!(a.len(), b.len(), "{what}: {:?}\n{:?}", times(a), times(b));
        for (a, b) in a.iter().zip(b) {
            assert!(a.pitch == b.pitch && (a.velocity - b.velocity).abs() < 1e-6 && (a.beat - b.beat).abs() < 1e-6 && (a.end - b.end).abs() < 1e-6, "{what}: {a:?} and {b:?}");
        }
    }

    #[test]
    fn it_plays_the_same_however_the_blocks_fall() {
        for (edits, steps, clip) in everything() {
            let line = |len: usize| {
                let mut p = Played::new(&edits, steps);
                p.swing = Groove { origin: 0.0, unit: 0.25, amount: 0.5 };
                p.clip(&clip, 0.0, 9.0, len);
                before_the_end(p)
            };
            let whole = line(64);
            assert!(whole.len() > 15);
            for len in [60, 25, 8] {
                same(&whole, &line(len), &format!("{edits:?} in blocks of {len}"));
            }
        }
    }

    #[test]
    fn it_plays_the_same_wherever_playback_starts() {
        for (edits, steps, clip) in everything() {
            let line = |from: f64| {
                let mut p = Played::new(&edits, steps);
                p.clip(&clip, from, 9.0, 64);
                before_the_end(p)
            };
            let whole = line(0.0);
            for from in [0.7, 1.0, 1.9, 2.55, 3.5, 4.0, 5.2, 6.1, 7.2, 8.0] {
                // What sounds on from before starts where playback does.
                let mut want: Vec<NoteOn> = whole.iter().filter(|n| n.end > from + 1e-6).map(|n| NoteOn { beat: n.beat.max(from), ..*n }).collect();
                let mut got: Vec<NoteOn> = line(from).into_iter().filter(|n| n.beat < 8.9).collect();
                let order = |a: &NoteOn, b: &NoteOn| (a.beat, a.pitch).partial_cmp(&(b.beat, b.pitch)).unwrap();
                want.sort_by(order);
                got.sort_by(order);
                // Notes that ring over one another at the start are only the last struck of them.
                let started = |list: &[NoteOn]| list.iter().filter(|n| n.beat > from + 1e-6).copied().collect::<Vec<_>>();
                same(&started(&want), &started(&got), &format!("{edits:?} from {from}"));
                let held = got.iter().filter(|n| n.beat <= from + 1e-6).count();
                assert!(got.iter().take(held).all(|n| want.iter().any(|w| w.pitch == n.pitch && (w.end - n.end).abs() < 1e-6)), "{edits:?} from {from}: {:?} of {:?}", times(&got[..held]), times(&want));
            }
        }
    }

    #[test]
    fn keys_let_go_of_end_what_they_sound() {
        // A tie rings on for three steps, the keys let go of in its second.
        let steps = row(&[ON, TIE, TIE, REST]);
        let out = played(&[], steps, &chord(0.0, 0.4), 1.0);
        assert_eq!(times(&out), [(0, 400)], "with every key gone at once");
        // One of two gone: its note ends where its own step's gate does, or there when that is past.
        let out = played(&[], steps, &[note(60, 0.0, 0.3), note(67, 0.0, 2.0)], 1.0);
        assert_eq!((out[0].pitch, times(&out[..1])[0]), (60, (0, 300)));
        assert_eq!((out[1].pitch, times(&out)[1]), (67, (500, 150)), "the tie goes on with a key there is");
    }

    #[test]
    fn live_keys_start_it_as_they_are_heard_and_stopped_it_starts_with_them() {
        // Pressed on what was heard at beat 1, a sixteenth and a bit behind the song.
        let mut p = Played::new(&[], Pattern::even());
        p.behind = 0.3;
        let offs = [NoteOn::off(60), NoteOn::off(64)];
        for b in 0..1000 {
            let at = 1.3 + (b * 60) as f64 * BPS;
            let keys = [NoteOn { beat: at, ..NoteOn::held(60, 0.8) }, NoteOn { beat: at, ..NoteOn::held(64, 0.8) }];
            p.block(at, 60, if b == 0 { &keys } else if b == 400 { &offs } else { &[] });
        }
        assert_eq!(times(&p.out)[0].0, 1300, "at once");
        assert_eq!(p.out[1].beat, 1.5, "then on the grid");
        assert!(p.out.last().unwrap().end <= 1.3 + 400.0 * 60.0 * BPS + 1e-9, "and ends with the keys");
        // Stopped: from the key, wherever the clock is.
        let mut p = Played::new(&[(arp::SWING, 100.0)], Pattern::even());
        p.playing = false;
        for b in 0..600 {
            let at = 7.123 + (b * 60) as f64 * BPS;
            let key = [NoteOn { beat: at, ..NoteOn::held(60, 0.8) }];
            p.block(at, 60, if b == 10 { &key } else { &[] });
        }
        let first = 7.123 + 600.0 * BPS;
        let after: Vec<i64> = p.out.iter().map(|n| ((n.beat - first) * 1000.0).round() as i64).collect();
        assert_eq!(after[..4], [0, 333, 500, 833]);
        // A key tapped within one block is heard.
        let mut p = Played::new(&[], Pattern::even());
        p.playing = false;
        p.block(0.0, 64, &[NoteOn { beat: 0.0, ..NoteOn::held(60, 0.8) }, NoteOn::off(60)]);
        p.block(64.0 * BPS, 64, &[]);
        assert_eq!(p.out.len(), 1);
    }

    #[test]
    fn a_key_held_plays_on_as_the_song_goes_round_its_loop() {
        let mut p = Played::new(&[], Pattern::even());
        let key = [NoteOn { beat: 0.0, ..NoteOn::held(60, 0.8) }];
        // Two beats round and round, a clip's note in it too.
        for lap in 0..3 {
            if lap > 0 {
                p.fx.release_timed();
                p.out.clear();
            }
            for b in 0..800 {
                let at = (b * 60) as f64 * BPS;
                let mut input = if lap == 0 && b == 0 { key.to_vec() } else { Vec::new() };
                input.extend([note(67, 1.0, 2.0)].iter().filter(|n| n.beat >= at && n.beat < at + 60.0 * BPS));
                p.block(at, 60, &input);
            }
            assert_eq!(pitches(&p.out), [60, 60, 60, 60, 60, 67, 60, 67], "lap {lap}");
            assert_eq!(times(&p.out).iter().map(|t| t.0).collect::<Vec<_>>(), (0..8).map(|i| i * 250).collect::<Vec<_>>());
        }
        // Counted in: what was held through it starts with the song.
        let mut p = Played::new(&[], Pattern::even());
        p.playing = false;
        p.block(5.0, 60, &key);
        p.playing = true;
        for b in 0..200 {
            p.block(8.0 + (b * 60) as f64 * BPS, 60, &[]);
        }
        assert_eq!(times(&p.out)[1..3], [(8000, 150), (8250, 150)]);
        assert_eq!(p.out[0].end, 8.0, "what the count-in's clock had sounding ends with that");
    }

    #[test]
    fn the_editors_view_is_where_it_is() {
        let mut p = Played::new(&[], Pattern::even());
        assert!(p.fx.arpeggio().is_none());
        p.clip(&chord(1.0, 3.0), 0.0, 2.6, 64);
        let view = p.fx.arpeggio().expect("it plays");
        assert_eq!(view.keys().map(|k| k.pitch).collect::<Vec<_>>(), [60, 64, 67]);
        assert!((view.place - 6.4).abs() < 0.02, "{}", view.place);
        // Drawn from it, what it plays.
        let settings = Settings::read(&p.params);
        let (keys, steps) = (view.keys().collect::<Vec<_>>(), Pattern::even());
        let score = Line::new(&settings, &steps, &keys, view.seed);
        let mut drawn = Vec::new();
        (0..7).for_each(|k| score.notes(k, |pitch, _, _| drawn.push(pitch)));
        assert_eq!(drawn, pitches(&p.out));
    }
}
