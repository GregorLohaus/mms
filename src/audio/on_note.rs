//! Which note of a scale a sung pitch is on, for what goes by the note and not the pitch: a voice a
//! third over the line, which is three semitones over one note and four over the next.
//!
//! The nearest note alone won't do. A vibrato reaches half way to a note a semitone off and back
//! again, five or six times a second, and a scoop or a slide passes notes it doesn't stop on. So the
//! note it is on holds until the pitch has been nearer another for a while, by where it is:
//! - further off than a vibrato reaches, at once, or once it has slowed down enough to be on a note
//!   and not on its way past it;
//! - nearer than that, for longer than a vibrato's first turn stays there; and where it has just been
//!   about as far to the other side, longer than a wide and slow one does.
//!
//! A breath or a consonant leaves it on its note, and what is sung next takes less to be another.

use crate::model::nearest_note;

/// How much nearer another note must be than the one it is on, in semitones.
const HOLD_ON: f64 = 0.1;
/// How long there may be no pitch without the next being taken for a new start, in seconds.
const GAP: f64 = 0.03;
/// How long that start lasts, and how long another note takes in it.
const START: f64 = 0.1;
const AT_START: f64 = 0.02;
/// Further than a vibrato reaches, in semitones, how long another note takes there (two pitches
/// found, so one found wrong is none), and how fast a pitch moves that is on its way past notes, in
/// semitones a second (a vibrato of half a semitone either way at 6 Hz moves 19).
const FAR: f64 = 1.3;
const AT_FAR: f64 = 0.007;
const PASSING: f64 = 40.0;
/// How long another note takes nearer than that: longer than a vibrato of 0.8 semitones at 5.5 Hz is
/// nearer the note a semitone off.
const NEAR: f64 = 0.05;
/// How long it takes with a vibrato (a semitone either way at 4 Hz is there for 80 ms), and how much
/// of how far it is off it must lately have been to the other side for it to be one; how fast that is
/// forgotten, and how fast a vibrato moves at most, in semitones a second (a semitone either way at
/// 7 Hz moves 44): what jumps further, as the pitch found between two notes may, is none.
const SWAYING: f64 = 0.12;
const EVEN: f64 = 0.4;
const FORGET: f64 = 1.0;
const SWINGS: f64 = 60.0;

#[derive(Clone, Copy, Default)]
pub(super) struct OnNote {
    note: Option<f64>,
    /// The pitch last heard, how long ago, and how long it has gone on since a start.
    last: f64,
    gone: f64,
    since: f64,
    /// The note it has been nearer than its own, and for how long.
    other: f64,
    nearer: f64,
    /// How far over and under its note it has been lately.
    over: f64,
    under: f64,
}

impl OnNote {
    /// Takes the pitch heard `dt` seconds after the last (a MIDI note number, between notes), or that
    /// there is none, and gives the note it is on of those in `mask`: none before the first.
    pub(super) fn hear(&mut self, pitch: Option<f64>, dt: f64, mask: u16) -> Option<f64> {
        let Some(x) = pitch else {
            self.gone += dt;
            return self.note;
        };
        let new = self.gone > GAP;
        let speed = if new || self.note.is_none() { 0.0 } else { (x - self.last).abs() / (dt + self.gone) };
        (self.last, self.gone) = (x, 0.0);
        let nearest = nearest_note(mask, x);
        let Some(note) = self.note.filter(|note| nearest_note(mask, *note) == *note) else {
            // The first there is, or the scale has another note there now.
            self.to(nearest);
            return self.note;
        };
        if new {
            (self.since, self.nearer, self.over, self.under) = (0.0, 0.0, 0.0, 0.0);
        }
        self.since += dt;
        let off = x - note;
        let swing = if speed < SWINGS { off } else { 0.0 };
        self.over = swing.max(self.over - FORGET * dt).max(0.0);
        self.under = (-swing).max(self.under - FORGET * dt).max(0.0);
        if (nearest - x).abs() + HOLD_ON >= off.abs() {
            self.nearer = 0.0;
            return self.note;
        }
        if self.nearer == 0.0 || self.other != nearest {
            (self.other, self.nearer) = (nearest, 0.0);
        }
        self.nearer += dt;
        let sways = self.over.min(self.under) >= EVEN * off.abs();
        let takes = match () {
            _ if off.abs() > FAR && speed < PASSING => AT_FAR,
            _ if sways => SWAYING,
            _ if self.since < START => AT_START,
            _ => NEAR,
        };
        if self.nearer >= takes {
            self.to(nearest);
        }
        self.note
    }

    /// The note it is on.
    pub(super) fn note(&self) -> Option<f64> {
        self.note
    }

