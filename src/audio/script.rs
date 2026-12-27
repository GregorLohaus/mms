//! The Script: plays the plan a script made (`script::Plan`). Its parts are note effects one after
//! another and beside one another: mms's own (the Arpeggiator, the Note Echo and so on) as they are,
//! with their parameters set by the script's numbers; those that do something to each note, which
//! keep what they made of it in a `Played`; and generators, which play by where the song is, or from
//! when a key was pressed.

use std::sync::Arc;

use super::draw::Draw;
use super::dsp::{Context, ExpressionBuffer, NoteBuffer, NoteEffect, NoteOn, Processor, Score, create};
use super::note_fx::{Played, SAME, scale_step, snap_to_scale};
use super::render::known_after;
use crate::model::{Device, Param, Uid, arp, humanize, note_echo, strum};
use crate::script::plan::{Act, Generate, Line, MOST_PARTS, Node, PLAIN, Pattern, Plan, Run, order};
use crate::script::value::{At, Song, Value};

/// The most keys a generator is held by at once.
const KEYS: usize = 16;
/// How far into the next note one that slides sounds, in beats.
const SLIDE: f64 = 1.0 / 32.0;
/// How many steps back a note is looked for that still sounds where playback starts.
const BACK: i64 = 64;

/// The script's numbers there: its knobs and where it is.
#[derive(Clone, Copy)]
struct Here<'a> {
    ctx: &'a Context,
    score: &'a Score<'a>,
    knobs: &'a [f32],
}

impl<'a> Here<'a> {
    /// Where what is heard at `beat` is written: in the song, or stopped on the clock there is.
    fn place(&self, beat: f64) -> f64 {
        if self.ctx.playing { self.ctx.swing.written(self.score.place(beat)) } else { beat }
    }

    fn song(&self) -> Song<'a> {
        Song { bars: self.score.bars, tempo: self.ctx.tempo }
    }

    fn at(&self, place: f64, note: &NoteOn, draw: Draw) -> At<'a> {
        At { knobs: self.knobs, song: self.song(), place, drawn: place, pitch: note.pitch, velocity: note.velocity as f64, draw, heard: &[], turns: &[], played: Default::default() }
    }

    fn of(&self, note: &NoteOn, draw: Draw) -> At<'a> {
        let beat = if note.beat.is_finite() { note.beat } else { self.ctx.beat };
        self.at(self.place(beat), note, draw)
    }
}

/// One of mms's own note effects, and what sets its parameters: which, to what, and how far each goes.
struct Own {
    fx: Box<dyn NoteEffect>,
    params: Vec<f32>,
    sets: Vec<(usize, Value, f64, [f32; 2])>,
    /// Whether it gives its notes as early as they are wanted.
    ahead: bool,
}

impl Own {
    /// `name` with `fixed` parameters, and `moving` ones, each so many times its number.
    fn new(name: &str, fixed: &[(usize, f32)], moving: &[(usize, &Value, f64)]) -> Self {
        let device = Device::create(name, Uid(0)).expect("one of mms's own");
        let Some(Processor::NoteEffect(mut fx)) = create(name, 0.0) else { unreachable!("a note effect") };
        // An arpeggio's own steps are all alike.
        fx.follow(None);
        let ahead = fx.gives_ahead();
        let limits = |p: &Param| [p.min, p.max];
        let mut params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        fixed.iter().for_each(|(i, v)| params[*i] = v.clamp(device.params[*i].min, device.params[*i].max));
        Self { fx, params, sets: moving.iter().map(|(i, v, times)| (*i, (*v).clone(), *times, limits(&device.params[*i]))).collect(), ahead }
    }

    fn set(&mut self, here: &Here) {
        let at = here.of(&NoteOn { beat: here.ctx.beat, ..NoteOn::held(60, PLAIN as f32) }, Draw::new(0));
        for (param, value, times, [min, max]) in &self.sets {
            self.params[*param] = ((value.at(&at) * times) as f32).clamp(*min, *max);
        }
    }
}

