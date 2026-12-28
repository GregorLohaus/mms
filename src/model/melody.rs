//! The notes sung or played in an audio clip's file, one at a time, and what a clip makes of them.
//!
//! A [`Melody`] is what was found in a file: its pitch from moment to moment, and the notes that
//! makes (`audio::melody` finds it). A clip has [`PitchEdits`] for each file it plays: the notes it
//! changes, each with where it is in the file, so an edit goes wherever that part of the file is
//! played, however the clip is sliced, warped, looped or turned round. Notes nothing was done to
//! aren't in there: they are the ones found, wherever none of the clip's own is. Nothing here changes
//! the file; `audio::retune` makes what is heard.

use super::slices::{Span, make_room, untangle};
use super::{ids, nearest_note};

/// The shortest a note gets, in seconds.
pub const SHORTEST: f64 = 0.03;
/// How far its pitch, its formants (semitones) and its gain (dB) go.
pub const SHIFT: f64 = 24.0;
pub const FORMANT: f64 = 12.0;
pub const GAIN: f64 = 24.0;
/// How much of its drift and vibrato there can be at the most, 1 being what was sung.
pub const KEPT: f64 = 2.0;

/// What is made of a note.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PitchEdit {
    /// How far it is moved, in semitones.
    pub shift: f64,
    /// How much is left of how it wanders about its pitch, slowly (its drift) and quickly (its
    /// vibrato): 0 for nothing, 1 for what was sung.
    pub drift: f64,
    pub vibrato: f64,
    /// How far its formants are moved from where they were, in semitones.
    pub formant: f64,
    /// In dB.
    pub gain: f64,
}

impl Default for PitchEdit {
    fn default() -> Self {
        Self { shift: 0.0, drift: 1.0, vibrato: 1.0, formant: 0.0, gain: 0.0 }
    }
}

impl PitchEdit {
    /// It with everything as far as it goes at the most.
    pub fn clamped(self) -> Self {
        Self {
            shift: self.shift.clamp(-SHIFT, SHIFT),
            drift: self.drift.clamp(0.0, KEPT),
            vibrato: self.vibrato.clamp(0.0, KEPT),
            formant: self.formant.clamp(-FORMANT, FORMANT),
            gain: self.gain.clamp(-GAIN, GAIN),
        }
    }

    /// Whether anything of it is heard.
    pub fn heard(&self) -> bool {
        *self != Self::default()
    }

    /// How far its sound is from what `other` makes, to tell which of some is nearest.
    fn from(&self, other: &Self) -> f64 {
        (self.shift - other.shift).abs() + (self.drift - other.drift).abs() + (self.vibrato - other.vibrato).abs() + (self.formant - other.formant).abs() + (self.gain - other.gain).abs()
    }
}

/// A note in a file.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PitchNote {
    /// Its id among a clip's own; 0 for one as it was found.
    pub id: u32,
    /// Where it is in the file, in seconds.
    pub start: f64,
    pub end: f64,
    /// The pitch it was sung at, on average: a MIDI note number, between notes.
    pub pitch: f64,
    pub edit: PitchEdit,
}

impl PitchNote {
    pub fn found(start: f64, end: f64, pitch: f64) -> Self {
        Self { id: 0, start, end, pitch, edit: PitchEdit::default() }
    }

    /// The pitch it is moved to.
    pub fn out(&self) -> f64 {
        self.pitch + self.edit.shift
    }

    /// Moves it to `pitch`.
    pub fn move_to(&mut self, pitch: f64) {
        self.edit.shift = (pitch - self.pitch).clamp(-SHIFT, SHIFT);
    }

    pub fn covers(&self, at: f64) -> bool {
        at >= self.start - 1e-9 && at < self.end - 1e-9
    }
}

impl Span for PitchNote {
    fn span(&self) -> (f64, f64) {
        (self.start, self.end)
    }

    fn part(&self, from: f64, to: f64) -> Self {
        Self { start: from, end: to, ..*self }
    }
}

/// The pitch at a moment of a file.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Heard {
    /// In seconds.
    pub at: f64,
    /// A MIDI note number, between notes; 0 for no pitch.
    pub pitch: f64,
}

