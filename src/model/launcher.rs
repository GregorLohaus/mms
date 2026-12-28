//! The Clip Launcher's slots: a grid of a column per track and rows going down, each place holding
//! a clip of its own (taken from the clip bank, so it plays what the bank's entry was). Which clip
//! is where is part of the project, so it is saved, shared and taken back with it; playing them is
//! each person's own (see `crate::launch`).

use super::{Clip, Project, Uid};

/// How many rows the launcher shows at least, before any are added.
pub const MIN_ROWS: usize = 8;

/// A clip in the launcher: in the column of `track`, `row` down.
#[derive(Clone, PartialEq, Debug)]
pub struct Slot {
    pub track: Uid,
    pub row: usize,
    /// The clip it plays, at beat 0, unlinked: no clip on the timeline has its id.
    pub clip: Clip,
}

/// `clip` played from `origin` over and over, as heard from `from` to `to`: a clip of the arranger
/// that starts at `from` and loops the clip's loop, or the whole clip where it has none, in step
/// with where it started, each pass with its fades: at its own ends only where it is heard to start, as it has no end. The whole clip goes round in whole musical steps
/// (see `Clip::natural_loop`), a bar being `bar` beats. Within one pass of a clip without a loop it is
/// that clip, cut short.
pub fn looped(clip: &Clip, bar: f64, origin: f64, from: f64, to: f64) -> Clip {
    let length = (to - from).max(0.0);
    let region = round(clip, bar);
    if clip.active_loop().is_none() && (from - origin).abs() < 1e-9 && length <= region.1 - region.0 + 1e-9 {
        let mut whole = clip.clone();
        whole.start = from;
        if length < clip.length - 1e-9 {
            whole.length = length;
            if length < region.1 - region.0 - 1e-9 {
                whole.fade_out = 0.0;
            }
        }
        return whole;
    }
    let mut out = Clip { loop_region: Some(region), ..clip.clone() };
    if clip.active_loop().is_none() {
        // Each time round it is the whole clip that fades.
        out.loop_fades = (clip.fade_in, clip.fade_out);
        out.fade_in = 0.0;
    } else if (from - origin).abs() > 1e-9 {
        out.fade_in = 0.0;
    }
    out.fade_out = 0.0;
    out.offset = out.content_at(from - origin);
    out.start = from;
    out.length = length;
    out
}

/// What of its content a slot's clip goes round in: its loop, or the whole clip.
fn round(clip: &Clip, bar: f64) -> (f64, f64) {
    clip.active_loop().unwrap_or_else(|| clip.natural_loop(Some(bar)))
}

/// How long a slot's clip takes to come round, a bar being `bar` beats.
pub fn lap(clip: &Clip, bar: f64) -> f64 {
    let (a, b) = round(clip, bar);
    (b - a).max(1e-6)
}

impl Project {
    /// The slot at `row` of `track`'s column, if it holds a clip. Where two people filled the same
    /// one at once, the one filled last.
    pub fn slot(&self, track: Uid, row: usize) -> Option<&Slot> {
        self.slots.iter().rev().find(|s| s.track == track && s.row == row)
    }

    /// The slot whose clip is `id`.
    pub fn slot_of(&self, id: Uid) -> Option<&Slot> {
        self.slots.iter().find(|s| s.clip.id == id)
    }

    /// Makes what the slot's clip `id` plays from `start` to `end` of itself one clip, as `join_range`
    /// does on the timeline: the slot's from then on.
    pub fn join_in_slot(&mut self, id: Uid, start: f64, end: f64) -> Result<(), String> {
        let slot = self.slots.iter().position(|s| s.clip.id == id).ok_or("no slot holds that clip")?;
        let track = self.slots[slot].track;
        let index = self.track_index(track).ok_or("the slot's track is gone")?;
        // On its track alone, in place of what is on the timeline there, which is then put back.
        let timeline = std::mem::replace(&mut self.tracks[index].clips, vec![self.slots[slot].clip.clone()]);
        let made = self.join_range(start, end, &[track]);
        let alone = std::mem::replace(&mut self.tracks[index].clips, timeline);
        let made = made?;
        let joined = alone.into_iter().find(|c| made.contains(&c.id)).ok_or("nothing plays there to join")?;
        self.slots[slot].clip = Clip { id, start: 0.0, ..joined };
        Ok(())
    }

