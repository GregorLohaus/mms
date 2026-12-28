//! A clip's fades: how they are drawn over it, and the handles that set them, the same in the
//! arranger, where they are the clip's at its ends, and in the audio editor, where they are what it
//! plays has, in every pass of its loop.

use eframe::egui::{Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke, pos2};

use super::theme;
use crate::model::{Clip, fade_curve};

/// How far under the top of what they are drawn over the handles are.
pub const TOP: f32 = 7.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Handle {
    In,
    Out,
}

impl Handle {
    /// How far `at` is from this one, drawn at `p`, where it can be taken hold of there. Of the two on
    /// one spot, the one on the side the pointer is on is nearer: there it goes.
    pub fn reach(self, p: Pos2, at: Pos2) -> Option<f32> {
        let far = p.distance(at) + if (self == Handle::In) == (at.x < p.x) { 0.5 } else { 0.0 };
        (far <= 8.5).then_some(far)
    }

    /// Draws it at `p`, `lit` when it is under the pointer or held.
    pub fn paint(self, painter: &Painter, p: Pos2, lit: bool, ink: Color32) {
        painter.circle_filled(p, if lit { 5.0 } else { 3.5 }, if lit { theme::select() } else { ink });
    }
}

/// The fades of what `clip` plays over `rect`, a stretch of it in which `x` says where each moment of
/// its content is.
pub fn paint(painter: &Painter, rect: Rect, clip: &Clip, x: &dyn Fn(f64) -> f32, color: Color32) {
    paint_between(painter, rect, clip.visible_content(), clip.fades(), x, color);
}

/// The fades a looped `clip` has at its ends, over those in each pass, `x` saying where each beat of
/// the song is.
pub fn paint_ends(painter: &Painter, rect: Rect, clip: &Clip, x: &dyn Fn(f64) -> f32, color: Color32) {
    if clip.active_loop().is_some() {
        paint_between(painter, rect, (clip.start, clip.end()), clip.end_fades(), x, color);
    }
}

fn paint_between(painter: &Painter, rect: Rect, (a, b): (f64, f64), (fin, fout): (f64, f64), x: &dyn Fn(f64) -> f32, color: Color32) {
    let inside = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    if fin > 1e-9 {
        paint_fade(&inside, rect, x(a), x(a + fin), true, color);
    }
    if fout > 1e-9 {
        paint_fade(&inside, rect, x(b - fout), x(b), false, color);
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
