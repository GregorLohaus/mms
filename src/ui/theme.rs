//! Colours come from the active theme. Themes are TOML files: a `name` and a `[colors]` table of
//! `key = "#rrggbb"` (or `"#rrggbbaa"`) entries, where any key left out keeps the built-in dark value.
//! Built-in themes ship with the app; more can be dropped into the `themes` folder of the config
//! directory. The chosen theme and waveform colouring are remembered in `appearance.toml` there.

use std::path::PathBuf;
use std::sync::RwLock;

use eframe::egui::{self, Color32, CornerRadius, Stroke};

macro_rules! palette {
    ($($name:ident = ($r:expr, $g:expr, $b:expr), $doc:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Palette {
            $(#[doc = $doc] pub $name: Color32,)*
        }

        impl Palette {
            pub const DARK: Palette = Palette { $($name: Color32::from_rgb($r, $g, $b),)* };

            fn set(&mut self, key: &str, color: Color32) -> bool {
                match key {
                    $(stringify!($name) => self.$name = color,)*
                    _ => return false,
                }
                true
            }

            /// Every colour with its key and description, in declaration order.
            pub fn entries(&self) -> Vec<(&'static str, Color32, &'static str)> {
                vec![$((stringify!($name), self.$name, $doc)),*]
            }
        }

        $(#[doc = $doc] #[allow(dead_code)] pub fn $name() -> Color32 { current().$name })*
    };
}

palette! {
    bg = (23, 25, 28), "Behind timelines and editors";
    panel = (31, 33, 36), "Panels and windows";
    panel_dark = (27, 29, 32), "Recessed areas: rulers, strips, text fields";
    header = (43, 46, 51), "Headers and buttons";
    hover = (54, 58, 64), "Hovered buttons";
    row = (28, 30, 33), "Piano roll rows";
    row_alt = (25, 27, 30), "Black-key rows";
    scale_row = (40, 45, 50), "Rows in the current scale";
    scale_out = (20, 22, 25), "Rows outside the scale";
    scale_root = (38, 68, 63), "The scale's root rows";
    row_selected = (38, 48, 54), "Selected track rows";
    lane = (21, 23, 26), "Automation lanes";
    grid_bar = (60, 63, 68), "Bar lines";
    grid_beat = (42, 45, 50), "Beat lines";
    grid_sub = (33, 35, 39), "Subdivision lines";
    separator = (16, 17, 19), "Lines between areas";
    border = (54, 54, 54), "Window and widget outlines";
    text = (226, 228, 232), "Text";
    text_dim = (136, 141, 149), "Secondary text";
    accent = (88, 196, 173), "Accent: active buttons, highlights";
    selection = (47, 61, 68), "Pressed and open widgets";
    select = (234, 234, 234), "Outlines of selected things";
    playhead = (234, 234, 234), "The playhead";
    loop_range = (90, 96, 104), "The song loop when it's off";
    clip_loop = (240, 198, 116), "Clip loops";
    mute = (240, 198, 116), "Mute buttons and stretch markers";
    solo = (122, 166, 218), "Solo buttons";
    arm = (204, 102, 102), "Record arm and errors";
    live = (181, 189, 104), "Live and ready states";
    violet = (195, 151, 216), "Effects and reversed audio";
    wave_low = (204, 102, 102), "Waveforms: bass";
    wave_mid = (240, 198, 116), "Waveforms: mids";
    wave_high = (122, 166, 218), "Waveforms: highs";
    wave_quiet = (70, 110, 120), "Waveforms: quiet parts";
    wave_loud = (190, 240, 225), "Waveforms: loud parts";
}

static CURRENT: RwLock<Palette> = RwLock::new(Palette::DARK);

pub fn current() -> Palette {
    *CURRENT.read().unwrap_or_else(|e| e.into_inner())
}

/// How waveforms are coloured.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WaveColors {
    /// The clip's or track's colour.
    Track,
    /// Bass, mids and highs blended from the theme's wave_low/mid/high.
    #[default]
    Spectrum,
    /// From wave_quiet to wave_loud by level.
    Loudness,
}

impl WaveColors {
    pub const ALL: [WaveColors; 3] = [WaveColors::Track, WaveColors::Spectrum, WaveColors::Loudness];

    pub fn key(self) -> &'static str {
        match self {
            WaveColors::Track => "track",
            WaveColors::Spectrum => "spectrum",
            WaveColors::Loudness => "loudness",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            WaveColors::Track => "Track colour",
            WaveColors::Spectrum => "Frequency",
            WaveColors::Loudness => "Loudness",
        }
    }
}

static WAVES: RwLock<WaveColors> = RwLock::new(WaveColors::Spectrum);
static NAME: RwLock<String> = RwLock::new(String::new());

pub fn wave_colors() -> WaveColors {
    *WAVES.read().unwrap_or_else(|e| e.into_inner())
}

pub fn name() -> String {
    let name = NAME.read().unwrap_or_else(|e| e.into_inner()).clone();
    if name.is_empty() { "Dark".into() } else { name }
}

const BUILT_IN: [&str; 3] = [include_str!("../../themes/dark.toml"), include_str!("../../themes/midnight.toml"), include_str!("../../themes/ember.toml")];

fn folder() -> Option<PathBuf> {
    Some(crate::platform::config_dir()?.join("themes"))
}

fn preferences() -> Option<PathBuf> {
    Some(crate::platform::config_dir()?.join("appearance.toml"))
}

fn hex(text: &str) -> Option<Color32> {
    let digits = text.strip_prefix('#')?;
    let byte = |i: usize| u8::from_str_radix(digits.get(i..i + 2)?, 16).ok();
    match digits.len() {
        6 => Some(Color32::from_rgb(byte(0)?, byte(2)?, byte(4)?)),
        8 => Some(Color32::from_rgba_unmultiplied(byte(0)?, byte(2)?, byte(4)?, byte(6)?)),
        _ => None,
    }
}

/// Reads a theme file. Unknown keys and unreadable colours are reported but don't stop the theme loading.
pub fn parse(text: &str) -> Result<(String, Palette, Vec<String>), String> {
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.message().to_string())?;
    let name = table.get("name").and_then(|v| v.as_str()).ok_or("a theme needs a name")?.to_string();
    let mut palette = Palette::DARK;
    let mut problems = Vec::new();
    if let Some(colors) = table.get("colors").and_then(|v| v.as_table()) {
        for (key, value) in colors {
            match value.as_str().and_then(hex) {
                Some(color) if palette.set(key, color) => {}
                Some(_) => problems.push(format!("unknown colour {key}")),
                None => problems.push(format!("{key} is not a #rrggbb colour")),
            }
        }
    }
    Ok((name, palette, problems))
}

