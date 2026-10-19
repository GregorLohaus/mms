use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, Ui,
    pos2,
};

use super::axis::TimeAxis;
use super::theme;
use crate::model::{AutomationLane, AutomationPoint, AutomationShape, Param};
use crate::model::automation_segment as segment;
use crate::session::Snap;
use crate::keymap::{self, Action};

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

#[derive(Clone, Copy)]
enum LaneDrag {
    Point(usize),
    Tension { index: usize, start: f32, origin_y: f32, sign: f32 },
}

fn segment_at(lane: &AutomationLane, beat: f64) -> Option<usize> {
    let i = lane.points.partition_point(|p| p.beat <= beat);
    (i > 0 && i < lane.points.len()).then_some(i)
}

fn sample(rect: Rect, axis: &TimeAxis, lane: &AutomationLane, index: usize, out: &mut Vec<Pos2>) {
    let (a, b) = (lane.points[index - 1], lane.points[index]);
    let (xa, xb) = (axis.x(a.beat), axis.x(b.beat));
    let from = xa.max(rect.left() - 2.0);
    let to = xb.min(rect.right() + 2.0);
    if to < from {
        return;
    }
    out.push(pos2(from, value_y(rect, segment(a.value, &b, ((axis.beat(from) - a.beat) / (b.beat - a.beat).max(1e-9)).max(0.0)))));
    let step = if b.shape == AutomationShape::Curve && b.tension == 0.0 { to - from } else { 1.0 };
    let mut x = from + step;
    while x < to {
        let t = (axis.beat(x) - a.beat) / (b.beat - a.beat).max(1e-9);
        out.push(pos2(x, value_y(rect, segment(a.value, &b, t))));
        x += step;
    }
    if b.shape == AutomationShape::Hold {
        out.push(pos2(to, value_y(rect, a.value)));
    }
    out.push(pos2(to, value_y(rect, if xb <= rect.right() + 2.0 { b.value } else { segment(a.value, &b, (axis.beat(to) - a.beat) / (b.beat - a.beat).max(1e-9)) })));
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
    bars: &crate::model::Bars,
    editable: bool,
) -> Response {
    let mut response = ui.interact(rect, id, if editable { Sense::click_and_drag() } else { Sense::click() });
    let painter = ui.painter_at(rect);
    let alt = keymap::active(ui, Action::Tension);
    let bypass = keymap::active(ui, Action::SnapBypass);
    let pointer = response.interact_pointer_pos().or(response.hover_pos());
    let drag_key = id.with("drag");
    let menu_key = id.with("menu");

    if editable
        && response.drag_started_by(egui::PointerButton::Primary)
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        let drag = match (hit(rect, axis, lane, origin), segment_at(lane, axis.beat(origin.x))) {
            (Some(i), _) => LaneDrag::Point(i),
            (None, Some(index)) if alt => {
                let (a, b) = (lane.points[index - 1].value, lane.points[index].value);
                LaneDrag::Tension { index, start: lane.points[index].tension, origin_y: origin.y, sign: if b < a { -1.0 } else { 1.0 } }
            }
            _ => LaneDrag::Point(lane.insert(AutomationPoint::new(
                snap.apply(axis.beat(origin.x), bypass).max(0.0),
                y_value(rect, origin.y),
            ))),
        };
        ui.data_mut(|d| d.insert_temp(drag_key, drag));
        response.mark_changed();
    }

    let drag = ui.data(|d| d.get_temp::<LaneDrag>(drag_key));
    if response.dragged_by(egui::PointerButton::Primary)
        && let Some(pos) = pointer
    {
        match drag {
            Some(LaneDrag::Point(index)) if index < lane.points.len() => {
                let lo = if index > 0 { lane.points[index - 1].beat } else { 0.0 };
                let hi = lane.points.get(index + 1).map_or(f64::MAX, |p| p.beat);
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
            Some(LaneDrag::Tension { index, start, origin_y, sign }) if index < lane.points.len() => {
                let point = &mut lane.points[index];
                let dy = pos.y - origin_y;
                let tension = if point.shape.periodic() { start - dy / 150.0 } else { start + dy / 100.0 * sign };
                let tension = tension.clamp(-1.0, 1.0);
                if point.tension != tension {
                    point.tension = tension;
                    response.mark_changed();
                }
                ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
            }
            _ => {}
        }
    }

    if response.drag_stopped() {
        ui.data_mut(|d| d.remove::<LaneDrag>(drag_key));
        lane.sort();
    }

    if editable
        && response.clicked()
        && let Some(pos) = pointer
    {
        match hit(rect, axis, lane, pos) {
            Some(i) if alt => {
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

    if editable && response.secondary_clicked() {
        let index = pointer.and_then(|p| hit(rect, axis, lane, p));
        ui.data_mut(|d| match index {
            Some(i) => d.insert_temp(menu_key, i),
            None => d.remove::<usize>(menu_key),
        });
    }
    let mut changed = false;
    if let Some(index) = ui.data(|d| d.get_temp::<usize>(menu_key)).filter(|i| *i < lane.points.len()) {
        egui::Popup::context_menu(&response).show(|ui| {
            if index > 0 {
                ui.label(egui::RichText::new("From previous point").size(10.0).color(theme::TEXT_DIM));
                for shape in AutomationShape::ALL {
                    if ui.selectable_label(lane.points[index].shape == shape, shape.label()).clicked() {
                        lane.points[index].shape = shape;
                        changed = true;
                        ui.close();
                    }
                }
                if lane.points[index].tension != 0.0 && ui.button("Reset Curve").clicked() {
                    lane.points[index].tension = 0.0;
                    changed = true;
                    ui.close();
                }
                ui.separator();
            }
            if ui.button("Delete Point").clicked() {
                lane.points.remove(index);
                changed = true;
                ui.close();
            }
        });
    }
    if changed {
        response.mark_changed();
    }

    painter.rect_filled(rect, 0.0, theme::LANE);
    super::axis::draw_grid(&painter, rect, axis, bars);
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
        let active = match drag {
            Some(LaneDrag::Tension { index, .. }) => Some(index),
            _ if alt => pointer.filter(|p| hit(rect, axis, lane, *p).is_none()).and_then(|p| segment_at(lane, axis.beat(p.x))),
            _ => None,
        };
        let mut pts: Vec<Pos2> = Vec::with_capacity(rect.width() as usize + lane.points.len() * 2);
        let first = point_pos(rect, axis, &lane.points[0]);
        pts.push(pos2(rect.left().min(first.x), first.y));
        pts.push(first);
        for index in 1..lane.points.len() {
            sample(rect, axis, lane, index, &mut pts);
        }
        let last = point_pos(rect, axis, lane.points.last().unwrap());
        pts.push(last);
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
        if let Some(index) = active {
            let mut seg = Vec::new();
            sample(rect, axis, lane, index, &mut seg);
            painter.add(Shape::line(seg, Stroke::new(2.0, theme::TEXT)));
            ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
            let p = lane.points[index];
            if p.shape.periodic()
                && let Some(pos) = pointer
            {
                let text = format!("{} × {}", p.cycles(), p.shape.label());
                painter.text(pos + egui::vec2(10.0, -6.0), Align2::LEFT_BOTTOM, text, FontId::proportional(10.5), theme::TEXT);
            }
        }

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
