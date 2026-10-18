use std::f32::consts::PI;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, Ui,
    pos2, vec2,
};

use super::theme;
use crate::model::Param;

fn arc_points(center: Pos2, radius: f32, from: f32, to: f32) -> Vec<Pos2> {
    let steps = (((to - from).abs() / (PI / 32.0)).ceil() as usize).max(2);
    (0..=steps)
        .map(|i| {
            let a = from + (to - from) * i as f32 / steps as f32;
            center + radius * vec2(a.cos(), a.sin())
        })
        .collect()
}

fn drag_value(ui: &Ui, response: &Response, value: &mut f32, default: f32, pixels: f32) -> bool {
    let mut changed = false;
    if response.double_clicked() {
        *value = default;
        changed = true;
    } else if response.dragged() {
        let fine = ui.input(|i| i.modifiers.shift);
        let speed = if fine { 0.1 } else { 1.0 } / pixels;
        let delta = response.drag_delta();
        let new = (*value + (delta.x - delta.y) * speed).clamp(0.0, 1.0);
        if new != *value {
            *value = new;
            changed = true;
        }
    }
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
    }
    changed
}

pub fn knob(ui: &mut Ui, param: &mut Param, automated: Option<f32>, color: Color32) -> Response {
    let size = 34.0;
    let (rect, mut response) =
        ui.allocate_exact_size(vec2(size + 22.0, size + 30.0), Sense::click_and_drag());
    if drag_value(ui, &response, &mut param.value, param.default, 180.0) {
        response.mark_changed();
    }
    let painter = ui.painter_at(rect.expand(2.0));
    let center = pos2(rect.center().x, rect.top() + 2.0 + size / 2.0);
    let radius = size / 2.0 - 2.0;
    let start = 0.75 * PI;
    let sweep = 1.5 * PI;
    let angle = |v: f32| start + sweep * v;
    painter.circle_filled(center, radius - 4.0, theme::HEADER);
    painter.add(Shape::line(
        arc_points(center, radius, start, start + sweep),
        Stroke::new(3.0, theme::GRID_BEAT),
    ));
    let bipolar = param.min < 0.0 && param.max > 0.0;
    let origin = if bipolar { -param.min / (param.max - param.min) } else { 0.0 };
    let shown = automated.unwrap_or(param.value);
    let (a, b) = if shown >= origin { (origin, shown) } else { (shown, origin) };
    if b - a > 0.001 {
        painter.add(Shape::line(
            arc_points(center, radius, angle(a), angle(b)),
            Stroke::new(3.0, color),
        ));
    }
    let tip = center + (radius - 6.0) * vec2(angle(shown).cos(), angle(shown).sin());
    painter.line_segment([center, tip], Stroke::new(2.0, theme::TEXT));
    if automated.is_some() {
        let base = center + (radius + 3.0) * vec2(angle(param.value).cos(), angle(param.value).sin());
        painter.circle_filled(base, 2.0, theme::TEXT_DIM);
        painter.circle_stroke(center, radius - 4.0, Stroke::new(1.0, color));
    }
    let active = response.hovered() || response.dragged();
    let label = if active {
        param.format(shown)
    } else {
        param.name.clone()
    };
    painter.text(
        pos2(rect.center().x, rect.bottom() - 14.0),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(10.5),
        if active { theme::TEXT } else { theme::TEXT_DIM },
    );
    response
}

pub fn fader(ui: &mut Ui, param: &mut Param, automated: Option<f32>, height: f32) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(26.0, height), Sense::click_and_drag());
    if drag_value(ui, &response, &mut param.value, param.default, height) {
        response.mark_changed();
    }
    let painter = ui.painter_at(rect);
    let track = Rect::from_center_size(rect.center(), vec2(4.0, rect.height() - 12.0));
    painter.rect_filled(track, 2.0, theme::PANEL_DARK);
    let shown = automated.unwrap_or(param.value);
    let y = track.bottom() - shown * track.height();
    painter.rect_filled(
        Rect::from_min_max(pos2(track.left(), y), track.right_bottom()),
        2.0,
        theme::ACCENT.gamma_multiply(0.7),
    );
    let zero = track.bottom() - param.default * track.height();
    painter.line_segment(
        [pos2(rect.left() + 2.0, zero), pos2(rect.left() + 7.0, zero)],
        Stroke::new(1.0, theme::TEXT_DIM),
    );
    let handle = Rect::from_center_size(pos2(rect.center().x, y), vec2(22.0, 10.0));
    painter.rect_filled(handle, 2.0, theme::TEXT);
    painter.line_segment(
        [handle.left_center(), handle.right_center()],
        Stroke::new(1.0, theme::PANEL_DARK),
    );
    response.on_hover_text(param.format(shown))
}

pub fn meter_level(peak: f32) -> f32 {
    if peak <= 1e-4 {
        return 0.0;
    }
    ((20.0 * peak.log10() + 60.0) / 66.0).clamp(0.0, 1.0)
}

pub fn paint_meter(painter: &egui::Painter, rect: Rect, peak: [f32; 2]) {
    painter.rect_filled(rect, 1.0, theme::PANEL_DARK);
    let gap = 1.0;
    let w = (rect.width() - gap) / 2.0;
    for (ch, level) in peak.iter().enumerate() {
        let x = rect.left() + ch as f32 * (w + gap);
        let h = meter_level(*level) * rect.height();
        if h <= 0.0 {
            continue;
        }
        let color = if *level >= 1.0 {
            theme::ARM
        } else if *level >= 0.5 {
            theme::MUTE
        } else {
            theme::LIVE
        };
        painter.rect_filled(
            Rect::from_min_max(pos2(x, rect.bottom() - h), pos2(x + w, rect.bottom())),
            0.0,
            color,
        );
    }
}

pub fn chip(ui: &mut Ui, on: &mut bool, label: &str, color: Color32) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(18.0, 16.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let fill = if *on {
        color
    } else if response.hovered() {
        theme::GRID_BAR
    } else {
        theme::PANEL_DARK
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 2.0, fill);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(10.0),
        if *on {
            theme::contrast_text(color)
        } else {
            theme::TEXT_DIM
        },
    );
    response
}

pub fn section_label(ui: &mut Ui, text: &str) {
    ui.label(
        egui::RichText::new(text.to_uppercase())
            .size(10.0)
            .color(theme::TEXT_DIM)
            .strong(),
    );
}