/// Something done to each note, and what it made of those that still sound.
struct Each {
    act: Act,
    draw: Draw,
    played: Played,
}

/// Leaves the notes as they are, holding those given ahead back until they are due.
const AS_IT_IS: Act = Act::Transpose(0);

impl Each {
    fn new(act: Act, nth: usize) -> Self {
        Self { act, draw: Draw::new(nth as u32), played: Played::default() }
    }

    fn run(&mut self, here: &Here, input: &NoteBuffer, output: &mut NoteBuffer) {
        self.played.heed(here.score);
        for n in input.as_slice() {
            if !self.played.ends(here.ctx, n) {
                made(&self.act, self.draw, here, here.score.scale(here.ctx, n), n, |note| self.played.play(here.ctx, n, note));
            }
        }
        self.played.run(here.ctx, output);
    }
}

/// A velocity of `v`, never so soft that it would be the end of a note.
fn loud(v: f64) -> f32 {
    v.clamp(1.0 / 127.0, 1.0) as f32
}

/// Gives `give` what `act` makes of `n`, where the song's scale is `scale`.
fn made(act: &Act, draw: Draw, here: &Here, scale: u16, n: &NoteOn, mut give: impl FnMut(NoteOn)) {
    let at = here.of(n, draw);
    let mut moved = |by: i32| {
        if let Some(pitch) = u8::try_from(n.pitch as i32 + by).ok().filter(|p| *p < 128) {
            give(NoteOn { pitch, ..*n });
        }
    };
    match act {
        Act::Where(is) => {
            if is.is(&at) {
                give(*n);
            }
        }
        Act::Transpose(by) => moved(*by),
        Act::ScaleSteps(steps) => {
            let on = (0..steps.abs()).try_fold(n.pitch, |p, _| scale_step(p, scale, *steps > 0));
            on.into_iter().for_each(|pitch| give(NoteOn { pitch, ..*n }));
        }
        Act::InSongKey(written) => {
            let place = if here.ctx.playing { at.place } else { here.ctx.position };
            let pitch = here.score.scale_at(place).map_or(Some(n.pitch), |song| song.takes(n.pitch, written));
            pitch.into_iter().for_each(|pitch| give(NoteOn { pitch, ..*n }));
        }
        Act::Snap => snap_to_scale(n.pitch, scale, 0).into_iter().for_each(|pitch| give(NoteOn { pitch, ..*n })),
        Act::Harmonize(with) => {
            moved(0);
            with.iter().for_each(|by| moved(*by));
        }
        Act::Velocity(to) => give(NoteOn { velocity: loud(to.at(&at)), ..*n }),
        Act::Length(to) => {
            let beat = if n.beat.is_finite() { n.beat } else { here.ctx.beat };
            give(NoteOn { beat, end: beat + to.beats(&at.song, at.place), ..*n });
        }
        Act::Delay(by) => {
            let (beat, by) = (if n.beat.is_finite() { n.beat } else { here.ctx.beat }, by.beats(&at.song, at.place));
            give(NoteOn { beat: beat + by, end: n.end + by, ..*n });
        }
        Act::Rhythm(rhythm) => {
            // Played live, a little late still falls on its step.
            let k = (at.place / rhythm.step.beats(&at.song, at.place) + 0.25).floor() as i64;
            if let Some(louder) = rhythm.steps.on(k) {
                give(NoteOn { velocity: loud(n.velocity as f64 * louder), ..*n });
            }
        }
    }
}

/// A key a generator is held by.
#[derive(Clone, Copy)]
struct Key {
    pitch: u8,
    velocity: f32,
    channel: u8,
    /// When it was pressed; without a root, the first of those held together.
    struck: f64,
    /// Up to where its steps have been played.
    given: f64,
    /// Infinite while it is down.
    end: f64,
}

/// What a generator plays.
enum Plays {
    Pattern(Pattern),
    Generate(Box<Generate>),
}

