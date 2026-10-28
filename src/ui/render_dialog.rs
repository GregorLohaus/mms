use eframe::egui::{self, RichText};

use super::{axis, theme, widgets};
use crate::model::Project;
use crate::render::Format;
use crate::session::Session;

const HEIGHTS: [(u32, &str); 4] = [(720, "1280 × 720"), (1080, "1920 × 1080"), (1440, "2560 × 1440"), (2160, "3840 × 2160")];
const RATES: [u32; 5] = [24, 25, 30, 50, 60];

pub fn show(ctx: &egui::Context, project: &mut Project, session: &mut Session, name: &str) {
    if !session.show_render {
        return;
    }
    let mut open = true;
    let bars = project.bars();
    let (loop_a, loop_b) = project.loop_range;
    let end = project.end_beat();
    let spb = 60.0 / project.tempo;
    egui::Window::new("Render")
        .title_bar(false)
        .resizable(false)
        .collapsible(false)
        .default_width(360.0)
        .frame(egui::Frame::window(&ctx.style()).inner_margin(0))
        .show(ctx, |ui| {
            ui.set_width(360.0);
            // Edge to edge, its tables sharing their lines.
            ui.spacing_mut().item_spacing.y = -1.0;
            if super::window::header(ui, "Render", None, |_| {}) {
                open = false;
            }
            let s = &mut project.settings;
            let mut format = Format::from_key(&s.render_format).unwrap_or(Format::Mp4);
            super::widgets::form(ui, |form| {
                form.row("Format", |ui| {
                    egui::ComboBox::from_id_salt("render_format").selected_text(format.label()).show_ui(ui, |ui| {
                        for f in Format::ALL {
                            crate::ui::widgets::menu_value(ui, &mut format, f, f.label());
                        }
                    });
                });

                form.row("Range", |ui| {
                    super::widgets::segments(ui, |ui| {
                        let song = format!("1.1.1 – {} ({})", bars.format_position(end).trim(), axis::format_time(end * spb));
                        let looped = format!("{} – {}", bars.format_position(loop_a).trim(), bars.format_position(loop_b).trim());
                        for (value, label, tip) in [(false, "Song", song), (true, "Loop", looped)] {
                            if super::widgets::segment(ui, s.render_loop == value, label).on_hover_text(tip).clicked() {
                                s.render_loop = value;
                            }
                        }
                    });
                });

                form.row("Tail", |ui| {
                    ui.add(egui::DragValue::new(&mut s.render_tail).range(0.0..=30.0).speed(0.1).fixed_decimals(1).suffix(" s"))
                        .on_hover_text("Extra time after the end so reverbs and releases ring out");
                });

                if format.video() {
                    form.row("Resolution", |ui| {
                        let current = HEIGHTS.iter().find(|h| h.0 == s.render_height).map_or("Custom", |h| h.1);
                        egui::ComboBox::from_id_salt("render_size").selected_text(current).show_ui(ui, |ui| {
                            for (h, label) in HEIGHTS {
                                crate::ui::widgets::menu_value(ui, &mut s.render_height, h, label);
                            }
                        });
                    });

                    form.row("Frame rate", |ui| {
                        egui::ComboBox::from_id_salt("render_fps").selected_text(format!("{} fps", s.render_fps)).show_ui(ui, |ui| {
                            for r in RATES {
                                crate::ui::widgets::menu_value(ui, &mut s.render_fps, r, format!("{r} fps"));
                            }
                        });
                    });

                    form.row("Quality", |ui| {
                        let mut quality = 51 - crate::config::settings().video_quality.min(51);
                        if ui.add(egui::Slider::new(&mut quality, 19..=37).show_value(false)).on_hover_text("Higher quality means larger files").changed() {
                            crate::config::edit_settings(|c| c.video_quality = 51 - quality);
                        }
                    });
                }
            });
            if format.ext() != s.render_format {
                s.render_format = format.ext().into();
            }
            widgets::form(ui, |form| {
                form.heading("Output");
                form.paragraph(
                    RichText::new(match format {
                        Format::Mp4 => "H.264 video with every video track, its effects and the mixed audio (AAC 320k)",
                        Format::Mov => "ProRes 4444 video with transparency where nothing is drawn, to lay over other footage, and the mixed audio (24-bit)",
                        Format::Wav => "24-bit 48 kHz stereo mixdown",
                        Format::Mp3 => "320 kbps stereo mixdown",
                        Format::Flac => "Lossless 48 kHz stereo mixdown",
                    })
                    .size(11.0)
                    .color(theme::text_dim()),
                );
                form.line(|ui| match session.render_status.clone() {
                    Some((progress, stage)) => {
                        ui.add(egui::ProgressBar::new(progress).text(stage).desired_width(ui.available_width() - 80.0));
                        if widgets::segment(ui, false, "Cancel").clicked() {
                            session.render_cancel = true;
                        }
                    }
                    None => {
                        if widgets::segment(ui, false, RichText::new("Render…").strong()).clicked()
                            && let Some(path) = rfd::FileDialog::new()
                                .set_title("Render to")
                                .add_filter(format.label(), &[format.ext()])
                                .set_file_name(format!("{name}.{}", format.ext()))
                                .save_file()
                        {
                            session.render_request = Some(path);
                        }
                    }
                });
            });
        });
    if !open {
        session.show_render = false;
    }
}
