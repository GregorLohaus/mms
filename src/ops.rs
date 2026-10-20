use crate::model::{Clip, Project, Uid};
use crate::session::{Selection, TimeSelection};

fn time_tracks(selection: &Selection) -> Option<(TimeSelection, Vec<Uid>)> {
    let time = selection.time?;
    Some((time, selection.time_tracks.iter().copied().collect()))
}

pub fn delete_time(project: &mut Project, selection: &mut Selection) -> Option<&'static str> {
    let (time, tracks) = time_tracks(selection)?;
    project.delete_range(time.start, time.end, &tracks);
    selection.prune(project);
    Some("Delete Time")
}

pub fn duplicate_time(project: &mut Project, selection: &mut Selection) -> Option<&'static str> {
    let (time, tracks) = time_tracks(selection)?;
    let new = project.duplicate_range(time.start, time.end, &tracks);
    let len = time.end - time.start;
    selection.time = Some(TimeSelection {
        start: time.end,
        end: time.end + len,
    });
    selection.clips = new.into_iter().collect();
    Some("Duplicate Time")
}

pub fn split_time(project: &mut Project, selection: &mut Selection) -> Option<&'static str> {
    let (time, tracks) = time_tracks(selection)?;
    let inside = project.clips_in_range(time.start, time.end, &tracks);
    project.split_at(time.start, &inside);
    let inside = project.clips_in_range(time.start, time.end, &tracks);
    project.split_at(time.end, &inside);
    selection.clips = project.clips_in_range(time.start, time.end, &tracks).into_iter().collect();
    Some("Split at Selection")
}

pub fn reverse(project: &mut Project, selection: &Selection, clips: &[Uid]) -> Option<&'static str> {
    let mut done = false;
    for id in clips {
        let Some(track) = project.clip_track(*id).map(|t| t.id) else { continue };
        let range = match selection.time {
            Some(t) if selection.time_tracks.contains(&track) => Some((t.start, t.end)),
            Some(_) => None,
            None => project.clip(*id).map(|c| (c.start, c.end())),
        };
        if let (Some((a, b)), Some(clip)) = (range, project.clip_mut(*id)) {
            done |= clip.reverse_range(a, b);
        }
    }
    done.then_some("Reverse")
}

pub fn split_at_playhead(project: &mut Project, selection: &mut Selection, at: f64) -> Option<&'static str> {
    let targets: Vec<Uid> = if selection.clips.is_empty() {
        selection
            .track
            .and_then(|t| project.track(t))
            .map(|t| t.clips.iter().filter(|c| c.start < at && c.end() > at).map(|c| c.id).collect())
            .unwrap_or_default()
    } else {
        selection.clips.iter().copied().collect()
    };
    (!project.split_at(at, &targets).is_empty()).then_some("Split at Playhead")
}

pub fn slice(project: &mut Project, selection: &mut Selection, clip: Option<Uid>, at: f64, all_tracks: bool) -> Option<&'static str> {
    let targets: Vec<Uid> = if all_tracks {
        project
            .tracks
            .iter()
            .flat_map(|t| &t.clips)
            .filter(|c| c.start < at && c.end() > at)
            .map(|c| c.id)
            .collect()
    } else {
        clip.into_iter().collect()
    };
    let new = project.split_at(at, &targets);
    if new.is_empty() {
        return None;
    }
    selection.clips = new.into_iter().collect();
    Some(if all_tracks { "Slice All Tracks" } else { "Slice Clip" })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Clipboard {
    pub clips: Vec<(usize, Clip)>,
    pub length: f64,
}

fn leaves(project: &Project) -> Vec<Uid> {
    project.tracks.iter().filter(|t| !t.group).map(|t| t.id).collect()
}

pub fn copy(project: &Project, selection: &Selection) -> Option<Clipboard> {
    let leaves = leaves(project);
    let rank = |t: Uid| leaves.iter().position(|x| *x == t);
    let mut picked: Vec<(usize, Clip)> = Vec::new();
    let length;
    if let Some(time) = selection.time {
        for (r, track) in leaves.iter().enumerate().filter(|(_, t)| selection.time_tracks.contains(*t)) {
            for clip in project.track(*track).map_or(&[][..], |t| &t.clips) {
                if let Some(mut part) = clip.trimmed(time.start, time.end) {
                    part.start -= time.start;
                    picked.push((r, part));
                }
            }
        }
        length = time.end - time.start;
    } else {
        let clips: Vec<(usize, &Clip)> = selection.clips.iter().filter_map(|id| Some((rank(project.clip_track(*id)?.id)?, project.clip(*id)?))).collect();
        let origin = clips.iter().map(|c| c.1.start).fold(f64::MAX, f64::min);
        length = clips.iter().map(|c| c.1.end()).fold(f64::MIN, f64::max) - origin;
        picked = clips.into_iter().map(|(r, c)| (r, Clip { start: c.start - origin, ..c.clone() })).collect();
    }
    let base = picked.iter().map(|p| p.0).min()?;
    Some(Clipboard { clips: picked.into_iter().map(|(r, c)| (r - base, c)).collect(), length })
}

