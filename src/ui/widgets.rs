use std::f32::consts::PI;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, Ui,
    pos2, vec2,
};

use super::theme;
use crate::model::Param;
use crate::model::division::{self, Feel, Value};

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
        let fine = crate::keymap::active(ui, crate::keymap::Action::Fine);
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

/// A knob for `param`, showing `automated` (where automation and modulators have it) when given,
/// and each modulator's reach from its value as an arc outside it in the modulator's colour. It
/// leaves the value alone when not `editable`, for clicks and drags that go elsewhere.
pub fn knob_labeled(ui: &mut Ui, param: &mut Param, automated: Option<f32>, color: Color32, name: &str, mods: &[(f32, Color32)], editable: bool) -> Response {
    let size = 34.0;
    let (rect, mut response) =
        ui.allocate_exact_size(vec2(size + 22.0, size + 30.0), Sense::click_and_drag());
    if editable && drag_value(ui, &response, &mut param.value, param.default, 180.0) {
        response.mark_changed();
    }
    let painter = ui.painter_at(rect.expand(2.0));
    let center = pos2(rect.center().x, rect.top() + 2.0 + size / 2.0);
    let radius = size / 2.0 - 2.0;
    let start = 0.75 * PI;
    let sweep = 1.5 * PI;
    let angle = |v: f32| start + sweep * v;
    painter.circle_filled(center, radius - 4.0, theme::header());
    painter.add(Shape::line(
        arc_points(center, radius, start, start + sweep),
        Stroke::new(3.0_f32, theme::grid_beat()),
    ));
    let bipolar = param.min < 0.0 && param.max > 0.0;
    let origin = if bipolar { -param.min / (param.max - param.min) } else { 0.0 };
    let shown = automated.unwrap_or(param.value);
    let (a, b) = if shown >= origin { (origin, shown) } else { (shown, origin) };
    if b - a > 0.001 {
        painter.add(Shape::line(
            arc_points(center, radius, angle(a), angle(b)),
            Stroke::new(3.0_f32, color),
        ));
    }
    for (ring, (amount, tint)) in mods.iter().enumerate() {
        let to = (param.value + amount).clamp(0.0, 1.0);
        let (a, b) = if to >= param.value { (param.value, to) } else { (to, param.value) };
        if b - a > 0.001 {
            painter.add(Shape::line(arc_points(center, radius + 3.5 + ring as f32 * 2.5, angle(a), angle(b)), Stroke::new(1.5_f32, *tint)));
        }
    }
    let tip = center + (radius - 6.0) * vec2(angle(shown).cos(), angle(shown).sin());
    painter.line_segment([center, tip], Stroke::new(2.0_f32, theme::text()));
    if automated.is_some() {
        let base = center + (radius + 3.0) * vec2(angle(param.value).cos(), angle(param.value).sin());
        painter.circle_filled(base, 2.0, theme::text_dim());
        painter.circle_stroke(center, radius - 4.0, Stroke::new(1.0_f32, color));
    }
    let active = response.hovered() || response.dragged();
    let label = if active {
        param.format(shown)
    } else {
        name.to_string()
    };
    painter.text(
        pos2(rect.center().x, rect.bottom() - 14.0),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(10.5),
        if active { theme::text() } else { theme::text_dim() },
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
    painter.rect_filled(track, 0.0, theme::panel_dark());
    let shown = automated.unwrap_or(param.value);
    let y = track.bottom() - shown * track.height();
    painter.rect_filled(
        Rect::from_min_max(pos2(track.left(), y), track.right_bottom()),
        2.0,
        theme::accent().gamma_multiply(0.7),
    );
    let zero = track.bottom() - param.default * track.height();
    painter.line_segment(
        [pos2(rect.left() + 2.0, zero), pos2(rect.left() + 7.0, zero)],
        Stroke::new(1.0_f32, theme::text_dim()),
    );
    let handle = Rect::from_center_size(pos2(rect.center().x, y), vec2(22.0, 10.0));
    painter.rect_filled(handle, 0.0, theme::text());
    painter.line_segment(
        [handle.left_center(), handle.right_center()],
        Stroke::new(1.0_f32, theme::panel_dark()),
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
    painter.rect_filled(rect, 0.0, theme::panel_dark());
    let gap = 1.0;
    let w = (rect.width() - gap) / 2.0;
    for (ch, level) in peak.iter().enumerate() {
        let x = rect.left() + ch as f32 * (w + gap);
        let h = meter_level(*level) * rect.height();
        if h <= 0.0 {
            continue;
        }
        let color = if *level >= 1.0 {
            theme::arm()
        } else if *level >= 0.5 {
            theme::mute()
        } else {
            theme::live()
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
        theme::grid_bar()
    } else {
        theme::panel_dark()
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, fill);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(10.0),
        if *on {
            theme::contrast_text(color)
        } else {
            theme::text_dim()
        },
    );
    response
}

/// A flat button `height` tall: square, a thin line on its right dividing it from the next, tinted
/// when hovered, and when selected tinted with a line of `accent` along its foot.
fn flat_button(ui: &mut Ui, selected: bool, text: egui::WidgetText, width: f32, height: f32, accent: Color32) -> Response {
    let galley = text.into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Button);
    let size = vec2((galley.size().x + 20.0).max(width), height.max(galley.size().y + 4.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 0.0, theme::selection());
        painter.rect_filled(Rect::from_min_max(pos2(rect.left(), rect.bottom() - 2.0), rect.right_bottom()), 0.0, accent);
    } else if response.hovered() && ui.is_enabled() {
        painter.rect_filled(rect, 0.0, theme::hover().gamma_multiply(0.6));
    }
    let color = match (ui.is_enabled(), selected || response.hovered()) {
        (false, _) => theme::text_dim().gamma_multiply(0.5),
        (true, true) => theme::text(),
        (true, false) => theme::text_dim(),
    };
    painter.galley(rect.center() - galley.size() / 2.0, galley, color);
    // Its line is on the side facing the rest of its run: right-aligned buttons are closed off
    // from the space before them, as left-aligned ones are from the space after.
    let x = if ui.layout().main_dir() == egui::Direction::RightToLeft { rect.left() + 0.5 } else { rect.right() - 0.5 };
    painter.vline(x, rect.y_range(), Stroke::new(1.0_f32, theme::separator()));
    response
}

/// A button in a bar (a tab, a tool, a transport control): the bar's full height. Runs of them go
/// in `bar`.
pub fn bar_button(ui: &mut Ui, selected: bool, text: impl Into<egui::WidgetText>) -> Response {
    let height = ui.available_height();
    flat_button(ui, selected, text.into(), 0.0, height, theme::accent())
}

/// Runs `add` with no space between its widgets, for a run of bar buttons, after a full-height line
/// that opens the run.
pub fn bar<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let x = ui.cursor().left() - 0.5;
        ui.painter().vline(x, ui.max_rect().y_range(), Stroke::new(1.0_f32, theme::separator()));
        add(ui)
    })
    .inner
}

