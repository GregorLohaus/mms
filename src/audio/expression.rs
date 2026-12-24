//! Notes' own expression (MPE) in a note effect that plays them again later: what each note's was,
//! as it was played, and a member channel for every note that sounds, so an echo bends and swells as
//! its note did, whatever the finger that played it does by then.

use super::dsp::{Context, Expression, ExpressionBuffer, ExpressionKind, NoteOn};

const KINDS: [ExpressionKind; 4] = [ExpressionKind::Pitch, ExpressionKind::Pressure, ExpressionKind::Timbre, ExpressionKind::Pan];
/// What each of them is where nothing moves it.
const REST: [f32; 4] = [0.0, 0.0, 0.5, 0.0];
/// How many notes' are remembered, the oldest forgotten for one more.
const NOTES: usize = 48;
/// How many moments of each, and how far apart they start, in beats. A longer note's are twice as far
/// apart each time they would run out.
const MOMENTS: usize = 256;
const APART: f64 = 0.01;
/// The member channels, 1 to 15.
const CHANNELS: usize = 15;

/// What a note's expression was from its start on.
#[derive(Clone)]
struct Trace {
    moments: [[f32; 4]; MOMENTS],
    count: usize,
    apart: f64,
    start: f64,
    /// When the note ends: from there on it stays as it was.
    end: f64,
    /// The key it is of, and the channel it came on.
    key: u8,
    channel: u8,
    /// Which note's it is, 0 for none.
    note: u32,
}

impl Trace {
    /// Up to `beat` it is `now`.
    fn record(&mut self, beat: f64, now: [f32; 4]) {
        while self.start + self.count as f64 * self.apart <= beat.min(self.end) {
            if self.count == MOMENTS {
                for i in 0..MOMENTS / 2 {
                    self.moments[i] = self.moments[i * 2];
                }
                (self.count, self.apart) = (MOMENTS / 2, self.apart * 2.0);
                continue;
            }
            self.moments[self.count] = now;
            self.count += 1;
        }
    }

    /// What it was `after` its start.
    fn at(&self, after: f64) -> [f32; 4] {
        let Some(last) = self.count.checked_sub(1) else { return REST };
        let place = (after / self.apart).clamp(0.0, last as f64);
        let (from, part) = (place as usize, place.fract() as f32);
        let (a, b) = (self.moments[from], self.moments[(from + 1).min(last)]);
        std::array::from_fn(|k| a[k] + (b[k] - a[k]) * part)
    }
}

/// What moves a channel's note.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    Nothing,
    /// The channel it came on, as it comes.
    Live(u8),
    /// The note remembered, from this beat on.
    Again(u32, f64),
}

/// A member channel notes go out on.
#[derive(Clone, Copy)]
struct Out {
    source: Source,
    /// Until when its note sounds.
    until: f64,
    /// When it was last given a note, by a count.
    given: u64,
    /// What it was last told.
    told: [f32; 4],
}

/// The expression of a note effect's notes. Only notes on a member channel have any; those are given
/// another channel here, on the way out.
pub struct Expressions {
    /// Where each channel is that notes come on.
    now: [[f32; 4]; CHANNELS + 1],
    traces: Vec<Trace>,
    outs: [Out; CHANNELS],
    given: u64,
    notes: u32,
}

impl Default for Expressions {
    fn default() -> Self {
        let trace = Trace { moments: [REST; MOMENTS], count: 0, apart: APART, start: 0.0, end: 0.0, key: 0, channel: 0, note: 0 };
        let out = Out { source: Source::Nothing, until: f64::NEG_INFINITY, given: 0, told: REST };
        Self { now: [REST; CHANNELS + 1], traces: vec![trace; NOTES], outs: [out; CHANNELS], given: 0, notes: 0 }
    }
}

impl Expressions {
    /// Remembers what `note` does from its start on, until it ends: which note it is, for `again`.
    /// None for an ordinary note.
    pub fn remember(&mut self, note: &NoteOn) -> Option<u32> {
        if note.channel == 0 {
            return None;
        }
        // Struck together on one channel, a chord's are one.
        if let Some(same) = self.traces.iter().find(|t| t.note != 0 && t.channel == note.channel && t.start == note.beat) {
            return Some(same.note);
        }
        self.notes = self.notes % (u32::MAX - 1) + 1;
        let trace = &mut self.traces[self.notes as usize % NOTES];
        (trace.count, trace.apart, trace.start, trace.end) = (0, APART, note.beat, note.end);
        (trace.key, trace.channel, trace.note) = (note.pitch, note.channel.min(CHANNELS as u8), self.notes);
        Some(self.notes)
    }

