//! The Humanize note effect: notes a little early or late, harder or softer, longer or shorter, an
//! octave or a step of the scale off now and then, and some of them not at all.
//!
//! All of it is drawn from where a note is in the song (see `draw`). Timing and velocity wander from
//! note to note as players' do, as far as Drift has them, rather than being each note's own; what is
//! each note's own is most of it the whole chord's, whose notes stay close to one another.
//!
//! A clip's notes are known beforehand, so they come early as well as late. A key played live can only
//! come later, and does where it would have been late; what would have been early comes at once.

use super::draw::Draw;
use super::dsp::{Context, NoteBuffer, NoteEffect, NoteOn, Score, param};
use super::note_fx::{Played, scale_step};
use crate::model::{humanize as h, seconds_to_beats};

/// What is drawn for a note.
const WHEN: u32 = 0;
const HOW_HARD: u32 = 1;
const HOW_LONG: u32 = 2;
const WHERE: u32 = 3;
const WHETHER: u32 = 4;

/// How much of the timing sets the notes of a chord apart; the rest is the chord's.
const LOOSE: f64 = 0.25;
/// Notes this close, in seconds, are a chord: near enough to one another to have been meant as one,
/// nearer than the fastest run.
const CHORD: f64 = 0.03;
/// The least of its length a note keeps.
const SHORTEST: f64 = 0.1;

/// The device's parameters as it plays by them, times in beats.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    timing: f64,
    lean: f64,
    drift: f64,
    velocity: f64,
    length: f64,
    octaves: f64,
    steps: f64,
    direction: usize,
    chance: f64,
    by_velocity: f64,
    as_one: bool,
    anew: bool,
    draw: Draw,
    chord: f64,
}

/// What starts together: where its first note is, and how hard its hardest. A chord's notes are left
/// out and jump by it where they are to as one.
#[derive(Clone, Copy, Debug)]
pub struct Chord {
    place: f64,
    velocity: f64,
}

impl Default for Chord {
    fn default() -> Self {
        Self { place: f64::NEG_INFINITY, velocity: 0.0 }
    }
}

impl Settings {
    pub fn new(params: &[f32], tempo: f64) -> Self {
        let share = |index: usize| param(params, index, 0.0) / 100.0;
        let choice = |index: usize| param(params, index, 0.0).round().max(0.0) as usize;
        let beats = |index: usize| seconds_to_beats(param(params, index, 0.0) / 1000.0, tempo);
        Self {
            timing: beats(h::TIMING).max(0.0),
            lean: beats(h::LEAN),
            drift: share(h::DRIFT).clamp(0.0, 1.0),
            velocity: share(h::VELOCITY).clamp(0.0, 1.0),
            length: share(h::LENGTH).clamp(0.0, 1.0),
            octaves: share(h::OCTAVES),
            steps: share(h::STEPS),
            direction: choice(h::DIRECTION),
            chance: share(h::CHANCE),
            by_velocity: share(h::BY_VELOCITY),
            as_one: choice(h::CHORDS) == h::AS_ONE,
            anew: choice(h::PASSES) == h::ANEW,
            draw: Draw::new(param(params, h::SEED, 1.0).round().max(0.0) as u32),
            chord: seconds_to_beats(CHORD, tempo),
        }
    }

    /// How early a note comes at the most.
    pub fn earliest(&self) -> f64 {
        (self.timing - self.lean).max(0.0)
    }

    /// How likely a note of `velocity` plays.
    pub fn likely(&self, velocity: f64) -> f64 {
        (self.chance * (1.0 + self.by_velocity * (velocity / h::PLAIN - 1.0))).clamp(0.0, 1.0)
    }

    /// What wanders and what is each note's own put together, straying as far whichever of them it is.
    fn mixed(&self, wander: f64, own: f64) -> f64 {
        (self.drift.sqrt() * wander + (1.0 - self.drift).sqrt() * own).clamp(-1.0, 1.0)
    }

