//! Every floating window looks alike. Its frame comes from the theme's style (square corners and
//! slim margins, set in `theme::apply`), and in place of egui's title bar, which can't be restyled,
//! each draws `header`: a row across its top, edge to edge, of cells sharing their lines as a
//! table's do: an optional fold arrow, the title, the window's own controls and a cross that closes
//! it. A window moves by dragging anywhere that isn't a control.

use eframe::egui::{self, RichText, Ui, vec2};

use super::{theme, widgets};

/// A window's frame: its content reaches under the frame's line, so the lines of the table in it
/// along its edges are the window's own, and only where nothing is drawn there does the frame's
/// line show.
pub fn frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::window(&ctx.style()).inner_margin(egui::Margin::same(-1))
}

/// Where windows may be: the screen below the top bar, which has the system's own buttons for mms's
/// window on macOS, drawn over anything there.
pub fn room(ctx: &egui::Context) -> egui::Rect {
    let mut room = ctx.content_rect();
    room.min.y += super::transport::HEIGHT;
    room
}

/// The header row. `collapsed`, when given, adds a fold arrow; `controls` sit to the left of the
/// cross. Says whether the cross was clicked.
pub fn header(ui: &mut Ui, title: &str, collapsed: Option<&mut bool>, controls: impl FnOnce(&mut Ui)) -> bool {
    // What comes under it shares its bottom line.
    let spacing = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = -1.0;
    let close = widgets::table_row(ui, |ui| {
        if let Some(collapsed) = collapsed
            && widgets::fold_cell(ui, *collapsed).clicked()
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
    close
}

/// How wide a dialog is.
const DIALOG_W: f32 = 440.0;

/// A dialog (Settings, Audio, Render): a window `title` of a set width, not resized or folded, its
/// `header` with the `controls` it adds and a cross, and under that what `add` puts in it, its forms
/// apart from one another, scrolling where the screen is too short for it. Says whether it is
/// still open: false once its cross was clicked.
pub fn dialog(ctx: &egui::Context, title: &str, controls: impl FnOnce(&mut Ui), add: impl FnOnce(&mut Ui)) -> bool {
    let mut open = true;
    egui::Window::new(title).title_bar(false).resizable(false).collapsible(false).default_width(DIALOG_W).constrain_to(room(ctx)).frame(frame(ctx)).show(ctx, |ui| {
        ui.set_width(DIALOG_W);
        if header(ui, title, None, controls) {
            open = false;
        }
        // Everything below the header scrolls, so the window fits the screen.
        let height = room(ui.ctx()).height() - 104.0;
        egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height.min(640.0)).auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            add(ui);
        });
    });
    open
}

/// The smallest an editor window is dragged to.
const LEAST: egui::Vec2 = vec2(320.0, 120.0);

/// How an editor window fits its content, kept between passes: it is as large as its content
/// within the screen, scrolling both ways past that; dragged smaller it scrolls and keeps the
/// size it was dragged to while its content grows, and shrinks when its content does.
#[derive(Clone, Copy)]
struct Fit {
    /// The window's content size were all of it in view, within the screen.
    auto: egui::Vec2,
    /// The window's content size last pass.
    size: egui::Vec2,
    /// Whether it has been dragged smaller than its content.
    custom: bool,
}

/// An editor window `id`, resizable, that `fitted_body` fills: egui's own resizing never grows a
/// window whose content scrolls (the scroll area takes whatever room it is given), so the window
/// is grown to the content measured last pass, and never larger than it. Collapsed, it takes the
/// header's size.
pub fn fitted(ctx: &egui::Context, id: egui::Id, title: &str, collapsed: bool) -> egui::Window<'static> {
    let fit = ctx.data(|d| d.get_temp::<Fit>(id.with("fit")));
    let mut window = egui::Window::new(title).id(id).title_bar(false).constrain_to(room(ctx)).frame(frame(ctx)).resizable(!collapsed).min_size(LEAST);
    if let Some(fit) = fit
        && !collapsed
    {
        let auto = fit.auto.max(LEAST);
        window = window.max_size(auto);
        if !fit.custom && (fit.size.x < auto.x - 0.5 || fit.size.y < auto.y - 0.5) {
            window = window.min_size(auto);
        }
    }
    window
}

/// The body of a `fitted` window, under its header: `add` lays it out in a scroll area that
/// scrolls both ways when the window is smaller than it, and the window's size and content size
/// are measured for the next pass.
pub fn fitted_body<R>(ui: &mut Ui, id: egui::Id, add: impl FnOnce(&mut Ui) -> R) -> R {
    let key = id.with("fit");
    // Dragging the body moves the window, as the header does; the wheel and the bars scroll.
    let source = egui::scroll_area::ScrollSource { drag: false, ..Default::default() };
    // The bars sit in from the edges, which stay the window's to resize by.
    ui.spacing_mut().scroll.bar_outer_margin = ui.style().interaction.resize_grab_radius_side + 1.0;
    let out = egui::ScrollArea::both().id_salt(key).scroll_source(source).show(ui, add);
    let size = ui.max_rect().size();
    let cap = room(ui.ctx()).shrink(16.0).size();
    let auto = (size + out.content_size - out.inner_rect.size()).min(cap);
    let before = ui.data(|d| d.get_temp::<Fit>(key));
    // While the content changes size (and on the first pass, at egui's default size) the window is
    // a pass behind it, so its size says nothing about a drag.
    let settled = before.is_some_and(|b| (auto - b.auto).abs().max_elem() <= 0.5);
    let custom = if settled { size.x < auto.x - 1.0 || size.y < auto.y - 1.0 } else { before.is_some_and(|b| b.custom) };
    if !settled {
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| d.insert_temp(key, Fit { auto, size, custom }));
    out.inner
}
