use eframe::egui::{self, Ui, color_picker::Alpha};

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
            .or(session.selection.editor_clip);
        let track_color = clip_id.and_then(|id| project.clip_track(id)).map_or(theme::accent(), |t| t.color);
        if session.selection.clips.len() > 1 {
            widgets::table(ui, |table| {
                table.heading("Selection");
                table.text("Clips", session.selection.clips.len().to_string());
            });
            ui.add_space(10.0);
        } else if let Some(clip) = clip_id.and_then(|id| project.clip_mut(id)) {
            widgets::table(ui, |table| {
                table.heading(&format!("{} clip", clip.kind().label()));
                table.row("Name", |ui| {
                    let mut shown = clip.tint(track_color);
                    if egui::color_picker::color_edit_button_srgba(ui, &mut shown, Alpha::Opaque).on_hover_text("Clip colour").changed() {
                        clip.color = Some(shown);
                    }
                    if clip.color.is_some() && widgets::button(ui, "⟲").on_hover_text("Use the track colour").clicked() {
                        clip.color = None;
                    }
                    widgets::text_field(ui, &mut clip.name, "Name");
                });
                table.row("Start", |ui| widgets::fill(ui, egui::DragValue::new(&mut clip.start).range(0.0..=f64::MAX).speed(0.05).custom_formatter(|v, _| bars.format_position(v).trim().to_string())));
                table.row("Length", |ui| widgets::fill(ui, egui::DragValue::new(&mut clip.length).range(1.0 / 32.0..=f64::MAX).speed(0.05).custom_formatter(|v, _| axis::format_length(v, bpb))));
                table.row("Offset", |ui| widgets::fill(ui, egui::DragValue::new(&mut clip.offset).speed(0.05).fixed_decimals(2)));
                table.row("Muted", |ui| {
                    if widgets::segment(ui, clip.muted, if clip.muted { "On" } else { "Off" }).clicked() {
                        clip.muted = !clip.muted;
                    }
                });
                table.row("Loop", |ui| {
                    let looped = clip.loop_region.is_some();
                    if widgets::segment(ui, looped, if looped { "On" } else { "Off" }).clicked() {
                        clip.loop_region = (!looped).then_some((clip.offset, clip.offset + clip.length));
                    }
                });
                if let Some((a, b)) = &mut clip.loop_region {
                    let hi = *b - 1.0 / 32.0;
                    table.row("Loop start", |ui| widgets::fill(ui, egui::DragValue::new(a).range(f64::MIN..=hi).speed(0.05).fixed_decimals(2)));
                    let mut len = *b - *a;
                    if table.row("Loop length", |ui| widgets::fill(ui, egui::DragValue::new(&mut len).range(1.0 / 32.0..=f64::MAX).speed(0.05).custom_formatter(|v, _| axis::format_length(v, bpb)))).changed() {
                        *b = *a + len;
                    }
                }
                match &clip.content {
                    ClipContent::Midi(m) => {
                        table.text("Notes", m.notes.len().to_string());
                    }
                    ClipContent::Audio(m) | ClipContent::Video(m) => {
                        let name = m.path.as_ref().and_then(|p| p.file_name()).map_or("—".into(), |n| n.to_string_lossy().into_owned());
                        let full = m.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                        table.text("Source", name).on_hover_text(full);
                    }
                    ClipContent::Animation(d) => {
                        table.text("Frames", d.frames.len().to_string());
                    }
                }
            });
            ui.add_space(10.0);
        }

        if let Some(track) = session.selection.track.and_then(|id| project.track_mut(id)) {
            widgets::table(ui, |table| {
                table.heading("Track");
                table.row("Name", |ui| {
                    egui::color_picker::color_edit_button_srgba(ui, &mut track.color, Alpha::Opaque);
                    widgets::text_field(ui, &mut track.name, "Name");
                });
                table.row("Height", |ui| widgets::fill(ui, egui::Slider::new(&mut track.height, 32.0..=200.0).show_value(false)));
                table.row("Play", |ui| {
                    for (on, label) in [(&mut track.mute, "Mute"), (&mut track.solo, "Solo"), (&mut track.arm, "Arm")] {
                        if widgets::segment(ui, *on, label).clicked() {
                            *on = !*on;
                        }
                    }
                });
                if cfg!(unix) {
                    table.row("Plugins", |ui| {
                        for (own, label) in [(false, "In mms"), (true, "Own")] {
                            let hint = if own { "Run this track's plugins together in a process of their own: if one crashes, only this track stops" } else { "Run this track's plugins in mms itself" };
                            if widgets::segment(ui, track.own_process == own, label).on_hover_text(hint).clicked() {
                                track.own_process = own;
                            }
                        }
                    });
                }
                table.text("Clips", track.clips.len().to_string());
                table.text("Devices", track.devices.len().to_string());
                table.text("Lanes", track.automation.len().to_string());
            });
            ui.add_space(10.0);
        }

        widgets::table(ui, |table| {
            table.heading("Project");
            table.text("Length", axis::format_length(project.end_beat(), bpb));
            table.text("Duration", axis::format_time(project.beats_to_seconds(project.end_beat())));
            table.text("Loop", format!("{} – {}", bars.format_position(project.loop_range.0).trim(), bars.format_position(project.loop_range.1).trim()));
        });
    });
}