    /// How late what falls at `place` comes, `own` (-1 to 1) of it by what sets a chord's notes apart.
    fn late(&self, place: f64, own: impl Fn(Draw) -> f64) -> f64 {
        if self.timing <= 0.0 {
            return self.lean;
        }
        let when = self.draw.of(WHEN);
        let at = when.at(place);
        self.lean + self.timing * (self.mixed(when.wander(place), at.bell()) * (1.0 - LOOSE) + own(at) * LOOSE)
    }

    /// How late notes come at `place` by what they wander alone, for the picture.
    pub fn drifts(&self, place: f64) -> f64 {
        self.lean + self.timing * self.mixed(self.draw.of(WHEN).wander(place), 0.0) * (1.0 - LOOSE)
    }

    /// The pitch `note` plays at, or None where it is left out. `hardest` is the velocity of the
    /// hardest that starts with it, and `chord` what came before it.
    fn chosen(&self, place: f64, note: &NoteOn, hardest: f64, mask: u16, chord: &mut Chord) -> Option<u8> {
        if !self.as_one {
            *chord = Chord { place, velocity: note.velocity as f64 };
        } else if !(0.0..=self.chord).contains(&(place - chord.place)) {
            *chord = Chord { place, velocity: hardest };
        }
        let own = |what: u32| {
            let draw = self.draw.of(what).at(chord.place);
            if self.as_one { draw } else { draw.on(note.pitch) }
        };
        (own(WHETHER).even() < self.likely(chord.velocity)).then(|| self.jumped(own(WHERE), note.pitch, mask))
    }

    /// `pitch`, or an octave or a step of the scale from it, as `draw` has it.
    fn jumped(&self, draw: Draw, pitch: u8, mask: u16) -> u8 {
        let (u, octave) = (draw.even(), self.octaves);
        if u >= octave + self.steps {
            return pitch;
        }
        let up = match self.direction {
            h::UP => true,
            h::DOWN => false,
            _ => draw.of(1).even() < 0.5,
        };
        let to = |up: bool| if u < octave { pitch.checked_add_signed(if up { 12 } else { -12 }).filter(|p| *p < 128) } else { scale_step(pitch, mask, up) };
        // At the end of the keyboard there is only the other way.
        to(up).or(to(!up)).unwrap_or(pitch)
    }

    /// What `note` becomes, or None where it is left out, early or late as if it had been known all
    /// along: `place` says where in the song a beat is, the rest as `chosen` has it.
    pub fn made(&self, note: &NoteOn, hardest: f64, place: impl Fn(f64) -> f64, mask: u16, chord: &mut Chord) -> Option<NoteOn> {
        let at = place(note.beat);
        let pitch = self.chosen(at, note, hardest, mask, chord)?;
        let mut made = NoteOn { pitch, ..*note };
        if self.velocity > 0.0 {
            // Each note of a chord has its own, as fingers do.
            let hard = self.draw.of(HOW_HARD);
            let by = self.mixed(hard.wander(at), hard.at(at).on(note.pitch).bell());
            made.velocity = (note.velocity as f64 + self.velocity * by).clamp(1.0 / 127.0, 1.0) as f32;
        }
        // By the pitch it plays at, so two that jump onto one come together and are one.
        made.beat = note.beat + self.late(at, |d| d.on(pitch).even() * 2.0 - 1.0);
        if note.end.is_finite() {
            // It ends where a note there would start at the soonest, so what follows on from it still
            // does: a line without gaps gets no overlaps, over which a mono synth would slide.
            made.end = note.end + self.late(place(note.end), |_| -1.0) + (note.end - note.beat) * self.longer(at, note.pitch);
        }
        Some(made)
    }

    /// How much longer the note is, a share of its length; shorter below 0.
    fn longer(&self, place: f64, pitch: u8) -> f64 {
        if self.length > 0.0 { (self.length * self.draw.of(HOW_LONG).at(place).on(pitch).bell()).max(SHORTEST - 1.0) } else { 0.0 }
    }
}

