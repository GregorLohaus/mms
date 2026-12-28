//! Window layouts: which panels sit in which dock (or float in their own windows) and how big they
//! are. Layouts are tabs at the top of the window. They belong to the app, not to projects: each is
//! a file in the `layouts` folder of the config directory, and `config.toml` names the one in use
//! (`layout`) and their order (`layouts`).

use std::path::{Path, PathBuf};

use eframe::egui::{self, CursorIcon, Id, Rect, Sense, Ui, pos2, vec2};
use serde::{Deserialize, Serialize};

use super::theme;
use super::window::Standing;
use crate::session::Session;

/// What a panel shows: one of the app's views. A panel is one view on its own, or several as tabs.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum View {
    Arranger,
    Mixer,
    Inspector,
    Editor,
    Devices,
    Automation,
    Preview,
    Browser,
    Nebula,
    History,
    Paint,
    Scope,
    Bank,
    Launcher,
    Meters,
}

impl View {
    pub const ALL: [View; 15] = [View::Arranger, View::Mixer, View::Inspector, View::Editor, View::Devices, View::Automation, View::Paint, View::Scope, View::Meters, View::Preview, View::Browser, View::Nebula, View::History, View::Bank, View::Launcher];

    pub fn label(self) -> &'static str {
        match self {
            View::Arranger => "Arranger",
            View::Mixer => "Mixer",
            View::Inspector => "Inspector",
            View::Editor => "Editor",
            View::Devices => "Devices",
            View::Automation => "Automation",
            View::Preview => "Preview",
            View::Browser => "Browser",
            View::Nebula => "Nebula",
            View::History => "History",
            View::Paint => "Paint",
            View::Scope => "Scope",
            View::Bank => "Clip Bank",
            View::Launcher => "Clip Launcher",
            View::Meters => "Meters",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            View::Arranger => "arranger",
            View::Mixer => "mixer",
            View::Inspector => "inspector",
            View::Editor => "editor",
            View::Devices => "devices",
            View::Automation => "automation",
            View::Preview => "preview",
            View::Browser => "browser",
            View::Nebula => "nebula",
            View::History => "history",
            View::Paint => "paint",
            View::Scope => "scope",
            View::Bank => "bank",
            View::Launcher => "launcher",
            View::Meters => "meters",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.key() == key)
    }

    /// The views that edit the selected clip or track, with a header saying which.
    pub fn edits_selection(self) -> bool {
        matches!(self, View::Editor | View::Devices | View::Automation)
    }

    fn home(self) -> Dock {
        match self {
            View::Arranger | View::Mixer | View::Launcher => Dock::Center,
            View::Meters => Dock::Top,
            View::Inspector => Dock::Left,
            View::Editor | View::Devices | View::Automation | View::Paint | View::Scope => Dock::Bottom,
            View::Preview | View::Browser | View::Nebula | View::History | View::Bank => Dock::Right,
        }
    }

    fn share(self) -> f32 {
        match self {
            View::Preview => 0.32,
            View::Browser | View::Nebula => 0.4,
            View::History => 0.28,
            View::Bank => 0.4,
            _ => 1.0,
        }
    }
}

/// Several views as tabs in one panel, which layouts place like any other. `config.toml` lists
/// them as `[[tabbed_panels]]`, each a `name` and its `tabs`; without any, there is the Detail panel.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct TabbedPanel {
    pub name: String,
    pub tabs: Vec<View>,
}

impl TabbedPanel {
    pub fn defaults() -> Vec<TabbedPanel> {
        vec![TabbedPanel { name: "Detail".into(), tabs: vec![View::Editor, View::Devices, View::Automation, View::Paint, View::Scope] }]
    }

    pub fn load() -> Vec<TabbedPanel> {
        crate::config::read().get("tabbed_panels").cloned().and_then(|v| v.try_into().ok()).unwrap_or_else(Self::defaults)
    }

    pub fn save(list: &[TabbedPanel]) {
        if let Ok(value) = toml::Value::try_from(list) {
            crate::config::write(|config| {
                config.insert("tabbed_panels".into(), value);
            });
        }
    }

    /// A name from `base` unlike every view's and every other tabbed panel's (`except` is the one
    /// being renamed).
    pub fn free_name(list: &[TabbedPanel], base: &str, except: Option<usize>) -> String {
        let taken = |name: &str| View::from_key(&name.to_lowercase()).is_some() || list.iter().enumerate().any(|(k, t)| Some(k) != except && t.name.eq_ignore_ascii_case(name));
        let mut name = base.trim().to_string();
        let mut n = 2;
        while name.is_empty() || taken(&name) {
            name = format!("{} {n}", base.trim());
            n += 1;
        }
        name
    }
}

