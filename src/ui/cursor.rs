use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use eframe::egui::{
    self, Color32, CursorIcon, LayerId, Order, Painter, Pos2, Shape, Stroke, Vec2, pos2, vec2,
};

const FILL: Color32 = Color32::WHITE;
const OUTLINE: Color32 = Color32::BLACK;
const LOOP: Color32 = super::theme::CLIP_LOOP;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Trim {
    pub right: bool,
    pub looping: bool,
}

fn trim_id() -> egui::Id {
    egui::Id::new("mms_trim_cursor")
}

pub fn trim(ctx: &egui::Context, right: bool, looping: bool) {
    ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
    ctx.data_mut(|d| d.insert_temp(trim_id(), Some(Trim { right, looping })));
}

fn stroked(painter: &Painter, points: Vec<Pos2>, closed: bool) {
    for (width, color) in [(3.5_f32, OUTLINE), (1.6_f32, FILL)] {
        if closed {
            painter.add(Shape::closed_line(points.clone(), Stroke::new(width, color)));
        } else {
            painter.add(Shape::line(points.clone(), Stroke::new(width, color)));
        }
    }
}

fn bracket(painter: &Painter, at: Pos2, shape: Trim) {
    let dir = if shape.right { -1.0 } else { 1.0 };
    let foot = 5.0 * dir;
    stroked(
        painter,
        vec![at + vec2(foot, -10.0), at + vec2(0.0, -10.0), at + vec2(0.0, 10.0), at + vec2(foot, 10.0)],
        false,
    );
    if shape.looping {
        let center = at + vec2(-dir * 9.0, -13.0);
        let r = 4.0;
        let arc: Vec<Pos2> = (0..=14)
            .map(|i| {
                let a = -PI * 0.15 + i as f32 / 14.0 * PI * 1.55;
                center + vec2(a.cos(), a.sin()) * r
            })
            .collect();
        let end = *arc.last().unwrap();
        for (width, color) in [(3.2_f32, OUTLINE), (1.6_f32, LOOP)] {
            painter.add(Shape::line(arc.clone(), Stroke::new(width, color)));
        }
        let tangent = (end - arc[arc.len() - 2]).normalized();
        let normal = vec2(-tangent.y, tangent.x);
        let head = vec![end + tangent * 3.0, end - normal * 2.6, end + normal * 2.6];
        painter.add(Shape::convex_polygon(head, LOOP, Stroke::new(0.8_f32, OUTLINE)));
    }
}

fn rotated(points: &[Vec2], angle: f32, at: Pos2) -> Vec<Pos2> {
    let rot = egui::emath::Rot2::from_angle(angle);
    points.iter().map(|p| at + rot * *p).collect()
}

fn double_arrow(painter: &Painter, at: Pos2, angle: f32) {
    let head = [vec2(-8.5, 0.0), vec2(-4.0, -4.5), vec2(-4.0, 4.5)];
    let shaft = [vec2(-4.5, -0.8), vec2(4.5, -0.8), vec2(4.5, 0.8), vec2(-4.5, 0.8)];
    let outline: Vec<Vec2> = vec![
        vec2(-9.5, 0.0),
        vec2(-3.6, -5.6),
        vec2(-3.6, -1.4),
        vec2(3.6, -1.4),
        vec2(3.6, -5.6),
        vec2(9.5, 0.0),
        vec2(3.6, 5.6),
        vec2(3.6, 1.4),
        vec2(-3.6, 1.4),
        vec2(-3.6, 5.6),
    ];
    painter.add(Shape::closed_line(rotated(&outline, angle, at), Stroke::new(1.6_f32, OUTLINE)));
    for part in [&head[..], &shaft[..]] {
        painter.add(Shape::convex_polygon(rotated(part, angle, at), FILL, Stroke::NONE));
    }
    let other: Vec<Vec2> = head.iter().map(|p| vec2(-p.x, p.y)).collect();
    painter.add(Shape::convex_polygon(rotated(&other, angle, at), FILL, Stroke::NONE));
}

fn single_arrow(painter: &Painter, at: Pos2, angle: f32) {
    let points = [
        vec2(-7.0, -1.5),
        vec2(2.0, -1.5),
        vec2(2.0, -6.0),
        vec2(8.0, 0.0),
        vec2(2.0, 6.0),
        vec2(2.0, 1.5),
        vec2(-7.0, 1.5),
    ];
    painter.add(Shape::closed_line(rotated(&points, angle, at), Stroke::new(2.5_f32, OUTLINE)));
    painter.add(Shape::convex_polygon(rotated(&points[1..6], angle, at), FILL, Stroke::NONE));
    painter.add(Shape::convex_polygon(
        rotated(&[points[0], points[1], points[5], points[6]], angle, at),
        FILL,
        Stroke::NONE,
    ));
}

