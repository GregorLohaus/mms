use eframe::egui::{Align2, Color32, FontId, Mesh, Painter, Rect, Shape, Stroke, pos2};

use crate::model::{Clip, Slices, fade_curve};

/// A clip's slices from `from` to `to` of its content: a line at each cut with its fades, and the
/// parts played backwards marked.
pub fn paint_segments(painter: &Painter, rect: Rect, slices: &Slices, from: f64, to: f64, x: &dyn Fn(f64) -> f32, color: Color32) {
    let visible = painter.clip_rect().intersect(rect);
    for g in slices.segments(from, to).into_iter().filter(|g| g.reversed) {
        let (x0, x1) = (x(g.start).max(visible.left()), x(g.end).min(visible.right()));
        if x1 > x0 {
            painter.rect_filled(Rect::from_x_y_ranges(x0..=x1, rect.y_range()), 0.0, super::theme::violet().gamma_multiply(0.14));
            painter.line_segment([pos2(x0, rect.top() + 1.0), pos2(x1, rect.top() + 1.0)], Stroke::new(2.0_f32, super::theme::violet().gamma_multiply(0.8)));
            if x1 - x0 > 46.0 && rect.height() > 24.0 {
                painter.text(pos2(x0 + 4.0, rect.bottom() - 3.0), Align2::LEFT_BOTTOM, "◀ Reversed", FontId::proportional(9.5), super::theme::violet());
            }
        }
    }
    for s in slices.iter().filter(|s| s.at > from + 1e-9 && s.at < to - 1e-9) {
        let px = x(s.at).round() + 0.5;
        if px >= visible.left() && px <= visible.right() {
            painter.line_segment([pos2(px, rect.top()), pos2(px, rect.bottom())], Stroke::new(1.0_f32, color));
        }
        if s.fade_in > 1e-9 {
            paint_fade(painter, rect, x(s.at), x((s.at + s.fade_in).min(to)), true, color);
        }
        if s.fade_out > 1e-9 {
            paint_fade(painter, rect, x((s.at - s.fade_out).max(from)), x(s.at), false, color);
        }
    }
}

pub fn paint_fade(painter: &Painter, rect: Rect, x0: f32, x1: f32, rising: bool, color: Color32) {
    if x1 - x0 < 0.5 || x1 < painter.clip_rect().left() || x0 > painter.clip_rect().right() {
        return;
    }
    let steps = ((x1 - x0) / 3.0).clamp(4.0, 64.0) as usize;
    let mut line = Vec::with_capacity(steps + 1);
    let mut shade = Mesh::default();
    let dark = Color32::from_black_alpha(80);
    for k in 0..=steps {
        let t = k as f64 / steps as f64;
        let px = x0 + (x1 - x0) * t as f32;
        let gain = fade_curve(if rising { t } else { 1.0 - t }) as f32;
        let y = rect.bottom() - gain * rect.height();
        line.push(pos2(px, y));
        shade.colored_vertex(pos2(px, rect.top()), dark);
        shade.colored_vertex(pos2(px, y), dark);
        if k > 0 {
            let i = (k as u32) * 2;
            shade.add_triangle(i - 2, i - 1, i);
            shade.add_triangle(i - 1, i, i + 1);
        }
    }
    painter.add(shade);
    painter.add(Shape::line(line, Stroke::new(1.2_f32, color)));
}

pub fn paint_fades(painter: &Painter, rect: Rect, clip: &Clip, x_in: &dyn Fn(f64) -> f32, x_out: &dyn Fn(f64) -> f32, color: Color32) {
    let (fin, fout) = clip.fades();
    if fin > 1e-9 {
        paint_fade(painter, rect, x_in(clip.start), x_in(clip.start + fin), true, color);
    }
    if fout > 1e-9 {
        paint_fade(painter, rect, x_out(clip.end() - fout), x_out(clip.end()), false, color);
    }
}