/// Renames tabbed panel `index` to a free name from `to`, wherever the layouts place it, and
/// saves the panels. Returns the name it got.
pub fn rename_tabbed(session: &mut Session, index: usize, to: &str) -> String {
    let name = TabbedPanel::free_name(&session.tabbed_panels, to, Some(index));
    let old = std::mem::replace(&mut session.tabbed_panels[index].name, name.clone());
    for layout in &mut session.layouts.list {
        layout.rename(&old, &name);
    }
    if let Some(tab) = session.tabs.remove(&old) {
        session.tabs.insert(name.clone(), tab);
    }
    TabbedPanel::save(&session.tabbed_panels);
    name
}

/// Removes tabbed panel `index` and takes it out of every layout, and saves the panels.
pub fn remove_tabbed(session: &mut Session, index: usize) {
    let gone = Panel::Tabs(session.tabbed_panels.remove(index).name);
    crate::keymap::tabbed_removed(index);
    for layout in &mut session.layouts.list {
        layout.remove(&gone);
    }
    TabbedPanel::save(&session.tabbed_panels);
}

/// What a layout places: one view, or a tabbed panel by its name.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Panel {
    View(View),
    Tabs(String),
}

impl From<String> for Panel {
    fn from(key: String) -> Self {
        View::from_key(&key).map_or(Panel::Tabs(key), Panel::View)
    }
}

impl From<Panel> for String {
    fn from(panel: Panel) -> String {
        panel.key()
    }
}

impl Panel {
    pub fn key(&self) -> String {
        match self {
            Panel::View(v) => v.key().into(),
            Panel::Tabs(name) => name.clone(),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Panel::View(v) => v.label().into(),
            Panel::Tabs(name) => name.clone(),
        }
    }

    /// The panel a key names: a view's key, or a tabbed panel's name in any case.
    pub fn find(key: &str, tabbed: &[TabbedPanel]) -> Option<Panel> {
        View::from_key(&key.to_lowercase()).map(Panel::View).or_else(|| tabbed.iter().find(|t| t.name.eq_ignore_ascii_case(key)).map(|t| Panel::Tabs(t.name.clone())))
    }

    /// Every panel a layout can place: each view on its own, then each tabbed panel.
    pub fn all(tabbed: &[TabbedPanel]) -> Vec<Panel> {
        View::ALL.into_iter().map(Panel::View).chain(tabbed.iter().map(|t| Panel::Tabs(t.name.clone()))).collect()
    }

    /// The views it shows, in tab order.
    pub fn views(&self, tabbed: &[TabbedPanel]) -> Vec<View> {
        match self {
            Panel::View(v) => vec![*v],
            Panel::Tabs(name) => tabbed.iter().find(|t| t.name == *name).map_or_else(Vec::new, |t| t.tabs.clone()),
        }
    }

    /// Whether it has anything to show: a tabbed panel without tabs doesn't.
    pub fn shown(&self, tabbed: &[TabbedPanel]) -> bool {
        !self.views(tabbed).is_empty()
    }

    pub fn home(&self, tabbed: &[TabbedPanel]) -> Dock {
        self.views(tabbed).first().map_or(Dock::Bottom, |v| v.home())
    }

