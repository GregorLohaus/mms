use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Frame, Margin, Rect, Response, RichText, ScrollArea,
    Sense, Stroke, Ui, pos2, vec2,
};

use super::{theme, widgets};
use crate::model::{Device, DeviceKind, ParamTarget, Project, Track, Uid};
use crate::plugin::{PluginHost, PluginInfo};
use crate::session::Session;

fn kind_color(kind: DeviceKind) -> Color32 {
    match kind {
        DeviceKind::Instrument => Color32::from_rgb(222, 147, 95),
        DeviceKind::NoteFx => Color32::from_rgb(240, 198, 116),
        DeviceKind::AudioFx => Color32::from_rgb(129, 162, 190),
        DeviceKind::VideoFx => Color32::from_rgb(178, 148, 187),
    }
}

pub fn param_knob(
    ui: &mut Ui,
    track: &mut Track,
    target: ParamTarget,
    color: Color32,
    session: &mut Session,
) {
    let automated = track.automated_value(target, session.transport.playhead);
    let Some(param) = track.param_mut(target) else { return };
    let response = widgets::knob(ui, param, automated, color);
    param_menu(response, track, target, session);
}

fn param_menu(response: Response, track: &mut Track, target: ParamTarget, session: &mut Session) {
    let track_id = track.id;
    let response = if track.automated_value(target, 0.0).is_some() {
        response.on_hover_text("Automated")
    } else {
        response
    };
    response.context_menu(|ui| {
        if ui.button("Show Automation").clicked() {
            let lane = track.ensure_lane(target);
            track.automation_open = true;
            session.open_lane(track_id, lane);
            ui.close();
        }
        if ui.button("Reset").clicked() {
            if let Some(p) = track.param_mut(target) {
                p.value = p.default;
            }
            ui.close();
        }
    });
}

fn card<R>(ui: &mut Ui, accent: Color32, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(theme::PANEL_DARK)
        .stroke(Stroke::new(1.0, theme::SEPARATOR))
        .corner_radius(4)
        .inner_margin(Margin::same(0))
        .show(ui, |ui| {
            let top = ui.max_rect().top();
            let rect = ui.max_rect();
            ui.painter().line_segment(
                [egui::pos2(rect.left() + 2.0, top + 1.0), egui::pos2(rect.right() - 2.0, top + 1.0)],
                Stroke::new(2.0, accent),
            );
            Frame::new().inner_margin(Margin::symmetric(8, 6)).show(ui, add).inner
        })
        .inner
}

fn param_row(ui: &mut Ui, track: &mut Track, target: ParamTarget, accent: Color32, session: &mut Session, width: f32) {
    let automated = track.automated_value(target, session.transport.playhead);
    let Some(param) = track.param_mut(target) else { return };
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, 18.0), Sense::click_and_drag());
    if response.double_clicked() {
        param.value = param.default;
        response.mark_changed();
    } else if response.dragged() {
        let fine = if ui.input(|i| i.modifiers.shift) { 0.1 } else { 1.0 };
        param.value = (param.value + response.drag_delta().x / width * fine).clamp(0.0, 1.0);
        response.mark_changed();
    }
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }
    let shown = automated.unwrap_or(param.value);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, theme::PANEL);
    painter.rect_filled(
        Rect::from_min_max(rect.min, pos2(rect.left() + rect.width() * shown, rect.bottom())),
        2.0,
        accent.gamma_multiply(if automated.is_some() { 0.35 } else { 0.25 }),
    );
    painter.text(
        pos2(rect.left() + 5.0, rect.center().y),
        Align2::LEFT_CENTER,
        &param.name,
        FontId::proportional(10.5),
        theme::TEXT,
    );
    painter.text(
        pos2(rect.right() - 5.0, rect.center().y),
        Align2::RIGHT_CENTER,
        param.format(shown),
        FontId::monospace(10.0),
        theme::TEXT_DIM,
    );
    param_menu(response, track, target, session);
}

