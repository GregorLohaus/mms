use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Id, LayerId, Order, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, pos2, vec2,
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
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), theme::ROW_H), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let selected = self.selected.as_deref() == Some(entry.path.as_path());
        if selected {
            painter.rect_filled(rect, 0.0, theme::selection());
            painter.rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0.0, theme::accent());
        } else if response.hovered() {
            painter.rect_filled(rect, 0.0, theme::hover().gamma_multiply(0.6));
        }
        painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, theme::separator()));
        let x = rect.left() + 9.0 + depth as f32 * INDENT;
        let y = rect.center().y;
        match entry.kind {
            None => {
                let open = self.expanded.contains(&entry.path);
                let c = pos2(x + 4.0, y);
                let points = if open {
                    vec![c + vec2(-4.0, -2.0), c + vec2(4.0, -2.0), c + vec2(0.0, 3.0)]
                } else {
                    vec![c + vec2(-2.0, -4.0), c + vec2(3.0, 0.0), c + vec2(-2.0, 4.0)]
                };
                painter.add(egui::Shape::convex_polygon(points, theme::text_dim(), Stroke::NONE));
                painter.text(pos2(x + 14.0, y), Align2::LEFT_CENTER, &entry.name, FontId::proportional(12.0), theme::text());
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
                let (badge, color) = kind.badge();
                painter.text(pos2(x + 2.0, y), Align2::LEFT_CENTER, badge, FontId::monospace(9.0), color);
                painter.text(pos2(x + 30.0, y), Align2::LEFT_CENTER, &entry.name, FontId::proportional(12.0), theme::text());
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
        super::widgets::form(ui, |form| {
            form.line(|ui| {
                let title = RichText::new("BROWSER").small().color(theme::text_dim());
                super::widgets::line_with_buttons(ui, title, |ui| {
                    if super::widgets::segment(ui, false, "⟳").on_hover_text("Refresh").clicked() {
                        self.refresh(None);
                    }
                    if super::widgets::segment(ui, false, "⚙").on_hover_text("Browser folders").clicked() {
                        session.show_settings = true;
                    }
                });
            });
            form.line(|ui| super::widgets::fill(ui, egui::TextEdit::singleline(&mut self.filter).hint_text("Filter files")));
        });
        let needle = self.filter.to_lowercase();
        egui::ScrollArea::vertical()
            .id_salt("browser")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let folders = crate::config::settings().browser_folders;
                if folders.is_empty() {
                    super::widgets::form(ui, |form| {
                        form.line(|ui| super::widgets::text_cell(ui, RichText::new("No folders yet. Add some in Settings.").color(theme::text_dim()), 0.0));
                    });
                }
                for root in &folders {
                    let entry = Entry {
                        path: root.clone(),
                        name: root.file_name().map_or(root.display().to_string(), |n| n.to_string_lossy().into_owned()),
                        kind: None,
                    };
                    if !root.is_dir() {
                        super::widgets::form(ui, |form| {
                            form.line(|ui| super::widgets::text_cell(ui, RichText::new(format!("{} (missing)", root.display())).color(theme::arm()), 0.0));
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
