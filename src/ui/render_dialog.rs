use eframe::egui::{self};

use super::{axis, widgets};
use crate::model::Project;
use crate::render::Format;
use crate::session::Session;

const HEIGHTS: [(u32, &str); 4] = [(720, "1280 × 720"), (1080, "1920 × 1080"), (1440, "2560 × 1440"), (2160, "3840 × 2160")];
const RATES: [u32; 5] = [24, 25, 30, 50, 60];

pub fn show(ctx: &egui::Context, project: &mut Project, session: &mut Session, name: &str) {
    if !session.show_render {
        return;
    }
    let bars = project.bars();
    let (loop_a, loop_b) = project.loop_range;
    let end = project.end_beat();
    let spb = project.seconds_per_beat();
    let open = super::window::dialog(ctx, "Render", |_| {}, |ui| {
    let s = &mut project.settings;
    let mut format = Format::from_key(&s.render_format).unwrap_or(Format::Mp4);
    super::widgets::table(ui, |table| {
        table.row("Format", |ui| {
            super::widgets::Dropdown::new("render_format").show_value(ui, &mut format, Format::ALL.map(|f| (f, f.label())));
        });

        table.row("Range", |ui| {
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

        table.row("Tail", |ui| {
            ui.add(egui::DragValue::new(&mut s.render_tail).range(0.0..=30.0).speed(0.1).fixed_decimals(1).suffix(" s"))
                .on_hover_text("Extra time after the end so reverbs and releases ring out");
        });

        if format.video() {
            table.row("Resolution", |ui| {
                let current = HEIGHTS.iter().find(|h| h.0 == s.render_height).map_or("Custom", |h| h.1);
                super::widgets::Dropdown::new("render_size").show(ui, current, |ui| {
                    for (h, label) in HEIGHTS {
                        crate::ui::widgets::menu_value(ui, &mut s.render_height, h, label);
                    }
                });
            });

            table.row("Frame rate", |ui| {
                super::widgets::Dropdown::new("render_fps").show_value(ui, &mut s.render_fps, RATES.map(|r| (r, format!("{r} fps"))));
            });

            table.row("Quality", |ui| {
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
    widgets::table(ui, |table| {
        table.heading("Output");
        table.note(match format {
                Format::Mp4 => "H.264 video with every video track, its effects and the mixed audio (AAC 320k)",
                Format::Mov => "ProRes 4444 video with transparency where nothing is drawn, to lay over other footage, and the mixed audio (24-bit)",
                Format::Wav => "24-bit 48 kHz stereo mixdown",
                Format::Mp3 => "320 kbps stereo mixdown",
                Format::Flac => "Lossless 48 kHz stereo mixdown",
            });
        table.line(|ui| match session.render_status.clone() {
            Some((progress, stage)) => {
                ui.add(egui::ProgressBar::new(progress).text(stage).desired_width(ui.available_width() - 80.0));
                if widgets::segment(ui, false, "Cancel").clicked() {
                    session.render_cancel = true;
                }
            }
            None => {
                if widgets::segment(ui, false, "Render…").clicked()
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
