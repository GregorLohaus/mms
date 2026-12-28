//! The Presets menu of a device, built-in or a plugin: load one, save how the device is set as one of
//! yours, delete one of yours.

use std::time::Instant;

use eframe::egui::{self, Ui};

use super::widgets;
use crate::app::presets::PresetRequest;
use crate::model::{Track, Uid};
use crate::plugin::offered;
use crate::presets::{Owner, Preset};
use crate::session::Session;

/// A button opening the Presets panel of a device, between arrows loading the one before and
/// after: load one, save how it is set as one of yours, delete one of yours.
pub fn menu(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    let Some(d) = track.devices.iter().find(|d| d.id == device).filter(|d| crate::presets::supported(d)) else { return };
    let hint = match &d.preset {
        Some(name) => format!("{name} · load a preset, or keep how this device is set as one of yours"),
        None => "Load a preset, or keep how this device is set as one of yours".to_string(),
    };
    // Those a plugin offers are looked for from when it is seen, so they are there for the arrows.
    if let Owner::Plugin(format, id) = Owner::of(d) {
        offered::of(format, &id);
    }
    between_arrows(ui, track, device, session, |ui| widgets::segment(ui, false, "Presets").on_hover_text(hint));
}

/// Where a built-in device's preset is, for a window's header: the one it is on (marked • once it is
/// changed from it), which opens the Presets panel, between arrows loading the one before and after.
pub fn cycler(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    /// How wide the name is: as wide whatever it says, so the arrows stay put while stepping.
    const NAME_W: f32 = 170.0;
    /// The most of a name shown; longer ones end "…".
    const NAME_CHARS: usize = 22;
    let Some(d) = track.devices.iter().find(|d| d.id == device).filter(|d| crate::presets::supported(d)) else { return };
    let changed = crate::presets::edited(d);
    let shown = match &d.preset {
        Some(name) => {
            let name = if name.chars().count() > NAME_CHARS { format!("{}…", name.chars().take(NAME_CHARS - 1).collect::<String>()) } else { name.clone() };
            if changed { format!("{name} •") } else { name }
        }
        None => "No Preset".to_string(),
    };
    let hint = match &d.preset {
        Some(name) if changed => format!("Set from {name}, and changed since · click for the presets"),
        Some(name) => format!("{name} · click for the presets"),
        None => "Not set from a preset · click for the presets".to_string(),
    };
    between_arrows(ui, track, device, session, |ui| ui.allocate_ui(egui::vec2(NAME_W, crate::ui::theme::ROW_H), |ui| widgets::fill_segment(ui, false, shown)).inner.on_hover_text(hint));
}

/// What `name` adds, which opens the Presets panel, between arrows loading the preset before and after.
fn between_arrows(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, name: impl FnOnce(&mut Ui) -> egui::Response) {
    // Laid out from its end in a header, from its start elsewhere: either way ◀ name ▶.
    let backwards = ui.layout().main_dir() == egui::Direction::RightToLeft;
    let arrow = |ui: &mut Ui, after: bool| {
        let (text, hint) = if after { ("▶", "The preset after") } else { ("◀", "The preset before") };
        widgets::segment(ui, false, text).on_hover_text(hint).clicked()
    };
    let first = arrow(ui, backwards);
    let name = name(ui);
    let last = arrow(ui, !backwards);
    panel(&name, track, device, session);
    if first || last {
        let step = if first == backwards { 1 } else { -1 };
        if let Some(d) = track.devices.iter().find(|d| d.id == device)
            && let Some(preset) = crate::presets::step(d, step)
        {
            load(track, device, &preset, session);
        }
    }
}

/// Sets `device` from `preset`, as one step to undo. A plugin, which isn't all in the project, is left
/// to the app to set.
fn load(track: &mut Track, device: Uid, preset: &Preset, session: &mut Session) {
    if preset.plugin.is_some() {
        session.preset_request = Some((device, PresetRequest::Load(Box::new(preset.clone()))));
        return;
    }
    track.with_params_by_name(device, |d| preset.apply(d));
    session.action_label = Some(format!("Load Preset {}", preset.name));
    super::drum_machine_editor::missing_status(session, preset);
}

/// A preset in a list to pick one from, marked when it is the one called `current`; pointed at, it
/// says what it is.
pub fn row(ui: &mut Ui, preset: &Preset, current: Option<&str>) -> egui::Response {
    let row = widgets::menu_choice(ui, current == Some(preset.name.as_str()), &preset.name);
    said(ui, row, preset)
}

/// Has a preset's `row` say what it is while it is pointed at.
fn said(ui: &Ui, row: egui::Response, preset: &Preset) -> egui::Response {
    if !preset.description.is_empty() {
        widgets::hint_beside(ui, &row, &preset.description);
    }
    row
}

/// What was typed in the panel of presets.
#[derive(Clone, Default)]
struct Typed {
    find: String,
    name: String,
}

