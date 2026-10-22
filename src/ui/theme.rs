use eframe::egui::{self, Color32, CornerRadius, Stroke};

pub const BG: Color32 = Color32::from_rgb(23, 25, 28);
pub const PANEL: Color32 = Color32::from_rgb(31, 33, 36);
pub const PANEL_DARK: Color32 = Color32::from_rgb(27, 29, 32);
pub const HEADER: Color32 = Color32::from_rgb(43, 46, 51);
pub const ROW: Color32 = Color32::from_rgb(28, 30, 33);
pub const ROW_ALT: Color32 = Color32::from_rgb(25, 27, 30);
pub const SCALE_ROW: Color32 = Color32::from_rgb(40, 45, 50);
pub const SCALE_OUT: Color32 = Color32::from_rgb(20, 22, 25);
pub const SCALE_ROOT: Color32 = Color32::from_rgb(38, 68, 63);
pub const ROW_SELECTED: Color32 = Color32::from_rgb(38, 48, 54);
pub const LANE: Color32 = Color32::from_rgb(21, 23, 26);
pub const GRID_BAR: Color32 = Color32::from_rgb(60, 63, 68);
pub const GRID_BEAT: Color32 = Color32::from_rgb(42, 45, 50);
pub const GRID_SUB: Color32 = Color32::from_rgb(33, 35, 39);
pub const SEPARATOR: Color32 = Color32::from_rgb(16, 17, 19);
pub const TEXT: Color32 = Color32::from_rgb(226, 228, 232);
pub const TEXT_DIM: Color32 = Color32::from_rgb(136, 141, 149);
pub const ACCENT: Color32 = Color32::from_rgb(88, 196, 173);
pub const PLAYHEAD: Color32 = Color32::from_rgb(234, 234, 234);
pub const LOOP: Color32 = Color32::from_rgb(90, 96, 104);
pub const CLIP_LOOP: Color32 = Color32::from_rgb(240, 198, 116);
pub const SELECT: Color32 = Color32::from_rgb(234, 234, 234);
pub const MUTE: Color32 = Color32::from_rgb(240, 198, 116);
pub const SOLO: Color32 = Color32::from_rgb(122, 166, 218);
pub const ARM: Color32 = Color32::from_rgb(204, 102, 102);
pub const LIVE: Color32 = Color32::from_rgb(181, 189, 104);
pub const SELECTION: Color32 = Color32::from_rgb(47, 61, 68);
pub const BORDER: Color32 = Color32::from_rgb(54, 54, 54);

pub fn apply(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = PANEL_DARK;
    visuals.faint_bg_color = ROW;
    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.55);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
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
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(54, 58, 64);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(54, 58, 64);
    visuals.widgets.active.weak_bg_fill = SELECTION;
    visuals.widgets.active.bg_fill = SELECTION;
    visuals.widgets.open.weak_bg_fill = SELECTION;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, SEPARATOR);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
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
