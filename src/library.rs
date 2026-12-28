//! The files there are to make music with, in the browser's folders: which of them mms takes, as the
//! browser lists them and the Nebula shows them.

use std::path::{Path, PathBuf};

use crate::model::ClipKind;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileKind {
    Audio,
    Video,
    Midi,
    /// An SFZ instrument, which a Sampler takes.
    Sfz,
}

impl FileKind {
    pub fn of(path: &Path) -> Option<FileKind> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        if ClipKind::Midi.extensions().contains(&ext.as_str()) {
            return Some(FileKind::Midi);
        }
        if ext == "sfz" {
            return Some(FileKind::Sfz);
        }
        match ClipKind::from_path(path)? {
            ClipKind::Audio => Some(FileKind::Audio),
            ClipKind::Video => Some(FileKind::Video),
            ClipKind::Midi => Some(FileKind::Midi),
            ClipKind::Animation => None,
        }
    }
}

/// A folder, or a file of a kind mms takes.
#[derive(Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    /// None for a folder.
    pub kind: Option<FileKind>,
}

impl Entry {
    pub fn folder(path: &Path) -> Entry {
        Entry { path: path.to_path_buf(), name: name(path), kind: None }
    }

    /// Whether `needle`, in lower case, is in its name.
    pub fn has(&self, needle: &str) -> bool {
        needle.is_empty() || self.name.to_lowercase().contains(needle)
    }
}

fn name(path: &Path) -> String {
    path.file_name().map_or(path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// What is in a folder: its folders, then its files, by name, without what is hidden.
pub fn list(dir: &Path) -> Vec<Entry> {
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
        } else if let Some(kind) = FileKind::of(&path) {
            files.push(Entry { path, name, kind: Some(kind) });
        }
    }
    let key = |e: &Entry| e.name.to_lowercase();
    dirs.sort_by_key(key);
    files.sort_by_key(key);
    dirs.extend(files);
    dirs
}

/// How deep folders are looked into: links may lead round in a circle.
pub const DEEPEST: usize = 12;

/// Every file under `roots`, each once, by its path.
pub fn files(roots: &[PathBuf]) -> Vec<Entry> {
    let mut dirs: Vec<(PathBuf, usize)> = roots.iter().map(|r| (r.clone(), 0)).collect();
    let mut found = Vec::new();
    while let Some((dir, depth)) = dirs.pop() {
        for entry in list(&dir) {
            match entry.kind {
                None if depth < DEEPEST => dirs.push((entry.path, depth + 1)),
                None => {}
                Some(_) => found.push(entry),
            }
        }
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found.dedup_by(|a, b| a.path == b.path);
    found
}
