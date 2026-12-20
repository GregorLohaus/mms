use eframe::egui::{self, Align2, FontId, Pos2, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};

use super::theme;
use crate::keymap::{self, Action, Scope};

pub const BAR_H: f32 = ROW_H + 1.0;
const ROW_H: f32 = theme::ROW_H;
const PAD: f32 = 9.0;
/// The space either side of a key's text, inside its cell.
const KEY_PAD: f32 = 8.0;

/// A shortcut's cell in the bar: its key, then its label, then the line closing the cell.
struct Placed {
    action: Action,
    cap: Rect,
    label: Pos2,
    right: f32,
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
    ui.painter().layout_no_wrap(text, font, theme::text()).size().x
}

/// The width of the column the bar's title sits in, at its left.
fn title_width(ui: &Ui, scope: Scope) -> f32 {
    measure(ui, scope.label().to_uppercase(), FontId::proportional(9.5)) + PAD * 2.0
}

const MORE_W: f32 = 76.0;

fn place(ui: &Ui, scope: Scope, rect: Rect, max_rows: usize, reserve: f32) -> (Vec<Placed>, usize, Vec<Action>) {
    let start = rect.left() + title_width(ui, scope);
    let (mut x, mut row) = (start, 0usize);
    let mut placed = Vec::new();
    let mut hidden = Vec::new();
    for spec in keymap::specs().iter().filter(|s| s.scopes.contains(&scope) && s.works()) {
        if !hidden.is_empty() {
            hidden.push(spec.action);
            continue;
        }
        let cap_w = measure(ui, cap_text(spec.action), FontId::monospace(10.0)) + KEY_PAD * 2.0;
        let label_w = measure(ui, spec.label.to_string(), FontId::proportional(10.5));
        let width = cap_w + label_w + PAD * 2.0;
        let right = rect.right() - if row + 1 == max_rows { reserve } else { 0.0 };
        if x > start && x + width > right {
            if row + 1 >= max_rows {
                hidden.push(spec.action);
                continue;
            }
            row += 1;
            x = start;
        }
        let top = rect.top() + 1.0 + row as f32 * ROW_H;
        placed.push(Placed {
            action: spec.action,
            cap: Rect::from_min_size(pos2(x, top), vec2(cap_w, ROW_H)),
            label: pos2(x + cap_w + PAD, top + ROW_H * 0.5),
            right: x + width,
        });
        x += width;
    }
    (placed, row + 1, hidden)
}

fn layout(ui: &Ui, scope: Scope, rect: Rect, max_rows: usize) -> (Vec<Placed>, usize, Vec<Action>) {
    let first = place(ui, scope, rect, max_rows, 0.0);
    if first.2.is_empty() { first } else { place(ui, scope, rect, max_rows, MORE_W) }
}

pub fn height(ui: &Ui, scope: Scope, width: f32, max_rows: usize) -> f32 {
    let rows = layout(ui, scope, Rect::from_min_size(Pos2::ZERO, vec2(width, 0.0)), max_rows.max(1)).1;
    (rows as f32 * ROW_H + 1.0).max(BAR_H)
}

pub fn split(ui: &Ui, rect: Rect, scope: Scope) -> (Rect, Option<Rect>) {
    if !keymap::hints() {
        return (rect, None);
    }
    let max_rows = ((rect.height() * 0.2) / ROW_H).floor().clamp(1.0, 3.0) as usize;
    let top = rect.bottom() - height(ui, scope, rect.width(), max_rows);
    (Rect::from_min_max(rect.min, pos2(rect.right(), top)), Some(Rect::from_min_max(pos2(rect.left(), top), rect.max)))
}

/// A shortcut's key as a cell of its own, the height of the row it sits in: click to change it,
/// right-click to reset it.
pub fn keycap(ui: &mut Ui, action: Action) -> egui::Response {
    let spec = keymap::spec(action);
    let capturing = keymap::capturing() == Some(action);
    let text = cap_text(action);
    let galley = ui.painter().layout_no_wrap(text, FontId::monospace(10.0), theme::text());
    let height = ui.available_height().clamp(16.0, ROW_H);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + KEY_PAD * 2.0, height), Sense::click());
    let hovered = response.hovered();
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, capturing, format!("Change {}'s shortcut", spec.label)));
    let (fill, ink) = if capturing {
        (theme::accent().gamma_multiply(0.18), theme::accent())
    } else if hovered {
        (theme::row_selected(), theme::text())
    } else {
        (theme::header(), theme::text().gamma_multiply(0.9))
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, fill);
    if capturing {
        painter.rect_filled(Rect::from_min_max(pos2(rect.left(), rect.bottom() - 2.0), rect.right_bottom()), 0.0, theme::accent());
    }
    painter.vline(rect.right() - 0.5, rect.y_range(), Stroke::new(1.0_f32, theme::separator()));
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
        if crate::ui::widgets::menu_item(ui, "Reset to Default").clicked() {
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

/// The shortcuts of `scope` along the bottom of a panel, as a table: the scope's name in a column
/// at the left, then a cell per shortcut, its key and what it does, in as many rows as fit.
pub fn bar(ui: &mut Ui, rect: Rect, scope: Scope) {
    let painter = ui.painter_at(rect);
    let line = Stroke::new(1.0_f32, theme::separator());
    painter.rect_filled(rect, 0.0, theme::panel_dark());
    painter.hline(rect.x_range(), rect.top() + 0.5, line);
    let title_right = rect.left() + title_width(ui, scope);
    painter.text(
        pos2(rect.left() + PAD, rect.top() + 1.0 + ROW_H * 0.5),
        Align2::LEFT_CENTER,
        scope.label().to_uppercase(),
        FontId::proportional(9.5),
        theme::text_dim().gamma_multiply(0.7),
    );
    let max_rows = (((rect.height() - 1.0) / ROW_H).round() as usize).max(1);
    let (placed, rows, hidden) = layout(ui, scope, rect, max_rows);
    for row in 1..rows {
        painter.hline(title_right..=rect.right(), rect.top() + 1.0 + row as f32 * ROW_H - 0.5, line);
    }
    painter.vline(title_right - 0.5, rect.top()..=rect.bottom(), line);
    if !hidden.is_empty() {
        let top = rect.top() + 1.0 + (rows - 1) as f32 * ROW_H;
        let more = Rect::from_min_max(pos2(rect.right() - MORE_W, top), pos2(rect.right(), top + ROW_H));
        let response = ui.interact(more, ui.id().with(("hints_more", scope)), Sense::hover());
        if response.hovered() {
            painter.rect_filled(more, 0.0, theme::hover().gamma_multiply(0.6));
        }
        painter.vline(more.left() + 0.5, more.y_range(), line);
        painter.text(more.center(), Align2::CENTER_CENTER, format!("+{} more", hidden.len()), FontId::proportional(10.5), if response.hovered() { theme::text() } else { theme::text_dim() });
        let list: Vec<String> = hidden.iter().map(|a| format!("{}   {}", keymap::text(*a), keymap::spec(*a).label)).collect();
        response.on_hover_text(format!("{}\n\nAll shortcuts are listed and editable in Settings", list.join("\n")));
    }
    for item in placed {
        let mut child = ui.new_child(UiBuilder::new().id_salt(("hint", scope, keymap::spec(item.action).id)).max_rect(item.cap));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        keycap(&mut child, item.action);
        painter.text(item.label, Align2::LEFT_CENTER, keymap::spec(item.action).label, FontId::proportional(10.5), theme::text_dim());
        painter.vline(item.right - 0.5, item.cap.y_range(), line);
    }
}
