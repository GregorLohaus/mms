use std::collections::BTreeSet;

use eframe::egui::{self, CursorIcon, Painter, Rect, Response, Stroke, Ui, pos2};

use super::axis::TimeAxis;
use super::theme;
use crate::keymap::{self, Action};
use crate::model::{Project, TimeBoard, Uid, View};
use crate::session::{Session, TimeSelection, Tool};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TimeOp {
    Delete,
    /// Leaves no slice there, what the slices play staying as it is.
    DeleteSliced,
    Duplicate,
    /// Cut into slices there, the copy playing the same material.
    DuplicateSliced,
    Split,
    Loop,
}

pub fn time_drag(ui: &Ui, response: &Response, axis: &TimeAxis, session: &mut Session, origin: f64, anchor: &mut Option<(f64, f32)>, tracks: &dyn Fn(f32, f32) -> BTreeSet<Uid>) {
    if session.tool != Tool::Time {
        return;
    }
    let bypass = keymap::active(ui, Action::SnapBypass);
    let snap = session.grid.snap(axis.px_per_beat);
    let at = |x: f32| snap.apply(axis.beat(x) + origin, bypass).max(0.0);
    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(o) = ui.input(|i| i.pointer.press_origin())
    {
        *anchor = Some((at(o.x), o.y));
    }
    if response.dragged_by(egui::PointerButton::Primary)
        && let (Some((a, ay)), Some(pos)) = (*anchor, response.interact_pointer_pos())
    {
        let beat = at(pos.x);
        let (start, end) = (a.min(beat), a.max(beat));
        session.selection.time_tracks = tracks(ay.min(pos.y), ay.max(pos.y));
        session.selection.time = (end - start > 1e-9).then_some(TimeSelection { start, end });
        // A time range lets go of the picked slices (see `slices::keys`).
        session.slices = None;
    }
    if response.drag_stopped() {
        *anchor = None;
    }
    if response.clicked() {
        session.selection.time = None;
    }
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::Text);
    }
}

pub fn paint_band(painter: &Painter, rect: Rect, axis: &TimeAxis, time: Option<TimeSelection>, origin: f64) {
    let Some(t) = time else { return };
    let (x0, x1) = (axis.x(t.start - origin), axis.x(t.end - origin));
    if x1 < rect.left() || x0 > rect.right() {
        return;
    }
    painter.rect_filled(Rect::from_x_y_ranges(x0.max(rect.left())..=x1.min(rect.right()), rect.y_range()), 0.0, theme::select().gamma_multiply(0.1));
    for x in [x0, x1] {
        if x >= rect.left() && x <= rect.right() {
            painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0_f32, theme::select().gamma_multiply(0.6)));
        }
    }
}

pub fn paint_slice(painter: &Painter, x: f32, top: f32, bottom: f32) {
    painter.line_segment([pos2(x, top), pos2(x, bottom)], Stroke::new(1.5_f32, theme::select()));
}

/// The key pressed for a time range in the editor. Picked notes keep Delete and Duplicate for
/// themselves: the range has them only while no note is picked.
pub fn time_op(ui: &Ui, session: &Session, delete: Action, duplicate: Action) -> Option<TimeOp> {
    if !session.focus.edits() || session.selection.time.is_none() || ui.ctx().wants_keyboard_input() {
        return None;
    }
    let picked = !session.selection.notes.is_empty();
    [(delete, TimeOp::Delete), (duplicate, TimeOp::Duplicate), (Action::Split, TimeOp::Split), (Action::LoopSelection, TimeOp::Loop)]
        .into_iter()
        .filter(|(_, op)| !(picked && matches!(op, TimeOp::Delete | TimeOp::Duplicate)))
        .find(|(action, _)| ui.ctx().input_mut(|i| keymap::pressed(i, *action)))
        .map(|(_, op)| op)
}

pub fn reverse(ui: &Ui, project: &mut Project, session: &mut Session, clips: &[Uid], view: View) {
    if !session.focus.edits() || ui.ctx().wants_keyboard_input() || !ui.ctx().input_mut(|i| keymap::pressed(i, Action::Reverse)) {
        return;
    }
    if let Some(label) = crate::ops::reverse(project, &mut session.selection, clips, view) {
        session.action_label = Some(label.into());
    }
}

/// Those of `clips` on the tracks the time selection is over: all, where it names none.
pub fn on_tracks(project: &Project, session: &Session, clips: &[Uid]) -> Vec<Uid> {
    let tracks = &session.selection.time_tracks;
    clips.iter().copied().filter(|id| project.clip_track(*id).is_some_and(|t| tracks.is_empty() || tracks.contains(&t.id))).collect()
}

