//! Working on part of what a clip plays: copying a range of its time, putting it elsewhere, making
//! it silent, duplicating, joining and reversing it, and the same for picked slices. The clip does it
//! whatever slices, gaps between them, crossfades and loops the range runs over, so nothing that works
//! on clips deals with those itself. `Clip`'s methods are what the rest of the app uses; under them,
//! `ClipContent`'s do it for each kind of clip.

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::clip::{Clip, ClipContent, CompSegment, Note, fresh_note_id};
use super::note_ops::NoteLayer;
use super::time_ranges::View;
use super::NextId;

/// What one slice plays, taken with it when it is copied: a MIDI clip's notes or a drawing's frames
/// from its start, or for a file, or a warped drawing, nothing to copy: its slices play the same.
#[derive(Clone, PartialEq, Debug)]
pub enum Material {
    Notes(Vec<Note>),
    Frames(Vec<super::Frame>),
    /// The file the slices play (none for a warped drawing's frames).
    Shared(Option<PathBuf>),
}

impl Material {
    /// A drawing with nothing drawn.
    fn blank_frame() -> Self {
        Material::Frames(vec![super::Frame { beat: 0.0, strokes: Default::default(), tween: false }])
    }
}

/// Slices copied, each with what it plays.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct SliceBoard {
    pub slices: Vec<super::Slice>,
    pub material: Vec<Material>,
    /// The beat of the content they were copied from that a paste puts where it pastes.
    pub origin: f64,
    /// The clip they were copied from: pasted back into it, they play the same material, linked.
    pub from: Option<super::Uid>,
}

/// A stretch of a clip's content copied: what plays there as written, to paste as notes or frames
/// (none for a file, which can't be written), and as slices with what they play, to paste sliced;
/// with the layers over it. All from its start.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct RangeBoard {
    pub length: f64,
    pub played: Option<Material>,
    pub sliced: SliceBoard,
    pub layers: Vec<NoteLayer>,
    /// Which take the notes played from over the range, an unsliced MIDI clip's (0 the drawn
    /// notes): pasted back into that clip, they go into those takes, which the comp picks there.
    pub takes: Vec<CompSegment>,
    /// The clip it was taken from no longer has it as material (see `ClipContent::delete_range`):
    /// pasted sliced there too, it brings its own.
    pub gone: bool,
}

impl RangeBoard {
    /// `boards`, each from its beat on, as one of `length`, silent between them.
    pub(super) fn laid(boards: Vec<(f64, RangeBoard)>, length: f64) -> RangeBoard {
        let from = boards.first().and_then(|b| b.1.sliced.from).filter(|f| boards.iter().all(|b| b.1.sliced.from == Some(*f)));
        let mut one = RangeBoard { length, sliced: SliceBoard { from, ..Default::default() }, ..Default::default() };
        let written = !boards.is_empty() && boards.iter().all(|b| b.1.played.is_some());
        for (at, b) in boards {
            match (&mut one.played, b.played.filter(|_| written)) {
                (Some(Material::Notes(all)), Some(Material::Notes(notes))) => all.extend(notes.into_iter().map(|n| Note { start: n.start + at, ..n })),
                (Some(Material::Frames(all)), Some(Material::Frames(frames))) => all.extend(frames.into_iter().map(|f| super::Frame { beat: f.beat + at, ..f })),
                (played, Some(Material::Notes(notes))) => *played = Some(Material::Notes(notes.into_iter().map(|n| Note { start: n.start + at, ..n }).collect())),
                (played, Some(Material::Frames(frames))) => {
                    // Nothing shows before the first.
                    let blank = (at > 1e-9).then(|| super::Frame { beat: 0.0, strokes: Default::default(), tween: false });
                    *played = Some(Material::Frames(blank.into_iter().chain(frames.into_iter().map(|f| super::Frame { beat: f.beat + at, ..f })).collect()));
                }
                _ => {}
            }
            if let Some(Material::Frames(all)) = &mut one.played
                && at + b.length < length - 1e-9
            {
                all.push(super::Frame { beat: at + b.length, strokes: Default::default(), tween: false });
            }
            one.sliced.slices.extend(b.sliced.slices.into_iter().map(|s| super::Slice { start: s.start - b.sliced.origin + at, ..s }));
            one.sliced.material.extend(b.sliced.material);
            one.layers.extend(b.layers.into_iter().map(|l| NoteLayer { start: l.start + at, end: l.end + at, ..l }));
            one.takes.extend(b.takes.into_iter().map(|t| CompSegment { start: t.start + at, end: t.end + at, ..t }));
        }
        // A part starting where another ends shows from there, not the end of that one.
        if let Some(Material::Frames(all)) = &mut one.played {
            let next: Vec<f64> = all.iter().skip(1).map(|f| f.beat).chain([f64::INFINITY]).collect();
            let mut next = next.into_iter();
            all.retain(|f| next.next().is_none_or(|n| n > f.beat + 1e-9));
        }
        one
    }

    /// Whether what it plays can play in `content`.
    pub(super) fn fits(&self, content: &ClipContent) -> bool {
        content.fits(&self.sliced)
    }
}

/// What a clip's time ranges and slices are worked on through: ranges are beats of its content, and
/// whatever borders, gaps, crossfades and loops of slices they run over are dealt with here.
impl Clip {
    /// The stretches of its content `view` shows from `start` to `end` of the song, in the order of
    /// its content, those that share part of it (in passes of its loop) as one.
    pub fn content_ranges(&self, start: f64, end: f64, view: View) -> Vec<(f64, f64)> {
        let mut found: Vec<(f64, f64)> = self.stretches(start, end, view).iter().map(|s| (s.content, s.content + s.length)).collect();
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut ranges: Vec<(f64, f64)> = Vec::new();
        for (a, b) in found {
            match ranges.last_mut() {
                Some(last) if a < last.1 - 1e-9 => last.1 = last.1.max(b),
                _ => ranges.push((a, b)),
            }
        }
        ranges
    }

