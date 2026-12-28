//! The Clip Launcher panel: a column for each track (in their order, those of a group folded in the
//! launcher left out) and rows of slots going down, each holding a clip taken from the clip bank, a
//! `CellGrid`. A slot clicked plays its clip over and over from the next bar, in place of the
//! track's timeline, until it is clicked again or its column stopped; a row's
//! button at the start launches all of it. Clips come in by dragging an entry of the Clip Bank onto
//! a slot, or by picking one from the list a click on an empty slot (a right-click on a full one)
//! opens; a slot dragged onto another moves its clip there, or copies it with the copy modifier.
//! A group's column is a slim one, its band reaching over the columns of its tracks; the buttons under
//! the last row add rows and take them away. With Keys on, the computer keyboard launches the slots in view: four rows of ten keys.

use std::collections::BTreeSet;

use eframe::egui::{self, Event, PointerButton, Rect, Ui};

use super::arranger::{Looks, paint_preview};
use super::widgets::{self, CellGrid, Dropdown, GridBand, GridCell, GridColumn, Opener, SlotCell};
use crate::keymap::{self, LAUNCH_COLUMNS, LAUNCH_KEYS};
use crate::launch::{Quantize, State};
use crate::media_cache::MediaCache;
use crate::model::{Project, Uid};
use crate::session::{BankDrag, Session, SlotDrag};

/// The tracks the launcher shows as columns, by index: all of them but the returns, which hold no
/// clips, and those in a group folded there (`folded`, which is the launcher's own: a group folded
/// in the arranger isn't here).
pub fn columns(project: &Project, folded: &BTreeSet<Uid>) -> Vec<usize> {
    (0..project.first_return()).filter(|i| !folded.iter().any(|g| project.is_inside(project.tracks[*i].id, *g))).collect()
}

/// The tracks a column launches and stops: its own, or a group's in it.
fn members(project: &Project, index: usize) -> Vec<Uid> {
    match project.tracks[index].group {
        true => (index + 1..project.block_end(index)).map(|i| project.tracks[i].id).collect(),
        false => vec![project.tracks[index].id],
    }
}

/// The columns the computer keyboard launches, of `cols`: the first ten from the one at `from` that
/// have slots, which a group's hasn't.
fn key_columns(project: &Project, cols: &[usize], from: usize) -> Vec<usize> {
    (from..cols.len()).filter(|c| !project.tracks[cols[*c]].group).take(LAUNCH_COLUMNS).collect()
}

/// The groups among `cols`, each with the columns a band over them reaches across: its own and those
/// of what is in it.
fn bands(project: &Project, cols: &[usize]) -> Vec<(usize, GridBand)> {
    let groups = cols.iter().enumerate().filter(|(_, i)| project.tracks[**i].group);
    groups
        .map(|(c, &index)| {
            let end = project.block_end(index);
            let inside = cols[c..].iter().take_while(|i| **i < end).count();
            (index, GridBand { columns: c..c + inside, level: project.depth(index) })
        })
        .collect()
}

enum Action {
    Launch(Uid, usize),
    /// Opens a slot's clip in the editor.
    Open(Uid),
    LaunchRow(usize),
    Stop(Uid),
    StopAll,
    Fill(Uid, usize, Uid),
    Clear(Uid, usize),
    Move((Uid, usize), (Uid, usize), bool),
    Select(Uid),
    Fold(Uid),
    AddRow,
    RemoveRow,
}