fn arrow(painter: &Painter, at: Pos2) {
    let tip = at;
    let outline = vec![
        tip,
        tip + vec2(0.0, 16.0),
        tip + vec2(4.0, 12.5),
        tip + vec2(7.0, 18.5),
        tip + vec2(9.5, 17.5),
        tip + vec2(6.5, 11.5),
        tip + vec2(11.5, 11.5),
    ];
    painter.add(Shape::convex_polygon(
        vec![tip, tip + vec2(0.0, 16.0), tip + vec2(4.0, 12.5), tip + vec2(11.5, 11.5)],
        FILL,
        Stroke::NONE,
    ));
    painter.add(Shape::convex_polygon(
        vec![tip + vec2(4.0, 12.5), tip + vec2(7.0, 18.5), tip + vec2(9.5, 17.5), tip + vec2(6.5, 11.5)],
        FILL,
        Stroke::NONE,
    ));
    painter.add(Shape::closed_line(outline, Stroke::new(1.0_f32, OUTLINE)));
}

fn hand(painter: &Painter, at: Pos2, closed: bool) {
    let palm = egui::Rect::from_center_size(at + vec2(0.0, 3.0), vec2(12.0, 9.0));
    painter.rect(palm, 3.0, FILL, Stroke::new(1.0_f32, OUTLINE), egui::StrokeKind::Outside);
    let fingers = if closed { 2.5 } else { 6.0 };
    for i in 0..4 {
        let x = palm.left() + 1.5 + i as f32 * 3.0;
        let r = egui::Rect::from_min_max(pos2(x, palm.top() - fingers), pos2(x + 2.4, palm.top() + 2.0));
        painter.rect(r, 1.2, FILL, Stroke::new(1.0_f32, OUTLINE), egui::StrokeKind::Outside);
    }
    painter.rect_filled(
        egui::Rect::from_min_max(pos2(palm.left() + 0.5, palm.top() - 0.5), pos2(palm.right() - 0.5, palm.top() + 2.5)),
        0.0,
        FILL,
    );
}

fn text_beam(painter: &Painter, at: Pos2) {
    for (width, color) in [(3.0_f32, OUTLINE), (1.2_f32, FILL)] {
        let s = Stroke::new(width, color);
        painter.line_segment([at + vec2(0.0, -8.0), at + vec2(0.0, 8.0)], s);
        painter.line_segment([at + vec2(-3.5, -8.0), at + vec2(3.5, -8.0)], s);
        painter.line_segment([at + vec2(-3.5, 8.0), at + vec2(3.5, 8.0)], s);
    }
}

fn crosshair(painter: &Painter, at: Pos2) {
    for (width, color) in [(3.0_f32, OUTLINE), (1.2_f32, FILL)] {
        let s = Stroke::new(width, color);
        painter.line_segment([at + vec2(-8.0, 0.0), at + vec2(8.0, 0.0)], s);
        painter.line_segment([at + vec2(0.0, -8.0), at + vec2(0.0, 8.0)], s);
    }
}

fn tool_shape(painter: &Painter, points: &[Vec2], at: Pos2, fill: Color32) {
    let pts: Vec<Pos2> = points.iter().map(|p| at + *p).collect();
    painter.add(Shape::convex_polygon(pts.clone(), fill, Stroke::NONE));
    painter.add(Shape::closed_line(pts, Stroke::new(1.0_f32, OUTLINE)));
}

fn pen(painter: &Painter, at: Pos2) {
    tool_shape(painter, &[vec2(0.0, 0.0), vec2(2.0, -6.0), vec2(5.0, -3.0)], at, FILL);
    tool_shape(painter, &[vec2(2.0, -6.0), vec2(11.0, -15.0), vec2(14.0, -12.0), vec2(5.0, -3.0)], at, FILL);
    tool_shape(painter, &[vec2(11.0, -15.0), vec2(13.0, -17.0), vec2(16.0, -14.0), vec2(14.0, -12.0)], at, super::theme::ACCENT);
}

