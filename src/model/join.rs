//! Joining: the clips a time range covers on a track, made one clip of exactly that range. Audio
//! and video become one clip of the file with a slice where each clip sat (and gaps where none
//! did), MIDI one clip of all their notes, animation one drawing of all their frames.

use std::sync::Arc;

use super::clip::Piece;
use super::{Clip, ClipContent, Frame, MediaRef, Project, Slice, Uid};

/// A stretch of one of the joined clips, in song beats: where it starts, until where it is heard
/// (the next stretch takes over where they overlap), and whether it is its clip's first or last.
struct Part<'a> {
    clip: &'a Clip,
    piece: Piece,
    end: f64,
    first: bool,
    last: bool,
}

fn parts<'a>(clips: &[&'a Clip], overlap: bool) -> Vec<Part<'a>> {
    let mut parts: Vec<Part> = clips
        .iter()
        .flat_map(|c| {
            let pieces = c.pieces();
            let n = pieces.len();
            pieces.into_iter().enumerate().map(move |(i, piece)| Part { clip: c, end: piece.end, piece, first: i == 0, last: i + 1 == n })
        })
        .collect();
    parts.sort_by(|a, b| a.piece.start.total_cmp(&b.piece.start));
    if !overlap {
        for i in 1..parts.len() {
            let next = parts[i].piece.start;
            parts[i - 1].end = parts[i - 1].end.min(next);
        }
        parts.retain(|p| p.end - p.piece.start > 1e-9);
    }
    parts
}

/// Why two files' clips can't be one clip, if they can't.
fn mismatch(a: &MediaRef, b: &MediaRef) -> Option<&'static str> {
    if a.path != b.path || a.id != b.id {
        Some("they play different files")
    } else if a.stretch != b.stretch || a.picture != b.picture || a.tempo != b.tempo || a.markers != b.markers {
        Some("they time the file differently")
    } else if a.gain != b.gain {
        Some("their gains differ")
    } else {
        None
    }
}

/// The joined file: a slice where each part starts, carrying the part's own slices, a gap slice
/// where no part plays, and the clips' fades at their edges. Returns it with the fades of the
/// joined clip's own two edges.
fn join_media(parts: &[Part], start: f64, length: f64) -> (MediaRef, f64, f64) {
    let (ClipContent::Audio(first) | ClipContent::Video(first)) = &parts[0].clip.content else { unreachable!("media parts") };
    let mut media = MediaRef { slices: Default::default(), ..first.clone() };
    let gap = |at: f64, fade_out: f64| Slice { at, base: 0.0, reversed: false, auto: false, fade_in: 0.0, fade_out, gap: true };
    let (mut cursor, mut fade_out) = (0.0, 0.0);
    let mut edges = (0.0, 0.0);
    for part in parts {
        let (ClipContent::Audio(m) | ClipContent::Video(m)) = &part.clip.content else { continue };
        let (a, b) = (part.piece.start - start, part.end - start);
        if a > cursor + 1e-9 {
            media.slices.push(gap(cursor, fade_out));
            fade_out = 0.0;
        }
        let (fin, fout) = part.clip.fades();
        let c = part.piece.content;
        let fade_in = if part.first { fin } else { 0.0 };
        media.slices.push(Slice { at: a, base: m.slices.play(c), reversed: m.slices.reversed_at(c), auto: false, fade_in, fade_out, gap: m.slices.gap_at(c) });
        let span = b - a;
        media.slices.extend(m.slices.iter().filter(|s| s.at > c + 1e-9 && s.at < c + span - 1e-9).map(|s| Slice { at: a + s.at - c, ..*s }));
        fade_out = if part.last && (part.end - part.piece.end).abs() < 1e-9 { fout } else { 0.0 };
        cursor = b;
    }
    if cursor < length - 1e-9 {
        media.slices.push(gap(cursor, fade_out));
    } else {
        edges.1 = fade_out;
    }
    // The fade into the joined clip's start is its own.
    if let Some(s) = media.slices.first_mut().filter(|s| s.at.abs() < 1e-9) {
        edges.0 = std::mem::take(&mut s.fade_in);
    }
    (media, edges.0, edges.1)
}