    /// What `key` holds ends at `beat`, or with `cut` every note of it.
    pub fn end(&mut self, key: u8, beat: f64, cut: bool) {
        for t in self.traces.iter_mut().filter(|t| t.note != 0 && t.key == key && t.end > beat && (cut || t.end == f64::INFINITY)) {
            t.end = beat;
            for out in &mut self.outs {
                match out.source {
                    Source::Live(channel) if channel == t.channel => out.until = out.until.min(beat),
                    Source::Again(note, from) if note == t.note => out.until = out.until.min(beat + from - t.start),
                    _ => {}
                }
            }
        }
    }

    /// The song went round its loop at `beat`, where a clip's notes end.
    pub fn release_timed(&mut self, beat: f64) {
        for t in self.traces.iter_mut().filter(|t| t.end < f64::INFINITY && t.start < beat) {
            t.end = t.end.min(beat);
        }
    }

    /// The channel `note`, played as it comes, goes out on.
    pub fn through(&mut self, note: &NoteOn) -> u8 {
        if note.channel == 0 {
            return 0;
        }
        // The channel's note before no longer moves with it, once it is done.
        let live = Source::Live(note.channel.min(CHANNELS as u8));
        for out in self.outs.iter_mut().filter(|o| o.source == live && o.until <= note.beat) {
            out.source = Source::Nothing;
        }
        self.give(live, note.beat, note.end)
    }

    /// The channel `note`, played again from `beat` until `end`, goes out on.
    pub fn again(&mut self, note: Option<u32>, beat: f64, end: f64) -> u8 {
        note.map_or(0, |n| self.give(Source::Again(n, beat), beat, end))
    }

    /// The channel longest free; with none free, the one of the note longest there. Notes moved by
    /// the same share one.
    fn give(&mut self, source: Source, beat: f64, end: f64) -> u8 {
        if let Some(at) = self.outs.iter().position(|o| o.source == source && o.until > beat) {
            self.outs[at].until = self.outs[at].until.max(end);
            return at as u8 + 1;
        }
        self.given += 1;
        let Some(at) = (0..CHANNELS).min_by_key(|i| (self.outs[*i].until > beat, self.outs[*i].given)) else { return 0 };
        self.outs[at] = Out { source, until: end, given: self.given, told: [f32::NAN; 4] };
        at as u8 + 1
    }

    /// Takes in what a block's notes express, and puts in its place what those going out do.
    pub fn run(&mut self, ctx: &Context, expressions: &mut ExpressionBuffer) {
        let mut everywhere = [None; 4];
        for e in expressions.as_slice() {
            let kind = KINDS.iter().position(|k| *k == e.kind).unwrap_or(0);
            match e.channel as usize {
                0 => everywhere[kind] = Some(e.value),
                c => self.now[c.min(CHANNELS)][kind] = e.value,
            }
        }
        expressions.clear();
        for (kind, value) in KINDS.into_iter().zip(everywhere) {
            if let Some(value) = value {
                expressions.push(Expression { channel: 0, kind, value });
            }
        }
        let next = ctx.beat + ctx.len as f64 * ctx.beats_per_sample;
        for trace in self.traces.iter_mut().filter(|t| t.note != 0 && t.start + t.count as f64 * t.apart <= t.end) {
            trace.record(next, self.now[trace.channel as usize]);
        }
        for (i, out) in self.outs.iter_mut().enumerate() {
            let is = match out.source {
                Source::Nothing => continue,
                Source::Live(channel) => self.now[channel as usize],
                Source::Again(note, from) => match self.traces.iter().find(|t| t.note == note) {
                    Some(trace) => trace.at(ctx.beat - from),
                    // Forgotten: it stays as it is.
                    None if out.told[0].is_nan() => REST,
                    None => continue,
                },
            };
            for (k, kind) in KINDS.into_iter().enumerate() {
                if is[k] != out.told[k] {
                    expressions.push(Expression { channel: i as u8 + 1, kind, value: is[k] });
                }
            }
            out.told = is;
        }
    }