/// Plays steps through time.
struct Generator {
    plays: Plays,
    draw: Draw,
    keys: Vec<Key>,
    /// Up to where its steps have been played, and the beat the last block ended at; no number where
    /// it starts anew.
    given: f64,
    next: f64,
    playing: bool,
    /// The song has gone round its loop since.
    looped: bool,
}

/// What steps are counted from: where the first is, as it is written; for one played by keys, which
/// key moves its notes and how hard it was struck; and until when.
struct Count<'a> {
    start: f64,
    held: bool,
    key: Option<&'a Key>,
    until: f64,
}

impl Generator {
    fn new(plays: Plays, nth: usize) -> Self {
        let seed = if let Plays::Generate(g) = &plays { g.seed as u32 } else { 0 };
        Self { plays, draw: Draw::new(seed).of(nth as u32), keys: Vec::with_capacity(KEYS), given: f64::NAN, next: f64::NAN, playing: false, looped: false }
    }

    fn line(&self) -> &Line {
        match &self.plays {
            Plays::Pattern(p) => &p.line,
            Plays::Generate(g) => &g.line,
        }
    }

    fn reset(&mut self) {
        self.keys.clear();
        (self.given, self.looped) = (f64::NAN, false);
    }

    fn release_timed(&mut self) {
        self.keys.retain(|k| k.end.is_infinite());
        self.looped = true;
    }

    /// Takes in the keys pressed and let go of.
    fn press(&mut self, ctx: &Context, input: &NoteBuffer) {
        let alone = self.line().root.is_some();
        for n in input.as_slice() {
            let beat = if n.beat.is_finite() { n.beat } else { ctx.beat };
            for k in self.keys.iter_mut().filter(|k| k.pitch == n.pitch && k.end > beat && n.ends(k.end)) {
                k.end = beat;
            }
            if !n.is_off() && self.keys.len() < KEYS {
                // Without a root all keys held play it once, from the first of them on.
                let (struck, given) = self.keys.iter().find(|k| !alone && k.struck <= beat && k.end > beat).map_or((beat, beat), |k| (k.struck, k.given));
                self.keys.push(Key { pitch: n.pitch, velocity: n.velocity, channel: n.channel, struck, given, end: n.end });
            }
        }
    }

    fn run(&mut self, here: &Here, input: Option<&NoteBuffer>, output: &mut NoteBuffer) {
        let ctx = here.ctx;
        let jump = ctx.beat - self.next;
        let end = ctx.beat + ctx.len as f64 * ctx.beats_per_sample;
        self.next = end;
        if ctx.playing != self.playing {
            // What plays by the clock there is while the song is stopped goes over to the song's.
            self.given = f64::NAN;
            self.keys.iter_mut().for_each(|k| (k.struck, k.given) = (ctx.beat, ctx.beat));
        } else if jump.abs() > ctx.beats_per_sample.max(SAME) {
            for k in &mut self.keys {
                (k.struck, k.given, k.end) = (k.struck + jump, k.given + jump, k.end + jump);
            }
            self.given = if self.looped { self.given + jump } else { f64::NAN };
        }
        (self.playing, self.looped) = (ctx.playing, false);
        if let Some(input) = input {
            self.press(ctx, input);
        }
        let fresh = self.given.is_nan();
        let from = if fresh { ctx.beat } else { self.given };
        let wrap = here.score.round.filter(|_| ctx.playing);
        // Keys are known only so far ahead.
        let ahead = if input.is_some() { here.score.wanted.min(here.score.known) } else { here.score.wanted };
        // What is past the loop's end is the next pass's, which plays it unless it is wanted now.
        let to = if ahead > 0.0 { end + ahead } else { wrap.map_or(end, |(_, e)| end.min(e)) }.max(from);
        self.given = to;
        match self.line().runs {
            Run::WhileHeld => {
                let root = self.line().root.is_some();
                for (i, k) in self.keys.iter().enumerate() {
                    let together = |o: &&Key| !root && o.struck == k.struck;
                    if self.keys[..i].iter().any(|o| together(&o)) {
                        continue;
                    }
                    let until = self.keys.iter().filter(together).map(|o| o.end).fold(k.end, f64::max);
                    let start = if ctx.playing { ctx.swing.written(k.struck) } else { k.struck };
                    // One pressed before playback started goes on from there.
                    let from = if fresh { k.given.max(ctx.beat) } else { k.given };
                    self.steps(here, &Count { start, held: true, key: Some(k), until }, (from, to), k.struck < from && fresh, 0.0, output);
                }
                self.keys.iter_mut().for_each(|k| k.given = k.given.max(to));
                self.keys.retain(|k| k.end > end);
            }
            Run::WithSong if !ctx.playing => {}
            Run::WithSong | Run::Always => {
                let whole = Count { start: 0.0, held: false, key: None, until: f64::INFINITY };
                match wrap {
                    Some((s, e)) if to > e => {
                        self.steps(here, &whole, (from, e), fresh, 0.0, output);
                        self.steps(here, &whole, (from.max(e) - (e - s), to - (e - s)), false, e - s, output);
                    }
                    _ => self.steps(here, &whole, (from, to), fresh, 0.0, output),
                }
            }
        }
    }

