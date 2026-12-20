use eframe::egui::{Color32, Id, Pos2, Sense, Shape, Stroke, pos2};

use super::theme;
use super::widgets::{Handle, Table};
use crate::model::Extra;

const GRAPH_H: f32 = 110.0;

fn bounds(extra: &Extra) -> (f64, f64, f64, f64) {
    let (x0, x1) = if extra.range.1 > extra.range.0 { extra.range } else { (0.0, 1.0) };
    let ys = extra.curves.iter().flat_map(|c| c.points.iter().map(|p| p.1));
    let (lo, hi) = ys.fold((0.0f64, 1.0f64), |(lo, hi), y| (lo.min(y), hi.max(y)));
    let pad = (hi - lo) * 0.08;
    (x0, x1, lo - pad, hi + pad)
}

/// The curves of a plugin's parameter: which one is edited, in a line of its own where there are
/// several, over the graph of them all. Whether one changed.
pub fn show(table: &mut Table<'_>, extra: &mut Extra, salt: impl std::hash::Hash) -> bool {
    let id = Id::new(("curves", salt));
    let mut active: usize = table.ui().data(|d| d.get_temp(id)).unwrap_or_default();
    let mut changed = false;
    if extra.curves.len() > 1 {
        table.line(|ui| {
            for (i, c) in extra.curves.iter().enumerate() {
                let colour = Color32::from_rgb(c.colour[0], c.colour[1], c.colour[2]);
                if super::widgets::segment_in(ui, active == i, &c.label, colour).clicked() {
                    active = i;
                }
            }
        });
    }
    active = active.min(extra.curves.len().saturating_sub(1));
    let (painter, response) = table.graph("Curves", GRAPH_H, Sense::click_and_drag());
    let rect = response.rect;
    let plot = rect.shrink(6.0);
    let (x0, x1, y0, y1) = bounds(extra);
    let to_screen = |x: f64, y: f64| pos2(plot.left() + ((x - x0) / (x1 - x0)) as f32 * plot.width(), plot.bottom() - ((y - y0) / (y1 - y0)) as f32 * plot.height());
    let to_value = |p: Pos2| (x0 + ((p.x - plot.left()) / plot.width()) as f64 * (x1 - x0), y0 + ((plot.bottom() - p.y) / plot.height()) as f64 * (y1 - y0));
    for k in 1..4 {
        let x = plot.left() + plot.width() * k as f32 / 4.0;
        let y = plot.top() + plot.height() * k as f32 / 4.0;
        painter.line_segment([pos2(x, plot.top()), pos2(x, plot.bottom())], Stroke::new(1.0_f32, theme::grid_sub()));
        painter.line_segment([pos2(plot.left(), y), pos2(plot.right(), y)], Stroke::new(1.0_f32, theme::grid_sub()));
    }
    // The chosen curve first: where others go through a point of it too, it is its own that is taken.
    let order: Vec<usize> = [active].into_iter().chain((0..extra.curves.len()).filter(|c| *c != active)).filter(|c| *c < extra.curves.len()).collect();
    let colour = |c: usize| {
        let [r, g, b] = extra.curves[c].colour;
        Color32::from_rgb(r, g, b).gamma_multiply(if c == active { 1.0 } else { 0.45 })
    };
    for c in order.iter().rev() {
        let line: Vec<Pos2> = (0..=96)
            .map(|k| {
                let x = x0 + (x1 - x0) * k as f64 / 96.0;
                to_screen(x, crate::ofx::evaluate(&extra.curves[*c].points, x))
            })
            .collect();
        painter.add(Shape::line(line, Stroke::new(1.5_f32, colour(*c))));
    }
    let points = order.iter().flat_map(|c| {
        let curve = &extra.curves[*c];
        curve.points.iter().enumerate().map(|(i, p)| Handle::new((*c, i), &curve.label, to_screen(p.0, p.1), colour(*c)))
    });
    let held = super::widgets::handles(&painter, &response, &points.collect::<Vec<_>>());
    let (on, dragged) = (held.on.map(|h| h.sets), held.dragged());
    if let Some(((c, i), pos)) = dragged {
        active = c;
        let points = &mut extra.curves[c].points;
        let (x, y) = to_value(pos.clamp(plot.min, plot.max));
        let lo = if i > 0 { points[i - 1].0 + 1e-4 } else { x0 };
        let hi = points.get(i + 1).map_or(x1, |p| p.0 - 1e-4);
        points[i] = (x.clamp(lo, hi.max(lo)), y);
        changed = true;
    }
    if response.double_clicked()
        && let Some(pos) = response.interact_pointer_pos()
        && on.is_none()
        && let Some(curve) = extra.curves.get_mut(active)
    {
        let (x, _) = to_value(pos);
        let y = crate::ofx::evaluate(&curve.points, x);
        let at = curve.points.partition_point(|p| p.0 < x);
        curve.points.insert(at, (x, y));
        changed = true;
    }
    if response.secondary_clicked()
        && let Some((c, i)) = on
        && extra.curves[c].points.len() > 1
    {
        extra.curves[c].points.remove(i);
        changed = true;
    }
    response.on_hover_text("Drag points · double-click adds a point · right-click removes one");
    table.ui().data_mut(|d| d.insert_temp(id, active));
    changed
}

