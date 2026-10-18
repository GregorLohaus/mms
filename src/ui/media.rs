use std::path::PathBuf;

use eframe::egui::{
    self, Align2, Color32, FontId, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Ui, pos2,
    vec2,
};

use super::{theme, widgets};
use crate::model::{ClipContent, ClipKind, Project, Track, Uid};
use crate::session::Session;

fn device_param(track: &Track, device: &str, param: &str, beat: f64) -> Option<f32> {
    let d = track.devices.iter().find(|d| d.enabled && d.name == device)?;
    let index = d.params.iter().position(|p| p.name == param)?;
    let p = &d.params[index];
    let value = track
        .automated_value(crate::model::ParamTarget::Device { device: d.id, param: index }, beat)
        .unwrap_or(p.value);
    Some(p.denormalize(value))
}

pub fn video_preview(ui: &mut Ui, rect: Rect, track: &Track, label: &str, color: Color32, beat: f64) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, Color32::BLACK);
    let x = device_param(track, "Transform", "X", beat).unwrap_or(0.0) / 100.0;
    let y = device_param(track, "Transform", "Y", beat).unwrap_or(0.0) / 100.0;
    let scale = device_param(track, "Transform", "Scale", beat).unwrap_or(100.0) / 100.0;
    let rotation = device_param(track, "Transform", "Rotation", beat).unwrap_or(0.0).to_radians();
    let opacity = device_param(track, "Transform", "Opacity", beat).unwrap_or(100.0) / 100.0;
    let brightness = device_param(track, "Color", "Brightness", beat).unwrap_or(0.0) / 100.0;
    let saturation = device_param(track, "Color", "Saturation", beat).unwrap_or(100.0) / 100.0;

    let gray = (color.r() as f32 + color.g() as f32 + color.b() as f32) / 3.0;
    let adjust = |c: u8| {
        let v = gray + (c as f32 - gray) * saturation;
        (v * (1.0 + brightness)).clamp(0.0, 255.0) as u8
    };
    let fill = Color32::from_rgb(adjust(color.r()), adjust(color.g()), adjust(color.b()));
    let fill = fill.gamma_multiply(opacity.clamp(0.0, 1.0));

    let center = rect.center() + vec2(x * rect.width() / 2.0, -y * rect.height() / 2.0);
    let half = vec2(rect.width(), rect.height()) * 0.5 * scale * 0.8;
    let rot = egui::emath::Rot2::from_angle(rotation);
    let corners: Vec<_> = [vec2(-half.x, -half.y), vec2(half.x, -half.y), vec2(half.x, half.y), vec2(-half.x, half.y)]
        .into_iter()
        .map(|v| center + rot * v)
        .collect();
    painter.add(Shape::convex_polygon(corners.clone(), fill, Stroke::new(1.0, Color32::from_white_alpha((opacity * 120.0) as u8))));
    painter.text(center, Align2::CENTER_CENTER, label, FontId::proportional(14.0), Color32::from_white_alpha((opacity * 230.0) as u8));
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0, theme::SEPARATOR), StrokeKind::Inside);
}

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session, clip_id: Uid) {
    let playhead = session.transport.playhead;
    let Some((ti, ci)) = project.locate_clip(clip_id) else { return };
    let track_snapshot = project.tracks[ti].clone();
    let clip = &mut project.tracks[ti].clips[ci];
    let kind = clip.kind();
    let (name, color, start, length) = (clip.name.clone(), clip.color, clip.start, clip.length);

    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(260.0);
            widgets::section_label(ui, &format!("{} clip", kind.label()));
            let media = match &mut clip.content {
                ClipContent::Audio(m) | ClipContent::Video(m) => m,
                ClipContent::Midi(_) => return,
            };
            ui.label(RichText::new("Source").color(theme::TEXT_DIM));
            let mut path = media.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
            if ui.add(egui::TextEdit::singleline(&mut path).hint_text("path/to/file")).changed() {
                media.path = if path.is_empty() { None } else { Some(PathBuf::from(path)) };
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(if kind == ClipKind::Audio { "Gain" } else { "Level" }).color(theme::TEXT_DIM));
                ui.add(egui::Slider::new(&mut media.gain, 0.0..=2.0).fixed_decimals(2));
            });
            ui.add_space(4.0);
            ui.label(RichText::new(format!("Source offset  {:.2} beats", clip.offset)).color(theme::TEXT_DIM));
            ui.label(RichText::new("Media decoding is not wired up yet; clips are placeholders.").color(theme::TEXT_DIM).size(10.5));
        });
        ui.separator();
        let avail = ui.available_size();
        match kind {
            ClipKind::Video => {
                let h = avail.y.min(avail.x * 9.0 / 16.0).max(60.0);
                let (rect, _) = ui.allocate_exact_size(vec2(h * 16.0 / 9.0, h), Sense::hover());
                let beat = if playhead >= start && playhead < start + length { playhead } else { start };
                video_preview(ui, rect, &track_snapshot, &name, color, beat);
            }
            _ => {
                let (rect, _) = ui.allocate_exact_size(avail, Sense::hover());
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 4.0, theme::PANEL_DARK);
                painter.line_segment([pos2(rect.left(), rect.center().y), pos2(rect.right(), rect.center().y)], Stroke::new(1.0, color.gamma_multiply(0.6)));
                painter.text(rect.center() - vec2(0.0, 14.0), Align2::CENTER_CENTER, "No media loaded", FontId::proportional(12.0), theme::TEXT_DIM);
            }
        }
    });
}
