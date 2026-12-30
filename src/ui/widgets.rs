use std::f32::consts::PI;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, WidgetInfo, WidgetType,
    accesskit, pos2, vec2,
};

use super::theme;
use super::waveform::{self, Column, Tint};
use crate::model::Param;
use crate::model::division::{self, Feel, Value};
use crate::session::{FileDrag, FolderDrag};

/// Names what `ui` holds (a panel, a device's card, a group of controls), which shows in `rect`, or
/// where `ui` is. Like the names the widgets below give themselves, it isn't drawn: it is in egui's
/// tree of what is on the screen, for screen readers and for what a report says of it
/// (`crate::report::screen`).
pub fn name(ui: &Ui, rect: impl Into<Option<Rect>>, name: &str) {
    let bounds = rect.into().map(|r| accesskit::Rect { x0: r.left().into(), y0: r.top().into(), x1: r.right().into(), y1: r.bottom().into() });
    ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
        node.set_role(accesskit::Role::Group);
        node.set_label(name);
        if let Some(bounds) = bounds {
            node.set_bounds(bounds);
        }
    });
}

/// Names what is drawn by hand and takes the pointer as one, through `area`: a ruler, a lane, a
/// graph.
pub fn name_area(area: &Response, name: &str) {
    area.widget_info(|| WidgetInfo::labeled(WidgetType::Other, true, name));
}

/// Names a line that is dragged to part what is on its sides.
pub fn name_line(line: &Response, name: &str) {
    name_area(line, name);
    line.ctx.accesskit_node_builder(line.id, |node| node.set_role(accesskit::Role::Splitter));
}

/// How far either side of the line between two parts of a panel grabs it.
const SPLITTER_GRAB: f32 = 3.0;

/// The line in `gap` between two parts side by side, or one over the other when `stacked`, which is
/// dragged to give one of them of the other's room, and named `name`. Drawn over both once they are.
/// The response's `drag_delta` along them is how far.
pub fn splitter(ui: &Ui, id: egui::Id, gap: Rect, stacked: bool, name: &str) -> Response {
    let grab = if stacked { vec2(0.0, SPLITTER_GRAB) } else { vec2(SPLITTER_GRAB, 0.0) };
    let line = ui.interact(gap.expand2(grab), id, Sense::drag());
    name_line(&line, name);
    let lit = line.hovered() || line.dragged();
    if lit {
        ui.ctx().set_cursor_icon(if stacked { CursorIcon::ResizeVertical } else { CursorIcon::ResizeHorizontal });
    }
    ui.painter().rect_filled(gap, 0.0, if lit { theme::accent() } else { theme::separator() });
    line
}

/// Names a parameter's control, its value as it is shown.
fn param_info(ui: &Ui, response: &Response, param: &Param) {
    response.widget_info(|| WidgetInfo { current_text_value: Some(param.format(param.value)), ..WidgetInfo::slider(ui.is_enabled(), param.value.into(), &param.name) });
}

/// How big text is, by what it is. The widgets below pick these; their callers never size text.
/// What is in a bar, where a table's rows have the app's own size.
const BAR_TEXT: f32 = 12.0;
/// A panel's tabs.
const TAB_TEXT: f32 = 11.0;
/// Notes, captions and warnings: what explains or reports rather than what is edited.
const NOTE_TEXT: f32 = 10.5;
/// What an empty panel or area says to do to fill it.
const PLACEHOLDER_TEXT: f32 = 12.0;
/// The short tag before a list entry saying what kind it is (a file's WAV, MID).
const BADGE_TEXT: f32 = 9.0;

/// Dim text explaining or describing something.
fn note_text(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text).size(NOTE_TEXT).color(theme::text_dim())
}

/// Text saying something is wrong.
fn warning_text(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text).size(NOTE_TEXT).color(theme::arm())
}

/// Beside a control, that something is wrong: small, and cut short with "…" (its whole text on
/// hover) where there is no room for it.
pub fn warning(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.add(egui::Label::new(warning_text(text)).truncate())
}

/// A value shown in figures beside what sets it (a fader's level, a time): dim text whose
/// digits keep their places as it changes.
pub fn readout(ui: &mut Ui, text: impl Into<String>) -> Response {
    readout_in(ui, text, theme::text_dim())
}

/// A `readout` in `color`, for a value whose colour says something (a peak that clipped).
pub fn readout_in(ui: &mut Ui, text: impl Into<String>, color: Color32) -> Response {
    ui.add(egui::Label::new(readout_text(text, color)).truncate())
}

fn readout_text(text: impl Into<String>, color: Color32) -> egui::RichText {
    egui::RichText::new(text).monospace().size(NOTE_TEXT).color(color)
}

/// What an empty area (a drop zone, a graph with nothing in it) says to do to fill it, in the
/// middle of `rect`, on as many lines as it needs: in a note's type where those would fill it.
pub fn placeholder(painter: &egui::Painter, rect: Rect, text: &str) {
    let room = rect.shrink(INDENT);
    let laid_out = |size| {
        let mut job = egui::text::LayoutJob::simple(text.to_string(), FontId::proportional(size), theme::text_dim(), room.width());
        job.halign = egui::Align::Center;
        painter.layout_job(job)
    };
    let galley = Some(laid_out(PLACEHOLDER_TEXT)).filter(|g| g.size().y <= room.height()).unwrap_or_else(|| laid_out(NOTE_TEXT));
    painter.galley(rect.center() - vec2(0.0, galley.size().y / 2.0), galley, theme::text_dim());
}

/// A table's line round `rect`: one point, inside it, so that cells laid a point over one another
/// share their lines.
pub fn outline(painter: &egui::Painter, rect: Rect) {
    painter.rect_stroke(rect, 0.0, line(), egui::StrokeKind::Inside);
}

/// The side of a cell or a card a line in a colour goes along.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    Left,
    Top,
    Bottom,
}

/// A line of `color` two points thick along the `side` of `rect`, inside it: as long as what fills
/// `rect` is, to the pixel. egui draws a filled rectangle this thin as a stroke with an end of its own,
/// up to a pixel past where it has the wide one it is on end.
pub fn edge(painter: &egui::Painter, rect: Rect, side: Edge, color: Color32) {
    use egui::emath::GuiRounding as _;
    let pixels = painter.pixels_per_point();
    let rect = rect.round_to_pixels(pixels);
    let thick = (2.0 * pixels).round() / pixels;
    let line = match side {
        Edge::Left => rect.with_max_x(rect.left() + thick),
        Edge::Top => rect.with_max_y(rect.top() + thick),
        Edge::Bottom => rect.with_min_y(rect.bottom() - thick),
    };
    let mut mesh = egui::Mesh::default();
    mesh.add_colored_rect(line, color);
    painter.add(mesh);
}

/// How a row (a menu's, a list's) shows it is the one chosen, with a bar of `accent` at its start,
/// or under the pointer.
fn row_fill(painter: &egui::Painter, rect: Rect, selected: bool, hovered: bool, accent: Color32) {
    if selected {
        painter.rect_filled(rect, 0.0, theme::selection());
        edge(painter, rect, Edge::Left, accent);
    } else if hovered {
        painter.rect_filled(rect, 0.0, hover_tint());
    }
}

/// A panel with nothing to show: what to do to fill it, in its middle.
pub fn empty_panel(ui: &mut Ui, text: &str) {
    ui.centered_and_justified(|ui| {
        ui.label(egui::RichText::new(text).size(PLACEHOLDER_TEXT).color(theme::text_dim()));
    });
}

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
    param_info(ui, &response, param);
    let painter = ui.painter_at(rect.expand(2.0));
    let shown = dial(&painter, pos2(rect.center().x, rect.top() + 2.0 + size / 2.0), size / 2.0 - 2.0, param, automated, color, mods);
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

/// A small knob for `param` with its name beside it, or its value while it is pointed at, filling
/// the rest of `ui`'s row; the rest is as for `knob_labeled`.
pub fn knob_cell(ui: &mut Ui, param: &mut Param, automated: Option<f32>, color: Color32, mods: &[(f32, Color32)], editable: bool) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(ui.available_width(), row_h(ui)), Sense::click_and_drag());
    if editable && drag_value(ui, &response, &mut param.value, param.default, 180.0) {
        response.mark_changed();
    }
    param_info(ui, &response, param);
    let active = response.hovered() || response.dragged();
    let painter = ui.painter_at(rect);
    if active {
        painter.rect_filled(rect, 0.0, hover_tint());
    }
    let radius = rect.height() / 2.0 - 4.0;
    let shown = dial(&painter, pos2(rect.left() + radius + 4.0, rect.center().y + 1.0), radius, param, automated, color, mods);
    let x = rect.left() + 2.0 * radius + 9.0;
    let (text, tint) = if active { (param.format(shown), theme::text()) } else { (param.name.clone(), if shown > 0.0 { theme::text() } else { theme::text_dim() }) };
    let text = egui::WidgetText::from(egui::RichText::new(text).size(10.5)).into_galley(ui, Some(egui::TextWrapMode::Truncate), rect.right() - x - 1.0, egui::TextStyle::Body);
    painter.galley(pos2(x, rect.center().y - text.size().y / 2.0), text, tint);
    response
}

/// Draws a knob's dial, everything about it as large as its `radius` has it; the rest is as for
/// `knob_labeled`. Gives the value it shows.
fn dial(painter: &egui::Painter, center: Pos2, radius: f32, param: &Param, automated: Option<f32>, color: Color32, mods: &[(f32, Color32)]) -> f32 {
    let scale = radius / 15.0;
    let line = (3.0 * scale).max(2.0);
    let start = 0.75 * PI;
    let sweep = 1.5 * PI;
    let angle = |v: f32| start + sweep * v;
    painter.circle_filled(center, radius - 4.0 * scale, theme::header());
    painter.add(Shape::line(
        arc_points(center, radius, start, start + sweep),
        Stroke::new(line, theme::grid_beat()),
    ));
    let bipolar = param.min < 0.0 && param.max > 0.0;
    // A level starts from where it is left alone: a volume from 0 dB, a send from off.
    let origin = if param.level { param.default } else if bipolar { -param.min / (param.max - param.min) } else { 0.0 };
    let shown = automated.unwrap_or(param.value);
    let (a, b) = if shown >= origin { (origin, shown) } else { (shown, origin) };
    if b - a > 0.001 {
        painter.add(Shape::line(
            arc_points(center, radius, angle(a), angle(b)),
            Stroke::new(line, color),
        ));
    }
    for (ring, (amount, tint)) in mods.iter().enumerate() {
        let to = (param.value + amount).clamp(0.0, 1.0);
        let (a, b) = if to >= param.value { (param.value, to) } else { (to, param.value) };
        if b - a > 0.001 {
            painter.add(Shape::line(arc_points(center, radius + 3.5 + ring as f32 * 2.5, angle(a), angle(b)), Stroke::new(1.5_f32, *tint)));
        }
    }
    let tip = center + (radius - 6.0 * scale) * vec2(angle(shown).cos(), angle(shown).sin());
    painter.line_segment([center, tip], Stroke::new((2.0 * scale).max(1.5), theme::text()));
    if automated.is_some() {
        let base = center + (radius + 3.0 * scale) * vec2(angle(param.value).cos(), angle(param.value).sin());
        painter.circle_filled(base, (2.0 * scale).max(1.2), theme::text_dim());
        painter.circle_stroke(center, radius - 4.0 * scale, Stroke::new(1.0_f32, color));
    }
    shown
}

pub fn fader(ui: &mut Ui, param: &mut Param, automated: Option<f32>, height: f32) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(26.0, height), Sense::click_and_drag());
    if drag_value(ui, &response, &mut param.value, param.default, height) {
        response.mark_changed();
    }
    param_info(ui, &response, param);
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

/// An organ's drawbar for `param` in `rect`: a handle in `color` drawn out toward the player as far as
/// it is on, the steps it has passed numbered on its stem, `name` over it. It goes where the pointer
/// takes it, a whole step at a time unless dragged finely. `automated`, `mods` and `editable` are as for
/// `knob_labeled`.
#[allow(clippy::too_many_arguments)]
pub fn drawbar(ui: &mut Ui, rect: Rect, param: &mut Param, automated: Option<f32>, color: Color32, name: &str, mods: &[(f32, Color32)], editable: bool) -> Response {
    const CAP: f32 = 24.0;
    let mut response = ui.interact(rect, ui.id().with(("drawbar", &param.name)), Sense::click_and_drag());
    let slot = Rect::from_min_max(pos2(rect.left() + 3.0, rect.top() + 18.0), pos2(rect.right() - 3.0, rect.bottom() - 4.0));
    let travel = slot.height() - CAP;
    let steps = param.max - param.min;
    if editable {
        if response.double_clicked() {
            param.value = param.default;
            response.mark_changed();
        } else if response.is_pointer_button_down_on()
            && let Some(at) = response.interact_pointer_pos()
        {
            let to = ((at.y - slot.top() - CAP / 2.0) / travel).clamp(0.0, 1.0);
            let to = if crate::keymap::active(ui, crate::keymap::Action::Fine) { to } else { (to * steps).round() / steps };
            if to != param.value {
                param.value = to;
                response.mark_changed();
            }
        }
    }
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
    }
    param_info(ui, &response, param);
    let painter = ui.painter_at(rect);
    let shown = automated.unwrap_or(param.value);
    let y = slot.top() + shown * travel;
    let stem = Rect::from_min_max(pos2(slot.center().x - slot.width() * 0.32, slot.top()), pos2(slot.center().x + slot.width() * 0.32, y));
    painter.rect_filled(Rect::from_min_max(pos2(stem.left(), slot.top()), pos2(stem.right(), slot.bottom())), 0.0, theme::panel_dark());
    painter.rect_filled(stem, 0.0, theme::hover());
    for step in 1..=steps as usize {
        // It is as far out as the highest number showing.
        let at = y - (step as f32 - 0.5) / steps * travel;
        if at > stem.top() + 2.0 {
            painter.text(pos2(stem.center().x, at), Align2::CENTER_CENTER, step.to_string(), FontId::proportional(9.0), theme::text_dim());
        }
    }
    let cap = Rect::from_min_size(pos2(slot.left(), y), vec2(slot.width(), CAP));
    painter.rect_filled(cap, 3.0, color);
    // Rounded toward the player: lit along the top, in its own shade along the foot.
    painter.line_segment([cap.left_top() + vec2(3.0, 3.5), cap.right_top() + vec2(-3.0, 3.5)], Stroke::new(1.5_f32, theme::text().gamma_multiply(0.35)));
    painter.rect_stroke(cap, 3.0, Stroke::new(1.0_f32, if response.hovered() || response.dragged() { theme::text() } else { theme::separator() }), egui::StrokeKind::Inside);
    for (k, (amount, tint)) in mods.iter().enumerate() {
        let x = slot.right() + 1.0 - 2.5 * k as f32;
        let to = |v: f32| slot.top() + CAP / 2.0 + v.clamp(0.0, 1.0) * travel;
        painter.line_segment([pos2(x, to(param.value)), pos2(x, to(param.value + amount))], Stroke::new(1.5_f32, *tint));
    }
    if automated.is_some() {
        painter.circle_filled(pos2(cap.center().x, slot.top() + param.value * travel + CAP / 2.0), 2.0, theme::contrast_text(color));
    }
    let active = response.hovered() || response.dragged();
    painter.text(pos2(rect.center().x, rect.top() + 9.0), Align2::CENTER_CENTER, if active { param.format(shown) } else { name.to_string() }, FontId::proportional(10.5), if active { theme::text() } else { theme::text_dim() });
    response
}

/// A row of `table` for `param`, its name at the start and its value at the end: a switch or a
/// choice to click where it has names for its values, else a bar to drag. `automated`, `mods` and
/// `editable` are as for `knob_labeled`, each modulator's reach a line along the row's foot.
pub fn param_row(table: &mut Table<'_>, param: &mut Param, automated: Option<f32>, accent: Color32, mods: &[(f32, Color32)], editable: bool) -> Response {
    let name = param.name.clone();
    param_cell(table.ui(), param, &name, automated, accent, mods, editable)
}

/// The same across the rest of `ui`'s row (a cell of `columns`), going by `name` there, or by none
/// where its row and column say what it is: a number is a whole one then, in the middle, and none a dot.
pub fn param_cell(ui: &mut Ui, param: &mut Param, name: &str, automated: Option<f32>, accent: Color32, mods: &[(f32, Color32)], editable: bool) -> Response {
    let choices = param.labels.len();
    let sense = if choices >= 2 && editable { Sense::click() } else { Sense::click_and_drag() };
    let (rect, mut response) = ui.allocate_exact_size(vec2(ui.available_width(), theme::ROW_H), sense);
    if editable {
        let mut to = None;
        match choices {
            2 if response.clicked() => to = Some(if param.value >= 0.5 { 0.0 } else { 1.0 }),
            2 => {}
            n if n > 2 => Dropdown::new("choices").list(&response, |ui| {
                let current = param.denormalize(param.value).round() as usize;
                for (i, label) in param.labels.iter().enumerate() {
                    if menu_choice(ui, current == i, label).clicked() {
                        to = Some(param.normalize(i as f32));
                    }
                }
            }),
            _ if response.double_clicked() => to = Some(param.default),
            _ if response.dragged() => {
                let fine = if crate::keymap::active(ui, crate::keymap::Action::Fine) { 0.1 } else { 1.0 };
                to = Some((param.value + response.drag_delta().x / rect.width() * fine).clamp(0.0, 1.0));
            }
            _ => {}
        }
        if let Some(to) = to {
            param.value = to;
            response.mark_changed();
        }
    }
    let pointed = response.hovered() || response.dragged();
    if pointed {
        ui.ctx().set_cursor_icon(if choices >= 2 { CursorIcon::PointingHand } else { CursorIcon::ResizeHorizontal });
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::panel());
    let shown = automated.unwrap_or(param.value);
    let mut color = theme::text_dim();
    // What is at the row's end, and how far that leaves room for the value.
    let end = match choices {
        2 => {
            let on = shown >= 0.5;
            let pill = Rect::from_center_size(pos2(rect.right() - 18.0, rect.center().y), vec2(24.0, 12.0));
            painter.rect_filled(pill, pill.height() / 2.0, if on { accent.gamma_multiply(0.85) } else { theme::grid_beat() });
            let knob = if on { pill.right() - 6.0 } else { pill.left() + 6.0 };
            painter.circle_filled(pos2(knob, pill.center().y), 4.5, if on { theme::text() } else { theme::text_dim() });
            pill.left() - 6.0
        }
        n if n > 2 => {
            if pointed {
                color = theme::text();
            }
            dropdown_arrow(&painter, rect, color)
        }
        _ => {
            let bar = Rect::from_min_max(rect.min, pos2(rect.left() + rect.width() * shown, rect.bottom()));
            painter.rect_filled(bar, 0.0, accent.gamma_multiply(if automated.is_some() { 0.35 } else { 0.25 }));
            rect.right() - 5.0
        }
    };
    painter.text(pos2(rect.left() + 5.0, rect.center().y), Align2::LEFT_CENTER, name, FontId::proportional(10.5), theme::text());
    if name.is_empty() && choices == 0 {
        let value = param.denormalize(shown).round();
        let (text, color) = if value == 0.0 { ("·".into(), color) } else { (format!("{value:.0}"), theme::text()) };
        painter.text(rect.center(), Align2::CENTER_CENTER, text, FontId::monospace(10.0), color);
    } else {
        painter.text(pos2(end, rect.center().y), Align2::RIGHT_CENTER, param.format(shown), FontId::monospace(10.0), color);
    }
    let x = |v: f32| rect.left() + rect.width() * v.clamp(0.0, 1.0);
    for (k, (amount, tint)) in mods.iter().enumerate() {
        let y = rect.bottom() - 1.5 - k as f32 * 2.5;
        painter.line_segment([pos2(x(param.value), y), pos2(x(param.value + amount), y)], Stroke::new(2.0_f32, *tint));
    }
    if !mods.is_empty() {
        painter.vline(x(param.value), rect.y_range(), Stroke::new(1.0_f32, theme::text_dim()));
    }
    outline(&painter, rect);
    param_info(ui, &response, param);
    response
}

/// How near a handle the pointer takes hold of it.
const HANDLE_REACH: f32 = 9.0;

/// A handle of a graph: what dragging it sets, and where it is.
#[derive(Clone, Copy)]
pub struct Handle<'a, K> {
    pub sets: K,
    pub name: &'a str,
    at: Pos2,
    color: Color32,
    bends: bool,
    reach: f32,
    area: Option<&'a [Pos2]>,
}

impl<'a, K> Handle<'a, K> {
    pub fn new(sets: K, name: &'a str, at: Pos2, color: Color32) -> Self {
        Self { sets, name, at, color, bends: false, reach: HANDLE_REACH, area: None }
    }

    /// All inside a line round (`area`) is taken hold of, where no other is in reach. It has no dot.
    pub fn area(sets: K, name: &'a str, area: &'a [Pos2]) -> Self {
        Self { area: Some(area), ..Self::new(sets, name, Pos2::ZERO, Color32::TRANSPARENT) }
    }

    /// How far `p` is from it, as far as it reaches.
    fn near(&self, p: Pos2) -> Option<f32> {
        match self.area {
            Some(area) => inside(area, p).then_some(self.reach),
            None => Some(self.at.distance(p)).filter(|d| *d <= self.reach),
        }
    }

    /// It bends the line it is on, where others are where one ends: a ring, not a dot.
    pub fn bends(self) -> Self {
        Self { bends: true, ..self }
    }

    /// It is taken hold of from anywhere in the graph no other is nearer to, one too small to aim in.
    pub fn anywhere(self) -> Self {
        Self { reach: f32::INFINITY, ..self }
    }
}

/// Whether `p` is inside the closed line through `area`.
fn inside(area: &[Pos2], p: Pos2) -> bool {
    let sides = area.iter().zip(area.iter().cycle().skip(1));
    sides.filter(|(a, b)| (a.y > p.y) != (b.y > p.y) && p.x < a.x + (b.x - a.x) * (p.y - a.y) / (b.y - a.y)).count() % 2 == 1
}

/// What the pointer does with a graph's handles.
pub struct Held<'a, K> {
    /// The one it drags, or else is on.
    pub on: Option<Handle<'a, K>>,
    /// Where it drags that to.
    to: Option<Pos2>,
}

impl<K: Copy> Held<'_, K> {
    /// What is being set, and where its handle is dragged to.
    pub fn dragged(&self) -> Option<(K, Pos2)> {
        Some((self.on?.sets, self.to?))
    }
}

/// What is dropped on `area`, if a `T` (a clip, a file) was. While one is held over it, a line in
/// `color` round it says it would be taken.
pub fn dropped<T: std::any::Any + Send + Sync>(area: &Response, color: Color32) -> Option<std::sync::Arc<T>> {
    if area.dnd_hover_payload::<T>().is_some() {
        let painter = area.ctx.layer_painter(area.layer_id).with_clip_rect(area.interact_rect);
        painter.rect_stroke(area.rect, 0.0, Stroke::new(2.0_f32, color), egui::StrokeKind::Inside);
    }
    released::<T>(area)
}

/// What is let go of over `area`, if a `T` was: what is of another kind stays for whatever takes
/// that, where egui's own `dnd_release_payload` would drop it.
pub fn released<T: std::any::Any + Send + Sync>(area: &Response) -> Option<std::sync::Arc<T>> {
    area.dnd_hover_payload::<T>()?;
    area.dnd_release_payload::<T>()
}

/// The path of the file `dropped` on `area` from the browser, or made of a clip dropped there, if
/// one was.
pub fn file_drop(area: &Response, color: Color32) -> Option<std::path::PathBuf> {
    dropped::<FileDrag>(area, color).map(|file| file.0.clone()).or_else(|| super::clip_drop::files(area, color).into_iter().next())
}

/// The files dropped on `area`: one from the browser or a folder of them, those made of clips, or any
/// from outside the app.
pub fn files_drop(area: &Response, color: Color32) -> Vec<std::path::PathBuf> {
    let ctx = &area.ctx;
    let (pointer, hovers, files) = ctx.input(|i| (i.pointer.latest_pos(), !i.raw.hovered_files.is_empty(), i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect::<Vec<_>>()));
    if pointer.is_some_and(|p| area.interact_rect.contains(p) && ctx.layer_id_at(p) == Some(area.layer_id)) {
        if hovers {
            ctx.layer_painter(area.layer_id).with_clip_rect(area.interact_rect).rect_stroke(area.rect, 0.0, Stroke::new(2.0_f32, color), egui::StrokeKind::Inside);
        }
        if !files.is_empty() {
            return files;
        }
    }
    let one = dropped::<FileDrag>(area, color).map(|file| file.0.clone()).or_else(|| dropped::<FolderDrag>(area, color).map(|folder| folder.0.clone()));
    one.map_or_else(|| super::clip_drop::files(area, color), |path| vec![path])
}