#[derive(Default)]
pub struct Humanize {
    played: Played,
    chord: Chord,
    /// The last chord before where playback starts.
    past: Chord,
}

/// Where in the song what is played at `beat` is drawn: each pass of the loop is as the first, or
/// where the song would be had it gone on.
fn drawn_at(s: &Settings, score: &Score, beat: f64) -> f64 {
    match score.round {
        Some((from, to)) if s.anew => beat + score.lap as f64 * (to - from),
        _ => score.place(beat),
    }
}

/// What `n`, one of `input`, becomes after `chord`, or None where it is left out.
fn made(ctx: &Context, score: &Score, s: &Settings, input: &NoteBuffer, n: &NoteOn, chord: &mut Chord) -> Option<NoteOn> {
    let hardest = input.as_slice().iter().filter(|o| (o.beat - n.beat).abs() < 1e-6).fold(n.velocity, |v, o| v.max(o.velocity));
    s.made(n, hardest as f64, |beat| drawn_at(s, score, beat), score.scale(ctx, n), chord)
}

impl NoteEffect for Humanize {
    fn process_in(&mut self, ctx: &Context, score: &Score, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        self.played.heed(score);
        let s = Settings::new(params, ctx.tempo);
        let place = |beat: f64| drawn_at(&s, score, beat);
        let end = ctx.beat + ctx.len as f64 * ctx.beats_per_sample;
        for n in input.as_slice() {
            if self.played.ends_after(ctx, n, |made| made.wait + made.held * s.longer(place(made.struck), made.key)) {
                continue;
            }
            // One playback started in the middle of still has the beat it was struck at.
            let n = &NoteOn { beat: if n.beat.is_finite() { n.beat } else { ctx.beat }, ..*n };
            let Some(mut note) = made(ctx, score, &s, input, n, &mut self.chord) else { continue };
            // One that wasn't known beforehand can't come before it does.
            if n.beat < end {
                note.beat = note.beat.max(n.beat);
            }
            // A loop's notes stay in their pass: one early over its start would be cut off there.
            if let Some((_, to)) = score.round {
                note.beat = if n.beat >= to - 1e-9 { note.beat.max(to) } else { note.beat.min(to - ctx.beats_per_sample) };
            }
            if n.end.is_finite() {
                note.end = note.end.max(note.beat + (n.end - n.beat) * SHORTEST);
            }
            self.played.play(ctx, n, note);
        }
        self.played.run(ctx, output);
    }

    fn recall(&mut self, ctx: &Context, score: &Score, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        let s = Settings::new(params, ctx.tempo);
        for n in input.as_slice() {
            made(ctx, score, &s, input, n, &mut self.past).into_iter().for_each(|n| output.push(n));
        }
    }

    fn recalled(&mut self, goes_on: bool) {
        let past = std::mem::take(&mut self.past);
        if goes_on {
            self.chord = past;
        }
    }

    fn played(&mut self) -> Option<&mut Played> {
        Some(&mut self.played)
    }

    fn reset(&mut self) {
        self.played.clear();
        self.chord = Chord::default();
    }

    fn lookahead(&self, params: &[f32], tempo: f64) -> f64 {
        Settings::new(params, tempo).earliest()
    }
}

#[cfg(test)]
mod tests {
    use super::super::note_fx::rig::*;
    use super::*;
    use crate::model::Device;

    const C_MAJOR: u16 = 0b1010_1011_0101;
    /// Milliseconds a beat at the rig's tempo.
    const MS: f64 = 500.0;

