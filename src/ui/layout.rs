//! Window layouts: which panels sit in which dock (or float in their own windows) and how big they
//! are. Layouts are tabs at the top of the window. They belong to the app, not to projects: each is
//! a file in the `layouts` folder of the config directory, and `config.toml` names the one in use
//! (`layout`) and their order (`layouts`).

use std::path::{Path, PathBuf};

use eframe::egui::{self, Align2, CursorIcon, FontId, Id, Rect, Sense, Stroke, Ui, pos2, vec2};
use serde::{Deserialize, Serialize};

use super::theme;
use crate::session::Session;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Panel {
    Arranger,
    Mixer,
    Inspector,
    Detail,
    Preview,
    Browser,
    History,
}

impl Panel {
    pub const ALL: [Panel; 7] = [Panel::Arranger, Panel::Mixer, Panel::Inspector, Panel::Detail, Panel::Preview, Panel::Browser, Panel::History];

    pub fn label(self) -> &'static str {
        match self {
            Panel::Arranger => "Arranger",
            Panel::Mixer => "Mixer",
            Panel::Inspector => "Inspector",
            Panel::Detail => "Detail",
            Panel::Preview => "Preview",
            Panel::Browser => "Browser",
            Panel::History => "History",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Panel::Arranger => "arranger",
            Panel::Mixer => "mixer",
            Panel::Inspector => "inspector",
            Panel::Detail => "detail",
            Panel::Preview => "preview",
            Panel::Browser => "browser",
            Panel::History => "history",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }

    /// Where the panel goes when it is brought back.
    pub fn home(self) -> Dock {
        match self {
            Panel::Arranger | Panel::Mixer => Dock::Center,
            Panel::Inspector => Dock::Left,
            Panel::Detail => Dock::Bottom,
            Panel::Preview | Panel::Browser | Panel::History => Dock::Right,
        }
    }

    /// The Inspector, Detail and Utilities buttons show and hide panels; the arranger and mixer
    /// always show where they are placed.
    pub fn shown(self, session: &Session) -> bool {
        match self {
            Panel::Arranger | Panel::Mixer => true,
            Panel::Inspector => session.show_inspector,
            Panel::Detail => session.show_detail,
            Panel::Preview | Panel::Browser | Panel::History => session.show_utilities,
        }
    }

    fn share(self) -> f32 {
        match self {
            Panel::Preview => 0.32,
            Panel::Browser => 0.4,
            Panel::History => 0.28,
            _ => 1.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dock {
    Left,
    Right,
    Bottom,
    Center,
    Window,
}

impl Dock {
    pub const ALL: [Dock; 5] = [Dock::Left, Dock::Right, Dock::Bottom, Dock::Center, Dock::Window];

    pub fn key(self) -> &'static str {
        match self {
            Dock::Left => "left",
            Dock::Right => "right",
            Dock::Bottom => "bottom",
            Dock::Center => "center",
            Dock::Window => "window",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Dock::Left => "Left",
            Dock::Right => "Right",
            Dock::Bottom => "Bottom",
            Dock::Center => "Center",
            Dock::Window => "Window",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.key() == key)
    }
}

/// A panel in a dock, with its share of the dock's length.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Slot {
    pub panel: Panel,
    pub share: f32,
}

/// A panel undocked into its own window, at a position and size in points.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Floating {
    pub panel: Panel,
    pub rect: [f32; 4],
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Layout {
    pub name: String,
    #[serde(default)]
    pub left: Vec<Slot>,
    #[serde(default)]
    pub right: Vec<Slot>,
    #[serde(default)]
    pub bottom: Vec<Slot>,
    #[serde(default)]
    pub center: Vec<Slot>,
    #[serde(default)]
    pub windows: Vec<Floating>,
    pub left_width: f32,
    pub right_width: f32,
    pub bottom_height: f32,
}

impl Layout {
    fn standard(name: &str, main: Panel) -> Self {
        let slots = |panels: &[Panel]| panels.iter().map(|p| Slot { panel: *p, share: p.share() }).collect();
        Self {
            name: name.into(),
            left: slots(&[Panel::Inspector]),
            right: slots(&[Panel::Preview, Panel::Browser, Panel::History]),
            bottom: slots(&[Panel::Detail]),
            center: slots(&[main]),
            windows: Vec::new(),
            left_width: 230.0,
            right_width: 380.0,
            bottom_height: 320.0,
        }
    }