/// Runs `add` with egui's own fields (numbers, pickers, menus) unframed, at the bar's full height
/// and text size, for `bar_cell`s to frame as bar buttons.
pub fn bar_fields<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    bar(ui, |ui| {
        ui.spacing_mut().interact_size.y = ui.available_height();
        ui.style_mut().override_font_id = Some(FontId::proportional(12.0));
        ui.visuals_mut().button_frame = false;
        // Pickers draw a frame of their own whatever `button_frame` says; it goes too.
        let widgets = &mut ui.visuals_mut().widgets;
        for state in [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active, &mut widgets.open] {
            state.weak_bg_fill = Color32::TRANSPARENT;
            state.bg_stroke = Stroke::NONE;
            state.expansion = 0.0;
        }
        add(ui)
    })
}

/// A field in a bar drawn like a bar button: padded, tinted while hovered (behind the field), with
/// a divider on its right.
pub fn bar_cell<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let left = ui.cursor().left();
    let background = ui.painter().add(Shape::Noop);
    ui.add_space(10.0);
    let inner = add(ui);
    ui.add_space(10.0);
    let rect = Rect::from_x_y_ranges(left..=ui.cursor().left(), ui.max_rect().y_range());
    if ui.rect_contains_pointer(rect) {
        ui.painter().set(background, Shape::rect_filled(rect, 0.0, theme::hover().gamma_multiply(0.6)));
    }
    ui.painter().vline(rect.right() - 0.5, rect.y_range(), Stroke::new(1.0_f32, theme::separator()));
    inner
}

/// One of a row of choices, or a switch on its own: a bar button at a row's height.
pub fn segment(ui: &mut Ui, selected: bool, text: impl Into<egui::WidgetText>) -> Response {
    flat_button(ui, selected, text.into(), 0.0, theme::ROW_H, theme::accent())
}

/// A `segment` whose selection is marked in `accent`, for editors with colours of their own.
pub fn segment_in(ui: &mut Ui, selected: bool, text: impl Into<egui::WidgetText>, accent: Color32) -> Response {
    flat_button(ui, selected, text.into(), 0.0, theme::ROW_H, accent)
}

/// A `segment` at least `width` wide, for the columns of a table.
pub fn column_segment(ui: &mut Ui, selected: bool, text: impl Into<egui::WidgetText>, width: f32) -> Response {
    flat_button(ui, selected, text.into(), width, theme::ROW_H, theme::accent())
}

/// A cell of dim text `width` wide, centred, like a table's column heading.
pub fn column_heading(ui: &mut Ui, text: &str, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, theme::ROW_H), Sense::hover());
    let painter = ui.painter();
    painter.text(rect.center(), Align2::CENTER_CENTER, text, egui::TextStyle::Small.resolve(ui.style()), theme::text_dim());
    painter.vline(rect.right() - 0.5, rect.y_range(), Stroke::new(1.0_f32, theme::separator()));
}