/// What is sung in a file.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Melody {
    /// In order of when.
    pub curve: Vec<Heard>,
    pub notes: Vec<PitchNote>,
}

impl Melody {
    /// What was found from `from` to `to`.
    pub fn over(&self, from: f64, to: f64) -> &[Heard] {
        let (a, b) = (self.curve.partition_point(|h| h.at < from), self.curve.partition_point(|h| h.at < to));
        &self.curve[a..b.max(a)]
    }

    /// The pitch a note from `from` to `to` has: that in the middle of the ones there, leaving out
    /// how it is come to and left where it is long enough. None where nothing has a pitch.
    pub fn centre(&self, from: f64, to: f64) -> Option<f64> {
        let edge = 0.15 * (to - from);
        let middle = |a: f64, b: f64| {
            let mut found: Vec<f64> = self.over(a, b).iter().map(|h| h.pitch).filter(|p| *p > 0.0).collect();
            found.sort_by(f64::total_cmp);
            (found.len() > 4 || (a == from && !found.is_empty())).then(|| {
                // The middle half of them, evened out: steadier than the one in the middle, and as
                // little swayed by a few that are far off.
                let (lo, hi) = (found.len() / 4, found.len() - found.len() / 4);
                found[lo..hi].iter().sum::<f64>() / (hi - lo) as f64
            })
        };
        middle(from + edge, to - edge).or_else(|| middle(from, to))
    }
}

/// What notes are pulled to at once, and how much (see [`PitchEdits::correct`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Correction {
    /// How far each goes to the nearest note: 0 not at all, 1 all the way.
    pub amount: f64,
    /// How much of its drift goes.
    pub drift: f64,
}

/// The notes of a file a clip changes, in order and none over another.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct PitchEdits {
    list: Vec<PitchNote>,
}

impl std::ops::Deref for PitchEdits {
    type Target = [PitchNote];
    fn deref(&self) -> &[PitchNote] {
        &self.list
    }
}

impl PitchEdits {
    /// Edits read back as they were saved. Of two people's that came to lie over one another, each is
    /// cut back where the next begins.
    pub fn from_saved(mut list: Vec<PitchNote>) -> Self {
        list.retain(|n| n.start.is_finite() && n.end.is_finite() && n.pitch.is_finite());
        list.iter_mut().for_each(|n| n.edit = n.edit.clamped());
        // Of two at one place, the same one everywhere goes.
        list.sort_by_key(|n| n.id);
        untangle(&mut list);
        Self { list }
    }

    /// Whether the file is heard as it is.
    pub fn silent(&self) -> bool {
        self.list.iter().all(|n| !n.edit.heard())
    }

    /// The notes as the clip has them: its own, and those of `found` wherever they leave room.
    pub fn notes(&self, found: &[PitchNote]) -> Vec<PitchNote> {
        let mut all = self.list.clone();
        for note in found {
            let from = self.list.partition_point(|n| n.end <= note.start);
            let over = self.list[from..].iter().take_while(|n| n.start < note.end);
            let mut at = note.start;
            for own in over {
                if own.start - at > SHORTEST {
                    all.push(note.part(at, own.start));
                }
                at = at.max(own.end);
            }
            if at == note.start || note.end - at > SHORTEST {
                all.push(note.part(at, note.end));
            }
        }
        all.sort_by(|a, b| a.start.total_cmp(&b.start));
        all
    }

    /// The clip's own note for `note`, which it becomes if it is one as found.
    fn own(&mut self, note: &PitchNote) -> &mut PitchNote {
        let i = match self.list.iter().position(|n| n.start == note.start && n.end == note.end) {
            Some(i) => i,
            None => {
                let id = ids::past(self.list.iter().map(|n| n.id));
                let i = self.list.partition_point(|n| n.start < note.start);
                self.list.insert(i, PitchNote { id, ..*note });
                i
            }
        };
        &mut self.list[i]
    }