/// `op` on the time selection in `clips`, shown as `view` shows them.
pub fn apply(project: &mut Project, session: &mut Session, clips: &[Uid], op: TimeOp, view: View) {
    let Some(time) = session.selection.time else { return };
    let chosen = on_tracks(project, session, clips);
    let label = match op {
        TimeOp::Delete | TimeOp::DeleteSliced => {
            for id in chosen {
                project.silence_time(id, time.start, time.end, view, op == TimeOp::DeleteSliced);
            }
            session.selection.prune(project);
            "Delete Time"
        }
        TimeOp::Duplicate | TimeOp::DuplicateSliced => {
            let sliced = op == TimeOp::DuplicateSliced;
            let Some(at) = project.duplicate_time_in(&chosen, time.start, time.end, view, sliced) else { return };
            session.selection.time = Some(TimeSelection { start: at, end: at + time.end - time.start });
            if sliced { "Duplicate Time Sliced" } else { "Duplicate Time" }
        }
        TimeOp::Loop => {
            // A launcher's slot goes round a loop of its own, not the song's.
            let slot = clips.first().filter(|id| project.slot_of(**id).is_some());
            if let Some(clip) = slot.and_then(|id| project.clip_mut(*id)) {
                let origin = clip.start - clip.offset;
                clip.set_loop(Some((time.start - origin, time.end - origin)));
            } else {
                project.loop_range = (time.start, time.end);
                session.transport.looping = true;
            }
            "Loop Selection"
        }
        // Cut inside the clips (see `clip_editor`).
        TimeOp::Split => return,
    };
    session.action_label = Some(label.into());
}

/// What is heard in the time selection in `clips` on its tracks (see `Project::copy_time`).
fn copy(project: &Project, session: &Session, clips: &[Uid], view: View) -> Option<TimeBoard> {
    let t = session.selection.time?;
    project.copy_time(&on_tracks(project, session, clips), t.start, t.end, view)
}

fn beats(length: f64) -> String {
    if (length - length.round()).abs() < 1e-6 { format!("{}", length.round()) } else { format!("{length:.2}") }
}

/// Cut Time: the time selection copied as Copy copies it, then deleted from `clips` as Delete
/// deletes it, one step; `sliced`, by leaving no slice there, what the slices play staying as it is.
/// Either pastes as written or sliced. Says whether there was anything to cut.
pub fn cut(project: &mut Project, session: &mut Session, clips: &[Uid], sliced: bool, view: View) -> bool {
    let Some(mut board) = copy(project, session, clips, view) else { return false };
    board.gone = !sliced;
    session.status = Some((format!("Cut {} beats", beats(board.length)), std::time::Instant::now()));
    session.keep_time(board);
    apply(project, session, clips, if sliced { TimeOp::DeleteSliced } else { TimeOp::Delete }, view);
    session.action_label = Some(if sliced { "Cut Time Sliced" } else { "Cut Time" }.into());
    true
}

