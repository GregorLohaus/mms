//! The Note Echo: a delay made of notes. What each echo is follows from the note played and how many
//! went before it (`model::note_echo`). They are struck one at a time, each when it is due: a knob
//! turned moves those still to come, a note has as many as it likes without filling anything, and
//! once its key is let go of what is left knows how long to be.

use super::dsp::{Context, ExpressionBuffer, NoteBuffer, NoteEffect, NoteOn, Score};
use super::expression::Expressions;
use super::note_fx::{Played, SAME, steps_on};
use crate::model::Groove;
use crate::model::note_echo::Settings;

/// The most notes that have echoes to come. For one more, the one whose have gone round most gives up
/// the rest of its own.
const NOTES: usize = 128;

/// A note with echoes to come.
#[derive(Clone, Copy)]
struct Echoing {
    note: NoteOn,
    /// Where it ends; infinite while its key is held.
    end: f64,
    /// Which echo comes next, when, and when the one before it was struck (or the note itself).
    nth: usize,
    next: f64,
    last: f64,
    /// Its expression as it was played (see `Expressions::remember`).
    expression: Option<u32>,
}

/// What decides when echoes come: where it changes, those to come are timed anew.
#[derive(Clone, Copy, PartialEq)]
struct Timing {
    settings: Settings,
    /// The swing a note value is heard in, none for a time in milliseconds.
    swing: Groove,
    playing: bool,
    tempo: f64,
}

impl Timing {
    fn new(settings: Settings, ctx: &Context) -> Self {
        Self { settings, swing: if settings.beats.is_some() { ctx.swing } else { Groove::default() }, playing: ctx.playing, tempo: ctx.tempo }
    }

    /// The swing the echoes of a note from `start` are in: the song's, or while that is stopped as if
    /// the note were on its beat.
    fn groove(&self, start: f64) -> Groove {
        if self.playing { self.swing } else { Groove { origin: start, ..self.swing } }
    }

    /// When the next echo of `e` comes; none when it has no more.
    fn next(&self, e: &Echoing) -> Option<f64> {
        let gap = self.settings.gap(e.nth, e.note.velocity, self.tempo)?;
        Some(steps_on(e.last, gap, &self.groove(e.note.beat)))
    }

    /// Where echo `nth`, struck at `at`, of a note from `start` to `end` ends.
    fn end(&self, nth: usize, at: f64, start: f64, end: f64) -> f64 {
        if nth == 0 || end == f64::INFINITY {
            return end;
        }
        let groove = self.groove(start);
        steps_on(at, self.settings.length(nth, groove.written(end) - groove.written(start)), &groove)
    }
}

pub struct NoteEcho {
    played: Played,
    echoing: Vec<Echoing>,
    timing: Option<Timing>,
    expressions: Expressions,
}

impl Default for NoteEcho {
    fn default() -> Self {
        Self { played: Played::default(), echoing: Vec::with_capacity(NOTES), timing: None, expressions: Expressions::default() }
    }
}

impl NoteEcho {
    /// Strikes the echoes due before `to`, in the order they fall, in the scale there is there.
    fn echo(&mut self, ctx: &Context, score: &Score, params: &[f32], timing: &Timing, to: f64) {
        while let Some(i) = (0..self.echoing.len()).filter(|i| self.echoing[*i].next < to).min_by(|a, b| self.echoing[*a].next.total_cmp(&self.echoing[*b].next)) {
            let e = self.echoing[i];
            // A time turned down may have it due by now.
            let at = e.next.max(ctx.beat);
            let settings = Settings::read(params, score.scale(ctx, &NoteOn { beat: at, ..e.note }));
            let (pitch, velocity) = (settings.pitch(e.nth, e.note.pitch), settings.velocity(e.nth, e.note.velocity));
            let echo = NoteOn { pitch, velocity, beat: at, end: timing.end(e.nth, at, e.note.beat, e.end), channel: 0 };
            if self.played.make_room(&echo, settings.most, e.nth) {
                let channel = self.expressions.again(e.expression, at, echo.end);
                self.played.play_nth(ctx, &e.note, echo.on_channel(channel), e.nth);
            }
            let e = &mut self.echoing[i];
            (e.last, e.nth) = (at, e.nth + 1);
            match timing.next(e) {
                Some(next) => e.next = next,
                None => {
                    self.echoing.swap_remove(i);
                }
            }
        }
    }
}