    /// How many rows the launcher shows: those there are (`slot_rows`), and always one empty below
    /// the last filled.
    pub fn launcher_rows(&self) -> usize {
        self.rows_needed().max(self.slot_rows)
    }

    /// The fewest rows it can have: one empty below the last filled, and at least `MIN_ROWS`.
    fn rows_needed(&self) -> usize {
        let shown = |s: &&Slot| self.track(s.track).is_some_and(|t| t.takes_clips());
        self.slots.iter().filter(shown).map(|s| s.row + 2).max().unwrap_or(0).max(MIN_ROWS)
    }

    /// Adds an empty row at the launcher's end.
    pub fn add_launcher_row(&mut self) {
        self.slot_rows = self.launcher_rows() + 1;
    }

    /// Whether the launcher's last row can go: it is empty, and leaves another
    /// empty one below the clips.
    pub fn can_remove_launcher_row(&self) -> bool {
        self.launcher_rows() > self.rows_needed()
    }

    /// Takes the launcher's last row away, if it can go. Says whether it did.
    pub fn remove_launcher_row(&mut self) -> bool {
        let can = self.can_remove_launcher_row();
        if can {
            self.slot_rows = self.launcher_rows() - 1;
        }
        can
    }

    /// Puts `clip` in the slot at `row` of `track`, in place of what it held. Not on a group or a return.
    pub fn set_slot(&mut self, track: Uid, row: usize, clip: Clip) -> Option<Uid> {
        if self.track(track).is_none_or(|t| !t.takes_clips()) {
            return None;
        }
        let clip = Clip { start: 0.0, link: None, muted: false, ..clip };
        let id = clip.id;
        self.slots.retain(|s| !(s.track == track && s.row == row));
        self.slots.push(Slot { track, row, clip });
        Some(id)
    }

    /// Puts the clip of the bank's entry `entry` in the slot at `row` of `track`. Gives the slot
    /// clip's id.
    pub fn fill_slot(&mut self, track: Uid, row: usize, entry: Uid) -> Option<Uid> {
        if self.track(track).is_none_or(|t| !t.takes_clips()) {
            return None;
        }
        let clip = self.clip_from_bank(entry, 0.0)?;
        self.set_slot(track, row, clip)
    }

    /// Empties the slot at `row` of `track`. Says whether it held anything.
    pub fn clear_slot(&mut self, track: Uid, row: usize) -> bool {
        let before = self.slots.len();
        self.slots.retain(|s| !(s.track == track && s.row == row));
        before != self.slots.len()
    }

    /// Moves the clip of slot `from` to slot `to` (track, row), in place of what that held; with
    /// `copy` the clip is copied there, as a clip of its own, and `from` keeps it.
    pub fn move_slot(&mut self, from: (Uid, usize), to: (Uid, usize), copy: bool) -> Option<Uid> {
        if from == to {
            return None;
        }
        let mut clip = self.slot(from.0, from.1)?.clip.clone();
        if copy {
            clip.id = self.new_id();
        }
        let id = self.set_slot(to.0, to.1, clip)?;
        if !copy {
            self.slots.retain(|s| !(s.track == from.0 && s.row == from.1));
        }
        Some(id)
    }

    /// Writes what slot `clip` played from `origin` into the timeline from `from` to `to`, on
    /// `track`, over what was there: a clip of its own kind, looped as it played. Gives its id.
    pub fn take_from_launcher(&mut self, track: Uid, clip: &Clip, origin: f64, from: f64, to: f64) -> Option<Uid> {
        if to - from < 1e-6 {
            return None;
        }
        let index = self.track_index(track).filter(|t| self.tracks[*t].takes_clips())?;
        let mut piece = looped(clip, self.bar(), origin, from, to);
        piece.id = self.new_id();
        let id = piece.id;
        self.tracks[index].clips.push(piece);
        self.settle(&[id]);
        Some(id)
    }
}