    /// Its content from `a` to `b` copied, the slices marked as its own.
    pub fn copy_range(&self, a: f64, b: f64) -> RangeBoard {
        let mut board = self.content.copy_range(a, b);
        board.sliced.from = Some(self.id);
        board
    }

    /// Puts what was copied at `at` of its content, over what was there: as written (notes or
    /// frames), or `sliced`, as slices, which play the same material as those copied in the clip
    /// they came from. What was silent is silent there, the layers over it come along, with new
    /// ids, and a loop ending before it grows to take it in. Says whether anything was pasted.
    pub fn paste_range(&mut self, board: &RangeBoard, at: f64, sliced: bool, ids: &mut NextId) -> bool {
        // Cut out of it as written, its slices have nothing left to share with it.
        let linked = board.sliced.from == Some(self.id) && !(sliced && board.gone);
        let before = self.loop_region;
        self.grow_loop_to(at + board.length);
        if !self.content.paste_range(board, at, self.visible_content(), sliced, linked) {
            self.loop_region = before;
            return false;
        }
        if let ClipContent::Midi(m) = &mut self.content {
            m.layers.extend(board.layers.iter().map(|l| NoteLayer { id: ids.give(), start: l.start + at, end: l.end + at, ..l.clone() }));
        }
        true
    }

    /// Makes it silent from `start` to `end` of the song, as long as it was: what plays there
    /// deleted, or `sliced`, only no slice left there. Says whether it could: a file with nothing
    /// left to play stays as it was.
    pub fn silence(&mut self, start: f64, end: f64, view: View, sliced: bool) -> bool {
        let extent = self.visible_content();
        let mut content = self.content.clone();
        let done = self.content_ranges(start, end, view).into_iter().all(|(a, b)| if sliced { content.open_range(a, b, extent) } else { content.delete_range(a, b, extent) });
        if done {
            self.content = content;
        }
        done
    }

    /// Plays it backwards from `start` to `end` of the song. Says whether it plays there.
    pub fn reverse_range(&mut self, start: f64, end: f64, view: View) -> bool {
        let ranges = self.content_ranges(start, end, view);
        for (a, b) in &ranges {
            self.reverse_content(*a, *b);
        }
        !ranges.is_empty()
    }

    pub fn reverse_content(&mut self, a: f64, b: f64) {
        let extent = self.visible_content();
        self.content.slices_mut().reverse(a, b, extent);
    }

    /// Makes its content from `a` to `b` one slice (see `join_slices`). Gives the slice's id: none
    /// where it can't be one, and then it stays as it was.
    pub fn join_range(&mut self, a: f64, b: f64) -> Option<u32> {
        let (extent, before) = (self.visible_content(), self.content.slices().clone());
        let joined = self.content.slice_range(a, b, extent);
        if joined.is_none() {
            *self.content.slices_mut() = before;
        }
        joined
    }

    /// Makes each stretch of its content `view` shows from `start` to `end` of the song one slice.
    /// Says whether any could be.
    pub fn join_time(&mut self, start: f64, end: f64, view: View) -> bool {
        self.content_ranges(start, end, view).into_iter().filter(|(a, b)| self.join_range(*a, *b).is_some()).count() > 0
    }

    /// Cuts the slices playing at `start` and `end` of the song, where `view` shows it there. Says
    /// whether it cut any.
    pub fn cut_time(&mut self, start: f64, end: f64, view: View) -> bool {
        let shown = self.stretches(start, end, view);
        let edges = [shown.first().map(|s| s.content), shown.last().map(|s| s.content + s.length)];
        edges.into_iter().flatten().filter(|at| self.cut_slice(*at)).count() > 0
    }

    /// Cuts the slice playing at `at` of its content in two there. Says whether it did.
    pub fn cut_slice(&mut self, at: f64) -> bool {
        let (extent, before) = (self.visible_content(), self.content.slices().clone());
        let cut = self.content.slices_mut().cut(at, extent).is_some();
        if !cut {
            *self.content.slices_mut() = before;
        }
        cut
    }

    /// Its slices `ids` copied, marked as its own (see `SliceBoard::from`).
    pub fn copy_slices(&self, ids: &BTreeSet<u32>) -> SliceBoard {
        SliceBoard { from: Some(self.id), ..self.content.copy_slices(ids) }
    }

    /// Puts copied slices from `at` of its content on, over what is there and not between them:
    /// playing the same material as those copied in the clip they came from, elsewhere a copy of
    /// their own. Gives the new slices' ids.
    pub fn paste_slices(&mut self, board: &SliceBoard, at: f64) -> Vec<u32> {
        let extent = self.visible_content();
        self.content.paste_slices(board, at, extent, board.from == Some(self.id))
    }

    /// Takes slices `ids` away, leaving nothing in their place. Says whether any was there.
    pub fn remove_slices(&mut self, ids: &BTreeSet<u32>) -> bool {
        let slices = self.content.slices_mut();
        ids.iter().filter(|id| slices.remove(**id)).count() > 0
    }

    /// Joins slices `ids` into one (see `ClipContent::join_slices`). Gives its id.
    pub fn join_slices(&mut self, ids: &[u32]) -> Option<u32> {
        self.content.join_slices(ids)
    }