/// What the panel's list has, from top to bottom.
enum Line<'a> {
    Heading(&'a str),
    Preset(&'a Preset),
}

/// The presets of `list` with every word of `find` in them, under their headings.
fn lines<'a>(list: &'a [Preset], find: &str) -> Vec<Line<'a>> {
    let words: Vec<String> = find.to_lowercase().split_whitespace().map(str::to_string).collect();
    let found = |p: &&Preset| {
        words.is_empty() || {
            let text = format!("{} {}", p.name, p.description).to_lowercase();
            words.iter().all(|word| text.contains(word))
        }
    };
    let mut lines = Vec::new();
    let mut under = None;
    for preset in list.iter().filter(found) {
        let heading = match &preset.origin {
            _ if preset.path.is_some() => "Yours",
            None => "Built in",
            Some(_) if preset.group.is_empty() => "The plugin's",
            Some(_) => &preset.group,
        };
        if under != Some(heading) {
            under = Some(heading);
            lines.push(Line::Heading(heading));
        }
        lines.push(Line::Preset(preset));
    }
    lines
}

/// The Presets panel `opener` opens for `device`.
fn panel(opener: &egui::Response, track: &mut Track, device: Uid, session: &mut Session) {
    let Some(d) = track.devices.iter().find(|d| d.id == device) else { return };
    let (owner, current) = (Owner::of(d), d.preset.clone());
    let key = opener.id.with("preset_typed");
    widgets::panel(opener, opener.id.with("presets"), widgets::Opener::Below, |ui| {
        /// How wide the panel is: room for a long name, a delete button and the name to save as.
        const PANEL_W: f32 = 260.0;
        /// How tall the list grows before it scrolls.
        const LIST_H: f32 = 420.0;
        /// With more presets than this there is a field to find one.
        const FEW: usize = 12;
        ui.set_width(PANEL_W);
        let list = crate::presets::listed(&owner);
        let looking = match &owner {
            Owner::Plugin(format, id) => {
                if opener.clicked() {
                    offered::look_again(*format, id);
                }
                offered::of(*format, id).1
            }
            Owner::Device(..) => false,
        };
        let mut typed = ui.data(|d| d.get_temp::<Typed>(key)).unwrap_or_default();
        let (mut picked, mut delete) = (None, None);
        let save = widgets::table(ui, |table| {
            if list.len() > FEW {
                table.line(|ui| widgets::text_field(ui, &mut typed.find, "Search presets"));
            } else {
                typed.find.clear();
            }
            let lines = lines(&list, &typed.find);
            if looking {
                table.note("Looking for the plugin's own presets…");
                table.ui().ctx().request_repaint_after(std::time::Duration::from_millis(200));
            } else if lines.is_empty() {
                table.note(if list.is_empty() { "No presets yet" } else { "No preset is called that" });
            }
            // The list scrolls once it is long, the field to save as staying in view under it.
            widgets::List::new("presets").up_to(LIST_H).rows(table, lines.len(), |table, i| match lines[i] {
                Line::Heading(text) => table.heading(text),
                Line::Preset(preset) => table.line(|ui| {
                    if preset.path.is_some() && widgets::at_end(ui, |ui| widgets::segment(ui, false, "×").on_hover_text("Delete this preset").clicked()) {
                        delete = Some(preset.name.clone());
                    }
                    let row = widgets::ListRow::new(preset.title()).selected(current.as_deref() == Some(preset.name.as_str())).cell(ui);
                    if said(ui, row, preset).clicked() {
                        picked = Some(preset);
                    }
                }),
            });
            table.line(|ui| {
                let named = !typed.name.trim().is_empty();
                let save = widgets::at_end(ui, |ui| ui.add_enabled_ui(named, |ui| widgets::segment(ui, false, "Save")).inner.on_hover_text("Keep how the device is set as a preset of yours").clicked());
                let field = widgets::text_field(ui, &mut typed.name, "Name");
                save || field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
            })
        });
        if let Some(preset) = picked {
            load(track, device, preset, session);
            ui.close();
        }
        if let Some(gone) = delete {
            let message = match crate::presets::delete(&owner, &gone) {
                Ok(()) => format!("Deleted preset {gone}"),
                Err(e) => format!("Couldn't delete {gone}: {e}"),
            };
            session.status = Some((message, Instant::now()));
        }
        if save && !typed.name.trim().is_empty() {
            self::save(track, device, &typed.name, session);
            typed.name.clear();
        }
        ui.data_mut(|d| d.insert_temp(key, typed));
    });
}

/// Keeps how `device` is set as the preset `name` of yours, which it is on then.
fn save(track: &mut Track, device: Uid, name: &str, session: &mut Session) {
    let Some(d) = track.devices.iter_mut().find(|d| d.id == device) else { return };
    if d.plugin.is_some() {
        session.preset_request = Some((device, PresetRequest::Save(name.to_string())));
        return;
    }
    let message = match crate::presets::save(d, name) {
        Ok(_) => {
            d.preset = Some(name.trim().to_string());
            format!("Saved preset {}", name.trim())
        }
        Err(e) => format!("Couldn't save the preset: {e}"),
    };
    session.status = Some((message, Instant::now()));
}