/// The handles of a graph, dragged by the pointer `graph` takes, which takes hold of the nearest in
/// reach; of two in the same place, the first. While the pointer is on one, the graph is called by it.
pub fn handles<'a, K: Copy + PartialEq + Send + Sync + 'static>(painter: &egui::Painter, graph: &Response, handles: &[Handle<'a, K>]) -> Held<'a, K> {
    const BUTTON: egui::PointerButton = egui::PointerButton::Primary;
    let ctx = &graph.ctx;
    let nearest = |p: Pos2| {
        let near = handles.iter().filter_map(|h| Some((h, h.near(p)?)));
        near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(h, _)| h.sets)
    };
    let key = graph.id.with("held");
    if graph.drag_started_by(BUTTON) {
        let taken = ctx.input(|i| i.pointer.press_origin()).and_then(nearest);
        ctx.data_mut(|d| d.insert_temp(key, taken));
    }
    let dragging = graph.dragged_by(BUTTON);
    let on = match dragging || graph.drag_stopped_by(BUTTON) {
        true => ctx.data(|d| d.get_temp::<Option<K>>(key)).flatten(),
        false => graph.hover_pos().and_then(nearest),
    };
    let on = on.and_then(|on| handles.iter().find(|h| h.sets == on)).copied();
    if on.is_some() {
        ctx.set_cursor_icon(if dragging { CursorIcon::Grabbing } else { CursorIcon::Grab });
    }
    for h in handles.iter().rev().filter(|h| h.area.is_none()) {
        let lit = on.is_some_and(|on| on.sets == h.sets);
        let radius = if lit { 6.0 } else { 4.5 };
        if h.bends {
            painter.circle_stroke(h.at, radius, Stroke::new(2.0_f32, h.color));
        } else {
            painter.circle(h.at, radius, h.color, Stroke::new(1.0_f32, theme::bg()));
        }
        if lit {
            painter.circle_stroke(h.at, radius + 3.0, Stroke::new(1.0_f32, h.color.gamma_multiply(0.5)));
        }
    }
    if let Some(on) = on {
        name_area(graph, &format!("Handle of {}", on.name));
    }
    Held { on, to: graph.interact_pointer_pos().filter(|_| dragging) }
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
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), *on, label));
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

/// A `chip` for `param`, one that is off or on, showing `automated` where automation and modulators have
/// it; it leaves it alone when not `editable`.
pub fn param_chip(ui: &mut Ui, param: &mut Param, automated: Option<f32>, label: &str, color: Color32, editable: bool) -> Response {
    let mut on = automated.unwrap_or(param.value) >= 0.5;
    let response = chip(ui, &mut on, label, color);
    param_info(ui, &response, param);
    if editable && response.clicked() {
        param.value = if param.value >= 0.5 { 0.0 } else { 1.0 };
    }
    response
}

/// How wide a `flat_button` is.
enum Wide {
    /// As its text, with room round it, and this at least.
    Text(f32),
    /// As its text, with this much room round it.
    Padded(f32),
    /// As the rest of its row.
    Rest,
}

/// How much wider a button is than its text.
const BUTTON_PAD: f32 = 20.0;

/// The thin line between cells, and round what they are in.
fn line() -> Stroke {
    Stroke::new(1.0_f32, theme::separator())
}

/// What a cell is tinted with while it is pointed at.
fn hover_tint() -> Color32 {
    theme::hover().gamma_multiply(0.6)
}

/// How tall the cells of `ui`'s row are, which is the row's to say: a table's are `theme::ROW_H`, a
/// `bar`'s as tall as it is. It is in the spacing `ui` hands down, where egui's own fields find it.
fn row_h(ui: &Ui) -> f32 {
    ui.spacing().interact_size.y
}

/// A flat button as tall as its row: square, tinted when hovered, and when selected tinted with a
/// line of `accent` along its foot. At a row's end it is left out where there is no room for it.
fn flat_button(ui: &mut Ui, selected: bool, text: egui::WidgetText, wide: Wide, accent: Color32) -> Response {
    // Where a popup is measured, what fills a row is as wide as its text, as the row is yet to be.
    let room = matches!(wide, Wide::Rest).then(|| ui.available_width()).filter(|_| !ui.is_sizing_pass());
    let galley = text.into_galley(ui, Some(egui::TextWrapMode::Truncate), room.map_or(f32::INFINITY, |room| room - 4.0), egui::TextStyle::Button);
    let own = galley.size().x + BUTTON_PAD;
    let width = match wide {
        Wide::Padded(pad) => galley.size().x.ceil() + pad,
        Wide::Text(least) => own.max(least),
        Wide::Rest => room.unwrap_or(own),
    };
    if from_end(ui) && width > ui.available_width() {
        return left_out(ui);
    }
    let size = vec2(width, row_h(ui).max(galley.size().y + 4.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), selected, galley.text()));
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 0.0, theme::selection());
        edge(painter, rect, Edge::Bottom, accent);
    } else if response.hovered() && ui.is_enabled() {
        painter.rect_filled(rect, 0.0, hover_tint());
    }
    let color = match (ui.is_enabled(), selected || response.hovered()) {
        (false, _) => theme::text_dim().gamma_multiply(0.5),
        (true, true) => theme::text(),
        (true, false) => theme::text_dim(),
    };
    painter.galley(rect.center() - galley.size() / 2.0, galley, color);
    sides(ui, rect);
    response
}

/// The lines at the sides of `cell`, each shared with the cell there (and drawn again by it, as a
/// cell that is tinted is over the line before it).
fn sides(ui: &Ui, cell: Rect) {
    for x in [cell.left() + 0.5, cell.right() - 0.5] {
        ui.painter().vline(x, cell.y_range(), line());
    }
}

/// Whether `ui` is laid out from its row's end (see `at_end`).
fn from_end(ui: &Ui) -> bool {
    ui.layout().main_dir() == egui::Direction::RightToLeft
}

/// What stands for a control that has no room at its row's end: nothing is drawn, and nothing done
/// to it.
fn left_out(ui: &mut Ui) -> Response {
    let id = ui.next_auto_id();
    ui.skip_ahead_auto_ids(1);
    ui.interact(Rect::from_min_size(ui.cursor().right_top(), egui::Vec2::ZERO), id, Sense::hover())
}

/// A bar filling `rect` (the app's at the top), `id_salt` telling it from others in `ui`: a row of the
/// same cells as a table's, as tall as the bar is, `add` putting them in from its start. What fills
/// the rest of a table's row does so here too, but for drop-downs and text fields, which are as wide
/// as what they say. A line closes it off from what is under it.
pub fn bar<R>(ui: &mut Ui, id_salt: impl std::hash::Hash, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    bar_in(ui, id_salt, rect, theme::header(), add)
}

/// The `bar` over a panel: its tabs, and what it shows.
pub fn panel_bar<R>(ui: &mut Ui, id_salt: impl std::hash::Hash, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    // Its ends lie on the lines beside the panel, as those of the tables under it do.
    let inner = bar_in(ui, id_salt, rect.shrink2(vec2(1.0, 0.0)), theme::panel_dark(), add);
    sides(ui, rect);
    inner
}

/// The `bar` in the corner beside a ruler, over the names of what is along it.
pub fn corner<R>(ui: &mut Ui, id_salt: impl std::hash::Hash, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    let inner = bar(ui, id_salt, rect, add);
    ui.painter().vline(rect.right() - 0.5, rect.y_range(), line());
    inner
}

fn bar_in<R>(ui: &mut Ui, id_salt: impl std::hash::Hash, rect: Rect, fill: Color32, add: impl FnOnce(&mut Ui) -> R) -> R {
    // The lines at its ends are those of what is beside it: its cells' own lie over them, cut off.
    let cells = egui::UiBuilder::new().id_salt(id_salt).max_rect(rect.expand2(vec2(1.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center));
    let mut ui = ui.new_child(cells);
    ui.set_clip_rect(rect.intersect(ui.clip_rect()));
    ui.painter().rect_filled(rect, 0.0, fill);
    let style = ui.style_mut();
    style.text_styles.insert(egui::TextStyle::Body, FontId::proportional(BAR_TEXT));
    style.text_styles.insert(egui::TextStyle::Button, FontId::proportional(BAR_TEXT));
    style.text_styles.insert(egui::TextStyle::Monospace, FontId::monospace(BAR_TEXT));
    style.spacing.interact_size.y = rect.height();
    style.spacing.item_spacing.x = -1.0;
    style.spacing.button_padding.x = 10.0;
    style.visuals.clip_rect_margin = 0.0;
    style.always_scroll_the_only_direction = true;
    // Its texts are no more picked up than its buttons': the pointer is the bar's own there.
    style.interaction.selectable_labels = false;
    // egui's own fields (numbers, drop-downs) are as flat as its buttons.
    let widgets = &mut style.visuals.widgets;
    for (state, tint) in [(&mut widgets.inactive, Color32::TRANSPARENT), (&mut widgets.hovered, hover_tint()), (&mut widgets.active, hover_tint()), (&mut widgets.open, theme::selection())] {
        state.weak_bg_fill = tint;
        state.bg_stroke = Stroke::NONE;
    }
    let inner = add(&mut ui);
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, line());
    frame_typed_in(&ui);
    inner
}

/// The field being typed in, if one is.
pub fn typed_in(ctx: &egui::Context) -> Option<egui::Id> {
    ctx.memory(|m| m.focused()).filter(|id| egui::TextEdit::load_state(ctx, *id).is_some())
}

/// Draws the frame of the field in `ui` that is being typed in, if one is, once more: the cells after
/// it have drawn the lines they share with it over that.
fn frame_typed_in(ui: &Ui) {
    let Some(field) = typed_in(ui.ctx()).and_then(|id| ui.ctx().read_response(id)) else { return };
    if field.layer_id == ui.layer_id() && ui.min_rect().contains_rect(field.interact_rect) {
        let painter = ui.painter().with_clip_rect(field.interact_rect);
        painter.rect_stroke(field.rect, 0.0, ui.visuals().selection.stroke, egui::StrokeKind::Inside);
    }
}

/// The cell before a lane (a track's automation, a clip's slices, the song's overview) that names it,
/// filling `rect`, with a line of its `color` at its start if what is in the lane has one. Its own
/// line is the lane's, along its top.
pub fn lane_name(ui: &mut Ui, id: egui::Id, rect: Rect, color: Option<Color32>, name: &str) -> Response {
    let response = ui.interact(rect, id, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, ui.is_enabled(), name));
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::panel());
    if let Some(color) = color {
        painter.rect_filled(rect.with_max_x(rect.left() + 3.0), 0.0, color);
    }
    small_text(&painter, rect.shrink2(vec2(INDENT, 0.0)).with_max_x(rect.right() - 3.0), name, theme::text_dim());
    painter.hline(rect.x_range(), rect.top() + 0.5, line());
    response
}

/// Text at the start of `room` in a small cell of a grid or beside a lane: to fit it is smaller, down
/// to the size of a heading, before it is cut short with "…".
fn small_text(painter: &egui::Painter, room: Rect, text: &str, color: Color32) {
    let natural = painter.layout_no_wrap(text.to_string(), FontId::proportional(NOTE_TEXT), color).size().x;
    let size = if natural > room.width() { (NOTE_TEXT * room.width() / natural).max(9.0) } else { NOTE_TEXT };
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room.width());
    let galley = painter.layout_job(job);
    painter.galley(pos2(room.left(), room.center().y - galley.size().y / 2.0), galley, color);
}

/// Puts the cells `add` adds in the rest of a bar's row. Where there are more than it has room for
/// they are scrolled sideways, with the wheel too.
pub fn scrolled<R>(ui: &mut Ui, id_salt: impl std::hash::Hash, add: impl FnOnce(&mut Ui) -> R) -> egui::scroll_area::ScrollAreaOutput<R> {
    egui::ScrollArea::horizontal()
        .id_salt(id_salt)
        // Up to the line of what is after them.
        .max_width(ui.available_width() - 1.0)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .auto_shrink([false, false])
        // Where a bar is the window's title bar, dragging it moves the window.
        .scroll_source(egui::scroll_area::ScrollSource { drag: !cfg!(any(target_os = "macos", windows)), ..Default::default() })
        .show(ui, |ui| ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), add).inner)
}

/// How wide a `dot` is with the space after it.
const DOT_W: f32 = 12.0;

/// A dot in the colour of whom or what stands beside it, from `left` on.
fn dot(painter: &egui::Painter, left: Pos2, color: Color32) {
    painter.circle_filled(left + vec2(3.5, 0.0), 3.5, color);
}

/// One of a panel's tabs, or of a set of layouts: a `segment` with its label in capitals.
pub fn tab_button(ui: &mut Ui, selected: bool, label: &str) -> Response {
    let text = egui::RichText::new(label.to_uppercase()).size(TAB_TEXT).strong();
    flat_button(ui, selected, text.into(), Wide::Text(0.0), theme::accent())
}

/// A number to drag or type among the cells of a row, as wide as it is written (`fill` is for one
/// that takes the rest of its row).
pub fn number_cell(ui: &mut Ui, number: egui::DragValue<'_>) -> Response {
    let cell = ui.add(number);
    sides(ui, cell.rect);
    cell
}

/// A colour to pick, filling a cell of a row: a click on it opens egui's picker.
pub fn color_cell(ui: &mut Ui, color: &mut Color32, alpha: egui::color_picker::Alpha) -> Response {
    let cell = egui::color_picker::color_edit_button_srgba(ui, color, alpha);
    sides(ui, cell.rect);
    cell
}

/// One of a row's buttons, one of its choices, or a switch on its own.
pub fn segment(ui: &mut Ui, selected: bool, text: impl Into<String>) -> Response {
    flat_button(ui, selected, text.into().into(), Wide::Text(0.0), theme::accent())
}

/// A `segment` with a picture called `name`, which `draw` draws in the square it is given in the colour
/// a text would have.
pub fn icon_segment(ui: &mut Ui, selected: bool, name: &str, draw: impl FnOnce(&egui::Painter, Rect, Color32)) -> Response {
    let response = flat_button(ui, selected, "".into(), Wide::Text(ICON + BUTTON_PAD), theme::accent());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), selected, name));
    let color = if selected || response.hovered() { theme::text() } else { theme::text_dim() };
    draw(ui.painter(), Rect::from_center_size(response.rect.center(), vec2(ICON, ICON)), color);
    response
}

/// How wide and tall the picture of an `icon_segment` is.
const ICON: f32 = 14.0;

/// A `segment` with its text in `color`, which says how something goes (the audio, a recording).
pub fn status_segment(ui: &mut Ui, selected: bool, text: impl Into<String>, color: Color32) -> Response {
    flat_button(ui, selected, egui::RichText::new(text).color(color).into(), Wide::Text(0.0), theme::accent())
}

/// A `segment` for someone or something with a colour, which a dot before its text shows.
pub fn segment_of(ui: &mut Ui, color: Color32, text: &str) -> Response {
    let mut job = egui::text::LayoutJob::default();
    let font = egui::TextStyle::Button.resolve(ui.style());
    job.append(text, DOT_W, egui::TextFormat { font_id: font, color: Color32::PLACEHOLDER, valign: egui::Align::Center, ..Default::default() });
    let response = flat_button(ui, false, job.into(), Wide::Text(0.0), theme::accent());
    dot(ui.painter(), pos2(response.rect.left() + 10.0, response.rect.center().y), color);
    response
}

/// A `segment` whose selection is marked in `accent`, for editors with colours of their own.
pub fn segment_in(ui: &mut Ui, selected: bool, text: impl Into<String>, accent: Color32) -> Response {
    flat_button(ui, selected, text.into().into(), Wide::Text(0.0), accent)
}

/// A `segment` taking the rest of `ui`'s row (a cell of `columns`, the last of a row's buttons), its
/// text cut short with "…" where that is too narrow for it.
pub fn fill_segment(ui: &mut Ui, selected: bool, text: impl Into<String>) -> Response {
    flat_button(ui, selected, text.into().into(), Wide::Rest, theme::accent())
}

/// A `fill_segment` whose selection is marked in `accent`.
pub fn fill_segment_in(ui: &mut Ui, selected: bool, text: impl Into<String>, accent: Color32) -> Response {
    flat_button(ui, selected, text.into().into(), Wide::Rest, accent)
}

/// A `segment` showing `on_text` while `on` (and marked) and `off_text` otherwise (a play button's
/// ▶ and ⏸), as wide as the wider so that it keeps its place as it flips.
pub fn toggle_segment(ui: &mut Ui, on: bool, on_text: &str, off_text: &str) -> Response {
    let width = text_width(ui, on_text).max(text_width(ui, off_text)) + 20.0;
    flat_button(ui, on, (if on { on_text } else { off_text }).into(), Wide::Text(width), theme::accent())
}

/// A column's heading: dim small text in the middle of the rest of `ui`'s row (a cell of
/// `columns`).
pub fn column_heading(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), row_h(ui)), Sense::hover());
    let painter = ui.painter();
    painter.text(rect.center(), Align2::CENTER_CENTER, text, egui::TextStyle::Small.resolve(ui.style()), theme::text_dim());
    sides(ui, rect);
}

/// `n` cells of one width across the rest of `ui`'s row, a point over one another so that they
/// share their lines: `add` fills cell `k` as it would a row (with a `fill_segment`, a drop-down, a
/// `column_heading`, a menu's choice). The last takes what rounding leaves.
pub fn columns(ui: &mut Ui, n: usize, mut add: impl FnMut(&mut Ui, usize)) {
    let (width, height, row) = (ui.available_width(), row_h(ui), egui::Layout::left_to_right(egui::Align::Center));
    let w = ((width + n as f32 - 1.0) / n as f32).floor();
    ui.allocate_ui_with_layout(vec2(width, height), row, |ui| {
        ui.spacing_mut().item_spacing.x = -1.0;
        mark_row(ui);
        for k in 0..n {
            let w = if k + 1 == n { ui.available_width() } else { w };
            ui.allocate_ui_with_layout(vec2(w, height), row, |ui| {
                let cell = ui.max_rect();
                add(ui, k);
                ui.expand_to_include_rect(cell);
            });
        }
    });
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

/// Lays out a row of segments sharing the lines between them, wrapping when it runs out of width, in
/// a thin frame.
pub fn segments<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let row = ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(-1.0, 0.0);
        add(ui)
    });
    outline(ui.painter(), row.response.rect);
    row.inner
}

/// How much room `labels` leave round each to be in one row: as much as any button has, or less where
/// that is too much, but where even the least is, for they wrap then.
fn snug(ui: &Ui, labels: &[&str]) -> f32 {
    const LEAST: f32 = 7.0;
    let words: f32 = labels.iter().map(|label| text_width(ui, label).ceil()).sum();
    // They lie a point over one another, all but the first.
    let left = ((ui.available_width() - 1.0 - words) / labels.len().max(1) as f32).floor() + 1.0;
    if left >= LEAST { left.min(BUTTON_PAD) } else { BUTTON_PAD }
}

/// `labels` to choose from as `segments`, in one row where they fit closer together, `current` marked
/// in `accent`. Says which other was clicked.
pub fn choices(ui: &mut Ui, labels: &[&str], current: usize, accent: Color32) -> Option<usize> {
    let pad = snug(ui, labels);
    segments(ui, |ui| {
        let mut picked = None;
        for (i, label) in labels.iter().enumerate() {
            if flat_button(ui, i == current, (*label).into(), Wide::Padded(pad), accent).clicked() && i != current {
                picked = Some(i);
            }
        }
        picked
    })
}

/// What a menu row shows at its end.
enum MenuEnd<'a> {
    Nothing,
    Shortcut(&'a str),
    /// An arrow: the row opens a submenu, and stays lit while it is open.
    Submenu,
}

/// The arrow at the end of a submenu's row.
const SUBMENU_ARROW: f32 = 8.0;

/// A row of a menu, a dropdown's list or a popup: the menu's full width and one row high, with a
/// thin line under it and a tint when hovered or `keyed` (the keys have gone to it); when
/// `selected`, tinted with an accent bar at its start. Rows sit with no space between, so this sets the menu's spacing so.
fn menu_row(ui: &mut Ui, text: egui::WidgetText, selected: bool, keyed: bool, end: MenuEnd) -> Response {
    ui.spacing_mut().item_spacing.y = 0.0;
    let galley = text.into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Button);
    let hint = match end {
        MenuEnd::Shortcut(s) => Some(ui.painter().layout_no_wrap(s.to_string(), egui::TextStyle::Small.resolve(ui.style()), theme::text_dim())),
        _ => None,
    };
    let trailing = match (&end, &hint) {
        (_, Some(h)) => h.size().x + 24.0,
        (MenuEnd::Submenu, _) => SUBMENU_ARROW + 24.0,
        _ => 0.0,
    };
    // In a cell it fills that, which is as wide as its text at least: a menu is measured by its rows.
    let own = galley.size().x + 24.0 + trailing;
    let width = if fills_row(ui) { ui.available_width().max(own) } else { own };
    let (rect, response) = ui.allocate_at_least(vec2(width, theme::ROW_H), Sense::click());
    let painter = ui.painter();
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, selected, galley.text()));
    let open = matches!(end, MenuEnd::Submenu) && egui::Popup::is_id_open(ui.ctx(), egui::containers::menu::SubMenu::id_from_widget_id(response.id));
    let lit = enabled && (response.hovered() || open || keyed);
    row_fill(painter, rect, selected, lit, theme::accent());
    let color = if !enabled { theme::text_dim().gamma_multiply(0.5) } else if selected || lit { theme::text() } else { theme::text_dim() };
    painter.galley(pos2(rect.left() + 10.0, rect.center().y - galley.size().y / 2.0), galley, color);
    if let Some(hint) = hint {
        painter.galley(pos2(rect.right() - 10.0 - hint.size().x, rect.center().y - hint.size().y / 2.0), hint, theme::text_dim());
    }
    if matches!(end, MenuEnd::Submenu) {
        let (x, y, h) = (rect.right() - 10.0, rect.center().y, SUBMENU_ARROW / 2.0);
        let points = vec![pos2(x - h, y - h), pos2(x, y), pos2(x - h, y + h)];
        painter.add(egui::Shape::line(points, Stroke::new(1.5_f32, color)));
    }
    painter.hline(rect.x_range(), rect.bottom() - 0.5, line());
    response
}

/// A row in a menu that opens `content` beside it as a submenu while it is hovered (or clicked).
pub fn submenu<R>(ui: &mut Ui, text: impl Into<String>, content: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    submenu_holding(ui, false, text, content)
}

/// A `submenu` that is marked where it `holds` the one chosen.
pub fn submenu_holding<R>(ui: &mut Ui, holds: bool, text: impl Into<String>, content: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let response = menu_row(ui, text.into().into(), holds, false, MenuEnd::Submenu);
    egui::containers::menu::SubMenu::new().show(ui, &response, content).map(|r| r.inner)
}

/// An action in a menu.
pub fn menu_item(ui: &mut Ui, text: impl Into<String>) -> Response {
    menu_row(ui, text.into().into(), false, false, MenuEnd::Nothing)
}

/// An action in a menu with its shortcut at the end of the row.
pub fn menu_item_shortcut(ui: &mut Ui, text: impl Into<String>, shortcut: &str) -> Response {
    menu_row(ui, text.into().into(), false, false, MenuEnd::Shortcut(shortcut))
}

/// An option in a menu or a dropdown's list, marked when it is the one chosen. In a drop-down's list
/// the keys go to it too: one they pick is clicked, as by the pointer.
pub fn menu_choice(ui: &mut Ui, selected: bool, text: impl Into<String>) -> Response {
    let text = text.into();
    let keyed = if ui.is_enabled() { keyed_choice(ui.ctx(), &text, selected) } else { Keyed::default() };
    let mut response = menu_row(ui, text.into(), selected, keyed.lit, MenuEnd::Nothing);
    if keyed.picked {
        // As egui marks a click by keys on a widget that has the focus.
        response.flags.insert(egui::response::Flags::FAKE_PRIMARY_CLICKED);
    }
    if let Some(align) = keyed.shown {
        response.scroll_to_me(align);
    }
    response
}

/// A `menu_choice` with more of them further in, which `content` adds in a submenu beside it while it
/// is pointed at; `holds` marks it as well when the one chosen is there.
pub fn menu_choice_into(ui: &mut Ui, selected: bool, holds: bool, text: impl Into<String>, content: impl FnOnce(&mut Ui)) -> Response {
    let text = text.into();
    let keyed = if ui.is_enabled() { keyed_choice(ui.ctx(), &text, selected) } else { Keyed::default() };
    let mut response = menu_row(ui, text.into(), selected || holds, keyed.lit, MenuEnd::Submenu);
    if let Some(align) = keyed.shown {
        response.scroll_to_me(align);
    }
    // The keys go through the list it is in, not on into the submenu.
    let list = ui.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Option<ListDrawn>>(list_drawn_id())));
    egui::containers::menu::SubMenu::new().show(ui, &response, content);
    ui.data_mut(|d| d.insert_temp(list_drawn_id(), list));
    if keyed.picked {
        response.flags.insert(egui::response::Flags::FAKE_PRIMARY_CLICKED);
    }
    // A click on what opens a submenu closes nothing by itself.
    if response.clicked() {
        ui.close();
    }
    response
}

