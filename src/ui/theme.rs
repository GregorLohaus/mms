use eframe::egui::{self, Color32, CornerRadius, Stroke};

pub const BG: Color32 = Color32::from_rgb(28, 28, 30);
pub const PANEL: Color32 = Color32::from_rgb(38, 38, 41);
pub const PANEL_DARK: Color32 = Color32::from_rgb(32, 32, 35);
pub const HEADER: Color32 = Color32::from_rgb(46, 46, 50);
pub const ROW: Color32 = Color32::from_rgb(34, 34, 37);
pub const ROW_ALT: Color32 = Color32::from_rgb(31, 31, 34);
pub const ROW_SELECTED: Color32 = Color32::from_rgb(44, 44, 50);
pub const LANE: Color32 = Color32::from_rgb(27, 27, 30);
pub const GRID_BAR: Color32 = Color32::from_rgb(70, 70, 76);
pub const GRID_BEAT: Color32 = Color32::from_rgb(50, 50, 55);
pub const GRID_SUB: Color32 = Color32::from_rgb(41, 41, 45);
pub const SEPARATOR: Color32 = Color32::from_rgb(20, 20, 22);
pub const TEXT: Color32 = Color32::from_rgb(214, 214, 218);
pub const TEXT_DIM: Color32 = Color32::from_rgb(130, 130, 138);
pub const ACCENT: Color32 = Color32::from_rgb(255, 112, 36);
pub const PLAYHEAD: Color32 = Color32::from_rgb(255, 255, 255);
pub const LOOP: Color32 = Color32::from_rgb(110, 110, 120);
pub const SELECT: Color32 = Color32::from_rgb(255, 255, 255);
pub const MUTE: Color32 = Color32::from_rgb(232, 180, 50);
pub const SOLO: Color32 = Color32::from_rgb(80, 170, 240);
pub const ARM: Color32 = Color32::from_rgb(230, 70, 70);
pub const LIVE: Color32 = Color32::from_rgb(110, 200, 110);

pub fn apply(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = PANEL_DARK;
    visuals.faint_bg_color = ROW;
    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.6);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.hyperlink_color = ACCENT;
    let radius = CornerRadius::same(3);
    for w in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        w.corner_radius = radius;
    }
    visuals.widgets.inactive.weak_bg_fill = HEADER;
    visuals.widgets.inactive.bg_fill = HEADER;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, SEPARATOR);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    ctx.set_visuals(visuals);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(6.0, 4.0);
        s.spacing.button_padding = egui::vec2(6.0, 2.0);
    });
}

pub fn clip_body(color: Color32, selected: bool, muted: bool) -> Color32 {
    let base = if selected {
        color.gamma_multiply(0.75)
    } else {
        color.gamma_multiply(0.45)
    };
    let base = Color32::from_rgb(base.r(), base.g(), base.b());
    if muted { base.gamma_multiply(0.4) } else { base }
}

pub fn contrast_text(color: Color32) -> Color32 {
    let l = 0.299 * color.r() as f32 + 0.587 * color.g() as f32 + 0.114 * color.b() as f32;
    if l > 150.0 {
        Color32::from_gray(20)
    } else {
        Color32::from_gray(240)
    }
}