/// Picks a length from `values` as a row of segments, then D and T to play it dotted or as a
/// triplet (picking a value keeps how it is played). Returns whether `beats` changed.
pub fn division_segments(ui: &mut Ui, beats: &mut f64, values: &[Value]) -> bool {
    let current = division::split(*beats, values);
    let mut picked = None;
    segments(ui, |ui| {
        for (i, v) in values.iter().enumerate() {
            if segment(ui, current.is_some_and(|c| c.0 == i), v.name.as_str()).clicked() && current.is_none_or(|c| c.0 != i) {
                picked = Some(division::with_value(*beats, values, i));
            }
        }
        for feel in [Feel::Dotted, Feel::Triplet] {
            let on = current.is_some_and(|c| c.1 == feel);
            if segment(ui, on, feel.suffix()).on_hover_text(feel.hint()).clicked() {
                picked = Some(division::with_feel(*beats, values, if on { Feel::Straight } else { feel }));
            }
        }
    });
    let changed = picked.is_some_and(|p| (p - *beats).abs() > 1e-12);
    if let Some(p) = picked {
        *beats = p;
    }
    changed
}

/// Picks a length from `values` in a menu: the values, then Dotted and Triplet, which play the
/// chosen value that way (picking a value keeps how it is played). `marked` shows which `beats` is.
/// Returns whether anything was picked.
pub fn division_menu(ui: &mut Ui, beats: &mut f64, values: &[Value], marked: bool) -> bool {
    let current = division::split(*beats, values).filter(|_| marked);
    let mut picked = false;
    for (i, v) in values.iter().enumerate() {
        if menu_choice(ui, current.is_some_and(|c| c.0 == i), v.name.as_str()).clicked() {
            *beats = division::with_value(*beats, values, i);
            picked = true;
        }
    }
    ui.separator();
    for feel in [Feel::Dotted, Feel::Triplet] {
        let on = current.is_some_and(|c| c.1 == feel);
        if menu_choice(ui, on, feel.label()).on_hover_text(feel.hint()).clicked() {
            *beats = division::with_feel(*beats, values, if on { Feel::Straight } else { feel });
            picked = true;
        }
    }
    picked
}

/// Lays out a row of segments with no space between, wrapping when it runs out of width, in a thin
/// frame.
pub fn segments<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let row = ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        add(ui)
    });
    ui.painter().rect_stroke(row.response.rect, 0.0, Stroke::new(1.0_f32, theme::separator()), egui::StrokeKind::Inside);
    row.inner
}

/// A row of a menu, a dropdown's list or a popup: the menu's full width and one row high, with a
/// thin line under it and a tint when hovered; when `selected`, tinted with an accent bar at its
/// start. Rows sit with no space between, so this sets the menu's spacing so.
fn menu_row(ui: &mut Ui, text: egui::WidgetText, selected: bool, shortcut: Option<&str>) -> Response {
    ui.spacing_mut().item_spacing.y = 0.0;
    let galley = text.into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Button);
    let hint = shortcut.map(|s| ui.painter().layout_no_wrap(s.to_string(), egui::TextStyle::Small.resolve(ui.style()), theme::text_dim()));
    let width = galley.size().x + 24.0 + hint.as_ref().map_or(0.0, |h| h.size().x + 24.0);
    let (rect, response) = ui.allocate_at_least(vec2(width, theme::ROW_H), Sense::click());
    let painter = ui.painter();
    let enabled = ui.is_enabled();
    if selected {
        painter.rect_filled(rect, 0.0, theme::selection());
        painter.rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0.0, theme::accent());
    } else if response.hovered() && enabled {
        painter.rect_filled(rect, 0.0, theme::hover().gamma_multiply(0.6));
    }
    let color = if !enabled { theme::text_dim().gamma_multiply(0.5) } else if selected || response.hovered() { theme::text() } else { theme::text_dim() };
    painter.galley(pos2(rect.left() + 10.0, rect.center().y - galley.size().y / 2.0), galley, color);
    if let Some(hint) = hint {
        painter.galley(pos2(rect.right() - 10.0 - hint.size().x, rect.center().y - hint.size().y / 2.0), hint, theme::text_dim());
    }
    painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, theme::separator()));
    response
}

