//! The Strum: the notes of a chord one after the other, as a hand goes over strings.
//!
//! What is a chord it can tell of a clip's notes before they play, so those start (or, where the
//! last string is to fall on the beat, end) just where they are written. Keys come one by one and are
//! nobody's yet: the first waits for as long as others may still belong to it, and then the hand
//! goes over all of them in order. Going at once would be sooner, but the first key down is as often
//! as not the wrong end of the chord.

use super::dsp::{Context, NoteBuffer, NoteEffect, NoteOn, Score, scrambled, white};
use super::note_fx::Played;
use crate::model::strum::{Hand, Stroke};

/// The most notes of one chord.
const MOST: usize = 128;

/// A note that waits for the rest of its chord, and when its key was let go meanwhile.
#[derive(Clone, Copy)]
struct Caught {
    note: NoteOn,
    let_go: Option<f64>,
}

pub struct Strum {
    played: Played,
    /// The chord coming together of keys, and the one of notes known beforehand.
    keys: Vec<Caught>,
    clip: Vec<Caught>,
    /// Room for one that is recalled.
    past: Vec<Caught>,
    strokes: Vec<Stroke>,
    /// How long after each key was struck the last note of its chord is, in beats.
    last: [f64; 128],
    /// Whether the hand is up, with no bar to tell by: the song is stopped.
    turned: bool,
}

impl Default for Strum {
    fn default() -> Self {
        let room = || Vec::with_capacity(MOST);
        Self { played: Played::default(), keys: room(), clip: room(), past: room(), strokes: Vec::with_capacity(MOST), last: [0.0; 128], turned: false }
    }
}

/// The note the `stroke` for `note` plays, in a strum from `first` to `last`, no sooner than `ready`.
fn struck(hand: &Hand, note: &NoteOn, stroke: &Stroke, first: f64, last: f64, ready: f64) -> NoteOn {
    // With no time to spread over, each is where it was.
    let beat = if hand.time <= 0.0 { note.beat.max(ready) } else { first + stroke.after };
    let end = if note.end < f64::INFINITY { hand.end(beat, last, note.end, note.end - note.beat) } else { note.end };
    NoteOn { pitch: stroke.pitch, velocity: note.velocity * stroke.level as f32, beat, end, ..*note }
}

impl Strum {
    /// Ends what the key `n` lets go plays, or what a cut cuts.
    fn end(&mut self, ctx: &Context, hand: &Hand, n: &NoteOn) {
        let last = self.last[n.pitch as usize & 127];
        self.played.ends_after(ctx, n, |made| hand.end(made.wait, last, made.held, made.held) - made.held);
    }

    /// The strokes over the chord of `notes`, put in order, no sooner than `ready`, and when the first
    /// and the last of them are; `live` for keys.
    fn strokes(&mut self, ctx: &Context, score: &Score, hand: &Hand, notes: &mut [Caught], live: bool, ready: f64) -> (f64, f64) {
        notes.sort_unstable_by_key(|c| c.note.pitch);
        let mut pitches = [0; MOST];
        for (p, c) in pitches.iter_mut().zip(notes.iter()) {
            *p = c.note.pitch;
        }
        let chord = &pitches[..notes.len()];
        let start = notes.iter().map(|c| c.note.beat).fold(f64::INFINITY, f64::min);
        // A chord played live is where it was heard to fall.
        let at = score.place(if live { start - ctx.behind } else { start });
        let turned = if ctx.playing {
            let written = ctx.swing.written(at);
            let (_, bar, _) = score.bars.bar_at(written);
            hand.turned(written - bar, score.bars.bar_end(written) - bar)
        } else {
            self.turned
        };
        // In no order, but in the same one whenever it plays here: from where it is in the song.
        let mut seed = scrambled((at * 960.0).round() as i64 as u64);
        hand.strokes(chord, turned, || (white(&mut seed) + 1.0) / 2.0, &mut self.strokes);
        let whole = self.strokes.iter().map(|s| s.after).fold(0.0, f64::max);
        // Where there is no time to start before the beat (a key, the song starting on it, or its loop,
        // which would cut off what came before) all of it is later, still a strum.
        let ready = score.round.map(|r| r.1).filter(|end| start >= end - 1e-9).map_or(ready, |end| ready.max(end));
        let first = (if hand.ends_on_beat { start - whole } else { start }).max(ready);
        (first, first + whole)
    }