/// All the parts' notes, each where it was heard, cut at the end of its part.
fn join_notes(parts: &[Part], start: f64) -> Vec<super::Note> {
    let mut notes = Vec::new();
    for part in parts {
        let ClipContent::Midi(m) = &part.clip.content else { continue };
        let (c, span) = (part.piece.content, part.end - part.piece.start);
        for n in m.notes.iter().filter(|n| n.start >= c - 1e-9 && n.start < c + span - 1e-9) {
            let mut note = if n.end() > c + span + 1e-9 { n.split_at(c + span).0 } else { n.clone() };
            note.start = part.piece.start - start + (n.start - c);
            notes.push(note);
        }
    }
    notes.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.pitch.cmp(&b.pitch)));
    for (i, n) in notes.iter_mut().enumerate() {
        n.id = i as u32 + 1;
    }
    notes
}

/// The parts' frames where they showed: each part starts with what showed at its start, a gap
/// with an empty frame.
fn join_frames(parts: &[Part], start: f64, length: f64) -> super::Drawing {
    let mut frames: Vec<Frame> = Vec::new();
    let blank = |beat: f64| Frame { beat, strokes: Arc::new(Vec::new()), tween: false };
    let mut cursor = 0.0;
    for part in parts {
        let ClipContent::Animation(d) = &part.clip.content else { continue };
        let (a, b) = (part.piece.start - start, part.end - start);
        if a > cursor + 1e-9 {
            frames.push(blank(cursor));
        }
        let c = part.piece.content;
        let time = d.time(c);
        let showing = d.frames.iter().rposition(|f| f.beat <= time + 1e-6);
        match (d.strokes_at(time), showing) {
            (Some(strokes), Some(i)) => frames.push(Frame { beat: a, strokes, tween: d.frames[i].tween }),
            _ => frames.push(blank(a)),
        }
        for f in &d.frames {
            let at = d.beat_of(f.beat);
            if at > c + 1e-9 && at < c + (b - a) - 1e-9 {
                frames.push(Frame { beat: a + at - c, strokes: f.strokes.clone(), tween: f.tween });
            }
        }
        cursor = b;
    }
    if cursor < length - 1e-9 {
        frames.push(blank(cursor));
    }
    frames.dedup_by(|later, earlier| {
        let same = (later.beat - earlier.beat).abs() < 1e-6;
        if same {
            *earlier = later.clone();
        }
        same
    });
    super::Drawing { frames, markers: Vec::new(), slices: Default::default() }
}

impl Project {
    /// Joins, on each of `tracks`, the clips heard from `start` to `end` into one clip of exactly
    /// that range; parts of clips outside it stay as they are, and muted clips are left alone.
    /// The clips on a track must be of one kind, and audio or video ones play one file the same
    /// way. Returns the new clips, or why a track's clips can't be joined, changing nothing then.
    pub fn join_range(&mut self, start: f64, end: f64, tracks: &[Uid]) -> Result<Vec<Uid>, String> {
        if end - start <= 1e-9 {
            return Err("select a time range to join".into());
        }
        let mut joined = Vec::new();
        for t in self.tracks.iter().filter(|t| tracks.contains(&t.id)) {
            let clips: Vec<&Clip> = t.clips.iter().filter(|c| !c.muted && c.start < end - 1e-9 && c.end() > start + 1e-9).collect();
            let Some(first) = clips.first() else { continue };
            if clips.iter().any(|c| c.kind() != first.kind()) {
                return Err(format!("{}: clips of different kinds can't be joined", t.name));
            }
            if let ClipContent::Audio(a) | ClipContent::Video(a) = &first.content {
                for c in &clips {
                    if let ClipContent::Audio(b) | ClipContent::Video(b) = &c.content
                        && let Some(why) = mismatch(a, b)
                    {
                        return Err(format!("{}: these clips can't be one clip: {why}", t.name));
                    }
                }
            }
            joined.push((t.id, clips.iter().map(|c| c.id).collect::<Vec<_>>()));
        }
        if joined.is_empty() {
            return Err("no clips in the selected range".into());
        }
        let mut made = Vec::new();
        for (track, ids) in joined {
            // Only what lies in the range joins.
            let mut inside = Vec::new();
            for id in ids {
                let right = self.split_clip(id, start);
                let id = right.unwrap_or(id);
                self.split_clip(id, end);
                inside.push(id);
            }
            let id = self.new_id();
            let Some(t) = self.track(track) else { continue };
            let clips: Vec<&Clip> = t.clips.iter().filter(|c| inside.contains(&c.id) && c.start >= start - 1e-9 && c.end() <= end + 1e-9).collect();
            let Some(first) = clips.first() else { continue };
            let length = end - start;
            let mut clip = Clip::new(id, first.name.clone(), first.kind(), start, length);
            clip.color = first.color;
            match &first.content {
                ClipContent::Audio(_) | ClipContent::Video(_) => {
                    let (media, fade_in, fade_out) = join_media(&parts(&clips, false), start, length);
                    clip.content = if first.kind() == super::ClipKind::Video { ClipContent::Video(media) } else { ClipContent::Audio(media) };
                    (clip.fade_in, clip.fade_out) = (fade_in, fade_out);
                }
                ClipContent::Midi(_) => clip.content = ClipContent::Midi(super::MidiData { notes: join_notes(&parts(&clips, true), start), ..Default::default() }),
                ClipContent::Animation(_) => clip.content = ClipContent::Animation(join_frames(&parts(&clips, false), start, length)),
            }
            let gone: Vec<Uid> = clips.iter().map(|c| c.id).collect();
            self.remove_clips(&gone);
            if let Some(t) = self.track_mut(track) {
                t.clips.push(clip);
                t.clips.sort_by(|a, b| a.start.total_cmp(&b.start));
            }
            made.push(id);
        }
        Ok(made)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ClipKind, Note, Stroke};