/// An action in a menu.
pub fn menu_item(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> Response {
    menu_row(ui, text.into(), false, None)
}

/// An action in a menu with its shortcut at the end of the row.
pub fn menu_item_shortcut(ui: &mut Ui, text: impl Into<egui::WidgetText>, shortcut: &str) -> Response {
    menu_row(ui, text.into(), false, Some(shortcut))
}

/// An option in a menu or a dropdown's list, marked when it is the one chosen.
pub fn menu_choice(ui: &mut Ui, selected: bool, text: impl Into<egui::WidgetText>) -> Response {
    menu_row(ui, text.into(), selected, None)
}

/// A `menu_choice` that sets `current` to `value` when picked.
pub fn menu_value<T: PartialEq>(ui: &mut Ui, current: &mut T, value: T, text: impl Into<egui::WidgetText>) -> Response {
    let mut response = menu_choice(ui, *current == value, text);
    if response.clicked() && *current != value {
        *current = value;
        response.mark_changed();
    }
    response
}

/// A heading over a group of menu rows: a row of dim small text that does nothing.
pub fn menu_heading(ui: &mut Ui, text: &str) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let (rect, _) = ui.allocate_at_least(vec2(0.0, theme::ROW_H), Sense::hover());
    let font = egui::TextStyle::Small.resolve(ui.style());
    ui.painter().text(pos2(rect.left() + 10.0, rect.center().y), Align2::LEFT_CENTER, text.to_uppercase(), font, theme::text_dim());
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, theme::separator()));
}

/// The inside of a popup that holds more than rows (a form, checkboxes, a grid): with a margin,
/// since menus themselves have none so that their rows reach the edges.
pub fn popup_body<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new().inner_margin(egui::Margin::same(8)).show(ui, add).inner
}

/// How wide the column of labels in a form is at most; in a narrow panel it is a share of the width.
const LABEL_W: f32 = 140.0;

/// A form laid out like a table, as in Settings or the Inspector: rows one `theme::ROW_H` high,
/// each a label in a cell of its own and the controls in cells beside it, with a thin line between
/// rows and between cells. Controls are outlined, so laying them one point over each other makes
/// neighbouring outlines one shared line.
pub fn form(ui: &mut Ui, add: impl FnOnce(&mut Form<'_>)) {
    let label_w = (ui.available_width() * 0.42).clamp(64.0, LABEL_W);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = -1.0;
        add(&mut Form { ui, label_w });
    });
}

/// The room a knob takes in a table: its dial and its name under it.
pub const KNOB_CELL: egui::Vec2 = vec2(64.0, 72.0);

/// A block of a table `width` wide: a form whose rows `add` puts one under another, with a line
/// round it. Blocks side by side or above one another (with an item spacing of -1) share their
/// lines, as a form's rows do.
pub fn block(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Form<'_>)) -> Response {
    block_at_least(ui, width, 0.0, add).0
}

/// A `block` as tall as the tallest sharing its `row`, so a row of them lines up. egui lays out
/// in one pass, so each records its own height and the row takes last pass's tallest.
pub fn block_in_row(ui: &mut Ui, width: f32, row: egui::Id, add: impl FnOnce(&mut Form<'_>)) -> Response {
    let pass = ui.ctx().cumulative_pass_nr();
    let (mut seen, mut tallest, mut settled) = ui.data(|d| d.get_temp::<(u64, f32, f32)>(row)).unwrap_or((pass, 0.0, 0.0));
    if seen != pass {
        if (settled - tallest).abs() > 0.5 {
            ui.ctx().request_repaint();
        }
        (seen, settled, tallest) = (pass, tallest, 0.0);
    }
    let (response, natural) = block_at_least(ui, width, settled, add);
    tallest = tallest.max(natural);
    ui.data_mut(|d| d.insert_temp(row, (seen, tallest, settled)));
    response
}

/// A block at least `height` tall, and how tall its rows are.
fn block_at_least(ui: &mut Ui, width: f32, height: f32, add: impl FnOnce(&mut Form<'_>)) -> (Response, f32) {
    let label_w = (width * 0.42).clamp(64.0, LABEL_W);
    let inner = ui.allocate_ui_with_layout(vec2(width, height), egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_width(width);
        // From the top: egui measures a minimum height from where the next widget would go.
        ui.set_min_height(height);
        ui.spacing_mut().item_spacing.y = -1.0;
        ui.scope(|ui| add(&mut Form { ui, label_w })).response.rect.height()
    });
    ui.painter().rect_stroke(inner.response.rect, 0.0, Stroke::new(1.0_f32, theme::separator()), egui::StrokeKind::Inside);
    (inner.response, inner.inner)
}

/// A table's heading row across `ui`: its title in small capitals, then whatever `add` puts after
/// it (a choice's cells, a note), at the row's height.
pub fn heading_row(ui: &mut Ui, text: &str, add: impl FnOnce(&mut Ui)) {
    let width = ui.available_width();
    let row = ui.allocate_ui_with_layout(vec2(width, theme::ROW_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = -1.0;
        ui.set_min_size(vec2(width, theme::ROW_H));
        let font = egui::TextStyle::Small.resolve(ui.style());
        let galley = ui.painter().layout_no_wrap(text.to_uppercase(), font, theme::text_dim());
        let (cell, _) = ui.allocate_exact_size(vec2(galley.size().x + 16.0, theme::ROW_H), Sense::hover());
        ui.painter().galley(pos2(cell.left() + 8.0, cell.center().y - galley.size().y / 2.0), galley, theme::text_dim());
        add(ui);
    });
    ui.painter().rect_stroke(row.response.rect, 0.0, Stroke::new(1.0_f32, theme::separator()), egui::StrokeKind::Inside);
}

/// `count` cells across `ui`, as many to a row as `KNOB_CELL`s fit and stretched to fill it, rows
/// of them under one another: each cell `add`s its knob (or other control) centred in it.
pub fn cell_grid(ui: &mut Ui, count: usize, add: impl FnMut(&mut Ui, usize)) {
    cells_across(ui, count, true, add);
}

/// `count` cells a `KNOB_CELL` wide from the start of a row across `ui`, the rest of it blank.
pub fn cell_strip(ui: &mut Ui, count: usize, add: impl FnMut(&mut Ui, usize)) {
    cells_across(ui, count, false, add);
}

fn cells_across(ui: &mut Ui, count: usize, stretch: bool, mut add: impl FnMut(&mut Ui, usize)) {
    if count == 0 {
        return;
    }
    let width = ui.available_width();
    // Cells side by side share their lines: n of them take n cells less a line each, and one line.
    let fit = (((width - 1.0) / (KNOB_CELL.x - 1.0)).floor().max(1.0) as usize).min(count);
    // A full row is stretched to fill the width; a short one only so far, the rest left blank.
    let (cols, cell_w) = match stretch {
        true if count >= fit => (fit, width / fit as f32),
        true => (fit, (width / fit as f32).min(KNOB_CELL.x * 1.75)),
        false => (((width + 1.0) / (KNOB_CELL.x - 1.0)).floor().max(1.0) as usize, KNOB_CELL.x - 1.0),
    };
    let fills = stretch && count >= fit;
    let line = Stroke::new(1.0_f32, theme::separator());
    for start in (0..count).step_by(cols) {
        let (row, _) = ui.allocate_exact_size(vec2(width, KNOB_CELL.y), Sense::hover());
        ui.painter().rect_stroke(row, 0.0, line, egui::StrokeKind::Inside);
        for c in 0..cols {
            // Past the last, the row's room is left blank.
            if start + c >= count {
                break;
            }
            // Neighbouring cells overlap by their line, so they share it.
            let x0 = (row.left() + c as f32 * cell_w).round();
            let x1 = if c + 1 == cols && fills { row.right() } else { (row.left() + (c + 1) as f32 * cell_w).round() + 1.0 };
            let cell = Rect::from_x_y_ranges(x0..=x1, row.y_range());
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cell.shrink2(vec2(1.0, 4.0))).layout(egui::Layout::top_down(egui::Align::Center)));
            add(&mut child, start + c);
            ui.painter().rect_stroke(cell, 0.0, line, egui::StrokeKind::Inside);
        }
    }
}