    fn big(&self) -> bool {
        matches!(self, Panel::View(View::Arranger | View::Mixer) | Panel::Tabs(_))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dock {
    Left,
    Right,
    Top,
    Bottom,
    Center,
    Window,
}

impl Dock {
    pub const ALL: [Dock; 6] = [Dock::Left, Dock::Right, Dock::Top, Dock::Bottom, Dock::Center, Dock::Window];
    /// The docks a panel can sit in, as opposed to a window of its own.
    pub const DOCKED: [Dock; 5] = [Dock::Left, Dock::Right, Dock::Top, Dock::Bottom, Dock::Center];
    /// The docks across the window, above and below the main area: alike but for their side.
    pub const ACROSS: [Dock; 2] = [Dock::Top, Dock::Bottom];

    pub fn key(self) -> &'static str {
        match self {
            Dock::Left => "left",
            Dock::Right => "right",
            Dock::Top => "top",
            Dock::Bottom => "bottom",
            Dock::Center => "center",
            Dock::Window => "window",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Dock::Left => "Left",
            Dock::Right => "Right",
            Dock::Top => "Top",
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
    /// Out of sight, keeping its place, until something in it is asked for.
    #[serde(default)]
    pub hidden: bool,
    #[serde(flatten)]
    pub standing: Standing,
}

impl Floating {
    /// Whether what is in it is in sight.
    pub fn open(&self) -> bool {
        !self.hidden && !self.standing.collapsed
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Layout {
    pub name: String,
    #[serde(default)]
    pub left: Vec<Slot>,
    #[serde(default)]
    pub right: Vec<Slot>,
    #[serde(default)]
    pub top: Vec<Slot>,
    #[serde(default)]
    pub bottom: Vec<Slot>,
    #[serde(default)]
    pub center: Vec<Slot>,
    #[serde(default)]
    pub windows: Vec<Floating>,
    pub left_width: f32,
    pub right_width: f32,
    #[serde(default = "Layout::default_top_height")]
    pub top_height: f32,
    pub bottom_height: f32,
}

impl Layout {
    fn standard(name: &str, main: View) -> Self {
        let slots = |views: &[View]| views.iter().map(|v| Slot { panel: Panel::View(*v), share: v.share() }).collect();
        Self {
            name: name.into(),
            left: slots(&[View::Inspector]),
            right: slots(&[View::Preview, View::Browser, View::History]),
            top: Vec::new(),
            bottom: vec![Slot { panel: Panel::Tabs("Detail".into()), share: 1.0 }],
            center: slots(&[main]),
            windows: Vec::new(),
            left_width: 230.0,
            right_width: 380.0,
            top_height: Self::default_top_height(),
            bottom_height: 320.0,
        }
    }

    fn default_top_height() -> f32 {
        140.0
    }

    /// How tall the top or bottom dock is.
    pub fn height(&self, dock: Dock) -> f32 {
        if dock == Dock::Top { self.top_height } else { self.bottom_height }
    }

    pub fn height_mut(&mut self, dock: Dock) -> &mut f32 {
        if dock == Dock::Top { &mut self.top_height } else { &mut self.bottom_height }
    }

    pub fn defaults() -> Vec<Layout> {
        vec![Layout::standard("Arrange", View::Arranger), Layout::standard("Mix", View::Mixer)]
    }

    pub fn dock(&self, dock: Dock) -> &[Slot] {
        match dock {
            Dock::Left => &self.left,
            Dock::Right => &self.right,
            Dock::Top => &self.top,
            Dock::Bottom => &self.bottom,
            Dock::Center => &self.center,
            Dock::Window => &[],
        }
    }

    pub fn dock_mut(&mut self, dock: Dock) -> Option<&mut Vec<Slot>> {
        match dock {
            Dock::Left => Some(&mut self.left),
            Dock::Right => Some(&mut self.right),
            Dock::Top => Some(&mut self.top),
            Dock::Bottom => Some(&mut self.bottom),
            Dock::Center => Some(&mut self.center),
            Dock::Window => None,
        }
    }

    /// Where a panel is, or `None` when the layout leaves it out.
    pub fn place_of(&self, panel: &Panel) -> Option<Dock> {
        if self.windows.iter().any(|w| w.panel == *panel) {
            return Some(Dock::Window);
        }
        Dock::DOCKED.into_iter().find(|d| self.dock(*d).iter().any(|s| s.panel == *panel))
    }

    /// Whether one of its panels has `view`.
    fn has(&self, view: View, tabbed: &[TabbedPanel]) -> bool {
        self.panels().any(|p| p.views(tabbed).contains(&view))
    }

    /// Every placed panel, docked or in a window.
    pub fn panels(&self) -> impl Iterator<Item = &Panel> {
        self.slots().map(|s| &s.panel).chain(self.windows.iter().map(|w| &w.panel))
    }

    /// Those that aren't in a window hidden or collapsed.
    pub fn visible(&self) -> impl Iterator<Item = &Panel> {
        self.slots().map(|s| &s.panel).chain(self.windows.iter().filter(|w| w.open()).map(|w| &w.panel))
    }

    /// The window `panel` is in, if it is in one.
    pub fn window(&self, panel: &Panel) -> Option<&Floating> {
        self.windows.iter().find(|w| w.panel == *panel)
    }

    pub fn window_mut(&mut self, panel: &Panel) -> Option<&mut Floating> {
        self.windows.iter_mut().find(|w| w.panel == *panel)
    }

    /// Hides the windows that are neither pinned nor collapsed, but for those of `stay`.
    pub fn hide_unpinned(&mut self, stay: &[Panel]) {
        for window in self.windows.iter_mut().filter(|w| !w.standing.stays() && !stay.contains(&w.panel)) {
            window.hidden = true;
        }
    }

    /// Takes the sizes and places its panels have in `drawn`, this layout as it was drawn.
    pub fn take_sizes(&mut self, drawn: &Layout) {
        (self.left_width, self.right_width, self.top_height, self.bottom_height) = (drawn.left_width, drawn.right_width, drawn.top_height, drawn.bottom_height);
        for slot in self.slots_mut() {
            if let Some(there) = drawn.slots().find(|s| s.panel == slot.panel) {
                slot.share = there.share;
            }
        }
        for window in &mut self.windows {
            if let Some(there) = drawn.window(&window.panel) {
                window.rect = there.rect;
            }
        }
    }

    /// Every docked panel's slot.
    pub fn slots(&self) -> impl Iterator<Item = &Slot> {
        [&self.left, &self.right, &self.top, &self.bottom, &self.center].into_iter().flatten()
    }

    /// Every docked panel's slot, mutably.
    pub fn slots_mut(&mut self) -> impl Iterator<Item = &mut Slot> {
        [&mut self.left, &mut self.right, &mut self.top, &mut self.bottom, &mut self.center].into_iter().flatten()
    }

    /// Every placed panel, docked or in a window, mutably.
    fn panels_mut(&mut self) -> impl Iterator<Item = &mut Panel> {
        [&mut self.left, &mut self.right, &mut self.top, &mut self.bottom, &mut self.center].into_iter().flatten().map(|s| &mut s.panel).chain(self.windows.iter_mut().map(|w| &mut w.panel))
    }

    /// Gives a tabbed panel a new name wherever this layout places it.
    pub fn rename(&mut self, from: &str, to: &str) {
        for panel in self.panels_mut() {
            if *panel == Panel::Tabs(from.into()) {
                *panel = Panel::Tabs(to.into());
            }
        }
    }

    pub fn remove(&mut self, panel: &Panel) {
        for dock in Dock::DOCKED {
            if let Some(slots) = self.dock_mut(dock) {
                slots.retain(|s| s.panel != *panel);
            }
        }
        self.windows.retain(|w| w.panel != *panel);
    }

    /// Moves a panel to a dock (to the end of its stack), or into a window near `at`.
    pub fn place(&mut self, panel: Panel, dock: Dock, at: egui::Pos2) {
        if self.place_of(&panel) == Some(dock) {
            return;
        }
        self.remove(&panel);
        match self.dock_mut(dock) {
            Some(slots) => {
                let share = if slots.is_empty() { 1.0 } else { slots.iter().map(|s| s.share).sum::<f32>() / slots.len() as f32 };
                slots.push(Slot { panel, share });
            }
            None => {
                let size = if panel.big() { vec2(820.0, 420.0) } else { vec2(360.0, 420.0) };
                self.windows.push(Floating { panel, rect: [at.x, at.y, size.x, size.y], hidden: false, standing: Standing::default() });
            }
        }
    }

}

pub struct Layouts {
    pub list: Vec<Layout>,
    pub current: usize,
    /// Bumped whenever a dock size is set from outside a drag, so the docks forget their dragged size.
    pub generation: u32,
    /// The windows something was asked for in since the last frame: they come in front, and the
    /// click that asked for it doesn't hide them.
    pub asked: Vec<Panel>,
    /// The layouts and the current one as last written, to write only when they change.
    saved: Option<(Vec<Layout>, usize)>,
}

impl Default for Layouts {
    fn default() -> Self {
        Self { list: Layout::defaults(), current: 0, generation: 0, asked: Vec::new(), saved: None }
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

    /// Goes to the first layout that has `view`, unless the current one does or none.
    pub fn go_to(&mut self, view: View, tabbed: &[TabbedPanel]) {
        if !self.current().has(view, tabbed) {
            self.current = self.list.iter().position(|l| l.has(view, tabbed)).unwrap_or(self.current);
        }
    }

    /// Shows the window `panel` is in, whole and in front, or hides it.
    pub fn show_window(&mut self, panel: &Panel, shown: bool) {
        if let Some(window) = self.current_mut().window_mut(panel) {
            window.hidden = !shown;
            if shown {
                window.standing.collapsed = false;
                self.asked.push(panel.clone());
            }
        }
    }

    /// Makes sure the current layout shows `view`: when none of its panels has it, places the first
    /// tabbed panel that does, or else the view on its own, where it usually goes.
    pub fn reveal(&mut self, view: View, tabbed: &[TabbedPanel]) {
        let layout = self.current_mut();
        if layout.has(view, tabbed) {
            return;
        }
        let panel = tabbed.iter().find(|t| t.tabs.contains(&view)).map_or(Panel::View(view), |t| Panel::Tabs(t.name.clone()));
        let home = panel.home(tabbed);
        layout.place(panel, home, pos2(120.0, 120.0));
    }
}

/// The line between two panels of a dock, and how far either side of it grabs it.
const SPLIT: f32 = 1.0;
const GRAB: f32 = 3.0;
const MIN_SHARE: f32 = 0.06;

/// `rect`, a dock's between those at the sides (`left` and `right`, where there are), reaching onto the
/// lines that close them off, which are theirs: so the lines a panel draws along its edges lie on them,
/// in place of beside them.
pub fn between(rect: Rect, left: bool, right: bool) -> Rect {
    let reach = |there: bool| if there { SPLIT } else { 0.0 };
    Rect::from_min_max(pos2(rect.left() - reach(left), rect.top()), pos2(rect.right() + reach(right), rect.bottom()))
}

/// Lays a dock's shown panels out along `rect`, one after another, with draggable splitters between
/// them that trade size between neighbours.
pub fn stack(ui: &mut Ui, id: Id, rect: Rect, slots: &mut [Slot], vertical: bool, shown: &dyn Fn(&Panel) -> bool, draw: &mut dyn FnMut(&mut Ui, Rect, &Panel)) {
    let visible: Vec<usize> = (0..slots.len()).filter(|i| shown(&slots[*i].panel)).collect();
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
        // A panel reaches over the line to each neighbour, so the lines its tables draw along
        // their edges lie on it: where two panels meet there is one line, not three side by side.
        let mut r = rects[k];
        if k > 0 {
            if vertical { r.min.y -= SPLIT } else { r.min.x -= SPLIT }
        }
        if k + 1 < visible.len() {
            if vertical { r.max.y += SPLIT } else { r.max.x += SPLIT }
        }
        // At the dock's top it reaches onto the line under the bar above, for the same reason.
        if (r.min.y - rect.min.y).abs() < 0.5 {
            r.min.y -= SPLIT;
        }
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).id_salt(("slot", &slots[i].panel)));
        child.set_clip_rect(r.intersect(ui.clip_rect()));
        draw(&mut child, r, &slots[i].panel);
    }
    for k in 0..visible.len().saturating_sub(1) {
        let (a, b) = (visible[k], visible[k + 1]);
        let gap = if vertical {
            Rect::from_min_max(pos2(rect.left(), rects[k].bottom()), pos2(rect.right(), rects[k + 1].top()))
        } else {
            Rect::from_min_max(pos2(rects[k].right(), rect.top()), pos2(rects[k + 1].left(), rect.bottom()))
        };
        let response = ui.interact(if vertical { gap.expand2(vec2(0.0, GRAB)) } else { gap.expand2(vec2(GRAB, 0.0)) }, id.with(("split", k)), Sense::drag());
        super::widgets::name_line(&response, &format!("Line between {} and {}", slots[a].panel.label(), slots[b].panel.label()));
        let lit = response.hovered() || response.dragged();
        if lit {
            ui.ctx().set_cursor_icon(if vertical { CursorIcon::ResizeVertical } else { CursorIcon::ResizeHorizontal });
        }
        ui.painter().rect_filled(gap, 0.0, if lit { theme::accent() } else { theme::separator() });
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
    /// Takes it out of the layout.
    Remove(Panel),
    /// Shows its window, or hides it.
    Show(Panel, bool),
    /// Pins its window or collapses it, or not.
    Stand(Panel, Standing),
}

/// The layout menu: every panel against every place it can go.
pub fn menu(ui: &mut Ui, layout: &Layout, tabbed: &[TabbedPanel]) -> Option<Request> {
    use super::widgets;
    let mut request = None;
    // Every place a panel can go, and Off, as equal columns.
    let places: Vec<(Option<Dock>, &str)> = Dock::ALL.into_iter().map(|d| (Some(d), d.label())).chain([(None, "Off")]).collect();
    widgets::table(ui, |table| {
        table.heading("Panels");
        table.row("", |ui| widgets::columns(ui, places.len(), |ui, k| widgets::column_heading(ui, places[k].1)));
        for panel in Panel::all(tabbed) {
            let place = layout.place_of(&panel);
            table.row(&panel.label(), |ui| {
                widgets::columns(ui, places.len(), |ui, k| {
                    let (dock, label) = places[k];
                    let here = place == dock;
                    let cell = widgets::fill_segment(ui, here, "");
                    if here {
                        ui.painter().circle_filled(cell.rect.center() - vec2(0.0, 1.0), 3.0, theme::accent());
                    }
                    if cell.on_hover_text(label).clicked() && !here {
                        request = Some(match dock {
                            Some(dock) => Request::Place(panel.clone(), dock),
                            None => Request::Remove(panel.clone()),
                        });
                    }
                });
            });
        }
        table.note("Drag the lines between panels to resize them.");
    });
    if !layout.windows.is_empty() {
        widgets::table(ui, |table| {
            table.heading("Windows");
            for window in &layout.windows {
                let panel = &window.panel;
                table.row(&panel.label(), |ui| {
                    if widgets::toggle_segment(ui, !window.hidden, "Shown", "Hidden").on_hover_text("Show its window, or hide it").clicked() {
                        request = Some(Request::Show(panel.clone(), window.hidden));
                    }
                    if super::window::pin(ui, window.standing.pinned) {
                        request = Some(Request::Stand(panel.clone(), Standing { pinned: !window.standing.pinned, ..window.standing }));
                    }
                    if let Some(action) = shortcut(panel, tabbed) {
                        super::hints::keycap(ui, action);
                    }
                });
            }
            table.note("A click in another panel hides a window that isn't pinned; collapsed to its title bar, it stays. Its shortcut shows and hides it, and it comes back when something in it is asked for, such as a clip for the Editor.");
        });
    }
    request
}

/// The shortcut that shows and hides the window of `panel`; only the first few tabbed ones have one.
pub fn shortcut(panel: &Panel, tabbed: &[TabbedPanel]) -> Option<crate::keymap::Action> {
    use crate::keymap::{Action, TABBED_KEYS};
    match panel {
        Panel::View(view) => Some(Action::PanelWindow(*view)),
        Panel::Tabs(name) => tabbed.iter().position(|t| t.name == *name).filter(|i| *i < TABBED_KEYS).map(|i| Action::TabbedWindow(i as u8)),
    }
}

/// The tabbed panels, under the layout menu: a line for each with its name to edit, its tabs, a +
/// to add a tab and a cross to delete it, then a line to make a new one. Right-click a tab to move
/// or remove it.
pub fn tabbed_editor(ui: &mut Ui, session: &mut Session) {
    use super::widgets;
    let (mut changed, mut rename, mut remove) = (false, None, None);
    widgets::table(ui, |table| {
        table.heading("Tabbed panels");
        for i in 0..session.tabbed_panels.len() {
            table.line(|ui| {
                let panel = &mut session.tabbed_panels[i];
                let mut moved = None;
                let count = panel.tabs.len();
                widgets::at_end(ui, |ui| {
                    if widgets::segment(ui, false, "×").on_hover_text("Delete this panel").clicked() {
                        remove = Some(i);
                    }
                    let missing: Vec<View> = View::ALL.into_iter().filter(|v| !panel.tabs.contains(v)).collect();
                    let add = ui.add_enabled_ui(!missing.is_empty(), |ui| widgets::segment(ui, false, "+")).inner.on_hover_text("Add a tab");
                    // A submenu, not a popup of its own, so that the Panels menu stays open.
                    egui::containers::menu::SubMenu::new().show(ui, &add, |ui| {
                        for view in missing {
                            if widgets::menu_item(ui, view.label()).clicked() {
                                panel.tabs.push(view);
                                changed = true;
                            }
                        }
                    });
                    // From the last: what is added first is the row's end.
                    for (k, view) in panel.tabs.iter().enumerate().take(count).rev() {
                        widgets::segment(ui, false, view.label()).on_hover_text("Right-click to move or remove").context_menu(|ui| {
                            if ui.add_enabled_ui(k > 0, |ui| widgets::menu_item(ui, "Move Left")).inner.clicked() {
                                moved = Some((k, k - 1));
                            }
                            if ui.add_enabled_ui(k + 1 < count, |ui| widgets::menu_item(ui, "Move Right")).inner.clicked() {
                                moved = Some((k, k + 1));
                            }
                            if widgets::menu_item(ui, "Remove").clicked() {
                                moved = Some((k, usize::MAX));
                            }
                        });
                    }
                    if count == 0 {
                        widgets::caption_cell(ui, "No tabs yet");
                    }
                });
                match moved {
                    Some((k, usize::MAX)) => {
                        panel.tabs.remove(k);
                        changed = true;
                    }
                    Some((a, b)) => {
                        panel.tabs.swap(a, b);
                        changed = true;
                    }
                    None => {}
                }
                let key = Id::new(("tabbed_panel_name", i));
                let mut text: String = ui.data(|d| d.get_temp(key)).unwrap_or_else(|| panel.name.clone());
                let edit = widgets::text_field(ui, &mut text, "Name");
                if edit.changed() {
                    ui.data_mut(|d| d.insert_temp(key, text.clone()));
                }
                if edit.lost_focus() {
                    ui.data_mut(|d| d.remove::<String>(key));
                    if text.trim() != panel.name {
                        rename = Some((i, text));
                    }
                }
            });
        }
        table.line(|ui| {
            if widgets::segment(ui, false, "+ New Tabbed Panel").clicked() {
                let name = TabbedPanel::free_name(&session.tabbed_panels, "Panel", None);
                session.tabbed_panels.push(TabbedPanel { name, tabs: Vec::new() });
                changed = true;
            }
        });
        table.note("A new panel shows in the table above once it has a tab.");
    });
    if let Some((i, name)) = rename {
        rename_tabbed(session, i, &name);
    }
    if let Some(i) = remove {
        remove_tabbed(session, i);
    } else if changed {
        TabbedPanel::save(&session.tabbed_panels);
    }
}

/// The header of an undocked panel's window: its name, a button to dock it back, those that collapse
/// and pin it, and the cross, which hides it. Returns what was asked for.
pub fn window_header(ui: &mut Ui, panel: &Panel, standing: Standing, home: Dock) -> Option<Request> {
    let mut request = None;
    let mut stands = standing;
    let close = super::widgets::table(ui, |table| super::window::header(table, &panel.label(), Some(&mut stands), |ui| {
        if super::widgets::segment(ui, false, "Dock").on_hover_text("Put it back in its dock").clicked() {
            request = Some(Request::Place(panel.clone(), home));
        }
    }));
    if stands != standing {
        request = Some(Request::Stand(panel.clone(), stands));
    }
    if close {
        request = Some(Request::Show(panel.clone(), false));
    }
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placing_moves_a_panel_and_keeps_it_unique() {
        let browser = Panel::View(View::Browser);
        let mut layout = Layout::defaults().remove(0);
        layout.place(browser.clone(), Dock::Left, pos2(0.0, 0.0));
        assert_eq!(layout.place_of(&browser), Some(Dock::Left));
        assert!(layout.right.iter().all(|s| s.panel != browser));
        layout.place(browser.clone(), Dock::Window, pos2(50.0, 60.0));
        assert_eq!(layout.place_of(&browser), Some(Dock::Window));
        assert_eq!(layout.windows[0].rect[..2], [50.0, 60.0]);
        assert!(layout.left.iter().all(|s| s.panel != browser));
        layout.remove(&browser);
        assert_eq!(layout.place_of(&browser), None);
    }

    #[test]
    fn a_window_hides_when_another_panel_is_clicked_unless_it_is_pinned_and_keeps_its_place() {
        let (browser, mixer, scope) = (Panel::View(View::Browser), Panel::View(View::Mixer), Panel::View(View::Scope));
        let mut layouts = Layouts::default();
        for panel in [&browser, &mixer, &scope] {
            layouts.current_mut().place(panel.clone(), Dock::Window, pos2(50.0, 60.0));
        }
        layouts.current_mut().window_mut(&mixer).unwrap().standing.pinned = true;
        layouts.current_mut().hide_unpinned(std::slice::from_ref(&scope));
        let hidden = |l: &Layouts, p: &Panel| l.current().window(p).unwrap().hidden;
        assert!(hidden(&layouts, &browser) && !hidden(&layouts, &mixer) && !hidden(&layouts, &scope), "but the pinned one and the one clicked");
        assert_eq!(layouts.current().place_of(&browser), Some(Dock::Window), "still in its window");
        assert!(!layouts.current().visible().any(|p| *p == browser));
        let text = toml::to_string(layouts.current()).unwrap();
        assert_eq!(&toml::from_str::<Layout>(&text).unwrap(), layouts.current(), "and so when mms starts again");
        // Drawn before it was shown again, its size comes from there and that it shows stays.
        let mut drawn = layouts.current().clone();
        drawn.window_mut(&browser).unwrap().rect[2] = 555.0;
        layouts.show_window(&browser, true);
        layouts.current_mut().take_sizes(&drawn);
        assert!(!hidden(&layouts, &browser) && layouts.asked == [browser.clone()]);
        assert_eq!(layouts.current().window(&browser).unwrap().rect[2], 555.0);
    }

    #[test]
    fn a_view_is_gone_to_where_a_layout_has_it() {
        let tabbed = TabbedPanel::defaults();
        let mut layouts = Layouts::default();
        let names = |l: &Layouts| l.list.iter().map(|l| l.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&layouts), ["Arrange", "Mix"]);
        layouts.go_to(View::Mixer, &tabbed);
        assert_eq!(layouts.current().name, "Mix");
        layouts.go_to(View::Devices, &tabbed);
        assert_eq!(layouts.current().name, "Mix", "it has the devices too");
        layouts.go_to(View::Arranger, &tabbed);
        assert_eq!(layouts.current().name, "Arrange");
        // One that none has stays to be added here.
        layouts.list.iter_mut().for_each(|l| l.remove(&Panel::View(View::Mixer)));
        layouts.go_to(View::Mixer, &tabbed);
        assert_eq!(layouts.current().name, "Arrange");
    }

    #[test]
    fn tabbed_panels_are_placed_by_name_and_follow_renames() {
        let mut tabbed = TabbedPanel::defaults();
        tabbed.push(TabbedPanel { name: TabbedPanel::free_name(&tabbed, "detail", None), tabs: vec![View::Browser, View::History] });
        assert_eq!(tabbed[1].name, "detail 2", "names stay apart from each other's");
        assert_eq!(TabbedPanel::free_name(&tabbed, "Mixer", None), "Mixer 2", "and from the views'");
        assert_eq!(Panel::find("DETAIL", &tabbed), Some(Panel::Tabs("Detail".into())));
        assert_eq!(Panel::find("devices", &tabbed), Some(Panel::View(View::Devices)));
        assert_eq!(Panel::Tabs("detail 2".into()).home(&tabbed), Dock::Right, "a tabbed panel goes where its first tab would");

        let mut layout = Layout::defaults().remove(0);
        assert_eq!(layout.place_of(&Panel::Tabs("Detail".into())), Some(Dock::Bottom), "Detail is the default tabbed panel");
        layout.rename("Detail", "Edit");
        assert_eq!(layout.place_of(&Panel::Tabs("Edit".into())), Some(Dock::Bottom));
        tabbed[0].name = "Edit".into();
        let mut layouts = Layouts { list: vec![layout.clone()], ..Layouts::default() };
        layouts.reveal(View::Devices, &tabbed);
        assert_eq!(layouts.current(), &layout, "the devices are already there, in Edit");
        layouts.current_mut().remove(&Panel::View(View::History));
        layouts.reveal(View::History, &tabbed);
        assert_eq!(layouts.current().place_of(&Panel::Tabs("detail 2".into())), Some(Dock::Right), "the history comes in its tabbed panel");
        let text = toml::to_string(&layout).unwrap();
        assert!(text.contains("panel = \"Edit\"") && text.contains("panel = \"inspector\""), "{text}");
        assert_eq!(toml::from_str::<Layout>(&text).unwrap(), layout);
    }

    #[test]
    fn layouts_round_trip_through_their_files() {
        let dir = std::env::temp_dir().join(format!("mms-layouts-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut layouts = Layouts::default();
        layouts.duplicate(Some("Video".into()));
        layouts.current_mut().place(Panel::View(View::Mixer), Dock::Bottom, pos2(0.0, 0.0));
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
    fn the_top_dock_is_placed_saved_and_loaded_as_the_bottom_one_is() {
        let dir = std::env::temp_dir().join(format!("mms-layouts-top-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut layout = Layout::defaults().remove(0);
        assert!(layout.top.is_empty(), "the built-in layouts have nothing at the top");
        let (mixer, scope) = (Panel::View(View::Mixer), Panel::View(View::Scope));
        for dock in Dock::ACROSS {
            let before = layout.dock(dock).len();
            layout.place(mixer.clone(), dock, pos2(0.0, 0.0));
            layout.place(scope.clone(), dock, pos2(0.0, 0.0));
            assert_eq!(layout.place_of(&mixer), Some(dock));
            assert_eq!(layout.dock(dock)[before..].iter().map(|s| s.panel.clone()).collect::<Vec<_>>(), [mixer.clone(), scope.clone()], "side by side after what was there, in the order placed");
            assert!(Dock::ACROSS.iter().filter(|d| **d != dock).all(|d| layout.dock(*d).iter().all(|s| s.panel != mixer)), "and nowhere else");
            *layout.height_mut(dock) = 210.0;
            assert_eq!(layout.height(dock), 210.0);
        }
        layout.place(mixer.clone(), Dock::Top, pos2(0.0, 0.0));
        assert_eq!(Dock::from_key("top"), Some(Dock::Top));
        assert_eq!(layout.place_of(&mixer), Some(Dock::Top));
        let mut config = toml::Table::new();
        let list = vec![layout.clone()];
        write_files(&dir, &list, 0, &mut config);
        let (read, _) = read_files(&dir, &config).unwrap();
        assert_eq!(read, list, "the top dock and its height come back from the file");
        assert_eq!(read[0].place_of(&mixer), Some(Dock::Top));
        assert_eq!(read[0].top_height, 210.0);
        layout.remove(&mixer);
        assert_eq!(layout.place_of(&mixer), None);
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