    /// Goes over the chord of `notes`, now all there, no sooner than `ready`; `live` for keys.
    fn strum(&mut self, ctx: &Context, score: &Score, hand: &Hand, notes: &mut Vec<Caught>, live: bool, ready: f64) {
        let (first, last) = self.strokes(ctx, score, hand, notes, live, ready);
        if self.strokes.len() > 1 {
            self.turned = !self.turned;
        }
        for (i, Caught { note, let_go }) in notes.drain(..).enumerate() {
            self.played.ends(ctx, &note);
            self.last[note.pitch as usize & 127] = last - note.beat;
            for stroke in self.strokes.iter().filter(|s| s.note == i) {
                self.played.play(ctx, &note, struck(hand, &note, stroke, first, last, ready));
            }
            if let Some(beat) = let_go {
                self.end(ctx, hand, &NoteOn { beat, ..NoteOn::off(note.pitch) });
            }
        }
    }
}

impl NoteEffect for Strum {
    fn process_in(&mut self, ctx: &Context, score: &Score, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        let hand = Hand::new(params, ctx.tempo);
        let end = ctx.beat + ctx.len as f64 * ctx.beats_per_sample;
        self.played.heed(score);
        let jump = self.played.follow(ctx);
        let (mut keys, mut clip) = (std::mem::take(&mut self.keys), std::mem::take(&mut self.clip));
        for c in keys.iter_mut().chain(&mut clip) {
            (c.note.beat, c.note.end) = (c.note.beat + jump, c.note.end + jump);
            c.let_go = c.let_go.map(|b| b + jump);
        }
        // Notes that only come as they fall are a chord when they do at one moment: what made them
        // (an arpeggiator) knew them all.
        let within = if hand.rests() { 0.0 } else { hand.within };
        let sure = within.min(score.known);
        let ready = |start: f64, live: bool| match live {
            true => start + within,
            // One that playback starts in the middle of is where it was: what was struck by now sounds
            // at once.
            false if start < ctx.beat - 1e-9 => f64::NEG_INFINITY,
            false => (start + sure - score.known).max(ctx.beat),
        };
        // Where the loop goes round one chord is over: what is past it is the next pass's.
        let turns = score.round.map(|r| r.1 - 1e-9);
        for n in input.as_slice() {
            let n = NoteOn { beat: if n.beat.is_finite() { n.beat } else { ctx.beat }, ..*n };
            if n.is_off() {
                match keys.iter_mut().chain(&mut clip).find(|c| c.note.pitch == n.pitch && c.note.end == f64::INFINITY && c.let_go.is_none()) {
                    Some(c) => c.let_go = Some(n.beat),
                    None => self.end(ctx, &hand, &n),
                }
                continue;
            }
            // A key's, unless what is before this has put it further on, and so knows it beforehand too.
            let live = n.end == f64::INFINITY && n.beat < end;
            let (chord, within) = if live { (&mut keys, within) } else { (&mut clip, sure) };
            if let Some(first) = chord.first().map(|c| c.note.beat)
                && ((n.beat - first).abs() > within + 1e-9 || chord.len() == MOST || turns.is_some_and(|end| first < end && n.beat >= end))
            {
                self.strum(ctx, score, &hand, chord, live, ready(first, live));
            }
            chord.push(Caught { note: n, let_go: None });
        }
        // A chord is all there once whatever could still belong to it has come.
        if let Some(first) = keys.first().map(|c| c.note.beat).filter(|first| first + within < end) {
            self.strum(ctx, score, &hand, &mut keys, true, ready(first, true));
        }
        if let Some(first) = clip.first().map(|c| c.note.beat).filter(|first| first + sure < end + score.known) {
            self.strum(ctx, score, &hand, &mut clip, false, ready(first, false));
        }
        (self.keys, self.clip) = (keys, clip);
        self.played.run(ctx, output);
    }

