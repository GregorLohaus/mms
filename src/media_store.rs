use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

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
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("mms").join("media"))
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

pub fn id_for(path: &Path) -> String {
    let mut reg = registry().lock().unwrap();
    ensure_loaded(&mut reg);
    if let Some(id) = reg.by_path.get(path) {
        return id.clone();
    }
    let id = fresh_id();
    reg.by_id.insert(id.clone(), path.to_path_buf());
    reg.by_path.insert(path.to_path_buf(), id.clone());
    save(&reg);
    id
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

pub fn extract_target(id: &str, name: &str) -> Option<PathBuf> {
    let clean: String = name.chars().map(|c| if c == '/' || c == '\0' { '_' } else { c }).collect();
    Some(store_dir()?.join(id).join(if clean.is_empty() { "media".into() } else { clean }))
}
