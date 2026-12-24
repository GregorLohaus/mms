//! An LFO as the editors of the effects that have one draw it.

use eframe::egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};

use super::theme;
use super::widgets::Table;

/// What an LFO does over two turns of it, from the start of the one it is in: `at` says how far it
/// has moved each side so many `turns` from the song's start, in octaves (or whatever a line is drawn
/// for each of), up to `most` either way. `now` is where it is, a dot on each side's line. Where both sides move as one,
/// `sides` are one colour. Gives what it is painted with and where, for a caller to write on it.
pub(super) fn waves(table: &mut Table<'_>, height: f32, most: f64, at: impl Fn(f64) -> [f64; 2], now: f64, sides: [Color32; 2]) -> (Painter, Rect) {
    let (painter, graph) = table.graph("Wave", height, Sense::hover());
    let rect = graph.rect;
    let plot = rect.shrink2(vec2(0.0, 10.0));
    let from = now.floor();
    let to = |turns: f64, moved: f64| pos2(plot.left() + ((turns - from) / 2.0) as f32 * plot.width(), plot.center().y - (moved / most) as f32 * plot.height() * 0.5);
    for line in -(most as i32)..=most as i32 {
        painter.line_segment([to(from, line as f64), to(from + 2.0, line as f64)], Stroke::new(1.0_f32, if line == 0 { theme::grid_beat() } else { theme::grid_sub() }));
    }
    painter.line_segment([pos2(rect.center().x, rect.top()), pos2(rect.center().x, rect.bottom())], Stroke::new(1.0_f32, theme::grid_beat()));
    let turns: Vec<f64> = (0..=320).map(|i| from + i as f64 / 160.0).collect();
    let moved: Vec<[f64; 2]> = turns.iter().map(|turns| at(*turns)).collect();
    // The right's under the left's, wider, so where they are the same both show.
    for (side, stroke) in [(1, Stroke::new(3.2_f32, sides[1].gamma_multiply(0.55))), (0, Stroke::new(1.5_f32, sides[0]))] {
        let line: Vec<Pos2> = turns.iter().zip(&moved).map(|(turns, moved)| to(*turns, moved[side])).collect();
        painter.add(Shape::line(line, stroke));
    }
    painter.line_segment([pos2(to(now, 0.0).x, rect.top()), pos2(to(now, 0.0).x, rect.bottom())], Stroke::new(1.0_f32, theme::text().gamma_multiply(0.3)));
    for (side, radius) in [(1, 4.5), (0, 3.0)] {
        painter.circle_filled(to(now, at(now)[side]), radius, sides[side]);
    }
    if sides[0] != sides[1] {
        for (k, name) in ["left", "right"].into_iter().enumerate() {
            painter.text(rect.left_bottom() + vec2(6.0 + 26.0 * k as f32, -3.0), Align2::LEFT_BOTTOM, name, FontId::proportional(9.5), sides[k]);
        }
    }
    (painter, rect)
}
