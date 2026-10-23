//! Every floating window looks alike. Its frame comes from the theme's style (square corners and
//! slim margins, set in `theme::apply`), and in place of egui's title bar, which can't be restyled,
//! each draws `header`: an optional fold arrow, the title, the window's own controls and a cross
//! that closes it. A window moves by dragging anywhere that isn't a control.

use eframe::egui::{self, Rect, RichText, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::{theme, widgets};

/// The header row. `collapsed`, when given, adds a fold arrow; `controls` sit to the left of the
/// cross. Says whether the cross was clicked.
pub fn header(ui: &mut Ui, title: &str, collapsed: Option<&mut bool>, controls: impl FnOnce(&mut Ui)) -> bool {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if let Some(collapsed) = collapsed
            && fold_button(ui, *collapsed).on_hover_text(if *collapsed { "Expand" } else { "Collapse" }).clicked()
        {
            *collapsed = !*collapsed;
        }
        ui.label(RichText::new(title).size(11.5).strong().color(theme::text()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let close = widgets::close_button(ui).on_hover_text("Close").clicked();
            controls(ui);
            close
        })
        .inner
    })
    .inner
}

/// A small triangle pointing right when folded and down when open.
fn fold_button(ui: &mut Ui, collapsed: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(12.0, 16.0), Sense::click());
    let c = rect.center();
    let points = if collapsed { vec![c + vec2(-2.0, -3.5), c + vec2(2.5, 0.0), c + vec2(-2.0, 3.5)] } else { vec![c + vec2(-3.5, -2.0), c + vec2(3.5, -2.0), c + vec2(0.0, 2.5)] };
    let color = if response.hovered() { theme::text() } else { theme::text_dim() };
    ui.painter().add(Shape::convex_polygon(points, color, Stroke::NONE));
    response
}

/// A text button without a frame, for controls in a header.
pub fn header_button(ui: &mut Ui, label: &str) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(label.to_string(), egui::FontId::proportional(10.5), theme::text_dim());
    let (rect, response) = ui.allocate_exact_size(galley.size() + vec2(6.0, 4.0), Sense::click());
    let color = if response.hovered() { theme::text() } else { theme::text_dim() };
    let at = Rect::from_center_size(rect.center(), galley.size()).min;
    ui.painter().galley_with_override_text_color(pos2(at.x, at.y), galley, color);
    response
}
