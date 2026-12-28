//! What was found out about files, kept from one start of mms to the next, so that each is taken in
//! once: one file in the cache folder, which can be deleted at any time.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use super::Nature;

/// To be raised when what is kept of a file, or how it is come by, changes: what an earlier mms kept is
/// found out again then.
const EDITION: u32 = 1;

/// What tells a file from the one that was at its path before: its length and when it was written.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Stamp {
    length: u64,
    written: u64,
}

impl Stamp {
    pub fn of(path: &Path) -> Option<Stamp> {
        let about = std::fs::metadata(path).ok()?;
        let written = about.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |t| t.as_nanos() as u64);
        Some(Stamp { length: about.len(), written })
    }
}

/// Every file that was taken in by its path, with those that couldn't be: they aren't tried again
/// until they change.
pub type Store = HashMap<PathBuf, (Stamp, Result<Nature, String>)>;

pub fn load(path: &Path) -> Store {
    let read = std::fs::read(path).ok().and_then(|bytes| {
        let (edition, rest) = bytes.split_at_checked(4)?;
        (edition == EDITION.to_le_bytes()).then(|| bincode::deserialize(rest).ok())?
    });
    read.unwrap_or_default()
}

pub fn save(path: &Path, store: &Store) -> Result<(), String> {
    let mut bytes = EDITION.to_le_bytes().to_vec();
    bincode::serialize_into(&mut bytes, store).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // Never half of it, not even with two mms at work.
    let whole = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&whole, bytes).and_then(|()| std::fs::rename(&whole, path)).map_err(|e| e.to_string())
}