    /// Lets go of those that are as they were found again.
    fn settle(&mut self, found: &[PitchNote]) {
        self.list.retain(|n| n.edit.heard() || !found.iter().any(|f| f.start == n.start && f.end == n.end));
    }

    /// Changes the notes at `at` (each a moment in one). Says whether there was any.
    pub fn change(&mut self, found: &[PitchNote], at: &[f64], change: impl Fn(&mut PitchNote)) -> bool {
        let picked: Vec<PitchNote> = self.notes(found).into_iter().filter(|n| at.iter().any(|t| n.covers(*t))).collect();
        for note in &picked {
            let own = self.own(note);
            change(own);
            own.edit = own.edit.clamped();
        }
        self.settle(found);
        !picked.is_empty()
    }

    /// Pulls the notes at `at`, from where they were moved, toward the nearest of those `mask` gives for each (a bit for each of
    /// the twelve), as Pitch Correct does: how a note is sung about its pitch stays, but for as much
    /// of its drift as is asked for. Says whether there was any.
    pub fn correct(&mut self, found: &[PitchNote], at: &[f64], by: Correction, mask: impl Fn(&PitchNote) -> u16) -> bool {
        self.change(found, at, |n| {
            n.edit.shift += (nearest_note(mask(n), n.out()) - n.out()) * by.amount.clamp(0.0, 1.0);
            n.edit.drift *= 1.0 - by.drift.clamp(0.0, 1.0);
        })
    }

    /// Cuts the note at `at` in two there, each with the pitch it has in `melody`. What is heard
    /// stays as it was, but for how drift is taken away. None where there is no note, or no room.
    pub fn split(&mut self, melody: &Melody, at: f64) -> Option<()> {
        let note = self.notes(&melody.notes).into_iter().find(|n| n.covers(at))?;
        if at - note.start < SHORTEST || note.end - at < SHORTEST {
            return None;
        }
        let centre = |a: f64, b: f64| melody.centre(a, b).unwrap_or(note.pitch);
        let own = self.own(&note);
        (own.end, own.pitch) = (at, centre(note.start, at));
        self.own(&PitchNote { start: at, pitch: centre(at, note.end), ..note });
        Some(())
    }

    /// Makes one of the notes at `at` and all between them, with the edit of the longest. None for
    /// fewer than two.
    pub fn join(&mut self, melody: &Melody, at: &[f64]) -> Option<()> {
        let notes = self.notes(&melody.notes);
        let picked = |n: &PitchNote| at.iter().any(|t| n.covers(*t));
        let (first, last) = (notes.iter().position(picked)?, notes.iter().rposition(picked)?);
        if first == last {
            return None;
        }
        let joined = &notes[first..=last];
        let (start, end) = (joined[0].start, joined[joined.len() - 1].end);
        let longest = joined.iter().max_by(|a, b| (a.end - a.start).total_cmp(&(b.end - b.start)))?;
        let id = joined.iter().map(|n| n.id).find(|id| *id != 0).unwrap_or_else(|| ids::past(self.list.iter().map(|n| n.id)));
        let note = PitchNote { id, start, end, pitch: melody.centre(start, end).unwrap_or(longest.pitch), edit: longest.edit };
        self.list.retain(|n| n.end <= start || n.start >= end);
        let i = self.list.partition_point(|n| n.start < start);
        self.list.insert(i, note);
        self.settle(&melody.notes);
        Some(())
    }

    /// Has the notes at `at` be as they were found again, cut and joined ones too. Says whether any
    /// wasn't.
    pub fn reset(&mut self, at: &[f64]) -> bool {
        let before = self.list.len();
        self.list.retain(|n| !at.iter().any(|t| n.covers(*t)));
        self.list.len() != before
    }

    /// Has the file be heard as it is again.
    pub fn clear(&mut self) {
        self.list.clear();
    }

    /// How far what is heard of these is from what is heard of `other`, to tell which of some made
    /// before is nearest.
    pub fn from(&self, other: &Self) -> f64 {
        let without = |a: &Self, b: &Self| a.iter().filter(|n| !b.iter().any(|o| o.start == n.start)).map(|n| n.edit.from(&PitchEdit::default())).sum::<f64>();
        let both = self.iter().filter_map(|n| Some(n.edit.from(&other.iter().find(|o| o.start == n.start)?.edit))).sum::<f64>();
        both + without(self, other) + without(other, self)
    }