/// A time range in clips: Copy takes what is heard in it, as written and as slices, Cut takes it and
/// deletes it, Cut Sliced takes it and leaves a gap between the slices either side; Paste puts it as
/// written (notes or frames over what is there) and Paste Sliced as slices with what they play of
/// their own, at the start of the time selection, else at the playhead; Duplicate Sliced cuts the
/// range into slices and places linked copies right after it. Plain Duplicate is the time ops'.
pub fn range_keys(ui: &Ui, project: &mut Project, session: &mut Session, clips: &[Uid], view: View) {
    if !session.focus.edits() || ui.ctx().wants_keyboard_input() {
        return;
    }
    let pressed = |action| ui.ctx().input_mut(|i| keymap::pressed(i, action));
    let time = session.selection.time;
    // Picked notes are copied themselves, not the range they are in.
    let ranged = time.is_some() && session.selection.notes.is_empty();
    if ranged && pressed(Action::RangeCopy) {
        if let Some(board) = copy(project, session, clips, view) {
            session.status = Some((format!("Copied {} beats", beats(board.length)), std::time::Instant::now()));
            session.keep_time(board);
        }
        return;
    }
    for (action, sliced) in [(Action::RangeCutSliced, true), (Action::RangeCut, false)] {
        if ranged && pressed(action) {
            cut(project, session, clips, sliced, view);
            return;
        }
    }
    if let Some(board) = session.range_clipboard.clone()
        && let Some(sliced) = [(Action::RangePasteSliced, true), (Action::RangePaste, false)].into_iter().find(|(action, _)| pressed(*action)).map(|(_, sliced)| sliced)
    {
        let playhead = match clips {
            [id] => session.playhead_in(project, *id),
            _ => session.transport.playhead,
        };
        let at = time.map_or(playhead, |t| t.start);
        let pasted = match (view, clips) {
            (View::Alone, [id]) => project.clip_track(*id).map(|t| t.id).filter(|_| project.paste_time_into(&board, *id, at, sliced)).map(|t| (at, vec![t])),
            _ => paste_target(project, session, clips, at).and_then(|track| project.paste_time(&board, track, at, sliced)),
        };
        match pasted {
            Some((at, tracks)) => {
                session.selection.time = Some(TimeSelection { start: at, end: at + board.length });
                session.selection.time_tracks = tracks.into_iter().collect();
                session.action_label = Some(if sliced { "Paste Time Sliced" } else { "Paste Time" }.into());
            }
            None => session.status = Some(("What was copied can't play in this clip: it is another file or another kind of clip".into(), std::time::Instant::now())),
        }
        return;
    }
    if time.is_some() && pressed(Action::Join) {
        join(project, session, clips, view);
        return;
    }
    if time.is_some() && pressed(Action::RangeDuplicateSliced) {
        apply(project, session, clips, TimeOp::DuplicateSliced, view);
    }
}

/// Join Time: what is heard in the time selection made one clip of exactly that time on each of its
/// tracks, in place, as in the arranger. With a clip open on its own, the new one is then open.
fn join(project: &mut Project, session: &mut Session, clips: &[Uid], view: View) {
    let Some(t) = session.selection.time else { return };
    let chosen = on_tracks(project, session, clips);
    let Some((start, end)) = chosen.first().and_then(|id| project.song_time(*id, t.start, t.end, view)) else {
        session.status = Some(("The clip doesn't play all of that time in the song".into(), std::time::Instant::now()));
        return;
    };
    if let Some(id) = chosen.first().filter(|id| project.slot_of(**id).is_some()) {
        let join = crate::joining::Join { slot: Some(*id), start, end, tracks: Vec::new() };
        match join.ask(project, session) {
            Ok(None) => {}
            Ok(Some(_)) => {
                session.selection.time = Some(TimeSelection { start: 0.0, end: end - start });
                session.action_label = Some("Join Clips".into());
            }
            Err(why) => session.status = Some((why, std::time::Instant::now())),
        }
        return;
    }
    session.selection.time = Some(TimeSelection { start, end });
    session.selection.time_tracks = chosen.iter().filter_map(|id| project.clip_track(*id)).map(|t| t.id).collect();
    match crate::ops::join_time(project, session) {
        Ok(None) => {}
        Ok(Some(label)) => {
            if view == View::Alone {
                session.selection.editor_clip = session.selection.clips.first().copied();
            }
            session.action_label = Some(label.into());
        }
        Err(why) => session.status = Some((why, std::time::Instant::now())),
    }
}