    pub fn defaults() -> Vec<Layout> {
        vec![Layout::standard("Arrange", Panel::Arranger), Layout::standard("Mix", Panel::Mixer)]
    }

    pub fn dock(&self, dock: Dock) -> &[Slot] {
        match dock {
            Dock::Left => &self.left,
            Dock::Right => &self.right,
            Dock::Bottom => &self.bottom,
            Dock::Center => &self.center,
            Dock::Window => &[],
        }
    }

    fn dock_mut(&mut self, dock: Dock) -> Option<&mut Vec<Slot>> {
        match dock {
            Dock::Left => Some(&mut self.left),
            Dock::Right => Some(&mut self.right),
            Dock::Bottom => Some(&mut self.bottom),
            Dock::Center => Some(&mut self.center),
            Dock::Window => None,
        }
    }

    /// Where a panel is, or `None` when the layout leaves it out.
    pub fn place_of(&self, panel: Panel) -> Option<Dock> {
        if self.windows.iter().any(|w| w.panel == panel) {
            return Some(Dock::Window);
        }
        [Dock::Left, Dock::Right, Dock::Bottom, Dock::Center].into_iter().find(|d| self.dock(*d).iter().any(|s| s.panel == panel))
    }

    pub fn remove(&mut self, panel: Panel) {
        for dock in [Dock::Left, Dock::Right, Dock::Bottom, Dock::Center] {
            if let Some(slots) = self.dock_mut(dock) {
                slots.retain(|s| s.panel != panel);
            }
        }
        self.windows.retain(|w| w.panel != panel);
    }

    /// Moves a panel to a dock (to the end of its stack), or into a window near `at`.
    pub fn place(&mut self, panel: Panel, dock: Dock, at: egui::Pos2) {
        if self.place_of(panel) == Some(dock) {
            return;
        }
        self.remove(panel);
        match self.dock_mut(dock) {
            Some(slots) => {
                let share = if slots.is_empty() { 1.0 } else { slots.iter().map(|s| s.share).sum::<f32>() / slots.len() as f32 };
                slots.push(Slot { panel, share });
            }
            None => {
                let size = match panel {
                    Panel::Arranger | Panel::Mixer | Panel::Detail => vec2(820.0, 420.0),
                    _ => vec2(360.0, 420.0),
                };
                self.windows.push(Floating { panel, rect: [at.x, at.y, size.x, size.y] });
            }
        }
    }

    pub fn describe(&self) -> String {
        let list = |slots: &[Slot]| slots.iter().map(|s| format!("{}:{:.2}", s.panel.key(), s.share)).collect::<Vec<_>>().join(",");
        let mut out = format!(
            "{} left={} ({:.0}) right={} ({:.0}) bottom={} ({:.0}) center={}",
            self.name,
            list(&self.left),
            self.left_width,
            list(&self.right),
            self.right_width,
            list(&self.bottom),
            self.bottom_height,
            list(&self.center)
        );
        for w in &self.windows {
            out.push_str(&format!(" window={}@{:.0},{:.0},{:.0}x{:.0}", w.panel.key(), w.rect[0], w.rect[1], w.rect[2], w.rect[3]));
        }
        out
    }
}

/// What `layouts.toml` held before layouts got a file each.
#[derive(Deserialize)]
struct OldFile {
    current: usize,
    layouts: Vec<Layout>,
}

pub struct Layouts {
    pub list: Vec<Layout>,
    pub current: usize,
    /// Bumped whenever a dock size is set from outside a drag, so the docks forget their dragged size.
    pub generation: u32,
    /// The layouts and the current one as last written, to write only when they change.
    saved: Option<(Vec<Layout>, usize)>,
}

impl Default for Layouts {
    fn default() -> Self {
        Self { list: Layout::defaults(), current: 0, generation: 0, saved: None }
    }
}

fn folder() -> Option<PathBuf> {
    Some(crate::config::dir()?.join("layouts"))
}

/// The file a layout is kept in: its name in lower case, with anything but letters and digits as dashes.
pub fn file_name(name: &str) -> String {
    let slug: String = name.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let slug = slug.trim_matches('-');
    format!("{}.toml", if slug.is_empty() { "layout" } else { slug })
}

/// Writes each layout to its own file in `dir`, removing the files of layouts no longer there, and
/// names the current one and their order in `config`.
fn write_files(dir: &Path, list: &[Layout], current: usize, config: &mut toml::Table) {
    let _ = std::fs::create_dir_all(dir);
    let mut kept = Vec::new();
    for layout in list {
        let mut name = file_name(&layout.name);
        let mut n = 2;
        while kept.contains(&name) {
            name = file_name(&format!("{} {n}", layout.name));
            n += 1;
        }
        if let Ok(text) = toml::to_string(layout)
            && std::fs::read_to_string(dir.join(&name)).ok().as_deref() != Some(text.as_str())
        {
            let _ = std::fs::write(dir.join(&name), text);
        }
        kept.push(name);
    }
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "toml") && !kept.iter().any(|k| path.file_name().is_some_and(|f| f == k.as_str())) {
            let _ = std::fs::remove_file(path);
        }
    }
    config.insert("layout".into(), toml::Value::String(list[current.min(list.len() - 1)].name.clone()));
    config.insert("layouts".into(), toml::Value::Array(list.iter().map(|l| toml::Value::String(l.name.clone())).collect()));
}

