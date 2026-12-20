//! The clip bank: the latest version of every clip that has been on the timeline, of every kind,
//! kept when the clip is deleted. Copies with the same in them (duplicates, pasted copies, linked
//! clips) are one entry. It is part of the project, so it is saved, shared and taken back with it:
//! each step of the history brings it up to date with the clips that step made or changed (see
//! `History::commit`), so taking a step back takes back what it put in the bank too.

use std::collections::{HashMap, HashSet};

use super::{Clip, Project, Uid};

/// A clip in the bank.
#[derive(Clone, PartialEq, Debug)]
pub struct Banked {
    /// The clip as it was last, at beat 0, unlinked and unmuted. Its id is the entry's own, which
    /// no clip on the timeline has.
    pub clip: Clip,
    /// The clip on the timeline whose edits make the entry anew, while it is there.
    pub follows: Uid,
    /// The track the clip was last on.
    pub track: Uid,
    /// That track's name, once it is gone.
    pub track_name: Option<String>,
}

impl Banked {
    pub fn id(&self) -> Uid {
        self.clip.id
    }
}

/// Whether `a` and `b` are one clip for the bank: the same in them and looped the same, however
/// long they are and wherever they are trimmed, so copies cut to other lengths are one entry.
fn same_clip(a: &Clip, b: &Clip) -> bool {
    a.content == b.content && a.loop_region == b.loop_region
}

/// Whether `b` is the same as `a` to the last: how long, how trimmed, what it is called, its
/// colour and fades. A clip that isn't has changed, and its entry takes its version.
fn same_take(a: &Clip, b: &Clip) -> bool {
    a.identical(b) && a.name == b.name && a.color == b.color && a.fade_in == b.fade_in && a.fade_out == b.fade_out
}

/// `clip` as the bank keeps it, as the entry `id`.
fn banked(clip: &Clip, id: Uid) -> Clip {
    Clip { id, link: None, start: 0.0, muted: false, ..clip.clone() }
}

impl Project {
    pub fn bank_entry(&self, id: Uid) -> Option<&Banked> {
        self.bank.iter().find(|e| e.id() == id)
    }

    /// The clip of the bank's entry `entry`, as a new clip of the project starting at `start`: the
    /// way to put one anywhere (the timeline, a launcher's slot).
    pub fn clip_from_bank(&mut self, entry: Uid, start: f64) -> Option<Clip> {
        let clip = self.bank_entry(entry)?.clip.clone();
        Some(Clip { id: self.new_id(), start, ..clip })
    }

    /// Puts the clip of the bank's entry `entry` on the track at `track` at `beat`: on a new track
    /// in a group dropped on, or at the end with none. Gives the new clip's id.
    pub fn place_from_bank(&mut self, entry: Uid, track: Option<usize>, beat: f64) -> Option<Uid> {
        let clip = self.clip_from_bank(entry, beat.max(0.0))?;
        let index = match track.filter(|t| *t < self.tracks.len()) {
            Some(t) if !self.tracks[t].group => t,
            Some(t) => {
                let group = self.tracks[t].id;
                let id = self.add_track_in(clip.name.clone(), Some(group));
                self.track_index(id)?
            }
            None => {
                self.add_track(clip.name.clone());
                self.tracks.len() - 1
            }
        };
        let id = clip.id;
        self.tracks[index].clips.push(clip);
        Some(id)
    }

    /// Takes the entries `ids` out of the bank. Says how many there were.
    pub fn remove_from_bank(&mut self, ids: &[Uid]) -> usize {
        let before = self.bank.len();
        self.bank.retain(|e| !ids.contains(&e.id()));
        before - self.bank.len()
    }