/// Writes a palette as a theme file, listing every key so it doubles as a template.
pub fn to_toml(name: &str, palette: &Palette) -> String {
    let mut out = format!("name = \"{name}\"\n\n[colors]\n");
    for (key, c, doc) in palette.entries() {
        let hex = if c.a() == 255 { format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b()) } else { format!("#{:02x}{:02x}{:02x}{:02x}", c.r(), c.g(), c.b(), c.a()) };
        out.push_str(&format!("{key} = \"{hex}\" # {doc}\n"));
    }
    out
}

/// Every theme: built-ins first, then files from the themes folder (which can replace a built-in by name).
pub fn themes() -> Vec<(String, Result<Palette, String>)> {
    let mut out: Vec<(String, Result<Palette, String>)> = BUILT_IN.iter().filter_map(|t| parse(t).ok()).map(|(n, p, _)| (n, Ok(p))).collect();
    let mut files: Vec<PathBuf> = folder().and_then(|f| std::fs::read_dir(f).ok()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "toml")).collect();
    files.sort();
    for path in files {
        let stem = path.file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned());
        let (name, theme) = match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| parse(&t)) {
            Ok((name, palette, _)) => (name, Ok(palette)),
            Err(e) => (stem, Err(e)),
        };
        out.retain(|t| t.0 != name);
        out.push((name, theme));
    }
    out
}