/// A `menu_choice` that sets `current` to `value` when picked.
pub fn menu_value<T: PartialEq>(ui: &mut Ui, current: &mut T, value: T, text: impl Into<String>) -> Response {
    let mut response = menu_choice(ui, *current == value, text);
    if response.clicked() && *current != value {
        *current = value;
        response.mark_changed();
    }
    response
}

/// Says more about `row`, one of a list in `ui`, while it is pointed at: beside the list, leaving
/// the rows around it in view.
pub fn hint_beside(ui: &Ui, row: &Response, text: &str) {
    let mut hint = egui::Tooltip::for_enabled(row);
    let across = Rect::from_x_y_ranges(ui.max_rect().x_range(), row.rect.y_range());
    hint.popup = hint.popup.anchor(across).align(egui::RectAlign::RIGHT_START).align_alternatives(&[egui::RectAlign::LEFT_START]);
    hint.show(|ui| ui.label(text));
}

/// A heading over a group of menu rows: a row of dim small text that does nothing.
pub fn menu_heading(ui: &mut Ui, text: &str) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let (rect, _) = ui.allocate_at_least(vec2(0.0, theme::ROW_H), Sense::hover());
    let font = egui::TextStyle::Small.resolve(ui.style());
    ui.painter().text(pos2(rect.left() + 10.0, rect.center().y), Align2::LEFT_CENTER, text.to_uppercase(), font, theme::text_dim());
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, line());
}

/// What a `ListRow` shows before its label.
enum Lead<'a> {
    Nothing,
    /// A folder's arrow, pointing down when it is open.
    Fold(bool),
    /// A tag saying what kind the entry is, in its kind's colour.
    Badge(&'a str, Color32),
}

/// An entry of a list in a panel (a track's lanes, the browser's files, the history's steps, a
/// device's outputs): one row high across the list, outlined as a table's rows are, tinted when
/// hovered and, when it is the one chosen, with a bar of the accent at its start. Its label may
/// have a detail at its end (a count, a time) and something before it saying what it is.
pub struct ListRow<'a> {
    label: &'a str,
    detail: String,
    by: Option<(&'a str, Color32)>,
    lead: Lead<'a>,
    indent: f32,
    selected: bool,
    dim: bool,
    accent: Color32,
    sense: Sense,
    picture: Option<&'a Picture<'a>>,
}

/// What draws a small picture in the rectangle it is given.
pub type Picture<'a> = dyn Fn(&egui::Painter, Rect) + 'a;

/// How wide the small picture at the end of a `ListRow` is.
const ROW_PICTURE_W: f32 = 84.0;

impl<'a> ListRow<'a> {
    pub fn new(label: &'a str) -> Self {
        Self { label, detail: String::new(), by: None, lead: Lead::Nothing, indent: 0.0, selected: false, dim: false, accent: theme::accent(), sense: Sense::click(), picture: None }
    }

    /// A small picture of what it is (a clip's notes or wave) at its end, after its detail, which
    /// `draw` draws in the rectangle it is given.
    pub fn picture(self, draw: &'a Picture<'a>) -> Self {
        Self { picture: Some(draw), ..self }
    }

    /// Whether it is the one chosen.
    pub fn selected(self, selected: bool) -> Self {
        Self { selected, ..self }
    }

    /// Text at its end saying more about it.
    pub fn detail(self, detail: impl Into<String>) -> Self {
        Self { detail: detail.into(), ..self }
    }

    /// Who made it, someone else in their colour, before its detail.
    pub fn by(self, name: &'a str, color: Color32) -> Self {
        Self { by: Some((name, color)), ..self }
    }

    /// A folder, open or not.
    pub fn fold(self, open: bool) -> Self {
        Self { lead: Lead::Fold(open), ..self }
    }

    /// An entry of the kind `badge` names.
    pub fn badge(self, badge: &'a str, color: Color32) -> Self {
        Self { lead: Lead::Badge(badge, color), ..self }
    }

    /// Room before it, for its depth in a tree or what is drawn there over it.
    pub fn indent(self, indent: f32) -> Self {
        Self { indent, ..self }
    }

    /// Whether it is empty or off to one side (a chain with nothing in it, a step not on the way
    /// back), its label dim until it is pointed at.
    pub fn dim(self, dim: bool) -> Self {
        Self { dim, ..self }
    }

    /// The accent of an editor with colours of its own.
    pub fn accent(self, accent: Color32) -> Self {
        Self { accent, ..self }
    }

    /// How it is used, when it is dragged as well as clicked.
    pub fn sense(self, sense: Sense) -> Self {
        Self { sense, ..self }
    }

    pub fn show(self, table: &mut Table<'_>) -> Response {
        self.cell(table.ui())
    }

    /// The same in what is left of a table's line, beside the buttons `at_end` of it.
    pub fn cell(self, ui: &mut Ui) -> Response {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), theme::ROW_H), self.sense);
        response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), self.selected, self.label));
        let painter = ui.painter_at(rect);
        let hovered = response.hovered();
        row_fill(&painter, rect, self.selected, hovered, self.accent);
        outline(&painter, rect);
        let (x, y) = (rect.left() + INDENT + self.indent, rect.center().y);
        let x = match self.lead {
            Lead::Nothing => x,
            Lead::Fold(open) => {
                fold_arrow(&painter, pos2(x + 4.0, y), !open, hovered);
                x + 14.0
            }
            Lead::Badge(badge, color) => {
                painter.text(pos2(x + 2.0, y), Align2::LEFT_CENTER, badge, FontId::monospace(BADGE_TEXT), color);
                x + 30.0
            }
        };
        let mut end = rect.right() - INDENT;
        if let Some(draw) = self.picture {
            let area = Rect::from_min_max(pos2(end - ROW_PICTURE_W, rect.top() + 3.0), pos2(end, rect.bottom() - 3.0));
            if area.left() > x + INDENT * 6.0 {
                draw(&painter, area);
                end = area.left() - INDENT;
            }
        }
        if !self.detail.is_empty() {
            let galley = painter.layout_no_wrap(self.detail, FontId::proportional(NOTE_TEXT), theme::text_dim());
            end -= galley.size().x;
            painter.galley(pos2(end, y - galley.size().y / 2.0), galley, theme::text_dim());
            end -= INDENT;
        }
        if let Some((name, color)) = self.by {
            let galley = painter.layout_no_wrap(name.to_string(), FontId::proportional(NOTE_TEXT), color);
            end -= galley.size().x;
            painter.galley(pos2(end, y - galley.size().y / 2.0), galley, color);
            end -= DOT_W;
            dot(&painter, pos2(end + 1.0, y), color);
            end -= INDENT;
        }
        let color = if self.dim && !self.selected && !hovered { theme::text_dim() } else { theme::text() };
        let font = egui::TextStyle::Button.resolve(ui.style());
        painter.with_clip_rect(Rect::from_min_max(rect.min, pos2(end, rect.bottom())).intersect(painter.clip_rect())).text(pos2(x, y), Align2::LEFT_CENTER, self.label, font, color);
        response
    }
}

/// A drop-down: a button showing the current choice that opens the list of choices, as
/// `menu_choice` rows. `show_value` picks one of a list of values; `show` takes any rows (headings,
/// separators, choices that do more than set a value). It looks the same wherever it is: in a table
/// row, laid out from its start, it takes the rest of the row, as the table's other controls do;
/// elsewhere (a bar, among a row's trailing buttons) it is as wide as its longest choice.
///
/// Its open list is worked by keys as well (see `keyed_list`): each choice they go to is picked at
/// once, unless the drop-down `picks_on_enter`.
pub struct Dropdown {
    id: egui::Id,
    picks: Picks,
}

/// When the keys pick a choice of a drop-down's open list.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Picks {
    /// Each one they go to, at once: what it does shows as they go (a theme, a scale, a grid).
    #[default]
    AsTheyGo,
    /// Only the one they went to when Enter is pressed: they light it until then, and Escape
    /// leaves the list without any.
    OnEnter,
}

/// How tall a drop-down's list grows before it scrolls.
const DROPDOWN_LIST_H: f32 = 420.0;

impl Dropdown {
    pub fn new(id_salt: impl std::hash::Hash) -> Self {
        Self { id: egui::Id::new(id_salt), picks: Picks::AsTheyGo }
    }

    /// The keys pick from its list only on Enter, going through it lit until then: for choices that
    /// do too much to be picked one after another on the way (open an audio device, put in a
    /// plugin for everyone in a session, analyse a file again).
    pub fn picks_on_enter(mut self) -> Self {
        self.picks = Picks::OnEnter;
        self
    }

    /// The drop-down showing `text`, its list made of the rows `add` puts in it.
    pub fn show(self, ui: &mut Ui, text: impl Into<String>, add: impl FnOnce(&mut Ui)) -> Response {
        let text = text.into();
        let widest = text_width(ui, &text);
        self.open(ui, text, widest, add)
    }

    /// Picks `current` from `choices`, each a value and its label. The response is changed when a
    /// choice was picked.
    pub fn show_value<T: PartialEq>(self, ui: &mut Ui, current: &mut T, choices: impl IntoIterator<Item = (T, impl Into<String>)>) -> Response {
        let choices: Vec<(T, String)> = choices.into_iter().map(|(v, l)| (v, l.into())).collect();
        let text = choices.iter().find(|(v, _)| v == current).map_or(String::new(), |(_, l)| l.clone());
        let widest = choices.iter().map(|(_, l)| text_width(ui, l)).fold(0.0, f32::max);
        let mut changed = false;
        let mut response = self.open(ui, text, widest, |ui| {
            for (value, label) in choices {
                changed |= menu_value(ui, current, value, label).changed();
            }
        });
        if changed {
            response.mark_changed();
        }
        response
    }

    /// The drop-down drawn as a cell of a table at `rect` (beside a lane, in a grid): `text` at its
    /// start, in the small type of such cells and cut short with "…" where it doesn't fit, and the
    /// arrow at its end, tinted while hovered, its list opening under it.
    pub fn show_in(self, ui: &mut Ui, rect: Rect, text: &str, add: impl FnOnce(&mut Ui)) -> Response {
        let response = ui.interact(rect, ui.make_persistent_id(self.id), Sense::click());
        response.widget_info(|| WidgetInfo { enabled: ui.is_enabled(), current_text_value: Some(text.into()), ..WidgetInfo::new(WidgetType::ComboBox) });
        let painter = ui.painter();
        if response.hovered() {
            painter.rect_filled(rect, 0.0, hover_tint());
        }
        let color = if response.hovered() { theme::text() } else { theme::text_dim() };
        let arrow = dropdown_arrow(painter, rect, color);
        small_text(painter, Rect::from_x_y_ranges(rect.left() + 5.0..=arrow, rect.y_range()), text, color);
        painter.hline(rect.x_range(), rect.bottom() - 0.5, line());
        self.list(&response, add);
        response
    }

    /// The drop-down as the rest of a table's row in the small type of `show_in`, for cells too
    /// narrow to say `text` in the type of the others, on whatever the table is on.
    pub fn show_small(self, ui: &mut Ui, text: &str, add: impl FnOnce(&mut Ui)) -> Response {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), row_h(ui)), Sense::hover());
        let response = self.show_in(ui, rect, text, add);
        sides(ui, rect);
        response
    }

    /// The list of a drop-down whose button is drawn by its caller, as part of something larger (a
    /// parameter's row, with its name and its value and `dropdown_arrow`): it opens under `button`
    /// when that is clicked, as tall as any drop-down's before it scrolls.
    pub fn list(self, button: &Response, add: impl FnOnce(&mut Ui)) {
        egui::Popup::menu(button).id(button.id.with(self.id)).show(|ui| keyed_list(ui, self.picks, |ui| long_list(ui, add)));
    }

    /// `widest`: how wide the longest choice's text is.
    fn open(self, ui: &mut Ui, text: String, widest: f32, add: impl FnOnce(&mut Ui)) -> Response {
        let s = ui.spacing();
        let fitted = widest + 2.0 * s.button_padding.x + s.icon_spacing + s.icon_width;
        let width = if fills_row(ui) { ui.available_width() } else { fitted };
        let cell = egui::ComboBox::from_id_salt(self.id).selected_text(text).width(width).height(DROPDOWN_LIST_H).show_ui(ui, |ui| keyed_list(ui, self.picks, add)).response;
        sides(ui, cell.rect);
        cell
    }
}

/// How long after a letter typed in a drop-down's list the next one adds to it: "au" typed quickly
/// finds Autumn, where "a" and then "u" a while after go to the next choice starting with each.
const TYPED_FOR: f64 = 1.0;

/// What the keys have done in a drop-down's open list, kept between passes.
#[derive(Clone, Default)]
struct ListKeys {
    /// The pass it was last drawn in, and the one it opened in.
    pass: u64,
    opened: u64,
    /// Its choices then, in order: what each says, and whether it is marked as the one chosen.
    choices: Vec<(String, bool)>,
    /// The choice the keys went to last.
    at: Option<usize>,
    /// What has been typed to find a choice, and when the last of it was.
    typed: String,
    typed_at: f64,
}

/// The choices of the drop-down list being drawn, as `menu_choice` adds them, and what the keys do
/// to them in this pass.
#[derive(Clone, Default)]
struct ListDrawn {
    choices: Vec<(String, bool)>,
    /// The one picked, as if clicked.
    pick: Option<usize>,
    /// The one the keys went to, scrolled into view.
    show: Option<usize>,
    /// The one lit as the keys' own, where they pick only on Enter.
    lit: Option<usize>,
    /// The list has just opened: the chosen one is scrolled to its middle.
    show_chosen: bool,
}

fn list_drawn_id() -> egui::Id {
    egui::Id::new("list_drawn")
}

fn list_shown_id() -> egui::Id {
    egui::Id::new("list_shown")
}

/// A step the keys take in a list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ListStep {
    By(isize),
    First,
    Last,
}

/// Where `step` goes from `at` in a list of `len` choices. From none, down goes to the first and up
/// to the last; a step stops at either end.
fn stepped(len: usize, at: Option<usize>, step: ListStep) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(match (step, at) {
        (ListStep::First, _) => 0,
        (ListStep::Last, _) => last,
        (ListStep::By(n), None) => {
            if n > 0 {
                0
            } else {
                last
            }
        }
        (ListStep::By(n), Some(at)) => at.saturating_add_signed(n).min(last),
    })
}

/// The one of `labels` that `typed` goes to from `at`: the first from there on that starts with all
/// of it, else, where it is one letter typed once or again and again, the next after `at` that
/// starts with that letter. Upper and lower case are the same.
fn typed_to(labels: &[&str], at: Option<usize>, typed: &str) -> Option<usize> {
    let n = labels.len();
    let typed = typed.to_lowercase();
    let first = typed.chars().next()?;
    let from = |start: usize, with: &str| (0..n).map(|k| (start + k) % n).find(|&i| labels[i].to_lowercase().starts_with(with));
    if typed.chars().count() > 1
        && let Some(i) = from(at.unwrap_or(0), &typed)
    {
        return Some(i);
    }
    if typed.chars().all(|c| c == first) {
        return from(at.map_or(0, |a| a + 1), &first.to_string());
    }
    None
}

/// A drop-down's open list, `add` drawing its rows, worked by keys too. Up and Down (Home, End,
/// Page Up and Down) go from choice to choice, and letters typed to the next choice starting with
/// them. As `picks` says, each choice the keys go to is picked at once, as a click on it picks it,
/// the list staying open to go on, and Enter closes it; or the one they went to is lit, and Enter
/// picks it and closes the list. Escape closes it without more. It opens with its choice in view.
/// While it is open the keys it uses are no shortcuts (see `list_open`).
fn keyed_list<R>(ui: &mut Ui, picks: Picks, add: impl FnOnce(&mut Ui) -> R) -> R {
    let ctx = ui.ctx().clone();
    let key = ui.id().with("keys");
    let (pass, now) = (ctx.cumulative_pass_nr(), ui.input(|i| i.time));
    let kept: Option<ListKeys> = ctx.data(|d| d.get_temp(key)).filter(|k: &ListKeys| k.pass + 1 >= pass);
    let mut keys = kept.unwrap_or(ListKeys { opened: pass, ..Default::default() });
    let choices = std::mem::take(&mut keys.choices);
    let labels: Vec<&str> = choices.iter().map(|(label, _)| label.as_str()).collect();
    let chosen = keys.at.filter(|&i| i < choices.len()).or_else(|| choices.iter().position(|(_, marked)| *marked));
    let page = (DROPDOWN_LIST_H / theme::ROW_H) as isize - 1;
    let (mut at, mut enter) = (chosen, false);
    ui.input_mut(|i| {
        let command = i.modifiers.command || i.modifiers.ctrl;
        i.events.retain(|e| match e {
            egui::Event::Key { key, pressed, modifiers, .. } if !(modifiers.command || modifiers.ctrl) => {
                let step = match key {
                    egui::Key::ArrowDown => ListStep::By(1),
                    egui::Key::ArrowUp => ListStep::By(-1),
                    egui::Key::PageDown => ListStep::By(page),
                    egui::Key::PageUp => ListStep::By(-page),
                    egui::Key::Home => ListStep::First,
                    egui::Key::End => ListStep::Last,
                    egui::Key::Enter => {
                        enter |= *pressed;
                        return false;
                    }
                    _ => return true,
                };
                if *pressed {
                    at = stepped(labels.len(), at, step);
                    keys.typed.clear();
                }
                false
            }
            egui::Event::Text(text) if !command => {
                if now - keys.typed_at > TYPED_FOR {
                    keys.typed.clear();
                }
                // A space only goes on with what is being typed ("Ayu D…").
                if !keys.typed.is_empty() || !text.trim().is_empty() {
                    keys.typed.push_str(text);
                    keys.typed_at = now;
                    at = typed_to(&labels, at, &keys.typed).or(at);
                }
                false
            }
            _ => true,
        });
    });
    let went = at.filter(|_| at != chosen);
    keys.at = went.or(keys.at);
    // A choice already marked is only gone to: picking it again could take it back (a feel of the
    // grid's).
    let pick = match picks {
        Picks::AsTheyGo => went,
        Picks::OnEnter => at.filter(|_| enter),
    };
    let drawn = ListDrawn {
        pick: pick.filter(|&i| !choices[i].1),
        show: went,
        lit: keys.at.filter(|_| picks == Picks::OnEnter),
        // Its first pass only measures it, unseen, and isn't scrolled.
        show_chosen: pass <= keys.opened + 1,
        ..Default::default()
    };
    ctx.data_mut(|d| d.insert_temp(list_drawn_id(), Some(drawn)));
    let inner = add(ui);
    let drawn = ctx.data_mut(|d| d.get_temp_mut_or_default::<Option<ListDrawn>>(list_drawn_id()).take()).unwrap_or_default();
    keys.choices = drawn.choices;
    keys.pass = pass;
    ctx.data_mut(|d| {
        d.insert_temp(key, keys);
        d.insert_temp(list_shown_id(), pass);
    });
    if enter {
        ui.close();
    }
    inner
}

/// What the keys do to a choice of the drop-down list being drawn, if one is.
#[derive(Default)]
struct Keyed {
    picked: bool,
    lit: bool,
    /// Scrolled into view, and where to in it.
    shown: Option<Option<egui::Align>>,
}

/// Adds the choice `label` to the drop-down list being drawn, if one is, and says what the keys do
/// to it.
fn keyed_choice(ctx: &egui::Context, label: &str, marked: bool) -> Keyed {
    ctx.data_mut(|d| {
        let Some(drawn) = d.get_temp_mut_or_default::<Option<ListDrawn>>(list_drawn_id()).as_mut() else { return Keyed::default() };
        let index = drawn.choices.len();
        drawn.choices.push((label.to_string(), marked));
        let shown = if drawn.show == Some(index) || drawn.pick == Some(index) {
            Some(None)
        } else if drawn.show_chosen && marked {
            drawn.show_chosen = false;
            Some(Some(egui::Align::Center))
        } else {
            None
        };
        Keyed { picked: drawn.pick == Some(index), lit: drawn.lit == Some(index), shown }
    })
}

/// Whether a drop-down's list is open, or was in the last pass: the keys it uses are its own, no
/// shortcuts and no notes played.
pub fn list_open(ctx: &egui::Context) -> bool {
    let now = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<u64>(list_shown_id())).is_some_and(|pass| pass + 1 >= now)
}

/// A list of rows in a popup (a drop-down's choices, a device's presets), scrolling once it is as
/// tall as a drop-down's list grows.
pub fn long_list<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::ScrollArea::vertical().max_height(DROPDOWN_LIST_H).show(ui, add).inner
}

/// A drop-down's arrow, pointing down, at the end of `rect`. Says where it starts, for what is
/// before it in `rect` to stop at.
pub fn dropdown_arrow(painter: &egui::Painter, rect: Rect, color: Color32) -> f32 {
    let (w, h) = (7.0, 4.0);
    let right = rect.right() - 5.0;
    let y = rect.center().y;
    let points = vec![pos2(right - w, y - h / 2.0), pos2(right, y - h / 2.0), pos2(right - w / 2.0, y + h / 2.0)];
    painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
    right - w - 3.0
}

fn text_width(ui: &Ui, text: &str) -> f32 {
    width_in(ui, text, egui::TextStyle::Button.resolve(ui.style()))
}

/// `text` and then `end`, `text` cut short with "…" where a `fill_segment` as wide as `width` hasn't
/// room for both.
pub fn shortened(ui: &Ui, text: &str, end: &str, width: f32) -> String {
    let room = width - BUTTON_PAD;
    let whole = format!("{text}{end}");
    if text_width(ui, &whole) <= room {
        return whole;
    }
    let ends: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    let cut = |chars: usize| format!("{}…{end}", text[..ends[chars]].trim_end());
    let fits = ends.partition_point(|at| text_width(ui, &format!("{}…{end}", text[..*at].trim_end())) <= room);
    cut(fits.saturating_sub(1))
}

fn width_in(ui: &Ui, text: &str, font: FontId) -> f32 {
    ui.painter().layout_no_wrap(text.to_string(), font, Color32::WHITE).size().x
}

/// Marks `ui` as a row of a table, or a cell of its `columns`, whose drop-downs and text fields take
/// the rest of it. The mark is in the spacing `ui` hands down (egui's own combo width, which
/// `Dropdown` sets itself and otherwise leaves unused), so the row's nested layouts carry it too.
fn mark_row(ui: &mut Ui) {
    ui.spacing_mut().combo_width = f32::INFINITY;
}

/// Whether a drop-down or text field in `ui` takes the rest of the row: in what `mark_row` marked,
/// laid out from its start. Among controls laid out from a row's end (the buttons after a title, a
/// device's Presets and Editor), it takes only its own room.
fn fills_row(ui: &Ui) -> bool {
    ui.spacing().combo_width.is_infinite() && ui.layout().main_dir() == egui::Direction::LeftToRight
}

/// How wide a text field is outside a table's row.
const FIELD_W: f32 = 120.0;

/// A text field as tall as its row, `hint` showing dim while it is empty: in a table's row it takes
/// the rest of the row, elsewhere (a bar, a menu) it is a name's width.
pub fn text_field(ui: &mut Ui, text: &mut String, hint: &str) -> Response {
    let width = if fills_row(ui) { ui.available_width() } else { FIELD_W };
    let edit = egui::TextEdit::singleline(text).hint_text(hint).vertical_align(egui::Align::Center).margin(vec2(INDENT, 0.0));
    ui.add_sized(vec2(width, row_h(ui)), edit)
}

/// A text field of a few lines, across `ui`.
pub fn text_area(ui: &mut Ui, text: &mut String) -> Response {
    text_area_with(ui, text, &[])
}

/// A picture a text speaks of, and the mark that stands for it there, in square brackets.
pub struct Pictured<'a> {
    pub mark: String,
    pub picture: &'a egui::TextureHandle,
}

/// Where the marks of `pictures` are in `text`, by its bytes.
fn marks(text: &str, pictures: &[Pictured]) -> Vec<std::ops::Range<usize>> {
    let mut marks: Vec<_> = pictures.iter().flat_map(|p| text.match_indices(&p.mark)).map(|(at, mark)| at..at + mark.len()).collect();
    marks.sort_by_key(|m| m.start);
    marks
}