pub fn cut(project: &mut Project, selection: &mut Selection) -> Option<Clipboard> {
    let board = copy(project, selection)?;
    if selection.time.is_some() {
        delete_time(project, selection);
    } else {
        let ids: Vec<Uid> = selection.clips.iter().copied().collect();
        project.remove_clips(&ids);
    }
    selection.prune(project);
    Some(board)
}

pub fn paste(project: &mut Project, selection: &mut Selection, board: &Clipboard, at: f64) -> Vec<Uid> {
    let leaves = leaves(project);
    if leaves.is_empty() {
        return Vec::new();
    }
    let base = selection
        .track
        .and_then(|t| project.track_index(t))
        .and_then(|i| project.tracks[i..].iter().find(|t| !t.group))
        .and_then(|t| leaves.iter().position(|x| *x == t.id))
        .unwrap_or(0);
    let mut made = Vec::new();
    for (r, clip) in &board.clips {
        let track = leaves[(base + r).min(leaves.len() - 1)];
        let mut copy = clip.clone();
        copy.id = project.new_id();
        copy.start += at;
        made.push(copy.id);
        if let Some(t) = project.track_mut(track) {
            t.clips.push(copy);
        }
    }
    project.settle(&made);
    selection.time = None;
    selection.clips = made.iter().copied().filter(|id| project.locate_clip(*id).is_some()).collect();
    made
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ClipKind;
    use crate::session::TimeSelection;

    #[test]
    fn copied_clips_paste_at_the_target_track_keeping_their_layout() {
        let mut p = Project::empty();
        let a = p.add_track("A");
        let b = p.add_track("B");
        let c = p.add_track("C");
        let one = p.new_clip(ClipKind::Midi, 4.0, 4.0);
        let two = p.new_clip(ClipKind::Audio, 6.0, 2.0);
        let ids = [one.id, two.id];
        p.track_mut(a).unwrap().clips.push(one);
        p.track_mut(b).unwrap().clips.push(two);
        let mut sel = Selection { clips: ids.into(), ..Default::default() };
        let board = copy(&p, &sel).unwrap();
        assert_eq!(board.length, 4.0);
        sel.track = Some(b);
        let made = paste(&mut p, &mut sel, &board, 16.0);
        assert_eq!(made.len(), 2);
        let place = |t: Uid| p.track(t).unwrap().clips.iter().filter(|c| c.start >= 16.0).map(|c| (c.kind(), c.start, c.length)).collect::<Vec<_>>();
        assert_eq!(place(b), vec![(ClipKind::Midi, 16.0, 4.0)]);
        assert_eq!(place(c), vec![(ClipKind::Audio, 18.0, 2.0)]);
        assert_eq!(sel.clips.len(), 2);
    }

    #[test]
    fn time_ranges_copy_and_cut_across_tracks() {
        let mut p = Project::empty();
        let a = p.add_track("A");
        let b = p.add_track("B");
        let long = p.new_clip(ClipKind::Midi, 0.0, 8.0);
        p.track_mut(a).unwrap().clips.push(long);
        let mut sel = Selection { time: Some(TimeSelection { start: 2.0, end: 6.0 }), time_tracks: [a].into(), ..Default::default() };
        let board = cut(&mut p, &mut sel).unwrap();
        assert_eq!(board.clips.len(), 1);
        assert_eq!((board.clips[0].1.start, board.clips[0].1.length, board.length), (0.0, 4.0, 4.0));
        let spans: Vec<(f64, f64)> = p.track(a).unwrap().clips.iter().map(|c| (c.start, c.end())).collect();
        assert_eq!(spans, vec![(0.0, 2.0), (6.0, 8.0)]);
        sel.track = Some(b);
        paste(&mut p, &mut sel, &board, 10.0);
        let pasted = &p.track(b).unwrap().clips[0];
        assert_eq!((pasted.start, pasted.length, pasted.offset), (10.0, 4.0, 2.0));
    }
}