#[cfg(test)]
mod tests {
    use eframe::egui::{CentralPanel, Context, Event, Frame, PointerButton, RawInput, Rect, vec2};

    use super::*;
    use crate::model::ExtraCurve;
    use crate::ui::widgets;

    #[test]
    fn the_points_of_all_curves_are_dragged_and_the_chosen_ones_first() {
        let drag = |extra: &mut Extra, ctx: &Context, from: (f64, f64)| {
            let mut graph = Rect::NOTHING;
            let mut frame = |events: Vec<Event>| {
                let _ = ctx.run(RawInput { events, ..Default::default() }, |ctx| {
                    CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                        let all = ui.scope(|ui| widgets::table(ui, |table| show(table, extra, 0))).response.rect;
                        graph = all.with_min_y(all.bottom() - GRAPH_H).shrink(6.0);
                    });
                });
                graph
            };
            frame(Vec::new());
            let plot = frame(Vec::new());
            // Up from 0 to 1, with a margin of 0.08 under and over it.
            let at = pos2(plot.left() + from.0 as f32 * plot.width(), plot.bottom() - (from.1 as f32 + 0.08) / 1.16 * plot.height());
            let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
            let to = at + vec2(30.0, 0.0);
            for events in [vec![Event::PointerMoved(at)], vec![button(at, true)], vec![Event::PointerMoved(to)], vec![button(to, false)]] {
                frame(events);
            }
        };
        let curve = |label: &str, points: &[(f64, f64)]| ExtraCurve { label: label.into(), colour: [200, 0, 0], points: points.to_vec() };
        // Both have a point in the middle, and only the second one near its end.
        let before = [curve("Red", &[(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)]), curve("Green", &[(0.0, 0.0), (0.5, 0.5), (0.8, 0.2), (1.0, 1.0)])];
        let mut extra = Extra { curves: before.to_vec(), range: (0.0, 1.0), ..Default::default() };
        let moved = |extra: &Extra| -> Vec<(usize, usize)> {
            let points = |c: usize| (0..before[c].points.len()).map(move |i| (c, i));
            points(0).chain(points(1)).filter(|(c, i)| extra.curves[*c].points[*i] != before[*c].points[*i]).collect()
        };
        let ctx = Context::default();
        drag(&mut extra, &ctx, (0.5, 0.5));
        assert_eq!(moved(&extra), [(0, 1)], "the first is the chosen one");
        extra.curves = before.to_vec();
        drag(&mut extra, &ctx, (0.8, 0.2));
        assert_eq!(moved(&extra), [(1, 2)]);
        let (x, y) = extra.curves[1].points[2];
        assert!(x > 0.8 && (y - 0.2).abs() < 1e-3, "to the right only: {x}, {y}");
        // Now the second is the chosen one.
        extra.curves = before.to_vec();
        drag(&mut extra, &ctx, (0.5, 0.5));
        assert_eq!(moved(&extra), [(1, 1)]);
    }
}