/// A row of text across `ui` that wraps onto as many lines as it needs, outlined like a row.
pub fn note_row(ui: &mut Ui, text: impl Into<egui::WidgetText>) {
    let width = ui.available_width();
    let block = egui::Frame::new().inner_margin(egui::Margin::symmetric(9, 5)).show(ui, |ui| {
        ui.set_width(width - 18.0);
        ui.add(egui::Label::new(text).wrap());
    });
    ui.painter().rect_stroke(block.response.rect, 0.0, Stroke::new(1.0_f32, theme::separator()), egui::StrokeKind::Inside);
}

pub struct Form<'a> {
    ui: &'a mut Ui,
    label_w: f32,
}

impl Form<'_> {
    /// A row: `label`, then the controls `add` puts in it. A control that should fill the rest of
    /// the row can take `ui.available_width()`.
    pub fn row<R>(&mut self, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
        self.cells(Some(label), add)
    }

    /// A row without a label: cells across the whole form, like a list's entries or its buttons.
    pub fn line<R>(&mut self, add: impl FnOnce(&mut Ui) -> R) -> R {
        self.cells(None, add)
    }

    fn cells<R>(&mut self, label: Option<&str>, add: impl FnOnce(&mut Ui) -> R) -> R {
        let (width, label_w) = (self.ui.available_width(), self.label_w);
        let row = self.ui.allocate_ui_with_layout(vec2(width, theme::ROW_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = -1.0;
            ui.set_min_size(vec2(width, theme::ROW_H));
            if let Some(label) = label {
                let (cell, _) = ui.allocate_exact_size(vec2(label_w, theme::ROW_H), Sense::hover());
                let font = egui::TextStyle::Body.resolve(ui.style());
                let label = ui.painter().layout(label.to_string(), font, theme::text_dim(), cell.width() - 12.0);
                ui.painter().with_clip_rect(cell).galley(pos2(cell.left() + 8.0, cell.center().y - label.size().y / 2.0), label, theme::text_dim());
                ui.painter().vline(cell.right() - 0.5, cell.y_range(), Stroke::new(1.0_f32, theme::separator()));
            }
            add(ui)
        });
        self.ui.painter().rect_stroke(row.response.rect, 0.0, Stroke::new(1.0_f32, theme::separator()), egui::StrokeKind::Inside);
        row.inner
    }

    /// A heading with controls after it in the same row (a choice's cells), at the row's height.
    pub fn heading_with(&mut self, text: &str, add: impl FnOnce(&mut Ui)) {
        heading_row(self.ui, text, add);
    }

    /// `count` knobs (or other controls) in cells: see `cell_grid`.
    pub fn grid(&mut self, count: usize, add: impl FnMut(&mut Ui, usize)) {
        cell_grid(self.ui, count, add);
    }

    /// A cell across the whole form as tall as what `add` puts in it (a graph, a grid of steps),
    /// outlined like a row.
    pub fn area<R>(&mut self, add: impl FnOnce(&mut Ui) -> R) -> R {
        let width = self.ui.available_width();
        let inner = self.ui.allocate_ui_with_layout(vec2(width, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_width(width);
            add(ui)
        });
        self.ui.painter().rect_stroke(inner.response.rect, 0.0, Stroke::new(1.0_f32, theme::separator()), egui::StrokeKind::Inside);
        inner.inner
    }

    /// The form's own `Ui`, for what has no row of its own.
    pub fn ui(&mut self) -> &mut Ui {
        self.ui
    }

    /// A heading over the rows that follow: a row of dim small capitals across the whole form.
    pub fn heading(&mut self, text: &str) {
        let width = self.ui.available_width();
        let (rect, _) = self.ui.allocate_exact_size(vec2(width, theme::ROW_H), Sense::hover());
        let painter = self.ui.painter();
        painter.text(pos2(rect.left() + 8.0, rect.center().y), Align2::LEFT_CENTER, text.to_uppercase(), egui::TextStyle::Small.resolve(self.ui.style()), theme::text_dim());
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, theme::separator()), egui::StrokeKind::Inside);
    }

    /// A row of text across the whole form that wraps onto as many lines as it needs.
    pub fn paragraph(&mut self, text: impl Into<egui::WidgetText>) {
        note_row(self.ui, text);
    }

    /// A line of buttons sharing its width equally. Says which was clicked; the first is marked
    /// as the one Enter picks.
    pub fn buttons(&mut self, labels: &[&str]) -> Option<usize> {
        self.line(|ui| {
            let n = labels.len() as f32;
            let w = ((ui.available_width() + n - 1.0) / n).floor();
            let mut clicked = None;
            for (i, label) in labels.iter().enumerate() {
                let width = if i + 1 == labels.len() { ui.available_width() } else { w };
                if column_segment(ui, i == 0, *label, width).clicked() {
                    clicked = Some(i);
                }
            }
            clicked
        })
    }

    /// A switch row, On or Off. Says whether it was flipped.
    pub fn switch(&mut self, label: &str, on: &mut bool) -> bool {
        self.row(label, |ui| {
            let flipped = segment(ui, *on, if *on { "On" } else { "Off" }).clicked();
            if flipped {
                *on = !*on;
            }
            flipped
        })
    }

    /// A line of choices sharing its width equally, `current` marked. Says which was clicked.
    pub fn choices(&mut self, labels: &[&str], current: Option<usize>) -> Option<usize> {
        self.line(|ui| {
            let n = labels.len() as f32;
            let w = ((ui.available_width() + n - 1.0) / n).floor();
            let mut clicked = None;
            for (i, label) in labels.iter().enumerate() {
                let width = if i + 1 == labels.len() { ui.available_width() } else { w };
                if column_segment(ui, current == Some(i), egui::RichText::new(*label).size(10.5), width).clicked() {
                    clicked = Some(i);
                }
            }
            clicked
        })
    }

    /// A line holding one button across it, greyed out unless `enabled`. Says whether it was clicked.
    pub fn button(&mut self, label: &str, enabled: bool) -> Response {
        self.line(|ui| ui.add_enabled_ui(enabled, |ui| column_segment(ui, false, label, ui.available_width())).inner)
    }

    /// A row showing `value` as text.
    pub fn text(&mut self, label: &str, value: impl Into<egui::WidgetText>) -> Response {
        self.row(label, |ui| {
            ui.add_space(9.0);
            ui.add(egui::Label::new(value).truncate())
        })
    }
}

