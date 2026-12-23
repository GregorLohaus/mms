//! The Glow's editor: which of the picture's values glow, and how far and which way the glow of a
//! light reaches, each drawn with handles for what sets it.

use eframe::egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};

use super::fx_editor::set;
use super::synth_editor::{choice, knobs, value};
use super::theme;
use super::widgets::{self, Handle, Table, handles};
use crate::compositor::Glow;
use crate::model::{Track, Uid, glow as g};
use crate::session::Session;

const WIDTH: f32 = 640.0;
/// The block with the threshold's curve, beside the wider one.
const SIDE_W: f32 = 220.0;
const PLOT_H: f32 = 200.0;
/// The greys under the curve, black to white as the picture's values are across it.
const SCALE_H: f32 = 8.0;

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    table.set_width(WIDTH);
    let playhead = session.transport.playhead;
    let glow = Glow::new(|index| value(track, device, index, playhead));
    let accent = theme::violet();
    // What white glows in, by its tint.
    let color = {
        let [r, gr, b] = glow.tint_color().map(|c| ((1.0 + (c - 1.0) * glow.tint) * 255.0).round() as u8);
        Color32::from_rgb(r, gr, b)
    };
    table.blocks(2, |row| {
        row.block_of(SIDE_W, |table| {
            table.title("What glows", "by how bright it is");
            let (painter, response) = table.graph("Threshold", PLOT_H, Sense::drag());
            let plot = Rect::from_min_max(response.rect.min + vec2(8.0, 10.0), response.rect.max - vec2(8.0, 10.0 + SCALE_H));
            let at = |v: f32, share: f32| pos2(plot.left() + v * plot.width(), plot.bottom() - share * plot.height());
            for v in [0.25, 0.5, 0.75] {
                painter.line_segment([at(v, 0.0), at(v, 1.0)], Stroke::new(1.0_f32, theme::grid_sub()));
                painter.line_segment([at(0.0, v), at(1.0, v)], Stroke::new(1.0_f32, theme::grid_sub()));
            }
            painter.line_segment([at(0.0, 0.0), at(1.0, 1.0)], Stroke::new(1.0_f32, theme::grid_beat()));
            let curve: Vec<Pos2> = (0..=80).map(|i| i as f32 / 80.0).map(|v| at(v, glow.over(v).clamp(0.0, 1.0))).collect();
            for (i, pair) in curve.windows(2).enumerate() {
                let grey = Color32::from_gray((i as f32 / 79.0 * 255.0) as u8);
                painter.rect_filled(Rect::from_min_max(pos2(pair[0].x, plot.bottom() + 4.0), pos2(pair[1].x + 0.5, plot.bottom() + 4.0 + SCALE_H)), 0.0, grey);
                painter.add(Shape::convex_polygon(vec![pair[0], pair[1], pos2(pair[1].x, plot.bottom()), pos2(pair[0].x, plot.bottom())], accent.gamma_multiply(0.18), Stroke::NONE));
            }
            painter.add(Shape::line(curve, Stroke::new(2.0_f32, accent)));
            let start = glow.threshold * (1.0 - glow.knee);
            let held = handles(&painter, &response, &[Handle::new(g::THRESHOLD, "Threshold", at(glow.threshold, glow.over(glow.threshold).clamp(0.0, 1.0)), accent), Handle::new(g::KNEE, "Knee", at(start, 0.0), accent).bends()]);
            if let Some((index, pos)) = held.dragged() {
                let v = ((pos.x - plot.left()) / plot.width()).clamp(0.0, 1.0);
                let share = if index == g::THRESHOLD { v } else { (1.0 - v / glow.threshold.max(1e-3)).clamp(0.0, 1.0) };
                set(track, device, index, share * 100.0);
                session.action_label = Some("Glow".into());
            }
            knobs(table, track, device, session, accent, &[(g::THRESHOLD, "Threshold"), (g::KNEE, "Knee")]);
        });
        row.block(|table| {
            table.title("How far", "a light in the middle of a picture: drag its ring for the radius and angle, its side for the stretch");
            let (painter, response) = table.graph("Reach", PLOT_H, Sense::drag());
            let area = response.rect.shrink(10.0);
            // The picture's frame, 1080 of its pixels tall.
            let frame = Rect::from_center_size(area.center(), vec2(area.height() * 16.0 / 9.0, area.height()));
            let (middle, pixel) = (frame.center(), frame.height() / 1080.0);
            painter.rect_stroke(frame, 0.0, Stroke::new(1.0_f32, theme::grid_bar()), eframe::egui::StrokeKind::Inside);
            let (sin, cos) = glow.angle.to_radians().sin_cos();
            let (along, across) = (vec2(cos, sin), vec2(-sin, cos));
            let [far, near] = glow.reach().map(|r| r * pixel);
            let ring = |long: f32, wide: f32| -> Vec<Pos2> {
                (0..72).map(|i| (i as f32 / 72.0 * std::f32::consts::TAU).sin_cos()).map(|(s, c)| middle + along * (c * long) + across * (s * wide)).collect()
            };
            // Rings from the outside in, each a little brighter: most of it is near the light.
            let shown = painter.with_clip_rect(frame);
            let strength = (0.05 + 0.05 * glow.intensity.min(4.0)).min(0.2) * glow.intensity.min(1.0);
            for k in 0..16 {
                let out = 0.72f32.powi(k);
                shown.add(Shape::convex_polygon(ring(far * out, near * out), color.gamma_multiply(strength), Stroke::NONE));
            }
            shown.add(Shape::closed_line(ring(far, near), Stroke::new(1.0_f32, accent.gamma_multiply(0.7))));
            painter.extend(Shape::dashed_line(&ring(glow.radius * pixel, glow.radius * pixel), Stroke::new(1.0_f32, theme::text_dim().gamma_multiply(0.6)), 3.0, 3.0));
            painter.circle_filled(middle, 2.0, Color32::WHITE);
            let held = handles(&painter, &response, &[Handle::new(g::RADIUS, "Radius and Angle", middle + along * (glow.radius * pixel), accent), Handle::new(g::STRETCH, "Stretch", middle + across * near, accent).bends()]);
            if let Some((index, pos)) = held.dragged() {
                let to = pos - middle;
                if index == g::RADIUS {
                    set(track, device, g::RADIUS, (to.length() / pixel).clamp(4.0, 500.0));
                    // A round glow has no angle to turn.
                    if glow.stretch > 0.0 && to.length() > 1.0 {
                        // The other end of a streak is as good: an angle is never past upright.
                        let turned = to.y.atan2(to.x).to_degrees();
                        set(track, device, g::ANGLE, if turned > 90.0 { turned - 180.0 } else if turned < -90.0 { turned + 180.0 } else { turned });
                    }
                } else {
                    let wide = (to.dot(across).abs() / pixel).max(1.0);
                    set(track, device, g::STRETCH, glow.stretched(wide) * 100.0);
                }
                session.action_label = Some("Glow".into());
            }
            let reading = if glow.stretch > 0.0 { format!("{:.0} × {:.0} px  {:.0}°", glow.reach()[0], glow.reach()[1], glow.angle) } else { format!("{:.0} px", glow.radius) };
            painter.text(response.rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, reading, FontId::monospace(10.0), theme::text_dim());
            knobs(table, track, device, session, accent, &[(g::RADIUS, "Radius"), (g::STRETCH, "Stretch"), (g::ANGLE, "Angle"), (g::INTENSITY, "Intensity")]);
        });
    });
    table.heading_with("Blend", |ui| {
        if choice(ui, track, device, g::BLEND, &g::BLENDS, accent) {
            session.action_label = Some("Glow".into());
        }
        let about = match glow.blend as usize {
            0 => "its light and the picture's added up",
            1 => "added, less where the picture is bright already",
            2 => "the brighter of the two",
            _ => "behind the picture, for what is keyed or drawn: only where that is see-through",
        };
        widgets::note_cell(ui, about);
    });
    table.heading_with("View", |ui| {
        if choice(ui, track, device, g::VIEW, &g::VIEWS, accent) {
            session.action_label = Some("Glow".into());
        }
        widgets::note_cell(ui, "the glow over the picture, or without it, over what is behind");
    });
    table.heading_with("Colour", |ui| {
        widgets::caption_cell_of(ui, color, "White's glow");
        widgets::note_cell(ui, "the glow is in the light's own colours, as much of it as the Tint says in the Tint Hue");
    });
    knobs(table, track, device, session, accent, &[(g::SATURATION, "Saturation"), (g::TINT, "Tint"), (g::TINT_HUE, "Tint Hue")]);
}
