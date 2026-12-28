//! Working on a stretch of the song across the clips there: what is heard in it copied, put
//! elsewhere, duplicated or made silent. Which clip each part of it goes into, or that it becomes a
//! clip of its own, and how far clips and their loops grow for it is found out here; what happens
//! inside a clip is the clip's own (see `ranges`).

use super::clip::{Clip, ClipContent};
use super::ranges::RangeBoard;
use super::{Project, Uid};

/// What a time range is over: a clip open on its own, all of its content laid out once from its
/// origin, or clips where they play in the song, a loop's passes one after the other.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum View {
    Alone,
    Song,
}

/// Part of a clip's content, where it lies in the song.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Stretch {
    pub at: f64,
    pub content: f64,
    pub length: f64,
}

/// A stretch of time copied: every part of a clip heard in it, silence between them.
#[derive(Clone, PartialEq, Debug)]
pub struct TimeBoard {
    pub length: f64,
    /// Each a clip playing its part once, from where it is in the stretch, with how many tracks
    /// below the topmost it was.
    parts: Vec<(usize, Clip)>,
    /// Cut as written: the clips it came from no longer have it (see `RangeBoard::gone`).
    pub gone: bool,
}

#[cfg(test)]
impl TimeBoard {
    /// What the topmost track's clips play in it, as one.
    pub fn laid(&self) -> RangeBoard {
        lay(&self.parts.iter().filter(|p| p.0 == 0).map(|p| &p.1).collect::<Vec<_>>(), 0.0, self.length, self.gone)
    }
}

impl Clip {
    /// The parts of its content `view` shows from `start` to `end` of the song, in order.
    pub fn stretches(&self, start: f64, end: f64, view: View) -> Vec<Stretch> {
        let shown: Vec<Stretch> = match view {
            View::Alone => {
                let (a, b) = self.visible_content();
                vec![Stretch { at: self.origin() + a, content: a, length: b - a }]
            }
            View::Song => self.pieces().iter().map(|p| Stretch { at: p.start, content: p.content, length: p.end - p.start }).collect(),
        };
        shown
            .into_iter()
            .filter_map(|p| {
                let (s, e) = (start.max(p.at), end.min(p.at + p.length));
                (e > s + 1e-9).then_some(Stretch { at: s, content: p.content + s - p.at, length: e - s })
            })
            .collect()
    }

    /// Where the start of its content is in the song.
    fn origin(&self) -> f64 {
        self.start - self.offset
    }

    /// What `view` shows of it from `start` to `end` of the song, copied, `start` at 0.
    fn heard_parts(&self, start: f64, end: f64, view: View) -> Vec<Clip> {
        let part = |s: Stretch| Clip { start: s.at - start, offset: s.content, length: s.length, loop_region: None, loop_fades: (0.0, 0.0), link: None, fade_in: 0.0, fade_out: 0.0, ..self.clone() };
        self.stretches(start, end, view).into_iter().map(part).collect()
    }

    /// Whether nothing of its file plays from `start` to `end` of the song. Notes and frames are
    /// never silent this way: a clip of them can be empty, one of a file can't.
    pub(super) fn silent(&self, start: f64, end: f64) -> bool {
        match &self.content {
            ClipContent::Audio(m) | ClipContent::Video(m) => self.stretches(start, end, View::Song).iter().all(|s| m.slices.parts(s.content, s.content + s.length).is_empty()),
            _ => false,
        }
    }

    /// The moment of its content at `at` of the song; where a pass ends there, `on` from it rather
    /// than from the start of the next.
    fn content_under(&self, at: f64, on: bool) -> f64 {
        let ending = self.pieces().into_iter().find(|p| p.start < at - 1e-9 && p.end >= at - 1e-9).filter(|_| on || at >= self.end() - 1e-9);
        ending.map_or_else(|| self.content_at(at - self.start), |p| p.content + at - p.start)
    }

    /// Plays all of it backwards, its fades and layers turning around with it.
    fn turn_around(&mut self) {
        let (a, b) = self.visible_content();
        self.reverse_content(a, b);
        std::mem::swap(&mut self.fade_in, &mut self.fade_out);
        self.loop_fades = (self.loop_fades.1, self.loop_fades.0);
        if let ClipContent::Midi(m) = &mut self.content {
            for l in &mut m.layers {
                (l.start, l.end) = (a + b - l.end, a + b - l.start);
            }
        }
    }