    /// Brings the bank up to date with the clips made, changed or moved to another track since
    /// `before`, and with the tracks gone since: only those are looked at, so an entry taken out of
    /// the bank stays out until its clip changes again.
    pub fn update_bank(&mut self, before: &Project) {
        let old: HashMap<Uid, (Uid, &Clip)> = before.tracks.iter().flat_map(|t| t.clips.iter().map(move |c| (c.id, (t.id, c)))).collect();
        let changed: Vec<(Uid, &Clip)> = self
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter().map(move |c| (t.id, c)))
            .filter(|(track, c)| old.get(&c.id).is_none_or(|(was, o)| was != track || !same_take(o, c)))
            .collect();
        let gone: Vec<(Uid, &str)> = before.tracks.iter().filter(|t| self.track_index(t.id).is_none()).map(|t| (t.id, t.name.as_str())).collect();
        if changed.is_empty() && gone.is_empty() {
            return;
        }
        let changed: Vec<(Uid, Clip)> = changed.into_iter().map(|(t, c)| (t, c.clone())).collect();
        let gone: Vec<(Uid, String)> = gone.into_iter().map(|(t, n)| (t, n.to_string())).collect();
        for entry in &mut self.bank {
            if let Some((_, name)) = gone.iter().find(|(t, _)| *t == entry.track && entry.track_name.is_none()) {
                entry.track_name = Some(name.clone());
            }
        }
        if changed.is_empty() {
            return;
        }
        let on_timeline: HashSet<Uid> = self.tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.id)).collect();
        // What entries held before they were made anew or taken out: a clip that still has it
        // needs an entry of its own.
        let mut lost: Vec<Clip> = Vec::new();
        // Those followed by an entry first, so an edit makes that entry anew where it is.
        let (followed, rest): (Vec<_>, Vec<_>) = changed.iter().partition(|(_, c)| self.bank.iter().any(|e| e.follows == c.id));
        for (track, clip) in followed.into_iter().chain(rest) {
            let following = self.bank.iter().position(|e| e.follows == clip.id);
            match self.bank.iter().position(|e| same_clip(&e.clip, clip)) {
                Some(same) => {
                    if let Some(f) = following.filter(|f| *f != same) {
                        // It is another entry's clip now: its own is an older version.
                        lost.push(self.bank.remove(f).clip);
                    }
                    let same = self.bank.iter().position(|e| same_clip(&e.clip, clip)).expect("the entry is still there");
                    let entry = &mut self.bank[same];
                    // The version changed last, as long, trimmed and called as it is now.
                    entry.clip = banked(clip, entry.id());
                    if !on_timeline.contains(&entry.follows) {
                        entry.follows = clip.id;
                    }
                    entry.track = *track;
                    entry.track_name = None;
                }
                None => match following {
                    Some(f) => {
                        let entry = &mut self.bank[f];
                        let id = entry.id();
                        lost.push(std::mem::replace(&mut entry.clip, banked(clip, id)));
                        entry.track = *track;
                        entry.track_name = None;
                    }
                    None => {
                        let id = self.new_id();
                        self.bank.push(Banked { clip: banked(clip, id), follows: clip.id, track: *track, track_name: None });
                    }
                },
            }
        }
        if lost.is_empty() {
            return;
        }
        let orphans: Vec<(Uid, Clip)> = self
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter().map(move |c| (t.id, c)))
            .filter(|(_, c)| lost.iter().any(|l| same_clip(l, c)))
            .map(|(t, c)| (t, c.clone()))
            .collect();
        for (track, clip) in orphans {
            if self.bank.iter().any(|e| same_clip(&e.clip, &clip)) {
                continue;
            }
            let id = self.new_id();
            self.bank.push(Banked { clip: banked(&clip, id), follows: clip.id, track, track_name: None });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::history::History;
    use crate::model::{ClipContent, ClipKind, Frame, MediaRef, Note, Stroke};
    use crate::session::Selection;

    /// A project with a track, its history, and what is selected.
    struct Here {
        project: Project,
        selection: Selection,
        history: History,
    }

    impl Here {
        fn new() -> Self {
            let mut project = Project::empty();
            project.add_track("Lead");
            project.add_track("Drums");
            let selection = Selection::default();
            let history = History::start(&project, &selection, "New");
            Self { project, selection, history }
        }

        fn step(&mut self) {
            self.history.commit(&mut self.project, &self.selection, false, None);
        }

        fn undo(&mut self) {
            self.history.undo(&mut self.project, &mut self.selection);
        }

        fn redo(&mut self) {
            self.history.redo(&mut self.project, &mut self.selection);
        }

        /// Puts a clip of `kind` with something of its own in it on track `t`; gives its id.
        fn add(&mut self, t: usize, kind: ClipKind, n: u8) -> Uid {
            let mut clip = self.project.new_clip(kind, 4.0 * n as f64, 4.0);
            fill(&mut clip, n);
            let id = clip.id;
            self.project.tracks[t].clips.push(clip);
            self.step();
            id
        }

        fn clip(&mut self, id: Uid) -> &mut Clip {
            self.project.clip_mut(id).unwrap()
        }

        fn entry_of(&self, id: Uid) -> &Banked {
            let clip = self.project.clip(id).unwrap();
            self.project.bank.iter().find(|e| same_clip(&e.clip, clip)).expect("the clip is in the bank")
        }
    }

    /// Gives `clip` content of its own, told by `n`.
    fn fill(clip: &mut Clip, n: u8) {
        match &mut clip.content {
            ClipContent::Midi(m) => {
                m.add(Note::new(60 + n, 0.0, 1.0, 0.8));
            }
            ClipContent::Audio(m) | ClipContent::Video(m) => *m = MediaRef { path: Some(format!("take{n}.wav").into()), id: Some(format!("media{n}")), ..MediaRef::default() },
            ClipContent::Animation(d) => d.frames.push(Frame { beat: n as f64, strokes: Arc::new(vec![Stroke { color: [n, 0, 0, 255], size: 4.0, points: vec![[0.1, 0.2], [0.3, 0.4]], taper: 0.0, erase: false }]), tween: false }),
        }
    }

    /// Changes what `clip` plays, as an edit of it does.
    fn edit(clip: &mut Clip) {
        match &mut clip.content {
            ClipContent::Midi(m) => {
                m.add(Note::new(72, 2.0, 1.0, 0.5));
            }
            ClipContent::Audio(m) | ClipContent::Video(m) => m.gain = 0.5,
            ClipContent::Animation(d) => d.frames.push(Frame { beat: 3.0, strokes: Arc::new(Vec::new()), tween: true }),
        }
    }

    #[test]
    fn a_clip_stays_in_the_bank_once_it_is_deleted() {
        for kind in ClipKind::ALL {
            let mut here = Here::new();
            let id = here.add(0, kind, 1);
            assert_eq!(here.project.bank.len(), 1, "{kind:?}");
            let entry = here.project.bank[0].clone();
            assert_eq!((entry.follows, entry.track, entry.clip.start, entry.clip.kind()), (id, here.project.tracks[0].id, 0.0, kind));
            assert_ne!(entry.id(), id, "the entry has an id of its own");
            here.project.remove_clips(&[id]);
            here.step();
            assert_eq!(here.project.bank, vec![entry.clone()], "{kind:?}: kept as it was");
            // Taking the deletion back brings the clip, the bank stays.
            here.undo();
            assert!(here.project.clip(id).is_some());
            assert_eq!(here.project.bank, vec![entry], "{kind:?}");
        }
    }

    #[test]
    fn an_entry_is_its_clip_as_it_was_last() {
        for kind in ClipKind::ALL {
            let mut here = Here::new();
            let id = here.add(0, kind, 1);
            let entry = here.project.bank[0].id();
            edit(here.clip(id));
            here.clip(id).name = "Edited".into();
            here.step();
            assert_eq!(here.project.bank.len(), 1, "{kind:?}: one version");
            let banked = &here.project.bank[0];
            assert_eq!(banked.id(), entry, "{kind:?}: the same entry, made anew");
            assert!(banked.clip.identical(here.project.clip(id).unwrap()) && banked.clip.name == "Edited", "{kind:?}");
            // Moved to another track: the entry is under that one.
            let at = here.project.locate_clip(id).unwrap().0;
            here.project.move_clip_to_track(id, 1 - at);
            here.step();
            assert_eq!(here.project.bank[0].track, here.project.tracks[1].id, "{kind:?}");
            // Moved in time only: nothing changes.
            let before = here.project.bank.clone();
            here.clip(id).start += 8.0;
            here.step();
            assert_eq!(here.project.bank, before, "{kind:?}");
        }
    }

    #[test]
    fn copies_with_the_same_in_them_are_one_entry() {
        for kind in ClipKind::ALL {
            let mut here = Here::new();
            let id = here.add(0, kind, 1);
            let mut copies = vec![id];
            for _ in 0..15 {
                copies = here.project.duplicate_clips(&[*copies.last().unwrap()]);
                here.step();
            }
            assert_eq!(here.project.tracks[0].clips.len(), 16);
            assert_eq!(here.project.bank.len(), 1, "{kind:?}: a loop duplicated 16 times shows once");
            // A copy edited is a clip of its own; the one copied from stays.
            let copy = copies[0];
            edit(here.clip(copy));
            here.step();
            assert_eq!(here.project.bank.len(), 2, "{kind:?}");
            assert_eq!(here.entry_of(copy).follows, copy);
            assert_eq!(here.entry_of(id).follows, id);
            // Edited back to the same: one entry again.
            let original = here.project.clip(id).unwrap().content.clone();
            here.clip(copy).content = original;
            here.step();
            assert_eq!(here.project.bank.len(), 1, "{kind:?}");
            // The original edited while a copy still has what it had: that stays in the bank.
            edit(here.clip(id));
            here.step();
            assert_eq!(here.project.bank.len(), 2, "{kind:?}");
            assert!(here.project.tracks[0].clips.iter().all(|c| here.project.bank.iter().any(|e| same_clip(&e.clip, c))), "{kind:?}: every clip on the timeline is in it");
        }
    }

    #[test]
    fn copies_cut_to_other_lengths_are_one_entry_as_trimmed_last() {
        for kind in ClipKind::ALL {
            let mut here = Here::new();
            let id = here.add(0, kind, 1);
            let copy = here.project.duplicate_clips(&[id])[0];
            here.step();
            let full = here.project.clip(id).unwrap().length;
            let cut = here.clip(copy);
            cut.length = full / 2.0;
            cut.offset = full / 4.0;
            here.step();
            assert_eq!(here.project.bank.len(), 1, "{kind:?}: a copy cut shorter is the same clip");
            let entry = &here.project.bank[0];
            assert_eq!((entry.clip.length, entry.clip.offset), (full / 2.0, full / 4.0), "{kind:?}: the entry is the version cut last");
            here.clip(id).length = full * 2.0;
            here.step();
            assert_eq!(here.project.bank.len(), 1, "{kind:?}");
            assert_eq!(here.project.bank[0].clip.length, full * 2.0, "{kind:?}: and then the one made longer");
            // Taking the step back gives the entry back the version it had.
            here.undo();
            assert_eq!(here.project.bank[0].clip.length, full / 2.0, "{kind:?}");
        }
    }

    #[test]
    fn linked_clips_edited_are_one_entry_made_anew() {
        for kind in ClipKind::ALL {
            let mut here = Here::new();
            let id = here.add(0, kind, 1);
            let entry = here.project.bank[0].id();
            let copy = here.project.duplicate_clips(&[id])[0];
            here.project.link_clips(&[id, copy]);
            here.step();
            let before = std::collections::HashMap::from([(id, here.project.clip(id).unwrap().shared()), (copy, here.project.clip(copy).unwrap().shared())]);
            edit(here.clip(copy));
            here.project.sync_links(&before);
            here.step();
            assert_eq!(here.project.bank.len(), 1, "{kind:?}");
            assert_eq!(here.project.bank[0].id(), entry, "{kind:?}: the same entry");
            assert!(here.project.bank[0].clip.identical(here.project.clip(id).unwrap()));
            assert_eq!(here.project.bank[0].clip.link, None, "the bank keeps no links");
        }
    }

    #[test]
    fn the_bank_follows_the_history() {
        let mut here = Here::new();
        let id = here.add(0, ClipKind::Midi, 1);
        assert_eq!(here.history.entries().last().unwrap().label, "Add Clip", "the bank says nothing of its own");
        here.undo();
        assert!(here.project.bank.is_empty(), "taking back the clip takes back its entry");
        here.redo();
        assert_eq!(here.project.bank.len(), 1);
        edit(here.clip(id));
        here.step();
        let edited = here.project.bank[0].clip.clone();
        here.undo();
        assert!(here.project.bank[0].clip.identical(here.project.clip(id).unwrap()), "the entry goes back with its clip");
        here.redo();
        assert_eq!(here.project.bank[0].clip, edited);
        // Taken out of the bank, as a step of its own.
        let entry = here.project.bank[0].id();
        assert_eq!(here.project.remove_from_bank(&[entry]), 1);
        here.step();
        assert_eq!(here.history.entries().last().unwrap().label, "Remove from Clip Bank");
        assert!(here.project.bank.is_empty(), "it stays out while its clip is on the timeline as it was");
        here.clip(id).start += 4.0;
        here.step();
        assert!(here.project.bank.is_empty());
        here.undo();
        here.undo();
        assert_eq!(here.project.bank.len(), 1);
        here.redo();
        here.redo();
        // Edited again, it is back.
        edit(here.clip(id));
        here.step();
        assert_eq!(here.project.bank.len(), 1);
    }

    #[test]
    fn a_gone_track_is_named_by_its_last_name() {
        let mut here = Here::new();
        here.add(1, ClipKind::Audio, 1);
        here.project.tracks[1].name = "Breaks".into();
        here.step();
        assert_eq!(here.project.bank[0].track_name, None);
        let track = here.project.tracks[1].id;
        here.project.remove_track(track);
        here.step();
        assert_eq!((here.project.bank[0].track, here.project.bank[0].track_name.as_deref()), (track, Some("Breaks")));
        here.undo();
        assert_eq!(here.project.bank[0].track_name, None);
    }

    #[test]
    fn a_clip_from_the_bank_is_new_and_the_same() {
        for kind in ClipKind::ALL {
            let mut here = Here::new();
            let id = here.add(0, kind, 1);
            let entry = here.project.bank[0].id();
            here.project.remove_clips(&[id]);
            here.step();
            let placed = here.project.place_from_bank(entry, Some(1), 6.0).unwrap();
            here.step();
            let clip = here.project.clip(placed).unwrap().clone();
            assert_ne!(placed, id);
            assert_eq!((clip.start, clip.kind(), here.project.locate_clip(placed).unwrap().0), (6.0, kind, 1));
            assert_eq!(here.project.bank.len(), 1, "{kind:?}: it is the same entry");
            assert_eq!((here.project.bank[0].follows, here.project.bank[0].track), (placed, here.project.tracks[1].id), "{kind:?}: which follows the clip now");
            assert_eq!(here.history.entries().last().unwrap().ops.len(), 3, "{kind:?}: the clip, and what the entry follows and where");
            // Under the last track it makes a new one.
            let below = here.project.place_from_bank(entry, None, 0.0).unwrap();
            assert_eq!((here.project.tracks.len(), here.project.locate_clip(below).unwrap().0), (3, 2));
            here.step();
            // Its edits make the entry anew, as it was the one dropped.
            edit(here.clip(placed));
            here.step();
            assert_eq!(here.project.bank.len(), 2, "{kind:?}: the other copy keeps what it had");
            assert_eq!(here.project.bank.iter().find(|e| e.id() == entry).unwrap().follows, placed);
        }
    }

    #[test]
    fn the_bank_is_saved_with_the_media_of_deleted_clips() {
        let mut here = Here::new();
        let mut ids = Vec::new();
        for (n, kind) in ClipKind::ALL.into_iter().enumerate() {
            ids.push(here.add(n % 2, kind, n as u8 + 1));
        }
        here.project.remove_clips(&ids);
        let track = here.project.tracks[1].id;
        here.project.remove_track(track);
        here.step();
        assert_eq!(here.project.bank.len(), 4);
        let doc = crate::file::document(&here.project, &here.selection, false);
        let media = crate::file::media_in(&doc);
        assert_eq!(media, vec!["media2".to_string(), "media3".to_string()], "the audio's and the video's");
        let (read, _) = crate::file::read_document(&doc).unwrap();
        assert_eq!(read.bank, here.project.bank);
        let bytes = crate::file::to_bytes(&here.project, &here.selection, Some(&here.history)).unwrap();
        let loaded = crate::file::from_bytes(&bytes).unwrap();
        assert_eq!(loaded.project.bank, here.project.bank);
        assert!(loaded.project.next_id() > here.project.bank.iter().map(|e| e.id().0).max().unwrap(), "new ids come after the bank's");
    }
}