    /// What a track plays at `beat`: the moment of its file (None in a gap or with no clip there).
    fn heard(project: &Project, track: Uid, beat: f64) -> Option<(f64, bool)> {
        let clip = project.track(track)?.clips.iter().find(|c| !c.muted && beat >= c.start && beat < c.end())?;
        let ClipContent::Audio(m) = &clip.content else { return None };
        let c = clip.content_at(beat - clip.start);
        (!m.slices.gap_at(c)).then(|| (m.slices.play(c), m.slices.reversed_at(c)))
    }

    fn audio(project: &mut Project, track: Uid, start: f64, length: f64, path: &str) -> Uid {
        let mut clip = project.new_clip(ClipKind::Audio, start, length);
        let ClipContent::Audio(m) = &mut clip.content else { unreachable!() };
        m.path = Some(path.into());
        let id = clip.id;
        project.track_mut(track).unwrap().clips.push(clip);
        id
    }

    #[test]
    fn joined_audio_plays_what_its_clips_did_with_gaps_between() {
        let mut project = Project::empty();
        let track = project.add_track("Audio");
        let a = audio(&mut project, track, 0.0, 8.0, "/loop.wav");
        let b = project.split_clip(a, 4.0).unwrap();
        project.clip_mut(b).unwrap().start = 10.0;
        project.clip_mut(a).unwrap().reverse_range(1.0, 2.0);
        let before: Vec<_> = (0..56).map(|k| heard(&project, track, k as f64 * 0.25 + 0.1)).collect();
        let made = project.join_range(1.0, 13.0, &[track]).unwrap();
        assert_eq!(made.len(), 1);
        let t = project.track(track).unwrap();
        assert_eq!(t.clips.len(), 3, "the parts before and after the range stay clips of their own");
        let joined = project.clip(made[0]).unwrap();
        assert_eq!((joined.start, joined.length, joined.offset), (1.0, 12.0, 0.0));
        let ClipContent::Audio(m) = &joined.content else { unreachable!() };
        assert!(m.slices.iter().any(|s| s.gap && (s.at - 3.0).abs() < 1e-9), "a gap where no clip was: {:?}", m.slices);
        assert!(m.slices.iter().any(|s| !s.gap && (s.at - 9.0).abs() < 1e-9), "and a slice where the next sat");
        let after: Vec<_> = (0..56).map(|k| heard(&project, track, k as f64 * 0.25 + 0.1)).collect();
        for (k, (x, y)) in before.iter().zip(&after).enumerate() {
            let same = match (x, y) {
                (Some((a, ra)), Some((b, rb))) => (a - b).abs() < 1e-9 && ra == rb,
                (None, None) => true,
                _ => false,
            };
            assert!(same, "beat {}: {x:?} then {y:?}", k as f64 * 0.25 + 0.1);
        }
    }