    /// Where in the song it plays all of its content from `content` for `length`, nearest to `near`.
    fn heard_whole(&self, content: f64, length: f64, near: f64) -> Option<f64> {
        self.pieces()
            .iter()
            .filter(|p| content >= p.content - 1e-9 && content + length <= p.content + p.end - p.start + 1e-9)
            .map(|p| p.start + content - p.content)
            .min_by(|a, b| (a - near).abs().total_cmp(&(b - near).abs()))
    }
}

impl Project {
    /// The tracks clips are on, from the top: a board's go down these.
    fn clip_tracks(&self) -> Vec<Uid> {
        self.tracks.iter().filter(|t| t.takes_clips()).map(|t| t.id).collect()
    }

    /// What is heard from `start` to `end` of the song in clips `ids`. None where they play nothing.
    pub fn copy_time(&self, ids: &[Uid], start: f64, end: f64, view: View) -> Option<TimeBoard> {
        let tracks = self.clip_tracks();
        let mut parts: Vec<(usize, Clip)> = Vec::new();
        for id in ids {
            let (Some(clip), Some(track)) = (self.clip(*id), self.clip_track(*id)) else { continue };
            let Some(row) = tracks.iter().position(|t| *t == track.id) else { continue };
            parts.extend(clip.heard_parts(start, end, view).into_iter().map(|c| (row, c)));
        }
        let top = parts.iter().map(|p| p.0).min()?;
        parts.iter_mut().for_each(|p| p.0 -= top);
        parts.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.start.total_cmp(&b.1.start)));
        Some(TimeBoard { length: end - start, parts, gone: false })
    }

    /// Puts what was copied into clip `id` alone, at `at` of the song, as `Clip::paste_range` does.
    /// A clip that ends before it grows to take it in, as far as its track is free. Says whether it
    /// could go in: another file can't.
    pub fn paste_time_into(&mut self, board: &TimeBoard, id: Uid, at: f64, sliced: bool) -> bool {
        let Some(clip) = self.clip(id) else { return false };
        let parts: Vec<&Clip> = board.parts.iter().filter(|p| p.0 == 0).map(|p| &p.1).collect();
        let (content, whole) = (at - clip.origin(), lay(&parts, 0.0, board.length, board.gone));
        whole.fits(&clip.content) && self.put(id, &whole, content, at, sliced).is_some()
    }

    /// Puts what was copied from `at` of the song on, the topmost track's onto `track`, the others'
    /// onto those below: into the clips there, each growing over free time after it, what comes from
    /// another file, and what falls where no clip is, as clips of their own. Gives where it starts to
    /// be heard (a loop made longer moves it) and the tracks it is on: none when nothing went anywhere.
    pub fn paste_time(&mut self, board: &TimeBoard, track: Uid, at: f64, sliced: bool) -> Option<(f64, Vec<Uid>)> {
        let tracks = self.clip_tracks();
        let top = tracks.iter().position(|t| *t == track)?;
        let mut heard = None;
        let mut onto = Vec::new();
        for (row, track) in tracks.iter().skip(top).enumerate() {
            let parts: Vec<&Clip> = board.parts.iter().filter(|p| p.0 == row).map(|p| &p.1).collect();
            if parts.is_empty() {
                continue;
            }
            if let Some(start) = self.paste_on_track(&parts, board, *track, at, false, sliced) {
                heard.get_or_insert(start);
                onto.push(*track);
            }
        }
        heard.map(|h| (h, onto))
    }

    /// Puts what clips `ids` play from `start` to `end` of the song right after it, as `paste_time`
    /// does, or inside the clip open alone; `sliced`, cut there, the copies playing the same material.
    /// Gives where the copy starts to be heard.
    pub fn duplicate_time_in(&mut self, ids: &[Uid], start: f64, end: f64, view: View, sliced: bool) -> Option<f64> {
        let mut boards: Vec<(Uid, Uid, TimeBoard)> = Vec::new();
        for track in self.clip_tracks() {
            let on: Vec<Uid> = ids.iter().copied().filter(|id| self.clip_track(*id).is_some_and(|t| t.id == track)).collect();
            if let (Some(board), Some(first)) = (self.copy_time(&on, start, end, view), on.first()) {
                boards.push((track, *first, board));
            }
        }
        if sliced {
            for id in ids {
                self.clip_mut(*id).map(|c| c.cut_time(start, end, view));
            }
        }
        let mut heard = None;
        for (track, first, board) in boards {
            let parts: Vec<&Clip> = board.parts.iter().map(|p| &p.1).collect();
            let at = match view {
                View::Alone => self.paste_time_into(&board, first, end, sliced).then_some(end),
                View::Song => self.paste_on_track(&parts, &board, track, end, true, sliced),
            };
            heard = heard.or(at);
        }
        heard
    }

    /// Where in the song clip `id` first plays all of what `view` shows from `start` to `end`. None
    /// where it doesn't.
    pub fn song_time(&self, id: Uid, start: f64, end: f64, view: View) -> Option<(f64, f64)> {
        match view {
            View::Song => Some((start, end)),
            View::Alone => {
                let clip = self.clip(id)?;
                let at = clip.heard_whole(start - clip.origin(), end - start, start)?;
                Some((at, at + end - start))
            }
        }
    }

    /// Plays what is heard from `start` to `end` of the song in clips `ids` backwards, on each of
    /// their tracks as a whole. One stretch of one clip is turned around in it; more, of several
    /// clips or passes of a loop, are first made one clip of exactly that time (see `join_range`), or,
    /// where they can't be one, turned around each as a clip of its own, the last first. Says whether
    /// anything plays there.
    pub fn reverse_time(&mut self, ids: &[Uid], start: f64, end: f64) -> bool {
        let mut done = false;
        for track in self.clip_tracks() {
            let heard = |c: &&Clip| ids.contains(&c.id) && !c.stretches(start, end, View::Song).is_empty();
            let Some(clips) = self.track(track).map(|t| t.clips.iter().filter(heard).collect::<Vec<_>>()) else { continue };
            if clips.iter().all(|c| c.silent(start, end)) {
                continue;
            }
            let parts: usize = clips.iter().map(|c| c.stretches(start, end, View::Song).len()).sum();
            done |= parts > 0;
            // Muted ones aren't part of what is heard, unless there is nothing else.
            let muted = clips.iter().all(|c| c.muted);
            let playing: Vec<Clip> = clips.into_iter().filter(|c| muted || !c.muted).cloned().collect();
            if parts == 1 || muted {
                for clip in playing {
                    self.clip_mut(clip.id).map(|c| c.reverse_range(start, end, View::Song));
                }
                continue;
            }
            let turned = match self.join_range(start, end, &[track]) {
                Ok(made) => made,
                Err(_) => {
                    let mut made = Vec::new();
                    for clip in &playing {
                        for part in clip.heard_parts(start, end, View::Song) {
                            let id = self.new_id();
                            made.push(id);
                            let ((fade_in, fade_out), (a, b)) = (clip.fades(), clip.visible_content());
                            let edge = |a: f64, b: f64, fade: f64| if (a - b).abs() < 1e-9 { fade } else { 0.0 };
                            let ends = clip.end_fades();
                            let fade_in = edge(part.offset, a, fade_in).max(edge(start + part.start, clip.start, ends.0));
                            let fade_out = edge(part.offset + part.length, b, fade_out).max(edge(start + part.end(), clip.end(), ends.1));
                            let part = Clip { id, start: end - part.end(), fade_in, fade_out, ..part };
                            if let Some(t) = self.track_mut(track) {
                                t.clips.push(part);
                            }
                        }
                    }
                    self.settle(&made);
                    made
                }
            };
            for id in turned {
                if let Some(clip) = self.clip_mut(id) {
                    clip.turn_around();
                }
            }
        }
        done
    }

    /// Makes clip `id` silent from `start` to `end` of the song, in every pass of its loop, as long
    /// as it was (see `Clip::silence`). A file with nothing left to play has that time taken out of
    /// its clip, or, looped, as every pass of it would be silent, goes. Says whether it plays there.
    pub fn silence_time(&mut self, id: Uid, start: f64, end: f64, view: View, sliced: bool) -> bool {
        let Some(clip) = self.clip_mut(id) else { return false };
        if clip.stretches(start, end, view).is_empty() {
            return false;
        }
        if clip.silence(start, end, view, sliced) {
            return true;
        }
        if clip.active_loop().is_some() {
            self.remove_clips(&[id]);
        } else {
            self.delete_from_clip(id, start, end);
        }
        true
    }

    /// Puts `parts` on `track` from `at` on. `on`, right after what they were copied from: at the
    /// end of a loop's pass it goes on from there, making the loop longer. Gives where it starts to
    /// be heard.
    fn paste_on_track(&mut self, parts: &[&Clip], board: &TimeBoard, track: Uid, at: f64, on: bool, sliced: bool) -> Option<f64> {
        let mut heard = None;
        let mut done = 0.0;
        while done < board.length - 1e-9 {
            let t = at + done;
            let clips = &self.track(track)?.clips;
            let next = clips.iter().map(|c| c.start).filter(|s| *s > t + 1e-9).fold(f64::INFINITY, f64::min);
            let under = clips.iter().find(|c| c.start <= t + 1e-9 && c.end() > t + 1e-9).or_else(|| clips.iter().find(|c| (c.end() - t).abs() < 1e-9));
            let length = (board.length - done).min(next - t);
            let inside: Vec<&Clip> = parts.iter().copied().filter(|p| p.start < done + length - 1e-9 && p.end() > done + 1e-9).collect();
            let (mut fitting, mut own) = (Vec::new(), inside);
            if let Some(clip) = under {
                (fitting, own) = own.into_iter().partition(|p| p.copy_range(p.offset, p.offset + p.length).fits(&clip.content));
                // Another file alone leaves the clip it goes over be.
                if own.is_empty() || !fitting.is_empty() {
                    let (id, content) = (clip.id, clip.content_under(t, on && done == 0.0));
                    let start = self.put(id, &lay(&fitting, done, length, board.gone), content, t, sliced);
                    heard = heard.or(start.filter(|_| done == 0.0));
                }
            }
            let mut made = Vec::new();
            for part in own {
                let Some(clip) = part.trimmed(done, done + length) else { continue };
                let id = self.new_id();
                made.push(id);
                self.track_mut(track)?.clips.push(Clip { id, start: at + clip.start, ..clip });
            }
            self.settle(&made);
            if !made.is_empty() || !fitting.is_empty() {
                heard = heard.or(Some(at));
            }
            done += length;
        }
        heard
    }

    /// Puts `board` at `content` of clip `id`, which is at `at` of the song, the clip growing over
    /// free time after it as far as it takes to hear it. Gives where it is heard; none when it can't
    /// go in.
    fn put(&mut self, id: Uid, board: &RangeBoard, content: f64, at: f64, sliced: bool) -> Option<f64> {
        // A launcher's slot has nothing after it to run into.
        let after = self.clip(id)?.end();
        let others = self.locate_clip(id).map_or(&[][..], |(t, _)| &self.tracks[t].clips);
        let free = others.iter().filter(|o| o.id != id).map(|o| o.start).filter(|s| *s >= after - 1e-9).fold(f64::INFINITY, f64::min);
        let (clip, ids) = self.clip_and_ids(id)?;
        let before = clip.length;
        let most = (free - clip.start).max(before);
        if clip.active_loop().is_none() {
            clip.length = before.max((content + board.length - clip.offset).min(most));
        }
        if !clip.paste_range(board, content, sliced, ids) {
            clip.length = before;
            return None;
        }
        if clip.active_loop().is_none() {
            return Some(at);
        }
        if let Some(heard) = clip.heard_whole(content, board.length, at) {
            return Some(heard);
        }
        // Its loop is longer than it now: as much longer itself as it takes.
        let (a, b) = clip.visible_content();
        clip.length = most.min(before + 2.0 * (b - a));
        let heard = clip.heard_whole(content, board.length, at);
        clip.length = heard.map_or(before, |h| (h + board.length - clip.start).max(before));
        Some(heard.unwrap_or(at))
    }
}

