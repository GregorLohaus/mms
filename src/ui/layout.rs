//! Window layouts: which panels sit in which dock (or float in their own windows) and how big they
//! are. Layouts are tabs at the top of the window. They belong to the app, not to projects: each is
//! a file in the `layouts` folder of the config directory, and `config.toml` names the one in use
//! (`layout`) and their order (`layouts`).

use std::path::{Path, PathBuf};

use eframe::egui::{self, CursorIcon, Id, Rect, Sense, Stroke, Ui, pos2, vec2};
use serde::{Deserialize, Serialize};

use super::theme;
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
    History,
}

impl View {
    pub const ALL: [View; 9] = [View::Arranger, View::Mixer, View::Inspector, View::Editor, View::Devices, View::Automation, View::Preview, View::Browser, View::History];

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
            View::History => "History",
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
            View::History => "history",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.key() == key)
    }

    /// The editor, devices and automation views: they edit the selected clip or track, with a
    /// header saying which.
    pub fn is_detail(self) -> bool {
        matches!(self, View::Editor | View::Devices | View::Automation)
    }

    /// The button in the transport bar that shows and hides it; the arranger and mixer always show.
    pub fn toggle(self) -> Option<Toggle> {
        match self {
            View::Arranger | View::Mixer => None,
            View::Inspector => Some(Toggle::Inspector),
            View::Editor | View::Devices | View::Automation => Some(Toggle::Detail),
            View::Preview | View::Browser | View::History => Some(Toggle::Utilities),
        }
    }

    fn home(self) -> Dock {
        match self {
            View::Arranger | View::Mixer => Dock::Center,
            View::Inspector => Dock::Left,
            View::Editor | View::Devices | View::Automation => Dock::Bottom,
            View::Preview | View::Browser | View::History => Dock::Right,
        }
    }

    fn share(self) -> f32 {
        match self {
            View::Preview => 0.32,
            View::Browser => 0.4,
            View::History => 0.28,
            _ => 1.0,
        }
    }
}

/// The Inspector, Detail and Utilities buttons, which show and hide the panels of their views.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Toggle {
    Inspector,
    Detail,
    Utilities,
}

impl Toggle {
    pub const ALL: [Toggle; 3] = [Toggle::Inspector, Toggle::Detail, Toggle::Utilities];

    pub fn on(self, session: &Session) -> bool {
        match self {
            Toggle::Inspector => session.show_inspector,
            Toggle::Detail => session.show_detail,
            Toggle::Utilities => session.show_utilities,
        }
    }

