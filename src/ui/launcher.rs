//! The Clip Launcher panel: a column for each track (in their order, those of a group folded in the
//! launcher left out) and rows of slots going down, each holding a clip taken from the clip bank. A slot
//! clicked plays its clip over and over from the next bar, in place of the track's timeline; a row's
//! button at the start launches all of it. Clips come in by dragging an entry of the Clip Bank onto
//! a slot, or by picking one from the list a click on an empty slot (a right-click on a full one)
//! opens; a slot dragged onto another moves its clip there, or copies it with the copy modifier.
//! With Keys on, the computer keyboard launches the slots in view: four rows of ten keys.

use std::collections::BTreeSet;

use eframe::egui::{self, Event, PointerButton, Rect, ScrollArea, Sense, Ui, pos2, vec2};

use super::arranger::{Looks, paint_preview};
use super::widgets::{self, COLUMN_HEAD_H, Dropdown, Opener, SCENE_W, SLOT_SIZE, SlotCell};
use crate::keymap::{self, LAUNCH_COLUMNS, LAUNCH_KEYS};
use crate::launch::{Quantize, State};
use crate::media_cache::MediaCache;
use crate::model::{Project, Uid};
use crate::session::{BankDrag, Session, SlotDrag};

/// The tracks the launcher shows as columns, by index: all of them but those in a group folded
/// there (`folded`, which is the launcher's own: a group folded in the arranger isn't here).
pub fn columns(project: &Project, folded: &BTreeSet<Uid>) -> Vec<usize> {
    (0..project.tracks.len()).filter(|i| !folded.iter().any(|g| project.is_inside(project.tracks[*i].id, *g))).collect()
}

enum Action {
    Launch(Uid, usize),
    LaunchRow(usize),
    Stop(Uid),
    StopAll,
    Fill(Uid, usize, Uid),
    Clear(Uid, usize),
    Move((Uid, usize), (Uid, usize), bool),
    Select(Uid),
    Fold(Uid),
}