    /// Gives slices `ids` each a copy of what it plays of its own. Says whether any got one.
    pub fn unlink_slices(&mut self, ids: impl IntoIterator<Item = u32>) -> bool {
        ids.into_iter().filter(|id| self.content.unlink_slice(*id)).count() > 0
    }

    /// Fills the gap at `at` of its content with a slice playing material of its own, nothing yet.
    /// Says whether there was one to fill.
    pub fn fill_gap(&mut self, at: f64) -> bool {
        let (extent, past) = (self.visible_content(), self.content.material_end());
        self.content.slices_mut().fill_gap(at, extent, past).is_some()
    }

    /// Makes a looped clip's loop reach `end` of its content, so what was put there plays.
    fn grow_loop_to(&mut self, end: f64) {
        if let Some((a, b)) = self.active_loop()
            && end > b + 1e-9
        {
            self.loop_region = Some((a, end));
        }
    }
}

/// What a clip's slices play from, shared by every kind of clip: copying slices with it, setting it
/// down for slices of their own, and giving a slice a copy of its own.
impl ClipContent {
    /// The material from `a` to `b` of what the slices play from, starting at 0.
    pub fn material(&self, a: f64, b: f64) -> Material {
        match self {
            ClipContent::Midi(m) => Material::Notes(
                m.comped()
                    .into_iter()
                    .filter(|n| n.start < b - 1e-9 && n.end() > a + 1e-9)
                    .enumerate()
                    .map(|(i, n)| {
                        let mut part = if n.start < a { n.split_at(a).1 } else { n };
                        if part.end() > b {
                            part = part.split_at(b).0;
                        }
                        Note { id: i as u32 + 1, start: part.start - a, ..part }
                    })
                    .collect(),
            ),
            ClipContent::Animation(d) if !d.warped() => {
                // The frame showing at the start, then those changing inside.
                let mut frames: Vec<super::Frame> = d.strokes_at(a).map(|strokes| super::Frame { beat: 0.0, strokes, tween: false }).into_iter().collect();
                frames.extend(d.frames.iter().filter(|f| f.beat > a + 1e-9 && f.beat < b - 1e-9).map(|f| super::Frame { beat: f.beat - a, ..f.clone() }));
                Material::Frames(frames)
            }
            ClipContent::Animation(_) => Material::Shared(None),
            ClipContent::Audio(m) | ClipContent::Video(m) => Material::Shared(m.path.clone()),
        }
    }

    /// Where everything written that its slices can play from has ended.
    fn material_end(&self) -> f64 {
        match self {
            ClipContent::Midi(m) => m.material_end(),
            ClipContent::Animation(d) => d.frames.last().map_or(0.0, |f| f.beat),
            _ => 0.0,
        }
    }

    /// Sets `material`, `length` of it, down past everything the slices play from: where it starts.
    /// None when it is shared (a file), which the slices play where it is.
    fn place_material(&mut self, material: &Material, length: f64) -> Option<f64> {
        let past = self.material_end();
        match (self, material) {
            (ClipContent::Midi(m), Material::Notes(notes)) => {
                let start = m.slices.fresh_material(length, past);
                for n in notes {
                    let id = fresh_note_id(&m.notes);
                    m.notes.push(Note { id, start: start + n.start, ..n.clone() });
                }
                Some(start)
            }
            (ClipContent::Animation(d), Material::Frames(frames)) => {
                let start = d.slices.fresh_material(length, past);
                d.frames.extend(frames.iter().map(|f| super::Frame { beat: start + f.beat, ..f.clone() }));
                d.sort();
                Some(start)
            }
            _ => None,
        }
    }

    /// Copies of slices `ids`, each with what it plays.
    pub(super) fn copy_slices(&self, ids: &BTreeSet<u32>) -> SliceBoard {
        let slices: Vec<super::Slice> = self.slices().iter().filter(|s| ids.contains(&s.id)).copied().collect();
        let material = slices.iter().map(|s| self.material(s.source, s.source_end())).collect();
        let origin = slices.iter().map(|s| s.start).fold(f64::INFINITY, f64::min);
        SliceBoard { slices, material, origin, from: None }
    }

    /// The content from `a` to `b` copied (see `RangeBoard`).
    pub(super) fn copy_range(&self, a: f64, b: f64) -> RangeBoard {
        use super::slices::Span;
        let played = match self {
            ClipContent::Midi(m) => {
                let comped = m.comped();
                let heard = if m.slices.is_empty() { comped } else { m.slices.notes(&comped, a, b) };
                Some(Material::Notes(
                    heard
                        .into_iter()
                        .filter(|n| n.start >= a - 1e-9 && n.start < b - 1e-9)
                        .enumerate()
                        .map(|(i, n)| {
                            let n = if n.end() > b { n.split_at(b).0 } else { n };
                            Note { id: i as u32 + 1, start: n.start - a, ..n }
                        })
                        .collect(),
                ))
            }
            ClipContent::Animation(d) if d.slices.is_empty() && !d.warped() => Some(self.material(a, b)),
            _ => None,
        };
        // As slices: the clip's there, cut to the range, or one playing it as it is.
        let slices: Vec<super::Slice> = if self.slices().is_empty() {
            vec![super::Slice { id: 0, start: a, length: b - a, source: a, reversed: false, fade_in: 0.0, fade_out: 0.0, crossfade: 0.0 }]
        } else {
            self.slices()
                .iter()
                .filter(|s| s.start < b - 1e-9 && s.end() > a + 1e-9)
                .map(|s| s.part(s.start.max(a), s.end().min(b)))
                // A crossfade with what plays before the range stays there.
                .map(|s| if s.start > a + 1e-9 { s } else { super::Slice { crossfade: 0.0, ..s } })
                .collect()
        };
        let material = slices.iter().map(|s| self.material(s.source, s.source_end())).collect();
        let layers = match self {
            ClipContent::Midi(m) => m
                .layers
                .iter()
                .filter(|l| l.start < b - 1e-9 && l.end > a + 1e-9)
                .map(|l| NoteLayer { start: l.start.max(a) - a, end: l.end.min(b) - a, ..l.clone() })
                .collect(),
            _ => Vec::new(),
        };
        let takes = match self {
            ClipContent::Midi(m) if m.slices.is_empty() => m.comp_over(a, b),
            _ => Vec::new(),
        };
        RangeBoard { length: b - a, played, sliced: SliceBoard { slices, material, origin: a, from: None }, layers, takes, gone: false }
    }