/// Moves the layouts of an old `layouts.toml` into their own files under `dir`.
pub fn migrate(text: &str, dir: &Path, config: &mut toml::Table) {
    if let Ok(old) = toml::from_str::<OldFile>(text)
        && !old.layouts.is_empty()
    {
        write_files(&dir.join("layouts"), &old.layouts, old.current, config);
    }
}

/// The layouts in `dir`, in the order `config` names them, and which of them it says is in use.
fn read_files(dir: &Path, config: &toml::Table) -> Option<(Vec<Layout>, usize)> {
    let mut found: Vec<Layout> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .filter_map(|p| toml::from_str::<Layout>(&std::fs::read_to_string(p).ok()?).ok())
        .collect();
    if found.is_empty() {
        return None;
    }
    let order: Vec<&str> = config.get("layouts").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
    found.sort_by_key(|l| (order.iter().position(|n| *n == l.name).unwrap_or(usize::MAX), l.name.clone()));
    let current = config.get("layout").and_then(|v| v.as_str());
    let current = found.iter().position(|l| Some(l.name.as_str()) == current).unwrap_or(0);
    Some((found, current))
}

impl Layouts {
    pub fn load() -> Self {
        let mut layouts = Self::default();
        let Some(dir) = folder() else { return layouts };
        if let Some((list, current)) = read_files(&dir, &crate::config::read()) {
            layouts.list = list;
            layouts.current = current;
            layouts.saved = Some((layouts.list.clone(), layouts.current));
        }
        layouts
    }

    /// Writes the layouts out when they changed (and nothing is being dragged).
    pub fn save_if_changed(&mut self) {
        let Some(dir) = folder() else { return };
        if self.saved.as_ref().is_some_and(|(list, current)| *list == self.list && *current == self.current) {
            return;
        }
        crate::config::write(|config| write_files(&dir, &self.list, self.current, config));
        self.saved = Some((self.list.clone(), self.current));
    }

    pub fn current(&self) -> &Layout {
        &self.list[self.current.min(self.list.len() - 1)]
    }

    pub fn current_mut(&mut self) -> &mut Layout {
        let i = self.current.min(self.list.len() - 1);
        &mut self.list[i]
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        name.parse::<usize>().ok().filter(|i| *i < self.list.len()).or_else(|| self.list.iter().position(|l| l.name.eq_ignore_ascii_case(name)))
    }

    /// A copy of the current layout as a new tab, which becomes current.
    pub fn duplicate(&mut self, name: Option<String>) -> usize {
        let mut layout = self.current().clone();
        let base = name.unwrap_or_else(|| layout.name.clone());
        let mut name = base.clone();
        let mut n = 2;
        while self.find(&name).is_some() {
            name = format!("{base} {n}");
            n += 1;
        }
        layout.name = name;
        self.list.push(layout);
        self.current = self.list.len() - 1;
        self.current
    }

    pub fn remove(&mut self, index: usize) -> bool {
        if self.list.len() <= 1 || index >= self.list.len() {
            return false;
        }
        self.list.remove(index);
        if self.current >= index && self.current > 0 {
            self.current -= 1;
        }
        true
    }

    pub fn cycle(&mut self) {
        self.current = (self.current + 1) % self.list.len();
    }