    /// Plays the steps that fall from `span.0` up to `span.1`, `later` than that where those are of
    /// the loop's next pass; with `back`, those before that sound on into it too.
    fn steps(&self, here: &Here, count: &Count, span: (f64, f64), back: bool, later: f64, output: &mut NoteBuffer) {
        let (ctx, song) = (here.ctx, here.song());
        let swing = |written: f64| if ctx.playing { ctx.swing.heard(written) } else { written };
        let written = |heard: f64| if ctx.playing { ctx.swing.written(heard) } else { heard };
        let step = self.line().step.beats(&song, written(span.0));
        let k = ((written(span.0) - count.start) / step).floor() as i64 - 1;
        let mut k = if back { k - BACK } else { k }.max(0);
        while output.room() > 0 {
            let place = count.start + k as f64 * step;
            let at = swing(place);
            if at >= span.1 - SAME || at >= count.until - SAME {
                break;
            }
            let before = at < span.0 - SAME;
            if !before || back {
                self.step(here, count, k, place, step, &mut |note: NoteOn| {
                    let (beat, end) = (swing(note.beat), swing(note.end));
                    // Of a step that began before, what sounds on or is still to be struck.
                    if !before || end > span.0 + SAME {
                        output.push(NoteOn { beat: beat + later, end: end + later, ..note });
                    }
                });
            }
            k += 1;
        }
    }