fn plugin_body(ui: &mut Ui, track: &mut Track, index: usize, accent: Color32, session: &mut Session) {
    let id = track.devices[index].id;
    let search_id = egui::Id::new(("plugin_search", id));
    let mut search: String = ui.data(|d| d.get_temp(search_id)).unwrap_or_default();
    let disabled = session.plugin_disabled.get(&id).cloned().unwrap_or_default();
    let inactive_id = egui::Id::new(("plugin_inactive", id));
    let mut show_inactive: bool = ui.data(|d| d.get_temp(inactive_id)).unwrap_or(false);
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut search).hint_text("Search parameters").desired_width(ui.available_width() - if disabled.is_empty() { 0.0 } else { 70.0 }));
        if !disabled.is_empty() {
            ui.toggle_value(&mut show_inactive, RichText::new("Inactive").size(10.5))
                .on_hover_text(format!("{} parameters are switched off by the plugin in its current mode", disabled.len()));
        }
    });
    ui.data_mut(|d| {
        d.insert_temp(search_id, search.clone());
        d.insert_temp(inactive_id, show_inactive);
    });
    let needle = search.to_lowercase();
    let rows: Vec<usize> = track.devices[index]
        .params
        .iter()
        .enumerate()
        .filter(|(_, p)| needle.is_empty() || p.name.to_lowercase().contains(&needle))
        .filter(|(_, p)| show_inactive || !disabled.contains(&p.id))
        .map(|(i, _)| i)
        .collect();
    let width = ui.available_width();
    ScrollArea::vertical()
        .id_salt(("plugin_params", id))
        .auto_shrink([false, false])
        .show_rows(ui, 20.0, rows.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for &param in &rows[range] {
                let off = disabled.contains(&track.devices[index].params[param].id);
                ui.add_enabled_ui(!off, |ui| {
                    param_row(ui, track, ParamTarget::Device { device: id, param }, accent, session, width - 10.0);
                });
            }
        });
}

fn plugin_menu(ui: &mut Ui, session: &mut Session, action: &mut Option<Action>) {
    if session.plugin_list.is_empty() {
        ui.label(RichText::new(if session.scanning_plugins { "Scanning…" } else { "No plugins found" }).color(theme::TEXT_DIM));
    }
    for kind in [DeviceKind::Instrument, DeviceKind::AudioFx, DeviceKind::VideoFx] {
        let label = kind.label();
        let list: Vec<&PluginInfo> = session.plugin_list.iter().filter(|p| p.kind() == kind).collect();
        if list.is_empty() {
            continue;
        }
        ui.menu_button(label, |ui| {
            for info in list {
                let text = format!("{}  ·  {}  ·  {}", info.name, info.vendor, info.format.label());
                if ui.button(text).clicked() {
                    *action = Some(Action::AddPlugin(info.clone()));
                    ui.close();
                }
            }
        });
    }
    ui.separator();
    if ui.add_enabled(!session.scanning_plugins, egui::Button::new("Rescan Plugins")).clicked() {
        session.rescan_plugins = true;
        ui.close();
    }
}

