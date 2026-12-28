use crate::model::{AutomationPoint, Clip, Project, Uid, View};
use crate::session::{Selection, TimeSelection};

fn time_tracks(selection: &Selection) -> Option<(TimeSelection, Vec<Uid>)> {
    let time = selection.time?;
    Some((time, selection.time_tracks.iter().copied().collect()))
}

/// Every automation lane in order down the arranger, by track and lane index: copied lanes paste
/// into the lanes the same distance down from the target.
fn lanes(project: &Project) -> Vec<(Uid, usize)> {
    let tracks = project.tracks.iter().chain(std::iter::once(&project.master));
    tracks.flat_map(|t| (0..t.automation.len()).map(move |l| (t.id, l))).collect()
}

fn lane_mut(project: &mut Project, (track, lane): (Uid, usize)) -> Option<&mut crate::model::AutomationLane> {
    project.track_mut(track)?.automation.get_mut(lane)
}

/// The lanes a time selection covers, if it covers lanes.
fn time_lanes(selection: &Selection) -> Option<(TimeSelection, Vec<(Uid, usize)>)> {
    let time = selection.time?;
    (!selection.time_lanes.is_empty()).then(|| (time, selection.time_lanes.iter().copied().collect()))
}

pub fn delete_time(project: &mut Project, selection: &mut Selection) -> Option<&'static str> {
    if let Some((time, chosen)) = time_lanes(selection) {
        for lane in chosen {
            if let Some(lane) = lane_mut(project, lane) {
                lane.clear_range(time.start, time.end);
            }
        }
        return Some("Clear Automation");
    }
    let (time, tracks) = time_tracks(selection)?;
    project.delete_range(time.start, time.end, &tracks);
    selection.prune(project);
    Some("Delete Time")
}

pub fn duplicate_time(project: &mut Project, selection: &mut Selection) -> Option<&'static str> {
    if let Some((time, chosen)) = time_lanes(selection) {
        let len = time.end - time.start;
        for lane in chosen {
            if let Some(lane) = lane_mut(project, lane) {
                let stretch = lane.copy_range(time.start, time.end);
                lane.paste(time.end, &stretch, len);
            }
        }
        selection.time = Some(TimeSelection { start: time.end, end: time.end + len });
        return Some("Duplicate Automation");
    }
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

/// Joins the clips in the selected time range, on each track it covers, into one clip of exactly
/// the range, and selects them; the error says why a track's clips can't be. An empty range gets
/// an empty clip of its length on each track. None where a file is written for it first, which
/// joins them when it is done (see `Join::ask`).
pub fn join_time(project: &mut Project, session: &mut crate::session::Session) -> Result<Option<&'static str>, String> {
    let (time, tracks) = time_tracks(&session.selection).ok_or("select a time range with the Time tool to join the clips in it")?;
    let empty = project.clips_in_range(time.start + 1e-9, time.end - 1e-9, &tracks).is_empty();
    let join = crate::joining::Join { slot: None, start: time.start, end: time.end, tracks };
    let Some(made) = join.ask(project, session)? else { return Ok(None) };
    let label = match made.len() {
        _ if !empty => "Join Clips",
        1 => "Add Clip",
        _ => "Add Clips",
    };
    session.selection.clips = made.into_iter().collect();
    session.selection.prune(project);
    Ok(Some(label))
}

/// Plays `clips` backwards: what `view` shows of them in the selected time on its tracks (see
/// `Project::reverse_time`), or without one all of each.
pub fn reverse(project: &mut Project, selection: &mut Selection, clips: &[Uid], view: View) -> Option<&'static str> {
    let done = match selection.time {
        Some(t) => {
            let chosen: Vec<Uid> = clips.iter().copied().filter(|id| project.clip_track(*id).is_some_and(|t| selection.time_tracks.contains(&t.id))).collect();
            match view {
                View::Song => project.reverse_time(&chosen, t.start, t.end),
                View::Alone => chosen.into_iter().filter(|id| project.clip_mut(*id).is_some_and(|c| c.reverse_range(t.start, t.end, view))).count() > 0,
            }
        }
        None => clips.iter().filter(|id| project.clip_mut(**id).is_some_and(|c| c.reverse_range(f64::NEG_INFINITY, f64::INFINITY, view))).count() > 0,
    };
    selection.prune(project);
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
    /// Stretches of automation, each by how far down from the topmost copied lane it was.
    pub lanes: Vec<(usize, Vec<AutomationPoint>)>,
    pub length: f64,
}