    /// What was struck at one moment is a chord; one whose notes were a little apart is taken for more.
    fn recall(&mut self, ctx: &Context, score: &Score, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        let hand = Hand::new(params, ctx.tempo);
        let mut chord = std::mem::take(&mut self.past);
        for notes in input.as_slice().chunks(MOST) {
            chord.clear();
            chord.extend(notes.iter().map(|n| Caught { note: *n, let_go: None }));
            let (first, last) = self.strokes(ctx, score, &hand, &mut chord, false, f64::NEG_INFINITY);
            self.strokes.iter().for_each(|s| output.push(struck(&hand, &chord[s.note].note, s, first, last, f64::NEG_INFINITY)));
        }
        self.past = chord;
    }

    fn played(&mut self) -> Option<&mut Played> {
        Some(&mut self.played)
    }

    fn reset(&mut self) {
        self.played.clear();
        self.keys.clear();
        self.clip.clear();
        self.turned = false;
    }

    fn let_go(&mut self, output: &mut NoteBuffer) {
        self.played.let_go(output);
        self.keys.clear();
        self.clip.clear();
    }

    fn lookahead(&self, params: &[f32], tempo: f64) -> f64 {
        Hand::new(params, tempo).ahead()
    }
}

#[cfg(test)]
mod tests {
    use super::super::note_fx::rig::*;
    use super::*;
    use crate::model::strum as s;
    use crate::model::{Bars, Section};

    /// The parameters as they are at first but for `set`.
    fn params(set: &[(usize, f32)]) -> Vec<f32> {
        let mut values: Vec<f32> = s::params().iter().map(|p| p.denormalize(p.value)).collect();
        // Up, 100 ms (a fifth of a beat at 120), every string as loud.
        for (i, v) in [(s::DIRECTION, 0.0), (s::TIME, 100.0), (s::VELOCITY, 0.0)].iter().chain(set) {
            values[*i] = *v;
        }
        values
    }

    /// What the Strum makes of `notes` from the beat `from` on, given as far ahead as it asks, in bars
    /// of `bar` beats.
    fn played(set: &[(usize, f32)], notes: &[NoteOn], bar: u32, from: f64, beats: f64, len: usize) -> Vec<NoteOn> {
        let (params, mut fx) = (params(set), Strum::default());
        let bars = Bars::new(&[Section { start: 0.0, beats_per_bar: bar, swing: 0.0, swing_unit: 0.25, scale: None }]);
        let mut heard = Vec::new();
        let (mut sample, mut given) = (0, from);
        while (sample as f64) * STEP < beats {
            let ctx = context(from + sample as f64 * STEP, len, 0);
            let end = from + (sample + len) as f64 * STEP;
            let known = fx.lookahead(&params, ctx.tempo);
            let (mut input, mut output) = (NoteBuffer::default(), NoteBuffer::default());
            // What playback starts in the middle of comes first, from where it was struck.
            let held = |n: &&NoteOn| sample == 0 && n.end.is_finite() && !n.is_off() && n.beat < from && n.end > from;
            notes.iter().filter(held).for_each(|n| input.push(*n));
            for n in notes {
                let to = if n.end.is_finite() && !n.is_off() { given..end + known } else { ctx.beat..end };
                if to.contains(&n.beat) {
                    // A key is only known to come in its block.
                    input.push(if n.end.is_finite() && !n.is_off() { *n } else { NoteOn { beat: ctx.beat, ..*n } });
                }
            }
            given = end + known;
            fx.process_in(&ctx, &Score { bars: &bars, scales: &[], round: None, lap: 0, known, wanted: 0.0 }, &params, &input, &mut output);
            assert!(output.as_slice().iter().all(|n| n.beat < end + 1e-9));
            heard.extend_from_slice(output.as_slice());
            sample += len;
        }
        heard
    }

