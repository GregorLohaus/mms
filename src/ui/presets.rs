//! The Presets menu of a built-in device: load one, save how the device is set as one of yours,
//! delete one of yours.

use std::time::Instant;

use eframe::egui::{self, RichText, Ui};

use super::{theme, widgets};
use crate::model::{Track, Uid};
use crate::session::Session;

pub fn menu(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    let Some(d) = track.devices.iter().find(|d| d.id == device).filter(|d| crate::presets::supported(d)) else { return };
    let (name, kind) = (d.name.clone(), d.kind);
    let response = widgets::segment(ui, false, "Presets").on_hover_text("Load a preset, or keep how this device is set as one of yours");
    let draft_key = response.id.with("preset_name");
    egui::Popup::menu(&response).id(response.id.with("presets")).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_min_width(200.0);
        let list = crate::presets::list(&name, kind);
        let (built_in, yours): (Vec<_>, Vec<_>) = list.into_iter().partition(|p| p.path.is_none());
        let mut load = None;
        let mut delete = None;
        if !built_in.is_empty() {
            widgets::menu_heading(ui, "Built in");
            for p in &built_in {
                if widgets::menu_item(ui, &p.name).clicked() {
                    load = Some(p.clone());
                }
            }
        }
        if !yours.is_empty() {
            widgets::menu_heading(ui, "Yours");
            for p in &yours {
                ui.horizontal(|ui| {
                    if widgets::menu_item(ui, &p.name).clicked() {
                        load = Some(p.clone());
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("×").on_hover_text("Delete this preset").clicked() {
                            delete = Some(p.name.clone());
                        }
                    });
                });
            }
        }
        if built_in.is_empty() && yours.is_empty() {
            ui.label(RichText::new("No presets yet").size(11.0).color(theme::text_dim()));
        }
        ui.separator();
        let mut draft = ui.data(|d| d.get_temp::<String>(draft_key)).unwrap_or_default();
        let mut save = false;
        ui.horizontal(|ui| {
            let field = ui.add(egui::TextEdit::singleline(&mut draft).hint_text("Name").desired_width(120.0));
            save = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            save |= ui.add_enabled(!draft.trim().is_empty(), egui::Button::new("Save")).on_hover_text("Keep how the device is set as a preset of yours").clicked();
        });
        if let Some(preset) = load
            && let Some(d) = track.devices.iter_mut().find(|d| d.id == device)
        {
            preset.apply(d);
            session.action_label = Some(format!("Load Preset {}", preset.name));
            super::drum_machine_editor::missing_status(session, &preset);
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
            && let Some(d) = track.devices.iter().find(|d| d.id == device)
        {
            let message = match crate::presets::save(d, &draft) {
                Ok(_) => format!("Saved preset {}", draft.trim()),
                Err(e) => format!("Couldn't save the preset: {e}"),
            };
            session.status = Some((message, Instant::now()));
            draft.clear();
        }
        ui.data_mut(|d| d.insert_temp(draft_key, draft));
    });
}