    /// Gives `give` the notes of step `k`, which is at `place`, as they are written.
    fn step(&self, here: &Here, count: &Count, k: i64, place: f64, step: f64, give: &mut dyn FnMut(NoteOn)) {
        let (song, line) = (here.song(), self.line());
        let by = count.key.zip(line.root).map_or(0, |(key, root)| key.pitch as i32 - root as i32);
        let base = count.key.map_or(PLAIN, |k| k.velocity as f64);
        let plain = NoteOn { pitch: 60, velocity: base as f32, beat: place, end: place + step, channel: count.key.map_or(0, |k| k.channel) };
        let velocity = |own: Option<&Value>, at: &At| own.or(line.velocity.as_ref()).map_or(base, |v| v.at(at));
        let moved = |key: u8| u8::try_from(key as i32 + by).ok().filter(|p| *p < 128);
        let sounds = |at: &At| line.gate.at(at).clamp(0.01, 16.0) * step;
        match &self.plays {
            Plays::Pattern(p) => {
                let steps = p.steps.len() as i64;
                let s = &p.steps[k.rem_euclid(steps) as usize];
                let held = (1..steps).take_while(|on| p.steps[(k + on).rem_euclid(steps) as usize].hold).count() as f64 * step;
                let strikes = s.strikes.max(1);
                for pitch in s.keys.iter().filter_map(|key| moved(*key)) {
                    let at = here.at(place, &NoteOn { pitch, ..plain }, self.draw);
                    // A chord plays or doesn't as one.
                    if s.chance.as_ref().is_some_and(|c| !c.is(&At { pitch: 0, ..at })) {
                        return;
                    }
                    let velocity = loud(velocity(s.velocity.as_ref(), &at));
                    for strike in 0..strikes {
                        let (beat, last) = (place + step / strikes as f64 * strike as f64, strike + 1 == strikes);
                        let long = match s.length {
                            Some(span) if last => span.beats(&song, place),
                            _ if last && s.slide => step / strikes as f64 + held + SLIDE,
                            _ if last => sounds(&at) / strikes as f64 + held,
                            _ => sounds(&at) / strikes as f64,
                        };
                        give(NoteOn { pitch, velocity, beat, end: beat + long, ..plain });
                    }
                }
            }
            Plays::Generate(g) => {
                // What repeats is what its first pass was, at the same step of it.
                let k = match &g.repeats {
                    Some(span) => {
                        let long = span.beats(&song, place);
                        let start = if count.held { count.start + ((place - count.start) / long + 1e-6).floor() * long } else { span.around(&song, place).0 };
                        ((place - start) / step).round() as i64
                    }
                    None => k,
                };
                let louder = match &g.rhythm {
                    Some(rhythm) => rhythm.on(k),
                    None => Some(1.0),
                };
                let (Some(louder), Some(pitch)) = (louder, g.notes.key(g.pick(k), here.score.scale(here.ctx, &NoteOn { beat: place, ..plain })).and_then(moved)) else { return };
                let at = At { drawn: k as f64 * step, ..here.at(place, &NoteOn { pitch, ..plain }, self.draw) };
                if g.chance.as_ref().is_none_or(|c| c.is(&at)) {
                    let velocity = loud(velocity(None, &at) * louder);
                    give(NoteOn { pitch, velocity, end: place + sounds(&at), ..plain });
                }
            }
        }
    }
}

/// Puts the notes of several parts together. A pitch keys hold in more than one of them sounds until
/// the last lets go of it.
struct Merge {
    of: Vec<usize>,
    held: [u8; 128],
}

impl Merge {
    fn run(&mut self, units: &[Unit], output: &mut NoteBuffer) {
        let inputs = || self.of.iter().map(|i| units[*i].out.as_slice());
        // Where they don't all fit it is starts that are left out: an end is never.
        let mut ends = inputs().flatten().filter(|n| n.is_off()).count();
        let mut done = [0usize; MOST_PARTS + 1];
        loop {
            // The one that comes first of those next in each, an end before a start.
            let next = inputs().take(done.len()).enumerate().filter_map(|(i, notes)| Some((i, notes.get(done[i])?)));
            let first = next.min_by(|(_, a), (_, b)| a.beat.total_cmp(&b.beat).then(b.is_off().cmp(&a.is_off())));
            let Some((i, n)) = first.map(|(i, n)| (i, *n)) else { return };
            done[i] += 1;
            let held = &mut self.held[n.pitch as usize & 127];
            if n.is_off() {
                ends -= 1;
                if !n.end.is_finite() {
                    *held = held.saturating_sub(1);
                }
                if n.end.is_finite() || *held == 0 {
                    output.push(n);
                }
                continue;
            }
            let same = output.as_mut_slice().iter_mut().rev().find(|o| o.pitch == n.pitch);
            if let Some(same) = same.filter(|o| !o.is_off() && (o.beat - n.beat).abs() < SAME && o.end.is_finite() == n.end.is_finite()) {
                (same.velocity, same.end) = (same.velocity.max(n.velocity), same.end.max(n.end));
                *held += n.end.is_infinite() as u8;
                continue;
            }
            if output.room() < ends + 2 {
                continue;
            }
            if n.end.is_infinite() {
                if *held > 0 {
                    output.push(NoteOn { beat: n.beat, ..NoteOn::off(n.pitch).on_channel(n.channel) });
                }
                *held = held.saturating_add(1);
            }
            output.push(n);
        }
    }
}

