//! Every floating window looks alike. Its frame comes from the theme's style (square corners and
//! slim margins, set in `theme::apply`), and what is in it is a table reaching its edges. In place
//! of egui's title bar, which can't be restyled, that starts with `header`: the title, the window's
//! own controls and a cross that closes it, and for one that stays open beside the work (a panel's, a
//! device's editor: see `Standing`) an arrow that collapses it and a pin. A window moves by dragging
//! anywhere that isn't a control.

use eframe::egui::{self, Ui, vec2};

use serde::{Deserialize, Serialize};

use super::widgets::{self, Table};

/// How a window that stays open beside the work stands.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Standing {
    /// Stays when a panel is clicked, which hides those that aren't.
    pub pinned: bool,
    /// Shows only its title bar, which stays too.
    pub collapsed: bool,
}

impl Standing {
    /// Whether it stays when a panel is clicked.
    pub fn stays(self) -> bool {
        self.pinned || self.collapsed
    }
}

/// The button that keeps a window in sight: whether it was clicked.
pub fn pin(ui: &mut Ui, pinned: bool) -> bool {
    let tip = if pinned { "Stays when another panel is clicked" } else { "Keep it in sight: a click in another panel hides it" };
    widgets::segment(ui, pinned, PIN).on_hover_text(tip).clicked()
}

const PIN: &str = "📌";
const CROSS: &str = "×";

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

/// The header, a window's first row. `standing`, when given, adds the arrow that collapses it and the
/// pin; `controls` are to the left of those at its end. Collapsed, it is as wide as its title needs and
/// leaves the `controls` out. Says whether the cross was clicked.
pub fn header(table: &mut Table<'_>, title: &str, standing: Option<&mut Standing>, controls: impl FnOnce(&mut Ui)) -> bool {
    let collapsed = standing.as_ref().is_some_and(|s| s.collapsed);
    if collapsed {
        let width = widgets::title_row_width(table.ui(), title, &[PIN, CROSS]);
        table.set_width(width);
    }
    table.line(|ui| {
        let mut standing = standing;
        if let Some(standing) = &mut standing
            && widgets::fold_cell(ui, collapsed).clicked()
        {
            standing.collapsed = !collapsed;
        }
        let close = widgets::at_end(ui, |ui| {
            let close = widgets::segment(ui, false, CROSS).on_hover_text("Close").clicked();
            if let Some(standing) = &mut standing
                && pin(ui, standing.pinned)
            {
                standing.pinned = !standing.pinned;
            }
            if !collapsed {
                controls(ui);
            }
            close
        });
        widgets::title_cell(ui, title, true);
        close
    })
}

/// How wide a dialog is.
const DIALOG_W: f32 = 440.0;

/// A dialog (Settings, Audio, Render): a window `title` of a set width, not resized or folded, its
/// `header` with the `controls` it adds and a cross, and under that what `add` puts in it, its tables
/// apart from one another, scrolling where the screen is too short for it. Says whether it is
/// still open: false once its cross was clicked.
pub fn dialog(ctx: &egui::Context, title: &str, controls: impl FnOnce(&mut Ui), add: impl FnOnce(&mut Ui)) -> bool {
    let mut open = true;
    egui::Window::new(title).title_bar(false).resizable(false).collapsible(false).default_width(DIALOG_W).constrain_to(room(ctx)).frame(frame(ctx)).show(ctx, |ui| {
        ui.set_width(DIALOG_W);
        widgets::table(ui, |table| {
            if header(table, title, None, controls) {
                open = false;
            }
            // Everything below the header scrolls, so the window fits the screen.
            let height = room(ctx).height() - 104.0;
            egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height.min(640.0)).auto_shrink([false, true]).show(table.ui(), |ui| widgets::tables(ui, add));
        });
    });
    open
}

/// A window `id` that stays open beside the work, resizable; collapsed, it takes its header's size, and
/// has the one it was dragged to again once it isn't.
pub fn standing(ctx: &egui::Context, id: egui::Id, title: &str, standing: Standing) -> egui::Window<'static> {
    egui::Window::new(title).id(id).title_bar(false).collapsible(false).constrain_to(room(ctx)).frame(frame(ctx)).resizable(!standing.collapsed)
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

/// A `standing` window `id` for an editor, that `fitted_body` fills: egui's own resizing never grows a
/// window whose content scrolls (the scroll area takes whatever room it is given), so the window
/// is grown to the content measured last pass, and never larger than it.
pub fn fitted(ctx: &egui::Context, id: egui::Id, title: &str, stands: Standing) -> egui::Window<'static> {
    let fit = ctx.data(|d| d.get_temp::<Fit>(id.with("fit")));
    let mut window = standing(ctx, id, title, stands).min_size(LEAST);
    if let Some(fit) = fit
        && !stands.collapsed
    {
        let auto = fit.auto.max(LEAST);
        window = window.max_size(auto);
        if !fit.custom && (fit.size.x < auto.x - 0.5 || fit.size.y < auto.y - 0.5) {
            window = window.min_size(auto);
        }
    }
    window
}

/// The body of a `fitted` window, under its header: a table as wide as `add` makes it, which scrolls
/// both ways when the window is smaller, and whose size and the window's are measured for the next
/// pass.
pub fn fitted_body<R>(table: &mut Table<'_>, id: egui::Id, add: impl FnOnce(&mut Table<'_>) -> R) -> R {
    let ui = table.ui();
    let key = id.with("fit");
    // Dragging the body moves the window, as the header does; the wheel and the bars scroll.
    let source = egui::scroll_area::ScrollSource { drag: false, ..Default::default() };
    // The bars sit in from the edges, which stay the window's to resize by.
    ui.spacing_mut().scroll.bar_outer_margin = ui.style().interaction.resize_grab_radius_side + 1.0;
    let out = egui::ScrollArea::both().id_salt(key).scroll_source(source).show(ui, |ui| widgets::table(ui, add));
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
