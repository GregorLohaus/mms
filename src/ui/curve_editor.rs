use eframe::egui::{Color32, CursorIcon, Pos2, RichText, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::theme;
use crate::model::Extra;

#[derive(Clone, Copy, Default)]
struct State {
    active: usize,
    dragging: Option<(usize, usize)>,
}

fn bounds(extra: &Extra) -> (f64, f64, f64, f64) {
    let (x0, x1) = if extra.range.1 > extra.range.0 { extra.range } else { (0.0, 1.0) };
    let ys = extra.curves.iter().flat_map(|c| c.points.iter().map(|p| p.1));
    let (lo, hi) = ys.fold((0.0f64, 1.0f64), |(lo, hi), y| (lo.min(y), hi.max(y)));
    let pad = (hi - lo) * 0.08;
    (x0, x1, lo - pad, hi + pad)
}

pub fn show(ui: &mut Ui, extra: &mut Extra, salt: impl std::hash::Hash) -> bool {
    let id = ui.id().with(("curves", salt));
    let mut state: State = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let mut changed = false;
    if extra.curves.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (i, c) in extra.curves.iter().enumerate() {
                let colour = Color32::from_rgb(c.colour[0], c.colour[1], c.colour[2]);
                if ui.selectable_label(state.active == i, RichText::new(&c.label).size(10.0).color(colour)).clicked() {
                    state.active = i;
                }
            }
        });
    }
    state.active = state.active.min(extra.curves.len().saturating_sub(1));
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 110.0), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, theme::bg());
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
    let near = |extra: &Extra, at: Pos2, active: usize| -> Option<(usize, usize)> {
        let mut best: Option<((usize, usize), f32)> = None;
        for (c, curve) in extra.curves.iter().enumerate() {
            for (i, p) in curve.points.iter().enumerate() {
                let d = to_screen(p.0, p.1).distance(at) + if c == active { 0.0 } else { 2.0 };
                if d <= 8.0 && best.is_none_or(|b| d < b.1) {
                    best = Some(((c, i), d));
                }
            }
        }
        best.map(|b| b.0)
    };
    if response.drag_started()
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        state.dragging = near(extra, origin, state.active);
        if let Some((c, _)) = state.dragging {
            state.active = c;
        }
    }
    if response.dragged()
        && let (Some((c, i)), Some(pos)) = (state.dragging, response.interact_pointer_pos())
        && let Some(curve) = extra.curves.get_mut(c)
        && i < curve.points.len()
    {
        let (x, y) = to_value(pos.clamp(plot.min, plot.max));
        let lo = if i > 0 { curve.points[i - 1].0 + 1e-4 } else { x0 };
        let hi = curve.points.get(i + 1).map_or(x1, |p| p.0 - 1e-4);
        curve.points[i] = (x.clamp(lo, hi.max(lo)), y);
        changed = true;
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }
    if response.drag_stopped() {
        state.dragging = None;
    }
    if response.double_clicked()
        && let Some(pos) = response.interact_pointer_pos()
        && near(extra, pos, state.active).is_none()
        && let Some(curve) = extra.curves.get_mut(state.active)
    {
        let (x, _) = to_value(pos);
        let y = crate::ofx::evaluate(&curve.points, x);
        let at = curve.points.partition_point(|p| p.0 < x);
        curve.points.insert(at, (x, y));
        changed = true;
    }
    if response.secondary_clicked()
        && let Some(pos) = response.interact_pointer_pos()
        && let Some((c, i)) = near(extra, pos, state.active)
        && let Some(curve) = extra.curves.get_mut(c)
        && curve.points.len() > 1
    {
        curve.points.remove(i);
        changed = true;
    }
    if let Some(pos) = response.hover_pos()
        && near(extra, pos, state.active).is_some()
        && state.dragging.is_none()
    {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
    let order: Vec<usize> = (0..extra.curves.len()).filter(|c| *c != state.active).chain([state.active]).collect();
    for c in order {
        let Some(curve) = extra.curves.get(c) else { continue };
        let colour = Color32::from_rgb(curve.colour[0], curve.colour[1], curve.colour[2]);
        let colour = if c == state.active { colour } else { colour.gamma_multiply(0.45) };
        let line: Vec<Pos2> = (0..=96)
            .map(|k| {
                let x = x0 + (x1 - x0) * k as f64 / 96.0;
                to_screen(x, crate::ofx::evaluate(&curve.points, x))
            })
            .collect();
        painter.add(Shape::line(line, Stroke::new(1.5_f32, colour)));
        if c == state.active {
            for p in &curve.points {
                let at = to_screen(p.0, p.1);
                painter.circle_filled(at, 3.5, colour);
                painter.circle_stroke(at, 3.5, Stroke::new(1.0_f32, theme::bg()));
            }
        }
    }
    response.on_hover_text("Drag points · double-click adds a point · right-click removes one");
    ui.data_mut(|d| d.insert_temp(id, state));
    changed
}