    fn chord(beat: f64, length: f64) -> Vec<NoteOn> {
        [64, 60, 67].map(|p| timed(beat, length, p)).to_vec()
    }

    /// Each note's start and pitch, to a ten thousandth of a beat.
    fn starts(heard: &[NoteOn]) -> Vec<(f64, u8)> {
        heard.iter().filter(|n| !n.is_off()).map(|n| ((n.beat * 1e4).round() / 1e4, n.pitch)).collect()
    }

    #[test]
    fn a_chord_starts_where_it_is_written_and_goes_from_string_to_string() {
        let heard = played(&[], &chord(1.0, 1.0), 4, 0.0, 3.0, 64);
        assert_eq!(starts(&heard), [(1.0, 60), (1.1, 64), (1.2, 67)]);
        assert!(heard.iter().all(|n| (n.end - 2.0).abs() < 1e-9), "all end where they were written to");
        // The notes of a chord recorded a little apart are one all the same; one well after is not.
        let loose = [timed(1.0, 1.0, 64), timed(1.02, 1.0, 60), timed(1.05, 1.0, 67), timed(1.4, 1.0, 72)];
        assert_eq!(starts(&played(&[], &loose, 4, 0.0, 3.0, 64)), [(1.0, 60), (1.1, 64), (1.2, 67), (1.4, 72)]);
        // In turn each lasts as long as it did.
        let heard = played(&[(s::RELEASE, 1.0)], &chord(1.0, 1.0), 4, 0.0, 3.0, 64);
        assert!(heard.iter().all(|n| (n.end - n.beat - 1.0).abs() < 1e-9));
        // Shorter than the strum, the last string still sounds for half as long, and they end as one.
        let heard = played(&[], &chord(1.0, 0.1), 4, 0.0, 3.0, 64);
        assert_eq!(starts(&heard).len(), 3);
        assert!(heard.iter().all(|n| (n.end - 1.25).abs() < 1e-9), "{heard:?}");
    }

    #[test]
    fn it_ends_on_the_beat_where_it_is_to() {
        let heard = played(&[(s::BEAT, 1.0), (s::CURVE, 60.0)], &chord(1.0, 1.0), 4, 0.0, 3.0, 64);
        let at = starts(&heard);
        assert_eq!((at[0], at[2]), ((0.8, 60), (1.0, 67)));
        assert!(at[1].0 - at[0].0 > at[2].0 - at[1].0 + 0.05, "speeding up: {at:?}");
        // With the song starting on it there is no time before: the whole strum is later.
        assert_eq!(starts(&played(&[(s::BEAT, 1.0)], &chord(1.0, 1.0), 4, 1.0, 1.0, 64)), [(1.0, 60), (1.1, 64), (1.2, 67)]);
    }

    #[test]
    fn it_is_the_same_however_the_blocks_fall() {
        let notes: Vec<NoteOn> = (0..12).flat_map(|k| chord(k as f64 * 0.37, 0.3)).collect();
        for set in [&[][..], &[(s::BEAT, 1.0), (s::DIRECTION, 2.0)], &[(s::DIRECTION, 3.0), (s::TUNING, 1.0)]] {
            let bits = |len: usize| played(set, &notes, 4, 0.0, 6.0, len).iter().map(|n| (n.pitch, n.beat.to_bits(), n.end.to_bits(), n.velocity.to_bits())).collect::<Vec<_>>();
            let one = bits(64);
            assert!(one.len() >= 36);
            for len in [1, 17, 63] {
                assert_eq!(bits(len), one, "in blocks of {len}");
            }
        }
    }

