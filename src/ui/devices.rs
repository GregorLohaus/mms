use eframe::egui::{self, Color32, Frame, Margin, RichText, ScrollArea, Stroke, Ui};

use super::{theme, widgets};
use crate::model::{Device, DeviceKind, ParamTarget, Project, Track, Uid};
use crate::session::Session;

fn kind_color(kind: DeviceKind) -> Color32 {
    match kind {
        DeviceKind::Instrument => Color32::from_rgb(236, 160, 60),
        DeviceKind::NoteFx => Color32::from_rgb(214, 200, 72),
        DeviceKind::AudioFx => Color32::from_rgb(70, 160, 230),
        DeviceKind::VideoFx => Color32::from_rgb(176, 102, 226),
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
    let track_id = track.id;
    let Some(param) = track.param_mut(target) else { return };
    let response = widgets::knob(ui, param, automated, color);
    let response = if automated.is_some() {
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

enum Action {
    Remove(Uid),
    Move(usize, usize),
    Add(&'static str),
}

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session) {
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
                    let (id, kind, name, params) = {
                        let d = &track.devices[index];
                        (d.id, d.kind, d.name.clone(), d.params.len())
                    };
                    let accent = kind_color(kind);
                    card(ui, accent, |ui| {
                        ui.set_min_width(((params.min(5)) as f32 * 62.0).max(140.0));
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                let mut enabled = track.devices[index].enabled;
                                widgets::chip(ui, &mut enabled, "I", accent).on_hover_text("Enable");
                                track.devices[index].enabled = enabled;
                                ui.label(RichText::new(&name).strong().color(if enabled { theme::TEXT } else { theme::TEXT_DIM }));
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
                            widgets::section_label(ui, kind.label());
                            ui.horizontal_wrapped(|ui| {
                                ui.set_max_width(5.0 * 62.0);
                                for param in 0..params {
                                    param_knob(ui, track, ParamTarget::Device { device: id, param }, accent, session);
                                }
                            });
                        });
                    });
                }
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.add_space(6.0);
                    ui.menu_button(RichText::new("+ Device").size(13.0), |ui| {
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
        Some(Action::Add(name)) => {
            let id = project.new_id();
            if let (Some(device), Some(t)) = (Device::create(name, id), project.track_mut(track_id)) {
                t.devices.push(device);
            }
        }
        None => {}
    }
}