    fn to(&mut self, note: f64) {
        *self = Self { note: Some(note), last: self.last, since: self.since, ..Self::default() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Scale, ScaleKind};
    use std::f64::consts::TAU;

    /// How often a pitch is found, in seconds.
    const DT: f64 = 0.004;

    fn c_major() -> u16 {
        Scale { root: 0, kind: ScaleKind::Major }.mask()
    }

    /// The notes it is on one after the other as `pitch` goes (none for no pitch), and when it came
    /// to each, over `seconds`.
    fn notes(seconds: f64, pitch: impl Fn(f64) -> Option<f64>) -> Vec<(f64, f64)> {
        let mut on = OnNote::default();
        let mut found: Vec<(f64, f64)> = Vec::new();
        for k in 0..(seconds / DT) as usize {
            let t = k as f64 * DT;
            if let Some(note) = on.hear(pitch(t), DT, c_major())
                && found.last().is_none_or(|(_, last)| *last != note)
            {
                found.push((t, note));
            }
        }
        found
    }

    /// From E, a vibrato of up to a semitone either way at 4 to 7 Hz, growing or all there at once,
    /// reaches F and stays on E.
    #[test]
    fn a_vibrato_stays_on_its_note() {
        for depth in [0.3, 0.6, 0.8, 1.0] {
            for rate in [4.0, 5.5, 7.0] {
                for grows in [0.0f64, 0.4] {
                    // One as wide and slow as the widest isn't begun at its full depth.
                    if grows == 0.0 && depth / rate > 0.8 / 5.5 + 1e-9 {
                        continue;
                    }
                    for note in [64.0, 65.0] {
                        let found = notes(3.0, |t| Some(note + depth * ((t - 0.3).max(0.0) / grows.max(1e-9)).min(1.0) * (TAU * rate * (t - 0.3).max(0.0)).sin()));
                        assert_eq!(found, [(0.0, note)], "±{depth} at {rate} Hz, grown over {grows} s");
                    }
                }
            }
        }
    }

    /// A step, a leap and one over a slide are followed to the note they end on and to no other, soon
    /// after they come nearer it.
    #[test]
    fn what_is_sung_next_is_followed_at_once() {
        for (from, to, slide, most) in [(60.0, 62.0, 0.03, 0.035), (62.0, 60.0, 0.06, 0.05), (64.0, 65.0, 0.03, 0.07), (60.0, 64.0, 0.06, 0.07), (60.0, 72.0, 0.1, 0.11), (67.0, 60.0, 0.05, 0.06)] {
            let found = notes(1.5, |t| Some(from + (to - from) * ((t - 0.5) / slide).clamp(0.0, 1.0)));
            assert_eq!(found.iter().map(|f| f.1).collect::<Vec<_>>(), [from, to], "{from} to {to}");
            assert!(found[1].0 - 0.5 < most, "{from} to {to} took {:.0} ms", (found[1].0 - 0.5) * 1000.0);
        }
        // One pitch found wrong between two notes, as it may be, makes no difference.
        for (from, to) in [(60.0, 62.0), (62.0, 60.0), (64.0, 65.0), (65.0, 64.0)] {
            for wrong in [-1.5, -0.9, -0.5, 0.5, 0.9, 1.5] {
                let found = notes(1.0, |t| Some(if t < 0.5 - DT * 0.5 { from } else if t < 0.5 + DT * 0.5 { from + wrong } else { to }));
                assert!(found.len() == 2 && found[1].0 - 0.5 < 0.06, "{from} to {to} by {wrong}: {found:?}");
            }
        }
    }

    /// A breath between two notes moves nothing, a scoop up to the note it was on neither, and
    /// another note after it is there within 25 ms.
    #[test]
    fn breaths_and_scoops_move_nothing() {
        let after = |start: f64, note: f64| notes(1.5, move |t| if t < 0.5 { Some(64.0) } else if t < 0.8 { None } else { Some(note + (start - note) * (1.0 - (t - 0.8) / 0.08).max(0.0)) });
        assert_eq!(after(63.2, 64.0), [(0.0, 64.0)], "a scoop from under it");
        let next = after(65.0, 65.0);
        assert!(next.len() == 2 && next[1].1 == 65.0 && next[1].0 < 0.825, "{next:?}");
        // One pitch found an octave off, as a detector may.
        assert_eq!(notes(1.0, |t| Some(if (t - 0.5).abs() < DT * 0.4 { 76.0 } else { 64.0 })), [(0.0, 64.0)]);
    }

    /// Another scale takes hold at once.
    #[test]
    fn it_is_on_a_note_of_the_scale_there_is() {
        let mut on = OnNote::default();
        assert_eq!(on.hear(Some(63.9), DT, c_major()), Some(64.0));
        assert_eq!(on.hear(Some(63.9), DT, Scale { root: 0, kind: ScaleKind::Minor }.mask()), Some(63.0));
    }
}
