use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Id, LayerId, Order, Rect, Sense, Stroke,
    StrokeKind, Ui, vec2,
};

use super::theme;
use crate::model::ClipKind;
use crate::session::{ClipDrag, FileDrag, FilePreview, Session};

const INDENT: f32 = 14.0;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Audio,
    Video,
    Midi,
}

impl Kind {
    fn of(path: &Path) -> Option<Kind> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        if ClipKind::Midi.extensions().contains(&ext.as_str()) {
            return Some(Kind::Midi);
        }
        match ClipKind::from_path(path)? {
            ClipKind::Audio => Some(Kind::Audio),
            ClipKind::Video => Some(Kind::Video),
            ClipKind::Midi => Some(Kind::Midi),
            ClipKind::Animation => None,
        }
    }

    fn badge(self) -> (&'static str, Color32) {
        match self {
            Kind::Audio => ("AUD", ClipKind::Audio.default_color()),
            Kind::Video => ("VID", ClipKind::Video.default_color()),
            Kind::Midi => ("MID", ClipKind::Midi.default_color()),
        }
    }
}

#[derive(Clone)]
struct Entry {
    path: PathBuf,
    name: String,
    kind: Option<Kind>,
}

pub enum Action {
    Preview(PathBuf),
    Insert(PathBuf),
    Export(Vec<crate::model::Uid>, PathBuf),
}

#[derive(Default)]
pub struct Browser {
    listings: HashMap<PathBuf, Vec<Entry>>,
    expanded: HashSet<PathBuf>,
    pub selected: Option<PathBuf>,
    filter: String,
}

fn read_dir(dir: &Path) -> Vec<Entry> {
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            dirs.push(Entry { path, name, kind: None });
        } else if let Some(kind) = Kind::of(&path) {
            files.push(Entry { path, name, kind: Some(kind) });
        }
    }
    let key = |e: &Entry| e.name.to_lowercase();
    dirs.sort_by_key(key);
    files.sort_by_key(key);
    dirs.extend(files);
    dirs
}

impl Browser {
    pub fn refresh(&mut self, dir: Option<&Path>) {
        match dir {
            Some(d) => {
                self.listings.remove(d);
            }
            None => self.listings.clear(),
        }
    }

    pub fn expand(&mut self, dir: &Path) {
        self.expanded.insert(dir.to_path_buf());
    }

    fn entries(&mut self, dir: &Path) -> Vec<Entry> {
        self.listings.entry(dir.to_path_buf()).or_insert_with(|| read_dir(dir)).clone()
    }

    pub fn list(&mut self, dir: &Path) -> Vec<(PathBuf, bool)> {
        self.entries(dir).into_iter().map(|e| (e.path, e.kind.is_none())).collect()
    }

    fn folder_drop(&self, ui: &Ui, response: &egui::Response, rect: Rect, dir: &Path, actions: &mut Vec<Action>) {
        if response.dnd_hover_payload::<ClipDrag>().is_some() {
            ui.painter().rect_stroke(rect, 0.0, Stroke::new(1.5_f32, theme::accent()), StrokeKind::Inside);
        }
        if let Some(clips) = response.dnd_release_payload::<ClipDrag>() {
            actions.push(Action::Export(clips.0.clone(), dir.to_path_buf()));
        }
    }