/// A form line with buttons at its end, laid out from the right by `buttons` (so the first one
/// it adds is the last on the line), and `text` filling the rest of the line.
pub fn line_with_buttons<R>(ui: &mut Ui, text: impl Into<egui::WidgetText>, buttons: impl FnOnce(&mut Ui) -> R) -> (Response, R) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let inner = buttons(ui);
        let response = ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| text_cell(ui, text, 0.0)).inner;
        (response, inner)
    })
    .inner
}

/// Text in a cell of a form row, left-aligned and cut short with "…", leaving `room` at the row's
/// end for the cells after it.
pub fn text_cell(ui: &mut Ui, text: impl Into<egui::WidgetText>, room: f32) -> Response {
    let size = vec2((ui.available_width() - room).max(0.0), theme::ROW_H);
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_size(size);
        ui.add_space(9.0);
        ui.add(egui::Label::new(text).truncate())
    })
    .inner
}

/// Puts a slider in the rest of a form row: its bar filling the row but for a cell at the end for
/// its value.
pub fn fill_slider(ui: &mut Ui, slider: egui::Slider<'_>) -> Response {
    const VALUE_W: f32 = 72.0;
    ui.spacing_mut().interact_size.x = VALUE_W;
    ui.spacing_mut().slider_width = (ui.available_width() - VALUE_W + 1.0).max(40.0);
    ui.add(slider)
}