/// A `text_area` for a text that speaks of `pictures`: their marks are in the accent's colour, and
/// each is deleted as one thing.
fn text_area_with(ui: &mut Ui, text: &mut String, pictures: &[Pictured]) -> Response {
    let id = ui.auto_id_with("text_area");
    select_mark_to_delete(ui, id, text, pictures);
    let font = egui::FontSelection::Default.resolve(ui.style());
    let plain = ui.visuals().override_text_color.unwrap_or(ui.visuals().widgets.inactive.text_color());
    let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, width: f32| {
        let text = text.as_str();
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = width;
        let mut add = |part: &str, color: Color32| job.append(part, 0.0, egui::TextFormat::simple(font.clone(), color));
        let mut done = 0;
        for mark in marks(text, pictures) {
            add(&text[done..mark.start], plain);
            add(&text[mark.clone()], theme::accent());
            done = mark.end;
        }
        add(&text[done..], plain);
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let width = ui.available_width();
    ui.add_sized(vec2(width, 3.0 * theme::ROW_H), egui::TextEdit::multiline(text).id(id).margin(vec2(INDENT, 4.0)).layouter(&mut layouter))
}

/// Where Backspace or Delete is about to take a letter off a mark in the field `id`, selects the
/// whole mark, so that it goes instead.
fn select_mark_to_delete(ui: &Ui, id: egui::Id, text: &str, pictures: &[Pictured]) {
    let (back, forward) = ui.input(|i| (i.key_pressed(egui::Key::Backspace), i.key_pressed(egui::Key::Delete)));
    if !(back || forward) || !ui.memory(|m| m.has_focus(id)) {
        return;
    }
    let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) else { return };
    let Some(caret) = state.cursor.char_range().filter(|r| r.is_empty()).map(|r| r.primary.index) else { return };
    let letters = |byte: usize| text[..byte].chars().count();
    let touched = |m: &std::ops::Range<usize>| if back { m.start < caret && caret <= m.end } else { m.start <= caret && caret < m.end };
    if let Some(mark) = marks(text, pictures).into_iter().map(|m| letters(m.start)..letters(m.end)).find(touched) {
        let at = egui::text::CCursor::new;
        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(at(mark.start), at(mark.end))));
        state.store(ui.ctx(), id);
    }
}

/// Puts `what` into the text of the field `id` at its caret, after what is selected there (at the
/// text's end if it has had none), apart from the words round it, and the caret behind it. It is a
/// step of its own in the field's undo.
pub fn insert_at_caret(ctx: &egui::Context, id: Option<egui::Id>, text: &mut String, what: &str) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = id.and_then(|id| egui::TextEdit::load_state(ctx, id)).unwrap_or_default();
    let was = state.cursor.char_range().unwrap_or(CCursorRange::one(CCursor::new(text.chars().count())));
    let mut undo = state.undoer();
    undo.add_undo(&(was, text.clone()));
    let at = text.char_indices().nth(was.primary.index.max(was.secondary.index)).map_or(text.len(), |(i, _)| i);
    let before = if text[..at].ends_with(|c: char| !c.is_whitespace()) { " " } else { "" };
    let after = if text[at..].starts_with(char::is_whitespace) { "" } else { " " };
    text.insert_str(at, &format!("{before}{what}{after}"));
    let caret = CCursorRange::one(CCursor::new(text[..at + before.len() + what.len()].chars().count() + 1));
    state.cursor.set_char_range(Some(caret));
    undo.add_undo(&(caret, text.clone()));
    state.set_undoer(undo);
    if let Some(id) = id {
        state.store(ctx, id);
    }
}

/// How tall a picture shows among others that go with a text, and how wide at most.
const PICTURE: egui::Vec2 = vec2(160.0, 64.0);

/// A picture in a cell of its own, under its name; pointed at, it shows larger. Says whether its
/// cross was clicked.
fn picture_cell(ui: &mut Ui, name: &str, picture: &egui::TextureHandle) -> bool {
    let size = picture.size_vec2();
    let label = ui.painter().layout_no_wrap(name.into(), FontId::proportional(10.5), theme::text_dim());
    let fit = (PICTURE / size).min_elem();
    let width = (size.x * fit + 8.0).max(label.size().x + theme::ROW_H + 14.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, theme::ROW_H + PICTURE.y + 8.0), Sense::hover());
    let (top, under) = rect.split_top_bottom_at_y(rect.top() + theme::ROW_H);
    ui.painter().rect_filled(rect, 0.0, theme::panel_dark());
    ui.painter().galley(pos2(top.left() + 8.0, top.center().y - label.size().y / 2.0), label, theme::text_dim());
    ui.painter().image(picture.id(), Rect::from_center_size(under.center(), size * fit), Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
    outline(ui.painter(), rect);
    let large = size * (vec2(480.0, 360.0) / size).min_elem().min(1.0 / ui.ctx().pixels_per_point());
    response.on_hover_ui(|ui| {
        ui.image((picture.id(), large));
    });
    let mut end = ui.new_child(egui::UiBuilder::new().max_rect(top).layout(egui::Layout::right_to_left(egui::Align::Center)));
    segment(&mut end, false, "×").on_hover_text("Take it out").clicked()
}

/// How a `panel` is opened from what it belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Opener {
    /// A click on it opens the panel under it, and another closes it.
    Below,
    /// A click of this button on it opens the panel where the pointer is (or moves it there).
    AtPointer(egui::PointerButton),
    /// `open_panel` opens it, for a key.
    Asked,
}

/// Whether a panel is open, and where, kept between passes. Not in egui's memory of popups, which
/// holds one at a time: a drop-down opening its list in the panel would close it.
#[derive(Clone, Copy, Default)]
struct PanelState {
    open: bool,
    at: Option<Pos2>,
    /// Whether a field was typed in or a list open over it when it last showed: Escape leaves that.
    busy: bool,
    /// Whether `open_panel` opened it since it last showed.
    asked: bool,
}

/// Opens the `panel` called `id`, whose opener is `Opener::Asked`, at `at`.
pub fn open_panel(ctx: &egui::Context, id: egui::Id, at: Pos2) {
    ctx.data_mut(|d| d.insert_temp(id.with("panel"), PanelState { open: true, at: Some(at), busy: false, asked: true }));
}

/// Whether the `panel` called `id` stays open after this pass.
pub fn panel_open(ctx: &egui::Context, id: egui::Id) -> bool {
    ctx.data(|d| d.get_temp::<PanelState>(id.with("panel"))).is_some_and(|s| s.open)
}

/// A panel of controls (settings, a table, a list to edit) that `opener` opens, `id` telling it from
/// others. Unlike a menu it stays open while its controls are used, the drop-down lists and menus
/// they open over it included, and closes on a click anywhere else, on its opener again (one that
/// opens below), or Escape, once that has left a field typed in or a list open in it. Every popup
/// holding more than one-click choices is one.
pub fn panel<R>(opener: &Response, id: egui::Id, opens: Opener, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let ctx = opener.ctx.clone();
    let key = id.with("panel");
    let mut state: PanelState = ctx.data(|d| d.get_temp(key)).unwrap_or_default();
    let opened = match opens {
        Opener::Below if opener.clicked() => {
            state.open = !state.open;
            state.open
        }
        Opener::AtPointer(button) if opener.clicked_by(button) => {
            state = PanelState { open: true, at: opener.interact_pointer_pos(), busy: false, asked: false };
            true
        }
        Opener::Asked => std::mem::take(&mut state.asked),
        _ => false,
    };
    let mut shown = None;
    if state.open {
        let mut open = true;
        let mut popup = egui::Popup::menu(opener).id(id).open_bool(&mut open).close_behavior(egui::PopupCloseBehavior::IgnoreClicks);
        if let (Opener::AtPointer(_) | Opener::Asked, Some(at)) = (opens, state.at) {
            popup = popup.at_position(at);
        }
        let inner = popup.show(add);
        // Closed from inside (Escape, a row that closes it), or by a click away from it and from
        // what it opened over itself; not by the click that opened it, nor an Escape that left
        // something in it.
        open |= state.busy && ctx.input(|i| i.key_pressed(egui::Key::Escape));
        state.open = open && inner.as_ref().is_some_and(|i| opened || !(clicked_away(&ctx, i.response.layer_id) || left(&ctx)));
        state.busy = typed_in(&ctx).is_some() || egui::Popup::is_any_open(&ctx);
        let pass = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("panel_shown"), pass));
        shown = inner.map(|i| i.inner);
    }
    ctx.data_mut(|d| d.insert_temp(key, state));
    shown
}

fn left_id() -> egui::Id {
    egui::Id::new("left_for_a_plugin")
}

/// Closes what is open over the window and leaves the field typed in, as a click beside them does: for one
/// on a plugin, which egui doesn't hear of.
#[cfg(editors_inside)]
pub fn leave(ctx: &egui::Context) {
    egui::Popup::close_all(ctx);
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(left_id(), pass));
    ctx.memory_mut(|m| m.focused().into_iter().for_each(|id| m.surrender_focus(id)));
    ctx.request_repaint();
}

/// Whether `leave` was called in this pass or, for what was drawn before that, in the last.
fn left(ctx: &egui::Context) -> bool {
    let now = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<u64>(left_id())).is_some_and(|pass| pass + 1 >= now)
}

/// Whether a popup is open: one of egui's (a menu, a drop-down's list) or a `panel`.
pub fn popup_open(ctx: &egui::Context) -> bool {
    let now = ctx.cumulative_pass_nr();
    egui::Popup::is_any_open(ctx) || ctx.data(|d| d.get_temp::<u64>(egui::Id::new("panel_shown"))).is_some_and(|pass| pass + 1 >= now)
}

/// Whether a question is open over the window, with all of it behind that out of reach until it is
/// answered.
pub fn question_open(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.top_modal_layer().is_some())
}

/// Whether a click this pass landed off the panel on `layer` and off every popup over it (a
/// drop-down's list, a menu one of its controls opened).
fn clicked_away(ctx: &egui::Context, layer: egui::LayerId) -> bool {
    let (clicked, at) = ctx.input(|i| (i.pointer.any_click(), i.pointer.interact_pos()));
    let Some(at) = at.filter(|_| clicked) else { return false };
    match ctx.layer_id_at(at) {
        Some(under) => under != layer && under.order != egui::Order::Foreground,
        None => true,
    }
}

/// How wide the column of labels in a table is at most; in a narrow one it is a share of the width.
const LABEL_W: f32 = 150.0;

/// How far the text in a cell of a table is from the cell's edge.
const INDENT: f32 = 8.0;

/// How wide an `arrow_cell` is.
const ARROW_W: f32 = 20.0;

/// The room a knob takes in a table: its dial and its name under it.
pub const KNOB_CELL: egui::Vec2 = vec2(64.0, 72.0);

/// A table across `ui`, which is what everything in rows is (Settings, the Inspector, the lists in
/// the panels, the devices and their editors): `add` adds its rows, one under another, each a point
/// over the one before so that they share the line between them.
pub fn table<R>(ui: &mut Ui, add: impl FnOnce(&mut Table<'_>) -> R) -> R {
    ui.scope(|ui| {
        let inner = add(&mut Table::new(ui));
        frame_typed_in(ui);
        inner
    })
    .inner
}

/// Tables one under another (a dialog's, the Inspector's), a gap between them.
pub fn tables<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        add(ui)
    })
    .inner
}

/// How tall `count` rows of a table are, but for the line under the last: that of what is below them.
pub fn rows_height(count: usize) -> f32 {
    count as f32 * (theme::ROW_H - 1.0)
}

/// A `table` filling `rect` (a list beside a panel's lanes, a device's card), cut off where it is
/// larger, `id_salt` telling it from others in `ui`.
pub fn table_in<R>(ui: &mut Ui, id_salt: impl std::hash::Hash, rect: Rect, add: impl FnOnce(&mut Table<'_>) -> R) -> R {
    let mut ui = ui.new_child(egui::UiBuilder::new().id_salt(id_salt).max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
    let seen = rect.intersect(ui.clip_rect());
    ui.set_clip_rect(seen);
    let inner = add(&mut Table { fills: Some(seen), ..Table::new(&mut ui) });
    frame_typed_in(&ui);
    inner
}

/// What a table is called, by screen readers and in a report.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Called {
    Nothing,
    /// What its heading says, the only one so far.
    ByHeading,
    /// What its caller said; or nothing, as it has several headings.
    Settled,
}

/// A `table`, which its rows are added to.
pub struct Table<'a> {
    ui: &'a mut Ui,
    label_w: f32,
    called: Called,
    /// How many rows of blocks it has had, telling them apart.
    block_rows: usize,
    /// What it fills, its rows or not, when it was given that (`table_in`).
    fills: Option<Rect>,
    /// What is left blank of the row of its last heading, where what explains it goes (`explain`).
    spare: Option<Rect>,
}

impl<'a> Table<'a> {
    fn new(ui: &'a mut Ui) -> Self {
        ui.spacing_mut().item_spacing.y = -1.0;
        // In a popup too, where egui leaves less.
        ui.spacing_mut().button_padding.x = INDENT;
        let label_w = label_width(ui.available_width());
        Self { ui, label_w, called: Called::Nothing, block_rows: 0, fills: None, spare: None }
    }
}

impl Table<'_> {
    /// Calls the table `text` whatever headings it has.
    pub fn name(&mut self, text: &str) {
        self.called = Called::Settled;
        name(self.ui, self.fills, text);
    }

    /// Calls the table what its heading says, unless it has several.
    fn name_by(&mut self, heading: &str) {
        match self.called {
            Called::Nothing => {
                self.called = Called::ByHeading;
                name(self.ui, self.fills, heading);
            }
            Called::ByHeading => self.name(""),
            Called::Settled => {}
        }
    }

    /// The table's own `Ui`, for what has no row of its own.
    pub fn ui(&mut self) -> &mut Ui {
        self.ui
    }

    /// How wide the table is.
    pub fn width(&self) -> f32 {
        self.ui.available_width()
    }

    /// Makes the table `width` wide, whatever room there is for it: an editor, which its window fits.
    /// Comes before its rows.
    pub fn set_width(&mut self, width: f32) {
        self.ui.set_width(width);
        self.label_w = label_width(width);
    }

    /// How tall the room under its rows is, where what it is in has an end (a panel's).
    pub fn room(&self) -> f32 {
        self.ui.available_height()
    }

    /// Rows that belong together under a heading of their own, which names them apart from the
    /// table's others. The response covers them (for a file to be dropped on).
    pub fn part<R>(&mut self, add: impl FnOnce(&mut Table<'_>) -> R) -> egui::InnerResponse<R> {
        self.ui.scope(|ui| add(&mut Table::new(ui)))
    }

    /// A row of `count` blocks side by side, each a table of its own. They share the table's width
    /// and the lines between them, and are all as tall as the tallest: egui lays out in one pass, so
    /// as tall as that was in the last.
    pub fn blocks<R>(&mut self, count: usize, add: impl FnOnce(&mut Blocks<'_>) -> R) -> R {
        self.block_rows += 1;
        let id = self.ui.unique_id().with(("blocks", self.block_rows));
        let height = self.ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
        let mut spare = None;
        let (inner, tallest) = self
            .ui
            .horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = -1.0;
                let mut blocks = Blocks { ui, left: count, height, tallest: 0.0, spare: None };
                let inner = add(&mut blocks);
                spare = blocks.spare;
                (inner, blocks.tallest)
            })
            .inner;
        self.spare = spare.or(self.spare);
        if (tallest - height).abs() > 0.5 {
            self.ui.ctx().request_repaint();
        }
        self.ui.data_mut(|d| d.insert_temp(id, tallest));
        inner
    }

    /// A row: `label`, then the cells `add` puts beside it, left to right. What fills the rest of a
    /// row (a drop-down, a text field, `text_cell`, `fill`) comes last in it, after what `at_end`
    /// puts at its end.
    pub fn row<R>(&mut self, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
        self.cells(Some(label), add)
    }

    /// A row without a label: cells across the whole table.
    pub fn line<R>(&mut self, add: impl FnOnce(&mut Ui) -> R) -> R {
        self.cells(None, add)
    }

    /// A row's cells are laid a point over one another too, sharing the lines between them, and it
    /// is marked so that its drop-downs and text fields take the rest of it.
    fn cells<R>(&mut self, label: Option<&str>, add: impl FnOnce(&mut Ui) -> R) -> R {
        let label_w = self.label_w;
        let size = vec2(self.ui.available_width(), theme::ROW_H);
        let row = self.ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let whole = ui.max_rect();
            ui.spacing_mut().item_spacing.x = -1.0;
            mark_row(ui);
            if let Some(label) = label {
                label_cell(ui, label, label_w);
            }
            let inner = add(ui);
            // The whole row, whatever of it its cells take; not before them, as a row that has had
            // its room can't be narrowed, which `at_end` does.
            ui.expand_to_include_rect(whole);
            inner
        });
        outline(self.ui.painter(), row.response.rect);
        row.inner
    }

    /// A heading over the rows that follow: a row of dim small capitals.
    pub fn heading(&mut self, text: &str) {
        self.heading_with(text, |_| {});
    }

    /// A heading with cells after it in the same row (a choice's, a caption): for buttons at the
    /// row's end, which it makes room for, it is a `title_with`.
    pub fn heading_with<R>(&mut self, text: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
        self.name_by(text);
        let (inner, spare) = self.line(|ui| {
            heading_cell(ui, text);
            (add(ui), ui.available_rect_before_wrap())
        });
        self.spare = Some(spare);
        inner
    }

    /// A heading saying more after a dot, as a panel's or a list's title does: what it shows, how
    /// many there are, what a knob under it goes by.
    pub fn title(&mut self, heading: &str, detail: &str) -> Response {
        self.title_with(heading, detail, |_| {})
    }

    /// A `title` with the cells `end` adds `at_end` of its row.
    pub fn title_with(&mut self, heading: &str, detail: &str, end: impl FnOnce(&mut Ui)) -> Response {
        self.title_in(heading, detail, theme::text_dim(), end)
    }

    /// A `title_with` whose heading is in `accent`, for what has a colour of its own (a modulator).
    pub fn title_in(&mut self, heading: &str, detail: &str, accent: Color32, end: impl FnOnce(&mut Ui)) -> Response {
        self.name_by(heading);
        let (said, spare) = self.line(|ui| {
            at_end(ui, end);
            let room = ui.available_rect_before_wrap();
            let said = heading_cells(ui, heading, detail, accent, |_| {});
            (said.clone(), Rect::from_min_max(pos2(said.rect.right(), room.top()), room.max))
        });
        self.spare = Some(spare);
        said
    }

    /// Text across the table, as the body of a message (a question, what it is about), on as many
    /// lines as it needs.
    pub fn paragraph(&mut self, text: impl Into<String>) -> Response {
        self.wrapped(egui::RichText::new(text).color(theme::text()))
    }

    /// What the rows under the last heading do, for who points at a "?" at the end of the heading's
    /// row; after a row of blocks, the first heading in it. Not for what must be seen: see `note`.
    pub fn explain(&mut self, text: impl Into<String>) {
        let Some(spare) = self.spare else { return };
        let mark = help(self.ui, spare, text.into());
        self.spare = Some(Rect::from_min_max(spare.min, pos2(mark.left(), spare.bottom())));
    }

    /// Rows that scroll once they are taller than `most`.
    pub fn scrolling(&mut self, id_salt: impl std::hash::Hash, most: f32, add: impl FnOnce(&mut Table<'_>)) {
        egui::ScrollArea::vertical().id_salt(id_salt).max_height(most).auto_shrink([false, true]).show(self.ui, |ui| table(ui, add));
    }

    /// A note across the table saying how things are (nothing here yet, what is missing), on as many
    /// lines as it needs. What explains the rows is an `explain`.
    pub fn note(&mut self, text: impl Into<String>) -> Response {
        self.wrapped(note_text(text))
    }

    /// A `note` saying something is wrong.
    pub fn warning(&mut self, text: impl Into<String>) -> Response {
        self.wrapped(warning_text(text))
    }

    fn wrapped(&mut self, text: egui::RichText) -> Response {
        let width = self.width();
        let cell = egui::Frame::new().inner_margin(egui::Margin::symmetric(INDENT as i8, 5)).show(self.ui, |ui| {
            ui.set_width(width - 2.0 * INDENT);
            ui.add(egui::Label::new(text).wrap())
        });
        outline(self.ui.painter(), cell.response.rect);
        cell.inner
    }

    /// A row showing `value` as text.
    pub fn text(&mut self, label: &str, value: impl Into<String>) -> Response {
        self.row(label, |ui| text_cell(ui, value))
    }

    /// A row with a switch, On or Off: see `on_off`.
    pub fn switch(&mut self, label: &str, on: &mut bool) -> Response {
        self.row(label, |ui| on_off(ui, on))
    }

    /// A line of choices sharing its width equally, `current` marked. Says which was clicked.
    pub fn choices(&mut self, labels: &[&str], current: Option<usize>) -> Option<usize> {
        self.line(|ui| {
            let mut clicked = None;
            columns(ui, labels.len(), |ui, i| {
                if fill_segment(ui, current == Some(i), labels[i]).clicked() {
                    clicked = Some(i);
                }
            });
            clicked
        })
    }

    /// A line of buttons sharing its width equally, the first marked as the one Enter picks. Says
    /// which was clicked.
    pub fn buttons(&mut self, labels: &[&str]) -> Option<usize> {
        self.choices(labels, Some(0))
    }

    /// A line holding one button across it, greyed out unless `enabled`.
    pub fn button(&mut self, label: &str, enabled: bool) -> Response {
        self.line(|ui| ui.add_enabled_ui(enabled, |ui| fill_segment(ui, false, label)).inner)
    }

    /// `count` knobs (or other controls) in cells, as many to a row as `KNOB_CELL`s fit and
    /// stretched to fill it, `add` putting each in the middle of its own.
    pub fn grid(&mut self, count: usize, add: impl FnMut(&mut Ui, usize)) {
        cells_across(self.ui, count, true, add);
    }

    /// A `grid` whose cells keep a `KNOB_CELL`'s width, the rest of their row left blank.
    pub fn strip(&mut self, count: usize, add: impl FnMut(&mut Ui, usize)) {
        cells_across(self.ui, count, false, add);
    }

    /// A graph across the table, called `name` and `height` tall, the pointer on it taken as `sense`
    /// says. The painter keeps what is drawn in it inside its line.
    pub fn graph(&mut self, name: &str, height: f32, sense: Sense) -> (egui::Painter, Response) {
        let (rect, response) = self.ui.allocate_exact_size(vec2(self.ui.available_width(), height), sense);
        name_area(&response, name);
        let painter = self.ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::bg());
        outline(&painter, rect);
        (self.ui.painter_at(rect.shrink(1.0)), response)
    }

    /// A cell across the table as tall as what `add` puts in it (buttons in a grid of their own, a
    /// picker).
    pub fn area<R>(&mut self, add: impl FnOnce(&mut Ui) -> R) -> R {
        let width = self.width();
        let inner = self.ui.allocate_ui_with_layout(vec2(width, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_width(width);
            add(ui)
        });
        outline(self.ui.painter(), inner.response.rect);
        inner.inner
    }

    /// A text of a few lines that speaks of `pictures`: those whose marks are in it show under it, each
    /// with a cross that takes its mark out again. Gives the text's field.
    pub fn pictured_text(&mut self, text: &mut String, pictures: &[Pictured]) -> Response {
        let field = self.line(|ui| text_area_with(ui, text, pictures));
        let shown: Vec<&Pictured> = pictures.iter().filter(|p| text.contains(&p.mark)).collect();
        if !shown.is_empty() {
            self.ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(-1.0, -1.0);
                for p in shown {
                    if picture_cell(ui, p.mark.trim_matches(['[', ']']), p.picture) {
                        *text = text.replace(&format!("{} ", p.mark), "").replace(&p.mark, "");
                    }
                }
            });
        }
        field
    }
}

/// Blocks side by side in a table, as they are added: see `Table::blocks`.
pub struct Blocks<'a> {
    ui: &'a mut Ui,
    /// How many are still to come.
    left: usize,
    /// How tall they all are.
    height: f32,
    /// How tall the rows of the tallest are.
    tallest: f32,
    /// Its first block's, for the table to `explain` them all.
    spare: Option<Rect>,
}

impl Blocks<'_> {
    /// The next block, with its share of the width that is left. The response covers it (for a file
    /// to be dropped on).
    pub fn block(&mut self, add: impl FnOnce(&mut Table<'_>)) -> Response {
        let left = self.left.max(1) as f32;
        let width = ((self.ui.available_width() + left - 1.0) / left).floor();
        self.block_of(width, add)
    }

    /// A block `width` wide, for what has a size of its own (a square graph, a grid of pads): the
    /// others share what it leaves.
    pub fn block_of(&mut self, width: f32, add: impl FnOnce(&mut Table<'_>)) -> Response {
        self.left = self.left.saturating_sub(1);
        let height = self.height;
        let block = self.ui.allocate_ui_with_layout(vec2(width, height), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_width(width);
            // From the top: egui measures a minimum height from where the next widget would go.
            ui.set_min_height(height);
            ui.scope(|ui| {
                let mut table = Table::new(ui);
                add(&mut table);
                self.spare = self.spare.or(table.spare);
            })
            .response
            .rect
            .height()
        });
        outline(self.ui.painter(), block.response.rect);
        self.tallest = self.tallest.max(block.inner);
        block.response
    }
}

/// A list in a table: rows that scroll where there are more of them than there is room for. It fills
/// the rest of the panel it is in unless it is told how far to go.
pub struct List {
    id: egui::Id,
    /// How tall it gets, when it is only as tall as its rows.
    most: Option<f32>,
    follows_end: bool,
}

impl List {
    /// A list, `id_salt` telling it from others in its table.
    pub fn new(id_salt: impl std::hash::Hash) -> Self {
        Self { id: egui::Id::new(id_salt), most: None, follows_end: false }
    }

    /// As tall as its rows are, and `most` at most.
    pub fn up_to(self, most: f32) -> Self {
        Self { most: Some(most), ..self }
    }