enum Part {
    /// What comes into the device.
    Input,
    Merge(Merge),
    Each(usize, Box<Each>),
    Own(usize, Box<Own>),
    Generator(Option<usize>, Box<Generator>),
}

impl Part {
    fn takes(&self) -> &[usize] {
        match self {
            Part::Input => &[],
            Part::Merge(m) => &m.of,
            Part::Each(of, _) | Part::Own(of, _) => std::slice::from_ref(of),
            Part::Generator(of, _) => of.as_slice(),
        }
    }

    /// How much ahead of its own notes it wants those it takes.
    fn lookahead(&self, tempo: f64) -> f64 {
        if let Part::Own(_, own) = self { own.fx.lookahead(&own.params, tempo) } else { 0.0 }
    }

    fn own(&self) -> Option<&Own> {
        if let Part::Own(_, own) = self { Some(own) } else { None }
    }
}

struct Unit {
    part: Part,
    out: Box<NoteBuffer>,
    /// How far past the block its notes are wanted, and how far they are all there.
    wanted: f64,
    known: f64,
}

/// The device: the parts of a script's plan, each after those it takes notes from.
pub struct Script {
    units: Vec<Unit>,
    /// The pitches that sound of what came out for keys.
    sounding: [bool; 128],
    /// What the script before this one left to be ended.
    left: NoteBuffer,
}

impl Script {
    pub fn new(plan: &Plan) -> Self {
        // Only what is heard.
        let mut heard = vec![false; plan.nodes.len()];
        heard[plan.plays] = true;
        for i in (0..plan.nodes.len()).rev() {
            if heard[i] {
                plan.nodes[i].takes().iter().for_each(|from| heard[*from] = true);
            }
        }
        let mut units: Vec<Unit> = Vec::new();
        let mut place = vec![0; plan.nodes.len()];
        let mut add = |part| {
            units.push(Unit { part, out: Box::default(), wanted: 0.0, known: 0.0 });
            units.len() - 1
        };
        for (i, node) in plan.nodes.iter().enumerate().filter(|(i, _)| heard[*i]) {
            let of = |from: &usize| place[*from];
            place[i] = match node {
                Node::Input => add(Part::Input),
                Node::Merge { of: all } => {
                    let held: Vec<usize> = all.iter().map(|from| add(Part::Each(of(from), Box::new(Each::new(AS_IT_IS, i))))).collect();
                    add(Part::Merge(Merge { of: held, held: [0; 128] }))
                }
                Node::Each { of: from, act } => add(Part::Each(of(from), Box::new(Each::new(act.clone(), i)))),
                Node::Pattern(p) => add(Part::Generator(node.takes().first().map(of), Box::new(Generator::new(Plays::Pattern(p.clone()), i)))),
                Node::Generate(g) => add(Part::Generator(node.takes().first().map(of), Box::new(Generator::new(Plays::Generate(Box::new(g.clone())), i)))),
                Node::Arp { of: from, order: way, rate, octaves, gate, swing, hold } => add(Part::Own(
                    of(from),
                    Box::new(Own::new(
                        "Arpeggiator",
                        &[(arp::PATTERN, order(way) as f32), (arp::RATE, rate.index as f32), (arp::FEEL, rate.feel as f32), (arp::HOLD, *hold as u8 as f32), (arp::RESTART, arp::KEYS as f32)],
                        &[(arp::OCTAVES, octaves, 1.0), (arp::GATE, gate, 100.0), (arp::SWING, swing, 100.0)],
                    )),
                )),
                Node::Quantize { of: from, grid, amount } => add(Part::Own(of(from), Box::new(Own::new("Quantize", &[(0, grid.index as f32), (3, grid.feel as f32)], &[(1, amount, 100.0)])))),
                Node::Echo { of: from, every, times, fade, transpose } => add(Part::Own(
                    of(from),
                    Box::new(Own::new(
                        "Note Echo",
                        &[(note_echo::SYNC, 1.0), (note_echo::DIVISION, every.index as f32), (note_echo::FEEL, every.feel as f32), (note_echo::TRANSPOSE, *transpose as f32)],
                        &[(note_echo::REPEATS, times, 1.0), (note_echo::VELOCITY, fade, 100.0)],
                    )),
                )),
                Node::Strum { of: from, time, down } => add(Part::Own(of(from), Box::new(Own::new("Strum", &[(strum::DIRECTION, *down as u8 as f32)], &[(strum::TIME, time, 1.0)])))),
                Node::Humanize { of: from, timing, velocity, seed } => add(Part::Own(of(from), Box::new(Own::new("Humanize", &[(humanize::SEED, *seed as f32)], &[(humanize::TIMING, timing, 1.0), (humanize::VELOCITY, velocity, 100.0)])))),
            };
        }
        // What comes out does when it is due, though the part it is of may have it sooner for another.
        add(Part::Each(place[plan.plays], Box::new(Each::new(AS_IT_IS, 0))));
        Self { units, sounding: [false; 128], left: NoteBuffer::default() }
    }