    /// The parameters as they are but for `set`; with `still`, everything that varies at 0.
    fn params(still: bool, set: &[(usize, f32)]) -> Vec<f32> {
        let device = Device::create("Humanize", crate::model::Uid(1)).unwrap();
        let mut values: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        if still {
            (values[h::TIMING], values[h::VELOCITY]) = (0.0, 0.0);
        }
        set.iter().for_each(|(i, v)| values[*i] = *v);
        values
    }

    fn sixteenths(count: usize, pitch: u8) -> Vec<NoteOn> {
        (0..count).map(|k| timed(1.0 + k as f64 / 4.0, 0.25, pitch)).collect()
    }

    fn known(set: &[(usize, f32)], still: bool, notes: &[NoteOn]) -> Vec<NoteOn> {
        let values = params(still, set);
        let beats = notes.iter().fold(0.0f64, |m, n| m.max(n.beat)) + 0.5;
        run_known(&mut Humanize::default(), |_| values.clone(), notes, C_MAJOR, beats, 64)
    }

    fn stray(values: &[f64]) -> (f64, f64) {
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        (mean, (values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / values.len() as f64).sqrt())
    }

    /// How alike `values` are from each to the next, from -1 to 1.
    fn follows(values: &[f64]) -> f64 {
        let (mean, dev) = stray(values);
        values.windows(2).map(|w| (w[0] - mean) * (w[1] - mean)).sum::<f64>() / (values.len() - 1) as f64 / (dev * dev)
    }

    #[test]
    fn with_nothing_to_vary_every_note_passes_as_it_is() {
        let notes: Vec<NoteOn> = (0..200).map(|k| NoteOn { velocity: 0.01 + k as f32 / 250.0, channel: (k % 16) as u8, ..timed(k as f64 * 0.137, 0.1 + k as f64 * 0.01, 30 + (k % 60) as u8) }).collect();
        let heard = known(&[], true, &notes);
        assert_eq!(heard.len(), notes.len());
        for (a, b) in notes.iter().zip(&heard) {
            assert_eq!((a.beat.to_bits(), a.end.to_bits(), a.velocity.to_bits(), a.pitch, a.channel), (b.beat.to_bits(), b.end.to_bits(), b.velocity.to_bits(), b.pitch, b.channel));
        }
    }

    #[test]
    fn known_notes_come_early_and_late_by_no_more_than_the_timing() {
        let notes = sixteenths(4000, 60);
        for (timing, lean) in [(12.0, 0.0), (30.0, 0.0), (12.0, -20.0), (12.0, 25.0)] {
            let heard = known(&[(h::TIMING, timing), (h::LEAN, lean)], true, &notes);
            assert_eq!(heard.len(), notes.len());
            let late: Vec<f64> = notes.iter().zip(&heard).map(|(a, b)| (b.beat - a.beat) * MS).collect();
            let (mean, dev) = stray(&late);
            assert!(late.iter().all(|l| (l - lean as f64).abs() <= timing as f64 + 1e-6));
            assert!((mean - lean as f64).abs() < 0.06 * timing as f64, "{timing} {lean}: {mean}");
            assert!((dev / timing as f64 - 0.33).abs() < 0.04, "{timing}: strays by {dev} ms");
            let early = late.iter().filter(|l| **l < lean as f64).count();
            assert!((1700..2300).contains(&early), "{early} of 4000 early");
        }
    }

    #[test]
    fn timing_and_velocity_wander_as_far_as_the_drift_has_them() {
        let notes = sixteenths(4000, 60);
        let along = |drift: f32| {
            let heard = known(&[(h::TIMING, 12.0), (h::VELOCITY, 20.0), (h::DRIFT, drift)], true, &notes);
            let late: Vec<f64> = notes.iter().zip(&heard).map(|(a, b)| b.beat - a.beat).collect();
            let hard: Vec<f64> = heard.iter().map(|n| n.velocity as f64 - 0.8).collect();
            let (mean, dev) = stray(&hard);
            assert!(mean.abs() < 0.01 && (dev - 0.08).abs() < 0.01 && hard.iter().all(|v| v.abs() <= 0.2 + 1e-6), "{mean} {dev}");
            let across = late.iter().zip(&hard).map(|(a, b)| a * (b - mean)).sum::<f64>() / late.len() as f64 / (dev * stray(&late).1);
            assert!(across.abs() < 0.15, "timing says nothing about velocity: {across}");
            [follows(&late), follows(&hard)]
        };
        for (drift, from, to) in [(0.0, -0.06, 0.06), (60.0, 0.4, 0.65), (100.0, 0.7, 0.99)] {
            let found = along(drift);
            assert!(found.iter().all(|f| (from..to).contains(f)), "{drift}%: each is like the one before it by {found:?}");
        }
    }