    /// Stays at its end while rows come, unless it has been scrolled away from there.
    pub fn follows_end(self) -> Self {
        Self { follows_end: true, ..self }
    }

    /// The list of what `add` puts in it, rows of any height.
    pub fn show<R>(self, table: &mut Table<'_>, add: impl FnOnce(&mut Table<'_>) -> R) -> R {
        self.area().show(table.ui, |ui| add(&mut Table::new(ui))).inner
    }

    /// A list of `count` rows one row high, however many there are: `add` is asked for those in view
    /// only.
    pub fn rows(self, table: &mut Table<'_>, count: usize, mut add: impl FnMut(&mut Table<'_>, usize)) {
        // Sharing their lines, each takes a point less than its height, which is the table's spacing.
        self.area().show_rows(table.ui, theme::ROW_H, count, |ui, rows| {
            let mut table = Table::new(ui);
            for i in rows {
                add(&mut table, i);
            }
        });
    }

    fn area(&self) -> egui::ScrollArea {
        let most = self.most.unwrap_or(f32::INFINITY);
        egui::ScrollArea::vertical().id_salt(self.id).max_height(most).auto_shrink([false, self.most.is_some()]).stick_to_bottom(self.follows_end)
    }
}

/// How wide the column of labels is in a table `width` wide.
fn label_width(width: f32) -> f32 {
    (width * 0.42).clamp(64.0, LABEL_W)
}

/// A row's label in its column, which the row is called by: on one line, cut short where it is too
/// long for that, when hovering it says it whole.
fn label_cell(ui: &mut Ui, label: &str, width: f32) {
    ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
        node.set_role(accesskit::Role::Row);
        node.set_label(label);
    });
    let (cell, response) = ui.allocate_exact_size(vec2(width, row_h(ui)), Sense::hover());
    let galley = label_text(ui, label, width);
    let at = pos2(cell.left() + INDENT, cell.center().y - galley.size().y / 2.0);
    if galley.elided {
        response.on_hover_text(label);
    }
    ui.painter().galley(at, galley, theme::text_dim());
    ui.painter().vline(cell.right() - 0.5, cell.y_range(), line());
}

/// The text of a label in a column `width` wide, its line at the end kept clear.
fn label_text(ui: &Ui, label: &str, width: f32) -> std::sync::Arc<egui::Galley> {
    let text = egui::RichText::new(label);
    egui::WidgetText::from(text).into_galley(ui, Some(egui::TextWrapMode::Truncate), width - INDENT - 4.0, egui::TextStyle::Body)
}

/// How wide a heading's cell is, which is as wide as its text: for a column of them.
pub fn heading_width(ui: &Ui, text: &str) -> f32 {
    width_in(ui, &text.to_uppercase(), egui::TextStyle::Small.resolve(ui.style())) + 2.0 * INDENT
}

/// A heading's text in small capitals, in a cell as wide as it.
fn heading_cell(ui: &mut Ui, text: &str) {
    let font = egui::TextStyle::Small.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(text.to_uppercase(), font, theme::text_dim());
    let width = heading_width(ui, text).min(ui.available_width());
    let (cell, _) = ui.allocate_exact_size(vec2(width, row_h(ui)), Sense::hover());
    ui.painter_at(cell).galley(pos2(cell.left() + INDENT, cell.center().y - galley.size().y / 2.0), galley, theme::text_dim());
}

/// What a heading says, `heading` in small capitals and `detail` after a dot, in what the cells `end`
/// adds `at_end` of its row leave: cut short where that is too little, and left out where it would be
/// no more than a letter or two.
fn heading_cells(ui: &mut Ui, heading: &str, detail: &str, accent: Color32, end: impl FnOnce(&mut Ui)) -> Response {
    const LEAST: f32 = 40.0;
    at_end(ui, end);
    if ui.available_width() < LEAST {
        return ui.allocate_response(vec2(ui.available_width().max(0.0), row_h(ui)), Sense::hover());
    }
    let mut job = egui::text::LayoutJob::default();
    let format = |font: FontId, color| egui::TextFormat { font_id: font, color, valign: egui::Align::Center, ..Default::default() };
    job.append(&heading.to_uppercase(), 0.0, format(egui::TextStyle::Small.resolve(ui.style()), accent));
    if !detail.is_empty() {
        job.append(&format!(" · {detail}"), 0.0, format(FontId::proportional(NOTE_TEXT), theme::text_dim()));
    }
    cell_of(ui, egui::Label::new(job))
}

/// A square cell at a row's start with a fold arrow, pointing right when what it folds is folded
/// and down when it is open, saying so on hover.
pub fn fold_cell(ui: &mut Ui, folded: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(row_h(ui)), Sense::click());
    fold_button(ui, rect, response, folded)
}

/// A fold arrow in a cell at `rect` that `response` is of.
fn fold_button(ui: &Ui, rect: Rect, response: Response, folded: bool) -> Response {
    if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, hover_tint());
    }
    fold_arrow(ui.painter(), rect.center(), folded, response.hovered());
    outline(ui.painter(), rect);
    fold_info(ui, response, folded)
}

/// A fold arrow on its own around `center`, for what draws itself with `painter` (a track's name, a
/// strip of the mixer): folding is told by its click.
pub fn fold_toggle(ui: &Ui, painter: &egui::Painter, center: Pos2, id: egui::Id, folded: bool) -> Response {
    let response = ui.interact(Rect::from_center_size(center, vec2(16.0, 16.0)).intersect(painter.clip_rect()), id, Sense::click());
    fold_arrow(painter, center, folded, response.hovered());
    fold_info(ui, response, folded)
}

fn fold_info(ui: &Ui, response: Response, folded: bool) -> Response {
    let does = if folded { "Expand" } else { "Collapse" };
    response.widget_info(|| WidgetInfo::labeled(WidgetType::CollapsingHeader, ui.is_enabled(), does));
    response.on_hover_text(does)
}

/// The arrow of what folds, around `c`: pointing right when it is folded, and down when it is open.
pub fn fold_arrow(painter: &egui::Painter, c: Pos2, folded: bool, hovered: bool) {
    let points = if folded { vec![c + vec2(-2.0, -4.0), c + vec2(3.0, 0.0), c + vec2(-2.0, 4.0)] } else { vec![c + vec2(-4.0, -2.0), c + vec2(4.0, -2.0), c + vec2(0.0, 3.0)] };
    painter.add(Shape::convex_polygon(points, if hovered { theme::text() } else { theme::text_dim() }, Stroke::NONE));
}

/// How wide a `folded_strip` is.
pub const FOLDED_W: f32 = 26.0;

/// Whether a card can be picked, and is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    /// Not something picked, as a track's own card.
    No,
    /// One that a click picks, and whether it is picked.
    By(bool),
}

/// A card, as the device panel's: its ground and outline, with a line of `accent` along its top
/// edge to edge, so cards side by side meet in one line of colours; then what `add` puts on it.
/// One that can be picked takes the clicks on it that nothing on it takes (the response, named
/// `name`), and picked it is tinted in the theme's accent, over what is on it.
pub fn card<R>(ui: &mut Ui, id_salt: impl std::hash::Hash, rect: Rect, name: &str, accent: Color32, pick: Pick, add: impl FnOnce(&mut Ui) -> R) -> (R, Option<Response>) {
    let painter = ui.painter().clone();
    painter.rect(rect, 0.0, theme::panel_dark(), Stroke::new(1.0_f32, theme::separator()), egui::StrokeKind::Inside);
    edge(&painter, rect, Edge::Top, accent);
    // Taken before what is on it, so that is over it and takes its own clicks first.
    let response = match pick {
        Pick::No => None,
        Pick::By(picked) => {
            let response = ui.interact(rect, ui.id().with(("card", id_salt)), Sense::click());
            response.widget_info(|| WidgetInfo::selected(WidgetType::Other, true, picked, name));
            Some(response)
        }
    };
    let inner = add(ui);
    if pick == Pick::By(true) {
        painter.rect_filled(rect, 0.0, theme::accent().gamma_multiply(0.12));
    }
    (inner, response)
}

/// A + drawn as two strokes, so it sits exactly on `center`.
pub fn plus(painter: &egui::Painter, center: egui::Pos2, half: f32, width: f32, color: Color32) {
    painter.line_segment([center - vec2(half, 0.0), center + vec2(half, 0.0)], Stroke::new(width, color));
    painter.line_segment([center - vec2(0.0, half), center + vec2(0.0, half)], Stroke::new(width, color));
}

/// The colour of an `add_card`'s +, brighter while it is pointed at.
pub fn add_color(hot: bool) -> Color32 {
    if hot { Color32::WHITE } else { Color32::from_white_alpha(120) }
}

/// The place after cards or strips where another is added, filling `rect`: outlined as they are, a +
/// in its middle in the colour `mark` gives (none where nothing can be added now).
pub fn add_card(ui: &Ui, id_salt: impl std::hash::Hash, rect: Rect, name: &str, mark: impl FnOnce(&Response) -> Option<Color32>) -> Response {
    let response = ui.interact(rect, ui.id().with(id_salt), Sense::click());
    name_area(&response, name);
    outline(ui.painter(), rect);
    if let Some(color) = mark(&response) {
        plus(ui.painter(), rect.center(), 4.5, 1.5, color);
    }
    response
}

/// Something folded to a strip `FOLDED_W` wide (a device, its modulators), `id_salt` telling it
/// from others, filling `rect`: its fold arrow at the top, then the cells `add` puts under it, one
/// row high, then `text` running down the rest, dim when `dim` (a device switched off), and a moon at its
/// foot when it is `resting`. Says how its
/// arrow and its text were used: either clicked unfolds it, and its text may be dragged.
pub fn folded_strip(ui: &mut Ui, id_salt: impl std::hash::Hash, rect: Rect, text: &str, dim: bool, resting: bool, add: impl FnOnce(&mut Ui)) -> (Response, Response) {
    let mut strip = ui.new_child(egui::UiBuilder::new().id_salt(id_salt).max_rect(rect).layout(egui::Layout::top_down_justified(egui::Align::Center)));
    strip.set_clip_rect(rect.intersect(ui.clip_rect()));
    strip.spacing_mut().item_spacing = vec2(-1.0, -1.0);
    let (cell, arrow) = strip.allocate_exact_size(vec2(rect.width(), theme::ROW_H), Sense::click());
    let arrow = fold_button(&strip, cell, arrow, true);
    add(&mut strip);
    let top = strip.min_rect().bottom() - 1.0;
    let foot = if resting { theme::ROW_H } else { 0.0 };
    let room = Rect::from_min_max(pos2(rect.left(), top), rect.max - vec2(0.0, foot));
    if resting {
        let moon = Rect::from_min_max(pos2(rect.left(), room.bottom()), rect.max);
        resting_mark(&strip, moon, &strip.interact(moon, strip.id().with("resting"), Sense::hover()));
    }
    let label = strip.interact(room, strip.id().with("folded_label"), Sense::click_and_drag());
    label.widget_info(|| WidgetInfo::labeled(WidgetType::Button, strip.is_enabled(), text));
    let painter = strip.painter_at(room);
    if label.hovered() {
        painter.rect_filled(room, 0.0, hover_tint());
    }
    // Turned a quarter clockwise, reading down, cut short with "…" where it runs out of room.
    let color = if (dim || resting) && !label.hovered() { theme::text_dim() } else { theme::text() };
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), egui::TextStyle::Button.resolve(ui.style()), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width((room.height() - 16.0).max(0.0));
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let at = pos2(room.center().x + galley.size().y / 2.0, room.top() + 8.0);
    painter.add(egui::epaint::TextShape::new(at, galley, color).with_angle(PI / 2.0));
    outline(&painter, room);
    (arrow, label)
}

/// `count` `KNOB_CELL`s across `ui`, in rows of as many as fit: see `Table::grid`.
fn cells_across(ui: &mut Ui, count: usize, stretch: bool, mut add: impl FnMut(&mut Ui, usize)) {
    if count == 0 {
        return;
    }
    let width = ui.available_width();
    // Cells side by side share their lines: n of them take n cells less a line each, and one line.
    let fit = (((width - 1.0) / (KNOB_CELL.x - 1.0)).floor().max(1.0) as usize).min(count);
    // A full row is stretched to fill the width; a short one only so far, the rest left blank.
    let (cols, cell_w) = match stretch {
        true if count >= fit => (fit, (width - 1.0) / fit as f32),
        true => (fit, (width / fit as f32).min(KNOB_CELL.x * 1.75)),
        false => (((width + 1.0) / (KNOB_CELL.x - 1.0)).floor().max(1.0) as usize, KNOB_CELL.x - 1.0),
    };
    let fills = stretch && count >= fit;
    for start in (0..count).step_by(cols) {
        let (row, _) = ui.allocate_exact_size(vec2(width, KNOB_CELL.y), Sense::hover());
        outline(ui.painter(), row);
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
            outline(ui.painter(), cell);
        }
    }
}

/// Puts what `add` adds at the end of `ui`'s row, from the right (so the first it adds is the last
/// in the row). Comes before what fills the row, which then takes the room this leaves.
pub fn at_end<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let room = ui.available_rect_before_wrap();
    let mut end = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(egui::Layout::right_to_left(egui::Align::Center)));
    let inner = add(&mut end);
    // Up to the line of the last it added, which what comes before it shares.
    let left = end.available_rect_before_wrap().right();
    ui.set_max_width((left - room.left()).max(0.0));
    // egui puts what comes next at the start of a row it has narrowed.
    ui.add_space(room.left() - ui.cursor().left());
    inner
}

/// How much is left of the look of what isn't heard.
pub const UNHEARD: f32 = 0.55;

/// Fades what follows in `ui`, the row of what is muted or not soloed, while it is `off`.
pub fn unheard(ui: &mut Ui, off: bool) {
    if off {
        ui.multiply_opacity(UNHEARD);
    }
}

/// How much is left of the colours of what rests.
const RESTING: f32 = 0.35;

/// The colour of what is told by `color` while it is at work, `resting` or not.
pub fn at_work(color: Color32, resting: bool) -> Color32 {
    if resting { color.gamma_multiply(RESTING) } else { color }
}

/// A moon at the end of a row: what the row names rests, it isn't run.
pub fn resting_cell(ui: &mut Ui) {
    let (cell, mark) = ui.allocate_exact_size(vec2(theme::ROW_H, theme::ROW_H), Sense::hover());
    resting_mark(ui, cell, &mark);
}

/// The moon of a `resting_cell` in `rect`, which `area` is over.
fn resting_mark(ui: &Ui, rect: Rect, area: &Response) {
    let font = egui::TextStyle::Button.resolve(ui.style());
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, MOON, font, theme::accent());
    name_area(area, "Resting");
    area.clone().on_hover_text("Resting: nothing goes into it and nothing is left in it to be heard, so it takes no processing until something comes");
}

const MOON: &str = "🌙";

/// A title (a window's, a card's) in the rest of its row, dim when what it names is off.
pub fn title_cell(ui: &mut Ui, title: &str, on: bool) -> Response {
    let color = if on { theme::text() } else { theme::text_dim() };
    let text = egui::RichText::new(title).strong().color(color);
    cell_of(ui, egui::Label::new(text).selectable(false))
}

/// How wide a row is that has a fold arrow, a `title_cell` and `segment`s of `texts`, and no more.
pub fn title_row_width(ui: &Ui, title: &str, texts: &[&str]) -> f32 {
    let title = egui::WidgetText::from(egui::RichText::new(title).strong()).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Body);
    let segments: f32 = texts.iter().map(|text| text_width(ui, text) + BUTTON_PAD).sum();
    (theme::ROW_H + title.size().x + 2.0 * INDENT + segments).ceil()
}

/// A `title_cell` that what it names is dragged by, as a `T` (see `dropped`): all of the cell takes
/// hold of it. What is dragged shows by a `drag_label`. A click on it is the caller's (a device's
/// title picks the device).
pub fn title_handle<T: std::any::Any + Send + Sync>(ui: &mut Ui, title: &str, on: bool, dragged: T) -> Response {
    let (cell, id) = (ui.available_rect_before_wrap(), ui.next_auto_id().with("handle"));
    title_cell(ui, title, on);
    let handle = ui.interact(cell, id, Sense::click_and_drag());
    name_area(&handle, "Title");
    handle.dnd_set_drag_payload(dragged);
    handle
}

/// What is being dragged, beside the pointer: its name, in a line of its `color`.
pub fn drag_label(ctx: &egui::Context, name: &str, color: Color32) {
    let Some(pointer) = ctx.pointer_latest_pos() else { return };
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("drag_label")));
    let galley = painter.layout_no_wrap(name.to_string(), egui::TextStyle::Body.resolve(&ctx.style()), theme::text());
    let label = Rect::from_min_size(pointer + vec2(14.0, 8.0), vec2(galley.size().x + 2.0 * INDENT, theme::ROW_H));
    painter.rect_filled(label, 0.0, theme::header());
    painter.rect_stroke(label, 0.0, Stroke::new(1.0_f32, color), egui::StrokeKind::Inside);
    painter.galley(pos2(label.left() + INDENT, label.center().y - galley.size().y / 2.0), galley, theme::text());
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
}

/// Text in the rest of a row, cut short with "…" where it doesn't fit.
pub fn text_cell(ui: &mut Ui, text: impl Into<String>) -> Response {
    cell_of(ui, egui::Label::new(text.into()))
}

/// A `text_cell` of note text: a count, a placeholder, what something is.
pub fn note_cell(ui: &mut Ui, text: impl Into<String>) -> Response {
    cell_of(ui, egui::Label::new(note_text(text)))
}

/// What the row it is in does, for who points at a "?" at the row's end: see `Table::explain`.
pub fn explain_cell(ui: &mut Ui, text: impl Into<String>) {
    let spare = ui.available_rect_before_wrap();
    let mark = help(ui, spare, text.into());
    ui.set_max_width((mark.left() - spare.left()).max(0.0));
}

/// A "?" at the end of `spare`, a row's blank, that says `text` pointed at, and at once clicked. Gives
/// where it is.
fn help(ui: &Ui, spare: Rect, text: String) -> Rect {
    const WIDTH: f32 = 18.0;
    let mark = Rect::from_min_max(pos2(spare.right() - WIDTH, spare.top()), spare.max);
    // It looks like a button, and egui shows no text over what was just clicked: so a click asks for it.
    let response = ui.interact(mark, ui.id().with(("help", &text)), Sense::click());
    let color = if response.hovered() { theme::accent() } else { theme::text_dim().gamma_multiply(0.6) };
    ui.painter().text(mark.center(), Align2::CENTER_CENTER, "?", FontId::proportional(NOTE_TEXT), color);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), "What this does"));
    let asked = ui.data(|d| d.get_temp(response.id)).unwrap_or(false);
    let said = response.contains_pointer() && (asked || response.clicked());
    if said != asked {
        ui.data_mut(|d| d.insert_temp(response.id, said));
    }
    if said {
        egui::Tooltip::for_widget(&response).show(|ui| ui.label(text));
    } else {
        response.on_hover_text(text);
    }
    mark
}

/// Note text as wide as it is, among what is `at_end` of a row; left out where what fills the row
/// would have no room for its own.
pub fn end_note(ui: &mut Ui, text: impl Into<String>) -> Response {
    const LEAST: f32 = 60.0;
    let galley = egui::WidgetText::from(note_text(text)).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Body);
    let width = galley.size().x + INDENT;
    if ui.available_width() < width + LEAST {
        return left_out(ui);
    }
    let (rect, response) = ui.allocate_exact_size(vec2(width, row_h(ui)), Sense::hover());
    ui.painter().galley(pos2(rect.left(), rect.center().y - galley.size().y / 2.0), galley, theme::text_dim());
    response
}

/// A `text_cell` saying something is wrong.
pub fn warning_cell(ui: &mut Ui, text: impl Into<String>) -> Response {
    cell_of(ui, egui::Label::new(warning_text(text)))
}

/// A `note_cell` for someone or something with a colour, which a dot before its text shows.
pub fn note_cell_of(ui: &mut Ui, color: Color32, text: impl Into<String>) -> Response {
    dot_cell(ui, color);
    note_cell(ui, text)
}

/// The dot before the text of a cell for someone or something with a colour.
fn dot_cell(ui: &mut Ui, color: Color32) {
    let (cell, _) = ui.allocate_exact_size(vec2(DOT_W, row_h(ui)), Sense::hover());
    dot(ui.painter(), pos2(cell.left() + INDENT, cell.center().y), color);
}

/// A cell taking the rest of a row, with `label` at its start.
fn cell_of(ui: &mut Ui, label: egui::Label) -> Response {
    let size = vec2(ui.available_width(), row_h(ui));
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_size(size);
        // Where there is no room for the "…" either, it doesn't run over what is after it.
        ui.shrink_clip_rect(ui.max_rect());
        ui.add_space(INDENT);
        ui.add(label.truncate())
    })
    .inner
}

/// Dim text in a cell as wide as it: what the cells after it in the row set, or what they are.
pub fn caption_cell(ui: &mut Ui, text: impl Into<String>) -> Response {
    let room = ui.available_width();
    fitted_cell(ui, note_text(text).into(), INDENT, room)
}

/// A cell as wide as `text` and the space of `pad` round it, where that is no wider than `room`; else
/// it is cut short with "…", and says it whole on hover.
fn fitted_cell(ui: &mut Ui, text: egui::WidgetText, pad: f32, room: f32) -> Response {
    let galley = text.into_galley(ui, Some(egui::TextWrapMode::Truncate), (room - 2.0 * pad).max(0.0), egui::TextStyle::Body);
    let (cell, response) = ui.allocate_exact_size(vec2(galley.size().x + 2.0 * pad, row_h(ui)), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, ui.is_enabled(), galley.text()));
    ui.painter().galley(cell.center() - galley.size() / 2.0, galley.clone(), theme::text());
    if galley.elided { response.on_hover_text(galley.text()) } else { response }
}

/// A `caption_cell` for something with a colour, which a dot before its text shows (a line in a graph).
pub fn caption_cell_of(ui: &mut Ui, color: Color32, text: &str) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(NOTE_TEXT), theme::text_dim());
    let (cell, response) = ui.allocate_exact_size(vec2(DOT_W + galley.size().x + INDENT * 2.0, row_h(ui)), Sense::hover());
    dot(ui.painter(), pos2(cell.left() + INDENT, cell.center().y), color);
    ui.painter().galley(pos2(cell.left() + DOT_W + INDENT, cell.center().y - galley.size().y / 2.0), galley, theme::text_dim());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, ui.is_enabled(), text));
    response
}

/// A `readout` in a cell as wide as it.
pub fn readout_cell(ui: &mut Ui, text: impl Into<String>) -> Response {
    sign_cell(ui, readout_text(text, theme::text_dim()))
}

/// A note in a cell as wide as it, beside what fills the row: what just happened, how many more
/// there are.
pub fn aside_cell(ui: &mut Ui, text: impl Into<String>) -> Response {
    sign_cell(ui, note_text(text))
}

/// How wide an `aside_cell` is.
pub fn aside_width(ui: &Ui, text: &str) -> f32 {
    width_in(ui, text, FontId::proportional(NOTE_TEXT)) + 20.0
}

/// Text with a look of its own (the app's name, a light, what is watched while it plays) in a cell
/// as wide as it. At a row's end it is cut short with "…" (its whole text on hover) where there is
/// no room for it.
pub fn sign_cell(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> Response {
    let room = if from_end(ui) { ui.available_width() } else { f32::INFINITY };
    let cell = fitted_cell(ui, text.into(), 10.0, room);
    sides(ui, cell.rect);
    cell
}

/// The type of a shortcut's keys.
const KEY_TEXT: f32 = 10.0;

/// A shortcut's `key` in a cell as wide as it, `name` saying what a click on it does: change the
/// shortcut, which it is marked for while that goes on.
pub fn key_cell(ui: &mut Ui, name: &str, key: &str, changing: bool, unassigned: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(key.to_string(), FontId::monospace(KEY_TEXT), Color32::PLACEHOLDER);
    let (cell, response) = ui.allocate_exact_size(vec2(galley.size().x + 2.0 * INDENT, row_h(ui)), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), changing, name));
    let (fill, ink) = match (changing, response.hovered()) {
        (true, _) => (theme::accent().gamma_multiply(0.18), theme::accent()),
        (false, hovered) if unassigned => (theme::arm().gamma_multiply(if hovered { 0.3 } else { 0.15 }), theme::arm()),
        (false, true) => (theme::row_selected(), theme::text()),
        (false, false) => (theme::header(), theme::text().gamma_multiply(0.9)),
    };
    let painter = ui.painter();
    painter.rect_filled(cell, 0.0, fill);
    if changing {
        edge(painter, cell, Edge::Bottom, theme::accent());
    }
    painter.galley(cell.center() - galley.size() / 2.0, galley, ink);
    sides(ui, cell);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// How wide a `key_cell` and an `aside_cell` after it, saying what the shortcut `does`, are in a row
/// of such.
pub fn shortcut_width(ui: &Ui, key: &str, does: &str) -> f32 {
    // Less the lines they share with each other and with the next.
    width_in(ui, key, FontId::monospace(KEY_TEXT)) + 2.0 * INDENT + aside_width(ui, does) - 2.0
}