/// Switches to a theme by name and remembers the choice.
pub fn switch(ctx: &egui::Context, name: &str) -> Result<(), String> {
    let palette = themes().into_iter().find(|t| t.0 == name).ok_or_else(|| format!("no theme {name}"))?.1?;
    *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = palette;
    *NAME.write().unwrap_or_else(|e| e.into_inner()) = name.to_string();
    apply(ctx);
    save();
    Ok(())
}

pub fn set_wave_colors(colors: WaveColors) {
    *WAVES.write().unwrap_or_else(|e| e.into_inner()) = colors;
    save();
}

fn save() {
    let Some(path) = preferences() else { return };
    let text = format!("theme = \"{}\"\nwaveforms = \"{}\"\n", name(), wave_colors().key());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, text);
}

/// Loads the remembered theme, and leaves a template of the default theme in the themes folder.
pub fn load(ctx: &egui::Context) {
    if let Some(dir) = folder()
        && !dir.exists()
        && std::fs::create_dir_all(&dir).is_ok()
    {
        let _ = std::fs::write(dir.join("template.toml.example"), to_toml("My Theme", &Palette::DARK));
    }
    let prefs: Option<toml::Table> = preferences().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| t.parse().ok());
    if let Some(waves) = prefs.as_ref().and_then(|p| p.get("waveforms")).and_then(|v| v.as_str()).and_then(|k| WaveColors::ALL.into_iter().find(|w| w.key() == k)) {
        *WAVES.write().unwrap_or_else(|e| e.into_inner()) = waves;
    }
    let name = prefs.as_ref().and_then(|p| p.get("theme")).and_then(|v| v.as_str()).map(String::from);
    if name.is_none_or(|n| switch(ctx, &n).is_err()) {
        apply(ctx);
    }
}

pub fn apply(ctx: &egui::Context) {
    let p = current();
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = p.panel;
    visuals.window_fill = p.panel;
    visuals.extreme_bg_color = p.panel_dark;
    visuals.faint_bg_color = p.row;
    visuals.selection.bg_fill = p.accent.gamma_multiply(0.55);
    visuals.selection.stroke = Stroke::new(1.0_f32, p.accent);
    visuals.hyperlink_color = p.accent;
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
    visuals.widgets.inactive.weak_bg_fill = p.header;
    visuals.widgets.inactive.bg_fill = p.header;
    visuals.widgets.hovered.weak_bg_fill = p.hover;
    visuals.widgets.hovered.bg_fill = p.hover;
    visuals.widgets.active.weak_bg_fill = p.selection;
    visuals.widgets.active.bg_fill = p.selection;
    visuals.widgets.open.weak_bg_fill = p.selection;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.border);
    visuals.window_stroke = Stroke::new(1.0_f32, p.border);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.separator);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.text);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_themes_parse_and_the_template_round_trips() {
        for text in BUILT_IN {
            let (name, _, problems) = parse(text).unwrap();
            assert!(problems.is_empty(), "{name}: {problems:?}");
        }
        let (_, dark, _) = parse(BUILT_IN[0]).unwrap();
        assert_eq!(dark, Palette::DARK, "dark.toml matches the built-in defaults");
        let (name, back, problems) = parse(&to_toml("Copy", &Palette::DARK)).unwrap();
        assert_eq!((name.as_str(), back, problems.len()), ("Copy", Palette::DARK, 0));
    }

    #[test]
    fn partial_themes_keep_the_defaults_and_report_mistakes() {
        let (_, p, problems) = parse("name = \"Mine\"\n[colors]\naccent = \"#ff0080\"\nnope = \"#000000\"\ntext = \"blue\"\n").unwrap();
        assert_eq!(p.accent, Color32::from_rgb(255, 0, 128));
        assert_eq!(p.bg, Palette::DARK.bg);
        assert_eq!(problems.len(), 2);
        assert!(parse("[colors]").is_err(), "a theme needs a name");
    }
}