/// What the computer keyboard does while it launches slots, for a hover text.
fn keys_help() -> String {
    format!(
        "Launch the slots in view from the computer keyboard ({}): the row of digits, then QWERTY, ASDF and ZXCV, ten columns each, from the first in view; a slot's key pressed again stops it. Meanwhile those keys play no notes and are no other shortcuts; Space still plays and stops",
        keymap::text(keymap::Action::LauncherKeys)
    )
}

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session, video: &mut MediaCache) {
    let mut actions = Vec::new();
    let playhead = session.transport.playhead;
    widgets::table(ui, |table| {
        let playing = session.launch.playing.len();
        let detail = match playing {
            0 => String::new(),
            n => format!("{n} playing"),
        };
        table.title_with("Clip Launcher", &detail, |ui| {
            if widgets::segment(ui, false, "Stop All").on_hover_text("Stop every slot, at the next bar").clicked() {
                actions.push(Action::StopAll);
            }
            Dropdown::new("launch_quantize").show_value(ui, &mut session.launch.quantize, Quantize::ALL.map(|q| (q, q.label()))).on_hover_text("Where launches and stops land");
            if widgets::segment(ui, session.launch.keys, "Keys").on_hover_text(keys_help()).clicked() {
                session.launch.keys = !session.launch.keys;
            }
        });
    });
    let cols = columns(project, &session.launcher_folded);
    if cols.is_empty() {
        widgets::empty_panel(ui, "Add a track to launch clips on it");
        return;
    }
    let rows = project.launcher_rows();
    let spb = project.seconds_per_beat();
    let content = vec2(SCENE_W + cols.len() as f32 * SLOT_SIZE.x, COLUMN_HEAD_H + rows as f32 * SLOT_SIZE.y);
    let copying = keymap::active(ui, keymap::Action::CopyDrag);
    let (keys, window) = (session.launch.keys, session.launch.window);
    let output = ScrollArea::both().id_salt("launcher").auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
        let (area, _) = ui.allocate_exact_size(content.max(ui.available_size()), Sense::hover());
        let origin = area.min;
        // The heads and the rows' cells stay in view over the slots.
        let top = origin.y + viewport.min.y;
        let left = origin.x + viewport.min.x;
        for row in 0..rows {
            for (c, &index) in cols.iter().enumerate() {
                let track = &project.tracks[index];
                let rect = Rect::from_min_size(pos2(origin.x + SCENE_W + c as f32 * SLOT_SIZE.x, origin.y + COLUMN_HEAD_H + row as f32 * SLOT_SIZE.y), SLOT_SIZE);
                if !ui.clip_rect().intersects(rect) {
                    continue;
                }
                let id = egui::Id::new(("launcher_slot", track.id, row));
                let n = (c.checked_sub(window.0), row.checked_sub(window.1));
                let key = match n {
                    (Some(x), Some(y)) if keys && x < LAUNCH_COLUMNS && y * LAUNCH_COLUMNS + x < LAUNCH_KEYS => Some(keymap::text(keymap::Action::Launch((y * LAUNCH_COLUMNS + x) as u8))).filter(|k| !k.is_empty()),
                    _ => None,
                };
                if track.group {
                    let members: Vec<Uid> = (index + 1..project.block_end(index)).map(|i| project.tracks[i].id).collect();
                    let filled = members.iter().any(|t| project.slot(*t, row).is_some());
                    let states: Vec<State> = members.iter().map(|t| session.launch.state(*t, row, playhead).0).collect();
                    let state = if states.iter().any(|s| matches!(s, State::Playing | State::Recording | State::Stopping)) {
                        State::Playing
                    } else if states.contains(&State::Queued) {
                        State::Queued
                    } else {
                        State::Idle
                    };
                    let response = SlotCell::group(track.color, filled).launched(state, None).key(key).show(ui, rect, id);
                    if response.clicked() && filled {
                        actions.push(Action::Launch(track.id, row));
                    }
                    continue;
                }
                let (state, progress) = session.launch.state(track.id, row, playhead);
                let response = match project.slot(track.id, row) {
                    Some(slot) => {
                        let clip = &slot.clip;
                        let kind = clip.kind();
                        let color = clip.tint(track.color);
                        let looks = Looks::of(ui.ctx(), video, clip, spb);
                        let draw = |painter: &egui::Painter, rect: Rect| paint_preview(painter, rect, clip, color, &looks);
                        let response = SlotCell::clip(&clip.name, kind.badge(), color).picture(&draw).launched(state, progress).key(key).show(ui, rect, id);
                        let response = response.on_hover_text(format!("{} · {}: click to launch it (again to stop it), drag it onto another slot to move it ({} copies), right-click to pick another or clear it", kind.label(), clip.name, keymap::text(keymap::Action::CopyDrag)));
                        if response.clicked() {
                            actions.push(Action::Launch(track.id, row));
                        }
                        response.dnd_set_drag_payload(SlotDrag(track.id, row));
                        if response.dragged() {
                            widgets::drag_label(ui.ctx(), &clip.name, color);
                        }
                        response
                    }
                    None => SlotCell::empty().launched(state, progress).key(key).show(ui, rect, id).on_hover_text("Drag a clip of the Clip Bank here, or click to pick one"),
                };
                if let Some(entry) = widgets::dropped::<BankDrag>(&response, track.color) {
                    actions.push(Action::Fill(track.id, row, entry.0));
                }
                if let Some(from) = widgets::dropped::<SlotDrag>(&response, track.color) {
                    actions.push(Action::Move((from.0, from.1), (track.id, row), copying));
                }
                let filled = project.slot(track.id, row).is_some();
                let opens = if filled { Opener::AtPointer(PointerButton::Secondary) } else { Opener::Below };
                widgets::panel(&response, id.with("pick"), opens, |ui| {
                    if filled
                        && widgets::table(ui, |table| table.button("Clear Slot", true).clicked())
                    {
                        actions.push(Action::Clear(track.id, row));
                        ui.close();
                    }
                    if let Some(entry) = super::bank::pick(ui, project, video) {
                        actions.push(Action::Fill(track.id, row, entry));
                        ui.close();
                    }
                });
            }
        }
        // The rows' cells, at the start.
        for row in 0..rows {
            let rect = Rect::from_min_size(pos2(left, origin.y + COLUMN_HEAD_H + row as f32 * SLOT_SIZE.y), vec2(SCENE_W, SLOT_SIZE.y));
            if !ui.clip_rect().intersects(rect) {
                continue;
            }
            let filled = cols.iter().any(|i| project.slot(project.tracks[*i].id, row).is_some());
            let playing = session.launch.playing.iter().any(|p| p.row == row);
            if widgets::scene_cell(ui, rect, egui::Id::new(("launcher_row", row)), row, filled, playing).clicked() && filled {
                actions.push(Action::LaunchRow(row));
            }
        }
        // The columns' heads, across the top.
        for (c, &index) in cols.iter().enumerate() {
            let track = &project.tracks[index];
            let rect = Rect::from_min_size(pos2(origin.x + SCENE_W + c as f32 * SLOT_SIZE.x, top), vec2(SLOT_SIZE.x, COLUMN_HEAD_H));
            if !ui.clip_rect().intersects(rect) {
                continue;
            }
            let members: Vec<Uid> = match track.group {
                true => (index + 1..project.block_end(index)).map(|i| project.tracks[i].id).collect(),
                false => vec![track.id],
            };
            let playing = session.launch.playing.iter().any(|p| members.contains(&p.track));
            let fold = track.group.then(|| session.launcher_folded.contains(&track.id));
            let head = widgets::ColumnHeadCell::new(&track.name, track.color)
                .fold(fold)
                .selected(session.selection.track == Some(track.id))
                .playing(playing)
                .show(ui, rect, egui::Id::new(("launcher_head", track.id)));
            if head.name.clicked() {
                actions.push(Action::Select(track.id));
            }
            if head.stop.clicked() {
                actions.push(Action::Stop(track.id));
            }
            if head.fold.is_some_and(|f| f.clicked()) {
                actions.push(Action::Fold(track.id));
            }
        }
        let corner = Rect::from_min_size(pos2(left, top), vec2(SCENE_W, COLUMN_HEAD_H));
        ui.painter().rect_filled(corner, 0.0, super::theme::panel());
        widgets::outline(ui.painter(), corner);
    });
    // The keys reach from the first column and row wholly in view.
    let offset = output.state.offset;
    session.launch.window = ((offset.x / SLOT_SIZE.x - 0.01).ceil().max(0.0) as usize, (offset.y / SLOT_SIZE.y - 0.01).ceil().max(0.0) as usize);
    for action in actions {
        let transport = &mut session.transport;
        let launch = &mut session.launch;
        match action {
            Action::Launch(track, row) => {
                launch.toggle(project, transport, track, row);
            }
            Action::LaunchRow(row) => {
                launch.launch_row(project, transport, row);
            }
            Action::Stop(track) => launch.stop(project, transport, track),
            Action::StopAll => launch.stop_all(project, transport),
            Action::Fill(track, row, entry) => {
                if project.fill_slot(track, row, entry).is_some() {
                    session.action_label = Some("Fill Slot".into());
                }
            }
            Action::Clear(track, row) => {
                if project.clear_slot(track, row) {
                    session.action_label = Some("Clear Slot".into());
                }
            }
            Action::Move(from, to, copy) => {
                if project.move_slot(from, to, copy).is_some() {
                    session.action_label = Some(if copy { "Copy Slot" } else { "Move Slot" }.into());
                }
            }
            Action::Select(track) => session.selection.track = Some(track),
            Action::Fold(track) => {
                if !session.launcher_folded.remove(&track) {
                    session.launcher_folded.insert(track);
                }
            }
        }
    }
    if session.launch.busy() {
        ui.ctx().request_repaint();
    }
}