/// An arrow from what is before it in a row to what is after: what moves something, and what it moves.
pub fn arrow_cell(ui: &mut Ui) {
    let (cell, _) = ui.allocate_exact_size(vec2(ARROW_W, row_h(ui)), Sense::hover());
    let (tip, stroke) = (cell.center() + vec2(5.0, 0.0), Stroke::new(1.0_f32, theme::text_dim()));
    for from in [vec2(-10.0, 0.0), vec2(-3.5, -3.5), vec2(-3.5, 3.5)] {
        ui.painter().line_segment([tip + from, tip], stroke);
    }
}

/// A switch in a row, On or Off, as wide either way: its response is changed when it is flipped.
pub fn on_off(ui: &mut Ui, on: &mut bool) -> Response {
    let mut response = toggle_segment(ui, *on, "On", "Off");
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response
}

/// Puts a slider in the rest of a table's row: its bar filling the row but for a cell at the end for
/// its value.
pub fn fill_slider(ui: &mut Ui, slider: egui::Slider<'_>) -> Response {
    const VALUE_W: f32 = 72.0;
    ui.spacing_mut().interact_size.x = VALUE_W;
    ui.spacing_mut().slider_width = (ui.available_width() - VALUE_W + 1.0).max(40.0);
    ui.add(slider)
}

/// A volume in dB, from -60 to +6, as a `fill_slider` in the rest of a row.
pub fn volume_slider(ui: &mut Ui, db: &mut f32) -> Response {
    fill_slider(ui, egui::Slider::new(db, -60.0..=6.0).suffix(" dB").fixed_decimals(1))
}

/// How loud a clip or a slice is of its own, in dB, in the rest of a row (see `model::gain`).
pub fn gain_cell(ui: &mut Ui, db: &mut f32) -> Response {
    use crate::model::gain;
    let shown = |v: f64, _| gain::told(gain::of_db(v as f32));
    let read = |text: &str| text.trim().trim_end_matches("dB").trim().parse().ok().or(text.trim().eq_ignore_ascii_case("off").then_some(gain::OFF as f64));
    fill(ui, egui::DragValue::new(db).range(gain::OFF..=gain::MOST).speed(0.1).custom_formatter(shown).custom_parser(read))
}

/// How far something has come (from 0 to 1), as a bar across the rest of a row with `text` on it.
pub fn progress(ui: &mut Ui, done: f32, text: impl Into<egui::WidgetText>) -> Response {
    let bar = egui::ProgressBar::new(done).text(text).corner_radius(0.0).fill(theme::accent().gamma_multiply(0.35));
    fill(ui, bar.desired_width(ui.available_width()).desired_height(row_h(ui)))
}

/// Puts `widget` in the rest of a table's row, filling it.
pub fn fill(ui: &mut Ui, widget: impl egui::Widget) -> Response {
    let size = vec2(ui.available_width(), row_h(ui));
    ui.spacing_mut().slider_width = size.x;
    ui.add_sized(size, widget)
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

/// What a `level_meter` shows of each side: its peak, and its RMS level where that is known.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Level {
    pub peak: [f32; 2],
    pub rms: Option<[f32; 2]>,
}

/// How long a meter's light at its end is, and the gap between it and the bars.
const LED: f32 = 4.0;
const LED_GAP: f32 = 2.0;

/// Where a meter's bars are in `rect`, standing when it is taller than wide (its lights over
/// them) and lying otherwise (its lights past their right end): what `level_meter` and
/// `meter_scale` both go by.
fn meter_bars(rect: Rect) -> (Rect, bool) {
    let standing = rect.height() >= rect.width();
    let bars = if standing { Rect::from_min_max(pos2(rect.left(), rect.top() + LED + LED_GAP), rect.max) } else { Rect::from_min_max(rect.min, pos2(rect.right() - LED - LED_GAP, rect.bottom())) };
    (bars, standing)
}

/// A meter of a stereo level in `rect`, standing when it is taller than wide and lying otherwise:
/// a bar a side, green up to -6 dBFS, amber to full scale and red over it. Where the RMS level is
/// known it is the bar's solid body, with the peak a lighter part past it; the highest peak of the
/// last moment and a half is held as a line, and the light at the bar's end stays lit once the
/// side went over full scale, until the meter is clicked. Returns the held peak in dBFS, if any.
#[allow(clippy::needless_range_loop)]
pub fn level_meter(ui: &mut Ui, rect: Rect, id: egui::Id, level: Level) -> Option<f32> {
    let peak = level.peak;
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
    name_area(&response, "Meter");
    if response.clicked() {
        hold = Hold::default();
    }
    let _ = response.on_hover_text("Peak hold · click to reset the clip lights");
    let painter = ui.painter_at(rect.expand(1.0));
    let (bars, standing) = meter_bars(rect);
    painter.rect_filled(bars, 0.0, theme::separator());
    let gap = 1.0;
    let across = if standing { bars.width() } else { bars.height() };
    let w = (across - gap) / 2.0;
    // From 0 at the bars' start (bottom or left) to 1 at their end, as a position on the screen.
    let along = |level: f32| if standing { bars.bottom() - meter_level(level) * bars.height() } else { bars.left() + meter_level(level) * bars.width() };
    let side = |ch: usize, a: f32, b: f32| {
        let c = if standing { bars.left() } else { bars.top() } + ch as f32 * (w + gap);
        if standing { Rect::from_min_max(pos2(c, a.min(b)), pos2(c + w, a.max(b))) } else { Rect::from_min_max(pos2(a.min(b), c), pos2(a.max(b), c + w)) }
    };
    let zones = [(0.0f32, 0.5f32, theme::live()), (0.5, 1.0, theme::mute()), (1.0, 2.0, theme::arm())];
    for ch in 0..2 {
        let body = level.rms.map_or(peak[ch], |rms| rms[ch].min(peak[ch]));
        for (from, to, color) in zones {
            // The solid body up to the RMS level, then the peak past it, lighter.
            for (lo, hi, color) in [(0.0, body, color), (body, peak[ch], color.gamma_multiply(0.45))] {
                let (a, b) = (from.max(lo), f32::min(to, hi));
                if b > a && meter_level(b) > meter_level(a) {
                    painter.rect_filled(side(ch, along(a), along(b)), 0.0, color);
                }
            }
        }
        if hold.level[ch] > 1e-4 {
            let at = along(hold.level[ch]);
            painter.rect_filled(side(ch, at - 0.75, at + 0.75), 0.0, if hold.level[ch] >= 1.0 { theme::arm() } else { theme::text() });
        }
        let led = if standing { side(ch, rect.top() + LED, rect.top()) } else { side(ch, rect.right() - LED, rect.right()) };
        painter.rect_filled(led, 0.0, if hold.clip[ch] { theme::arm() } else { theme::panel() });
    }
    for mark in [0.0f32, -6.0, -12.0, -24.0, -48.0] {
        let at = along(10f32.powf(mark / 20.0)).round() + 0.5;
        let notch = if standing { [pos2(bars.left(), at), pos2(bars.left() + 2.0, at)] } else { [pos2(at, bars.bottom() - 2.0), pos2(at, bars.bottom())] };
        painter.line_segment(notch, Stroke::new(1.0_f32, Color32::from_black_alpha(160)));
    }
    ui.data_mut(|d| d.insert_temp(id, hold));
    let top = hold.level[0].max(hold.level[1]);
    (top > 1e-4).then(|| db(top))
}

/// The dB marks of a `level_meter` the same shape as `rect`, beside it (standing) or under it (lying):
/// those there is room for, full scale first.
pub fn meter_scale(painter: &egui::Painter, rect: Rect) {
    let (bars, standing) = meter_bars(rect);
    let mut taken: Vec<Rect> = Vec::new();
    for mark in [0.0f32, -24.0, -12.0, -48.0, -6.0, 6.0] {
        let t = meter_level(10f32.powf(mark / 20.0));
        let text = if mark > 0.0 { format!("+{mark:.0}") } else { format!("{mark:.0}") };
        let (at, align) = if standing { (pos2(rect.left(), bars.bottom() - t * bars.height()), Align2::LEFT_CENTER) } else { (pos2(bars.left() + t * bars.width(), rect.top()), Align2::CENTER_TOP) };
        let text = painter.layout_no_wrap(text, FontId::proportional(8.5), theme::text_dim());
        // The font's line is taller than its figures, so standing they come closer than that.
        let place = align.anchor_size(at, text.size());
        let room = if standing { place.shrink2(vec2(0.0, 1.0)) } else { place.expand2(vec2(1.0, 0.0)) };
        if taken.iter().all(|other| !other.intersects(room)) {
            painter.galley(place.min, text, theme::text_dim());
            taken.push(room);
        }
    }
}

/// A level for meters' readouts: dBFS to a tenth, or -inf for silence.
pub fn db_text(level: f32) -> String {
    if level <= 1e-5 { "-inf".into() } else { format!("{:.1}", db(level)) }
}

/// The colour a level's readout takes: red over full scale, the dim text's in silence.
pub fn db_color(level: f32) -> Color32 {
    if level >= 1.0 {
        theme::arm()
    } else if level <= 1e-5 {
        theme::text_dim()
    } else {
        theme::text()
    }
}

/// A loudness to a tenth of an LU, or a dash where there is none (or nothing over -70 LUFS).
fn lufs_text(lufs: Option<f64>) -> String {
    match lufs {
        Some(v) if v > -70.0 => format!("{v:.1}"),
        _ => "—".into(),
    }
}

/// The loudness a `loudness` graph spans, in LUFS, and the levels it marks (streaming's and
/// broadcast's usual targets).
const LOUDNESS_FLOOR: f64 = -48.0;
const LOUDNESS_MARKS: [f64; 2] = [-14.0, -23.0];

/// Readouts of loudness in `rect` (EBU R 128): the short-term loudness large, and the momentary,
/// integrated, loudness range and highest true peak small beside or under it, as the room allows;
/// under them a graph of the momentary (a line) and short-term loudness (filled) over the last
/// steps of `history` (each 100 ms, as `crate::audio::meter::Analyzer` keeps it), or where there
/// is no room for that a bar of them. A true peak over -1 dBTP is red. Clicking it is for starting
/// the integrated loudness afresh: the caller does that.
pub fn loudness(ui: &mut Ui, rect: Rect, id: egui::Id, reading: &crate::audio::meter::Reading, history: &std::collections::VecDeque<[Option<f64>; 2]>) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    name_area(&response, "Loudness");
    let response = response.on_hover_text("Loudness in LUFS (EBU R 128): S short-term, M momentary, I integrated, LRA its range in LU, TP the highest true peak in dBTP · click to start the integrated loudness, its range and the peaks afresh");
    let painter = ui.painter_at(rect);
    let inner = rect.shrink(6.0);
    let small = FontId::monospace(NOTE_TEXT);
    let label_font = egui::TextStyle::Small.resolve(ui.style());
    let tp = (reading.true_peak > 1e-5).then(|| db(reading.true_peak) as f64);
    let items = [
        ("M", lufs_text(reading.momentary), theme::text()),
        ("I", lufs_text(reading.integrated), theme::accent()),
        ("LRA", reading.range.map_or("—".into(), |r| format!("{r:.1}")), theme::text()),
        ("TP", tp.map_or("-inf".into(), |v| format!("{v:.1}")), if tp.is_some_and(|v| v > -1.0) { theme::arm() } else { theme::text() }),
    ];
    let line_h = 13.0;
    let item_w = 76.0;
    // The short-term loudness, large, with what it is beside it.
    let big = painter.layout_no_wrap(lufs_text(reading.short_term), FontId::monospace(22.0), theme::text());
    let unit = painter.layout_no_wrap("LUFS S".into(), label_font.clone(), theme::text_dim());
    let figure_w = big.size().x.max(unit.size().x);
    painter.galley(inner.min, big.clone(), theme::text());
    painter.galley(pos2(inner.left(), inner.top() + big.size().y), unit.clone(), theme::text_dim());
    let head_h = big.size().y + unit.size().y;
    // The rest in two columns of two right of it where they fit, else under it.
    let beside = inner.width() >= figure_w + 12.0 + 2.0 * item_w;
    let (origin, top_h) = if beside { (pos2(inner.left() + figure_w + 12.0, inner.top() + 3.0), head_h) } else { (pos2(inner.left(), inner.top() + head_h + 3.0), head_h + 3.0 + 2.0 * line_h) };
    let column = if beside { ((inner.right() - origin.x) / 2.0).min(item_w + 20.0) } else { inner.width() / 2.0 };
    for (k, (label, value, color)) in items.iter().enumerate() {
        let at = origin + vec2((k / 2) as f32 * column, (k % 2) as f32 * line_h);
        if at.y + line_h > inner.bottom() + 2.0 {
            continue;
        }
        painter.text(at + vec2(0.0, 1.0), Align2::LEFT_TOP, *label, label_font.clone(), theme::text_dim());
        painter.text(at + vec2(26.0, 0.0), Align2::LEFT_TOP, value, small.clone(), *color);
    }
    let rest = Rect::from_min_max(pos2(inner.left(), inner.top() + top_h + 6.0), inner.max);
    let y_of = |area: Rect, lufs: f64| area.bottom() - ((lufs - LOUDNESS_FLOOR) / -LOUDNESS_FLOOR).clamp(0.0, 1.0) as f32 * area.height();
    if rest.height() >= 24.0 {
        // The graph: a point a step, newest at the right.
        painter.rect_filled(rest, 0.0, theme::bg());
        // Low, only the first is named.
        let apart = y_of(rest, LOUDNESS_MARKS[1]) - y_of(rest, LOUDNESS_MARKS[0]);
        for (k, mark) in LOUDNESS_MARKS.into_iter().enumerate() {
            let y = y_of(rest, mark).round() + 0.5;
            painter.line_segment([pos2(rest.left(), y), pos2(rest.right(), y)], Stroke::new(1.0_f32, theme::grid_sub()));
            if k == 0 || apart >= 10.0 {
                painter.text(pos2(rest.left() + 2.0, y - 1.0), Align2::LEFT_BOTTOM, format!("{mark:.0}"), FontId::proportional(8.5), theme::text_dim().gamma_multiply(0.7));
            }
        }
        let steps = (rest.width() as usize).min(history.len());
        let x = |k: usize| rest.right() - k as f32;
        let newest: Vec<_> = history.iter().rev().take(steps).enumerate().collect();
        for part in newest.split(|(_, [_, short])| !short.is_some_and(|s| s > LOUDNESS_FLOOR)) {
            let loud: Vec<Pos2> = part.iter().rev().filter_map(|(k, [_, short])| short.map(|s| pos2(x(*k), y_of(rest, s)))).collect();
            waveform::area(&painter, &loud, waveform::Until::Level(rest.bottom()), theme::accent().gamma_multiply(0.35));
        }
        let mut line = Vec::new();
        for (k, [momentary, _]) in newest {
            match momentary.filter(|m| *m > LOUDNESS_FLOOR) {
                Some(m) => line.push(pos2(x(k), y_of(rest, m))),
                None if line.len() > 1 => {
                    painter.add(Shape::line(std::mem::take(&mut line), Stroke::new(1.0_f32, theme::text())));
                }
                None => line.clear(),
            }
        }
        if line.len() > 1 {
            painter.add(Shape::line(line, Stroke::new(1.0_f32, theme::text())));
        }
        if let Some(i) = reading.integrated.filter(|i| *i > LOUDNESS_FLOOR) {
            let y = y_of(rest, i).round() + 0.5;
            painter.line_segment([pos2(rest.left(), y), pos2(rest.right(), y)], Stroke::new(1.0_f32, theme::accent()));
        }
    } else if rest.height() >= 3.0 {
        // A bar across: -48 to 0 LUFS, the short-term solid, the momentary and integrated lines.
        let gauge = Rect::from_min_max(pos2(rest.left(), rest.bottom() - 4.0), rest.max);
        painter.rect_filled(gauge, 1.0, theme::separator());
        let x = |lufs: f64| gauge.left() + ((lufs - LOUDNESS_FLOOR) / -LOUDNESS_FLOOR).clamp(0.0, 1.0) as f32 * gauge.width();
        if let Some(s) = reading.short_term.filter(|s| *s > LOUDNESS_FLOOR) {
            painter.rect_filled(Rect::from_min_max(gauge.min, pos2(x(s), gauge.bottom())), 1.0, theme::accent().gamma_multiply(0.7));
        }
        for (value, color) in [(reading.momentary, theme::text()), (reading.integrated, theme::accent())] {
            if let Some(v) = value.filter(|v| *v > LOUDNESS_FLOOR) {
                painter.line_segment([pos2(x(v), gauge.top() - 1.0), pos2(x(v), gauge.bottom() + 1.0)], Stroke::new(1.5_f32, color));
            }
        }
    }
    response
}

/// A scrolling spectrogram filling the rest of `ui` (see `super::spectrogram`): `fresh` is the
/// sound, mono, that came since the last frame at `rate`, `id` tells it from others.
pub fn spectrogram(ui: &mut Ui, id: egui::Id, rate: f32, fresh: &[f32]) -> Response {
    super::spectrogram::show(ui, id, rate, fresh)
}

/// A scrolling waveform of a stereo sound in `rect`, newest at the right: a column for each of
/// the latest `columns`, the left side's peak up from the middle and the right side's down, in a
/// colour mixed from the theme's waveform colours as its bass, mids and highs were strong.
pub fn band_waveform(painter: &egui::Painter, rect: Rect, columns: &std::collections::VecDeque<crate::audio::meter::Column>) {
    painter.rect_filled(rect, 0.0, theme::bg());
    let mid = rect.center().y.round();
    let half = rect.height() * 0.5 - 1.0;
    let faint = Stroke::new(1.0_f32, theme::grid_sub());
    for k in [-0.5f32, 0.5] {
        let y = (mid - k * half).round() + 0.5;
        painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], faint);
    }
    let ppp = painter.ctx().pixels_per_point();
    // The middle on a pixel's edge, as the line there is.
    let plot = Rect::from_x_y_ranges(rect.x_range(), mid - half..=mid + half);
    waveform::trace(painter, plot, Tint::Spectrum(1.0), |across| {
        across.map(|x| {
            let back = ((rect.right() - x) * ppp).floor();
            let column = if back < 0.0 { None } else { columns.iter().rev().nth(back as usize) };
            let Some(column) = column.filter(|c| (c.peak[0] + c.peak[1]) * half > 0.25) else { return Column::GAP };
            let shares = column.bands.map(|p| p.max(0.0).sqrt());
            let total = shares.iter().sum::<f32>().max(1e-9);
            Column { weights: [shares[0] / total, shares[2] / total], ..Column::of([-column.peak[1].min(1.0), column.peak[0].min(1.0)]) }
        })
    });
    painter.line_segment([pos2(rect.left(), mid + 0.5), pos2(rect.right(), mid + 0.5)], Stroke::new(1.0_f32, theme::grid_beat()));
}

/// How alike the two sides of `samples` are, from -1 (opposite) through 0 (unrelated) to 1 (the
/// same); none for silence, or with one side silent.
pub fn correlation<'a>(samples: impl IntoIterator<Item = &'a [f32; 2]>) -> Option<f32> {
    let (mut lr, mut ll, mut rr) = (0f64, 0f64, 0f64);
    for [l, r] in samples.into_iter().copied() {
        lr += (l * r) as f64;
        ll += (l * l) as f64;
        rr += (r * r) as f64;
    }
    let energy = (ll * rr).sqrt();
    (energy > 1e-9).then(|| (lr / energy) as f32)
}

/// Where a goniometer's picture is, for what is drawn over it.
#[derive(Clone, Copy)]
pub struct StereoField {
    pub centre: Pos2,
    /// How far from the middle its edge is.
    pub half: f32,
}

impl StereoField {
    /// Where a sample is in it: what the sides share up, what sets them apart across, the left
    /// louder toward the left. A sound on one side alone lies half way between.
    pub fn at(&self, [l, r]: [f32; 2]) -> Pos2 {
        let (mid, side) = ((l + r) * std::f32::consts::FRAC_1_SQRT_2, (r - l) * std::f32::consts::FRAC_1_SQRT_2);
        self.centre + vec2(side.clamp(-1.0, 1.0), -mid.clamp(-1.0, 1.0)) * self.half
    }

    fn dots<'a>(&self, painter: &egui::Painter, samples: impl IntoIterator<Item = &'a [f32; 2]> + Clone, color: Color32) {
        let peak = samples.clone().into_iter().map(|s| s[0].abs().max(s[1].abs())).fold(0f32, f32::max);
        let gain = if peak > 1e-4 { (0.9 / peak).min(8.0) } else { 1.0 };
        for sample in samples.into_iter().step_by(2) {
            painter.rect_filled(Rect::from_center_size(self.at(sample.map(|x| x * gain)), vec2(1.5, 1.5)), 0.0, color);
        }
    }
}

/// A goniometer of the latest `samples` of a sound, over those `before` what a device did to it
/// (dim; none elsewhere), each enlarged to fill it, and how alike its sides are as a bar under it.
pub fn stereo_scope<'a>(ui: &Ui, rect: Rect, before: impl IntoIterator<Item = &'a [f32; 2]> + Clone, samples: impl IntoIterator<Item = &'a [f32; 2]> + Clone) -> StereoField {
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
    painter.text(pos2(c.x - 3.0, field.top() + 2.0), Align2::RIGHT_TOP, "M", FontId::proportional(8.5), theme::text_dim());
    painter.text(pos2(field.left() + 3.0, c.y), Align2::LEFT_CENTER, "L", FontId::proportional(8.5), theme::text_dim());
    painter.text(pos2(field.right() - 3.0, c.y), Align2::RIGHT_CENTER, "R", FontId::proportional(8.5), theme::text_dim());
    let scope = StereoField { centre: c, half };
    scope.dots(&painter, before, theme::text_dim().gamma_multiply(0.4));
    scope.dots(&painter, samples.clone(), theme::accent().gamma_multiply(0.55));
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
    scope
}

/// How big a cell of a `CellGrid` is (a slot of the Clip Launcher), with the lines it shares with
/// those round it.
const GRID_CELL: egui::Vec2 = vec2(116.0, 40.0);
/// How wide the cells down a `CellGrid`'s start are, which name its rows.
const GRID_START_W: f32 = 52.0;
/// How wide a slim column of a `CellGrid` is: two buttons in its head.
const GRID_SLIM_W: f32 = theme::ROW_H * 2.0 - 1.0;
/// How tall a band over the heads of a `CellGrid` is.
const GRID_BAND_H: f32 = 16.0;

/// How wide a column of a `CellGrid` is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GridColumn {
    /// Wide enough for a slot.
    Full,
    /// For buttons alone: what stands for a group of columns.
    Slim,
}

/// A band over the heads of some columns next to each other, showing that they belong together.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct GridBand {
    pub columns: std::ops::Range<usize>,
    /// How many bands it is inside of, over it.
    pub level: usize,
}

/// A cell of a `CellGrid`, for its caller to fill.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum GridCell {
    /// Where the heads and the start meet.
    Corner,
    /// The head of a column, one row high.
    Head(usize),
    /// The cell at a row's start, naming it.
    Start(usize),
    /// The band of this index over the heads.
    Band(usize),
    /// The cell under the last row's start, one row high.
    Foot,
    /// The cell of a column in a row.
    Cell(usize, usize),
}

/// The first column and row of a `CellGrid` wholly in view.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct GridView {
    pub column: usize,
    pub row: usize,
}

/// A table of cells in columns and rows (the Clip Launcher's slots): a row of heads across the
/// top, a cell naming each row down its start, and the cells between, sharing their lines as a
/// table's rows do. Bands over the heads hold columns together. Where it is larger than its room it
/// scrolls both ways, its bands, its heads and its start staying in view. Each cell is a row of cells of its own (`fold_cell`, `text_cell`, `at_end`…),
/// as tall as it is.
pub struct CellGrid {
    id: egui::Id,
    columns: Vec<GridColumn>,
    rows: usize,
    bands: Vec<GridBand>,
}

impl CellGrid {
    /// A grid of `columns` and `rows`, `id_salt` telling it from others in its table.
    pub fn new(id_salt: impl std::hash::Hash, columns: Vec<GridColumn>, rows: usize) -> Self {
        Self { id: egui::Id::new(id_salt), columns, rows, bands: Vec::new() }
    }

    /// With `bands` over its heads.
    pub fn bands(self, bands: Vec<GridBand>) -> Self {
        Self { bands, ..self }
    }

