use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, OnceLock};

use crate::file::xml::Element;

#[derive(Default)]
struct Registry {
    by_id: HashMap<String, PathBuf>,
    by_path: HashMap<PathBuf, String>,
    loaded: bool,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(Default::default)
}

pub fn store_dir() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("mms-media-test-{}", std::process::id())));
    }
    if let Some(dir) = std::env::var_os("MMS_MEDIA_STORE") {
        return Some(PathBuf::from(dir));
    }
    Some(crate::platform::data_dir()?.join("media"))
}

fn index_path() -> Option<PathBuf> {
    store_dir().map(|d| d.join("index.xml"))
}

fn ensure_loaded(reg: &mut Registry) {
    if reg.loaded {
        return;
    }
    reg.loaded = true;
    let Some(text) = index_path().and_then(|p| std::fs::read_to_string(p).ok()) else { return };
    let Ok(root) = Element::from_xml(&text) else { return };
    for file in root.all("file") {
        if let (Some(id), Some(path)) = (file.get("id"), file.get("path")) {
            reg.by_id.insert(id.to_string(), PathBuf::from(path));
            reg.by_path.insert(PathBuf::from(path), id.to_string());
        }
    }
}

fn save(reg: &Registry) {
    let Some(path) = index_path() else { return };
    let mut entries: Vec<_> = reg.by_id.iter().collect();
    entries.sort();
    let root = Element::new("media").children(entries.into_iter().map(|(id, p)| Element::new("file").attr("id", id).attr("path", p.display())));
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("xml.tmp");
    if std::fs::write(&tmp, root.to_xml()).is_ok() {
        let _ = std::fs::rename(tmp, path);
    }
}

fn fresh_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    h.write_u32(std::process::id());
    let a = h.finish();
    h.write_u64(a);
    format!("{:016x}{:016x}", a, h.finish())
}

/// An id for the file at `path` made from what is in it, so every copy of it has the same; none for
/// one that can't be read. A file is gone through again only once it has changed.
pub fn content_id(path: &Path) -> Option<String> {
    type Seen = HashMap<PathBuf, ((std::time::SystemTime, u64), String)>;
    static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(Default::default);
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    let stamp = (meta.modified().ok()?, meta.len());
    if let Some((_, id)) = SEEN.lock().unwrap().get(path).filter(|(seen, _)| *seen == stamp) {
        return Some(id.clone());
    }
    // FNV-1a over 128 bits.
    let hash = std::fs::read(path).ok()?.iter().fold(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128, |h, byte| (h ^ *byte as u128).wrapping_mul(0x0100_0000_0000_0000_0000_013b));
    let id = format!("{hash:032x}");
    SEEN.lock().unwrap().insert(path.to_path_buf(), (stamp, id.clone()));
    Some(id)
}

pub fn id_for(path: &Path) -> String {
    ids_for([path]).remove(0)
}

/// The ids of all of `paths`, the index written once for them together: of a set of samples it is
/// written a thousand times over one by one.
pub fn ids_for<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Vec<String> {
    let mut reg = registry().lock().unwrap();
    ensure_loaded(&mut reg);
    let mut new = false;
    let ids = paths
        .into_iter()
        .map(|path| {
            if let Some(id) = reg.by_path.get(path) {
                return id.clone();
            }
            new = true;
            let id = fresh_id();
            reg.by_id.insert(id.clone(), path.to_path_buf());
            reg.by_path.insert(path.to_path_buf(), id.clone());
            id
        })
        .collect();
    if new {
        save(&reg);
    }
    ids
}

pub fn resolve(id: &str) -> Option<PathBuf> {
    let mut reg = registry().lock().unwrap();
    ensure_loaded(&mut reg);
    reg.by_id.get(id).filter(|p| p.is_file()).cloned()
}

pub fn known(id: &str) -> Option<PathBuf> {
    let mut reg = registry().lock().unwrap();
    ensure_loaded(&mut reg);
    reg.by_id.get(id).cloned()
}

pub fn adopt(id: &str, path: &Path) {
    let mut reg = registry().lock().unwrap();
    ensure_loaded(&mut reg);
    if let Some(old) = reg.by_id.insert(id.to_string(), path.to_path_buf()) {
        reg.by_path.remove(&old);
    }
    reg.by_path.insert(path.to_path_buf(), id.to_string());
    save(&reg);
}

/// Where in the store a file `name` that came from elsewhere goes as the media `id`; none for an id
/// that isn't letters and digits, which could name another folder.
pub fn extract_target(id: &str, name: &str) -> Option<PathBuf> {
    if id.is_empty() || id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    // As it can be called on every system, its start and its extension kept where it is too long.
    let clean: String = name.chars().map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c }).collect();
    let clean = clean.trim_matches([' ', '.']);
    let (stem, extension) = clean.rsplit_once('.').map_or((clean, String::new()), |(stem, e)| (stem, format!(".{}", e.chars().take(16).collect::<String>())));
    let stem: String = stem.chars().take(60).collect();
    Some(store_dir()?.join(id).join(if stem.is_empty() { format!("media{extension}") } else { stem + &extension }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_from_elsewhere_stays_in_its_folder() {
        let store = store_dir().unwrap();
        let name = |name: &str| extract_target("abc123", name).unwrap();
        assert_eq!(name("Kick 01.wav"), store.join("abc123").join("Kick 01.wav"));
        for odd in ["../../evil.sh", "/etc/passwd", "..", "C:\\x\\y.wav", "", ".", "a\0b.wav", &"long".repeat(100)] {
            let path = name(odd);
            assert_eq!(path.parent(), Some(store.join("abc123").as_path()), "{odd}");
            assert!(path.file_name().is_some_and(|n| !n.to_string_lossy().starts_with('.') && n.len() < 100), "{path:?}");
        }
        assert!(["", "../up", "a/b", "a b"].iter().all(|id| extract_target(id, "x.wav").is_none()));
    }
}