enum Action {
    Remove(Uid),
    Move(usize, usize),
    Add(&'static str),
    AddPlugin(PluginInfo),
    Editor(Uid, bool),
}

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session, plugins: &mut PluginHost) {
    let Some(track_id) = session.selection.track else {
        ui.centered_and_justified(|ui| {
            ui.label(RichText::new("Select a track to see its device chain").color(theme::TEXT_DIM));
        });
        return;
    };
    let mut action = None;
    {
        let Some(track) = project.track_mut(track_id) else { return };
        ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let color = track.color;
                card(ui, color, |ui| {
                    ui.set_min_width(130.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&track.name).strong().color(theme::TEXT));
                        widgets::section_label(ui, "Track");
                        ui.horizontal(|ui| {
                            param_knob(ui, track, ParamTarget::Volume, theme::ACCENT, session);
                            param_knob(ui, track, ParamTarget::Pan, theme::ACCENT, session);
                        });
                    });
                });
                let count = track.devices.len();
                for index in 0..count {
                    let (id, kind, name, params, format) = {
                        let d = &track.devices[index];
                        (d.id, d.kind, d.name.clone(), d.params.len(), d.plugin.as_ref().map(|p| p.format))
                    };
                    let accent = kind_color(kind);
                    let height = ui.available_height() - 4.0;
                    card(ui, accent, |ui| {
                        if format.is_some() {
                            ui.set_width(280.0);
                            ui.set_height(height - 14.0);
                        } else {
                            ui.set_width(((params.min(5)) as f32 * 62.0).max(170.0));
                        }
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                let mut enabled = track.devices[index].enabled;
                                widgets::chip(ui, &mut enabled, "I", accent).on_hover_text("Enable");
                                track.devices[index].enabled = enabled;
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&name).strong().color(if enabled { theme::TEXT } else { theme::TEXT_DIM }),
                                    )
                                    .truncate(),
                                );
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    if ui.small_button("🗙").on_hover_text("Remove").clicked() {
                                        action = Some(Action::Remove(id));
                                    }
                                    if ui.add_enabled(index + 1 < count, egui::Button::new("▶").small()).clicked() {
                                        action = Some(Action::Move(index, index + 1));
                                    }
                                    if ui.add_enabled(index > 0, egui::Button::new("◀").small()).clicked() {
                                        action = Some(Action::Move(index, index - 1));
                                    }
                                });
                            });
                            match format {
                                Some(format) => {
                                    ui.horizontal(|ui| {
                                        widgets::section_label(ui, &format!("{} · {}", format.label(), kind.label()));
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            let open = plugins.editor_open(id);
                                            if plugins.has_editor(id)
                                                && ui.selectable_label(open, "Editor").clicked()
                                            {
                                                action = Some(Action::Editor(id, !open));
                                            }
                                        });
                                    });
                                    if let Some(error) = plugins.errors.get(&id) {
                                        ui.label(RichText::new(error).color(theme::ARM).size(11.0));
                                    }
                                    plugin_body(ui, track, index, accent, session);
                                }
                                None => {
                                    widgets::section_label(ui, kind.label());
                                    ui.horizontal_wrapped(|ui| {
                                        ui.set_max_width(5.0 * 62.0);
                                        for param in 0..params {
                                            param_knob(ui, track, ParamTarget::Device { device: id, param }, accent, session);
                                        }
                                    });
                                }
                            }
                        });
                    });
                }
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.add_space(6.0);
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    ui.menu_button(RichText::new("+ Device").size(13.0), |ui| {
                        ui.menu_button("Plugins", |ui| plugin_menu(ui, session, &mut action));
                        ui.separator();
                        for kind in DeviceKind::ALL {
                            ui.menu_button(kind.label(), |ui| {
                                for name in Device::catalog(kind) {
                                    if ui.button(*name).clicked() {
                                        action = Some(Action::Add(name));
                                        ui.close();
                                    }
                                }
                            });
                        }
                    });
                });
            });
        });
    }
    match action {
        Some(Action::Remove(id)) => {
            if let Some(t) = project.track_mut(track_id) {
                t.remove_device(id);
            }
            session.selection.prune(project);
        }
        Some(Action::Move(a, b)) => {
            if let Some(t) = project.track_mut(track_id) {
                t.devices.swap(a, b);
            }
        }
        Some(Action::AddPlugin(info)) => {
            let id = project.new_id();
            match plugins.create_device(id, &info) {
                Ok(device) => {
                    if let Some(t) = project.track_mut(track_id) {
                        t.insert_device(device);
                    }
                }
                Err(e) => session.plugin_error = Some(format!("Could not load {}: {e}", info.name)),
            }
        }
        Some(Action::Editor(id, open)) => {
            if open {
                let title = project
                    .track(track_id)
                    .and_then(|t| t.devices.iter().find(|d| d.id == id).map(|d| format!("{} — {}", d.name, t.name)))
                    .unwrap_or_default();
                if let Err(e) = plugins.open_editor(id, &title) {
                    session.plugin_error = Some(e);
                }
            } else {
                plugins.close_editor(id);
            }
        }
        Some(Action::Add(name)) => {
            let id = project.new_id();
            if let (Some(device), Some(t)) = (Device::create(name, id), project.track_mut(track_id)) {
                t.insert_device(device);
            }
        }
        None => {}
    }
}