/// What `parts` play from `from` for `length` of the stretch they were copied in, as one, silent
/// between them.
fn lay(parts: &[&Clip], from: f64, length: f64, gone: bool) -> RangeBoard {
    let boards = parts
        .iter()
        .filter_map(|p| p.trimmed(from, from + length))
        .map(|p| (p.start - from, p.copy_range(p.offset, p.offset + p.length)))
        .collect();
    RangeBoard { gone, ..RangeBoard::laid(boards, length) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ClipKind;

    /// An audio clip of `file` on `track`, 4 beats from `start` on, playing from beat `offset`.
    fn audio(p: &mut Project, track: Uid, file: &str, start: f64, offset: f64) -> Uid {
        let mut clip = p.new_clip(ClipKind::Audio, start, 4.0);
        clip.offset = offset;
        if let ClipContent::Audio(m) = &mut clip.content {
            m.path = Some(file.into());
        }
        let id = clip.id;
        p.track_mut(track).unwrap().clips.push(clip);
        id
    }

    /// What each beat of a track plays: the file's first letter and the beat of it.
    fn heard(p: &Project, track: usize, beats: usize) -> String {
        let beat = |k: usize| {
            let at = k as f64 + 0.5;
            let playing = p.tracks[track].clips.iter().filter(|c| at >= c.start && at < c.end());
            let here: Vec<String> = playing
                .filter_map(|c| match &c.content {
                    ClipContent::Audio(m) => Some(format!("{}{}", m.path.as_ref()?.display(), c.content.slices().play(c.content_at(at - c.start))?.floor())),
                    _ => None,
                })
                .collect();
            if here.is_empty() { ".".into() } else { here.join("+") }
        };
        (0..beats).map(beat).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn what_another_file_plays_goes_in_as_a_clip_of_its_own() {
        let mut p = Project::empty();
        let t = p.add_track("Track");
        let ids = [audio(&mut p, t, "a", 0.0, 0.0), audio(&mut p, t, "b", 4.0, 0.0)];
        let board = p.copy_time(&ids, 3.0, 5.0, View::Song).unwrap();
        assert_eq!(p.duplicate_time_in(&ids, 3.0, 5.0, View::Song, false), Some(5.0));
        assert_eq!(heard(&p, 0, 9), "a0 a1 a2 a3 b0 a3 b0 b3 .");
        // Into a clip open on its own only what it can play goes: all of it, or nothing.
        let before = p.clone();
        assert!(!p.paste_time_into(&board, ids[0], 1.0, false));
        assert!(p == before);
    }

    #[test]
    fn tracks_are_copied_and_pasted_together() {
        let mut p = Project::empty();
        let (one, two, three) = (p.add_track("1"), p.add_track("2"), p.add_track("3"));
        let ids = [audio(&mut p, one, "a", 0.0, 0.0), audio(&mut p, two, "b", 1.0, 0.0)];
        let board = p.copy_time(&ids, 0.0, 3.0, View::Song).unwrap();
        for id in ids {
            assert!(p.silence_time(id, 0.0, 3.0, View::Song, true));
        }
        assert_eq!((heard(&p, 0, 5), heard(&p, 1, 5)), (". . . a3 .".into(), ". . . b2 b3".into()));
        assert_eq!(p.paste_time(&board, one, 0.0, false), Some((0.0, vec![one, two])));
        assert_eq!((heard(&p, 0, 5), heard(&p, 1, 5)), ("a0 a1 a2 a3 .".into(), ". b0 b1 b2 b3".into()));
        // One track down, onto one with no clips; the third has no track to go to.
        assert_eq!(p.paste_time(&board, two, 6.0, false), Some((6.0, vec![two, three])));
        assert_eq!((heard(&p, 1, 10), heard(&p, 2, 10)), (". b0 b1 b2 b3 . a0 a1 a2 .".into(), ". . . . . . . b0 b1 .".into()));
    }

    #[test]
    fn a_clip_grows_only_over_free_time() {
        let mut p = Project::empty();
        let t = p.add_track("Track");
        let first = audio(&mut p, t, "a", 0.0, 0.0);
        let second = audio(&mut p, t, "a", 6.0, 20.0);
        // Two free beats, then the next clip, which has the rest.
        assert_eq!(p.duplicate_time_in(&[first, second], 1.0, 4.0, View::Song, false), Some(4.0));
        assert_eq!(heard(&p, 0, 11), "a0 a1 a2 a3 a1 a2 a3 a21 a22 a23 .");
        assert_eq!(p.tracks[0].clips.len(), 2);
        assert_eq!(p.clip(first).unwrap().length, 6.0);
        // Open on its own, only it changes.
        let other = p.clip(second).cloned();
        assert!(p.duplicate_time_in(&[first], 4.0, 6.0, View::Alone, false).is_some());
        assert_eq!((p.clip(first).unwrap().length, p.clip(second).cloned()), (6.0, other));
    }

    #[test]
    fn a_loop_longer_than_its_clip_lengthens_it() {
        for view in [View::Alone, View::Song] {
            let mut p = Project::empty();
            let t = p.add_track("Track");
            let id = audio(&mut p, t, "a", 0.0, 0.0);
            p.clip_mut(id).unwrap().loop_region = Some((0.0, 4.0));
            assert_eq!(p.duplicate_time_in(&[id], 2.0, 4.0, view, false), Some(4.0));
            assert_eq!(p.clip(id).unwrap().loop_region, Some((0.0, 6.0)));
            assert_eq!(heard(&p, 0, 7), "a0 a1 a2 a3 a2 a3 .");
        }
    }

    #[test]
    fn a_clip_open_alone_has_all_of_its_loop_wherever_it_begins_in_it() {
        // Its loop begins 2 beats before what it plays first: open alone, those are before its start.
        let mut p = Project::empty();
        let t = p.add_track("Track");
        let id = audio(&mut p, t, "a", 10.0, 2.0);
        p.clip_mut(id).unwrap().loop_region = Some((0.0, 4.0));
        assert_eq!(heard(&p, 0, 14), ". . . . . . . . . . a2 a3 a0 a1");
        assert!(p.silence_time(id, 8.0, 9.0, View::Alone, false));
        assert_eq!(heard(&p, 0, 14), ". . . . . . . . . . a2 a3 . a1");
        assert!(p.clip_mut(id).unwrap().reverse_range(8.0, 10.0, View::Alone));
        assert_eq!(heard(&p, 0, 14), ". . . . . . . . . . a2 a3 a1 .");
        let board = p.copy_time(&[id], 8.0, 10.0, View::Alone).unwrap();
        assert!(p.paste_time_into(&board, id, 10.0, false));
        assert_eq!(heard(&p, 0, 14), ". . . . . . . . . . a1 . a1 .");
    }

    #[test]
    fn clips_that_cant_be_one_turn_around_each_the_last_first() {
        let mut project = Project::empty();
        let track = project.add_track("Track");
        for (k, file) in ["/a.wav", "/b.wav"].into_iter().enumerate() {
            let mut clip = project.new_clip(ClipKind::Audio, k as f64 * 4.0, 4.0);
            let ClipContent::Audio(m) = &mut clip.content else { unreachable!() };
            m.path = Some(file.into());
            project.track_mut(track).unwrap().clips.push(clip);
        }
        let ids: Vec<Uid> = project.track(track).unwrap().clips.iter().map(|c| c.id).collect();
        let heard = |p: &Project, at: f64| {
            let c = p.track(track).unwrap().clips.iter().find(|c| c.start <= at && c.end() > at)?;
            let (ClipContent::Audio(m), piece) = (&c.content, c.pieces()[0]) else { return None };
            let source = m.slices.sounding(piece.content + at - piece.start, c.visible_content()).first()?.0;
            Some((m.path.clone()?, (source * 1000.0).round()))
        };
        // Beats 3 to 6: the last beat of a, then two of b.
        let before: Vec<_> = (0..32).map(|k| heard(&project, k as f64 * 0.25 + 0.125)).collect();
        assert!(before.iter().all(Option::is_some));
        assert!(project.reverse_time(&ids, 3.0, 6.0));
        let after: Vec<_> = (0..32).map(|k| heard(&project, k as f64 * 0.25 + 0.125)).collect();
        let mut expected = before.clone();
        expected[12..24].reverse();
        assert_eq!(after, expected);
    }
}
