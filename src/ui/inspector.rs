use eframe::egui::{self, Ui, color_picker::Alpha};

use super::{axis, theme, widgets};
use crate::model::{ClipContent, Project};
use crate::session::Session;

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session) {
    let bpb = project.beats_per_bar;
    let (bars, bar) = (project.bars(), axis::loop_steps(ui, session, project));
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| widgets::tables(ui, |ui| {
        let clip_id = session
            .selection
            .clips
            .iter()
            .next()
            .copied()
            .filter(|_| session.selection.clips.len() == 1)
            .or(session.selection.editor_clip);
        let in_slot = clip_id.is_some_and(|id| project.slot_of(id).is_some());
        let track_color = clip_id.and_then(|id| project.clip_track(id)).map_or(theme::accent(), |t| t.color);
        if session.selection.clips.len() > 1 {
            widgets::table(ui, |table| {
                table.heading("Selection");
                table.text("Clips", session.selection.clips.len().to_string());
            });
        } else if let Some(clip) = clip_id.and_then(|id| project.clip_mut(id)) {
            widgets::table(ui, |table| {
                table.heading(&format!("{} clip", clip.kind().label()));
                table.row("Name", |ui| {
                    let mut shown = clip.tint(track_color);
                    if widgets::color_cell(ui, &mut shown, Alpha::Opaque).on_hover_text("Clip colour").changed() {
                        clip.color = Some(shown);
                    }
                    if clip.color.is_some() && widgets::segment(ui, false, "⟲").on_hover_text("Use the track colour").clicked() {
                        clip.color = None;
                    }
                    widgets::text_field(ui, &mut clip.name, "Name");
                });
                // One in the launcher has no place in the song.
                if !in_slot {
                    table.row("Start", |ui| widgets::fill(ui, egui::DragValue::new(&mut clip.start).range(0.0..=f64::MAX).speed(0.05).custom_formatter(|v, _| bars.format_position(v).trim().to_string())));
                }
                table.row("Length", |ui| widgets::fill(ui, egui::DragValue::new(&mut clip.length).range(1.0 / 32.0..=f64::MAX).speed(0.05).custom_formatter(|v, _| axis::format_length(v, bpb))));
                table.row("Offset", |ui| widgets::fill(ui, egui::DragValue::new(&mut clip.offset).speed(0.05).fixed_decimals(2)));
                if !in_slot {
                    table.switch("Muted", &mut clip.muted);
                }
                let mut looped = clip.loop_region.is_some();
                if table.switch("Loop", &mut looped).changed() {
                    clip.set_looping(looped, bar);
                }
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
        }

        if let Some(track) = session.selection.track.and_then(|id| project.track_mut(id)) {
            widgets::table(ui, |table| {
                table.heading("Track");
                table.row("Name", |ui| {
                    widgets::color_cell(ui, &mut track.color, Alpha::Opaque).on_hover_text("Track colour");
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
        }

        widgets::table(ui, |table| {
            table.heading("Project");
            table.text("Length", axis::format_length(project.end_beat(), bpb));
            table.text("Duration", axis::format_time(project.beats_to_seconds(project.end_beat())));
            table.text("Loop", format!("{} – {}", bars.format_position(project.loop_range.0).trim(), bars.format_position(project.loop_range.1).trim()));
        });
    }));
}