    /// Pastes `board` at `at` of the content: as written, notes or frames over what was there, or
    /// `sliced`, as slices (see `paste_slices`, and `linked`). What can't be written (a file, a
    /// sliced or warped drawing) pastes sliced. The content runs over `extent`. Says whether
    /// anything was pasted. The layers are the clip's to add (see `Clip::paste_range`).
    pub(super) fn paste_range(&mut self, board: &RangeBoard, at: f64, extent: (f64, f64), sliced: bool, linked: bool) -> bool {
        match (sliced, &board.played, &mut *self) {
            (false, Some(Material::Notes(notes)), ClipContent::Midi(_)) => {
                self.unlink_inside(at, at + board.length);
                let ClipContent::Midi(m) = self else { return false };
                m.write_notes(at, board.length, notes, extent, if linked { &board.takes } else { &[] })
            }
            (false, Some(Material::Frames(frames)), ClipContent::Animation(d)) if d.slices.is_empty() && !d.warped() => {
                let end = at + board.length;
                // What shows after the range shows on there as it did.
                let after = d.strokes_at(end);
                d.frames.retain(|f| f.beat < at - 1e-9 || f.beat >= end - 1e-9);
                if let Some(strokes) = after.filter(|_| !d.frames.iter().any(|f| (f.beat - end).abs() < 1e-9)) {
                    d.frames.push(super::Frame { beat: end, strokes, tween: false });
                }
                d.frames.extend(frames.iter().map(|f| super::Frame { beat: at + f.beat, ..f.clone() }));
                d.sort();
                true
            }
            _ => self.paste_sliced(board, at, extent, linked),
        }
    }

    fn paste_sliced(&mut self, board: &RangeBoard, at: f64, extent: (f64, f64), linked: bool) -> bool {
        // Where no slice plays in the range, nothing plays where it goes either.
        if board.sliced.slices.is_empty() {
            return self.open_range(at, at + board.length, extent);
        }
        if !self.fits(&board.sliced) {
            return false;
        }
        self.slices_mut().open(at, at + board.length, extent);
        self.place_slices(&board.sliced, at, linked);
        true
    }

    /// Makes the content from `a` to `b` silent, the rest playing as it did. Notes and frames go
    /// from what plays there; a file, or a sliced or warped drawing, which can't be written, is
    /// opened there (see `open_range`). Says whether it could.
    pub(super) fn delete_range(&mut self, a: f64, b: f64, extent: (f64, f64)) -> bool {
        match self {
            ClipContent::Midi(m) => {
                m.delete_range(a, b - a);
                true
            }
            ClipContent::Animation(d) if d.slices.is_empty() && !d.warped() => {
                let blank = RangeBoard { length: b - a, played: Some(Material::blank_frame()), ..Default::default() };
                self.paste_range(&blank, a, extent, false, false)
            }
            _ => self.open_range(a, b, extent),
        }
    }

    /// Leaves no slice from `a` to `b` of the content, what the slices play staying as it is (see
    /// `Slices::open`). Notes or frames of which no slice would be left get one of their own there,
    /// with nothing in it. Says whether it could: a file nothing of which would be left stays as it was.
    pub(super) fn open_range(&mut self, a: f64, b: f64, extent: (f64, f64)) -> bool {
        let before = self.slices().clone();
        if self.slices_mut().open(a, b, extent) {
            return true;
        }
        let nothing = match self {
            ClipContent::Midi(_) => Material::Notes(Vec::new()),
            _ => Material::blank_frame(),
        };
        match self.place_material(&nothing, b - a) {
            Some(start) => {
                self.slices_mut().insert(a, b - a, start);
                true
            }
            None => {
                *self.slices_mut() = before;
                false
            }
        }
    }

    /// Of the slices playing the same material from `a` to `b`, gives all but the first a copy of
    /// their own, so what is written into one there isn't heard in another.
    fn unlink_inside(&mut self, a: f64, b: f64) {
        let parts: Vec<(Option<u32>, (f64, f64))> = self.slices().parts(a, b).into_iter().map(|(g, s)| (s.map(|s| s.id), g.source())).collect();
        for (i, (id, (lo, hi))) in parts.iter().enumerate() {
            if let Some(id) = id
                && parts[..i].iter().any(|(_, (from, to))| *from < hi - 1e-9 && *to > lo + 1e-9)
            {
                self.unlink_slice(*id);
            }
        }
    }