    /// Brings back the panels a visibility button asks for when the layout has none of them, so
    /// "show the detail editor" always shows something.
    pub fn ensure_shown(&mut self, shown: &dyn Fn(Panel) -> bool) {
        let groups: [&[Panel]; 3] = [&[Panel::Inspector], &[Panel::Detail], &[Panel::Preview, Panel::Browser, Panel::History]];
        let layout = self.current_mut();
        for group in groups {
            if shown(group[0]) && group.iter().all(|p| layout.place_of(*p).is_none()) {
                for p in group {
                    layout.place(*p, p.home(), pos2(120.0, 120.0));
                }
            }
        }
    }
}

const SPLIT: f32 = 6.0;
const MIN_SHARE: f32 = 0.06;

/// Lays a dock's shown panels out along `rect`, one after another, with draggable splitters between
/// them that trade size between neighbours.
pub fn stack(ui: &mut Ui, id: Id, rect: Rect, slots: &mut [Slot], vertical: bool, shown: &dyn Fn(Panel) -> bool, draw: &mut dyn FnMut(&mut Ui, Rect, Panel)) {
    let visible: Vec<usize> = (0..slots.len()).filter(|i| shown(slots[*i].panel)).collect();
    if visible.is_empty() {
        return;
    }
    let length = if vertical { rect.height() } else { rect.width() };
    let room = (length - SPLIT * (visible.len() - 1) as f32).max(1.0);
    let total: f32 = visible.iter().map(|i| slots[*i].share.max(MIN_SHARE)).sum();
    let mut at = if vertical { rect.top() } else { rect.left() };
    let mut rects = Vec::with_capacity(visible.len());
    for (k, &i) in visible.iter().enumerate() {
        let size = if k + 1 == visible.len() { (if vertical { rect.bottom() } else { rect.right() }) - at } else { (room * slots[i].share.max(MIN_SHARE) / total).round() };
        let r = if vertical { Rect::from_min_max(pos2(rect.left(), at), pos2(rect.right(), at + size)) } else { Rect::from_min_max(pos2(at, rect.top()), pos2(at + size, rect.bottom())) };
        rects.push(r);
        at += size + SPLIT;
    }
    for (k, &i) in visible.iter().enumerate() {
        let r = rects[k];
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).id_salt(("slot", slots[i].panel)));
        child.set_clip_rect(r.intersect(ui.clip_rect()));
        draw(&mut child, r, slots[i].panel);
    }
    for k in 0..visible.len().saturating_sub(1) {
        let (a, b) = (visible[k], visible[k + 1]);
        let gap = if vertical {
            Rect::from_min_max(pos2(rect.left(), rects[k].bottom()), pos2(rect.right(), rects[k + 1].top()))
        } else {
            Rect::from_min_max(pos2(rects[k].right(), rect.top()), pos2(rects[k + 1].left(), rect.bottom()))
        };
        let response = ui.interact(gap, id.with(("split", k)), Sense::drag());
        let lit = response.hovered() || response.dragged();
        if lit {
            ui.ctx().set_cursor_icon(if vertical { CursorIcon::ResizeVertical } else { CursorIcon::ResizeHorizontal });
        }
        let mid = gap.center();
        let line = if vertical { [pos2(gap.left() + 4.0, mid.y), pos2(gap.right() - 4.0, mid.y)] } else { [pos2(mid.x, gap.top() + 4.0), pos2(mid.x, gap.bottom() - 4.0)] };
        ui.painter().line_segment(line, Stroke::new(1.0_f32, if lit { theme::accent() } else { theme::bg() }));
        if response.dragged() {
            let delta = if vertical { response.drag_delta().y } else { response.drag_delta().x };
            let pair = slots[a].share.max(MIN_SHARE) + slots[b].share.max(MIN_SHARE);
            let pair_px = if vertical { rects[k].height() + rects[k + 1].height() } else { rects[k].width() + rects[k + 1].width() };
            let moved = delta / pair_px.max(1.0) * pair;
            let first = (slots[a].share.max(MIN_SHARE) + moved).clamp(MIN_SHARE, pair - MIN_SHARE);
            slots[a].share = first;
            slots[b].share = pair - first;
        }
    }
}

/// What the layout menu or a window header asked for.
pub enum Request {
    Place(Panel, Dock),
    Hide(Panel),
}