/// Puts `widget` in the rest of a form row, filling it.
pub fn fill(ui: &mut Ui, widget: impl egui::Widget) -> Response {
    let size = vec2(ui.available_width(), theme::ROW_H);
    ui.spacing_mut().slider_width = size.x;
    ui.add_sized(size, widget)
}

/// A small cross that closes or removes something: two thin strokes, no frame, brighter when hovered.
pub fn close_button(ui: &mut Ui) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
    paint_cross(ui.painter(), rect.center(), if response.hovered() { theme::text() } else { theme::text_dim() });
    response
}

fn paint_cross(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    let (r, stroke) = (3.5, egui::Stroke::new(1.4_f32, color));
    painter.line_segment([center + vec2(-r, -r), center + vec2(r, r)], stroke);
    painter.line_segment([center + vec2(-r, r), center + vec2(r, -r)], stroke);
}

#[derive(Clone, Copy, Default)]
struct Hold {
    level: [f32; 2],
    at: [f64; 2],
    clip: [bool; 2],
}

fn db(level: f32) -> f32 {
    20.0 * level.max(1e-6).log10()
}

#[allow(clippy::needless_range_loop)]
pub fn stereo_meter(ui: &mut Ui, rect: Rect, id: egui::Id, peak: [f32; 2]) -> Option<f32> {
    let now = ui.input(|i| i.time);
    let mut hold: Hold = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    for ch in 0..2 {
        if peak[ch] >= hold.level[ch] || now - hold.at[ch] > 1.5 {
            hold.level[ch] = peak[ch].max(hold.level[ch] * if now - hold.at[ch] > 1.5 { 0.92 } else { 1.0 });
            if peak[ch] >= hold.level[ch] {
                hold.at[ch] = now;
            }
        }
        if peak[ch] >= 1.0 {
            hold.clip[ch] = true;
        }
    }
    let response = ui.interact(rect, id, Sense::click());
    if response.clicked() {
        hold = Hold::default();
    }
    let response = response.on_hover_text("Peak hold · click to reset the clip lights");
    let painter = ui.painter_at(rect.expand(1.0));
    let led_h = 4.0;
    let bars = Rect::from_min_max(pos2(rect.left(), rect.top() + led_h + 2.0), rect.max);
    painter.rect_filled(bars, 0.0, theme::separator());
    let gap = 1.0;
    let w = (bars.width() - gap) / 2.0;
    let y_of = |level: f32| bars.bottom() - meter_level(level) * bars.height();
    for ch in 0..2 {
        let x = bars.left() + ch as f32 * (w + gap);
        let top = y_of(peak[ch]);
        for (from, to, color) in [(0.0, 0.5, theme::live()), (0.5, 1.0, theme::mute()), (1.0, 2.0, theme::arm())] {
            let a = y_of(to).max(top);
            let b = y_of(from).max(top);
            if b > a {
                painter.rect_filled(Rect::from_min_max(pos2(x, a), pos2(x + w, b)), 0.0, color);
            }
        }
        if hold.level[ch] > 1e-4 {
            let y = y_of(hold.level[ch]);
            painter.line_segment([pos2(x, y), pos2(x + w, y)], Stroke::new(1.5_f32, if hold.level[ch] >= 1.0 { theme::arm() } else { theme::text() }));
        }
        let led = Rect::from_min_size(pos2(x, rect.top()), vec2(w, led_h));
        painter.rect_filled(led, 0.0, if hold.clip[ch] { theme::arm() } else { theme::panel() });
    }
    for mark in [0.0f32, -6.0, -12.0, -24.0, -48.0] {
        let y = y_of(10f32.powf(mark / 20.0)).round() + 0.5;
        painter.line_segment([pos2(bars.left(), y), pos2(bars.left() + 2.0, y)], Stroke::new(1.0_f32, Color32::from_black_alpha(160)));
    }
    ui.data_mut(|d| d.insert_temp(id, hold));
    let _ = response;
    let top = hold.level[0].max(hold.level[1]);
    (top > 1e-4).then(|| db(top))
}