    /// Pastes `board` from `at` of the content, over what is there. `linked`, into the clip they
    /// were copied from, the slices play the same material as the ones copied, as duplicates do;
    /// otherwise each gets a copy of what it plays of its own (a file's slices play the same file,
    /// so they go only into a clip of it). The content runs over `extent` when the clip isn't sliced
    /// yet. Gives the new slices' ids.
    pub(super) fn paste_slices(&mut self, board: &SliceBoard, at: f64, extent: (f64, f64), linked: bool) -> Vec<u32> {
        if !self.fits(board) || board.slices.is_empty() {
            return Vec::new();
        }
        self.slices_mut().begin(extent);
        self.place_slices(board, at, linked)
    }

    /// Whether what `board`'s slices play can play here.
    fn fits(&self, board: &SliceBoard) -> bool {
        let file = match self {
            ClipContent::Audio(m) | ClipContent::Video(m) => Some(&m.path),
            _ => None,
        };
        board.material.iter().all(|m| match m {
            Material::Shared(Some(path)) => file.is_some_and(|f| f.as_ref() == Some(path)),
            Material::Shared(None) => matches!(self, ClipContent::Animation(_)),
            Material::Notes(_) => matches!(self, ClipContent::Midi(_)),
            Material::Frames(_) => matches!(self, ClipContent::Animation(_)),
        })
    }

    fn place_slices(&mut self, board: &SliceBoard, at: f64, linked: bool) -> Vec<u32> {
        let mut placed = Vec::new();
        for (s, m) in board.slices.iter().zip(&board.material) {
            let mut s = *s;
            if !linked && let Some(start) = self.place_material(m, s.length) {
                s.source = start;
            }
            placed.push(s);
        }
        self.slices_mut().paste_from(&placed, at, board.origin)
    }

    /// Joins slices `ids` into one (see `Slices::join`). A MIDI clip's slices that don't play on from
    /// each other join as what they play: the notes heard over them set down as material of the
    /// joined slice's own. Gives the joined slice's id: none when they can't be joined (a file's or
    /// a drawing's slices that don't play on from each other).
    pub(super) fn join_slices(&mut self, ids: &[u32]) -> Option<u32> {
        if let Some(id) = self.slices_mut().join(ids, None) {
            return Some(id);
        }
        let ClipContent::Midi(m) = &*self else { return None };
        let picked: Vec<super::Slice> = m.slices.iter().filter(|s| ids.contains(&s.id)).copied().collect();
        if picked.len() < 2 {
            return None;
        }
        let a = picked.iter().map(|s| s.start).fold(f64::INFINITY, f64::min);
        let b = picked.iter().map(|s| s.end()).fold(f64::NEG_INFINITY, f64::max);
        let heard: Vec<Note> = m
            .slices
            .notes(&m.comped(), a, b)
            .into_iter()
            .filter(|n| n.start >= a - 1e-9 && n.start < b - 1e-9)
            .map(|n| {
                let n = if n.end() > b { n.split_at(b).0 } else { n };
                Note { start: n.start - a, ..n }
            })
            .collect();
        let source = self.place_material(&Material::Notes(heard), b - a)?;
        self.slices_mut().join(ids, Some(source))
    }

    /// Makes the content from `a` to `b` one slice: cut at both, the slices between joined (see
    /// `join_slices`). The content runs over `extent` when the clip isn't sliced yet. Gives the
    /// slice's id: none where it can't be one (a file's slices there that don't play on).
    pub(super) fn slice_range(&mut self, a: f64, b: f64, extent: (f64, f64)) -> Option<u32> {
        let slices = self.slices_mut();
        slices.begin(extent);
        slices.cut(a, extent);
        slices.cut(b, extent);
        let inside: Vec<u32> = slices.iter().filter(|s| s.start >= a - 1e-9 && s.end() <= b + 1e-9).map(|s| s.id).collect();
        match inside[..] {
            [only] => Some(only),
            [] => None,
            _ => self.join_slices(&inside),
        }
    }

    /// Gives slice `id` a copy of what it plays of its own, so editing it no longer changes the
    /// slices it shared that with. Says whether it did: a file's slices play the file as it is.
    pub(super) fn unlink_slice(&mut self, id: u32) -> bool {
        let Some(s) = self.slices().get(id).copied() else { return false };
        let material = self.material(s.source, s.source_end());
        let Some(start) = self.place_material(&material, s.length) else { return false };
        self.slices_mut().slip_to(id, start)
    }
}

#[cfg(test)]
mod material_tests {
    use super::*;
    use crate::model::{MediaRef, MidiData};

    fn sliced() -> ClipContent {
        let mut m = MidiData { notes: vec![Note { id: 1, ..Note::new(60, 0.5, 0.5, 0.8) }, Note { id: 2, ..Note::new(64, 2.5, 0.5, 0.8) }], ..Default::default() };
        m.slices.cut(2.0, (0.0, 4.0));
        ClipContent::Midi(m)
    }

    fn played(c: &ClipContent) -> Vec<(u8, f64)> {
        let ClipContent::Midi(m) = c else { unreachable!() };
        m.played(0.0, 16.0).iter().map(|n| (n.pitch, n.start)).collect()
    }

    fn raise_first(c: &mut ClipContent) {
        let ClipContent::Midi(m) = c else { unreachable!() };
        m.notes.iter_mut().find(|n| n.id == 1).unwrap().pitch = 61;
    }

