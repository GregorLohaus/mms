//! The Presets menu of a built-in device: load one, save how the device is set as one of yours,
//! delete one of yours.

use std::time::Instant;

use eframe::egui::{self, Ui};

use super::widgets;
use crate::model::{Track, Uid};
use crate::presets::Preset;
use crate::session::Session;

/// A button opening the Presets panel of a built-in device, between arrows loading the one before and
/// after: load one, save how it is set as one of yours, delete one of yours.
pub fn menu(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    let Some(d) = track.devices.iter().find(|d| d.id == device).filter(|d| crate::presets::supported(d)) else { return };
    let hint = match &d.preset {
        Some(name) => format!("{name} · load a preset, or keep how this device is set as one of yours"),
        None => "Load a preset, or keep how this device is set as one of yours".to_string(),
    };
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

/// Sets `device` from `preset`, as one step to undo.
fn load(track: &mut Track, device: Uid, preset: &Preset, session: &mut Session) {
    track.with_params_by_name(device, |d| preset.apply(d));
    session.action_label = Some(format!("Load Preset {}", preset.name));
    super::drum_machine_editor::missing_status(session, preset);
}

/// A preset in a list to pick one from, marked when it is the one called `current`; pointed at, it
/// says what it is.
pub fn row(ui: &mut Ui, preset: &Preset, current: Option<&str>) -> egui::Response {
    row_with(ui, preset, current, |_| {})
}

/// A `row` with the buttons `end` adds at its end.
fn row_with(ui: &mut Ui, preset: &Preset, current: Option<&str>, end: impl FnOnce(&mut Ui)) -> egui::Response {
    let row = widgets::menu_choice_with(ui, current == Some(preset.name.as_str()), &preset.name, end);
    if !preset.description.is_empty() {
        widgets::hint_beside(ui, &row, &preset.description);
    }
    row
}

/// The Presets panel `opener` opens for `device`.
fn panel(opener: &egui::Response, track: &mut Track, device: Uid, session: &mut Session) {
    let Some(d) = track.devices.iter().find(|d| d.id == device) else { return };
    let (name, kind) = (d.name.clone(), d.kind);
    let draft_key = opener.id.with("preset_name");
    widgets::panel(opener, opener.id.with("presets"), widgets::Opener::Below, |ui| {
        /// How wide the panel is: room for a long name, a delete button and the name to save as.
        const PANEL_W: f32 = 260.0;
        ui.set_width(PANEL_W);
        let list = crate::presets::listed(&name, kind);
        let current = track.devices.iter().find(|d| d.id == device).and_then(|d| d.preset.clone());
        let (built_in, yours): (Vec<&Preset>, Vec<&Preset>) = list.iter().partition(|p| p.path.is_none());
        let mut picked = None;
        let mut delete = None;
        // The list scrolls once it is long, the field to save as staying in view under it.
        widgets::long_list(ui, |ui| {
            if !built_in.is_empty() {
                widgets::menu_heading(ui, "Built in");
                for &p in &built_in {
                    if row(ui, p, current.as_deref()).clicked() {
                        picked = Some(p);
                    }
                }
            }
            if !yours.is_empty() {
                widgets::menu_heading(ui, "Yours");
                for &p in &yours {
                    let end = |ui: &mut Ui| {
                        if widgets::segment(ui, false, "×").on_hover_text("Delete this preset").clicked() {
                            delete = Some(p.name.clone());
                        }
                    };
                    if row_with(ui, p, current.as_deref(), end).clicked() {
                        picked = Some(p);
                    }
                }
            }
            if built_in.is_empty() && yours.is_empty() {
                widgets::caption(ui, "No presets yet");
            }
        });
        let mut draft = ui.data(|d| d.get_temp::<String>(draft_key)).unwrap_or_default();
        let save = widgets::table(ui, |table| {
            table.line(|ui| {
                let named = !draft.trim().is_empty();
                let save = widgets::at_end(ui, |ui| ui.add_enabled_ui(named, |ui| widgets::segment(ui, false, "Save")).inner.on_hover_text("Keep how the device is set as a preset of yours").clicked());
                let field = widgets::text_field(ui, &mut draft, "Name");
                save || field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
            })
        });
        if let Some(preset) = picked {
            load(track, device, preset, session);
            ui.close();
        }
        if let Some(gone) = delete {
            let message = match crate::presets::delete(&name, kind, &gone) {
                Ok(()) => format!("Deleted preset {gone}"),
                Err(e) => format!("Couldn't delete {gone}: {e}"),
            };
            session.status = Some((message, Instant::now()));
        }
        if save && !draft.trim().is_empty()
            && let Some(d) = track.devices.iter_mut().find(|d| d.id == device)
        {
            let message = match crate::presets::save(d, &draft) {
                Ok(_) => {
                    // It is on the preset it was kept as now.
                    d.preset = Some(draft.trim().to_string());
                    format!("Saved preset {}", draft.trim())
                }
                Err(e) => format!("Couldn't save the preset: {e}"),
            };
            session.status = Some((message, Instant::now()));
            draft.clear();
        }
        ui.data_mut(|d| d.insert_temp(draft_key, draft));
    });
}