    #[test]
    fn clips_of_different_files_or_kinds_stay_apart() {
        let mut project = Project::empty();
        let track = project.add_track("Audio");
        audio(&mut project, track, 0.0, 4.0, "/one.wav");
        audio(&mut project, track, 4.0, 4.0, "/two.wav");
        let before = project.clone();
        let error = project.join_range(0.0, 8.0, &[track]).unwrap_err();
        assert!(error.contains("different files"), "{error}");
        assert_eq!(project, before, "nothing changes");
        let clip = project.new_clip(ClipKind::Midi, 8.0, 4.0);
        project.track_mut(track).unwrap().clips.push(clip);
        assert!(project.join_range(6.0, 10.0, &[track]).unwrap_err().contains("different kinds"));
    }

    #[test]
    fn joined_midi_keeps_every_note_where_it_was_heard() {
        let mut project = Project::empty();
        let track = project.add_track("Keys");
        let mut first = project.new_clip(ClipKind::Midi, 0.0, 4.0);
        let ClipContent::Midi(m) = &mut first.content else { unreachable!() };
        m.add(Note::new(60, 0.0, 0.5, 0.8));
        m.add(Note::new(62, 1.0, 0.5, 0.8));
        // Looped: its bar of two plays twice.
        first.loop_region = Some((0.0, 2.0));
        let mut second = project.new_clip(ClipKind::Midi, 6.0, 2.0);
        let ClipContent::Midi(m) = &mut second.content else { unreachable!() };
        m.add(Note::new(67, 0.5, 1.0, 0.8));
        project.track_mut(track).unwrap().clips.extend([first, second]);
        let laid = |p: &Project| {
            let mut notes: Vec<(f64, u8)> = p.track(track).unwrap().laid_notes(&|_, _| true).iter().map(|n| (n.start, n.pitch)).collect();
            notes.sort_by(|a, b| a.0.total_cmp(&b.0));
            notes
        };
        let before = laid(&project);
        let made = project.join_range(0.0, 8.0, &[track]).unwrap();
        assert_eq!(laid(&project), before);
        assert_eq!(before, vec![(0.0, 60), (1.0, 62), (2.0, 60), (3.0, 62), (6.5, 67)]);
        assert_eq!(project.track(track).unwrap().clips.len(), 1);
        assert_eq!(project.clip(made[0]).unwrap().length, 8.0);
    }

    #[test]
    fn joined_animation_shows_each_frame_where_it_was_and_nothing_between() {
        let mut project = Project::empty();
        let track = project.add_track("Drawn");
        let stroke = |x: f32| Stroke::plain([0, 0, 0, 255], 4.0, vec![[x, 0.5]]);
        let mut first = project.new_clip(ClipKind::Animation, 0.0, 2.0);
        let ClipContent::Animation(d) = &mut first.content else { unreachable!() };
        d.add_stroke(0.0, stroke(0.1));
        d.add_stroke(1.0, stroke(0.2));
        let mut second = project.new_clip(ClipKind::Animation, 3.0, 2.0);
        second.offset = 1.0;
        let ClipContent::Animation(d) = &mut second.content else { unreachable!() };
        d.add_stroke(0.0, stroke(0.3));
        d.add_stroke(2.0, stroke(0.4));
        project.track_mut(track).unwrap().clips.extend([first, second]);
        let shown = |p: &Project, beat: f64| {
            let clip = p.track(track).unwrap().clips.iter().find(|c| beat >= c.start && beat < c.end())?;
            let ClipContent::Animation(d) = &clip.content else { return None };
            d.shown(clip.content_at(beat - clip.start)).filter(|s| !s.is_empty()).map(|s| s[0].points[0][0])
        };
        let before: Vec<_> = (0..20).map(|k| shown(&project, k as f64 * 0.25 + 0.1)).collect();
        project.join_range(0.0, 5.0, &[track]).unwrap();
        let after: Vec<_> = (0..20).map(|k| shown(&project, k as f64 * 0.25 + 0.1)).collect();
        assert_eq!(after, before);
        assert_eq!(before[10], None, "the gap shows nothing");
    }
}
