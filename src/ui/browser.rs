use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use eframe::egui::{Color32, Response, Sense, Ui};

use super::widgets::{self, List, ListRow, Table};
use super::theme;
use crate::model::ClipKind;
use crate::session::{ClipDrag, FileDrag, FilePreview, FolderDrag, Session};

const INDENT: f32 = 14.0;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Audio,
    Video,
    Midi,
    /// An SFZ instrument, which a Sampler takes.
    Sfz,
}

impl Kind {
    fn of(path: &Path) -> Option<Kind> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        if ClipKind::Midi.extensions().contains(&ext.as_str()) {
            return Some(Kind::Midi);
        }
        if ext == "sfz" {
            return Some(Kind::Sfz);
        }
        match ClipKind::from_path(path)? {
            ClipKind::Audio => Some(Kind::Audio),
            ClipKind::Video => Some(Kind::Video),
            ClipKind::Midi => Some(Kind::Midi),
            ClipKind::Animation => None,
        }
    }

    fn badge(self) -> (&'static str, Color32) {
        let kind = match self {
            Kind::Audio => ClipKind::Audio,
            Kind::Video => ClipKind::Video,
            Kind::Midi => ClipKind::Midi,
            Kind::Sfz => return ("SFZ", theme::accent()),
        };
        (kind.badge(), kind.default_color())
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

    /// Takes clips dropped on `response`, to be written into `dir`.
    fn folder_drop(response: &Response, dir: &Path, actions: &mut Vec<Action>) {
        if let Some(clips) = widgets::dropped::<ClipDrag>(response, theme::accent()) {
            actions.push(Action::Export(clips.0.clone(), dir.to_path_buf()));
        }
    }

    fn row(&mut self, table: &mut Table<'_>, entry: &Entry, depth: usize, actions: &mut Vec<Action>) {
        let selected = self.selected.as_deref() == Some(entry.path.as_path());
        let row = ListRow::new(&entry.name).selected(selected).indent(depth as f32 * INDENT).sense(Sense::click_and_drag());
        let open = self.expanded.contains(&entry.path);
        let response = match entry.kind {
            None => row.fold(open).show(table),
            Some(kind) => {
                let (badge, color) = kind.badge();
                row.badge(badge, color).show(table)
            }
        };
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
                response.dnd_set_drag_payload(FolderDrag(entry.path.clone()));
                if response.dragged() {
                    widgets::drag_label(&response.ctx, &entry.name, theme::text_dim());
                }
                Self::folder_drop(&response, &entry.path, actions);
            }
            Some(kind) => {
                let (_, color) = kind.badge();
                if response.clicked() {
                    self.selected = Some(entry.path.clone());
                    if kind != Kind::Sfz {
                        actions.push(Action::Preview(entry.path.clone()));
                    }
                }
                if response.double_clicked() && kind != Kind::Sfz {
                    actions.push(Action::Insert(entry.path.clone()));
                }
                response.dnd_set_drag_payload(FileDrag(entry.path.clone()));
                if response.dragged() {
                    widgets::drag_label(&response.ctx, &entry.name, color);
                }
                if let Some(parent) = entry.path.parent() {
                    Self::folder_drop(&response, parent, actions);
                }
            }
        }
        response.on_hover_text(entry.path.display().to_string());
    }

    fn tree(&mut self, table: &mut Table<'_>, dir: &Path, depth: usize, needle: &str, actions: &mut Vec<Action>) {
        for entry in self.entries(dir) {
            if entry.kind.is_some() && !needle.is_empty() && !entry.name.to_lowercase().contains(needle) {
                continue;
            }
            self.row(table, &entry, depth, actions);
            if entry.kind.is_none() && self.expanded.contains(&entry.path) && depth < 12 {
                self.tree(table, &entry.path, depth + 1, needle, actions);
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui, session: &mut Session) -> Vec<Action> {
        let mut actions = Vec::new();
        widgets::table(ui, |table| {
            table.title_with("Browser", "", |ui| {
                if widgets::segment(ui, false, "⟳").on_hover_text("Refresh").clicked() {
                    self.refresh(None);
                }
                if widgets::segment(ui, false, "⚙").on_hover_text("Browser folders").clicked() {
                    session.show_settings = true;
                }
            });
            table.line(|ui| widgets::text_field(ui, &mut self.filter, "Filter files"));
            let needle = self.filter.to_lowercase();
            List::new("browser").show(table, |table| {
                let folders = crate::config::settings().browser_folders;
                if folders.is_empty() {
                    table.note("No folders yet. Add some in Settings.");
                }
                for root in &folders {
                    let entry = Entry {
                        path: root.clone(),
                        name: root.file_name().map_or(root.display().to_string(), |n| n.to_string_lossy().into_owned()),
                        kind: None,
                    };
                    if !root.is_dir() {
                        table.warning(format!("{} (missing)", root.display()));
                        continue;
                    }
                    self.row(table, &entry, 0, &mut actions);
                    if self.expanded.contains(root) {
                        self.tree(table, root, 1, &needle, &mut actions);
                    }
                }
            });
        });
        if let Some(path) = session.preview_file.as_ref().map(|p: &FilePreview| p.path.clone())
            && self.selected.is_none()
        {
            self.selected = Some(path);
        }
        actions
    }
}
