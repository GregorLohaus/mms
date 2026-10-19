use eframe::egui::{self, Frame, Margin, RichText, ScrollArea, Sense, Stroke, Ui, vec2};

use super::devices::param_knob;
use super::{theme, widgets};
use crate::model::{ParamTarget, Project, Track};
use crate::session::Session;

fn strip(ui: &mut Ui, track: &mut Track, session: &mut Session, is_master: bool) {
    let selected = session.selection.track == Some(track.id);
    let response = Frame::new()
        .fill(if selected { theme::ROW_SELECTED } else { theme::PANEL_DARK })
        .stroke(Stroke::new(1.0, if selected { theme::ACCENT.gamma_multiply(0.6) } else { theme::SEPARATOR }))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(6, 6))
        .show(ui, |ui| {
            ui.set_width(78.0);
            ui.vertical_centered(|ui| {
                let (bar, _) = ui.allocate_exact_size(vec2(78.0, 4.0), Sense::hover());
                ui.painter().rect_filled(bar, 2.0, track.color);
                ui.add(egui::Label::new(RichText::new(&track.name).strong().color(theme::TEXT)).truncate());
                let subtitle = if track.group { format!("Group · {} fx", track.devices.len()) } else { format!("{} devices", track.devices.len()) };
                ui.label(RichText::new(subtitle).size(10.0).color(if track.group { theme::ACCENT } else { theme::TEXT_DIM }));
                ui.add_space(4.0);
                param_knob(ui, track, ParamTarget::Pan, theme::ACCENT, session);
                let height = (ui.available_height() - 52.0).clamp(80.0, 320.0);
                let automated = track.automated_value(ParamTarget::Volume, session.transport.playhead);
                let peak = session.meters.get(&track.id).copied().unwrap_or_default();
                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    widgets::fader(ui, &mut track.volume, automated, height);
                    let (rect, _) = ui.allocate_exact_size(vec2(9.0, height), Sense::hover());
                    widgets::paint_meter(ui.painter(), rect.shrink2(vec2(0.0, 6.0)), peak);
                });
                let shown = automated.unwrap_or(track.volume.value);
                ui.label(RichText::new(track.volume.format(shown)).monospace().size(10.0).color(theme::TEXT_DIM));
                if !is_master {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        ui.add_space(10.0);
                        widgets::chip(ui, &mut track.mute, "M", theme::MUTE);
                        widgets::chip(ui, &mut track.solo, "S", theme::SOLO);
                        widgets::chip(ui, &mut track.arm, "R", theme::ARM);
                    });
                }
            });
        })
        .response;
    if ui.interact(response.rect, ui.id().with(("strip", track.id)), Sense::click()).clicked() {
        session.selection.track = Some(track.id);
        session.detail_tab = crate::session::DetailTab::Devices;
        session.show_detail = true;
    }
}

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session) {
    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, 0.0, theme::BG);
    ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space(6.0);
        ui.horizontal_top(|ui| {
            ui.add_space(6.0);
            for track in &mut project.tracks {
                strip(ui, track, session, false);
            }
            ui.separator();
            strip(ui, &mut project.master, session, true);
        });
    });
}