    #[test]
    fn it_plays_the_same_however_the_blocks_fall_and_wherever_it_starts() {
        let set = [(h::TIMING, 25.0), (h::VELOCITY, 30.0), (h::LENGTH, 40.0), (h::OCTAVES, 20.0), (h::STEPS, 20.0), (h::CHANCE, 70.0), (h::CHORDS, 1.0)];
        let notes: Vec<NoteOn> = (0..400).flat_map(|k| [60, 64, 67].map(|p| timed(1.0 + k as f64 / 3.0, 0.3, p))).collect();
        let bits = |heard: &[NoteOn]| {
            let mut all: Vec<_> = heard.iter().map(|n| (n.beat.to_bits(), n.end.to_bits(), n.pitch, n.velocity.to_bits())).collect();
            all.sort_unstable();
            all
        };
        let play = |from: usize, len: usize| run_known(&mut Humanize::default(), |_| params(true, &set), &notes[from..], C_MAJOR, 140.0, len);
        let one = play(0, 64);
        for len in [1000, 17, 63] {
            assert_eq!(bits(&play(0, len)), bits(&one), "in blocks of {len}");
        }
        let later: Vec<NoteOn> = one.iter().filter(|n| n.beat > 50.5).copied().collect();
        let from = notes.iter().position(|n| n.beat > 50.5).unwrap();
        assert_eq!(bits(&play(from, 64)), bits(&later));
        let other = run_known(&mut Humanize::default(), |_| params(true, &[&set[..], &[(h::SEED, 2.0)]].concat()), &notes, C_MAJOR, 140.0, 64);
        assert_ne!(bits(&other), bits(&one), "another seed plays otherwise");
    }

    #[test]
    fn a_chords_notes_stay_together_and_a_line_gets_no_overlaps() {
        // Every pitch otherwise: a chord on each beat, and a line whose notes each end as the next starts.
        let chords: Vec<NoteOn> = (1..600).flat_map(|k| [48, 60, 64, 67].map(|p| timed(k as f64, 0.5, p))).collect();
        let heard = known(&[(h::TIMING, 20.0)], true, &chords);
        let mut widest = 0.0f64;
        for (chord, was) in heard.chunks(4).zip(chords.chunks(4)) {
            assert_eq!(chord.iter().map(|n| n.pitch as u32).sum::<u32>(), was.iter().map(|n| n.pitch as u32).sum::<u32>());
            let of = |f: fn(f64, f64) -> f64, from: f64| chord.iter().fold(from, |m, n| f(m, n.beat));
            widest = widest.max((of(f64::max, 0.0) - of(f64::min, 1e9)) * MS);
        }
        assert!(widest > 5.0 && widest <= 10.0, "a chord spreads over {widest} ms of the 40 there are");
        let line: Vec<NoteOn> = (0..2000).map(|k| timed(1.0 + k as f64 / 4.0, 0.25, 40 + (k * 7 % 24) as u8)).collect();
        let heard = known(&[(h::TIMING, 20.0)], true, &line);
        let gaps: Vec<f64> = heard.windows(2).map(|w| (w[1].beat - w[0].end) * MS).collect();
        assert!(gaps.iter().all(|g| (-1e-9..=10.0 + 1e-9).contains(g)), "{:?}", gaps.iter().fold((9f64, -9f64), |m, g| (m.0.min(*g), m.1.max(*g))));
    }

