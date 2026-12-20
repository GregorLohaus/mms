//! The Clip Bank panel: every clip that has been on the timeline, as it was last, under the track it
//! was last on, those of tracks gone at the end. An entry is dragged onto the arranger (or anywhere
//! that takes a `BankDrag`) to put its clip there.

use std::collections::HashSet;

use eframe::egui::{self, Color32, Sense, Ui};

use super::arranger::{Looks, paint_preview};
use super::widgets::{self, List, ListRow, Table};
use crate::media_cache::MediaCache;
use crate::model::{Banked, Project, Uid};
use crate::session::{BankDrag, Session};

const INDENT: f32 = 14.0;

/// The entries of one track, in the order they came into the bank.
struct Group<'a> {
    track: Uid,
    name: String,
    color: Option<Color32>,
    entries: Vec<&'a Banked>,
}

/// The entries by the track each clip was last on: the project's tracks in their order, then those
/// gone, by their last name.
fn groups(project: &Project) -> (Vec<Group<'_>>, Vec<Group<'_>>) {
    let mut there: Vec<Group> = project.tracks.iter().map(|t| Group { track: t.id, name: t.name.clone(), color: Some(t.color), entries: Vec::new() }).collect();
    let mut gone: Vec<Group> = Vec::new();
    for entry in &project.bank {
        if let Some(i) = project.track_index(entry.track) {
            there[i].entries.push(entry);
            continue;
        }
        match gone.iter_mut().find(|g| g.track == entry.track) {
            Some(group) => group.entries.push(entry),
            None => gone.push(Group { track: entry.track, name: entry.track_name.clone().unwrap_or_else(|| "Deleted track".into()), color: None, entries: vec![entry] }),
        }
    }
    there.retain(|g| !g.entries.is_empty());
    (there, gone)
}

/// How long a clip is, in bars where it is whole bars.
pub fn length_label(beats: f64, beats_per_bar: u32) -> String {
    let bar = beats_per_bar.max(1) as f64;
    let bars = beats / bar;
    let plural = |n: f64, one: &str| if (n - 1.0).abs() < 1e-9 { format!("1 {one}") } else { format!("{} {one}s", (n * 100.0).round() / 100.0) };
    if (bars - bars.round()).abs() < 1e-6 && bars >= 1.0 { plural(bars.round(), "bar") } else { plural(beats, "beat") }
}

enum Action {
    Choose(Uid),
    Place(Uid),
    Remove(Uid),
    Fold(Uid),
}

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session, video: &mut MediaCache) {
    let folded_id = egui::Id::new("bank_folded");
    let folded: HashSet<Uid> = ui.ctx().data_mut(|d| d.get_temp::<HashSet<Uid>>(folded_id)).unwrap_or_default();
    let spb = project.seconds_per_beat();
    let looks: Vec<Looks> = project.bank.iter().map(|e| Looks::of(ui.ctx(), video, &e.clip, spb)).collect();
    let mut actions = Vec::new();
    let chosen = session.bank_chosen.filter(|id| project.bank_entry(*id).is_some());
    widgets::table(ui, |table| {
        let count = project.bank.len();
        table.title_with("Clip Bank", &format!("{count} clip{}", if count == 1 { "" } else { "s" }), |ui| {
            if let Some(id) = chosen
                && widgets::segment(ui, false, "Remove").on_hover_text("Take the chosen clip out of the bank").clicked()
            {
                actions.push(Action::Remove(id));
            }
        });
        if project.bank.is_empty() {
            table.note("Every clip that has been on the timeline shows here, also once it is deleted. Drag one onto the arranger to put it there again.");
            return;
        }
        let (there, gone) = groups(project);
        let index = |entry: &Banked| project.bank.iter().position(|e| e.id() == entry.id()).unwrap_or(0);
        List::new("bank").show(table, |table| {
            let group = |table: &mut Table<'_>, group: &Group, actions: &mut Vec<Action>| {
                let open = !folded.contains(&group.track);
                if ListRow::new(&group.name).fold(open).detail(group.entries.len().to_string()).show(table).clicked() {
                    actions.push(Action::Fold(group.track));
                }
                if !open {
                    return;
                }
                for entry in &group.entries {
                    row(table, project, entry, group.color, &looks[index(entry)], chosen == Some(entry.id()), actions);
                }
            };
            for g in &there {
                group(table, g, &mut actions);
            }
            if !gone.is_empty() {
                table.heading("Deleted tracks");
                for g in &gone {
                    group(table, g, &mut actions);
                }
            }
        });
    });
    for action in actions {
        match action {
            Action::Choose(id) => session.bank_chosen = Some(id),
            Action::Place(id) => {
                let track = session.selection.track.and_then(|t| project.track_index(t));
                if let Some(clip) = project.place_from_bank(id, track, session.transport.playhead) {
                    session.selection.select_clip(clip, false);
                    session.selection.track = project.clip_track(clip).map(|t| t.id);
                    session.action_label = Some("Add Clip from Bank".into());
                }
            }
            Action::Remove(id) => {
                project.remove_from_bank(&[id]);
                session.action_label = Some("Remove from Clip Bank".into());
            }
            Action::Fold(track) => {
                let mut folded = folded.clone();
                if !folded.remove(&track) {
                    folded.insert(track);
                }
                ui.ctx().data_mut(|d| d.insert_temp(folded_id, folded));
            }
        }
    }
}

/// An entry: what kind of clip it is, its name, a picture of it and how long it is.
fn row(table: &mut Table<'_>, project: &Project, entry: &Banked, track_color: Option<Color32>, looks: &Looks, chosen: bool, actions: &mut Vec<Action>) {
    let clip = &entry.clip;
    let kind = clip.kind();
    let color = clip.tint(track_color.unwrap_or_else(|| kind.default_color()));
    let draw = |painter: &egui::Painter, rect: egui::Rect| paint_preview(painter, rect, clip, color, looks);
    let response = ListRow::new(&clip.name)
        .badge(kind.badge(), kind.default_color())
        .indent(INDENT)
        .detail(length_label(clip.length, project.beats_per_bar))
        .picture(&draw)
        .selected(chosen)
        .sense(Sense::click_and_drag())
        .show(table);
    if response.clicked() {
        actions.push(Action::Choose(entry.id()));
    }
    if response.double_clicked() {
        actions.push(Action::Place(entry.id()));
    }
    response.dnd_set_drag_payload(BankDrag(entry.id()));
    if response.dragged() {
        widgets::drag_label(&response.ctx, &clip.name, color);
    }
    response.context_menu(|ui| {
        if widgets::menu_item(ui, "Place at Playhead").clicked() {
            actions.push(Action::Place(entry.id()));
            ui.close();
        }
        if widgets::menu_item(ui, "Remove from Bank").clicked() {
            actions.push(Action::Remove(entry.id()));
            ui.close();
        }
    });
    response.on_hover_text(format!("{} · drag it onto the arranger, or double-click to put it at the playhead", kind.label()));
}