/// What the computer keyboard does while it launches slots, for a hover text.
fn keys_help() -> String {
    format!(
        "Launch the slots in view from the computer keyboard ({}): the row of digits, then QWERTY, ASDF and ZXCV, ten columns each, from the first in view (groups have no keys); a slot's key pressed again stops it. Meanwhile those keys play no notes and are no other shortcuts; Space still plays and stops",
        keymap::text(keymap::Action::LauncherKeys)
    )
}

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session, video: &mut MediaCache) {
    let mut actions = Vec::new();
    let playhead = session.transport.playhead;
    let cols = columns(project, &session.launcher_folded);
    let rows = project.launcher_rows();
    let spb = project.seconds_per_beat();
    let copying = keymap::active(ui, keymap::Action::CopyDrag);
    let (keys, window) = (session.launch.keys, session.launch.window);
    let keyed = key_columns(project, &cols, window.0);
    let (groups, bands): (Vec<usize>, Vec<GridBand>) = bands(project, &cols).into_iter().unzip();
    let view = widgets::table(ui, |table| {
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
        if cols.is_empty() {
            table.note("Add a track to launch clips on it.");
            return None;
        }
        let widths = cols.iter().map(|i| if project.tracks[*i].group { GridColumn::Slim } else { GridColumn::Full }).collect();
        let view = CellGrid::new("launcher", widths, rows).bands(bands).show(table, |ui, cell| match cell {
            GridCell::Corner => {}
            GridCell::Band(i) => {
                let track = &project.tracks[groups[i]];
                if widgets::band_cell(ui, egui::Id::new(("launcher_group", track.id)), &track.name, track.color, session.selection.track == Some(track.id)).clicked() {
                    actions.push(Action::Select(track.id));
                }
            }
            GridCell::Foot => match widgets::add_remove_cell(ui, "Add a row", "Remove the last row, an empty one", project.can_remove_launcher_row()) {
                Some(true) => actions.push(Action::AddRow),
                Some(false) => actions.push(Action::RemoveRow),
                None => {}
            },
            GridCell::Head(c) => {
                let index = cols[c];
                let track = &project.tracks[index];
                let members = members(project, index);
                let playing = session.launch.playing.iter().any(|p| members.contains(&p.track));
                let selected = session.selection.track == Some(track.id);
                if track.group {
                    let (fold, stop) = widgets::group_head_cell(ui, &track.name, session.launcher_folded.contains(&track.id), selected, playing);
                    if fold.clicked() {
                        actions.push(Action::Fold(track.id));
                    }
                    if stop.clicked() {
                        actions.push(Action::Stop(track.id));
                    }
                    return;
                }
                let head = widgets::ColumnHeadCell::new(&track.name, track.color).selected(selected).playing(playing).show(ui);
                if head.name.clicked() {
                    actions.push(Action::Select(track.id));
                }
                if head.stop.clicked() {
                    actions.push(Action::Stop(track.id));
                }
            }
            GridCell::Start(row) => {
                let filled = cols.iter().any(|i| project.slot(project.tracks[*i].id, row).is_some());
                let playing = session.launch.playing.iter().any(|p| p.row == row);
                if widgets::scene_cell(ui, egui::Id::new(("launcher_row", row)), row, filled, playing).clicked() && filled {
                    actions.push(Action::LaunchRow(row));
                }
            }
            GridCell::Cell(c, row) => {
                let index = cols[c];
                let track = &project.tracks[index];
                let id = egui::Id::new(("launcher_slot", track.id, row));
                let key = match (keyed.iter().position(|k| *k == c), row.checked_sub(window.1)) {
                    (Some(x), Some(y)) if keys && y * LAUNCH_COLUMNS + x < LAUNCH_KEYS => Some(keymap::text(keymap::Action::Launch((y * LAUNCH_COLUMNS + x) as u8))).filter(|k| !k.is_empty()),
                    _ => None,
                };
                if track.group {
                    let members = members(project, index);
                    let filled = members.iter().any(|t| project.slot(*t, row).is_some());
                    let states: Vec<State> = members.iter().map(|t| session.launch.state(*t, row, playhead).0).collect();
                    let state = if states.iter().any(|s| matches!(s, State::Playing | State::Recording | State::Stopping)) {
                        State::Playing
                    } else if states.contains(&State::Queued) {
                        State::Queued
                    } else {
                        State::Idle
                    };
                    let response = SlotCell::group(track.color, filled).launched(state, None).show(ui, id).on_hover_text(format!("Launch the slots of {} in this row", track.name));
                    if response.clicked() && filled {
                        actions.push(Action::Launch(track.id, row));
                    }
                    return;
                }
                let (state, progress) = session.launch.state(track.id, row, playhead);
                let response = match project.slot(track.id, row) {
                    Some(slot) => {
                        let clip = &slot.clip;
                        let kind = clip.kind();
                        let color = clip.tint(track.color);
                        let looks = Looks::of(ui.ctx(), video, clip, spb);
                        let draw = |painter: &egui::Painter, rect: Rect| paint_preview(painter, rect, clip, color, &looks);
                        let response = SlotCell::clip(&clip.name, kind.badge(), color).picture(&draw).launched(state, progress).key(key).show(ui, id);
                        let response = response.on_hover_text(format!("{} · {}: click to launch it (again to stop it), {} to edit it, drag it onto another slot to move it ({} copies), right-click to pick another or clear it", kind.label(), clip.name, keymap::text(keymap::Action::SlotOpen), keymap::text(keymap::Action::CopyDrag)));
                        if response.clicked() {
                            let opens = keymap::active(ui, keymap::Action::SlotOpen);
                            actions.push(if opens { Action::Open(clip.id) } else { Action::Launch(track.id, row) });
                        }
                        response.dnd_set_drag_payload(SlotDrag(track.id, row));
                        if response.dragged() {
                            widgets::drag_label(ui.ctx(), &clip.name, color);
                        }
                        response
                    }
                    None => SlotCell::empty().launched(state, progress).key(key).show(ui, id).on_hover_text("Drag a clip of the Clip Bank here, or click to pick one"),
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
                    if let Some(slot) = project.slot(track.id, row) {
                        let (open, clear) = widgets::table(ui, |table| (table.button("Open in Editor", true).clicked(), table.button("Clear Slot", true).clicked()));
                        if open {
                            actions.push(Action::Open(slot.clip.id));
                        }
                        if clear {
                            actions.push(Action::Clear(track.id, row));
                        }
                        if open || clear {
                            ui.close();
                        }
                    }
                    if let Some(entry) = super::bank::pick(ui, project, video) {
                        actions.push(Action::Fill(track.id, row, entry));
                        ui.close();
                    }
                });
            }
        });
        Some(view)
    });
    // The keys reach from the first column and row wholly in view.
    if let Some(view) = view {
        session.launch.window = (view.column, view.row);
    }
    for action in actions {
        let transport = &mut session.transport;
        let launch = &mut session.launch;
        match action {
            Action::Launch(track, row) => {
                launch.toggle(project, transport, track, row);
            }
            Action::Open(clip) => session.open_clip(project, clip, None),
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
            Action::AddRow => {
                project.add_launcher_row();
                session.action_label = Some("Add Launcher Row".into());
            }
            Action::RemoveRow => {
                if project.remove_launcher_row() {
                    session.action_label = Some("Remove Launcher Row".into());
                }
            }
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
    let keyed = key_columns(project, &cols, window.0);
    for n in 0..LAUNCH_KEYS {
        if !ctx.input_mut(|i| keymap::pressed(i, keymap::Action::Launch(n as u8))) {
            continue;
        }
        let row = window.1 + n / LAUNCH_COLUMNS;
        if let Some(&column) = keyed.get(n % LAUNCH_COLUMNS) {
            let track = project.tracks[cols[column]].id;
            session.launch.toggle(project, &mut session.transport, track, row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::layout::{Dock, Panel, View};

    #[test]
    fn a_slots_clip_opens_in_the_editor_where_the_layout_has_it() {
        let mut project = Project::empty();
        let track = project.add_track("Keys");
        let clip = project.new_clip(crate::model::ClipKind::Midi, 0.0, 4.0);
        let id = project.set_slot(track, 0, clip).unwrap();
        let mut session = Session::default();
        let editor = Panel::View(View::Editor);
        let layout = session.layouts.current_mut();
        layout.remove(&Panel::Tabs("Detail".into()));
        layout.place(editor.clone(), Dock::Window, egui::pos2(10.0, 10.0));
        layout.window_mut(&editor).unwrap().hidden = true;
        session.selection.time = Some(crate::session::TimeSelection { start: 40.0, end: 44.0 });
        session.open_clip(&project, id, None);
        assert!(!session.layouts.current().window(&editor).unwrap().hidden, "its hidden window comes up");
        assert_eq!((session.selection.editor_clip, session.selection.track, session.selection.time), (Some(id), Some(track), None));
        session.selection.prune(&project);
        assert_eq!(session.selection.editor_clip, Some(id), "it stays open");
        // It has a playhead of its own: the song's stays.
        session.transport.playhead = 30.0;
        session.locate_in(&project, id, 2.0);
        assert_eq!((session.playhead_in(&project, id), session.transport.playhead), (2.0, 30.0));
        project.clear_slot(track, 0);
        session.selection.prune(&project);
        assert_eq!(session.selection.editor_clip, None);
    }

    #[test]
    fn a_groups_columns_are_folded_in_the_launcher_alone() {
        let mut project = Project::empty();
        let group = project.add_track("Drums");
        project.track_mut(group).unwrap().group = true;
        let (kick, hats) = (project.add_track_in("Kick", Some(group)), project.add_track_in("Hats", Some(group)));
        project.add_track("Bass");
        let names = |project: &Project, cols: Vec<usize>| cols.into_iter().map(|i| project.tracks[i].name.clone()).collect::<Vec<_>>();
        let mut folded = BTreeSet::new();
        // A return plays no clips, so it has none.
        project.add_return(None);
        assert_eq!(names(&project, columns(&project, &folded)), ["Drums", "Kick", "Hats", "Bass"]);
        assert_eq!(members(&project, 0), [kick, hats]);
        // Folded in the arranger, its tracks still have their columns here.
        project.track_mut(group).unwrap().collapsed = true;
        assert_eq!(columns(&project, &folded).len(), 4);
        folded.insert(group);
        project.track_mut(group).unwrap().collapsed = false;
        assert_eq!(names(&project, columns(&project, &folded)), ["Drums", "Bass"]);
    }

    #[test]
    fn a_groups_band_reaches_over_its_tracks_and_the_keys_pass_it_by() {
        let mut project = Project::empty();
        let group = |project: &mut Project, name: &str, inside: Option<Uid>| {
            let id = project.add_track_in(name, inside);
            project.track_mut(id).unwrap().group = true;
            id
        };
        project.add_track("Bass");
        let drums = group(&mut project, "Drums", None);
        project.add_track_in("Kick", Some(drums));
        let tops = group(&mut project, "Tops", Some(drums));
        project.add_track_in("Hats", Some(tops));
        project.add_track("Pad");
        let mut folded = BTreeSet::new();
        // Bass, Drums, Kick, Tops, Hats, Pad.
        let cols = columns(&project, &folded);
        let band = |columns, level| GridBand { columns, level };
        assert_eq!(bands(&project, &cols), [(1, band(1..5, 0)), (3, band(3..5, 1))]);
        assert_eq!(key_columns(&project, &cols, 0), [0, 2, 4, 5]);
        assert_eq!(key_columns(&project, &cols, 3), [4, 5], "from the first in view");
        folded.insert(tops);
        let cols = columns(&project, &folded);
        assert_eq!(bands(&project, &cols), [(1, band(1..4, 0)), (3, band(3..4, 1))]);
        for i in 0..12 {
            project.add_track(format!("{i}"));
        }
        assert_eq!(key_columns(&project, &columns(&project, &folded), 0).len(), LAUNCH_COLUMNS);
    }

    #[test]
    fn a_key_launches_the_slot_that_shows_it_after_a_groups_column() {
        let mut project = Project::empty();
        let drums = project.add_track("Drums");
        project.track_mut(drums).unwrap().group = true;
        let (kick, hats) = (project.add_track_in("Kick", Some(drums)), project.add_track_in("Hats", Some(drums)));
        for track in [kick, hats] {
            let clip = project.new_clip(crate::model::ClipKind::Midi, 0.0, 4.0);
            project.set_slot(track, 0, clip);
        }
        let mut session = Session::default();
        session.launch.keys = true;
        let ctx = egui::Context::default();
        let press = egui::Event::Key { key: egui::Key::Num1, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        let _ = ctx.run(egui::RawInput { events: vec![press], ..Default::default() }, |ctx| keys(ctx, &project, &mut session));
        let launched: Vec<Uid> = session.launch.queued.iter().map(|q| q.track).collect();
        assert_eq!(launched, [kick], "the first key is the first track's, not the group's");
    }
}