    /// The grid under the rows of `table` so far, filling the rest of it, `add` filling the cells in
    /// view. Says how far it is scrolled.
    pub fn show(self, table: &mut Table<'_>, mut add: impl FnMut(&mut Ui, GridCell)) -> GridView {
        // Sharing their lines, each takes a point less than its size.
        let row_step = GRID_CELL.y - 1.0;
        let band_step = GRID_BAND_H - 1.0;
        let bands_h = self.bands.iter().map(|b| b.level + 1).max().unwrap_or(0) as f32 * band_step;
        let head_h = bands_h + theme::ROW_H;
        // How far each column's start is from the first's, and the last one's end.
        let mut starts = vec![0.0];
        for column in &self.columns {
            let width = if *column == GridColumn::Slim { GRID_SLIM_W } else { GRID_CELL.x };
            starts.push(starts[starts.len() - 1] + width - 1.0);
        }
        let columns = self.columns.len();
        let content = vec2(GRID_START_W + starts[columns], head_h + self.rows as f32 * row_step + theme::ROW_H - 1.0);
        let output = egui::ScrollArea::both().id_salt(self.id).auto_shrink([false, false]).show_viewport(table.ui(), |ui, viewport| {
            let (area, _) = ui.allocate_exact_size(content.max(ui.available_size()), Sense::hover());
            // On whole points, so that the lines are sharp wherever it is scrolled to.
            let origin = area.min.round();
            let seen = ui.clip_rect();
            let corner = Rect::from_min_size((origin + viewport.min.to_vec2()).round(), vec2(GRID_START_W, head_h));
            let heads = Rect::from_x_y_ranges(corner.right()..=seen.right(), corner.y_range()).intersect(seen);
            let start = Rect::from_x_y_ranges(corner.x_range(), corner.bottom()..=seen.bottom()).intersect(seen);
            let body = Rect::from_min_max(pos2(corner.right(), corner.bottom()), seen.max).intersect(seen);
            // Of the columns from one to another, with the line after the last.
            let across = |from: usize, to: usize| {
                let first = origin.x + GRID_START_W - 1.0;
                egui::Rangef::new(first + starts[from], first + starts[to] + 1.0)
            };
            let row_y = |r: usize| origin.y + head_h - 1.0 + r as f32 * row_step;
            let row = |r: usize| egui::Rangef::new(row_y(r), row_y(r) + GRID_CELL.y);
            let head = egui::Rangef::new(corner.bottom() - theme::ROW_H, corner.bottom());
            let mut cell = |ui: &mut Ui, rect: Rect, clip: Rect, what: GridCell| {
                if !clip.intersects(rect) {
                    return;
                }
                let mut cell = ui.new_child(egui::UiBuilder::new().id_salt(what).max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
                cell.set_clip_rect(clip.intersect(rect));
                cell.spacing_mut().item_spacing.x = -1.0;
                cell.spacing_mut().interact_size.y = rect.height();
                mark_row(&mut cell);
                add(&mut cell, what);
                outline(cell.painter(), rect);
            };
            for r in 0..self.rows {
                for c in 0..columns {
                    cell(ui, Rect::from_x_y_ranges(across(c, c + 1), row(r)), body, GridCell::Cell(c, r));
                }
            }
            for r in 0..self.rows {
                cell(ui, Rect::from_x_y_ranges(corner.x_range(), row(r)), start, GridCell::Start(r));
            }
            let foot = Rect::from_min_size(pos2(corner.left(), row_y(self.rows)), vec2(GRID_START_W, theme::ROW_H));
            cell(ui, foot, start, GridCell::Foot);
            for c in 0..columns {
                cell(ui, Rect::from_x_y_ranges(across(c, c + 1), head), heads, GridCell::Head(c));
            }
            for (i, band) in self.bands.iter().enumerate() {
                let top = corner.top() + band.level as f32 * band_step;
                let whole = across(band.columns.start, band.columns.end);
                // From where it comes into view, so that its name does too.
                let shown = egui::Rangef::new(whole.min.max(corner.right() - 1.0), whole.max);
                if shown.span() > 1.0 {
                    cell(ui, Rect::from_x_y_ranges(shown, egui::Rangef::new(top, top + GRID_BAND_H)), heads, GridCell::Band(i));
                }
            }
            cell(ui, corner, corner.intersect(seen), GridCell::Corner);
        });
        let offset = output.state.offset;
        // One a hair out of view counts as in it.
        GridView { column: starts.iter().position(|x| *x + 1.0 >= offset.x).unwrap_or(columns), row: (offset.y / row_step - 0.01).ceil().max(0.0) as usize }
    }
}

/// How tall the bar along a slot's foot showing how far round its clip is.
const SLOT_PROGRESS_H: f32 = 4.0;

/// A play triangle in `rect`'s middle.
fn play_glyph(painter: &egui::Painter, rect: Rect, color: Color32, filled: bool) {
    let c = rect.center();
    let points = vec![c + vec2(-3.5, -5.0), c + vec2(5.0, 0.0), c + vec2(-3.5, 5.0)];
    match filled {
        true => painter.add(Shape::convex_polygon(points, color, Stroke::NONE)),
        false => painter.add(Shape::closed_line(points, Stroke::new(1.2_f32, color))),
    };
}

/// A stop square in `rect`'s middle.
fn stop_glyph(painter: &egui::Painter, rect: Rect, color: Color32) {
    painter.rect_filled(Rect::from_center_size(rect.center(), vec2(8.0, 8.0)), 1.0, color);
}

/// A square cell with a stop square, lit while there is something for it to stop, `name` saying
/// what it stops.
fn stop_cell(ui: &mut Ui, lit: bool, name: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(row_h(ui)), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), name));
    if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, hover_tint());
    }
    stop_glyph(ui.painter(), rect, if lit { theme::text() } else { theme::text_dim().gamma_multiply(0.6) });
    sides(ui, rect);
    response
}

/// Whether something blinking is lit now, at about two blinks a second; asks for the frames that
/// blink it.
fn blink(ui: &Ui) -> bool {
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    (ui.input(|i| i.time) * 4.0) as i64 % 2 == 0
}

/// A slot of the Clip Launcher, a cell of its `CellGrid`: empty, or its clip's kind, name and a
/// small picture of it on the clip's colour, with how it plays (a slot playing shows how far round
/// it is, one waiting to start blinks) and the key that launches it. Built as a `ListRow` is.
pub struct SlotCell<'a> {
    clip: Option<(&'a str, &'a str, Color32)>,
    picture: Option<&'a Picture<'a>>,
    launched: crate::launch::State,
    progress: Option<f32>,
    key: Option<String>,
    /// Out of reach: a group's slot, which launches the slots of its tracks.
    group: bool,
}

impl<'a> SlotCell<'a> {
    pub fn empty() -> Self {
        Self { clip: None, picture: None, launched: Default::default(), progress: None, key: None, group: false }
    }

    /// A slot holding a clip: its name, the badge of its kind and its colour.
    pub fn clip(name: &'a str, badge: &'a str, color: Color32) -> Self {
        Self { clip: Some((name, badge, color)), ..Self::empty() }
    }

    /// A group's slot, launching what its tracks hold in its row.
    pub fn group(color: Color32, filled: bool) -> Self {
        Self { clip: filled.then_some(("", "", color)), group: true, ..Self::empty() }
    }

    pub fn picture(self, draw: &'a Picture<'a>) -> Self {
        Self { picture: Some(draw), ..self }
    }

    /// How it plays, and how far round its clip is while it does (0 to 1).
    pub fn launched(self, state: crate::launch::State, progress: Option<f32>) -> Self {
        Self { launched: state, progress, ..self }
    }

    /// The key that launches it.
    pub fn key(self, key: Option<String>) -> Self {
        Self { key, ..self }
    }

    /// The slot in the cell `ui` is, `id` its own.
    pub fn show(self, ui: &mut Ui, id: egui::Id) -> Response {
        use crate::launch::State;
        let rect = ui.max_rect();
        let response = ui.interact(rect, id, Sense::click_and_drag());
        let name = match self.clip {
            Some((name, ..)) if !self.group => format!("Slot {name}"),
            Some(_) => "Group slot".into(),
            None => "Empty slot".into(),
        };
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), &name));
        let painter = ui.painter();
        // Inside the cell's line.
        let inner = rect.shrink(1.0);
        let hovered = response.hovered();
        let lit = !matches!(self.launched, State::Queued) || blink(ui);
        let playing = matches!(self.launched, State::Playing | State::Recording | State::Stopping);
        let tone = if self.launched == State::Recording { theme::arm() } else { theme::live() };
        let button = if self.group { inner } else { Rect::from_min_size(inner.min, vec2(20.0, inner.height())) };
        // The key that launches it, at its top right, which its name stops short of.
        let key = self.key.map(|key| painter.layout_no_wrap(key, FontId::monospace(BADGE_TEXT), theme::text()));
        let name_end = inner.right() - 4.0 - key.as_ref().map_or(0.0, |k| k.size().x + 6.0);
        match self.clip {
            None => {
                if hovered && !self.group {
                    painter.rect_filled(rect, 0.0, hover_tint());
                    painter.text(rect.center(), Align2::CENTER_CENTER, "+", FontId::proportional(BAR_TEXT), theme::text_dim());
                }
            }
            Some((name, badge, color)) => {
                let body = theme::clip_body(color, playing, false, 1.0);
                painter.rect_filled(rect, 0.0, body);
                if hovered {
                    painter.rect_filled(rect, 0.0, hover_tint());
                }
                let ink = theme::contrast_text(body);
                let glyph = if playing || (self.launched == State::Queued && lit) { tone } else { ink.gamma_multiply(0.7) };
                play_glyph(painter, button, glyph, playing || self.launched == State::Queued);
                if !self.group {
                    let text = Rect::from_min_max(pos2(button.right(), inner.top() + 2.0), pos2(name_end, inner.top() + 14.0));
                    painter.text(text.left_center(), Align2::LEFT_CENTER, badge, FontId::monospace(BADGE_TEXT), ink.gamma_multiply(0.7));
                    small_text(painter, text.with_min_x(text.left() + 24.0), name, ink);
                    if let Some(draw) = self.picture {
                        draw(painter, Rect::from_min_max(pos2(button.right(), inner.top() + 16.0), pos2(inner.right() - 4.0, inner.bottom() - SLOT_PROGRESS_H - 2.0)));
                    }
                }
            }
        }
        if let Some(progress) = self.progress {
            let bar = Rect::from_min_max(pos2(inner.left(), inner.bottom() - SLOT_PROGRESS_H), inner.max);
            painter.rect_filled(bar, 0.0, theme::panel_dark());
            painter.rect_filled(bar.with_max_x(bar.left() + bar.width() * progress.clamp(0.0, 1.0)), 0.0, tone);
        }
        if self.launched == State::Stopping && blink(ui) {
            painter.rect_stroke(inner, 0.0, Stroke::new(1.0_f32, theme::text_dim()), egui::StrokeKind::Inside);
        }
        if playing || (self.launched == State::Queued && lit) {
            painter.rect_stroke(inner, 0.0, Stroke::new(1.5_f32, tone), egui::StrokeKind::Inside);
        }
        if let Some(galley) = key {
            let tag = Rect::from_min_size(pos2(inner.right() - galley.size().x - 6.0, inner.top() + 2.0), galley.size() + vec2(4.0, 0.0));
            painter.rect_filled(tag, 2.0, theme::header());
            painter.galley(tag.min + vec2(2.0, 0.0), galley, theme::text());
        }
        response
    }
}

/// What the head of a column of the Clip Launcher was used for.
pub struct ColumnHead {
    /// Its name, which picks its track.
    pub name: Response,
    /// The stop button.
    pub stop: Response,
}

/// The head of a column of the Clip Launcher, a head of its `CellGrid`: its track's colour at its
/// start (as a lane's name has it), its name, and at its end the button stopping what plays there,
/// lit while something does.
pub struct ColumnHeadCell<'a> {
    name: &'a str,
    color: Color32,
    selected: bool,
    playing: bool,
}

impl<'a> ColumnHeadCell<'a> {
    pub fn new(name: &'a str, color: Color32) -> Self {
        ColumnHeadCell { name, color, selected: false, playing: false }
    }

    /// Its track is the one selected.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Something plays in it.
    pub fn playing(mut self, playing: bool) -> Self {
        self.playing = playing;
        self
    }

    /// The head in the cell `ui` is.
    pub fn show(self, ui: &mut Ui) -> ColumnHead {
        let ColumnHeadCell { name, color, selected, playing } = self;
        let rect = ui.max_rect();
        if selected {
            ui.painter().rect_filled(rect, 0.0, theme::selection());
        }
        ui.painter().rect_filled(rect.with_max_x(rect.left() + 3.0), 0.0, color);
        let stop = at_end(ui, |ui| stop_cell(ui, playing, &format!("Stop {name}")));
        let (cell, name_response) = ui.allocate_exact_size(vec2(ui.available_width(), row_h(ui)), Sense::click());
        name_response.widget_info(|| WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), selected, name));
        if name_response.hovered() {
            ui.painter().rect_filled(cell, 0.0, hover_tint());
        }
        small_text(ui.painter(), cell.shrink2(vec2(INDENT, 0.0)), name, theme::text());
        ColumnHead { name: name_response, stop: stop.on_hover_text(STOPS) }
    }
}

const STOPS: &str = "Stop what plays here, at the next bar";

/// The head of a group's slim column in the Clip Launcher: its fold arrow, and the button stopping
/// what plays in the group, called `name`, which its `band_cell` shows. Gives the arrow and the button.
pub fn group_head_cell(ui: &mut Ui, name: &str, folded: bool, selected: bool, playing: bool) -> (Response, Response) {
    if selected {
        ui.painter().rect_filled(ui.max_rect(), 0.0, theme::selection());
    }
    let fold = fold_cell(ui, folded);
    (fold, stop_cell(ui, playing, &format!("Stop {name}")).on_hover_text(STOPS))
}

/// A band over the heads of a `CellGrid`, `id` its own: a group's colour across its columns, its
/// name at the start.
pub fn band_cell(ui: &mut Ui, id: egui::Id, name: &str, color: Color32, selected: bool) -> Response {
    let rect = ui.max_rect();
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), selected, name));
    ui.painter().rect_filled(rect, 0.0, color);
    if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, hover_tint());
    }
    small_text(ui.painter(), rect.shrink2(vec2(4.0, 0.0)), name, theme::contrast_text(color));
    response.on_hover_text(name)
}

/// Two buttons in a cell at a list's end, adding to it (`add` saying what) and, where one can go,
/// taking its last away (`remove`). Says which was clicked: true for adding.
pub fn add_remove_cell(ui: &mut Ui, add: &str, remove: &str, can_remove: bool) -> Option<bool> {
    let mut clicked = None;
    columns(ui, 2, |ui, i| {
        let (text, tip) = if i == 0 { ("+", add) } else { ("−", remove) };
        let enabled = i == 0 || can_remove;
        if ui.add_enabled_ui(enabled, |ui| fill_segment(ui, false, text)).inner.on_hover_text(tip).clicked() {
            clicked = Some(i == 0);
        }
    });
    clicked
}

