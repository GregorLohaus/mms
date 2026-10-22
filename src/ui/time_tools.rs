use std::collections::BTreeSet;

use eframe::egui::{self, CursorIcon, Painter, Rect, Response, Stroke, Ui, pos2};

use super::axis::TimeAxis;
use super::theme;
use crate::keymap::{self, Action};
use crate::model::{ClipContent, Note, Project, Uid, fresh_note_id, split_note};
use crate::session::{Focus, Selection, Session, TimeSelection, Tool};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TimeOp {
    Delete,
    Duplicate,
    Split,
    Loop,
}

pub fn time_drag(ui: &Ui, response: &Response, axis: &TimeAxis, session: &mut Session, origin: f64, anchor: &mut Option<(f64, f32)>, tracks: &dyn Fn(f32, f32) -> BTreeSet<Uid>) {
    if session.tool != Tool::Time {
        return;
    }
    let bypass = keymap::active(ui, Action::SnapBypass);
    let snap = session.snap;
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

pub fn time_op(ui: &Ui, session: &Session, delete: Action, duplicate: Action) -> Option<TimeOp> {
    if session.focus != Focus::Detail || session.selection.time.is_none() || ui.ctx().wants_keyboard_input() {
        return None;
    }
    [(delete, TimeOp::Delete), (duplicate, TimeOp::Duplicate), (Action::Split, TimeOp::Split), (Action::LoopSelection, TimeOp::Loop)]
        .into_iter()
        .find(|(action, _)| ui.ctx().input_mut(|i| keymap::pressed(i, *action)))
        .map(|(_, op)| op)
}

pub fn reverse(ui: &Ui, project: &mut Project, session: &mut Session, clips: &[Uid]) {
    if session.focus != Focus::Detail || ui.ctx().wants_keyboard_input() || !ui.ctx().input_mut(|i| keymap::pressed(i, Action::Reverse)) {
        return;
    }
    if let Some(label) = crate::ops::reverse(project, &session.selection, clips) {
        session.action_label = Some(label.into());
    }
}

pub fn delete_notes(notes: &mut Vec<Note>, a: f64, b: f64) {
    let mut kept = Vec::new();
    let mut tails = Vec::new();
    for n in notes.drain(..) {
        let (s, e) = (n.start, n.end());
        if e <= a + 1e-9 || s >= b - 1e-9 {
            kept.push(n);
            continue;
        }
        if s < a {
            kept.push(Note { length: a - s, ..n.clone() });
        }
        if e > b {
            tails.push(Note { start: b, length: e - b, ..n });
        }
    }
    for mut n in tails {
        n.id = fresh_note_id(&kept);
        kept.push(n);
    }
    *notes = kept;
}

pub fn duplicate_notes(notes: &mut Vec<Note>, a: f64, b: f64) {
    let copies: Vec<Note> = notes
        .iter()
        .filter(|n| n.start >= a - 1e-9 && n.start < b - 1e-9)
        .map(|n| Note { start: n.start + (b - a), length: n.length.min(b - n.start), ..n.clone() })
        .collect();
    for mut n in copies {
        n.id = fresh_note_id(notes);
        notes.push(n);
    }
}

pub fn split_notes(notes: &mut Vec<Note>, at: f64) {
    for i in 0..notes.len() {
        split_note(notes, i, at);
    }
}

pub fn apply(project: &mut Project, session: &mut Session, clips: &[Uid], op: TimeOp) {
    let Some(time) = session.selection.time else { return };
    let mut media = BTreeSet::new();
    for id in clips {
        let Some(track) = project.clip_track(*id).map(|t| t.id) else { continue };
        if !session.selection.time_tracks.contains(&track) {
            continue;
        }
        let Some(clip) = project.clip_mut(*id) else { continue };
        let mut ranges: Vec<(f64, f64)> = Vec::new();
        for p in clip.pieces() {
            let (s, e) = (time.start.max(p.start), time.end.min(p.end));
            let range = (p.content + s - p.start, p.content + e - p.start);
            if e > s && !ranges.iter().any(|r| (r.0 - range.0).abs() < 1e-9 && (r.1 - range.1).abs() < 1e-9) {
                ranges.push(range);
            }
        }
        match &mut clip.content {
            ClipContent::Midi(m) => {
                for (k, (a, b)) in ranges.into_iter().enumerate() {
                    match op {
                        TimeOp::Delete => delete_notes(&mut m.notes, a, b),
                        TimeOp::Duplicate if k == 0 => duplicate_notes(&mut m.notes, a, b),
                        TimeOp::Split => {
                            split_notes(&mut m.notes, a);
                            split_notes(&mut m.notes, b);
                        }
                        _ => {}
                    }
                }
            }
            _ => {
                media.insert(track);
            }
        }
    }
    if !media.is_empty() && op != TimeOp::Loop {
        let on_tracks = |p: &Project| -> BTreeSet<Uid> { p.tracks.iter().filter(|t| media.contains(&t.id)).flat_map(|t| t.clips.iter().map(|c| c.id)).collect() };
        let before = on_tracks(project);
        let mut selection = Selection { time: Some(time), time_tracks: media.clone(), ..Default::default() };
        match op {
            TimeOp::Delete => crate::ops::delete_time(project, &mut selection),
            TimeOp::Duplicate => crate::ops::duplicate_time(project, &mut selection),
            _ => crate::ops::split_time(project, &mut selection),
        };
        session.selection.clips.extend(selection.clips);
        session.selection.clips.extend(on_tracks(project).difference(&before));
        session.selection.prune(project);
    }
    match op {
        TimeOp::Duplicate => session.selection.time = Some(TimeSelection { start: time.end, end: 2.0 * time.end - time.start }),
        TimeOp::Loop => {
            project.loop_range = (time.start, time.end);
            session.transport.looping = true;
        }
        _ => {}
    }
    session.action_label = Some(
        match op {
            TimeOp::Delete => "Delete Time",
            TimeOp::Duplicate => "Duplicate Time",
            TimeOp::Split => "Split at Selection",
            TimeOp::Loop => "Loop Selection",
        }
        .into(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let mut n = notes();
        delete_notes(&mut n, 2.0, 3.0);
        assert_eq!(spans(&n), vec![(60, 0.0, 1.0), (62, 1.5, 0.5), (62, 3.0, 0.5), (65, 4.0, 1.0)]);
        let ids: BTreeSet<u32> = n.iter().map(|n| n.id).collect();
        assert_eq!(ids.len(), n.len());
    }

    #[test]
    fn duplicating_time_copies_notes_after_the_range() {
        let mut n = notes();
        duplicate_notes(&mut n, 1.0, 3.0);
        let s = spans(&n);
        assert!(s.contains(&(62, 3.5, 1.5)) && s.contains(&(64, 4.0, 0.5)));
        assert_eq!(n.len(), 6);
    }

    #[test]
    fn ranges_reach_looped_midi_and_cut_media_clips() {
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
        apply(&mut project, &mut session, &[midi_id, audio_id], TimeOp::Delete);
        let ClipContent::Midi(m) = &project.clip(midi_id).unwrap().content else { unreachable!() };
        assert_eq!(spans(&m.notes), vec![(60, 1.5, 0.5), (64, 3.0, 0.5)]);
        let pieces: Vec<(f64, f64)> = project.track(vox).unwrap().clips.iter().map(|c| (c.start, c.end())).collect();
        assert_eq!(pieces, vec![(8.0, 16.5), (17.5, 24.0)]);
        let tail = project.track(vox).unwrap().clips[1].id;
        assert!(session.selection.clips.contains(&tail));
        assert_eq!(session.action_label.as_deref(), Some("Delete Time"));
    }

    #[test]
    fn splitting_cuts_only_crossing_notes() {
        let mut n = notes();
        split_notes(&mut n, 2.25);
        assert_eq!(spans(&n), vec![(60, 0.0, 1.0), (62, 1.5, 0.75), (64, 2.0, 0.25), (62, 2.25, 1.25), (64, 2.25, 0.25), (65, 4.0, 1.0)]);
    }
}