    #[test]
    fn chance_leaves_out_as_many_as_it_says_the_soft_ones_first() {
        let mut notes = sixteenths(4000, 60);
        for (k, n) in notes.iter_mut().enumerate() {
            n.velocity = [0.2, 0.4, 0.8, 1.0][k % 4];
        }
        let share = |set: &[(usize, f32)]| {
            let heard = known(set, true, &notes);
            [0.2f32, 0.4, 0.8, 1.0].map(|v| heard.iter().filter(|n| n.velocity == v).count() as f64 / 1000.0)
        };
        let near = |found: [f64; 4], wanted: [f64; 4]| assert!(found.iter().zip(wanted).all(|(f, w)| (f - w).abs() < 0.05), "{found:?} for {wanted:?}");
        near(share(&[(h::CHANCE, 100.0)]), [1.0; 4]);
        near(share(&[(h::CHANCE, 30.0)]), [0.3; 4]);
        near(share(&[(h::CHANCE, 100.0), (h::BY_VELOCITY, 100.0)]), [0.25, 0.5, 1.0, 1.0]);
        near(share(&[(h::CHANCE, 60.0), (h::BY_VELOCITY, 100.0)]), [0.15, 0.3, 0.6, 0.75]);
        near(share(&[(h::CHANCE, 50.0), (h::BY_VELOCITY, -100.0)]), [0.875, 0.75, 0.5, 0.375]);
        assert_eq!(known(&[(h::CHANCE, 0.0), (h::BY_VELOCITY, 100.0)], true, &notes).len(), 0);
    }

    #[test]
    fn chords_play_and_jump_as_one_where_they_are_to() {
        // Rolled a little, their notes of different velocities.
        let chords: Vec<NoteOn> = (1..800).flat_map(|k| [60u8, 64, 67].map(|p| NoteOn { velocity: 0.3 + (p - 60) as f32 / 10.0, ..timed(k as f64 + (p - 60) as f64 * 0.005, 0.5, p) })).collect();
        let sizes = |as_one: f32| {
            let set = [(h::CHANCE, 60.0), (h::BY_VELOCITY, 50.0), (h::OCTAVES, 30.0), (h::CHORDS, as_one)];
            let heard = known(&set, true, &chords);
            let mut found = [0usize; 4];
            for k in 1..800 {
                let chord: Vec<i32> = heard.iter().filter(|n| (k as f64 - 0.01..k as f64 + 0.5).contains(&n.beat)).map(|n| n.pitch as i32).collect();
                found[chord.len()] += 1;
                if as_one > 0.0 && !chord.is_empty() {
                    assert!([48, 60, 72].iter().any(|root| chord == [*root, root + 4, root + 7]), "{chord:?}");
                }
            }
            found
        };
        let each = sizes(0.0);
        assert!(each[1] > 100 && each[2] > 100, "{each:?}");
        let one = sizes(1.0);
        assert!(one[1] == 0 && one[2] == 0 && one[0] > 200 && one[3] > 250, "{one:?}");
    }