/// Gives `clip` content of its own, told by `n`: for tests.
#[cfg(test)]
pub fn fill(clip: &mut Clip, n: u8) {
    use std::sync::Arc;
    use super::{ClipContent, Frame, MediaRef, Note, Stroke};
    match &mut clip.content {
        ClipContent::Midi(m) => {
            m.add(Note::new(60 + n, 0.0, 1.0, 0.8));
        }
        ClipContent::Audio(m) | ClipContent::Video(m) => *m = MediaRef { path: Some(format!("take{n}.wav").into()), id: Some(format!("media{n}")), ..MediaRef::default() },
        ClipContent::Animation(d) => d.frames.push(Frame { beat: n as f64 * 0.5, strokes: Arc::new(vec![Stroke { color: [n, 0, 0, 255], size: 4.0, points: vec![[0.1, 0.2], [0.3, 0.4]], taper: 0.0, erase: false }]), tween: false }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::model::ClipKind;
    use crate::session::Selection;

    /// A project with two tracks and a group, a clip of `kind` in the bank, and its history.
    fn banked(kind: ClipKind) -> (Project, Selection, History, Uid) {
        let mut project = Project::empty();
        project.add_track("Lead");
        project.add_track("Drums");
        let group = project.add_track("Group");
        project.track_mut(group).unwrap().group = true;
        let mut selection = Selection::default();
        let mut history = History::start(&project, &selection, "New");
        let mut clip = project.new_clip(kind, 0.0, 4.0);
        fill(&mut clip, 1);
        let id = clip.id;
        project.tracks[0].clips.push(clip);
        history.commit(&mut project, &selection, false, None);
        project.remove_clips(&[id]);
        history.commit(&mut project, &selection, false, None);
        selection.track = None;
        let entry = project.bank[0].id();
        (project, selection, history, entry)
    }

    #[test]
    fn slots_are_filled_from_the_bank_moved_cleared_and_taken_back() {
        for kind in ClipKind::ALL {
            let (mut project, mut selection, mut history, entry) = banked(kind);
            let (lead, drums, group) = (project.tracks[0].id, project.tracks[1].id, project.tracks[2].id);
            assert_eq!(project.fill_slot(group, 0, entry), None, "{kind:?}: no slots on a group");
            let id = project.fill_slot(lead, 2, entry).unwrap();
            history.commit(&mut project, &selection, false, Some("Fill Slot".into()));
            let slot = project.slot(lead, 2).unwrap().clone();
            assert_eq!((slot.clip.id, slot.clip.kind()), (id, kind));
            assert!(slot.clip.identical(&project.bank[0].clip), "{kind:?}: it plays what the entry was");
            assert!(project.locate_clip(id).is_none(), "{kind:?}: it isn't on the timeline");
            assert_eq!(project.launcher_rows(), MIN_ROWS);
            // Filled again: the new clip is there in its place.
            let again = project.fill_slot(lead, 2, entry).unwrap();
            assert_ne!(again, id);
            assert_eq!(project.slots.len(), 1);
            history.commit(&mut project, &selection, false, Some("Fill Slot".into()));
            // Moved, then copied.
            assert_eq!(project.move_slot((lead, 2), (drums, 9), false), Some(again));
            history.commit(&mut project, &selection, false, Some("Move Slot".into()));
            assert!(project.slot(lead, 2).is_none() && project.slot(drums, 9).is_some());
            assert_eq!(project.launcher_rows(), 11, "{kind:?}: one empty row below the last");
            let copy = project.move_slot((drums, 9), (lead, 0), true).unwrap();
            assert_ne!(copy, again, "{kind:?}: a copy is a clip of its own");
            history.commit(&mut project, &selection, false, Some("Copy Slot".into()));
            assert!(project.clear_slot(drums, 9));
            history.commit(&mut project, &selection, false, Some("Clear Slot".into()));
            assert_eq!(project.slots.len(), 1);
            // Each a step of the history.
            for expect in [2, 1, 1, 1] {
                history.undo(&mut project, &mut selection);
                assert_eq!(project.slots.len(), expect, "{kind:?}");
            }
            assert_eq!(project.slot(lead, 2).map(|s| s.clip.id), Some(id), "{kind:?}");
            history.undo(&mut project, &mut selection);
            assert!(project.slots.is_empty());
            for _ in 0..5 {
                history.redo(&mut project, &mut selection);
            }
            assert_eq!(project.slot(lead, 0).map(|s| s.clip.id), Some(copy), "{kind:?}");
            assert_eq!(project.bank.len(), 1, "{kind:?}: the bank takes nothing in from the launcher");
            // Its track gone, its slots go with it, and come back with it.
            project.remove_track(lead);
            history.commit(&mut project, &selection, false, None);
            assert!(project.slots.is_empty());
            history.undo(&mut project, &mut selection);
            assert_eq!(project.slots.len(), 1);
        }
    }

    #[test]
    fn rows_are_added_at_the_end_and_taken_away_down_to_those_in_use() {
        let (mut project, mut selection, mut history, entry) = banked(ClipKind::Midi);
        let lead = project.tracks[0].id;
        assert!(!project.remove_launcher_row(), "the first eight stay");
        project.add_launcher_row();
        history.commit(&mut project, &selection, false, None);
        assert_eq!((project.launcher_rows(), history.entries().last().unwrap().label.as_str()), (MIN_ROWS + 1, "Clip Launcher Rows"));
        // It is saved, and a step of the history.
        let (read, _) = crate::file::read_document(&crate::file::document(&project, &selection, false)).unwrap();
        assert_eq!(read, project);
        history.undo(&mut project, &mut selection);
        assert_eq!(project.launcher_rows(), MIN_ROWS);
        history.redo(&mut project, &mut selection);
        assert_eq!(project.launcher_rows(), MIN_ROWS + 1);
        // A clip in the last row has an empty one below it, and those above it can't go.
        project.fill_slot(lead, MIN_ROWS, entry);
        assert_eq!(project.launcher_rows(), MIN_ROWS + 2);
        assert!(!project.remove_launcher_row());
        project.add_launcher_row();
        assert_eq!(project.launcher_rows(), MIN_ROWS + 3, "one more than are shown");
        assert!(project.remove_launcher_row() && !project.remove_launcher_row());
        assert_eq!(project.launcher_rows(), MIN_ROWS + 2);
    }

    #[test]
    fn slots_are_saved_with_their_media() {
        let (mut project, selection, _, _) = banked(ClipKind::Midi);
        let lead = project.tracks[0].id;
        for (row, kind) in ClipKind::ALL.into_iter().enumerate() {
            let mut clip = project.new_clip(kind, 0.0, 2.0 + row as f64);
            fill(&mut clip, 10 + row as u8);
            project.set_slot(lead, row, clip);
        }
        let doc = crate::file::document(&project, &selection, false);
        let media = crate::file::media_in(&doc);
        assert!(media.contains(&"media11".to_string()) && media.contains(&"media12".to_string()), "the audio's and the video's: {media:?}");
        let (read, _) = crate::file::read_document(&doc).unwrap();
        assert_eq!(read.slots, project.slots);
        let bytes = crate::file::to_bytes(&project, &selection, None).unwrap();
        let loaded = crate::file::from_bytes(&bytes).unwrap();
        assert_eq!(loaded.project.slots, project.slots);
        assert!(loaded.project.next_id() > project.slots.iter().map(|s| s.clip.id.0).max().unwrap(), "new ids come after the slots'");
    }

    #[test]
    fn a_slot_plays_its_loop_in_step_with_where_it_started() {
        for kind in ClipKind::ALL {
            let mut project = Project::empty();
            let mut clip = project.new_clip(kind, 0.0, 4.0);
            fill(&mut clip, 1);
            // Once through from the start: the clip as it is.
            let once = looped(&clip, 4.0, 8.0, 8.0, 12.0);
            assert_eq!((once.start, once.length, once.offset, once.loop_region), (8.0, 4.0, 0.0, None), "{kind:?}");
            let short = looped(&clip, 4.0, 8.0, 8.0, 10.0);
            assert_eq!((short.length, short.loop_region), (2.0, None));
            // Over and over: looped over the whole clip.
            let long = looped(&clip, 4.0, 8.0, 8.0, 18.0);
            assert_eq!((long.start, long.length, long.loop_region), (8.0, 10.0, Some((0.0, 4.0))), "{kind:?}");
            assert_eq!(long.pieces().len(), 3);
            // Heard from later than it started: where it has got to by then.
            let later = looped(&clip, 4.0, 8.0, 13.0, 20.0);
            assert_eq!((later.start, later.offset), (13.0, 1.0), "{kind:?}");
            let earlier = looped(&clip, 4.0, 8.0, 6.0, 20.0);
            assert_eq!(earlier.offset, 2.0, "{kind:?}: before it, as it would have been");
            // A clip with a loop of its own loops that.
            let mut own = clip.clone();
            own.loop_region = Some((1.0, 2.0));
            own.offset = 1.0;
            let l = looped(&own, 4.0, 0.0, 2.5, 6.0);
            assert_eq!((l.loop_region, l.offset), (Some((1.0, 2.0)), 1.5), "{kind:?}");
        }
        // One that isn't a note value long comes round in time all the same.
        let mut project = Project::empty();
        let clip = project.new_clip(ClipKind::Audio, 0.0, 1.0054);
        let round = looped(&clip, 4.0, 8.0, 8.0, 40.0);
        assert_eq!((round.loop_region, lap(&clip, 4.0)), (Some((0.0, 1.0)), 1.0));
        assert_eq!(round.pieces().last().unwrap().start, 39.0);
        assert_eq!(looped(&clip, 4.0, 8.0, 8.0, 9.0).pieces().len(), 1);
        // A MIDI clip's notes come round with its loop.
        let mut project = Project::empty();
        let mut clip = project.new_clip(ClipKind::Midi, 0.0, 2.0);
        fill(&mut clip, 0);
        let laid: Vec<f64> = looped(&clip, 4.0, 4.0, 4.0, 10.0).laid_notes(&|_| true).iter().map(|n| n.start).collect();
        assert_eq!(laid, [4.0, 6.0, 8.0]);
    }

    #[test]
    fn a_slots_clip_is_edited_where_it_is_and_the_timeline_stays() {
        use crate::history::History;
        use crate::model::{View, Note, ClipContent};
        let mut project = Project::empty();
        let track = project.add_track("Keys");
        let there = project.new_clip(ClipKind::Midi, 0.0, 8.0);
        project.tracks[0].clips.push(there);
        let mut clip = project.new_clip(ClipKind::Midi, 0.0, 4.0);
        let ClipContent::Midi(m) = &mut clip.content else { unreachable!() };
        m.add(Note::new(60, 0.0, 1.0, 0.8));
        let id = project.set_slot(track, 2, clip).unwrap();
        let selection = crate::session::Selection { editor_clip: Some(id), ..Default::default() };
        let mut history = History::start(&project, &selection, "New");
        let timeline = project.tracks.clone();
        let notes = |p: &Project| match &p.slot(track, 2).unwrap().clip.content {
            ClipContent::Midi(m) => m.played(0.0, 64.0).iter().map(|n| (n.pitch, n.start)).collect::<Vec<_>>(),
            _ => unreachable!(),
        };
        assert_eq!((project.clip_track(id).unwrap().id, project.clip(id).unwrap().length), (track, 4.0));
        // Duplicated past its end, it grows: nothing on the timeline is in its way.
        assert_eq!(project.duplicate_time_in(&[id], 0.0, 4.0, View::Alone, false), Some(4.0));
        assert_eq!((notes(&project), project.clip(id).unwrap().length), (vec![(60, 0.0), (60, 4.0)], 8.0));
        assert!(project.silence_time(id, 0.0, 2.0, View::Alone, false));
        assert_eq!(notes(&project), [(60, 4.0)]);
        // What is joined is the slot's clip, from its start.
        project.join_in_slot(id, 4.0, 8.0).unwrap();
        let clip = &project.slot(track, 2).unwrap().clip;
        assert_eq!((clip.id, clip.start, clip.length, notes(&project)), (id, 0.0, 4.0, vec![(60, 0.0)]));
        assert_eq!(project.tracks, timeline);
        history.commit(&mut project, &selection, false, None);
        let mut selection = selection;
        history.undo(&mut project, &mut selection);
        assert_eq!((notes(&project), selection.editor_clip), (vec![(60, 0.0)], Some(id)));
        assert_eq!(project.clip(id).unwrap().length, 4.0);
    }
}