impl Clipboard {
    /// What it holds, for a status message.
    pub fn describe(&self) -> String {
        let (n, what) = if self.lanes.is_empty() { (self.clips.len(), "clip") } else { (self.lanes.len(), "automation lane") };
        format!("{n} {what}{}", if n == 1 { "" } else { "s" })
    }
}

fn leaves(project: &Project) -> Vec<Uid> {
    project.tracks.iter().filter(|t| t.takes_clips()).map(|t| t.id).collect()
}

pub fn copy(project: &Project, selection: &Selection) -> Option<Clipboard> {
    if let Some((time, chosen)) = time_lanes(selection) {
        let order = lanes(project);
        let rank = |l: &(Uid, usize)| order.iter().position(|x| x == l);
        let base = chosen.iter().filter_map(rank).min()?;
        let picked = chosen
            .iter()
            .filter_map(|l| Some((rank(l)? - base, project.track(l.0)?.automation.get(l.1)?.copy_range(time.start, time.end))))
            .filter(|(_, points)| !points.is_empty())
            .collect::<Vec<_>>();
        return (!picked.is_empty()).then(|| Clipboard { clips: Vec::new(), lanes: picked, length: time.end - time.start });
    }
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
    Some(Clipboard { clips: picked.into_iter().map(|(r, c)| (r - base, c)).collect(), lanes: Vec::new(), length })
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

/// Pastes copied automation at `at`: the topmost stretch into the topmost lane of the time
/// selection (or the lane clicked last), the rest into the lanes below it. Says whether any went in.
pub fn paste_lanes(project: &mut Project, selection: &mut Selection, board: &Clipboard, at: f64) -> bool {
    let order = lanes(project);
    let target = match time_lanes(selection) {
        Some((_, chosen)) => chosen.iter().filter_map(|l| order.iter().position(|x| x == l)).min(),
        None => selection.lane.and_then(|l| order.iter().position(|x| *x == l)),
    };
    let Some(base) = target else { return false };
    let mut pasted = std::collections::BTreeSet::new();
    for (r, points) in &board.lanes {
        let Some(&lane) = order.get(base + r) else { continue };
        if let Some(target) = lane_mut(project, lane) {
            target.paste(at, points, board.length);
            pasted.insert(lane);
        }
    }
    let any = !pasted.is_empty();
    if any {
        selection.time = Some(TimeSelection { start: at, end: at + board.length });
        selection.time_tracks.clear();
        selection.time_lanes = pasted;
    }
    any
}

pub fn paste(project: &mut Project, selection: &mut Selection, board: &Clipboard, at: f64) -> Vec<Uid> {
    let leaves = leaves(project);
    if leaves.is_empty() {
        return Vec::new();
    }
    let base = selection
        .track
        .and_then(|t| project.track_index(t))
        .and_then(|i| project.tracks[i..].iter().find(|t| t.takes_clips()))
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

/// Opens (`Some(true)`) or closes the automation lanes of every track that has some, the master
/// too; without
/// `open`, opens them all unless they all are and `shown`, then closes them. Opening them shows
/// lanes at all (`shown`, the session's). Says which it did, or nothing when no track has a lane.
pub fn expand_automation(project: &mut Project, shown: &mut bool, open: Option<bool>) -> Option<bool> {
    let tracks: Vec<_> = project.tracks.iter_mut().chain(std::iter::once(&mut project.master)).filter(|t| !t.automation.is_empty()).collect();
    if tracks.is_empty() {
        return None;
    }
    let open = open.unwrap_or_else(|| !*shown || tracks.iter().any(|t| !t.automation_open));
    for track in tracks {
        track.automation_open = open;
    }
    *shown |= open;
    Some(open)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ClipKind;
    use crate::session::TimeSelection;

    #[test]
    fn expanding_automation_opens_every_track_with_lanes_then_closes_them() {
        let mut p = Project::empty();
        let a = p.add_track("A");
        let b = p.add_track("B");
        let bare = p.add_track("Bare");
        p.track_mut(a).unwrap().ensure_lane(crate::model::ParamTarget::Volume);
        p.track_mut(b).unwrap().ensure_lane(crate::model::ParamTarget::Pan);
        p.master.ensure_lane(crate::model::ParamTarget::Volume);
        p.track_mut(a).unwrap().automation_open = true;
        let master = p.master.id;
        let open = |p: &Project| [a, b, bare, master].map(|t| p.track(t).unwrap().automation_open);
        let mut shown = true;
        assert_eq!(expand_automation(&mut p, &mut shown, None), Some(true));
        assert_eq!(open(&p), [true, true, false, true], "the master's lanes open with the tracks'");
        assert_eq!(expand_automation(&mut p, &mut shown, None), Some(false));
        assert_eq!(open(&p), [false, false, false, false]);
        assert!(shown);
        assert_eq!(expand_automation(&mut p, &mut shown, Some(false)), Some(false));
        assert_eq!(expand_automation(&mut p, &mut shown, Some(true)), Some(true));
        assert_eq!(open(&p), [true, true, false, true]);
        // The master's lane closed: the next A opens it rather than closing the rest.
        p.master.automation_open = false;
        assert_eq!(expand_automation(&mut p, &mut shown, None), Some(true));
        assert_eq!(open(&p), [true, true, false, true]);
        // All open but none shown: the lanes are shown, not closed.
        shown = false;
        assert_eq!(expand_automation(&mut p, &mut shown, None), Some(true));
        assert!(shown);
        let mut empty = Project::empty();
        empty.add_track("Bare");
        assert_eq!(expand_automation(&mut empty, &mut shown, None), None);
        // Only the master automated: A opens its lanes.
        empty.master.ensure_lane(crate::model::ParamTarget::Volume);
        assert_eq!(expand_automation(&mut empty, &mut shown, None), Some(true));
        assert!(empty.master.automation_open);
    }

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

    #[test]
    fn automation_copies_into_other_lanes_and_leaves_clips_alone() {
        use crate::model::{AutomationLane, AutomationPoint, ParamTarget};
        let mut p = Project::empty();
        let a = p.add_track("A");
        let b = p.add_track("B");
        let clip = p.new_clip(ClipKind::Midi, 0.0, 16.0);
        p.track_mut(a).unwrap().clips.push(clip);
        let mut volume = AutomationLane::new(ParamTarget::Volume);
        volume.points = vec![AutomationPoint::new(0.0, 0.0), AutomationPoint::new(8.0, 1.0)];
        p.track_mut(a).unwrap().automation.push(volume);
        let mut pan = AutomationLane::new(ParamTarget::Pan);
        pan.points = vec![AutomationPoint::new(0.0, 0.5)];
        p.track_mut(b).unwrap().automation.push(pan);

        let mut sel = Selection { time: Some(TimeSelection { start: 0.0, end: 8.0 }), time_lanes: [(a, 0)].into(), ..Default::default() };
        let board = copy(&p, &sel).unwrap();
        assert_eq!((board.lanes.len(), board.clips.len()), (1, 0), "a lane selection copies the curve, not the clip under it");
        sel.time = None;
        sel.time_lanes.clear();
        sel.lane = Some((b, 0));
        assert!(paste_lanes(&mut p, &mut sel, &board, 16.0));
        let pan = &p.track(b).unwrap().automation[0];
        assert!((pan.value_at(20.0).unwrap() - 0.5).abs() < 1e-6, "the ramp lands in the other track's lane");
        assert_eq!(pan.value_at(8.0), Some(0.5), "which is unchanged before it");
        assert_eq!(sel.time_lanes, [(b, 0)].into(), "and the pasted stretch is selected");

        duplicate_time(&mut p, &mut sel);
        assert!((p.track(b).unwrap().automation[0].value_at(28.0).unwrap() - 0.5).abs() < 1e-6, "duplicate repeats it after itself");
        delete_time(&mut p, &mut sel);
        assert_eq!(p.track(a).unwrap().clips.len(), 1, "no clip was touched");
    }
}