    pub fn set(self, session: &mut Session, on: bool) {
        match self {
            Toggle::Inspector => session.show_inspector = on,
            Toggle::Detail => session.show_detail = on,
            Toggle::Utilities => session.show_utilities = on,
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
        vec![TabbedPanel { name: "Detail".into(), tabs: vec![View::Editor, View::Devices, View::Automation] }]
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

    /// The button that shows and hides it: its first view's.
    pub fn toggle(&self, tabbed: &[TabbedPanel]) -> Option<Toggle> {
        self.views(tabbed).first().and_then(|v| v.toggle())
    }

    pub fn shown(&self, session: &Session) -> bool {
        let views = self.views(&session.tabbed_panels);
        !views.is_empty() && self.toggle(&session.tabbed_panels).is_none_or(|t| t.on(session))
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
    fn standard(name: &str, main: View) -> Self {
        let slots = |views: &[View]| views.iter().map(|v| Slot { panel: Panel::View(*v), share: v.share() }).collect();
        Self {
            name: name.into(),
            left: slots(&[View::Inspector]),
            right: slots(&[View::Preview, View::Browser, View::History]),
            bottom: vec![Slot { panel: Panel::Tabs("Detail".into()), share: 1.0 }],
            center: slots(&[main]),
            windows: Vec::new(),
            left_width: 230.0,
            right_width: 380.0,
            bottom_height: 320.0,
        }
    }

    pub fn defaults() -> Vec<Layout> {
        vec![Layout::standard("Arrange", View::Arranger), Layout::standard("Mix", View::Mixer)]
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
    pub fn place_of(&self, panel: &Panel) -> Option<Dock> {
        if self.windows.iter().any(|w| w.panel == *panel) {
            return Some(Dock::Window);
        }
        [Dock::Left, Dock::Right, Dock::Bottom, Dock::Center].into_iter().find(|d| self.dock(*d).iter().any(|s| s.panel == *panel))
    }

    /// Every placed panel, docked or in a window, mutably.
    fn panels_mut(&mut self) -> impl Iterator<Item = &mut Panel> {
        [&mut self.left, &mut self.right, &mut self.bottom, &mut self.center].into_iter().flatten().map(|s| &mut s.panel).chain(self.windows.iter_mut().map(|w| &mut w.panel))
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
        for dock in [Dock::Left, Dock::Right, Dock::Bottom, Dock::Center] {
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

    /// Brings back panels for a visibility button that is on when the layout has none of its
    /// panels, so "show the detail editor" always shows something: the first tabbed panel the
    /// button shows, or else its views on their own.
    pub fn ensure_shown(&mut self, session_on: &dyn Fn(Toggle) -> bool, tabbed: &[TabbedPanel]) {
        let layout = self.current_mut();
        for toggle in Toggle::ALL {
            let placed = Panel::all(tabbed).iter().any(|p| p.toggle(tabbed) == Some(toggle) && layout.place_of(p).is_some());
            if !session_on(toggle) || placed {
                continue;
            }
            let panels: Vec<Panel> = match tabbed.iter().find(|t| t.tabs.first().and_then(|v| v.toggle()) == Some(toggle)) {
                Some(t) => vec![Panel::Tabs(t.name.clone())],
                None => View::ALL.into_iter().filter(|v| v.toggle() == Some(toggle)).map(Panel::View).collect(),
            };
            for panel in panels {
                let home = panel.home(tabbed);
                layout.place(panel, home, pos2(120.0, 120.0));
            }
        }
    }
}

const SPLIT: f32 = 6.0;
const MIN_SHARE: f32 = 0.06;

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
        let r = rects[k];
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
pub fn menu(ui: &mut Ui, layout: &Layout, tabbed: &[TabbedPanel]) -> Option<Request> {
    let mut request = None;
    egui::Grid::new("layout_grid").spacing(vec2(6.0, 4.0)).show(ui, |ui| {
        ui.label("");
        for dock in Dock::ALL {
            ui.label(egui::RichText::new(dock.label()).size(10.5).color(theme::text_dim()));
        }
        ui.label(egui::RichText::new("Off").size(10.5).color(theme::text_dim()));
        ui.end_row();
        for panel in Panel::all(tabbed) {
            let label = egui::RichText::new(panel.label());
            ui.label(if matches!(panel, Panel::Tabs(_)) { label.italics() } else { label });
            let place = layout.place_of(&panel);
            for dock in Dock::ALL {
                if ui.radio(place == Some(dock), "").clicked() {
                    request = Some(Request::Place(panel.clone(), dock));
                }
            }
            if ui.radio(place.is_none(), "").clicked() {
                request = Some(Request::Hide(panel.clone()));
            }
            ui.end_row();
        }
    });
    ui.label(egui::RichText::new("Drag the lines between panels to resize them.").size(10.5).color(theme::text_dim()));
    request
}

/// The tabbed panels, under the layout menu: each one's name and tabs to change, and a button for
/// a new one. Right-click a tab to move or remove it.
pub fn tabbed_editor(ui: &mut Ui, session: &mut Session) {
    ui.separator();
    super::widgets::section_label(ui, "Tabbed panels");
    let (mut changed, mut rename, mut remove) = (false, None, None);
    for i in 0..session.tabbed_panels.len() {
        ui.horizontal(|ui| {
            let key = Id::new(("tabbed_panel_name", i));
            let panel = &mut session.tabbed_panels[i];
            let mut text: String = ui.data(|d| d.get_temp(key)).unwrap_or_else(|| panel.name.clone());
            let edit = ui.add(egui::TextEdit::singleline(&mut text).desired_width(96.0).font(egui::FontId::proportional(11.5)));
            if edit.changed() {
                ui.data_mut(|d| d.insert_temp(key, text.clone()));
            }
            if edit.lost_focus() {
                ui.data_mut(|d| d.remove::<String>(key));
                if text.trim() != panel.name {
                    rename = Some((i, text));
                }
            }
            let mut moved = None;
            for (k, view) in panel.tabs.iter().enumerate() {
                let chip = ui.add(egui::Button::new(egui::RichText::new(view.label()).size(11.0)).small()).on_hover_text("Right-click to move or remove");
                chip.context_menu(|ui| {
                    if ui.add_enabled(k > 0, egui::Button::new("Move Left")).clicked() {
                        moved = Some((k, k - 1));
                        ui.close();
                    }
                    if ui.add_enabled(k + 1 < panel.tabs.len(), egui::Button::new("Move Right")).clicked() {
                        moved = Some((k, k + 1));
                        ui.close();
                    }
                    if ui.button("Remove").clicked() {
                        moved = Some((k, usize::MAX));
                        ui.close();
                    }
                });
            }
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
            let missing: Vec<View> = View::ALL.into_iter().filter(|v| !panel.tabs.contains(v)).collect();
            ui.menu_button("+", |ui| {
                for view in missing {
                    if ui.button(view.label()).clicked() {
                        panel.tabs.push(view);
                        changed = true;
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text("Add a tab");
            if super::widgets::close_button(ui).on_hover_text("Delete this panel").clicked() {
                remove = Some(i);
            }
        });
    }
    if ui.button("+ New Tabbed Panel").clicked() {
        let name = TabbedPanel::free_name(&session.tabbed_panels, "Panel", None);
        session.tabbed_panels.push(TabbedPanel { name, tabs: Vec::new() });
        changed = true;
    }
    ui.label(egui::RichText::new("A new panel shows in the grid above once it has a tab.").size(10.5).color(theme::text_dim()));
    if let Some((i, name)) = rename {
        rename_tabbed(session, i, &name);
    }
    if let Some(i) = remove {
        remove_tabbed(session, i);
    } else if changed {
        TabbedPanel::save(&session.tabbed_panels);
    }
}

/// The header of an undocked panel's window: its name, a button to dock it back and the cross.
/// Returns what was asked for.
pub fn window_header(ui: &mut Ui, panel: &Panel, home: Dock) -> Option<Request> {
    let mut request = None;
    let frame = egui::Frame::new().inner_margin(ui.style().spacing.window_margin);
    let close = frame
        .show(ui, |ui| {
            super::window::header(ui, &panel.label(), None, |ui| {
                if super::window::header_button(ui, "Dock").on_hover_text("Put it back in its dock").clicked() {
                    request = Some(Request::Place(panel.clone(), home));
                }
            })
        })
        .inner;
    if close {
        request = Some(Request::Hide(panel.clone()));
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
    fn tabbed_panels_are_placed_by_name_and_follow_renames() {
        let mut tabbed = TabbedPanel::defaults();
        tabbed.push(TabbedPanel { name: TabbedPanel::free_name(&tabbed, "detail", None), tabs: vec![View::Browser, View::History] });
        assert_eq!(tabbed[1].name, "detail 2", "names stay apart from each other's");
        assert_eq!(TabbedPanel::free_name(&tabbed, "Mixer", None), "Mixer 2", "and from the views'");
        assert_eq!(Panel::find("DETAIL", &tabbed), Some(Panel::Tabs("Detail".into())));
        assert_eq!(Panel::find("devices", &tabbed), Some(Panel::View(View::Devices)));
        assert_eq!(Panel::Tabs("detail 2".into()).toggle(&tabbed), Some(Toggle::Utilities), "a tabbed panel shows with its first tab's button");

        let mut layout = Layout::defaults().remove(0);
        assert_eq!(layout.place_of(&Panel::Tabs("Detail".into())), Some(Dock::Bottom), "Detail is the default tabbed panel");
        layout.rename("Detail", "Edit");
        assert_eq!(layout.place_of(&Panel::Tabs("Edit".into())), Some(Dock::Bottom));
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
