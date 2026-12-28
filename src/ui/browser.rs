use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use eframe::egui::{Color32, Response, Sense, Ui};

use super::widgets::{self, List, ListRow, Table};
use super::theme;
use crate::library::{self, Entry, FileKind};
use crate::model::ClipKind;
use crate::session::{ClipDrag, FileDrag, FilePreview, FolderDrag, Session};

const INDENT: f32 = 14.0;
/// What there is to say where the settings have no folders.
pub const NO_FOLDERS: &str = "No folders yet. Add some in Settings.";

fn badge(kind: FileKind) -> (&'static str, Color32) {
    let kind = match kind {
        FileKind::Audio => ClipKind::Audio,
        FileKind::Video => ClipKind::Video,
        FileKind::Midi => ClipKind::Midi,
        FileKind::Sfz => return ("SFZ", theme::accent()),
    };
    (kind.badge(), kind.default_color())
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
    /// How often it was told that files changed.
    refreshed: u64,
}

impl Browser {
    pub fn refresh(&mut self, dir: Option<&Path>) {
        self.refreshed += 1;
        match dir {
            Some(d) => {
                self.listings.remove(d);
            }
            None => self.listings.clear(),
        }
    }

    /// Another number once files may have changed.
    pub fn refreshed(&self) -> u64 {
        self.refreshed
    }

    pub fn expand(&mut self, dir: &Path) {
        self.expanded.insert(dir.to_path_buf());
    }

    fn entries(&mut self, dir: &Path) -> Vec<Entry> {
        self.listings.entry(dir.to_path_buf()).or_insert_with(|| library::list(dir)).clone()
    }

    pub fn list(&mut self, dir: &Path) -> Vec<(PathBuf, bool)> {
        self.entries(dir).into_iter().map(|e| (e.path, e.kind.is_none())).collect()
    }

    /// Takes clips dropped on `response`, to be written into `dir`.
    fn folder_drop(response: &Response, dir: &Path, actions: &mut Vec<Action>) {
        if let Some(clips) = widgets::dropped::<ClipDrag>(response, theme::accent()) {
            actions.push(Action::Export(clips.clips.clone(), dir.to_path_buf()));
        }
    }

    /// What the pointer does with a file wherever it is shown, at `response`: clicked it is picked and
    /// previewed, clicked twice put into the song, dragged to where a file goes, and clips dropped on
    /// it are written beside it.
    pub fn file(&mut self, response: &Response, entry: &Entry, kind: FileKind, actions: &mut Vec<Action>) {
        if response.clicked() {
            self.pick(entry, kind, actions);
        }
        if response.double_clicked() && kind != FileKind::Sfz {
            actions.push(Action::Insert(entry.path.clone()));
        }
        response.dnd_set_drag_payload(FileDrag(entry.path.clone()));
        if response.dragged() {
            widgets::drag_label(&response.ctx, &entry.name, badge(kind).1);
        }
        if let Some(parent) = entry.path.parent() {
            Self::folder_drop(response, parent, actions);
        }
    }

    /// Picks a file, which plays as the settings say.
    pub fn pick(&mut self, entry: &Entry, kind: FileKind, actions: &mut Vec<Action>) {
        self.selected = Some(entry.path.clone());
        if kind != FileKind::Sfz {
            actions.push(Action::Preview(entry.path.clone()));
        }
    }

    fn row(&mut self, table: &mut Table<'_>, entry: &Entry, depth: usize, actions: &mut Vec<Action>) {
        let selected = self.selected.as_deref() == Some(entry.path.as_path());
        let row = ListRow::new(&entry.name).selected(selected).indent(depth as f32 * INDENT).sense(Sense::click_and_drag());
        let open = self.expanded.contains(&entry.path);
        let response = match entry.kind {
            None => row.fold(open).show(table),
            Some(kind) => {
                let (badge, color) = badge(kind);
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
            Some(kind) => self.file(&response, entry, kind, actions),
        }
        response.on_hover_text(entry.path.display().to_string());
    }

    fn tree(&mut self, table: &mut Table<'_>, dir: &Path, depth: usize, needle: &str, actions: &mut Vec<Action>) {
        for entry in self.entries(dir) {
            if entry.kind.is_some() && !entry.has(needle) {
                continue;
            }
            self.row(table, &entry, depth, actions);
            if entry.kind.is_none() && self.expanded.contains(&entry.path) && depth < library::DEEPEST {
                self.tree(table, &entry.path, depth + 1, needle, actions);
            }
        }
    }

    /// The buttons in the title of a panel that shows its folders' files.
    pub fn buttons(&mut self, ui: &mut Ui, session: &mut Session) {
        if widgets::segment(ui, false, "⟳").on_hover_text("Refresh").clicked() {
            self.refresh(None);
        }
        if widgets::segment(ui, false, "⚙").on_hover_text("Browser folders").clicked() {
            session.show_settings = true;
        }
    }

    pub fn show(&mut self, ui: &mut Ui, session: &mut Session) -> Vec<Action> {
        let mut actions = Vec::new();
        widgets::table(ui, |table| {
            table.title_with("Browser", "", |ui| self.buttons(ui, session));
            table.line(|ui| widgets::text_field(ui, &mut self.filter, "Filter files"));
            let needle = self.filter.to_lowercase();
            List::new("browser").show(table, |table| {
                let folders = crate::config::settings().browser_folders;
                if folders.is_empty() {
                    table.note(NO_FOLDERS);
                }
                for root in &folders {
                    let entry = Entry::folder(root);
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