    /// How far ahead each part's notes are wanted, where those that come out are `wanted` ahead.
    fn wanted(units: &[Unit], tempo: f64, wanted: f64) -> [f64; 3 * MOST_PARTS] {
        let mut all = [0f64; 3 * MOST_PARTS];
        let last = units.len() - 1;
        all[last] = wanted;
        for (i, unit) in units.iter().enumerate().rev() {
            // An arpeggio makes its notes as they fall, whatever is wanted of it.
            let on = unit.part.own().map_or(all[i], |own| if own.ahead { all[i] } else { 0.0 });
            let more = on + unit.part.lookahead(tempo);
            for from in unit.part.takes() {
                all[*from] = all[*from].max(more);
            }
        }
        all
    }

    fn all(&mut self, mut act: impl FnMut(&mut Part)) {
        self.units.iter_mut().for_each(|u| act(&mut u.part));
    }
}

impl NoteEffect for Script {
    fn process_in(&mut self, ctx: &Context, score: &Score, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        self.left.as_slice().iter().for_each(|n| output.push(NoteOn { beat: ctx.beat, ..*n }));
        self.left.clear();
        let wanted = Self::wanted(&self.units, ctx.tempo, score.wanted);
        for (i, wanted) in wanted.into_iter().enumerate().take(self.units.len()) {
            let (before, rest) = self.units.split_at_mut(i);
            let unit = &mut rest[0];
            unit.wanted = wanted;
            let known = unit.part.takes().iter().map(|from| before[*from].known).fold(f64::INFINITY, f64::min);
            let score = Score { known: if known.is_finite() { known } else { score.known }, wanted: unit.wanted, ..*score };
            let here = Here { ctx, score: &score, knobs: params };
            unit.out.clear();
            unit.known = score.known.min(unit.wanted);
            match &mut unit.part {
                Part::Input => {
                    input.as_slice().iter().for_each(|n| unit.out.push(*n));
                    unit.known = score.known;
                }
                Part::Merge(m) => m.run(before, &mut unit.out),
                Part::Each(of, each) => each.run(&here, &before[*of].out, &mut unit.out),
                Part::Own(of, own) => {
                    own.set(&here);
                    unit.known = known_after(own.fx.as_mut(), &own.params, ctx.tempo, score.known, unit.wanted);
                    own.fx.process_in(ctx, &score, &own.params, &before[*of].out, &mut unit.out);
                }
                Part::Generator(of, g) => {
                    g.run(&here, of.map(|of| &*before[of].out), &mut unit.out);
                    unit.known = if of.is_some() { unit.known } else { unit.wanted };
                }
            }
        }
        for n in self.units.last().expect("one at least").out.as_slice() {
            if n.end.is_infinite() || n.is_off() && !n.end.is_finite() {
                self.sounding[n.pitch as usize & 127] = !n.is_off();
            }
            output.push(*n);
        }
    }