pub fn meter_scale(painter: &egui::Painter, rect: Rect) {
    let bars = Rect::from_min_max(pos2(rect.left(), rect.top() + 6.0), rect.max);
    for mark in [6.0f32, 0.0, -6.0, -12.0, -24.0, -48.0] {
        let y = bars.bottom() - meter_level(10f32.powf(mark / 20.0)) * bars.height();
        let text = if mark > 0.0 { format!("+{mark:.0}") } else { format!("{mark:.0}") };
        painter.text(pos2(rect.left(), y), Align2::LEFT_CENTER, text, FontId::proportional(8.5), theme::text_dim());
    }
}

pub fn correlation(samples: &std::collections::VecDeque<[f32; 2]>) -> Option<f32> {
    let (mut lr, mut ll, mut rr) = (0f64, 0f64, 0f64);
    for [l, r] in samples.iter().copied() {
        lr += (l * r) as f64;
        ll += (l * l) as f64;
        rr += (r * r) as f64;
    }
    let energy = (ll * rr).sqrt();
    (energy > 1e-9).then(|| (lr / energy) as f32)
}

pub fn stereo_scope(ui: &mut Ui, rect: Rect, samples: &std::collections::VecDeque<[f32; 2]>) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::separator());
    let field = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - 14.0));
    let c = field.center();
    let half = field.width().min(field.height()) * 0.5 - 4.0;
    let faint = Stroke::new(1.0_f32, Color32::from_white_alpha(18));
    painter.line_segment([pos2(c.x, field.top() + 4.0), pos2(c.x, field.bottom() - 4.0)], faint);
    painter.line_segment([pos2(c.x - half, c.y), pos2(c.x + half, c.y)], faint);
    painter.line_segment([c + vec2(-half, -half) * 0.7, c + vec2(half, half) * 0.7], faint);
    painter.line_segment([c + vec2(-half, half) * 0.7, c + vec2(half, -half) * 0.7], faint);
    painter.text(pos2(c.x, field.top() + 2.0), Align2::CENTER_TOP, "M", FontId::proportional(8.5), theme::text_dim());
    painter.text(pos2(field.left() + 3.0, c.y), Align2::LEFT_CENTER, "L", FontId::proportional(8.5), theme::text_dim());
    painter.text(pos2(field.right() - 3.0, c.y), Align2::RIGHT_CENTER, "R", FontId::proportional(8.5), theme::text_dim());
    let peak = samples.iter().map(|s| s[0].abs().max(s[1].abs())).fold(0f32, f32::max);
    let gain = if peak > 1e-4 { (0.9 / peak).min(8.0) } else { 1.0 };
    let dot = theme::accent().gamma_multiply(0.55);
    for [l, r] in samples.iter().copied().step_by(2) {
        let side = (r - l) * std::f32::consts::FRAC_1_SQRT_2 * gain;
        let mid = (l + r) * std::f32::consts::FRAC_1_SQRT_2 * gain;
        let p = c + vec2(side.clamp(-1.0, 1.0) * half, -mid.clamp(-1.0, 1.0) * half);
        painter.rect_filled(Rect::from_center_size(p, vec2(1.5, 1.5)), 0.0, dot);
    }
    let bar = Rect::from_min_max(pos2(rect.left() + 14.0, rect.bottom() - 10.0), pos2(rect.right() - 14.0, rect.bottom() - 4.0));
    painter.rect_filled(bar, 0.0, theme::panel());
    painter.line_segment([pos2(bar.center().x, bar.top() - 1.0), pos2(bar.center().x, bar.bottom() + 1.0)], Stroke::new(1.0_f32, theme::text_dim()));
    painter.text(pos2(rect.left() + 3.0, bar.center().y), Align2::LEFT_CENTER, "−", FontId::proportional(10.0), theme::text_dim());
    painter.text(pos2(rect.right() - 3.0, bar.center().y), Align2::RIGHT_CENTER, "+", FontId::proportional(10.0), theme::text_dim());
    if let Some(k) = correlation(samples) {
        let x = bar.left() + (k + 1.0) * 0.5 * bar.width();
        let color = if k < 0.0 { theme::arm() } else if k < 0.3 { theme::mute() } else { theme::live() };
        let from = bar.center().x.min(x);
        let to = bar.center().x.max(x);
        painter.rect_filled(Rect::from_min_max(pos2(from, bar.top()), pos2(to.max(from + 2.0), bar.bottom())), 1.0, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn correlation_reads_mono_wide_and_inverted() {
        let make = |f: &dyn Fn(f32) -> [f32; 2]| -> std::collections::VecDeque<[f32; 2]> { (0..512).map(|i| f((i as f32 * 0.1).sin())).collect() };
        assert!((correlation(&make(&|x| [x, x])).unwrap() - 1.0).abs() < 1e-4);
        assert!((correlation(&make(&|x| [x, -x])).unwrap() + 1.0).abs() < 1e-4);
        let wide: std::collections::VecDeque<[f32; 2]> = (0..2048).map(|i| [(i as f32 * 0.1).sin(), (i as f32 * 0.173).cos()]).collect();
        assert!(correlation(&wide).unwrap().abs() < 0.2);
        assert!(correlation(&std::collections::VecDeque::new()).is_none());
    }
}