impl NoteEffect for NoteEcho {
    fn process_in(&mut self, ctx: &Context, score: &Score, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        self.played.heed(score);
        let jump = self.played.follow(ctx);
        if jump != 0.0 {
            for e in &mut self.echoing {
                (e.note.beat, e.end, e.last, e.next) = (e.note.beat + jump, e.end + jump, e.last + jump, e.next + jump);
            }
            self.expressions.jump(jump);
        }
        let timing = Timing::new(Settings::read(params, ctx.scale), ctx);
        if self.timing.replace(timing).is_some_and(|was| was != timing) {
            self.echoing.retain_mut(|e| timing.next(e).map(|next| e.next = next).is_some());
        }
        for n in input.as_slice() {
            // Ahead of the block where that is wanted, before it where playback starts in its middle.
            let now = if n.beat.is_finite() { n.beat } else { ctx.beat };
            self.echo(ctx, score, params, &timing, now);
            // Let go of, or struck again without having been, or cut short.
            let (held, cut) = (n.end == f64::INFINITY || n.is_off() && n.end == f64::NEG_INFINITY, n.is_off() && n.end.is_finite());
            if held || cut {
                for e in self.echoing.iter_mut().filter(|e| e.note.pitch == n.pitch && (e.end == f64::INFINITY || cut && e.end > now)) {
                    e.end = now;
                }
                self.expressions.end(n.pitch, now, cut);
            }
            if self.played.ends_after(ctx, n, |made| timing.end(made.nth, now - made.held + made.wait, now - made.held, now) - now) {
                continue;
            }
            let note = NoteOn { beat: now, ..*n };
            let expression = self.expressions.remember(&note);
            if timing.settings.through {
                let channel = self.expressions.through(&note);
                self.played.play(ctx, n, note.on_channel(channel));
            }
            let mut e = Echoing { note, end: n.end, nth: 1, next: 0.0, last: now, expression };
            let mut next = timing.next(&e);
            // Those that would have come before playback started don't.
            while let Some(gone) = next.filter(|next| *next < ctx.beat - SAME) {
                (e.last, e.nth) = (gone, e.nth + 1);
                next = timing.next(&e);
            }
            if let Some(next) = next {
                if self.echoing.len() == NOTES
                    && let Some(i) = (0..NOTES).max_by_key(|i| self.echoing[*i].nth)
                {
                    self.echoing.swap_remove(i);
                }
                self.echoing.push(Echoing { next, ..e });
            }
        }
        self.echo(ctx, score, params, &timing, ctx.beat + ctx.len as f64 * ctx.beats_per_sample + score.wanted);
        self.played.run(ctx, output);
    }

    /// Of what was played before playback starts no echoes come, only the notes let through.
    fn recall(&mut self, ctx: &Context, _score: &Score, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        if Settings::read(params, ctx.scale).through {
            input.as_slice().iter().for_each(|n| output.push(*n));
        }
    }

    fn express(&mut self, ctx: &Context, expressions: &mut ExpressionBuffer) {
        self.expressions.run(ctx, expressions);
    }

    fn played(&mut self) -> Option<&mut Played> {
        Some(&mut self.played)
    }

    /// What a clip's notes have still to come goes round the loop too, as long as they sounded.
    fn release_timed(&mut self) {
        self.played.release_timed();
        let passed = self.played.passed();
        // Not those already given for the next time round.
        for e in self.echoing.iter_mut().filter(|e| e.end < f64::INFINITY && e.note.beat < passed) {
            e.end = e.end.min(passed);
        }
        self.expressions.release_timed(passed);
    }

    fn let_go(&mut self, output: &mut NoteBuffer) {
        self.played.let_go(output);
        self.reset();
    }