/// While the computer keyboard launches slots: launches those whose keys were pressed this frame (or
/// takes them back where they play or wait to, as a click on them does),
/// taking the keys out of the input before anything else hears them. Also turns the mode on and
/// off by its shortcut, and keeps it and the keyboard's notes from being on at once.
pub fn keys(ctx: &egui::Context, project: &Project, session: &mut Session) {
    session.launch.one_mode(&mut session.keys.on);
    if ctx.wants_keyboard_input() || widgets::list_open(ctx) || !ctx.input(|i| i.focused) {
        return;
    }
    if ctx.input_mut(|i| keymap::pressed(i, keymap::Action::LauncherKeys)) {
        session.launch.keys = !session.launch.keys;
        session.launch.one_mode(&mut session.keys.on);
    }
    if !session.launch.keys {
        return;
    }
    // A key held down launches once.
    let bound: Vec<egui::Key> = (0..LAUNCH_KEYS).flat_map(|n| keymap::bindings(keymap::Action::Launch(n as u8))).filter_map(|b| b.key).collect();
    ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Key { key, repeat: true, .. } if bound.contains(key))));
    let cols = columns(project, &session.launcher_folded);
    let window = session.launch.window;
    for n in 0..LAUNCH_KEYS {
        if !ctx.input_mut(|i| keymap::pressed(i, keymap::Action::Launch(n as u8))) {
            continue;
        }
        let (column, row) = (window.0 + n % LAUNCH_COLUMNS, window.1 + n / LAUNCH_COLUMNS);
        if let Some(&index) = cols.get(column) {
            let track = project.tracks[index].id;
            session.launch.toggle(project, &mut session.transport, track, row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_groups_columns_are_folded_in_the_launcher_alone() {
        let mut project = Project::empty();
        let group = project.add_track("Drums");
        project.track_mut(group).unwrap().group = true;
        project.add_track_in("Kick", Some(group));
        project.add_track_in("Hats", Some(group));
        project.add_track("Bass");
        let names = |project: &Project, cols: Vec<usize>| cols.into_iter().map(|i| project.tracks[i].name.clone()).collect::<Vec<_>>();
        let mut folded = BTreeSet::new();
        assert_eq!(names(&project, columns(&project, &folded)), ["Drums", "Kick", "Hats", "Bass"]);
        // Folded in the arranger, its tracks still have their columns here.
        project.track_mut(group).unwrap().collapsed = true;
        assert_eq!(columns(&project, &folded).len(), 4);
        folded.insert(group);
        project.track_mut(group).unwrap().collapsed = false;
        assert_eq!(names(&project, columns(&project, &folded)), ["Drums", "Bass"]);
    }
}