    /// The clock went on `jump` beats from where it was.
    pub fn jump(&mut self, jump: f64) {
        for t in &mut self.traces {
            (t.start, t.end) = (t.start + jump, t.end + jump);
        }
        for out in &mut self.outs {
            out.until += jump;
            if let Source::Again(_, from) = &mut out.source {
                *from += jump;
            }
        }
    }

    pub fn clear(&mut self) {
        self.traces.iter_mut().for_each(|t| t.note = 0);
        for out in &mut self.outs {
            (out.source, out.until) = (Source::Nothing, f64::NEG_INFINITY);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::dsp::SLICE;
    use super::super::note_fx::rig::*;
    use super::*;

    fn block(all: &mut Expressions, beat: f64, given: &[(u8, ExpressionKind, f32)]) -> Vec<(u8, ExpressionKind, f32)> {
        let mut buffer = ExpressionBuffer::default();
        given.iter().for_each(|(channel, kind, value)| buffer.push(Expression { channel: *channel, kind: *kind, value: *value }));
        all.run(&context(beat, SLICE, 0), &mut buffer);
        buffer.as_slice().iter().map(|e| (e.channel, e.kind, e.value)).collect()
    }

    #[test]
    fn a_long_notes_expression_is_kept_whole_in_as_much_room() {
        // Forty beats of a slow swell, remembered coarser and coarser.
        let mut all = Expressions::default();
        let note = all.remember(&NoteOn { channel: 2, ..timed(0.0, 40.0, 60) });
        let swell = |beat: f64| (beat * 0.3).sin() as f32 * 0.5 + 0.5;
        let step = SLICE as f64 * STEP;
        for b in 0..(41.0 / step) as usize {
            block(&mut all, b as f64 * step, &[(2, ExpressionKind::Pressure, swell(b as f64 * step))]);
        }
        let trace = all.traces.iter().find(|t| Some(t.note) == note).unwrap();
        for beat in [0.0, 0.5, 7.3, 21.9, 39.5] {
            assert!((trace.at(beat)[1] - swell(beat)).abs() < 0.06, "at {beat}: {} against {}", trace.at(beat)[1], swell(beat));
        }
        assert!((trace.at(60.0)[1] - swell(40.0)).abs() < 0.06, "and stays as it was at its end");
    }

    #[test]
    fn notes_have_channels_of_their_own_as_long_as_there_are_any() {
        let mut all = Expressions::default();
        assert_eq!((all.through(&timed(0.0, 1.0, 60)), all.remember(&timed(0.0, 1.0, 60)), all.again(None, 1.0, 2.0)), (0, None, 0), "an ordinary note has none");
        // A chord on one channel is moved as one and stays on one.
        let on = |beat: f64, pitch: u8, channel: u8| NoteOn { channel, ..timed(beat, 1.0, pitch) };
        let chord = [60, 64, 67].map(|p| (all.remember(&on(0.0, p, 5)), all.through(&on(0.0, p, 5))));
        assert!(chord.iter().all(|c| *c == chord[0]), "{chord:?}");
        let echoes = [0, 1, 2].map(|k| all.again(chord[k].0, 0.5, 1.5));
        assert!(echoes.iter().all(|c| *c == echoes[0] && *c != chord[0].1), "{echoes:?}");
        // Each of the next has one that nothing sounding has, until all fifteen do.
        let mut taken = vec![chord[0].1, echoes[0]];
        for from in (1..=14).filter(|c| *c != 5) {
            let channel = all.through(&NoteOn { end: 9.0, ..on(0.6, 70 + from, from) });
            assert!((1..=15).contains(&channel) && !taken.contains(&channel), "{channel} of {taken:?}");
            taken.push(channel);
        }
        assert_eq!(all.through(&on(0.7, 90, 15)), chord[0].1, "then the first given is shared");
        assert_eq!(all.through(&on(1.6, 91, 5)), echoes[0], "and one whose notes are over is free again");
        // What it starts with is told at once, and then only what changes.
        let told = block(&mut all, 1.6, &[(5, ExpressionKind::Timbre, 0.9)]);
        assert!(told.contains(&(echoes[0], ExpressionKind::Timbre, 0.9)) && told.contains(&(echoes[0], ExpressionKind::Pitch, 0.0)), "{told:?}");
        assert!(block(&mut all, 1.7, &[]).is_empty());
    }
}
