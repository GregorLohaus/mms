//! Joining: the clips a time range covers on a track, made one sliced clip of exactly that range,
//! with a slice where each clip played and nothing where none did. Audio and video slices play the
//! file as the clips did; MIDI and animation ones play an original made of what the clips played.

use std::sync::Arc;

use super::clip::Piece;
use super::note_ops::NoteLayer;
use super::{Clip, ClipContent, Frame, MediaRef, NextId, PitchEdits, Project, Segment, Slice, Slices, Uid};

/// A stretch of one of the joined clips, in song beats: where it starts, until where it is heard
/// (the next stretch takes over where they overlap).
struct Part<'a> {
    clip: &'a Clip,
    piece: Piece,
    end: f64,
}

fn parts<'a>(clips: &[&'a Clip], overlap: bool) -> Vec<Part<'a>> {
    let mut parts: Vec<Part> = clips
        .iter()
        .flat_map(|c| {
            c.pieces().into_iter().map(move |piece| Part { clip: c, end: piece.end, piece })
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

/// The notes one clip made of `clips` has changed, of each take's file: in each stretch of it those
/// of the clip playing it from `start` to `end` of the song. None where two play the same stretch
/// each with its own.
fn join_pitch(clips: &[&Clip], start: f64, end: f64, seconds_per_beat: f64) -> Option<Vec<(u32, PitchEdits)>> {
    let media = |c: &&'_ Clip| match &c.content {
        ClipContent::Audio(m) | ClipContent::Video(m) => Some(m.clone()),
        _ => None,
    };
    let all: Vec<(MediaRef, Vec<Piece>)> = clips.iter().filter_map(|c| Some((media(c)?, c.pieces()))).collect();
    let takes: Vec<u32> = all.first()?.0.files().map(|f| f.0).collect();
    let joined = takes.into_iter().map(|take| {
        let parts: Vec<(&PitchEdits, Vec<(f64, f64)>)> = all
            .iter()
            .filter_map(|(m, pieces)| {
                let inside = pieces.iter().filter(|p| p.start < end - 1e-9 && p.end > start + 1e-9);
                let heard = inside.flat_map(|p| {
                    let (a, b) = (p.start.max(start), p.end.min(end));
                    m.heard_of(take, p.content + (a - p.start), b - a, seconds_per_beat).into_iter().map(|h| h.source)
                });
                Some((m.pitch_of(take)?, heard.collect()))
            })
            .collect();
        Some((take, PitchEdits::joined(&parts)?))
    });
    joined.collect()
}

/// What a part played over a stretch of its clip's content (see `join_slices`).
type Played<'a> = dyn Fn(&Part, f64, f64) -> Vec<(Segment, Option<Slice>)> + 'a;

/// The joined clip's slices: one where each part played (and nothing between), playing the stretch
/// of the original that part did, plus the parts' own slices. `source` gives, for a part, what it
/// played over its stretch of its clip's content: segments of the original with the slice each
/// comes from. The fades into the first slice and out of the last are left on the slices.
fn join_slices(parts: &[Part], start: f64, source: &Played) -> Vec<Slice> {
    let mut slices = Vec::new();
    let far = parts.iter().map(|p| p.end).fold(f64::MIN, f64::max);
    for part in parts {
        let (a, b) = (part.piece.start - start, part.end - start);
        let c = part.piece.content;
        let ((fin, fout), pass) = (part.clip.fades(), part.clip.pass(&part.piece));
        // A looped clip's at its ends, but for those that are the joined clip's (see `end_fades`).
        let ends = part.clip.end_fades();
        let first = (part.piece.start - part.clip.start).abs() < 1e-9 && a > 1e-9;
        let last = (part.end - part.clip.end()).abs() < 1e-9 && part.end < far - 1e-9;
        for (g, own) in source(part, c, c + (b - a)) {
            let (lo, _) = g.source();
            let mut slice = Slice { id: 0, start: a + (g.start - c), length: g.end - g.start, source: lo, reversed: g.reversed, fade_in: 0.0, fade_out: 0.0, crossfade: 0.0, gain: 1.0 };
            if let Some(own) = own {
                slice.gain = own.gain;
                if (g.start - own.start).abs() < 1e-9 {
                    slice.fade_in = own.fade_in;
                }
                if (g.end - own.end()).abs() < 1e-9 {
                    slice.fade_out = own.fade_out;
                }
                // Its crossfade, where what it crossfades with plays before it here too.
                if (g.start - own.start).abs() < 1e-9 && g.start > c + 1e-9 {
                    slice.crossfade = own.crossfade;
                }
            }
            // A clip's own fades go to the slices at its edges, or at its loop's in each pass.
            if (part.piece.start - pass.0).abs() < 1e-9 && (g.start - c).abs() < 1e-9 {
                slice.fade_in = slice.fade_in.max(fin);
            }
            if (part.end - pass.1).abs() < 1e-9 && (g.end - (c + b - a)).abs() < 1e-9 {
                slice.fade_out = slice.fade_out.max(fout);
            }
            if first && (g.start - c).abs() < 1e-9 {
                slice.fade_in = slice.fade_in.max(ends.0.min(slice.length));
            }
            if last && (g.end - (c + b - a)).abs() < 1e-9 {
                slice.fade_out = slice.fade_out.max(ends.1.min(slice.length));
            }
            slices.push(slice);
        }
    }
    for (i, s) in slices.iter_mut().enumerate() {
        s.id = i as u32 + 1;
    }
    slices
}

/// Where a joined clip's slices may draw from: everything any joined clip showed, and every
/// slice's part.
fn extent(parts: &[Part], slices: &[Slice]) -> (f64, f64) {
    let shown = parts.iter().map(|p| p.clip.visible_content());
    let played = slices.iter().map(|s| (s.source, s.source_end()));
    shown.chain(played).fold((f64::MAX, f64::MIN), |(lo, hi), (a, b)| (lo.min(a), hi.max(b)))
}

/// The joined file: a slice for each stretch of it a part played. Returns it with the fades of the
/// joined clip's own two edges, taken from the first and last slices when they reach them.
fn join_media(parts: &[Part], start: f64, length: f64) -> (MediaRef, f64, f64) {
    let (ClipContent::Audio(first) | ClipContent::Video(first)) = &parts[0].clip.content else { unreachable!("media parts") };
    let mut media = MediaRef { slices: Default::default(), ..first.clone() };
    let mut slices = join_slices(parts, start, &|part, a, b| match &part.clip.content {
        ClipContent::Audio(m) | ClipContent::Video(m) => m.slices.parts(a, b).into_iter().map(|(g, s)| (g, s.copied())).collect(),
        _ => Vec::new(),
    });
    let mut edges = (0.0, 0.0);
    if let Some(s) = slices.first_mut().filter(|s| s.start.abs() < 1e-9) {
        edges.0 = std::mem::take(&mut s.fade_in);
    }
    if let Some(s) = slices.last_mut().filter(|s| (s.end() - length).abs() < 1e-9) {
        edges.1 = std::mem::take(&mut s.fade_out);
    }
    let extent = extent(parts, &slices);
    media.slices = Slices::from_saved(slices, extent, Vec::new());
    (media, edges.0, edges.1)
}

/// The slices of a joined clip whose original is what its parts played, laid out where they
/// played it: one slice where each part played, nothing between.
fn as_heard(parts: &[Part], start: f64, length: f64) -> Slices {
    // Each part plays the original where it is; a clip's repeats one after another are one slice,
    // where they don't fade.
    let mut slices: Vec<(Uid, Slice)> = Vec::new();
    let made = join_slices(parts, start, &|_, a, b| vec![(Segment { start: a, end: b, base: a, reversed: false }, None)]);
    let mut made = made.into_iter();
    for part in parts {
        let (a, b) = (part.piece.start - start, part.end - start);
        let Some(s) = made.next() else { break };
        match slices.last_mut() {
            Some((clip, last)) if *clip == part.clip.id && (last.end() - a).abs() < 1e-9 && last.fade_out == 0.0 && s.fade_in == 0.0 => {
                last.length = b - last.start;
                last.fade_out = s.fade_out;
            }
            _ => slices.push((part.clip.id, Slice { source: s.start, ..s })),
        }
    }
    Slices::from_saved(slices.into_iter().map(|s| s.1).collect(), (0.0, length), Vec::new())
}

/// All the parts' notes as they were heard, each where it was, cut at the end of its part.
fn join_notes(parts: &[Part], start: f64) -> Vec<super::Note> {
    let mut notes = Vec::new();
    for part in parts {
        let ClipContent::Midi(m) = &part.clip.content else { continue };
        let (c, span) = (part.piece.content, part.end - part.piece.start);
        for n in m.slices.notes(&m.comped(), c, c + span).iter().filter(|n| n.start >= c - 1e-9 && n.start < c + span - 1e-9) {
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

/// The parts' layers, each over what of its stretch lies in a part.
fn join_layers(parts: &[Part], start: f64, ids: &mut NextId) -> Vec<NoteLayer> {
    let mut layers: Vec<NoteLayer> = Vec::new();
    for part in parts {
        let ClipContent::Midi(m) = &part.clip.content else { continue };
        let (a, c, span) = (part.piece.start - start, part.piece.content, part.end - part.piece.start);
        for l in m.layers.iter().filter(|l| l.start < c + span - 1e-9 && l.end > c + 1e-9) {
            layers.push(NoteLayer { id: ids.give(), start: a + l.start.max(c) - c, end: a + l.end.min(c + span) - c, ..l.clone() });
        }
    }
    layers
}

/// The parts' frames where they showed, as they showed: each part starts with what showed at its
/// start.
fn join_frames(parts: &[Part], start: f64) -> Vec<Frame> {
    let mut frames: Vec<Frame> = Vec::new();
    for part in parts {
        let ClipContent::Animation(d) = &part.clip.content else { continue };
        let (a, b) = (part.piece.start - start, part.end - start);
        let c = part.piece.content;
        for (at, frame) in d.changes(c, c + (b - a)) {
            let strokes = frame.map_or_else(|| Arc::new(Vec::new()), |i| d.frames[i].strokes.clone());
            let tween = frame.is_some_and(|i| d.frames[i].tween);
            frames.push(Frame { beat: a + at - c, strokes, tween });
        }
    }
    frames.dedup_by(|later, earlier| {
        let same = (later.beat - earlier.beat).abs() < 1e-6;
        if same {
            *earlier = later.clone();
        }
        same
    });
    frames
}

impl Project {
    /// Joins, on each of `tracks`, the clips heard from `start` to `end` into one clip of exactly
    /// that range; parts of clips outside it stay as they are, and muted clips are left alone.
    /// The clips on a track must be of one kind, and audio or video ones play one file the same
    /// way. Where none of the tracks has a clip in the range, each gets an empty MIDI clip of it,
    /// as drawing one there makes. Returns the new clips, or why a track's clips can't be joined,
    /// changing nothing then.
    pub fn join_range(&mut self, start: f64, end: f64, tracks: &[Uid]) -> Result<Vec<Uid>, String> {
        if end - start <= 1e-9 {
            return Err("select a time range to join".into());
        }
        let seconds_per_beat = super::seconds_per_beat(self.tempo);
        let mut joined = Vec::new();
        for t in self.tracks.iter().filter(|t| tracks.contains(&t.id)) {
            let clips: Vec<&Clip> = t.clips.iter().filter(|c| !c.muted && c.start < end - 1e-9 && c.end() > start + 1e-9).collect();
            let Some(first) = clips.first() else { continue };
            if clips.iter().any(|c| c.kind() != first.kind()) {
                return Err(format!("{}: clips of different kinds can't be joined", t.name));
            }
            if clips.iter().all(|c| c.silent(start, end)) {
                return Err(format!("{}: nothing plays there to join", t.name));
            }
            if let ClipContent::Audio(a) | ClipContent::Video(a) = &first.content {
                for c in &clips {
                    if let ClipContent::Audio(b) | ClipContent::Video(b) = &c.content
                        && let Some(why) = mismatch(a, b)
                    {
                        return Err(format!("{}: these clips can't be one clip: {why}", t.name));
                    }
                }
                if join_pitch(&clips, start, end, seconds_per_beat).is_none() {
                    return Err(format!("{}: these clips can't be one clip: they play the same notes at different pitches", t.name));
                }
            }
            joined.push((t.id, clips.iter().map(|c| c.id).collect::<Vec<_>>()));
        }
        if joined.is_empty() {
            return self.fill_range(start, end, tracks);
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
            let Some(t) = self.tracks.iter().find(|t| t.id == track) else { continue };
            let clips: Vec<&Clip> = t.clips.iter().filter(|c| inside.contains(&c.id) && c.start >= start - 1e-9 && c.end() <= end + 1e-9).collect();
            let Some(first) = clips.first() else { continue };
            let length = end - start;
            let mut clip = Clip::new(id, first.name.clone(), first.kind(), start, length);
            clip.color = first.color;
            // Those at the ends of what is joined stay whole, over however many passes they go.
            let starts = clips.iter().find(|c| (c.start - start).abs() < 1e-9).map_or(0.0, |c| c.end_fades().0);
            let ends = clips.iter().find(|c| (c.end() - end).abs() < 1e-9).map_or(0.0, |c| c.end_fades().1);
            match &first.content {
                ClipContent::Audio(_) | ClipContent::Video(_) => {
                    let (mut media, fade_in, fade_out) = join_media(&parts(&clips, false), start, length);
                    for (take, pitch) in join_pitch(&clips, start, end, seconds_per_beat).into_iter().flatten() {
                        media.pitch_of_mut(take).into_iter().for_each(|p| *p = pitch.clone());
                    }
                    clip.content = if first.kind() == super::ClipKind::Video { ClipContent::Video(media) } else { ClipContent::Audio(media) };
                    (clip.fade_in, clip.fade_out) = (fade_in.max(starts), fade_out.max(ends));
                }
                // A joined clip of notes or frames is sliced too: its original is what the clips
                // played, a slice where each did.
                ClipContent::Midi(_) => {
                    let slices = as_heard(&parts(&clips, false), start, length);
                    let layers = join_layers(&parts(&clips, false), start, &mut self.next_id);
                    clip.content = ClipContent::Midi(super::MidiData { notes: join_notes(&parts(&clips, true), start), slices, layers, ..Default::default() });
                }
                ClipContent::Animation(_) => {
                    let parts = parts(&clips, false);
                    let slices = as_heard(&parts, start, length);
                    clip.content = ClipContent::Animation(super::Drawing { frames: join_frames(&parts, start), markers: Vec::new(), slices });
                    (clip.fade_in, clip.fade_out) = (starts, ends);
                }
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

    /// Puts an empty MIDI clip from `start` to `end` on each of `tracks` that can hold clips, none
    /// of which may have one there (a muted one isn't covered up).
    fn fill_range(&mut self, start: f64, end: f64, tracks: &[Uid]) -> Result<Vec<Uid>, String> {
        if !self.clips_in_range(start + 1e-9, end - 1e-9, tracks).is_empty() {
            return Err("only muted clips in the selected range".into());
        }
        let free: Vec<Uid> = self.tracks.iter().filter(|t| t.takes_clips() && tracks.contains(&t.id)).map(|t| t.id).collect();
        let mut made = Vec::new();
        for id in free {
            let clip = self.new_clip(super::ClipKind::Midi, start, end - start);
            let Some(track) = self.track_mut(id) else { continue };
            made.push(clip.id);
            track.clips.push(clip);
            track.clips.sort_by(|a, b| a.start.total_cmp(&b.start));
        }
        if made.is_empty() { Err("no track in the selected range holds clips".into()) } else { Ok(made) }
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
        m.slices.play(c).map(|p| (p, m.slices.reversed_at(c)))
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
    fn joined_audio_keeps_the_notes_each_clip_changed() {
        let mut project = Project::empty();
        project.tempo = 120.0;
        let track = project.add_track("Audio");
        let first = audio(&mut project, track, 0.0, 4.0, "/voice.wav");
        // A note in each half of the four seconds of the file two clips play one after the other.
        let found = [(0.5, 60.2), (2.5, 64.1)].map(|(at, pitch)| crate::model::PitchNote::found(at, at + 0.8, pitch));
        let second = project.split_clip(first, 2.0).unwrap();
        let mut change = |id, at: f64, by: f64| {
            let ClipContent::Audio(m) = &mut project.clip_mut(id).unwrap().content else { unreachable!() };
            m.pitch.change(&found, &[at], |n| n.edit.shift = by);
        };
        change(first, 0.6, 1.0);
        change(second, 0.6, 5.0);
        change(second, 1.2, 2.0);
        let id = project.join_range(0.0, 4.0, &[track]).unwrap()[0];
        let ClipContent::Audio(m) = &project.clip(id).unwrap().content else { unreachable!() };
        // The first note crosses from one into the other at a second: each half as it was.
        assert_eq!(m.pitch.iter().map(|n| (n.start, n.end, n.edit.shift)).collect::<Vec<_>>(), [(0.5, 1.0, 1.0), (1.0, 1.3, 2.0)]);
        // Two that play the same of it each its own way can't be one.
        let other = audio(&mut project, track, 4.0, 4.0, "/voice.wav");
        let ClipContent::Audio(m) = &mut project.clip_mut(other).unwrap().content else { unreachable!() };
        m.pitch.change(&found, &[0.6], |n| n.edit.shift = -3.0);
        assert!(project.join_range(0.0, 8.0, &[track]).unwrap_err().contains("different pitches"));
    }

    #[test]
    fn joined_audio_plays_what_its_clips_did_with_gaps_between() {
        let mut project = Project::empty();
        let track = project.add_track("Audio");
        let a = audio(&mut project, track, 0.0, 8.0, "/loop.wav");
        let b = project.split_clip(a, 4.0).unwrap();
        project.clip_mut(b).unwrap().start = 10.0;
        project.clip_mut(a).unwrap().reverse_range(1.0, 2.0, crate::model::View::Song);
        let before: Vec<_> = (0..56).map(|k| heard(&project, track, k as f64 * 0.25 + 0.1)).collect();
        let made = project.join_range(1.0, 13.0, &[track]).unwrap();
        assert_eq!(made.len(), 1);
        let t = project.track(track).unwrap();
        assert_eq!(t.clips.len(), 3, "the parts before and after the range stay clips of their own");
        let joined = project.clip(made[0]).unwrap();
        assert_eq!((joined.start, joined.length, joined.offset), (1.0, 12.0, 0.0));
        let ClipContent::Audio(m) = &joined.content else { unreachable!() };
        assert!(m.slices.at(4.0).is_none(), "nothing where no clip was: {:?}", &m.slices[..]);
        assert!(m.slices.iter().any(|s| (s.start - 9.0).abs() < 1e-9), "and a slice where the next sat");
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
    fn a_silent_stretch_of_a_file_isnt_joined_or_turned_around() {
        let mut project = Project::empty();
        let track = project.add_track("Audio");
        let id = audio(&mut project, track, 0.0, 8.0, "/loop.wav");
        project.silence_time(id, 2.0, 6.0, crate::model::View::Song, true);
        let before = project.clone();
        assert!(project.join_range(3.0, 5.0, &[track]).unwrap_err().contains("nothing plays"));
        assert!(!project.reverse_time(&[id], 3.0, 5.0));
        assert!(project.tracks == before.tracks, "and stays as it was");
        assert!(project.join_range(1.0, 5.0, &[track]).is_ok(), "with something playing in it, it is");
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
    fn joining_where_no_clip_is_makes_an_empty_one_of_the_range() {
        let mut project = Project::empty();
        let a = project.add_track("A");
        let b = project.add_track("B");
        let group = project.add_track("Group");
        project.track_mut(group).unwrap().group = true;
        let mut after = project.new_clip(ClipKind::Midi, 12.0, 4.0);
        after.muted = true;
        project.track_mut(a).unwrap().clips.push(after);
        let made = project.join_range(1.0, 12.0, &[a, b, group]).unwrap();
        assert_eq!(made.len(), 2, "one on each track, none on the group");
        for id in &made {
            let clip = project.clip(*id).unwrap();
            assert_eq!((clip.kind(), clip.start, clip.length), (ClipKind::Midi, 1.0, 11.0));
        }
        let starts: Vec<f64> = project.track(a).unwrap().clips.iter().map(|c| c.start).collect();
        assert_eq!(starts, vec![1.0, 12.0], "the clip it ends at stays");

        let before = project.clone();
        assert!(project.join_range(13.0, 14.0, &[a]).unwrap_err().contains("muted"));
        assert!(project.join_range(1.0, 12.0, &[group]).is_err());
        assert_eq!(project, before, "nothing changes");
        project.join_range(0.0, 14.0, &[b, group]).unwrap();
        assert_eq!(project.track(b).unwrap().clips.len(), 1);
        project.join_range(0.0, 16.0, &[a, b]).unwrap();
        assert_eq!(project.track(b).unwrap().clips.len(), 1, "with clips there, they are joined as before");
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
        let joined = project.clip(made[0]).unwrap();
        assert_eq!(joined.length, 8.0);
        let ClipContent::Midi(m) = &joined.content else { unreachable!() };
        let spans: Vec<(f64, f64)> = m.slices.iter().map(|s| (s.start, s.end())).collect();
        assert_eq!(spans, vec![(0.0, 4.0), (6.0, 8.0)], "a slice where each clip played");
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