/// A row's cell at the start of the Clip Launcher, a start of its `CellGrid`: its number, and the
/// button launching all of it, lit while one of its slots plays.
pub fn scene_cell(ui: &mut Ui, id: egui::Id, row: usize, filled: bool, playing: bool) -> Response {
    let rect = ui.max_rect();
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), format!("Launch row {}", row + 1)));
    let painter = ui.painter();
    if response.hovered() && filled {
        painter.rect_filled(rect, 0.0, hover_tint());
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    painter.text(pos2(rect.left() + INDENT, rect.center().y), Align2::LEFT_CENTER, (row + 1).to_string(), font, theme::text_dim());
    if filled {
        let button = Rect::from_min_size(pos2(rect.right() - 22.0, rect.top()), vec2(18.0, rect.height()));
        play_glyph(painter, button, if playing { theme::live() } else { theme::text_dim() }, playing);
    }
    response.on_hover_text("Launch this row: its slots play, the other tracks stop")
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

    #[test]
    fn a_sound_lies_in_the_stereo_field_where_it_is_panned() {
        let field = StereoField { centre: pos2(100.0, 100.0), half: 50.0 };
        // How far a sound panned to `at` points from up, in the way from one side alone to the other.
        let turn = |at: f64| {
            let to = field.at(crate::audio::stereo::pan(at).map(|side| side as f32 * 0.5)) - field.centre;
            to.x.atan2(-to.y) / std::f32::consts::FRAC_PI_4
        };
        for at in [-1.0, -0.4, 0.0, 0.25, 1.0] {
            assert!((turn(at) - at as f32).abs() < 1e-3, "panned to {at} it points to {}", turn(at));
        }
        assert_eq!(field.at([0.0; 2]), field.centre);
        assert!((field.at([0.5, -0.5]).y - 100.0).abs() < 1e-4, "what the sides don't share at all lies flat");
    }

    /// A line along a cell's side, and the cell's own ground, end on the same pixels whatever part of
    /// one the cell starts and ends on.
    #[test]
    fn a_line_along_a_cell_is_as_long_as_the_cell_at_every_scale() {
        let ctx = egui::Context::default();
        let (ground, accent) = (Color32::from_rgb(1, 2, 3), Color32::from_rgb(200, 210, 220));
        // Where what is drawn in `color` ends, in pixels.
        let reach = |meshes: &[egui::ClippedPrimitive], color: Color32, pixels: f32| {
            let mut all = Rect::NOTHING;
            for p in meshes {
                let egui::epaint::Primitive::Mesh(mesh) = &p.primitive else { continue };
                mesh.vertices.iter().filter(|v| v.color == color).for_each(|v| all.extend_with(v.pos));
            }
            all * pixels
        };
        for pixels in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
            for k in 0..64 {
                let rect = Rect::from_min_max(pos2(10.0 + k as f32 / 32.0, 3.0), pos2(80.0 + k as f32 * 5.0 / 32.0, 30.0));
                for side in [Edge::Left, Edge::Top, Edge::Bottom] {
                    let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(200.0, 100.0))), ..Default::default() };
                    ctx.set_pixels_per_point(pixels);
                    let _ = ctx.run(input.clone(), |_| {});
                    let output = ctx.run(input, |ctx| {
                        let painter = ctx.layer_painter(egui::LayerId::background());
                        painter.rect_filled(rect, 0.0, ground);
                        edge(&painter, rect, side, accent);
                    });
                    assert_eq!(output.pixels_per_point, pixels);
                    let meshes = ctx.tessellate(output.shapes, pixels);
                    let line = reach(&meshes, accent, pixels);
                    let whole = Rect::from_min_max((rect.min.to_vec2() * pixels).round().to_pos2(), (rect.max.to_vec2() * pixels).round().to_pos2());
                    let off = |a: f32, b: f32| (a - b).abs() > 0.01;
                    let wrong = match side {
                        Edge::Left => off(line.left(), whole.left()) || off(line.top(), whole.top()) || off(line.bottom(), whole.bottom()),
                        Edge::Top => off(line.top(), whole.top()) || off(line.left(), whole.left()) || off(line.right(), whole.right()),
                        Edge::Bottom => off(line.bottom(), whole.bottom()) || off(line.left(), whole.left()) || off(line.right(), whole.right()),
                    };
                    assert!(!wrong, "{side:?} at {pixels}: {line:?} along {whole:?}");
                    // The ground's own fades out within half a pixel past its end.
                    let filled = reach(&meshes, ground, pixels);
                    assert!((filled.right() - whole.right()).abs() <= 0.51, "{filled:?} is {whole:?}");
                }
            }
        }
    }

    #[test]
    fn of_a_graphs_handles_the_nearest_in_reach_is_dragged() {
        let ctx = egui::Context::default();
        let frame = |handles: &[Handle<u8>], x: f32, pressed: Option<bool>| {
            let pos = pos2(x, 100.0);
            let button = pressed.map(|pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
            let events = [egui::Event::PointerMoved(pos)].into_iter().chain(button).collect();
            let mut found = None;
            let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                    let (rect, graph) = ui.allocate_exact_size(vec2(400.0, 200.0), Sense::drag());
                    let held = super::handles(&ui.painter_at(rect), &graph, handles);
                    found = Some((held.on.map(|h| h.sets), held.dragged().map(|(sets, at)| (sets, at.x))));
                });
            });
            found.unwrap()
        };
        let handle = |sets, x| Handle::new(sets, "Level", pos2(x, 100.0), Color32::RED);
        let near = [handle(1, 100.0), handle(2, 106.0), handle(3, 106.0)];
        frame(&near, 200.0, None);
        assert_eq!(frame(&near, 200.0, None), (None, None), "none is in reach");
        assert_eq!(frame(&near, 97.0, None), (Some(1), None));
        assert_eq!(frame(&near, 104.0, None), (Some(2), None), "nearer, and before the one in its place");
        frame(&near, 104.0, Some(true));
        assert_eq!(frame(&near, 150.0, None), (Some(2), Some((2, 150.0))));
        assert_eq!(frame(&near, 100.0, None), (Some(2), Some((2, 100.0))), "past another it stays in hand");
        assert_eq!(frame(&near, 100.0, Some(false)), (Some(2), None), "let go");
        assert_eq!(frame(&near, 100.0, None), (Some(1), None));
        // Dragging from where there is none takes none on the way.
        frame(&near, 200.0, None);
        frame(&near, 200.0, Some(true));
        assert_eq!(frame(&near, 100.0, None), (None, None));
        frame(&near, 100.0, Some(false));
        // In a graph too small to aim in the nearest is taken from anywhere.
        let far = near.map(Handle::anywhere);
        frame(&far, 300.0, None);
        frame(&far, 300.0, Some(true));
        assert_eq!(frame(&far, 310.0, None), (Some(2), Some((2, 310.0))));
        frame(&far, 310.0, Some(false));
    }

    /// What `draw` gives in the last of a few frames, the pointer doing `events` one a frame: egui
    /// learns sizes as it draws.
    fn drawn<R>(ctx: &egui::Context, events: &[egui::Event], mut draw: impl FnMut(&mut Ui) -> R) -> R {
        let mut given = None;
        for event in [None, None].into_iter().chain(events.iter().map(Some)).chain([None, None]) {
            let _ = ctx.run(egui::RawInput { events: event.cloned().into_iter().collect(), ..Default::default() }, |ctx| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| given = Some(draw(ui)));
            });
        }
        given.unwrap()
    }

    /// Where the tests' tables are.
    const AREA: Rect = Rect { min: Pos2::ZERO, max: pos2(300.0, 250.0) };

    /// A table filling `AREA`, as `drawn`.
    fn drawn_table<R>(mut add: impl FnMut(&mut Table<'_>) -> R) -> R {
        drawn(&egui::Context::default(), &[], |ui| table_in(ui, "table", AREA, &mut add))
    }

    #[test]
    fn a_label_keeps_to_its_line_and_all_of_the_shortcuts_fit() {
        let ctx = egui::Context::default();
        theme::load(&ctx);
        let cut = |label: &str, width: f32| {
            drawn(&ctx, &[], |ui| {
                let text = label_text(ui, label, label_width(width));
                assert!(text.rows.len() == 1 && text.size().x <= label_width(width) - INDENT, "{label} in {width}");
                text.elided
            })
        };
        assert!(cut("What a plugin calls one of its settings", 1000.0));
        for spec in crate::keymap::specs() {
            assert!(!cut(spec.label, 1000.0), "{}", spec.label);
        }
    }

    #[test]
    fn a_heading_gives_way_to_the_buttons_at_its_rows_end() {
        let ctx = egui::Context::default();
        for width in [300.0, 170.0, 140.0, 118.0, 60.0] {
            let (heading, button) = drawn(&ctx, &[], |ui| {
                table_in(ui, ("card", width as u32), Rect::from_min_size(Pos2::ZERO, vec2(width, 100.0)), |table| {
                    let mut button = Rect::NOTHING;
                    let heading = table.title_with("Instruments", "", |ui| {
                        segment(ui, false, "Editor");
                        button = segment(ui, false, "Presets").rect;
                    });
                    (heading.rect, button)
                })
            });
            assert!(heading.right() <= button.left().max(0.0) + 1.0, "{width} wide: {heading} and {button}");
        }
    }

    #[test]
    fn a_rows_end_leaves_the_rest_to_what_fills_it() {
        let row = |ui: &mut Ui| {
            let [last, before] = at_end(ui, |ui| ["×", "+"].map(|text| segment(ui, false, text).rect));
            (last, before, text_field(ui, &mut String::new(), "").rect)
        };
        let ((last, before, field), bare) = drawn_table(|table| (table.row("Name", row), table.line(row)));
        assert_eq!(last.right(), 300.0, "the first added is the last in the row");
        assert_eq!(before.right(), last.left() + 1.0, "they share the line between them");
        assert!((field.left() - label_width(300.0) + 1.0).abs() < 0.01 && field.right() == before.left() + 1.0, "from the label to them: {field}");
        assert_eq!((bare.0, bare.1), (last.translate(vec2(0.0, bare.0.top() - last.top())), before.translate(vec2(0.0, bare.0.top() - last.top()))), "with a label or without");
        assert_eq!((bare.2.left(), bare.2.right()), (0.0, before.left() + 1.0));
        // So does a name, however long, cut short.
        let (end, name) = drawn_table(|table| table.line(|ui| (at_end(ui, |ui| segment(ui, false, "×").rect), title_cell(ui, &"Long ".repeat(40), true).rect)));
        assert!(name.right() <= end.left() + 1.0, "{name} runs over {end}");
    }

    #[test]
    fn cells_of_what_isnt_a_button_share_their_lines_from_both_ends() {
        let mut size = 12.0;
        let mut cells = |ui: &mut Ui| [segment(ui, false, "A").rect, number_cell(ui, egui::DragValue::new(&mut size)).rect, segment(ui, false, "B").rect];
        let (from_start, from_end) = drawn_table(|table| (table.line(&mut cells), table.line(|ui| at_end(ui, &mut cells))));
        let [a, number, b] = from_start;
        assert_eq!((number.left(), b.left()), (a.right() - 1.0, number.right() - 1.0));
        let [a, number, b] = from_end;
        assert_eq!((number.right(), b.right()), (a.left() + 1.0, number.left() + 1.0));
        // A colour fills its cell.
        let mut color = Color32::RED;
        let [a, color, b] = drawn_table(|table| table.line(|ui| [segment(ui, false, "A").rect, color_cell(ui, &mut color, egui::color_picker::Alpha::Opaque).rect, segment(ui, false, "B").rect]));
        assert_eq!((color.left(), b.left()), (a.right() - 1.0, color.right() - 1.0));
    }

    /// A bar over the top of `AREA`, as `drawn`.
    const BAR: Rect = Rect { min: Pos2::ZERO, max: pos2(300.0, 36.0) };

    #[test]
    fn a_bars_cells_are_all_as_tall_as_it_and_share_their_lines() {
        let (mut tempo, mut name) = (120.0, String::from("Layout"));
        let cells = drawn(&egui::Context::default(), &[], |ui| {
            bar(ui, "bar", BAR, |ui| {
                [
                    sign_cell(ui, "mms").rect,
                    tab_button(ui, true, "Mix").rect,
                    number_cell(ui, egui::DragValue::new(&mut tempo)).rect,
                    Dropdown::new("grid").show(ui, "Auto", |_| {}).rect,
                    segment_of(ui, Color32::RED, "Ada").rect,
                    text_field(ui, &mut name, "").rect,
                    segment(ui, false, "Pen").rect,
                ]
            })
        });
        assert!(cells.iter().all(|c| c.y_range() == BAR.y_range()), "{cells:?}");
        assert!(cells.windows(2).all(|c| (c[1].left() - c[0].right() + 1.0).abs() < 0.01), "{cells:?}");
        // The first one's line is that of what is beside the bar.
        assert_eq!(cells[0].left(), -1.0);
    }

    #[test]
    fn a_bar_leaves_out_what_its_end_has_no_room_for() {
        let names = ["Timeline", "Clip", "Fold", "MPE"];
        for width in [300.0, 170.0, 120.0, 70.0, 20.0] {
            let rect = Rect::from_min_size(Pos2::ZERO, vec2(width, 36.0));
            let (end, title) = drawn(&egui::Context::default(), &[], |ui| {
                bar(ui, "bar", rect, |ui| (at_end(ui, |ui| names.map(|name| segment(ui, false, name).rect)), text_cell(ui, "Bassline in the second verse").interact_rect))
            });
            let shown: Vec<Rect> = end.into_iter().filter(|c| c.width() > 0.0).collect();
            assert!(shown.iter().all(|c| c.left() >= -1.0), "{width} wide: {shown:?}");
            assert!(shown.iter().all(|c| title.right() <= c.left() + 1.0), "{width} wide: {title} runs over {shown:?}");
            assert_eq!(shown.len() == names.len(), width == 300.0, "{width} wide: {shown:?}");
        }
    }

    #[test]
    fn what_a_bar_has_no_room_for_is_scrolled_up_to_its_end() {
        let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -1e5), modifiers: Default::default() };
        let draw = |ui: &mut Ui| {
            bar(ui, "bar", BAR, |ui| {
                let end = at_end(ui, |ui| segment(ui, false, "Settings").rect);
                let cells = scrolled(ui, "cells", |ui| [(); 12].map(|_| segment(ui, false, "Record").rect));
                (end, cells.inner_rect, cells.inner)
            })
        };
        let ctx = egui::Context::default();
        ctx.style_mut(|s| s.animation_time = 0.0);
        let (end, room, cells) = drawn(&ctx, &[egui::Event::PointerMoved(BAR.left_center() + vec2(20.0, 0.0))], draw);
        assert!(room.right() <= end.left() + 1.0, "{room} runs over {end}");
        assert!(cells[0].left() <= 0.0 && cells[11].right() > end.left(), "{cells:?}");
        let mut events = vec![wheel];
        events.extend([const { egui::Event::WindowFocused(true) }; 60]);
        let (_, _, cells) = drawn(&ctx, &events, draw);
        assert!((cells[11].right() - room.right()).abs() < 0.5, "{:?} isn't at the end of {room}", cells[11]);
    }

    #[test]
    fn shortcuts_are_as_wide_as_they_are_reckoned_to_be() {
        let ctx = egui::Context::default();
        theme::load(&ctx);
        for (key, does) in [("Cmd+Shift+A", "Screenshot for Claude"), ("↑", "Up")] {
            let (first, next, more) = drawn(&ctx, &[], |ui| {
                table_in(ui, "table", Rect::from_min_size(Pos2::ZERO, vec2(600.0, 100.0)), |table| {
                    let (first, next) = table.line(|ui| {
                        let first = key_cell(ui, does, key, false, false).rect;
                        aside_cell(ui, does);
                        (first, key_cell(ui, does, key, false, false).rect)
                    });
                    assert!((next.left() - first.left() - shortcut_width(table.ui(), key, does)).abs() < 0.01, "{does}");
                    let more = table.line(|ui| aside_cell(ui, "+7 more").rect.width() - aside_width(ui, "+7 more"));
                    (first, next, more)
                })
            });
            assert!(first.right() < next.left() && more.abs() < 0.01, "{does}: {more}");
        }
    }

    #[test]
    fn a_lanes_name_keeps_to_its_cell() {
        let cell = Rect::from_min_size(pos2(10.0, 20.0), vec2(56.0, 16.0));
        for name in ["Slices", "Filter Envelope Amount"] {
            let named = drawn(&egui::Context::default(), &[], |ui| lane_name(ui, egui::Id::new("lane"), cell, Some(Color32::RED), name).rect);
            assert_eq!(named, cell, "{name}");
        }
    }

    #[test]
    fn blocks_share_the_width_and_are_as_tall_as_the_tallest() {
        let rows = |n: usize| move |table: &mut Table<'_>| (0..n).for_each(|_| table.heading("A"));
        let blocks = drawn_table(|table| table.blocks(3, |row| [row.block(rows(1)).rect, row.block(rows(3)).rect, row.block(rows(2)).rect]));
        assert!(blocks.iter().all(|b| b.height() == 3.0 * theme::ROW_H - 2.0), "{blocks:?}");
        assert_eq!((blocks[0].left(), blocks[2].right()), (0.0, 300.0));
        assert!(blocks.windows(2).all(|b| b[1].left() == b[0].right() - 1.0), "{blocks:?}");
        assert!(blocks.iter().all(|b| (b.width() - 302.0 / 3.0).abs() <= 1.0), "{blocks:?}");
        // One with a size of its own leaves the others the rest.
        let blocks = drawn_table(|table| table.blocks(2, |row| [row.block_of(120.0, rows(1)).rect, row.block(rows(1)).rect]));
        assert_eq!(blocks.map(|b| b.width()), [120.0, 181.0]);
    }

    #[test]
    fn a_long_lists_rows_lie_as_a_tables_do_however_far_it_is_scrolled() {
        let count = 200;
        let wheel = |down: f32| egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -down), modifiers: Default::default() };
        for down in [0.0, 333.0, 1e5] {
            let ctx = egui::Context::default();
            // Scrolled at once, not little by little.
            ctx.style_mut(|s| s.animation_time = 0.0);
            let mut events = vec![egui::Event::PointerMoved(AREA.center()), wheel(down)];
            events.extend([const { egui::Event::WindowFocused(true) }; 60]);
            let shown: Vec<(usize, Rect)> = drawn(&ctx, &events, |ui| {
                table_in(ui, "list", AREA, |table| {
                    let mut shown = Vec::new();
                    List::new("rows").rows(table, count, |table, i| shown.push((i, table.line(|ui| ui.max_rect()))));
                    shown
                })
            });
            assert!(shown.windows(2).all(|w| w[1].0 == w[0].0 + 1 && (w[1].1.top() - w[0].1.bottom() + 1.0).abs() < 0.01), "scrolled {down}: {shown:?}");
            let (first, last) = (shown[0], *shown.last().unwrap());
            assert!(first.1.top() <= AREA.top() && last.1.bottom() >= AREA.bottom() - 0.01, "scrolled {down}, from {first:?} to {last:?}");
            match down {
                0.0 => assert_eq!((first.0, first.1.top()), (0, 0.0)),
                1e5 => assert!(last.0 == count - 1 && (last.1.bottom() - AREA.bottom()).abs() < 0.01, "{last:?}"),
                _ => assert!(first.0 > 5),
            }
        }
    }

    #[test]
    fn choices_share_a_tables_width_however_long_they_are() {
        // Their texts with the room round them would take more than there is.
        let labels = ["Off", "Repitch the whole", "Beats", "Stretch", "Tonal", "Nothing"];
        let cells = drawn_table(|table| table.line(|ui| {
            let mut cells = Vec::new();
            columns(ui, labels.len(), |ui, k| cells.push(fill_segment(ui, false, labels[k]).rect));
            cells
        }));
        assert_eq!((cells[0].left(), cells[5].right()), (0.0, 300.0));
        assert!(cells.windows(2).all(|c| c[1].left() == c[0].right() - 1.0 && (c[1].width() - c[0].width()).abs() <= 5.0), "{cells:?}");
    }

    #[test]
    fn choices_lie_closer_together_where_that_keeps_them_in_one_row() {
        for labels in [["Classic", "Wavetable", "Sample", "Granular", "Additive"].as_slice(), &["Sine", "Triangle", "Saw", "Square", "Pulse", "Noise"], &["On", "Off"]] {
            let tall = drawn_table(|table| table.line(|ui| { choices(ui, labels, 0, Color32::WHITE); ui.min_rect().height() }));
            assert!(tall <= theme::ROW_H, "{labels:?} are {tall} tall");
        }
    }

    #[test]
    fn a_menus_cells_are_as_wide_as_their_texts() {
        let names = ["C", "C#", "D", "D#"];
        let cells = drawn(&egui::Context::default(), &[], |ui| {
            let mut cells = Vec::new();
            egui::Area::new(egui::Id::new("menu")).show(ui.ctx(), |ui| columns(ui, names.len(), |ui, k| cells.push((menu_choice(ui, false, names[k]).rect, text_width(ui, names[k])))));
            cells
        });
        assert!(cells.iter().all(|(cell, text)| cell.width() >= text + 20.0), "{cells:?}");
        assert!(cells.windows(2).all(|c| c[1].0.left() >= c[0].0.right() - 1.0), "{cells:?}");
    }

    #[test]
    fn a_graph_is_called_something_and_keeps_inside_its_line() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut graph = None;
        let out = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| table(ui, |table| graph = Some(table.graph("Levels", 60.0, Sense::hover()))));
        });
        let (painter, response) = graph.unwrap();
        assert_eq!((response.rect.height(), painter.clip_rect()), (60.0, response.rect.shrink(1.0)));
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        assert!(nodes.iter().any(|(_, node)| node.label() == Some("Levels")));
    }

    #[test]
    fn escape_leaves_a_field_or_a_list_in_a_panel_before_the_panel() {
        let ctx = egui::Context::default();
        let (mut name, mut pattern) = ("Lead".to_string(), 0);
        let mut draw = |ui: &mut Ui| {
            let opener = segment(ui, false, "Settings");
            let inside = panel(&opener, opener.id.with("settings"), Opener::Below, |ui| {
                table(ui, |table| {
                    let field = table.row("Name", |ui| text_field(ui, &mut name, "").rect.center());
                    let list = table.row("Pattern", |ui| Dropdown::new("pattern").show_value(ui, &mut pattern, [(0, "Grid"), (1, "Swing")]).rect.center());
                    [field, list]
                })
            });
            (opener.rect.center(), inside)
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let click = |at| [egui::Event::PointerMoved(at), button(at, true), button(at, false)];
        let escape = [egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }];
        let open_in_it = || (typed_in(&ctx).is_some(), egui::Popup::is_any_open(&ctx));
        let opener = drawn(&ctx, &[], &mut draw).0;
        let [field, list] = drawn(&ctx, &click(opener), &mut draw).1.expect("a click opens it");
        for (at, open) in [(field, (true, false)), (list, (false, true))] {
            drawn(&ctx, &click(at), &mut draw);
            assert_eq!(open_in_it(), open);
            assert!(drawn(&ctx, &escape, &mut draw).1.is_some(), "the panel stays");
            assert_eq!(open_in_it(), (false, false));
        }
        assert!(popup_open(&ctx));
        assert!(drawn(&ctx, &escape, &mut draw).1.is_none(), "with nothing open in it, the panel is left");
        assert!(!popup_open(&ctx));
    }

    #[test]
    fn keys_step_through_a_list_and_stop_at_its_ends() {
        assert_eq!(stepped(5, Some(2), ListStep::By(1)), Some(3));
        assert_eq!(stepped(5, Some(4), ListStep::By(1)), Some(4));
        assert_eq!(stepped(5, Some(0), ListStep::By(-1)), Some(0));
        assert_eq!(stepped(5, Some(1), ListStep::By(10)), Some(4));
        assert_eq!((stepped(5, None, ListStep::By(1)), stepped(5, None, ListStep::By(-1))), (Some(0), Some(4)));
        assert_eq!((stepped(5, Some(2), ListStep::First), stepped(5, Some(2), ListStep::Last)), (Some(0), Some(4)));
        assert_eq!(stepped(0, None, ListStep::By(1)), None);
    }

    #[test]
    fn a_letter_typed_goes_to_the_next_choice_starting_with_it() {
        let themes = ["Dark", "Adwaita Dark", "Amberwood", "Ao", "Autumn", "Autumn Night", "Ayu Dark", "Beans", "bogster"];
        let to = |at, typed| typed_to(&themes, at, typed);
        // One letter: the next starting with it, round from the end.
        assert_eq!(to(Some(0), "a"), Some(1));
        assert_eq!(to(Some(1), "a"), Some(2));
        assert_eq!(to(Some(6), "a"), Some(1));
        assert_eq!(to(None, "d"), Some(0));
        // Again and again: each next one.
        assert_eq!(to(Some(2), "aa"), Some(3));
        // Upper and lower case alike.
        assert_eq!(to(Some(7), "B"), Some(8));
        // A few letters: the first from here that starts with them all, this one too.
        assert_eq!(to(Some(1), "au"), Some(4));
        assert_eq!(to(Some(4), "autumn"), Some(4));
        assert_eq!(to(Some(4), "autumn n"), Some(5));
        assert_eq!(to(Some(4), "ayu d"), Some(6));
        assert_eq!((to(Some(2), "xy"), to(Some(2), "x"), to(Some(2), "")), (None, None, None));
        assert_eq!(typed_to(&[], None, "a"), None);
    }

    #[test]
    fn keys_pick_from_an_open_drop_downs_list_as_clicks_do() {
        let ctx = egui::Context::default();
        let names = ["Dark", "Adwaita Dark", "Amberwood", "Ao", "Beans", "Carbon"];
        let (theme, picks) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
        let draw = |ui: &mut Ui| {
            let mut chosen = theme.get();
            let response = Dropdown::new("theme").show_value(ui, &mut chosen, names.iter().enumerate().map(|(i, n)| (i, *n)));
            if response.changed() {
                picks.set(picks.get() + 1);
            }
            theme.set(chosen);
            response.rect.center()
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let key = |key, modifiers| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
        let down = key(egui::Key::ArrowDown, Default::default());
        let at = drawn(&ctx, &[], draw);
        drawn(&ctx, &[egui::Event::PointerMoved(at), button(at, true), button(at, false)], draw);
        assert!(list_open(&ctx));
        // Each step picks at once, as a click does, and the list stays open to go on.
        drawn(&ctx, std::slice::from_ref(&down), draw);
        assert_eq!((theme.get(), picks.get()), (1, 1));
        drawn(&ctx, &[down.clone(), down.clone()], draw);
        assert_eq!((theme.get(), picks.get()), (3, 3));
        drawn(&ctx, &[key(egui::Key::ArrowUp, Default::default())], draw);
        assert_eq!(theme.get(), 2);
        drawn(&ctx, &[egui::Event::Text("c".into())], draw);
        assert_eq!(theme.get(), 5);
        drawn(&ctx, &[key(egui::Key::Home, Default::default())], draw);
        assert_eq!((theme.get(), list_open(&ctx)), (0, true));
        // A key with Command is left for the shortcuts.
        let undo = key(egui::Key::Z, egui::Modifiers::COMMAND);
        let _ = ctx.run(egui::RawInput { events: vec![undo.clone()], ..Default::default() }, |ctx| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| draw(ui));
            assert!(ctx.input(|i| i.events.contains(&undo)));
        });
        // Enter closes it, with what the keys picked kept.
        drawn(&ctx, &[key(egui::Key::Enter, Default::default())], draw);
        assert!(!egui::Popup::is_any_open(&ctx) && !list_open(&ctx));
        assert_eq!((theme.get(), picks.get()), (0, 6));
    }

    #[test]
    fn where_a_drop_down_picks_on_enter_the_keys_only_light_a_choice_until_then() {
        let ctx = egui::Context::default();
        let names = ["Default", "MacBook Speakers", "Studio Display", "USB Interface"];
        let (device, picks) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
        let draw = |ui: &mut Ui| {
            let mut chosen = device.get();
            let response = Dropdown::new("device").picks_on_enter().show_value(ui, &mut chosen, names.iter().enumerate().map(|(i, n)| (i, *n)));
            if response.changed() {
                picks.set(picks.get() + 1);
            }
            device.set(chosen);
            response.rect.center()
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let key = |key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        let at = drawn(&ctx, &[], draw);
        let open = [egui::Event::PointerMoved(at), button(at, true), button(at, false)];
        drawn(&ctx, &open, draw);
        drawn(&ctx, &[key(egui::Key::ArrowDown), key(egui::Key::ArrowDown)], draw);
        drawn(&ctx, &[egui::Event::Text("u".into())], draw);
        assert_eq!((device.get(), picks.get(), list_open(&ctx)), (0, 0, true));
        // Enter picks the one lit, as a click on it would, and closes the list.
        drawn(&ctx, &[key(egui::Key::Enter)], draw);
        assert_eq!((device.get(), picks.get()), (3, 1));
        assert!(!egui::Popup::is_any_open(&ctx));
        // Escape leaves it without picking.
        drawn(&ctx, &open, draw);
        drawn(&ctx, &[key(egui::Key::Home), key(egui::Key::Escape)], draw);
        assert_eq!((device.get(), picks.get()), (3, 1));
        assert!(!egui::Popup::is_any_open(&ctx));
    }

    #[test]
    fn a_choice_with_more_further_in_is_picked_itself_or_one_of_those() {
        let ctx = egui::Context::default();
        let picked = std::cell::Cell::new("");
        let places = std::cell::RefCell::new(std::collections::HashMap::new());
        let draw = |ui: &mut Ui| {
            places.borrow_mut().clear();
            let note = |name: &'static str, row: &Response| {
                places.borrow_mut().insert(name, row.rect.center());
                if row.clicked() {
                    picked.set(name);
                }
            };
            let opener = Dropdown::new("source").picks_on_enter().show(ui, "None", |ui| {
                note("Synth", &menu_choice(ui, false, "Synth"));
                let drums = menu_choice_into(ui, false, true, "Drums", |ui| {
                    let kick = menu_choice_into(ui, false, false, "Kick", |ui| note("Reverb", &menu_choice(ui, true, "Reverb")));
                    note("Kick", &kick);
                });
                note("Drums", &drums);
                note("Voice", &menu_choice(ui, false, "Voice"));
            });
            opener.rect.center()
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let key = |key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        let click = |at| [egui::Event::PointerMoved(at), button(at, true), button(at, false)];
        let at = drawn(&ctx, &[], draw);
        let place = |name: &str| places.borrow().get(name).copied();
        for way in [vec!["Drums"], vec!["Drums", "Kick"], vec!["Drums", "Kick", "Reverb"]] {
            drawn(&ctx, &click(at), draw);
            assert!(place("Drums").is_some() && place("Kick").is_none(), "only the first are there");
            for name in &way {
                let to = place(name).unwrap_or_else(|| panic!("{name} is there once what it is in is pointed at"));
                drawn(&ctx, &[egui::Event::PointerMoved(to)], draw);
            }
            let last = way[way.len() - 1];
            drawn(&ctx, &click(place(last).unwrap()), draw);
            assert_eq!((picked.replace(""), egui::Popup::is_any_open(&ctx)), (last, false));
        }
        // The keys go through the list it is in, past what is further in.
        drawn(&ctx, &click(at), draw);
        drawn(&ctx, &[key(egui::Key::Home), key(egui::Key::ArrowDown), key(egui::Key::ArrowDown), key(egui::Key::Enter)], draw);
        assert_eq!(picked.get(), "Voice");
    }

    #[test]
    fn a_title_is_dragged_by_all_of_its_cell() {
        let ctx = egui::Context::default();
        let at = pos2(250.0, theme::ROW_H / 2.0);
        let press = egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() };
        let events = [egui::Event::PointerMoved(at), press, egui::Event::PointerMoved(at + vec2(0.0, 80.0))];
        let mut draw = |ui: &mut Ui| table_in(ui, "card", AREA, |table| table.line(|ui| title_handle(ui, "EQ", true, 7_usize).rect));
        let cell = drawn(&ctx, &events[..1], &mut draw);
        assert_eq!((cell.width(), egui::DragAndDrop::payload::<usize>(&ctx)), (300.0, None));
        drawn(&ctx, &events[1..], &mut draw);
        assert_eq!(egui::DragAndDrop::payload::<usize>(&ctx).as_deref(), Some(&7));
    }

    #[test]
    fn a_pictures_mark_goes_in_at_the_caret_and_out_as_a_whole() {
        let ctx = egui::Context::default();
        let picture = ctx.load_texture("test", egui::ColorImage::filled([8, 4], Color32::RED), Default::default());
        let pictures = [Pictured { mark: "[Screenshot 1]".into(), picture: &picture }];
        let mut text = "Über dem Knopf".to_string();
        let mut field = None;
        let mut frame = |text: &mut String, keys: &[egui::Key]| {
            let key = |key: &egui::Key| {
                let modifiers = if *key == egui::Key::Z { egui::Modifiers::COMMAND } else { Default::default() };
                egui::Event::Key { key: *key, physical_key: None, pressed: true, repeat: false, modifiers }
            };
            let _ = ctx.run(egui::RawInput { events: keys.iter().map(key).collect(), ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| table(ui, |table| field = Some(table.pictured_text(text, &pictures).id)));
            });
            field.unwrap()
        };
        let caret_at = |id, at: usize| {
            let mut state = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(at))));
            state.store(&ctx, id);
        };
        let caret = |id| egui::TextEdit::load_state(&ctx, id).unwrap().cursor.char_range().unwrap().primary.index;
        let id = frame(&mut text, &[]);
        ctx.memory_mut(|m| m.request_focus(id));
        frame(&mut text, &[]);
        caret_at(id, 4);
        insert_at_caret(&ctx, Some(id), &mut text, "[Screenshot 1]");
        assert_eq!(text, "Über [Screenshot 1] dem Knopf");
        assert_eq!(caret(id), 20, "behind the space after it");
        // Backspace takes the space, then the mark, and then the letters again.
        frame(&mut text, &[egui::Key::Backspace]);
        assert_eq!(text, "Über [Screenshot 1]dem Knopf");
        frame(&mut text, &[egui::Key::Backspace]);
        assert_eq!((text.as_str(), caret(id)), ("Über dem Knopf", 5));
        // Undone, it is there again, and undone once more, it hasn't come yet.
        frame(&mut text, &[egui::Key::Z]);
        assert_eq!((text.as_str(), caret(id)), ("Über [Screenshot 1] dem Knopf", 20));
        frame(&mut text, &[egui::Key::Z]);
        assert_eq!((text.as_str(), caret(id)), ("Über dem Knopf", 4));
        caret_at(id, 5);
        frame(&mut text, &[egui::Key::Backspace, egui::Key::Backspace]);
        assert_eq!(text, "Übedem Knopf");
        // So does Delete, from before it.
        insert_at_caret(&ctx, Some(id), &mut text, "[Screenshot 1]");
        assert_eq!(text, "Übe [Screenshot 1] dem Knopf");
        caret_at(id, 4);
        frame(&mut text, &[egui::Key::Delete]);
        assert_eq!(text, "Übe  dem Knopf");
        // In a field that has had no caret, it goes to the end.
        insert_at_caret(&ctx, None, &mut text, "[Screenshot 1]");
        assert_eq!(text, "Übe  dem Knopf [Screenshot 1] ");
        let mut text = String::new();
        insert_at_caret(&ctx, None, &mut text, "[Screenshot 1]");
        assert_eq!(text, "[Screenshot 1] ");
    }
}