    #[test]
    fn pitches_jump_as_often_and_the_way_they_are_to() {
        let notes = sixteenths(4000, 64);
        let moves = |set: &[(usize, f32)]| {
            let mut found = std::collections::BTreeMap::new();
            known(set, true, &notes).iter().for_each(|n| *found.entry(n.pitch as i32 - 64).or_insert(0usize) += 1);
            found
        };
        // E in C major: a step up is F, one down D.
        let found = moves(&[(h::OCTAVES, 20.0), (h::STEPS, 30.0)]);
        assert_eq!(found.keys().copied().collect::<Vec<_>>(), [-12, -2, 0, 1, 12]);
        assert!((720..880).contains(&(found[&12] + found[&-12])) && (1110..1290).contains(&(found[&1] + found[&-2])), "{found:?}");
        assert!((330..470).contains(&found[&12]) && (530..670).contains(&found[&1]), "{found:?}");
        assert_eq!(moves(&[(h::OCTAVES, 100.0), (h::DIRECTION, 1.0)]).keys().copied().collect::<Vec<_>>(), [12]);
        assert_eq!(moves(&[(h::STEPS, 100.0), (h::DIRECTION, 2.0)]).keys().copied().collect::<Vec<_>>(), [-2]);
        // Two that jump onto one another are one note, not two a moment apart.
        let both: Vec<NoteOn> = (1..200).flat_map(|k| [timed(k as f64, 0.5, 60), timed(k as f64, 0.5, 72)]).collect();
        let heard = known(&[(h::TIMING, 20.0), (h::OCTAVES, 50.0)], true, &both);
        assert!(heard.len() < both.len() - 20);
        for w in heard.windows(2) {
            assert!(w[0].pitch != w[1].pitch || w[1].beat - w[0].beat > 0.5, "{w:?}");
        }
    }

    #[test]
    fn a_live_key_is_only_ever_late_and_ends_as_much_later() {
        let mut notes = Vec::new();
        for k in 0..500 {
            let at = 1.0 + k as f64 * 0.31;
            notes.extend([down(at, 50 + (k % 20) as u8), up(at + 0.2, 50 + (k % 20) as u8)]);
        }
        let values = params(true, &[(h::TIMING, 20.0)]);
        let heard = run(&mut Humanize::default(), |_| values.clone(), &notes, 0, 160.0, 64);
        assert_eq!(heard.len(), notes.len());
        assert!(hanging(&heard).is_empty());
        let mut at_once = 0;
        for pair in notes.chunks(2) {
            let of = |off: bool, n: &NoteOn| heard.iter().filter(|o| o.is_off() == off && o.pitch == n.pitch).map(|o| (o.beat - n.beat) * MS).find(|l| *l > -1e-6 && *l < 25.0).expect("it comes");
            let (on, off) = (of(false, &pair[0]), of(true, &pair[1]));
            assert!(on <= 20.0 && (on - off).abs() < 1e-6, "{on} {off}");
            at_once += (on < 1e-6) as usize;
        }
        assert!((180..320).contains(&at_once), "{at_once} of 500 come as they are played");
    }

    #[test]
    fn keys_at_random_with_every_knob_moving_all_end() {
        let draw = Draw::new(9);
        let mut held = std::collections::BTreeSet::new();
        let (mut notes, mut beat) = (Vec::new(), 0.0);
        for k in 0..4000 {
            beat += draw.of(k).even().powi(2) * 0.2;
            let pitch = 58 + (draw.of(k).on(1).even() * 9.0) as u8;
            if held.remove(&pitch) {
                notes.push(up(beat, pitch));
            } else {
                held.insert(pitch);
                notes.push(down(beat, pitch));
            }
        }
        notes.extend(held.iter().map(|p| up(beat + 0.1, *p)));
        let moving = |beat: f64| {
            let swing = |speed: f64| ((beat * speed).sin() * 0.5 + 0.5) as f32;
            let set = [(h::TIMING, 60.0 * swing(3.0)), (h::LEAN, 60.0 * swing(0.7) - 30.0), (h::LENGTH, 100.0 * swing(2.0)), (h::OCTAVES, 60.0 * swing(1.3)), (h::STEPS, 60.0 * swing(5.0)), (h::CHANCE, 100.0 * swing(0.9)), (h::CHORDS, swing(1.7).round())];
            params(false, &set)
        };
        let heard = run(&mut Humanize::default(), moving, &notes, C_MAJOR, beat + 1.0, 64);
        assert!(hanging(&heard).is_empty());
        assert!(heard.len() > 1500, "{}", heard.len());
    }
}