/// The track a paste at `at` goes onto: of those the time selection is on, else the selected one,
/// else any of `clips`', the first with a clip there, or else the first.
fn paste_target(project: &Project, session: &Session, clips: &[Uid], at: f64) -> Option<Uid> {
    let shown: Vec<Uid> = project.tracks.iter().map(|t| t.id).filter(|t| clips.iter().any(|c| project.clip_track(*c).is_some_and(|x| x.id == *t))).collect();
    let chosen = |t: &Uid| if session.selection.time.is_some() && !session.selection.time_tracks.is_empty() { session.selection.time_tracks.contains(t) } else { session.selection.track == Some(*t) };
    let there = |t: &Uid| project.track(*t).is_some_and(|t| t.clips.iter().any(|c| at >= c.start - 1e-9 && at < c.end() - 1e-9));
    let first = |f: &dyn Fn(&Uid) -> bool| shown.iter().copied().find(|t| f(t));
    first(&|t| chosen(t) && there(t)).or_else(|| first(&chosen)).or_else(|| first(&there)).or_else(|| shown.first().copied())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ClipContent, Note};

    fn paste(project: &mut Project, id: Uid, board: &TimeBoard, at: f64, sliced: bool) -> bool {
        let start = project.clip(id).unwrap().start - project.clip(id).unwrap().offset;
        project.paste_time_into(board, id, start + at, sliced)
    }

    fn spans(notes: &[Note]) -> Vec<(u8, f64, f64)> {
        let mut v: Vec<(u8, f64, f64)> = notes.iter().map(|n| (n.pitch, n.start, n.length)).collect();
        v.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        v
    }

    fn notes() -> Vec<Note> {
        let mut v = vec![Note::new(60, 0.0, 1.0, 0.8), Note::new(62, 1.5, 2.0, 0.8), Note::new(64, 2.0, 0.5, 0.8), Note::new(65, 4.0, 1.0, 0.8)];
        for (i, n) in v.iter_mut().enumerate() {
            n.id = i as u32 + 1;
        }
        v
    }

    #[test]
    fn deleting_time_trims_notes_that_cross_the_range() {
        let mut m = crate::model::MidiData { notes: notes(), ..Default::default() };
        assert!(m.delete_range(2.0, 1.0));
        let n = m.notes;
        assert_eq!(spans(&n), vec![(60, 0.0, 1.0), (62, 1.5, 0.5), (62, 3.0, 0.5), (65, 4.0, 1.0)]);
        let ids: BTreeSet<u32> = n.iter().map(|n| n.id).collect();
        assert_eq!(ids.len(), n.len());
    }

    #[test]
    fn duplicating_time_copies_notes_after_the_range_over_what_was_there() {
        let mut project = Project::empty();
        let track = project.add_track("Keys");
        let mut clip = project.new_clip(crate::model::ClipKind::Midi, 0.0, 8.0);
        clip.content = ClipContent::Midi(crate::model::MidiData { notes: notes(), ..Default::default() });
        let id = clip.id;
        project.track_mut(track).unwrap().clips.push(clip);
        assert_eq!(project.duplicate_time_in(&[id], 1.0, 3.0, View::Alone, false), Some(3.0));
        let ClipContent::Midi(m) = &project.clip(id).unwrap().content else { unreachable!() };
        assert_eq!(spans(&m.notes), vec![(60, 0.0, 1.0), (62, 1.5, 2.0), (64, 2.0, 0.5), (62, 3.5, 1.5), (64, 4.0, 0.5)], "the note at 4 gives way to the copy");
    }

    #[test]
    fn duplicated_notes_go_into_the_takes_they_came_from_as_pasted_ones_do() {
        use crate::model::{ClipKind, CompSegment, Take};
        let mut project = Project::empty();
        let keys = project.add_track("Keys");
        let mut clip = project.new_clip(ClipKind::Midi, 0.0, 8.0);
        if let ClipContent::Midi(m) = &mut clip.content {
            m.takes.push(Take { id: 1, notes: vec![Note::new(60, 0.0, 0.5, 0.8), Note::new(62, 1.0, 0.5, 0.8)] });
            m.takes.push(Take { id: 2, notes: vec![Note::new(72, 2.0, 0.5, 0.8), Note::new(74, 3.0, 0.5, 0.8)] });
            for (i, n) in m.takes.iter_mut().flat_map(|t| t.notes.iter_mut()).enumerate() {
                n.id = i as u32 + 1;
            }
            m.comp_range(1, 0.0, 2.0);
            m.comp_range(2, 2.0, 4.0);
        }
        let id = clip.id;
        project.track_mut(keys).unwrap().clips.push(clip);
        let mut session = Session::default();
        session.selection.time = Some(TimeSelection { start: 0.0, end: 2.0 });
        session.selection.time_tracks = [keys].into();
        apply(&mut project, &mut session, &[id], TimeOp::Duplicate, View::Song);
        let ClipContent::Midi(m) = &project.clip(id).unwrap().content else { unreachable!() };
        let take = |t: u32| spans(&m.takes.iter().find(|x| x.id == t).unwrap().notes);
        assert_eq!(take(1), vec![(60, 0.0, 0.5), (62, 1.0, 0.5), (60, 2.0, 0.5), (62, 3.0, 0.5)], "the copies are in take 1, which they came from");
        assert_eq!(take(2), vec![(72, 2.0, 0.5), (74, 3.0, 0.5)], "take 2 keeps its notes");
        assert_eq!(m.comp_over(2.0, 4.0), vec![CompSegment { start: 0.0, end: 2.0, take: 1 }], "and take 1 plays where they went");
        assert_eq!(session.action_label.as_deref(), Some("Duplicate Time"));
    }

    /// A sliced crash clip as one was reported: at beat 128, 64 beats long, looping its first 32,
    /// played A B C C by four slices of 8, B from a beat late and the second C again from 16; a
    /// D#2 of 12 beats from 8 heard through B and, from 16, through both Cs.
    fn sliced_crash() -> (Project, Uid, Uid) {
        use crate::model::{ClipKind, Slice, Slices};
        let mut project = Project::empty();
        let track = project.add_track("Crash");
        let mut clip = project.new_clip(ClipKind::Midi, 128.0, 64.0);
        clip.loop_region = Some((0.0, 32.0));
        if let ClipContent::Midi(m) = &mut clip.content {
            let notes = [(49, 0.0, 1.0), (50, 4.0, 1.0), (49, 8.0, 1.0), (51, 8.0, 12.0), (52, 20.0, 2.0), (51, 22.0, 1.0), (50, 23.0, 1.0)];
            m.notes = notes.iter().enumerate().map(|(i, (p, s, l))| Note { id: i as u32 + 1, ..Note::new(*p, *s, *l, 0.8) }).collect();
            let slice = |id, start, source| Slice { id, start, length: 8.0, source, reversed: false, fade_in: 0.0, fade_out: 0.0, crossfade: 0.0, gain: 1.0 };
            m.slices = Slices::from_saved(vec![slice(1, 0.0, 0.0), slice(7, 8.0, 9.0), slice(10, 16.0, 16.0), slice(11, 24.0, 16.0)], (0.0, 32.0), Vec::new());
        }
        let id = clip.id;
        project.track_mut(track).unwrap().clips.push(clip);
        (project, track, id)
    }

    fn crash_notes(project: &Project, id: Uid) -> Vec<(u8, f64, f64)> {
        let ClipContent::Midi(m) = &project.clip(id).unwrap().content else { unreachable!() };
        spans(&m.notes)
    }

    fn crash_played(project: &Project, id: Uid) -> Vec<(u8, f64, f64)> {
        let ClipContent::Midi(m) = &project.clip(id).unwrap().content else { unreachable!() };
        spans(&m.played(0.0, 32.0))
    }

    #[test]
    fn duplicating_the_end_of_a_held_note_into_a_slice_keeps_the_note() {
        // The last beat of the D#2, where B plays it, duplicated into the first C, which plays the
        // same part: the D#2 held into C gives way to the copy there, and only there, where before
        // all 12 beats of it were gone.
        let (mut project, track, id) = sliced_crash();
        let mut session = Session::default();
        session.selection.time = Some(TimeSelection { start: 143.0, end: 144.0 });
        session.selection.time_tracks = [track].into();
        apply(&mut project, &mut session, &[id], TimeOp::Duplicate, View::Song);
        assert_eq!(crash_notes(&project, id), vec![(49, 0.0, 1.0), (50, 4.0, 1.0), (49, 8.0, 1.0), (51, 8.0, 8.0), (51, 16.0, 1.0), (51, 17.0, 3.0), (52, 20.0, 2.0), (51, 22.0, 1.0), (50, 23.0, 1.0)], "the D#2 is kept on either side of the copy");
        assert_eq!(
            crash_played(&project, id),
            vec![
                (49, 0.0, 1.0),
                (50, 4.0, 1.0),
                (51, 8.0, 7.0),
                (51, 15.0, 1.0),
                (51, 16.0, 1.0),
                (51, 17.0, 3.0),
                (52, 20.0, 2.0),
                (51, 22.0, 1.0),
                (50, 23.0, 1.0),
                (51, 24.0, 1.0),
                (51, 25.0, 3.0),
                (52, 28.0, 2.0),
                (51, 30.0, 1.0),
                (50, 31.0, 1.0)
            ],
            "B still plays the D#2 up to the range, the copy plays right after it, and both Cs play on as they did after it"
        );
        assert_eq!(session.selection.time, Some(TimeSelection { start: 144.0, end: 145.0 }));
    }

    #[test]
    fn cutting_time_copies_the_range_and_deletes_it_through_the_slices() {
        // Two beats of the D#2 where B plays it, cut: copied as it plays, and gone from the part B
        // plays there, the note cut at both edges (the first C, playing the same part, loses it
        // too), where before Cmd+X did nothing in the editor.
        let spec = keymap::spec(Action::RangeCut);
        assert!(spec.scopes.contains(&keymap::Scope::NoteEditor) && spec.defaults.iter().any(|b| b.key == Some(egui::Key::X) && b.mods == egui::Modifiers::COMMAND), "Cmd+X cuts a time range in the note editor");
        let (mut project, track, id) = sliced_crash();
        let mut session = Session::default();
        session.selection.time = Some(TimeSelection { start: 142.0, end: 144.0 });
        session.selection.time_tracks = [track].into();
        assert!(cut(&mut project, &mut session, &[id], false, View::Song));
        let board = session.range_clipboard.as_ref().unwrap();
        let Some(crate::model::Material::Notes(copied)) = &board.laid().played else { panic!("notes copied") };
        assert_eq!(spans(copied), vec![(51, 0.0, 2.0)]);
        assert_eq!(crash_notes(&project, id), vec![(49, 0.0, 1.0), (50, 4.0, 1.0), (49, 8.0, 1.0), (51, 8.0, 7.0), (51, 17.0, 3.0), (52, 20.0, 2.0), (51, 22.0, 1.0), (50, 23.0, 1.0)]);
        assert_eq!(
            crash_played(&project, id),
            vec![(49, 0.0, 1.0), (50, 4.0, 1.0), (51, 8.0, 6.0), (51, 17.0, 3.0), (52, 20.0, 2.0), (51, 22.0, 1.0), (50, 23.0, 1.0), (51, 25.0, 3.0), (52, 28.0, 2.0), (51, 30.0, 1.0), (50, 31.0, 1.0)]
        );
        assert_eq!(session.action_label.as_deref(), Some("Cut Time"));
        assert_eq!(session.selection.time, Some(TimeSelection { start: 142.0, end: 144.0 }), "the range stays to paste over");
        // Pasted back where it was, it plays as before.
        assert!(paste(&mut project, id, &session.range_clipboard.clone().unwrap(), 14.0, false));
        let played = crash_played(&project, id);
        assert!(played.contains(&(51, 14.0, 2.0)), "{played:?}");
    }

    /// A clip of `kind` at beat 8, 16 beats long, alone on its track, with beats 10 to 12 selected.
    fn selected(kind: crate::model::ClipKind) -> (Project, Session, Uid) {
        let mut project = Project::empty();
        let track = project.add_track("Track");
        let mut clip = project.new_clip(kind, 8.0, 16.0);
        if let ClipContent::Audio(m) | ClipContent::Video(m) = &mut clip.content {
            m.path = Some("/tone.wav".into());
        }
        let id = clip.id;
        project.track_mut(track).unwrap().clips.push(clip);
        let mut session = Session::default();
        session.selection.time = Some(TimeSelection { start: 10.0, end: 12.0 });
        session.selection.time_tracks = [track].into();
        session.selection.editor_clip = Some(id);
        (project, session, id)
    }

    fn clips(project: &Project) -> Vec<(Uid, f64, f64)> {
        project.tracks.iter().flat_map(|t| &t.clips).map(|c| (c.id, c.start, c.end())).collect()
    }

    /// What plays at beats of the content: the moment of the original, none where it is silent.
    fn plays(project: &Project, id: Uid, at: &[f64]) -> Vec<Option<f64>> {
        at.iter().map(|c| project.clip(id).unwrap().content.slices().play(*c)).collect()
    }

    #[test]
    fn cutting_or_deleting_time_in_an_audio_clip_leaves_silence_in_one_clip() {
        use crate::model::ClipKind;
        for (op, label) in [(Some(TimeOp::Delete), "Delete Time"), (None, "Cut Time")] {
            let (mut project, mut session, id) = selected(ClipKind::Audio);
            match op {
                Some(op) => apply(&mut project, &mut session, &[id], op, View::Song),
                None => assert!(cut(&mut project, &mut session, &[id], false, View::Song)),
            }
            assert_eq!(clips(&project), vec![(id, 8.0, 24.0)], "one clip, as long as it was");
            assert_eq!(plays(&project, id, &[1.0, 2.0, 3.9, 4.0]), vec![Some(1.0), None, None, Some(4.0)]);
            assert_eq!(session.action_label.as_deref(), Some(label));
            assert_eq!(session.selection.editor_clip, Some(id));
        }
        // Pasted back it plays as before, whichever way.
        for sliced in [false, true] {
            let (mut project, mut session, id) = selected(ClipKind::Audio);
            assert!(cut(&mut project, &mut session, &[id], sliced, View::Song));
            let board = session.range_clipboard.clone().unwrap();
            assert_eq!((board.length, board.laid().sliced.slices.len()), (2.0, 1));
            assert!(paste(&mut project, id, &board, 2.0, sliced));
            assert_eq!(plays(&project, id, &[1.0, 2.0, 3.9, 4.0]), vec![Some(1.0), Some(2.0), Some(3.9), Some(4.0)]);
        }
    }

    #[test]
    fn cutting_the_beginning_of_a_clip_keeps_it_the_clip_the_editor_has_open() {
        use crate::model::ClipKind;
        let (mut project, mut session, id) = selected(ClipKind::Audio);
        session.selection.time = Some(TimeSelection { start: 7.0, end: 9.0 });
        assert!(cut(&mut project, &mut session, &[id], false, View::Song));
        assert_eq!(clips(&project), vec![(id, 8.0, 24.0)]);
        assert_eq!(plays(&project, id, &[0.5, 1.0]), vec![None, Some(1.0)]);
        session.selection.prune(&project);
        assert_eq!(session.selection.editor_clip, Some(id));
    }

    #[test]
    fn deleting_all_a_file_plays_takes_the_time_out_of_its_clip() {
        use crate::model::ClipKind;
        let (mut project, mut session, id) = selected(ClipKind::Audio);
        session.selection.time = Some(TimeSelection { start: 8.0, end: 24.0 });
        apply(&mut project, &mut session, &[id], TimeOp::Delete, View::Song);
        assert_eq!(clips(&project), vec![], "not left playing the whole file again");
        // A whole pass of a loop: every pass would be silent, so all of it goes.
        let (mut project, mut session, id) = selected(ClipKind::Audio);
        project.clip_mut(id).unwrap().loop_region = Some((0.0, 4.0));
        session.selection.time = Some(TimeSelection { start: 12.0, end: 16.0 });
        apply(&mut project, &mut session, &[id], TimeOp::Delete, View::Song);
        assert_eq!(clips(&project), vec![]);
    }

    #[test]
    fn deleting_time_in_a_drawing_shows_nothing_there() {
        use crate::model::{ClipKind, Stroke};
        for op in [TimeOp::Delete, TimeOp::DeleteSliced] {
            let (mut project, mut session, id) = selected(ClipKind::Animation);
            let ClipContent::Animation(d) = &mut project.clip_mut(id).unwrap().content else { unreachable!() };
            d.add_stroke(0.0, Stroke::plain([0, 0, 0, 255], 4.0, vec![[0.5, 0.5]]));
            apply(&mut project, &mut session, &[id], op, View::Song);
            assert_eq!(clips(&project), vec![(id, 8.0, 24.0)]);
            let ClipContent::Animation(d) = &project.clip(id).unwrap().content else { unreachable!() };
            let drawn = |c: f64| d.shown(c).is_some_and(|s| !s.is_empty());
            assert_eq!([1.0, 2.5, 3.5, 5.0].map(drawn), [true, false, false, true], "{op:?}");
        }
    }

    #[test]
    fn cutting_time_sliced_leaves_what_other_slices_play_alone() {
        let (mut project, track, id) = sliced_crash();
        let (written, played) = (crash_notes(&project, id), crash_played(&project, id));
        let mut session = Session::default();
        // The first C, which the second plays too.
        session.selection.time = Some(TimeSelection { start: 144.0, end: 152.0 });
        session.selection.time_tracks = [track].into();
        assert!(cut(&mut project, &mut session, &[id], true, View::Song));
        assert_eq!(session.action_label.as_deref(), Some("Cut Time Sliced"));
        assert_eq!(crash_notes(&project, id), written, "no note is deleted");
        let silent: Vec<_> = played.iter().filter(|n| n.1 < 16.0 || n.1 >= 24.0).copied().collect();
        assert_eq!(crash_played(&project, id), silent, "only the part cut is silent");
        let board = session.range_clipboard.clone().unwrap();
        for sliced in [false, true] {
            let mut back = project.clone();
            assert!(paste(&mut back, id, &board, 16.0, sliced));
            assert_eq!(crash_played(&back, id), played, "pasted back, sliced {sliced}");
        }
    }

    #[test]
    fn each_cut_delete_and_paste_is_one_step_that_undoes_and_redoes() {
        use crate::history::History;
        use crate::model::{ClipKind, Stroke};
        for kind in [ClipKind::Audio, ClipKind::Video, ClipKind::Midi, ClipKind::Animation] {
            let (mut project, mut session, id) = selected(kind);
            match &mut project.clip_mut(id).unwrap().content {
                ClipContent::Midi(m) => {
                    m.add(Note::new(60, 1.0, 6.0, 0.8));
                }
                ClipContent::Animation(d) => d.add_stroke(0.0, Stroke::plain([0, 0, 0, 255], 4.0, vec![[0.5, 0.5]])),
                _ => {}
            }
            let mut history = History::start(&project, &session.selection, "Start");
            // As the history has it: its media named.
            (project, session.selection) = history.replay(1).unwrap();
            let mut states = vec![(project.clone(), session.selection.clone())];
            let over = |start, end| Some(TimeSelection { start, end });
            for step in 0..5 {
                match step {
                    0 => assert!(cut(&mut project, &mut session, &[id], false, View::Song)),
                    1 => {
                        let board = session.range_clipboard.clone().unwrap();
                        assert!(paste(&mut project, id, &board, 2.0, true));
                        session.action_label = Some("Paste Time Sliced".into());
                    }
                    2 => {
                        session.selection.time = over(12.0, 14.0);
                        assert!(cut(&mut project, &mut session, &[id], true, View::Song));
                    }
                    3 => {
                        // The beginning, the clip staying the one it was.
                        session.selection.time = over(8.0, 9.0);
                        apply(&mut project, &mut session, &[id], TimeOp::Delete, View::Song);
                    }
                    _ => {
                        session.selection.time = over(8.0, 24.0);
                        apply(&mut project, &mut session, &[id], TimeOp::Delete, View::Song);
                    }
                }
                history.commit(&mut project, &session.selection, false, session.action_label.take());
                states.push((project.clone(), session.selection.clone()));
                assert_eq!(history.entries().len(), step + 2, "{kind:?}: one step for edit {step}");
                assert_eq!(history.replay(step + 2).unwrap(), states[step + 1], "{kind:?}: edit {step} replayed");
            }
            for (k, (p, s)) in states.iter().enumerate().rev().skip(1) {
                history.undo(&mut project, &mut session.selection);
                assert_eq!((&project, &session.selection), (p, s), "{kind:?}: back to {k}");
            }
            for (k, (p, s)) in states.iter().enumerate().skip(1) {
                history.redo(&mut project, &mut session.selection);
                assert_eq!((&project, &session.selection), (p, s), "{kind:?}: on to {k}");
            }
        }
    }

    #[test]
    fn notes_cut_as_written_paste_back_sliced() {
        use crate::model::ClipKind;
        let (mut project, mut session, id) = selected(ClipKind::Midi);
        let ClipContent::Midi(m) = &mut project.clip_mut(id).unwrap().content else { unreachable!() };
        m.add(Note::new(60, 2.5, 1.0, 0.8));
        assert!(cut(&mut project, &mut session, &[id], false, View::Song));
        assert!(paste(&mut project, id, &session.range_clipboard.clone().unwrap(), 2.0, true));
        let ClipContent::Midi(m) = &project.clip(id).unwrap().content else { unreachable!() };
        assert_eq!(spans(&m.played(0.0, 16.0)), vec![(60, 2.5, 1.0)], "with notes of its own, the clip's being gone");
    }

    #[test]
    fn ranges_reach_looped_midi_and_media_clips() {
        use crate::model::ClipKind;
        let mut project = Project::empty();
        let keys = project.add_track("Keys");
        let vox = project.add_track("Vox");
        let mut midi = project.new_clip(ClipKind::Midi, 8.0, 16.0);
        midi.loop_region = Some((0.0, 4.0));
        if let ClipContent::Midi(m) = &mut midi.content {
            m.add(Note::new(60, 1.0, 1.0, 0.8));
            m.add(Note::new(64, 3.0, 0.5, 0.8));
        }
        let audio = project.new_clip(ClipKind::Audio, 8.0, 16.0);
        let (midi_id, audio_id) = (midi.id, audio.id);
        project.track_mut(keys).unwrap().clips.push(midi);
        project.track_mut(vox).unwrap().clips.push(audio);
        let mut session = Session::default();
        session.selection.time = Some(TimeSelection { start: 16.5, end: 17.5 });
        session.selection.time_tracks = [keys, vox].into();
        apply(&mut project, &mut session, &[midi_id, audio_id], TimeOp::Delete, View::Song);
        let ClipContent::Midi(m) = &project.clip(midi_id).unwrap().content else { unreachable!() };
        assert_eq!(spans(&m.notes), vec![(60, 1.5, 0.5), (64, 3.0, 0.5)]);
        assert_eq!(plays(&project, audio_id, &[8.0, 9.0, 9.5]), vec![Some(8.0), None, Some(9.5)]);
        assert_eq!(session.action_label.as_deref(), Some("Delete Time"));
    }
}