    #[test]
    fn slices_pasted_into_their_clip_are_linked_and_elsewhere_get_a_copy() {
        let mut c = sliced();
        let first = c.slices().at(1.0).unwrap().id;
        let board = c.copy_slices(&BTreeSet::from([first]));
        let linked = c.paste_slices(&board, 4.0, (0.0, 4.0), true);
        assert_eq!(linked.len(), 1);
        // As a paste into another clip is: with a copy of its own.
        let copy = c.paste_slices(&board, 8.0, (0.0, 4.0), false);
        assert_eq!(copy.len(), 1);
        assert_eq!(played(&c), vec![(60, 0.5), (64, 2.5), (60, 4.5), (60, 8.5)]);
        raise_first(&mut c);
        assert_eq!(played(&c), vec![(61, 0.5), (64, 2.5), (61, 4.5), (60, 8.5)], "the linked paste follows the edit, the copy keeps its own");
        assert!(c.unlink_slice(linked[0]));
        let ClipContent::Midi(m) = &mut c else { unreachable!() };
        m.notes.iter_mut().find(|n| n.id == 1).unwrap().pitch = 62;
        assert_eq!(played(&c), vec![(62, 0.5), (64, 2.5), (61, 4.5), (60, 8.5)], "unlinked, it keeps what it played");
    }

    #[test]
    fn midi_slices_that_dont_play_on_join_as_what_they_play() {
        let mut c = sliced();
        let (first, second) = (c.slices().at(1.0).unwrap().id, c.slices().at(3.0).unwrap().id);
        // The second plays the first's beats again: they no longer play on from each other.
        c.slices_mut().slip(second, 0.0);
        let before = played(&c);
        let joined = c.join_slices(&[first, second]).unwrap();
        assert_eq!(c.slices().len(), 1);
        assert_eq!(played(&c), before, "what plays is what played");
        raise_first(&mut c);
        assert_eq!(played(&c), before, "on material of its own");
        assert_eq!(c.slices().get(joined).map(|s| (s.start, s.length)), Some((0.0, 4.0)));
    }

    #[test]
    fn a_range_becomes_one_slice() {
        let mut c = sliced();
        let before = played(&c);
        let made = c.slice_range(1.0, 3.0, (0.0, 4.0)).unwrap();
        assert_eq!(c.slices().get(made).map(|s| (s.start, s.length)), Some((1.0, 2.0)));
        assert_eq!(c.slices().iter().map(|s| (s.start, s.end())).collect::<Vec<_>>(), vec![(0.0, 1.0), (1.0, 3.0), (3.0, 4.0)]);
        assert_eq!(played(&c), before, "what plays is what played");
    }

    #[test]
    fn linking_makes_slices_share_what_the_chosen_one_plays() {
        let mut c = sliced();
        let first = c.slices().at(1.0).unwrap().id;
        let board = c.copy_slices(&BTreeSet::from([first]));
        let pasted = c.paste_slices(&board, 8.0, (0.0, 4.0), false)[0];
        assert!(c.slices_mut().link(first, &[pasted]));
        raise_first(&mut c);
        assert_eq!(played(&c), vec![(61, 0.5), (64, 2.5), (61, 8.5)], "linked again, it follows the first");
        assert!(!c.slices_mut().link(first, &[pasted]), "already sharing it");
    }

    #[test]
    fn a_files_slices_paste_only_into_a_clip_of_that_file() {
        let mut media = MediaRef::default();
        media.set_path("/tmp/a.wav".into());
        let mut a = ClipContent::Audio(media.clone());
        a.slices_mut().cut(2.0, (0.0, 4.0));
        let board = a.copy_slices(&BTreeSet::from([a.slices().at(1.0).unwrap().id]));
        let mut same = ClipContent::Audio(media);
        assert_eq!(same.paste_slices(&board, 0.0, (0.0, 4.0), false).len(), 1, "same file: the slice plays the same stretch");
        let mut other_media = MediaRef::default();
        other_media.set_path("/tmp/b.wav".into());
        let mut other = ClipContent::Audio(other_media);
        assert!(other.paste_slices(&board, 0.0, (0.0, 4.0), false).is_empty(), "another file has none of it");
        assert!(!a.unlink_slice(a.slices().at(1.0).unwrap().id), "a file plays as it is");
        assert!(sliced().copy_slices(&BTreeSet::from([1])).material.iter().all(|m| matches!(m, Material::Notes(_))));
    }
}

#[cfg(test)]
mod range_tests {
    use super::*;
    use crate::model::MidiData;

    fn clip(spec: &[(u8, f64, f64)]) -> ClipContent {
        let notes = spec.iter().enumerate().map(|(i, &(p, s, l))| Note { id: i as u32 + 1, ..Note::new(p, s, l, 0.8) }).collect();
        ClipContent::Midi(MidiData { notes, ..Default::default() })
    }

    fn played(c: &ClipContent) -> Vec<(u8, f64)> {
        let ClipContent::Midi(m) = c else { unreachable!() };
        m.played(0.0, 32.0).iter().map(|n| (n.pitch, n.start)).collect()
    }

    /// Raises the clip's first drawn note, as an edit to it does.
    fn raise(c: &mut ClipContent) {
        let ClipContent::Midi(m) = c else { unreachable!() };
        m.notes.iter_mut().filter(|n| n.id == 1).for_each(|n| n.pitch += 1);
    }

    #[test]
    fn a_range_pastes_as_written_or_sliced() {
        let mut c = clip(&[(60, 0.5, 0.5), (62, 1.5, 0.5)]);
        let board = c.copy_range(0.0, 2.0);
        // As written: notes of their own, no slices.
        assert!(c.paste_range(&board, 4.0, (0.0, 8.0), false, false));
        assert!(c.slices().is_empty());
        assert_eq!(played(&c), vec![(60, 0.5), (62, 1.5), (60, 4.5), (62, 5.5)]);
        // Sliced into another clip: a slice with a copy of its own, so the original's edit leaves it be.
        assert!(c.paste_range(&board, 8.0, (0.0, 8.0), true, false));
        // Sliced into its own: linked, playing the same notes, so the edit reaches it too.
        assert!(c.paste_range(&board, 12.0, (0.0, 16.0), true, true));
        raise(&mut c);
        let notes = played(&c);
        assert!(notes.contains(&(61, 0.5)) && notes.contains(&(60, 4.5)) && notes.contains(&(60, 8.5)) && notes.contains(&(61, 12.5)), "{notes:?}");
    }