    fn row(
        &mut self,
        ui: &mut Ui,
        entry: &Entry,
        depth: usize,
        actions: &mut Vec<Action>,
    ) {
        let selected = self.selected.as_deref() == Some(entry.path.as_path());
        let row = super::widgets::ListRow::new(&entry.name).selected(selected).indent(depth as f32 * INDENT).sense(Sense::click_and_drag());
        let open = self.expanded.contains(&entry.path);
        let response = match entry.kind {
            None => row.fold(open).show(ui),
            Some(kind) => {
                let (badge, color) = kind.badge();
                row.badge(badge, color).show(ui)
            }
        };
        let rect = response.rect;
        match entry.kind {
            None => {
                if response.clicked() {
                    if open {
                        self.expanded.remove(&entry.path);
                    } else {
                        self.expanded.insert(entry.path.clone());
                        self.listings.remove(&entry.path);
                    }
                }
                self.folder_drop(ui, &response, rect, &entry.path, actions);
            }
            Some(kind) => {
                let (_, color) = kind.badge();
                if response.clicked() {
                    self.selected = Some(entry.path.clone());
                    actions.push(Action::Preview(entry.path.clone()));
                }
                if response.double_clicked() {
                    actions.push(Action::Insert(entry.path.clone()));
                }
                response.dnd_set_drag_payload(FileDrag(entry.path.clone()));
                if response.dragged()
                    && let Some(pos) = ui.ctx().pointer_latest_pos()
                {
                    let layer = ui.ctx().layer_painter(LayerId::new(Order::Tooltip, Id::new("browser_drag")));
                    let label = Rect::from_min_size(pos + vec2(14.0, 8.0), vec2(8.0 + entry.name.len() as f32 * 6.5, 20.0));
                    layer.rect_filled(label, 0.0, theme::header());
                    layer.rect_stroke(label, 0.0, Stroke::new(1.0_f32, color), StrokeKind::Inside);
                    layer.text(label.left_center() + vec2(5.0, 0.0), Align2::LEFT_CENTER, &entry.name, FontId::proportional(11.5), theme::text());
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                }
                if let Some(parent) = entry.path.parent() {
                    self.folder_drop(ui, &response, rect, parent, actions);
                }
            }
        }
        response.on_hover_text(entry.path.display().to_string());
    }

    fn tree(&mut self, ui: &mut Ui, dir: &Path, depth: usize, needle: &str, actions: &mut Vec<Action>) {
        for entry in self.entries(dir) {
            if entry.kind.is_some() && !needle.is_empty() && !entry.name.to_lowercase().contains(needle) {
                continue;
            }
            self.row(ui, &entry, depth, actions);
            if entry.kind.is_none() && self.expanded.contains(&entry.path) && depth < 12 {
                self.tree(ui, &entry.path, depth + 1, needle, actions);
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui, session: &mut Session) -> Vec<Action> {
        let mut actions = Vec::new();
        super::widgets::table(ui, |table| {
            table.title("Browser", "", |ui| {
                if super::widgets::segment(ui, false, "⟳").on_hover_text("Refresh").clicked() {
                    self.refresh(None);
                }
                if super::widgets::segment(ui, false, "⚙").on_hover_text("Browser folders").clicked() {
                    session.show_settings = true;
                }
            });
            table.line(|ui| super::widgets::text_field(ui, &mut self.filter, "Filter files"));
        });
        let needle = self.filter.to_lowercase();
        super::widgets::join_above(ui);
        egui::ScrollArea::vertical()
            .id_salt("browser")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let folders = crate::config::settings().browser_folders;
                if folders.is_empty() {
                    super::widgets::table(ui, |table| {
                        table.line(|ui| super::widgets::note_cell(ui, "No folders yet. Add some in Settings.", 0.0));
                    });
                }
                for root in &folders {
                    let entry = Entry {
                        path: root.clone(),
                        name: root.file_name().map_or(root.display().to_string(), |n| n.to_string_lossy().into_owned()),
                        kind: None,
                    };
                    if !root.is_dir() {
                        super::widgets::table(ui, |table| {
                            table.line(|ui| super::widgets::warning_cell(ui, format!("{} (missing)", root.display()), 0.0));
                        });
                        continue;
                    }
                    self.row(ui, &entry, 0, &mut actions);
                    if self.expanded.contains(root) {
                        self.tree(ui, root, 1, &needle, &mut actions);
                    }
                }
            });
        if let Some(path) = session.preview_file.as_ref().map(|p: &FilePreview| p.path.clone())
            && self.selected.is_none()
        {
            self.selected = Some(path);
        }
        actions
    }
}