/// The layout menu: every panel against every place it can go.
pub fn menu(ui: &mut Ui, layout: &Layout) -> Option<Request> {
    let mut request = None;
    egui::Grid::new("layout_grid").spacing(vec2(6.0, 4.0)).show(ui, |ui| {
        ui.label("");
        for dock in Dock::ALL {
            ui.label(egui::RichText::new(dock.label()).size(10.5).color(theme::text_dim()));
        }
        ui.label(egui::RichText::new("Off").size(10.5).color(theme::text_dim()));
        ui.end_row();
        for panel in Panel::ALL {
            ui.label(panel.label());
            let place = layout.place_of(panel);
            for dock in Dock::ALL {
                if ui.radio(place == Some(dock), "").clicked() {
                    request = Some(Request::Place(panel, dock));
                }
            }
            if ui.radio(place.is_none(), "").clicked() {
                request = Some(Request::Hide(panel));
            }
            ui.end_row();
        }
    });
    ui.label(egui::RichText::new("Drag the lines between panels to resize them.").size(10.5).color(theme::text_dim()));
    request
}

/// The header of an undocked panel's window: its name, a button to dock it back and one to close it.
/// Returns what was asked for.
pub fn window_header(ui: &mut Ui, panel: Panel) -> Option<Request> {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::header());
    ui.painter().text(pos2(rect.left() + 8.0, rect.center().y), Align2::LEFT_CENTER, panel.label().to_uppercase(), FontId::proportional(10.5), theme::text_dim());
    let mut request = None;
    let button = |offset: f32, label: &str, tip: &str| {
        let r = Rect::from_center_size(pos2(rect.right() - offset, rect.center().y), vec2(if label.len() > 2 { 34.0 } else { 18.0 }, 16.0));
        let response = ui.interact(r, ui.id().with(("layout_btn", panel, label.to_string())), Sense::click()).on_hover_text(tip);
        ui.painter().text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(11.0), if response.hovered() { theme::text() } else { theme::text_dim() });
        response.clicked()
    };
    if button(12.0, "×", "Close") {
        request = Some(Request::Hide(panel));
    }
    if button(44.0, "Dock", "Put it back in its dock") {
        request = Some(Request::Place(panel, panel.home()));
    }
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placing_moves_a_panel_and_keeps_it_unique() {
        let mut layout = Layout::defaults().remove(0);
        layout.place(Panel::Browser, Dock::Left, pos2(0.0, 0.0));
        assert_eq!(layout.place_of(Panel::Browser), Some(Dock::Left));
        assert!(layout.right.iter().all(|s| s.panel != Panel::Browser));
        layout.place(Panel::Browser, Dock::Window, pos2(50.0, 60.0));
        assert_eq!(layout.place_of(Panel::Browser), Some(Dock::Window));
        assert_eq!(layout.windows[0].rect[..2], [50.0, 60.0]);
        assert!(layout.left.iter().all(|s| s.panel != Panel::Browser));
        layout.remove(Panel::Browser);
        assert_eq!(layout.place_of(Panel::Browser), None);
    }

    #[test]
    fn layouts_round_trip_through_their_files() {
        let dir = std::env::temp_dir().join(format!("mms-layouts-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut layouts = Layouts::default();
        layouts.duplicate(Some("Video".into()));
        layouts.current_mut().place(Panel::Mixer, Dock::Bottom, pos2(0.0, 0.0));
        let mut config = toml::Table::new();
        write_files(&dir, &layouts.list, layouts.current, &mut config);
        assert_eq!(config["layout"].as_str(), Some(layouts.list[2].name.as_str()));
        let (list, current) = read_files(&dir, &config).unwrap();
        assert_eq!(list, layouts.list, "in the order config.toml gives");
        assert_eq!(current, 2);

        let fewer = &layouts.list[..2];
        write_files(&dir, fewer, 0, &mut config);
        assert_eq!(read_files(&dir, &config).unwrap().0, fewer, "a removed layout's file goes too");
        assert_eq!(file_name("My Layout #2"), "my-layout--2.toml");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn removing_keeps_one_layout_and_a_valid_current() {
        let mut layouts = Layouts::default();
        layouts.current = 1;
        assert!(layouts.remove(1));
        assert_eq!(layouts.current, 0);
        assert!(!layouts.remove(0), "the last layout stays");
        assert_eq!(layouts.duplicate(None), 1);
        assert_eq!(layouts.list[1].name, "Arrange 2");
    }
}