    fn written(notes: &[(u8, f64, f64)], slices: Vec<crate::model::Slice>, at: f64, pasted: &[Note]) -> Vec<(u8, f64, f64)> {
        let mut m = MidiData { notes: notes.iter().enumerate().map(|(i, (p, s, l))| Note { id: i as u32 + 1, ..Note::new(*p, *s, *l, 0.8) }).collect(), ..Default::default() };
        m.slices = crate::model::Slices::from_saved(slices, (0.0, 8.0), Vec::new());
        assert!(m.write_notes(at, 1.0, pasted, (0.0, 8.0), &[]));
        let mut out: Vec<(u8, f64, f64)> = m.notes.iter().map(|n| (n.pitch, n.start, n.length)).collect();
        out.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        out
    }

    #[test]
    fn notes_written_into_slices_take_only_what_starts_there() {
        let slice = |id, start, length, source, reversed| crate::model::Slice { id, start, length, source, reversed, fade_in: 0.0, fade_out: 0.0, crossfade: 0.0 };
        let pasted = [Note::new(62, 0.0, 1.0, 0.8)];
        // Held over where the range begins inside a slice, it was heard before it: it stays, as
        // in an unsliced clip.
        assert_eq!(written(&[(60, 0.0, 4.0)], vec![slice(1, 0.0, 6.0, 0.0, false), slice(2, 6.0, 2.0, 6.0, false)], 2.0, &pasted), vec![(60, 0.0, 4.0), (62, 2.0, 1.0)]);
        // A slice playing backwards from the range on plays a note held into it as starting
        // there: only the part it plays gives way.
        assert_eq!(written(&[(60, 0.0, 7.0)], vec![slice(1, 0.0, 4.0, 0.0, false), slice(2, 4.0, 4.0, 2.0, true)], 4.0, &pasted), vec![(60, 0.0, 5.0), (62, 5.0, 1.0), (60, 6.0, 1.0)]);
        // One starting in the range gives way as a whole.
        assert_eq!(written(&[(60, 2.5, 3.0)], vec![slice(1, 0.0, 6.0, 0.0, false), slice(2, 6.0, 2.0, 6.0, false)], 2.0, &pasted), vec![(62, 2.0, 1.0)]);
    }

    #[test]
    fn duplicating_sliced_places_linked_copies_after_the_range() {
        let mut c = clip(&[(60, 0.5, 0.5), (64, 3.0, 0.5)]);
        let board = c.copy_range(0.0, 2.0);
        c.slices_mut().cut(2.0, (0.0, 4.0));
        assert!(c.paste_range(&board, 2.0, (0.0, 4.0), true, true));
        assert_eq!(c.slices().len(), 2, "the range, and its copy over the rest of the clip");
        assert_eq!(played(&c), vec![(60, 0.5), (60, 2.5)], "the copy plays the range again, over the rest");
        raise(&mut c);
        assert_eq!(played(&c), vec![(61, 0.5), (61, 2.5)], "linked: both follow an edit");
    }

    #[test]
    fn writing_notes_into_a_sliced_clip_goes_through_its_slices_and_fills_gaps() {
        let mut c = clip(&[(60, 0.5, 0.5)]);
        c.slices_mut().cut(2.0, (0.0, 4.0));
        let second = c.slices().at(3.0).unwrap().id;
        c.slices_mut().remove(second);
        let board = clip(&[(72, 0.25, 0.5)]).copy_range(0.0, 1.0);
        assert!(c.paste_range(&board, 2.0, (0.0, 4.0), false, false));
        assert_eq!(played(&c), vec![(60, 0.5), (72, 2.25)], "into the gap, through a slice that fills it");
        assert!(c.slices().at(3.0).is_some());
    }
}

#[cfg(test)]
mod border_tests {
    use super::*;
    use crate::model::{AutomationPoint, ClipKind, ExpressionKind, MediaRef, MidiData, Slice, Slices, Uid};

    fn slice(id: u32, start: f64, length: f64, source: f64) -> Slice {
        Slice { id, start, length, source, reversed: false, fade_in: 0.0, fade_out: 0.0, crossfade: 0.0 }
    }

    fn clip(content: ClipContent, slices: Vec<Slice>) -> Clip {
        let mut c = Clip::new(Uid(1), "clip".into(), ClipKind::Audio, 0.0, 16.0);
        c.content = content;
        *c.content.slices_mut() = Slices::from_saved(slices, (0.0, 16.0), Vec::new());
        c
    }

    fn file(slices: Vec<Slice>) -> Clip {
        clip(ClipContent::Audio(MediaRef { path: Some("/tone.wav".into()), ..Default::default() }), slices)
    }

    fn keys(notes: &[(u8, f64, f64)], slices: Vec<Slice>) -> Clip {
        let notes = notes.iter().enumerate().map(|(i, (p, s, l))| Note { id: i as u32 + 1, ..Note::new(*p, *s, *l, 0.8) }).collect();
        clip(ClipContent::Midi(MidiData { notes, ..Default::default() }), slices)
    }