fn eraser(painter: &Painter, at: Pos2) {
    tool_shape(painter, &[vec2(0.0, 0.0), vec2(6.0, -6.0), vec2(11.0, -1.0), vec2(5.0, 5.0)], at, Color32::from_rgb(204, 102, 102));
    tool_shape(painter, &[vec2(6.0, -6.0), vec2(12.0, -12.0), vec2(17.0, -7.0), vec2(11.0, -1.0)], at, FILL);
}

fn knife(painter: &Painter, at: Pos2) {
    for (width, color) in [(3.0_f32, OUTLINE), (1.2_f32, FILL)] {
        painter.line_segment([at + vec2(0.0, -9.0), at + vec2(0.0, 9.0)], Stroke::new(width, color));
    }
    tool_shape(painter, &[vec2(2.0, -12.0), vec2(9.0, -19.0), vec2(11.0, -17.0), vec2(4.0, -10.0)], at, FILL);
    tool_shape(painter, &[vec2(9.0, -19.0), vec2(13.0, -23.0), vec2(15.0, -21.0), vec2(11.0, -17.0)], at, Color32::from_gray(90));
}

fn not_allowed(painter: &Painter, at: Pos2) {
    painter.circle_stroke(at, 7.0, Stroke::new(3.5_f32, OUTLINE));
    painter.circle_stroke(at, 7.0, Stroke::new(2.0_f32, FILL));
    painter.line_segment([at + vec2(-5.0, -5.0), at + vec2(5.0, 5.0)], Stroke::new(3.5_f32, OUTLINE));
    painter.line_segment([at + vec2(-5.0, -5.0), at + vec2(5.0, 5.0)], Stroke::new(2.0_f32, FILL));
}

pub fn paint(ctx: &egui::Context) {
    let icon = ctx.output(|o| o.cursor_icon);
    let Some(at) = ctx.input(|i| i.pointer.latest_pos()) else {
        return;
    };
    if !ctx.input(|i| i.pointer.has_pointer()) {
        return;
    }
    let trim_shape = ctx.data_mut(|d| d.remove_temp::<Option<Trim>>(trim_id())).flatten();
    ctx.set_cursor_icon(CursorIcon::None);
    let painter = ctx.layer_painter(LayerId::new(Order::Debug, egui::Id::new("mms_cursor")));
    let at = pos2(at.x.round() + 0.5, at.y.round() + 0.5);
    if let Some(shape) = trim_shape
        && icon == CursorIcon::ResizeHorizontal
    {
        bracket(&painter, at, shape);
        return;
    }
    match icon {
        CursorIcon::None => {}
        CursorIcon::ResizeHorizontal | CursorIcon::ResizeColumn => double_arrow(&painter, at, 0.0),
        CursorIcon::ResizeVertical | CursorIcon::ResizeRow => double_arrow(&painter, at, FRAC_PI_2),
        CursorIcon::ResizeNeSw => double_arrow(&painter, at, -FRAC_PI_4),
        CursorIcon::ResizeNwSe => double_arrow(&painter, at, FRAC_PI_4),
        CursorIcon::ResizeEast => single_arrow(&painter, at, 0.0),
        CursorIcon::ResizeSouth => single_arrow(&painter, at, FRAC_PI_2),
        CursorIcon::ResizeWest => single_arrow(&painter, at, PI),
        CursorIcon::ResizeNorth => single_arrow(&painter, at, -FRAC_PI_2),
        CursorIcon::ResizeNorthEast => single_arrow(&painter, at, -FRAC_PI_4),
        CursorIcon::ResizeSouthEast => single_arrow(&painter, at, FRAC_PI_4),
        CursorIcon::ResizeSouthWest => single_arrow(&painter, at, 3.0 * FRAC_PI_4),
        CursorIcon::ResizeNorthWest => single_arrow(&painter, at, -3.0 * FRAC_PI_4),
        CursorIcon::Move | CursorIcon::AllScroll => {
            double_arrow(&painter, at, 0.0);
            double_arrow(&painter, at, FRAC_PI_2);
        }
        CursorIcon::Grab => hand(&painter, at, false),
        CursorIcon::Grabbing => hand(&painter, at, true),
        CursorIcon::Text | CursorIcon::VerticalText => text_beam(&painter, at),
        CursorIcon::Crosshair => crosshair(&painter, at),
        CursorIcon::Cell => knife(&painter, at),
        CursorIcon::Alias => pen(&painter, at),
        CursorIcon::NoDrop => eraser(&painter, at),
        CursorIcon::NotAllowed => not_allowed(&painter, at),
        _ => arrow(&painter, at),
    }
}