    #[test]
    fn by_turns_it_goes_by_the_place_in_the_bar() {
        let up = |at: &[(f64, u8)]| at.windows(3).step_by(3).map(|w| w[0].1 < w[2].1).collect::<Vec<_>>();
        let set = &[(s::DIRECTION, 2.0), (s::TIME, 20.0)];
        // On every beat, then on the eighths between.
        let on = |beats: &[f64]| beats.iter().flat_map(|b| chord(*b, 0.2)).collect::<Vec<_>>();
        let heard = starts(&played(set, &on(&[1.0, 1.5, 2.0, 3.0, 3.5]), 4, 0.0, 5.0, 64));
        assert_eq!(up(&heard), [true, false, true, true, false]);
        // Started in the middle, those after are as they were.
        let heard = starts(&played(set, &on(&[1.0, 1.5, 2.0, 3.0, 3.5]), 4, 1.4, 3.0, 64));
        assert_eq!(up(&heard), [false, true, true, false]);
        // Started right in one, what was struck by then sounds at once and the rest where it was.
        let slow = &[(s::DIRECTION, 2.0), (s::TIME, 100.0)];
        assert_eq!(starts(&played(slow, &on(&[1.5]), 4, 1.62, 1.0, 64)), [(1.5, 67), (1.6, 64), (1.7, 60)]);
        // In bars of three quarters taking turns at each, every bar starts up; and a chord just before
        // the bar is the bar's.
        let set = &[(s::DIRECTION, 2.0), (s::TIME, 20.0), (s::TURNS, 1.0)];
        assert_eq!(up(&starts(&played(set, &on(&[0.0, 1.0, 2.0, 2.98, 4.0, 5.0, 6.0]), 3, 0.0, 7.0, 64))), [true, false, true, true, false, true, true]);
    }

    #[test]
    fn keys_wait_for_the_rest_of_their_chord_and_end_as_they_are_let_go() {
        // Within 12 ms, not in order; held, and let go in another.
        let keys = [down(0.1, 67), down(0.11, 60), down(0.124, 64), up(1.0, 60), up(1.01, 67), up(1.02, 64)];
        let heard = played(&[], &keys, 4, 0.0, 2.0, 16);
        let (on, off): (Vec<NoteOn>, Vec<NoteOn>) = heard.iter().partition(|n| !n.is_off());
        assert_eq!(on.iter().map(|n| n.pitch).collect::<Vec<_>>(), [60, 64, 67]);
        // 30 ms after the first, then a tenth of a beat from one to the next.
        for (n, due) in on.iter().zip([0.16, 0.26, 0.36]) {
            assert!((n.beat - due).abs() < 1e-3, "{on:?}");
        }
        for (n, due) in off.iter().zip([(1.0, 60), (1.01, 67), (1.02, 64)]) {
            assert!((n.beat - due.0).abs() < 1e-3 && n.pitch == due.1, "{off:?}");
        }
        // In turn each ends as much later as it came: 60 was struck a hundredth after the first.
        let heard = played(&[(s::RELEASE, 1.0)], &keys, 4, 0.0, 2.0, 16);
        let off: Vec<(f64, u8)> = heard.iter().filter(|n| n.is_off()).map(|n| (n.beat, n.pitch)).collect();
        assert!(off.iter().zip([(1.05, 60), (1.156, 64), (1.27, 67)]).all(|(a, b)| (a.0 - b.0).abs() < 1.5e-3 && a.1 == b.1), "{off:?}");
        // Let go before it is even begun, the chord is heard, short.
        let keys = [down(0.1, 60), down(0.1, 64), down(0.1, 67), up(0.12, 60), up(0.12, 64), up(0.13, 67)];
        let heard = played(&[], &keys, 4, 0.0, 2.0, 16);
        assert_eq!(starts(&heard).len(), 3);
        assert!(hanging(&heard).is_empty());
    }