    fn heard(c: &Clip) -> Vec<(u8, f64, f64)> {
        let ClipContent::Midi(m) = &c.content else { unreachable!() };
        m.played(0.0, 16.0).iter().map(|n| (n.pitch, n.start, n.end())).collect()
    }

    #[test]
    fn crossfades_inside_a_range_go_with_it_and_those_at_its_edges_dont() {
        // Every two slices crossfade over a beat.
        let faded = |id, start, source| Slice { crossfade: 1.0, ..slice(id, start, 4.0, source) };
        let make = || file(vec![slice(1, 0.0, 4.0, 2.0), faded(2, 4.0, 9.0), faded(3, 8.0, 4.0), faded(4, 12.0, 10.0)]);
        let mut ids = NextId(100);
        let mut c = make();
        // The crossfade at 4 in the middle.
        let board = c.copy_range(2.0, 6.0);
        assert!(c.paste_range(&board, 6.0, false, &mut ids));
        let near = |c: &Clip, at: f64| c.content.slices().sounding(at);
        assert_eq!(near(&c, 7.8), near(&make(), 3.8), "still crossfading in the copy");
        assert_eq!(near(&c, 7.8).len(), 2);
        assert_eq!((near(&c, 5.9).len(), near(&c, 6.1).len()), (1, 1), "no crossfade where the copy meets what is before it");
        // From one crossfade to the next: neither is part of the range.
        let mut c = make();
        let board = c.copy_range(4.0, 8.0);
        assert!(c.paste_range(&board, 8.0, false, &mut ids));
        for at in [7.8, 8.2, 11.8, 12.2] {
            assert_eq!(near(&c, at).len(), 1, "one slice alone at {at}");
        }
        assert_eq!(near(&c, 3.8).len(), 2, "the others stay");
    }

    #[test]
    fn notes_pasted_over_slices_playing_the_same_part_are_each_heard_once_where_they_go() {
        // The same two beats twice.
        let mut c = keys(&[(60, 0.0, 1.0), (61, 1.0, 1.0)], vec![slice(1, 0.0, 2.0, 0.0), slice(2, 2.0, 2.0, 0.0)]);
        let board = keys(&[(70, 0.0, 1.0), (71, 1.0, 2.0), (72, 3.0, 1.0)], Vec::new()).copy_range(0.0, 4.0);
        let board = RangeBoard { sliced: SliceBoard { from: None, ..board.sliced.clone() }, ..board };
        assert!(c.paste_range(&board, 0.0, false, &mut NextId(100)));
        assert_eq!(heard(&c), vec![(70, 0.0, 1.0), (71, 1.0, 2.0), (71, 2.0, 3.0), (72, 3.0, 4.0)]);
    }

    #[test]
    fn a_note_pasted_over_a_border_goes_into_both_slices_its_curve_with_it() {
        // Slices that meet at 4 the second playing backwards, then nothing from 8.
        let mut c = keys(&[], vec![slice(1, 0.0, 4.0, 0.0), Slice { reversed: true, ..slice(2, 4.0, 4.0, 8.0) }]);
        let mut note = Note::new(60, 0.0, 6.0, 0.8);
        *note.curve_mut(ExpressionKind::Pressure) = vec![AutomationPoint::new(0.0, 0.0), AutomationPoint::new(1.0, 1.0)];
        let mut from = keys(&[], Vec::new());
        from.id = Uid(2);
        let ClipContent::Midi(m) = &mut from.content else { unreachable!() };
        m.notes.push(note);
        assert!(c.paste_range(&from.copy_range(0.0, 6.0), 3.0, false, &mut NextId(100)));
        assert_eq!(heard(&c), vec![(60, 3.0, 4.0), (60, 4.0, 8.0), (60, 8.0, 9.0)]);
        let ClipContent::Midi(m) = &c.content else { unreachable!() };
        for n in m.played(0.0, 16.0) {
            for x in [0.1, 0.5, 0.9] {
                let at = n.start + x * n.length;
                let value = crate::model::automation_value(n.curve(ExpressionKind::Pressure), x).unwrap();
                assert!((value as f64 - (at - 3.0) / 6.0).abs() < 1e-3, "at {at} the pressure is {value}");
            }
        }
    }

    #[test]
    fn a_range_that_cant_be_one_slice_stays_as_it_was() {
        let mut c = file(vec![slice(1, 0.0, 4.0, 0.0), slice(2, 4.0, 4.0, 9.0)]);
        let before = c.clone();
        assert_eq!(c.join_range(3.0, 5.0), None);
        assert!(c == before, "no cuts left behind");
        assert!(c.join_range(1.0, 3.0).is_some());
    }

    #[test]
    fn a_range_pasted_past_a_loop_grows_it_and_brings_its_silence() {
        let mut c = file(vec![slice(1, 0.0, 2.0, 8.0), slice(2, 3.0, 5.0, 3.0)]);
        c.loop_region = Some((0.0, 4.0));
        let board = c.copy_range(1.0, 4.0);
        assert!(c.paste_range(&board, 3.0, true, &mut NextId(100)));
        assert_eq!(c.loop_region, Some((0.0, 6.0)));
        let plays: Vec<Option<f64>> = [3.5, 4.5, 5.5].iter().map(|at| c.content.slices().play(*at)).collect();
        assert_eq!(plays, vec![Some(9.5), None, Some(3.5)]);
        // What can't go in leaves the loop as it was.
        assert!(!c.paste_range(&keys(&[(60, 0.0, 1.0)], Vec::new()).copy_range(0.0, 4.0), 5.0, true, &mut NextId(100)));
        assert_eq!(c.loop_region, Some((0.0, 6.0)));
    }
}