    fn express(&mut self, ctx: &Context, expressions: &mut ExpressionBuffer) {
        self.all(|part| {
            if let Part::Own(_, own) = part {
                own.fx.express(ctx, expressions);
            }
        });
    }

    fn lookahead(&self, _params: &[f32], tempo: f64) -> f64 {
        let ahead = Self::wanted(&self.units, tempo, 0.0);
        self.units.iter().position(|u| matches!(u.part, Part::Input)).map_or(0.0, |i| ahead[i])
    }

    fn gives_ahead(&mut self) -> bool {
        self.units.iter().filter_map(|u| u.part.own()).all(|own| own.ahead)
    }

    fn looks_back(&self, _params: &[f32]) -> bool {
        self.units.iter().filter_map(|u| u.part.own()).any(|own| own.fx.looks_back(&own.params))
    }

    fn recall(&mut self, ctx: &Context, score: &Score, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        let here = Here { ctx, score, knobs: params };
        for i in 0..self.units.len() {
            let (before, rest) = self.units.split_at_mut(i);
            let Unit { part, out, .. } = &mut rest[0];
            out.clear();
            match part {
                Part::Input => input.as_slice().iter().for_each(|n| out.push(*n)),
                Part::Merge(m) => m.of.iter().flat_map(|of| before[*of].out.as_slice()).for_each(|n| out.push(*n)),
                Part::Each(of, each) => before[*of].out.as_slice().iter().for_each(|n| made(&each.act, each.draw, &here, ctx.scale, n, |n| out.push(n))),
                Part::Own(of, own) => {
                    own.set(&here);
                    own.fx.recall(ctx, score, &own.params, &before[*of].out, out);
                }
                Part::Generator(..) => {}
            }
        }
        self.units.last().expect("one at least").out.as_slice().iter().for_each(|n| output.push(*n));
    }

    fn recalled(&mut self, goes_on: bool) {
        self.all(|part| {
            if let Part::Own(_, own) = part {
                own.fx.recalled(goes_on);
            }
        });
    }

    fn reset(&mut self) {
        self.all(|part| match part {
            Part::Input => {}
            Part::Merge(m) => m.held = [0; 128],
            Part::Each(_, each) => each.played.clear(),
            Part::Own(_, own) => own.fx.reset(),
            Part::Generator(_, g) => g.reset(),
        });
        self.sounding = [false; 128];
        self.left.clear();
    }

    fn release_timed(&mut self) {
        self.all(|part| match part {
            Part::Input | Part::Merge(_) => {}
            Part::Each(_, each) => each.played.release_timed(),
            Part::Own(_, own) => own.fx.release_timed(),
            Part::Generator(_, g) => g.release_timed(),
        });
    }

    fn let_go(&mut self, output: &mut NoteBuffer) {
        self.left.as_slice().iter().for_each(|n| output.push(*n));
        for (pitch, _) in self.sounding.iter().enumerate().filter(|(_, on)| **on) {
            output.push(NoteOn::off(pitch as u8));
        }
        self.reset();
    }

    fn take_over(&mut self, before: &mut dyn NoteEffect) {
        before.let_go(&mut self.left);
    }

    fn arpeggio(&self) -> Option<super::arp::View> {
        self.units.iter().filter_map(|u| u.part.own()).find_map(|own| own.fx.arpeggio())
    }
}

/// The processor of a Script device that plays `script`.
pub fn processor(script: &Arc<str>) -> Processor {
    let made = crate::script::Language::Notes.make(script);
    let nothing = Plan::nothing();
    Processor::NoteEffect(Box::new(Script::new(made.as_ref().as_ref().ok().and_then(|said| said.notes()).unwrap_or(&nothing))))
}
