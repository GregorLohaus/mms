use eframe::egui::{self, Align2, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2};

use super::theme;
use crate::keymap::{self, Action, Scope};

pub const BAR_H: f32 = 24.0;
const ROW_H: f32 = 22.0;
const PAD: f32 = 10.0;

struct Placed {
    action: Action,
    cap: Rect,
    label: Pos2,
}

fn cap_text(action: Action) -> String {
    let spec = keymap::spec(action);
    if keymap::capturing() == Some(action) {
        return if spec.gesture.is_some() { "Hold modifiers…".into() } else { "Press keys…".into() };
    }
    let t = keymap::text(action);
    if t.is_empty() { "Unbound".into() } else { t }
}

fn measure(ui: &Ui, text: String, font: FontId) -> f32 {
    ui.painter().layout_no_wrap(text, font, theme::TEXT).size().x
}

fn title_width(ui: &Ui, scope: Scope) -> f32 {
    measure(ui, scope.label().to_uppercase(), FontId::proportional(9.5))
}

fn layout(ui: &Ui, scope: Scope, rect: Rect) -> (Vec<Placed>, f32) {
    let start = rect.left() + PAD + title_width(ui, scope) + 12.0;
    let right = rect.right() - PAD;
    let (mut x, mut row) = (start, 0usize);
    let mut placed = Vec::new();
    for spec in keymap::specs().iter().filter(|s| s.scopes.contains(&scope)) {
        let cap_w = measure(ui, cap_text(spec.action), FontId::monospace(10.0)) + 10.0;
        let label_w = measure(ui, spec.label.to_string(), FontId::proportional(10.5));
        let width = cap_w + 5.0 + label_w;
        if x > start && x + width > right {
            row += 1;
            x = start;
        }
        let y = rect.top() + 1.0 + row as f32 * ROW_H + ROW_H * 0.5;
        placed.push(Placed { action: spec.action, cap: Rect::from_min_size(pos2(x, y - 8.0), vec2(cap_w, 16.0)), label: pos2(x + cap_w + 5.0, y) });
        x += width + 14.0;
    }
    (placed, (row + 1) as f32 * ROW_H + 2.0)
}

pub fn height(ui: &Ui, scope: Scope, width: f32) -> f32 {
    layout(ui, scope, Rect::from_min_size(Pos2::ZERO, vec2(width, 0.0))).1.max(BAR_H)
}

pub fn split(ui: &Ui, rect: Rect, scope: Scope) -> (Rect, Option<Rect>) {
    if !keymap::hints() {
        return (rect, None);
    }
    let top = rect.bottom() - height(ui, scope, rect.width());
    (Rect::from_min_max(rect.min, pos2(rect.right(), top)), Some(Rect::from_min_max(pos2(rect.left(), top), rect.max)))
}

pub fn keycap(ui: &mut Ui, action: Action) -> egui::Response {
    let spec = keymap::spec(action);
    let capturing = keymap::capturing() == Some(action);
    let text = cap_text(action);
    let galley = ui.painter().layout_no_wrap(text, FontId::monospace(10.0), theme::TEXT);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 10.0, 16.0), Sense::click());
    let hovered = response.hovered();
    let (fill, stroke, ink) = if capturing {
        (theme::ACCENT.gamma_multiply(0.18), theme::ACCENT, theme::ACCENT)
    } else if hovered {
        (theme::ROW_SELECTED, theme::ACCENT.gamma_multiply(0.7), theme::TEXT)
    } else {
        (theme::HEADER, theme::BORDER, theme::TEXT.gamma_multiply(0.9))
    };
    let painter = ui.painter();
    painter.rect(rect, 3.0, fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
    painter.galley(pos2(rect.center().x - galley.size().x * 0.5, rect.center().y - galley.size().y * 0.5), galley, ink);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() {
        if capturing {
            keymap::cancel_capture();
        } else {
            keymap::begin_capture(action);
        }
    }
    response.context_menu(|ui| {
        if ui.button("Reset to Default").clicked() {
            keymap::reset(Some(action));
            ui.close();
        }
    });
    let all = keymap::bindings(action);
    let mut tip = format!("{} · click to change · right-click to reset", spec.label);
    if all.len() > 1 {
        let rest: Vec<String> = all[1..].iter().map(|b| keymap::describe(b, spec.gesture)).collect();
        tip.push_str(&format!("\nAlso {}", rest.join(", ")));
    }
    if capturing {
        tip = if spec.gesture.is_some() {
            "Hold the modifiers to use, then release · Backspace for none · Esc to cancel".into()
        } else {
            "Press the new shortcut · Esc to cancel".into()
        };
    }
    response.on_hover_text(tip)
}

pub fn bar(ui: &mut Ui, rect: Rect, scope: Scope) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::PANEL_DARK);
    painter.line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0, theme::SEPARATOR));
    painter.text(
        pos2(rect.left() + PAD, rect.top() + 1.0 + ROW_H * 0.5),
        Align2::LEFT_CENTER,
        scope.label().to_uppercase(),
        FontId::proportional(9.5),
        theme::TEXT_DIM.gamma_multiply(0.7),
    );
    let (placed, _) = layout(ui, scope, rect);
    for item in placed {
        let mut child = ui.new_child(UiBuilder::new().id_salt(("hint", scope, keymap::spec(item.action).id)).max_rect(item.cap));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        keycap(&mut child, item.action);
        painter.text(item.label, Align2::LEFT_CENTER, keymap::spec(item.action).label, FontId::proportional(10.5), theme::TEXT_DIM);
    }
}