    /// The edits of a clip made of several that play the same file, each given with the stretches of it
    /// (in seconds) it plays: each note as the clip playing it has it. None where two play the same
    /// part and don't agree on it.
    pub fn joined(parts: &[(&Self, Vec<(f64, f64)>)]) -> Option<Self> {
        let (first, _) = parts.first()?;
        if parts.iter().all(|(edits, _)| edits == first) {
            return Some((*first).clone());
        }
        let cut = |edits: &Self, (a, b): (f64, f64)| -> Vec<PitchNote> { edits.iter().filter(|n| n.end > a + 1e-9 && n.start < b - 1e-9).map(|n| n.part(n.start.max(a), n.end.min(b))).collect() };
        let alike = |a: &[PitchNote], b: &[PitchNote]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| PitchNote { id: 0, ..*a } == PitchNote { id: 0, ..*b });
        for (i, (one, ranges)) in parts.iter().enumerate() {
            for (other, others) in &parts[i + 1..] {
                for (a, b) in ranges.iter().flat_map(|r| others.iter().map(move |o| (r.0.max(o.0), r.1.min(o.1)))).filter(|(a, b)| b - a > 1e-6) {
                    if !alike(&cut(one, (a, b)), &cut(other, (a, b))) {
                        return None;
                    }
                }
            }
        }
        let mut list: Vec<PitchNote> = Vec::new();
        for part in parts.iter().flat_map(|(edits, ranges)| ranges.iter().flat_map(|r| cut(edits, *r))) {
            let mut left = vec![part];
            for there in &list {
                let (mut kept, tails) = make_room(left, there.span(), |_| false, 1e-6);
                kept.extend(tails);
                left = kept;
            }
            list.extend(left);
        }
        list.sort_by(|a, b| a.start.total_cmp(&b.start));
        // One note played by several is one again.
        super::slices::merge(&mut list, |l, r| (l.id == r.id && l.pitch == r.pitch && l.edit == r.edit).then(|| l.part(l.start, r.end)));
        let mut seen = std::collections::HashSet::new();
        let mut next = ids::past(list.iter().map(|n| n.id));
        for n in &mut list {
            if !seen.insert(n.id) {
                n.id = next;
                next = ids::next_inside(next + 1);
            }
        }
        Some(Self { list })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn melody() -> Melody {
        // A C for a second, an E for a second, and a G after a rest.
        let notes = [(0.0, 1.0, 60.2), (1.0, 2.0, 64.0), (2.5, 3.0, 67.4)];
        let curve = (0..750).map(|k| k as f64 * 0.004).map(|at| Heard { at, pitch: notes.iter().find(|n| at >= n.0 && at < n.1).map_or(0.0, |n| n.2) }).collect();
        Melody { curve, notes: notes.iter().map(|n| PitchNote::found(n.0, n.1, n.2)).collect() }
    }

    #[test]
    fn only_what_is_changed_is_a_clips_own() {
        let m = melody();
        let mut edits = PitchEdits::default();
        assert_eq!(edits.notes(&m.notes), m.notes);
        assert!(edits.change(&m.notes, &[0.5], |n| n.move_to(62.0)));
        assert_eq!((edits.len(), edits[0].id), (1, 1));
        assert!((edits.notes(&m.notes)[0].out() - 62.0).abs() < 1e-9 && edits.notes(&m.notes)[1] == m.notes[1]);
        assert!(!edits.change(&m.notes, &[2.2], |n| n.move_to(62.0)), "no note in the rest");
        edits.change(&m.notes, &[0.5], |n| n.edit = PitchEdit::default());
        assert!(edits.is_empty(), "as it was found it is no edit");
        edits.change(&m.notes, &[0.5, 1.5], |n| n.edit.vibrato = 9.0);
        assert_eq!(edits.iter().map(|n| n.edit.vibrato).collect::<Vec<_>>(), [KEPT; 2]);
        assert!(edits.reset(&[1.5]) && edits.len() == 1);
    }