    fn reset(&mut self) {
        self.played.clear();
        self.echoing.clear();
        self.expressions.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::super::dsp::{Expression, ExpressionKind, SLICE};
    use super::super::note_fx::rig::*;
    use super::*;
    use crate::model::note_echo::*;

    /// Its parameters with `edits`, everything else as it comes.
    fn set(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut all: Vec<f32> = params().iter().map(|p| p.denormalize(p.value)).collect();
        for (i, v) in edits {
            all[*i] = *v;
        }
        all
    }

    fn near(beat: f64) -> f64 {
        (beat * 1e4).round() / 1e4
    }

    /// When each note that comes out starts, and its pitch.
    fn starts(heard: &[NoteOn]) -> Vec<(f64, u8)> {
        heard.iter().filter(|n| !n.is_off()).map(|n| (near(n.beat), n.pitch)).collect()
    }

    fn ends(heard: &[NoteOn]) -> Vec<(f64, u8)> {
        heard.iter().filter(|n| n.is_off()).map(|n| (near(n.beat), n.pitch)).collect()
    }

    /// Blocks of `fx` from `from` on until `to`, in `swing`, with what `notes` starts in each.
    fn play(fx: &mut NoteEcho, params: &[f32], notes: &[NoteOn], from: f64, to: f64, swing: Groove) -> Vec<NoteOn> {
        let mut heard = Vec::new();
        let blocks = ((to - from) / (SLICE as f64 * STEP)).round() as usize;
        for b in 0..blocks {
            let ctx = Context { swing, ..context(from + (b * SLICE) as f64 * STEP, SLICE, 0) };
            let end = ctx.beat + SLICE as f64 * STEP;
            let (mut input, mut output) = (NoteBuffer::default(), NoteBuffer::default());
            notes.iter().filter(|n| (ctx.beat..end).contains(&n.beat)).for_each(|n| input.push(*n));
            fx.process(&ctx, params, &input, &mut output);
            heard.extend_from_slice(output.as_slice());
        }
        heard
    }

    #[test]
    fn a_clips_note_echoes_on_past_its_end_each_softer_as_long_and_on_its_beat() {
        let heard = run(&mut NoteEcho::default(), |_| set(&[]), &[timed(0.25, 0.2, 60)], 0, 4.0, 64);
        assert_eq!(starts(&heard), [(0.25, 60), (0.75, 60), (1.25, 60), (1.75, 60), (2.25, 60)]);
        assert!(heard.iter().all(|n| (n.end - n.beat - 0.2).abs() < 1e-9), "{heard:?}");
        assert!(heard.windows(2).all(|w| (w[1].velocity / w[0].velocity - 0.7).abs() < 1e-5));
        // Without the note itself, each climbing a fifth, half as long as the one before.
        let own = set(&[(THROUGH, 0.0), (TRANSPOSE, 7.0), (LENGTH, 50.0), (REPEATS, 3.0)]);
        let heard = run(&mut NoteEcho::default(), |_| own.clone(), &[timed(0.25, 0.2, 60)], 0, 4.0, 64);
        assert_eq!(starts(&heard), [(0.75, 67), (1.25, 74), (1.75, 81)]);
        assert_eq!(heard.iter().map(|n| near(n.end - n.beat)).collect::<Vec<_>>(), [0.1, 0.05, 0.025]);
    }

    #[test]
    fn echoes_of_a_swung_note_swing_and_free_ones_do_not() {
        // Sixteenths at a triplet's feel: a note on the beat echoes on the swung ones after it.
        let swing = Groove { origin: 0.0, unit: 0.25, amount: 1.0 };
        let sixteenths = set(&[(DIVISION, 4.0)]);
        let heard = play(&mut NoteEcho::default(), &sixteenths, &[timed(0.0, 0.1, 60)], 0.0, 2.0, swing);
        assert_eq!(heard.iter().map(|n| near(n.beat)).collect::<Vec<_>>(), [0.0, 0.3333, 0.5, 0.8333, 1.0]);
        // 125 ms at 120 is a sixteenth too, but by the clock.
        let free = set(&[(SYNC, 0.0), (TIME, 125.0)]);
        let heard = play(&mut NoteEcho::default(), &free, &[timed(0.0, 0.1, 60)], 0.0, 2.0, swing);
        assert_eq!(heard.iter().map(|n| near(n.beat)).collect::<Vec<_>>(), [0.0, 0.25, 0.5, 0.75, 1.0]);
    }

    #[test]
    fn a_held_keys_echoes_start_while_it_is_held_and_end_as_much_later() {
        let octaves = set(&[(TRANSPOSE, 12.0), (RANGE, 8.0), (REPEATS, 3.0)]);
        let heard = run(&mut NoteEcho::default(), |_| octaves.clone(), &[down(0.1, 48), up(0.8, 48)], 0, 4.0, 64);
        assert_eq!(starts(&heard), [(0.1, 48), (0.6, 60), (1.1, 72), (1.6, 84)]);
        // The first was held as it started, so it is let go; the later ones knew their ends.
        assert_eq!(ends(&heard), [(0.8, 48), (1.3, 60)]);
        assert_eq!(heard.iter().filter(|n| n.pitch > 60).map(|n| near(n.end)).collect::<Vec<_>>(), [1.8, 2.3]);
        assert!(hanging(&heard).is_empty());
        // Twice as long each: the one started while it was held is, too.
        let longer = set(&[(TRANSPOSE, 12.0), (LENGTH, 200.0), (REPEATS, 2.0)]);
        let heard = run(&mut NoteEcho::default(), |_| longer.clone(), &[down(0.1, 48), up(0.8, 48)], 0, 6.0, 64);
        assert_eq!(ends(&heard), [(0.8, 48), (2.0, 60)]);
        assert_eq!(near(heard.iter().find(|n| n.pitch == 72).unwrap().end), 3.9);
        // On its own pitch it is struck again, and ends with the last echo that was struck while held.
        let heard = run(&mut NoteEcho::default(), |_| set(&[]), &[down(0.0, 48), up(1.1, 48)], 0, 6.0, 64);
        assert!(hanging(&heard).is_empty());
        assert_eq!(starts(&heard), [(0.0, 48), (0.5, 48), (1.0, 48), (1.5, 48), (2.0, 48)]);
        assert_eq!(ends(&heard), [(0.5, 48), (1.0, 48), (2.1, 48)]);
    }

    #[test]
    fn no_more_sound_at_once_than_asked_and_the_latest_note_keeps_its_nearest_echoes() {
        // Long notes in sixteenths, echoing until too quiet: without a bound dozens at once.
        let notes: Vec<NoteOn> = (0..32).map(|k| timed(k as f64 * 0.25, 2.0, 24 + k as u8)).collect();
        let most = |most: f32| {
            let own = set(&[(UNTIL, 1.0), (VELOCITY, 90.0), (TRANSPOSE, 12.0), (RANGE, 6.0), (THROUGH, 0.0), (MOST, most)]);
            run(&mut NoteEcho::default(), |_| own.clone(), &notes, 0, 24.0, 64)
        };
        /// The most of them sounding at any moment, the cuts taken as an instrument does.
        fn at_once(heard: &[NoteOn]) -> usize {
            let mut sounding: Vec<(u8, f64)> = Vec::new();
            let mut most = 0;
            for n in heard {
                sounding.retain(|(pitch, end)| *end > n.beat + 1e-9 && !(n.is_off() && *pitch == n.pitch));
                if !n.is_off() {
                    sounding.push((n.pitch, n.end));
                }
                most = most.max(sounding.len());
            }
            most
        }
        assert!(at_once(&most(64.0)) > 40, "{}", at_once(&most(64.0)));
        let few = most(6.0);
        assert!(at_once(&few) <= 6, "{}", at_once(&few));
        // Each note's first echo, half a beat after it, is there, however many others there are.
        for (k, n) in notes.iter().enumerate() {
            assert!(few.iter().any(|e| !e.is_off() && (e.beat - n.beat - 0.5).abs() < 1e-6 && e.pitch == n.pitch + 12), "note {k}'s");
        }
    }

    #[test]
    fn it_plays_the_same_however_the_blocks_fall() {
        let own = set(&[(UNTIL, 1.0), (VELOCITY, 85.0), (TRANSPOSE, 3.0), (SPACING, 80.0), (LENGTH, 90.0), (MOST, 8.0), (RANGE, 2.0)]);
        let notes: Vec<NoteOn> = (0..24).map(|k| timed(k as f64 * 0.21, 0.6, 50 + (k * 5 % 17) as u8)).collect();
        let play = |len: usize| run(&mut NoteEcho::default(), |_| own.clone(), &notes, 0, 12.0, len);
        let one = play(64);
        assert!(one.len() > 150, "{}", one.len());
        // Where a block starts is rounded, the last bit of a beat: a millionth of a sample is not.
        let same = |a: &NoteOn, b: &NoteOn| a.pitch == b.pitch && a.velocity == b.velocity && (a.beat - b.beat).abs() < STEP * 1e-6 && (a.end == b.end || (a.end - b.end).abs() < STEP * 1e-6);
        for len in [1, 7, 50] {
            let other = play(len);
            assert_eq!(one.len(), other.len(), "in blocks of {len}");
            if let Some((a, b)) = one.iter().zip(&other).find(|(a, b)| !same(a, b)) {
                panic!("in blocks of {len}: {a:?}, not {b:?}");
            }
        }
    }

    #[test]
    fn a_time_turned_moves_the_echoes_to_come_and_nothing_piles_up() {
        // An eighth, then a half note from the second echo on; then as short as it goes.
        let turned = |beat: f64| set(&[(DIVISION, if beat < 1.1 { 3.0 } else { 1.0 })]);
        let heard = run(&mut NoteEcho::default(), turned, &[timed(0.0, 0.1, 60)], 0, 8.0, 64);
        assert_eq!(starts(&heard).iter().map(|s| s.0).collect::<Vec<_>>(), [0.0, 0.5, 1.0, 3.0, 5.0]);
        let shorter = |beat: f64| set(&[(SYNC, 0.0), (REPEATS, 4.0), (TIME, if beat < 1.0 { 2000.0 } else { 100.0 })]);
        let heard = run(&mut NoteEcho::default(), shorter, &[timed(0.0, 0.1, 60)], 0, 8.0, 64);
        let beats: Vec<f64> = starts(&heard).iter().map(|s| s.0).collect();
        assert!((beats[1] - 1.0).abs() < 0.01 && beats.windows(2).skip(1).all(|w| (w[1] - w[0] - 0.2).abs() < 1e-3), "{beats:?}");
    }

    #[test]
    fn echoes_go_round_a_loop_stop_with_the_song_and_end_when_it_is_switched_off() {
        let straight = Groove::default();
        let mut fx = NoteEcho::default();
        // A loop from 0 to 2 with a note half a beat before its end, longer than what is left.
        let mut heard = play(&mut fx, &set(&[]), &[timed(1.5, 1.0, 60)], 0.0, 2.0, straight);
        fx.release_timed();
        heard.extend(play(&mut fx, &set(&[]), &[], 0.0, 1.9, straight));
        assert_eq!(starts(&heard).iter().map(|s| s.0).collect::<Vec<_>>(), [1.5, 0.0, 0.5, 1.0, 1.5]);
        assert!(heard[1..].iter().all(|n| (n.end - n.beat - 0.5).abs() < 1e-9), "as long as the note sounded: {heard:?}");
        // Stopped or played from elsewhere there are none left.
        play(&mut fx, &set(&[]), &[timed(4.0, 0.2, 60), down(4.1, 64)], 4.0, 4.4, straight);
        fx.reset();
        assert!(play(&mut fx, &set(&[]), &[], 4.4, 8.0, straight).is_empty());
        // Switched off with a key and an echo of it held, both end and no more come.
        let climbing = set(&[(TRANSPOSE, 7.0)]);
        let mut heard = play(&mut fx, &climbing, &[down(8.0, 60)], 8.0, 8.7, straight);
        assert_eq!(hanging(&heard), [60, 67]);
        let mut off = NoteBuffer::default();
        fx.let_go(&mut off);
        heard.extend_from_slice(off.as_slice());
        assert!(hanging(&heard).is_empty());
        assert!(play(&mut fx, &climbing, &[], 8.7, 12.0, straight).is_empty());
    }

    #[test]
    fn echoes_come_out_as_early_as_what_follows_wants_to_know_them() {
        let own = set(&[(TRANSPOSE, 7.0), (FEEL, 2.0)]);
        let notes: Vec<NoteOn> = (0..8).map(|k| timed(k as f64 * 0.3, 0.2, 48 + k as u8)).collect();
        let bars = crate::model::Bars::new(&[]);
        // The clip's notes are given half a beat ahead, and are wanted as much ahead after it.
        let score = Score { bars: &bars, scales: &[], round: None, lap: 0, known: 0.5, wanted: 0.5 };
        let (mut fx, mut heard, mut given) = (NoteEcho::default(), Vec::new(), 0.0);
        for b in 0..(6.0 / (SLICE as f64 * STEP)) as usize {
            let ctx = context((b * SLICE) as f64 * STEP, SLICE, 0);
            let to = ctx.beat + SLICE as f64 * STEP + score.wanted;
            let (mut input, mut output) = (NoteBuffer::default(), NoteBuffer::default());
            notes.iter().filter(|n| (given..to).contains(&n.beat)).for_each(|n| input.push(*n));
            fx.process_in(&ctx, &score, &own, &input, &mut output);
            assert!(output.as_slice().iter().all(|n| b == 0 || n.beat >= given - 1e-9 && n.beat < to), "each as early as it can be, none twice");
            heard.extend_from_slice(output.as_slice());
            given = to;
        }
        assert_eq!(starts(&heard), starts(&run(&mut NoteEcho::default(), |_| own.clone(), &notes, 0, 6.0, 64)));
    }

    #[test]
    fn started_in_the_middle_of_a_note_it_plays_the_echoes_still_to_come() {
        let ctx = context(4.0, SLICE, 0);
        let (mut fx, mut input, mut output) = (NoteEcho::default(), NoteBuffer::default(), NoteBuffer::default());
        // Struck a beat and a quarter before, its first two echoes are over by now.
        input.push(timed(2.75, 2.0, 60));
        fx.process(&ctx, &set(&[(TRANSPOSE, 1.0)]), &input, &mut output);
        assert_eq!(starts(output.as_slice()), [(2.75, 60)]);
        let heard = play(&mut fx, &set(&[(TRANSPOSE, 1.0)]), &[], 4.0 + SLICE as f64 * STEP, 6.0, Groove::default());
        assert_eq!(starts(&heard), [(4.25, 63), (4.75, 64)]);
    }

    #[test]
    fn a_note_cut_short_has_echoes_as_short() {
        // As an arpeggiator before it lets go of a step early.
        let cut = NoteOn { end: 0.2, ..up(0.2, 60) };
        let heard = run(&mut NoteEcho::default(), |_| set(&[(TRANSPOSE, 5.0), (REPEATS, 2.0)]), &[timed(0.0, 1.0, 60), cut], 0, 4.0, 64);
        assert_eq!(starts(&heard), [(0.0, 60), (0.5, 65), (1.0, 70)]);
        assert_eq!(ends(&heard), [(0.2, 60)]);
        assert_eq!(heard.iter().filter(|n| !n.is_off()).skip(1).map(|n| near(n.end)).collect::<Vec<_>>(), [0.7, 1.2]);
    }

    #[test]
    fn nothing_ever_hangs_whatever_moves() {
        let mut seed = 7u32;
        let mut random = move || super::super::voices::random(&mut seed);
        for round in 0..40 {
            let (mut notes, mut held, mut beat) = (Vec::new(), std::collections::BTreeSet::new(), 0.0);
            for _ in 0..60 {
                beat += random() * random() * 0.4;
                let pitch = 58 + (random() * 6.0) as u8;
                if held.remove(&pitch) {
                    notes.push(up(beat, pitch));
                } else {
                    held.insert(pitch);
                    notes.push(down(beat, pitch));
                }
                if random() < 0.3 {
                    notes.push(timed(beat, random(), pitch));
                }
            }
            notes.extend(held.iter().map(|p| up(beat + 0.1, *p)));
            let wobble = |beat: f64, k: f64| ((beat * (3.0 + k) + round as f64).sin() * 0.5 + 0.5) as f32;
            let moving = |b: f64| set(&[(SYNC, wobble(b, 0.0).round()), (TIME, 20.0 + 400.0 * wobble(b, 1.0)), (REPEATS, 1.0 + 9.0 * wobble(b, 2.0)), (VELOCITY, 40.0 + 100.0 * wobble(b, 3.0)), (LENGTH, 50.0 + 200.0 * wobble(b, 4.0)), (SPACING, 60.0 + 90.0 * wobble(b, 5.0)), (TRANSPOSE, 4.0 * wobble(b, 6.0)), (THROUGH, wobble(b, 7.0).round()), (MOST, 1.0 + 8.0 * wobble(b, 8.0))]);
            // Long enough for the longest of what echoes to have ended.
            let heard = run(&mut NoteEcho::default(), moving, &notes, 0, beat + 60.0, 64);
            assert!(hanging(&heard).is_empty(), "round {round}");
        }
    }

    #[test]
    fn an_echo_bends_as_its_note_did_whatever_its_channel_does_by_then() {
        let mut fx = NoteEcho::default();
        // A key on channel 3 bent up two semitones over its half beat, then the finger lifts and a new
        // note on the same channel is bent down.
        let bend = |beat: f64| if beat < 0.5 { beat as f32 * 4.0 } else { -5.0 };
        let notes = [down(0.0, 60).on_channel(3), up(0.5, 60).on_channel(3), down(0.5, 72).on_channel(3), up(1.5, 72).on_channel(3)];
        let own = set(&[(DIVISION, 2.0), (REPEATS, 2.0)]);
        let mut channels = [[0.0f32; 4]; 16];
        let mut sounding: Vec<NoteOn> = Vec::new();
        let mut checked = [0; 3];
        for b in 0..(3.0 / (SLICE as f64 * STEP)) as usize {
            let ctx = context((b * SLICE) as f64 * STEP, SLICE, 0);
            let end = ctx.beat + SLICE as f64 * STEP;
            let (mut input, mut output, mut expressions) = (NoteBuffer::default(), NoteBuffer::default(), ExpressionBuffer::default());
            notes.iter().filter(|n| (ctx.beat..end).contains(&n.beat)).for_each(|n| input.push(*n));
            expressions.push(Expression { channel: 3, kind: ExpressionKind::Pitch, value: bend(ctx.beat) });
            expressions.push(Expression { channel: 0, kind: ExpressionKind::Pressure, value: 0.25 });
            fx.process(&ctx, &own, &input, &mut output);
            fx.express(&ctx, &mut expressions);
            assert!(expressions.as_slice().iter().any(|e| (e.channel, e.value) == (0, 0.25)), "what is for every note goes on");
            for e in expressions.as_slice().iter().filter(|e| e.kind == ExpressionKind::Pitch) {
                channels[e.channel as usize][0] = e.value;
            }
            for n in output.as_slice() {
                sounding.retain(|s| !(n.is_off() && s.pitch == n.pitch) && s.end > n.beat);
                if !n.is_off() {
                    assert!(n.channel > 0 && sounding.iter().all(|s| s.channel != n.channel), "each has a channel to itself: {n:?} among {sounding:?}");
                    sounding.push(*n);
                }
            }
            sounding.retain(|s| s.end > ctx.beat);
            for n in sounding.iter().filter(|n| ctx.beat > n.beat + 0.01) {
                let nth = if n.pitch == 60 { n.beat.round() } else { (n.beat - 0.5).round() };
                let expected = bend(ctx.beat - nth);
                let bent = channels[n.channel as usize][0];
                // A block and the moments between which it is remembered.
                assert!((bent - expected).abs() < 0.08, "{} at {}: {bent}, not {expected}", n.pitch, ctx.beat);
                checked[nth as usize] += 1;
            }
        }
        assert!(checked.iter().all(|n| *n > 100), "{checked:?}");
    }
}
