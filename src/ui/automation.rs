use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, Ui,
    pos2,
};

use super::axis::TimeAxis;
use super::theme;
use crate::model::{AutomationLane, AutomationPoint, Param};
use crate::session::Snap;

const PAD: f32 = 4.0;
const HIT: f32 = 6.0;

fn value_y(rect: Rect, value: f32) -> f32 {
    rect.bottom() - PAD - value * (rect.height() - PAD * 2.0)
}

fn y_value(rect: Rect, y: f32) -> f32 {
    ((rect.bottom() - PAD - y) / (rect.height() - PAD * 2.0)).clamp(0.0, 1.0)
}

fn point_pos(rect: Rect, axis: &TimeAxis, p: &AutomationPoint) -> Pos2 {
    pos2(axis.x(p.beat), value_y(rect, p.value))
}

fn hit(rect: Rect, axis: &TimeAxis, lane: &AutomationLane, pos: Pos2) -> Option<usize> {
    lane.points
        .iter()
        .enumerate()
        .map(|(i, p)| (i, point_pos(rect, axis, p).distance(pos)))
        .filter(|(_, d)| *d <= HIT)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

#[allow(clippy::too_many_arguments)]
pub fn lane_editor(
    ui: &mut Ui,
    rect: Rect,
    id: egui::Id,
    lane: &mut AutomationLane,
    param: &Param,
    axis: &TimeAxis,
    snap: Snap,
    color: Color32,
    beats_per_bar: u32,
) -> Response {
    let mut response = ui.interact(rect, id, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let bypass = ui.input(|i| i.modifiers.alt);
    let pointer = response.interact_pointer_pos().or(response.hover_pos());
    let drag_key = id.with("drag");

    if response.drag_started()
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        let index = hit(rect, axis, lane, origin).unwrap_or_else(|| {
            lane.insert(AutomationPoint::new(
                snap.apply(axis.beat(origin.x), bypass).max(0.0),
                y_value(rect, origin.y),
            ))
        });
        ui.data_mut(|d| d.insert_temp(drag_key, index));
        response.mark_changed();
    }

    if response.dragged()
        && let Some(index) = ui.data(|d| d.get_temp::<usize>(drag_key))
        && let Some(pos) = pointer
        && index < lane.points.len()
    {
        let lo = if index > 0 { lane.points[index - 1].beat } else { 0.0 };
        let hi = lane
            .points
            .get(index + 1)
            .map_or(f64::MAX, |p| p.beat);
        let beat = snap.apply(axis.beat(pos.x), bypass).clamp(lo, hi);
        let value = y_value(rect, pos.y);
        let point = &mut lane.points[index];
        if point.beat != beat || point.value != value {
            point.beat = beat;
            point.value = value;
            response.mark_changed();
        }
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }

    if response.drag_stopped() {
        ui.data_mut(|d| d.remove::<usize>(drag_key));
        lane.sort();
    }

    if response.clicked()
        && let Some(pos) = pointer
    {
        let remove = ui.input(|i| i.modifiers.alt);
        match hit(rect, axis, lane, pos) {
            Some(i) if remove => {
                lane.points.remove(i);
            }
            Some(_) => {}
            None => {
                lane.insert(AutomationPoint::new(
                    snap.apply(axis.beat(pos.x), bypass).max(0.0),
                    y_value(rect, pos.y),
                ));
            }
        }
        response.mark_changed();
    }

    if response.secondary_clicked()
        && let Some(pos) = pointer
        && let Some(i) = hit(rect, axis, lane, pos)
    {
        lane.points.remove(i);
        response.mark_changed();
    }

    painter.rect_filled(rect, 0.0, theme::LANE);
    super::axis::draw_grid(&painter, rect, axis, beats_per_bar);
    let mid = value_y(rect, param.default);
    painter.line_segment(
        [pos2(rect.left(), mid), pos2(rect.right(), mid)],
        Stroke::new(1.0, theme::GRID_SUB),
    );

    let line_color = color.gamma_multiply(0.9);
    if lane.points.is_empty() {
        let y = value_y(rect, param.value);
        painter.line_segment(
            [pos2(rect.left(), y), pos2(rect.right(), y)],
            Stroke::new(1.0, theme::TEXT_DIM),
        );
    } else {
        let mut pts: Vec<Pos2> = Vec::with_capacity(lane.points.len() + 2);
        let first = point_pos(rect, axis, &lane.points[0]);
        pts.push(pos2(rect.left().min(first.x), first.y));
        pts.extend(lane.points.iter().map(|p| point_pos(rect, axis, p)));
        let last = *pts.last().unwrap();
        pts.push(pos2(rect.right().max(last.x), last.y));

        let fill = color.gamma_multiply(0.15);
        for pair in pts.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if b.x <= a.x {
                continue;
            }
            painter.add(Shape::convex_polygon(
                vec![a, b, pos2(b.x, rect.bottom()), pos2(a.x, rect.bottom())],
                fill,
                Stroke::NONE,
            ));
        }
        painter.add(Shape::line(pts, Stroke::new(1.5, line_color)));

        let hovered = pointer.and_then(|p| hit(rect, axis, lane, p));
        for (i, p) in lane.points.iter().enumerate() {
            let pos = point_pos(rect, axis, p);
            if hovered == Some(i) {
                painter.circle_filled(pos, 5.0, theme::TEXT);
                painter.text(
                    pos + egui::vec2(8.0, -8.0),
                    Align2::LEFT_BOTTOM,
                    param.format(p.value),
                    FontId::proportional(10.5),
                    theme::TEXT,
                );
            } else {
                painter.circle_filled(pos, 3.5, line_color);
                painter.circle_stroke(pos, 3.5, Stroke::new(1.0, theme::LANE));
            }
        }
        if hovered.is_some() && !response.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
    }

    response
}
