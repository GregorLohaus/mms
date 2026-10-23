use eframe::egui::{self, RichText, Ui, color_picker::Alpha};

use super::{axis, theme, widgets};
use crate::model::{ClipContent, Project};
use crate::session::Session;

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session) {
    let bpb = project.beats_per_bar;
    let bars = project.bars();
    let width = ui.available_width();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.set_max_width(width);
        let clip_id = session
            .selection
            .clips
            .iter()
            .next()
            .copied()
            .filter(|_| session.selection.clips.len() == 1)
            .or(session.selection.detail_clip);
        let track_color = clip_id.and_then(|id| project.clip_track(id)).map_or(theme::accent(), |t| t.color);
        if session.selection.clips.len() > 1 {
            widgets::section_label(ui, "Selection");
            ui.label(format!("{} clips selected", session.selection.clips.len()));
            ui.add_space(8.0);
        } else if let Some(clip) = clip_id.and_then(|id| project.clip_mut(id)) {
            widgets::section_label(ui, &format!("{} clip", clip.kind().label()));
            ui.horizontal(|ui| {
                let mut shown = clip.tint(track_color);
                if egui::color_picker::color_edit_button_srgba(ui, &mut shown, Alpha::Opaque).on_hover_text("Clip colour").changed() {
                    clip.color = Some(shown);
                }
                if clip.color.is_some() && ui.small_button("⟲").on_hover_text("Use the track colour").clicked() {
                    clip.color = None;
                }
                ui.add(egui::TextEdit::singleline(&mut clip.name).desired_width(ui.available_width()));
            });
            egui::Grid::new("clip_props").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label(RichText::new("Start").color(theme::text_dim()));
                ui.add(egui::DragValue::new(&mut clip.start).range(0.0..=f64::MAX).speed(0.05).custom_formatter(|v, _| bars.format_position(v).trim().to_string()));
                ui.end_row();
                ui.label(RichText::new("Length").color(theme::text_dim()));
                ui.add(egui::DragValue::new(&mut clip.length).range(1.0 / 32.0..=f64::MAX).speed(0.05).custom_formatter(|v, _| axis::format_length(v, bpb)));
                ui.end_row();
                ui.label(RichText::new("Offset").color(theme::text_dim()));
                ui.add(egui::DragValue::new(&mut clip.offset).speed(0.05).fixed_decimals(2));
                ui.end_row();
                ui.label(RichText::new("Muted").color(theme::text_dim()));
                ui.checkbox(&mut clip.muted, "");
                ui.end_row();
                ui.label(RichText::new("Loop").color(theme::text_dim()));
                let mut looped = clip.loop_region.is_some();
                if ui.checkbox(&mut looped, "").changed() {
                    clip.loop_region = looped.then_some((clip.offset, clip.offset + clip.length));
                }
                ui.end_row();
                if let Some((a, b)) = &mut clip.loop_region {
                    ui.label(RichText::new("Loop start").color(theme::text_dim()));
                    let hi = *b - 1.0 / 32.0;
                    ui.add(egui::DragValue::new(a).range(f64::MIN..=hi).speed(0.05).fixed_decimals(2));
                    ui.end_row();
                    ui.label(RichText::new("Loop length").color(theme::text_dim()));
                    let mut len = *b - *a;
                    if ui.add(egui::DragValue::new(&mut len).range(1.0 / 32.0..=f64::MAX).speed(0.05).custom_formatter(|v, _| axis::format_length(v, bpb))).changed() {
                        *b = *a + len;
                    }
                    ui.end_row();
                }
                match &clip.content {
                    ClipContent::Midi(m) => {
                        ui.label(RichText::new("Notes").color(theme::text_dim()));
                        ui.label(m.notes.len().to_string());
                        ui.end_row();
                    }
                    ClipContent::Audio(m) | ClipContent::Video(m) => {
                        ui.label(RichText::new("Source").color(theme::text_dim()));
                        let name = m
                            .path
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .map_or("—".into(), |n| n.to_string_lossy().into_owned());
                        let full = m.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                        ui.add(egui::Label::new(name).truncate()).on_hover_text(full);
                        ui.end_row();
                    }
                }
            });
            ui.add_space(10.0);
        }

        if let Some(track) = session.selection.track.and_then(|id| project.track_mut(id)) {
            widgets::section_label(ui, "Track");
            ui.horizontal(|ui| {
                egui::color_picker::color_edit_button_srgba(ui, &mut track.color, Alpha::Opaque);
                ui.add(egui::TextEdit::singleline(&mut track.name).desired_width(ui.available_width()));
            });
            egui::Grid::new("track_props").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label(RichText::new("Height").color(theme::text_dim()));
                ui.add(egui::Slider::new(&mut track.height, 32.0..=200.0).show_value(false));
                ui.end_row();
                ui.label(RichText::new("Clips").color(theme::text_dim()));
                ui.label(track.clips.len().to_string());
                ui.end_row();
                ui.label(RichText::new("Devices").color(theme::text_dim()));
                ui.label(track.devices.len().to_string());
                ui.end_row();
                ui.label(RichText::new("Lanes").color(theme::text_dim()));
                ui.label(track.automation.len().to_string());
                ui.end_row();
            });
            widgets::segments(ui, |ui| {
                for (on, label) in [(&mut track.mute, "Mute"), (&mut track.solo, "Solo"), (&mut track.arm, "Arm")] {
                    if widgets::segment(ui, *on, label).clicked() {
                        *on = !*on;
                    }
                }
            });
            ui.add_space(10.0);
        }

        widgets::section_label(ui, "Project");
        egui::Grid::new("project_props").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
            ui.label(RichText::new("Length").color(theme::text_dim()));
            ui.label(axis::format_length(project.end_beat(), bpb));
            ui.end_row();
            ui.label(RichText::new("Duration").color(theme::text_dim()));
            ui.label(axis::format_time(project.beats_to_seconds(project.end_beat())));
            ui.end_row();
            ui.label(RichText::new("Loop").color(theme::text_dim()));
            ui.label(format!(
                "{} – {}",
                bars.format_position(project.loop_range.0).trim(),
                bars.format_position(project.loop_range.1).trim()
            ));
            ui.end_row();
        });
    });
}