    #[test]
    fn notes_are_cut_and_joined() {
        let m = melody();
        let mut edits = PitchEdits::default();
        edits.change(&m.notes, &[0.5], |n| n.edit.shift = 1.0);
        edits.split(&m, 0.4).unwrap();
        let spans = |e: &PitchEdits| e.notes(&m.notes).iter().map(|n| (n.start, n.end, n.edit.shift)).collect::<Vec<_>>();
        assert_eq!(spans(&edits), [(0.0, 0.4, 1.0), (0.4, 1.0, 1.0), (1.0, 2.0, 0.0), (2.5, 3.0, 0.0)]);
        assert!(edits.split(&m, 0.41).is_none(), "too short");
        assert_ne!(edits[0].id, edits[1].id);
        edits.join(&m, &[0.1, 0.5]).unwrap();
        assert_eq!(spans(&edits)[0], (0.0, 1.0, 1.0));
        assert!((edits[0].pitch - 60.2).abs() < 1e-9);
        // Joined over all between them, with the pitch most of it has.
        edits.join(&m, &[0.1, 2.9]).unwrap();
        assert_eq!(edits.notes(&m.notes).len(), 1);
        assert!(edits.join(&m, &[0.1]).is_none());
        edits.clear();
        edits.split(&m, 0.5).unwrap();
        edits.join(&m, &[0.1, 0.9]).unwrap();
        assert!(edits.is_empty(), "cut and joined it is as it was found");
    }

    #[test]
    fn correcting_pulls_to_the_nearest_note_of_the_scale() {
        let m = melody();
        let mut edits = PitchEdits::default();
        let all: Vec<f64> = m.notes.iter().map(|n| n.start).collect();
        edits.correct(&m.notes, &all, Correction { amount: 1.0, drift: 0.5 }, |_| 0b0000_1000_0000 | 1);
        let out: Vec<f64> = edits.notes(&m.notes).iter().map(|n| n.out()).collect();
        assert!(out.iter().zip([60.0, 67.0, 67.0]).all(|(a, b)| (a - b).abs() < 1e-9), "C and G only: {out:?}");
        assert!(edits.iter().all(|n| n.edit.drift == 0.5 && n.edit.vibrato == 1.0));
        // From where a note was moved, not from where it was sung.
        edits.clear();
        edits.change(&m.notes, &all[..1], |n| n.edit.shift = 5.0);
        edits.correct(&m.notes, &all, Correction { amount: 0.5, drift: 0.0 }, |_| 0xfff);
        assert!((edits.notes(&m.notes)[0].out() - 65.1).abs() < 1e-9, "half of the way");
    }

    #[test]
    fn joined_clips_keep_each_its_notes() {
        let m = melody();
        let (mut a, mut b) = (PitchEdits::default(), PitchEdits::default());
        a.change(&m.notes, &[0.5], |n| n.edit.shift = 1.0);
        b.change(&m.notes, &[0.5], |n| n.edit.shift = 2.0);
        b.change(&m.notes, &[1.5], |n| n.edit.shift = 3.0);
        // Split in the first note, each half was given a pitch of its own.
        let both = PitchEdits::joined(&[(&a, vec![(0.0, 0.5)]), (&b, vec![(0.5, 3.0)])]).unwrap();
        assert_eq!(both.iter().map(|n| (n.start, n.end, n.edit.shift)).collect::<Vec<_>>(), [(0.0, 0.5, 1.0), (0.5, 1.0, 2.0), (1.0, 2.0, 3.0)]);
        let ids: std::collections::HashSet<u32> = both.iter().map(|n| n.id).collect();
        assert_eq!(ids.len(), 3);
        assert!(PitchEdits::joined(&[(&a, vec![(0.0, 0.8)]), (&b, vec![(0.5, 3.0)])]).is_none(), "both play some of it, each its own way");
        assert_eq!(PitchEdits::joined(&[(&a, vec![(0.0, 0.8)]), (&a, vec![(0.5, 3.0)])]).unwrap(), a);
    }
}