    #[test]
    fn a_chord_of_keys_goes_the_way_of_where_it_was_heard() {
        // By turns, on eighths, struck at 1.3 while what is heard is so far behind.
        for (behind, first) in [(0.0, 67), (0.3, 60), (0.8, 67)] {
            let mut fx = Strum::default();
            let mut heard = Vec::new();
            for k in 0..200 {
                let ctx = Context { behind, ..context(1.3 + k as f64 * 64.0 * STEP, 64, 0) };
                let (mut input, mut output) = (NoteBuffer::default(), NoteBuffer::default());
                if k == 0 {
                    [64, 60, 67].iter().for_each(|p| input.push(down(ctx.beat, *p)));
                }
                fx.process(&ctx, &params(&[(s::DIRECTION, 2.0)]), &input, &mut output);
                heard.extend_from_slice(output.as_slice());
            }
            assert_eq!((heard.len(), heard[0].pitch), (3, first), "{behind} behind");
        }
    }

    #[test]
    fn at_rest_every_note_is_as_it_was() {
        let notes = [timed(0.1, 0.5, 60), timed(0.1 + 1e-4, 0.7, 64), timed(0.3, 0.1, 60), down(0.5, 70), up(0.9, 70)];
        let set = &[(s::TIME, 0.0)];
        assert_eq!(Strum::default().lookahead(&params(set), 120.0), 0.0);
        let heard = played(set, &notes, 4, 0.0, 2.0, 64);
        assert_eq!(heard.len(), notes.len());
        for (n, was) in heard.iter().zip(&notes).filter(|(_, was)| was.end.is_finite() && !was.is_off()) {
            assert_eq!((n.pitch, n.beat.to_bits(), n.velocity.to_bits()), (was.pitch, was.beat.to_bits(), was.velocity.to_bits()));
            assert!((n.end - was.end).abs() < 1e-12);
        }
        // A key comes at the start of its block, and doesn't wait.
        assert!(heard[3..].iter().zip([0.5, 0.9]).all(|(n, at)| (n.beat - at).abs() < 65.0 * STEP), "{heard:?}");
    }

    #[test]
    fn strings_end_with_the_key_they_are_of() {
        // A C chord on six strings: C E G C E, the low E left out.
        let keys = [down(0.0, 60), down(0.0, 64), down(0.0, 67), up(1.0, 64), up(1.5, 60), up(1.5, 67)];
        let heard = played(&[(s::TUNING, 1.0)], &keys, 4, 0.0, 2.0, 64);
        assert_eq!(starts(&heard).iter().map(|n| n.1).collect::<Vec<_>>(), [48, 52, 55, 60, 64]);
        assert_eq!(heard.iter().filter(|n| n.is_off() && n.beat < 1.2).map(|n| n.pitch).collect::<Vec<_>>(), [52, 64], "both Es with the E");
        assert!(hanging(&heard).is_empty());
        // One note is no chord: it stays where it is.
        assert_eq!(starts(&played(&[(s::TUNING, 1.0)], &[timed(0.5, 1.0, 76)], 4, 0.0, 1.0, 64)), [(0.5, 76)]);
    }

    #[test]
    fn nothing_hangs_whatever_is_played_and_turned() {
        let mut seed = 7u32;
        let mut random = move || (white(&mut seed) + 1.0) / 2.0;
        for round in 0..80 {
            let mut fx = Strum::default();
            let (mut held, mut notes, mut beat) = (std::collections::BTreeSet::new(), Vec::new(), 0.0);
            for _ in 0..80 {
                beat += random() * random() * 0.2;
                let pitch = 55 + (random() * 9.0) as u8;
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
            notes.extend(held.iter().map(|p| up(beat + 0.05, *p)));
            let mut turned: Vec<Vec<f32>> = (0..40).map(|_| s::params().iter().map(|p| p.denormalize(random() as f32)).collect()).collect();
            turned.iter_mut().for_each(|p| p[s::DIVISION] = p[s::DIVISION].max(2.0));
            let heard = run(&mut fx, |b| turned[(b * 4.0) as usize % turned.len()].clone(), &notes, 0, beat + 6.0, 64);
            assert!(hanging(&heard).is_empty(), "round {round}");
        }
    }
}
