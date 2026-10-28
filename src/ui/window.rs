//! Every floating window looks alike. Its frame comes from the theme's style (square corners and
//! slim margins, set in `theme::apply`), and in place of egui's title bar, which can't be restyled,
//! each draws `header`: a row across its top, edge to edge, of cells sharing their lines as a
//! table's do: an optional fold arrow, the title, the window's own controls and a cross that closes
//! it. A window moves by dragging anywhere that isn't a control.

use eframe::egui::{self, RichText, Sense, Shape, Stroke, Ui, vec2};

use super::{theme, widgets};

/// A window's frame: its content reaches under the frame's line, so the lines of the table in it
/// along its edges are the window's own, and only where nothing is drawn there does the frame's
/// line show.
pub fn frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::window(&ctx.style()).inner_margin(egui::Margin::same(-1))
}

/// The header row. `collapsed`, when given, adds a fold arrow; `controls` sit to the left of the
/// cross. Says whether the cross was clicked.
pub fn header(ui: &mut Ui, title: &str, collapsed: Option<&mut bool>, controls: impl FnOnce(&mut Ui)) -> bool {
    let width = ui.available_width();
    // What comes under it shares its bottom line.
    let spacing = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = -1.0;
    let row = ui.allocate_ui_with_layout(vec2(width, theme::ROW_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_size(vec2(width, theme::ROW_H));
        ui.spacing_mut().item_spacing.x = 0.0;
        if let Some(collapsed) = collapsed
            && fold_cell(ui, *collapsed).on_hover_text(if *collapsed { "Expand" } else { "Collapse" }).clicked()
        {
            *collapsed = !*collapsed;
        }
        ui.add_space(8.0);
        ui.add(egui::Label::new(RichText::new(title).size(11.5).strong().color(theme::text())).truncate().selectable(false));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let close = widgets::segment(ui, false, "×").on_hover_text("Close").clicked();
            controls(ui);
            close
        })
        .inner
    });
    ui.spacing_mut().item_spacing.y = spacing;
    ui.painter().rect_stroke(row.response.rect, 0.0, Stroke::new(1.0_f32, theme::separator()), egui::StrokeKind::Inside);
    row.inner
}

/// The fold arrow's cell, square, at the row's start: pointing right when folded, down when open.
fn fold_cell(ui: &mut Ui, collapsed: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(theme::ROW_H, theme::ROW_H), Sense::click());
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, 0.0, theme::hover().gamma_multiply(0.6));
    }
    let c = rect.center();
    let points = if collapsed { vec![c + vec2(-2.0, -3.5), c + vec2(2.5, 0.0), c + vec2(-2.0, 3.5)] } else { vec![c + vec2(-3.5, -2.0), c + vec2(3.5, -2.0), c + vec2(0.0, 2.5)] };
    let color = if response.hovered() { theme::text() } else { theme::text_dim() };
    painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
    painter.vline(rect.right() - 0.5, rect.y_range(), Stroke::new(1.0_f32, theme::separator()));
    response
}
