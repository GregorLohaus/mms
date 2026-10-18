use crate::model::{Project, Uid};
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
