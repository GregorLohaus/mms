//! The app's configuration, shared by every project: one `config.toml` in the config directory.
//!
//! ```toml
//! theme = "Midnight"          # a built-in theme or one from themes/
//! waveforms = "spectrum"
//! layout = "Arrange"          # the layout in use, one of layouts/*.toml
//! layouts = ["Arrange", "Mix", "Video"]   # their order
//!
//! [settings]
//! browser_folders = ["/Users/me/Music"]
//! preview_autoplay = true
//! # ...
//!
//! [keys]
//! play = ["ctrl+P"]          # only shortcuts changed from the defaults, by action id
//! ```
//!
//! Each part of the app reads its keys with `read` and writes them back with `write`, which keeps
//! everything else in the file. The older separate files (`appearance.toml`, `keys.xml`,
//! `layouts.toml`, `config.xml`) are folded into it the first time it is missing.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use serde::{Deserialize, Serialize};

use crate::file::xml::Element;
use crate::model::AudioExport;

/// The `[settings]` table.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Folders the browser shows.
    pub browser_folders: Vec<PathBuf>,
    /// Play a file when it is selected in the browser.
    pub preview_autoplay: bool,
    /// How loud the browser plays files, in dB.
    pub preview_volume: f32,
    /// Detect tempo and warp audio to the grid when importing.
    pub auto_warp: bool,
    /// The format audio clips are exported in.
    pub audio_export: AudioExport,
    /// Video quality as an x264 CRF: lower is better and bigger.
    pub video_quality: u32,
    /// Folders searched for plugins besides the system ones.
    pub plugin_folders: Vec<PathBuf>,
    /// Show shortcut hints along the bottom of panels.
    pub shortcut_hints: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            browser_folders: crate::model::default_roots(),
            preview_autoplay: true,
            preview_volume: -6.0,
            auto_warp: true,
            audio_export: AudioExport::Wav,
            video_quality: 20,
            plugin_folders: Vec::new(),
            shortcut_hints: true,
        }
    }
}

pub fn dir() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    crate::platform::config_dir()
}

fn path() -> Option<PathBuf> {
    Some(dir()?.join("config.toml"))
}

/// Serialises reads and writes of the file, so one part's write can't drop another's.
static FILE: Mutex<()> = Mutex::new(());

fn load(path: &Path) -> toml::Table {
    std::fs::read_to_string(path).ok().and_then(|t| t.parse().ok()).unwrap_or_default()
}

/// The whole configuration, made from the older files the first time there is none.
pub fn read() -> toml::Table {
    let Some(path) = path() else { return toml::Table::new() };
    let _guard = FILE.lock().unwrap_or_else(|e| e.into_inner());
    if !path.exists()
        && let Some(table) = path.parent().and_then(migrate)
    {
        save(&path, &table);
    }
    load(&path)
}

/// Changes the configuration and writes it out, keeping whatever `edit` leaves alone.
pub fn write(edit: impl FnOnce(&mut toml::Table)) {
    let Some(path) = path() else { return };
    let _guard = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let mut table = load(&path);
    let before = table.clone();
    edit(&mut table);
    if table != before || !path.exists() {
        save(&path, &table);
    }
}

fn save(path: &Path, table: &toml::Table) {
    let Ok(text) = toml::to_string(table) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("toml.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(tmp, path);
    }
}

static SETTINGS: RwLock<Option<Settings>> = RwLock::new(None);

/// The `[settings]` table, read once.
pub fn settings() -> Settings {
    if let Some(s) = SETTINGS.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return s.clone();
    }
    let s: Settings = read().get("settings").cloned().and_then(|v| v.try_into().ok()).unwrap_or_default();
    *SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = Some(s.clone());
    s
}

/// Changes the settings and saves them when that changed anything.
pub fn edit_settings(edit: impl FnOnce(&mut Settings)) {
    let mut s = settings();
    let before = s.clone();
    edit(&mut s);
    if s != before {
        set_settings(s);
    }
}

pub fn set_settings(s: Settings) {
    if let Ok(value) = toml::Value::try_from(&s) {
        write(|t| {
            t.insert("settings".into(), value);
        });
    }
    *SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = Some(s);
}

/// Builds the configuration from the files that came before it, removing them once read. None
/// when there were none.
fn migrate(dir: &Path) -> Option<toml::Table> {
    let old = |name: &str| dir.join(name);
    let names = ["appearance.toml", "keys.xml", "layouts.toml", "config.xml"];
    if !names.iter().any(|n| old(n).exists()) {
        return None;
    }
    let mut table = toml::Table::new();
    let mut settings = Settings::default();
    if let Ok(t) = std::fs::read_to_string(old("appearance.toml")).map(|t| load_str(&t)) {
        for key in ["theme", "waveforms"] {
            if let Some(v) = t.get(key) {
                table.insert(key.into(), v.clone());
            }
        }
    }
    if let Some(root) = std::fs::read_to_string(old("keys.xml")).ok().and_then(|t| Element::from_xml(&t).ok()) {
        settings.shortcut_hints = root.get("hints") != Some("false");
        let mut keys = toml::Table::new();
        for bind in root.all("bind") {
            let Some(action) = bind.get("action") else { continue };
            let combos: Vec<toml::Value> = bind.all("key").filter_map(|k| k.get("combo")).map(|c| toml::Value::String(c.into())).collect();
            keys.insert(action.into(), toml::Value::Array(combos));
        }
        if !keys.is_empty() {
            table.insert("keys".into(), toml::Value::Table(keys));
        }
    }
    if let Some(root) = std::fs::read_to_string(old("config.xml")).ok().and_then(|t| Element::from_xml(&t).ok()) {
        settings.plugin_folders = root.all("pluginFolder").filter_map(|e| e.get("path")).map(PathBuf::from).collect();
    }
    if let Ok(text) = std::fs::read_to_string(old("layouts.toml")) {
        crate::ui::layout::migrate(&text, dir, &mut table);
    }
    if let Ok(value) = toml::Value::try_from(&settings) {
        table.insert("settings".into(), value);
    }
    for name in names {
        let _ = std::fs::remove_file(old(name));
    }
    Some(table)
}

fn load_str(text: &str) -> toml::Table {
    text.parse().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_through_toml_and_fill_in_missing_keys() {
        let s = Settings { preview_volume: -12.0, audio_export: AudioExport::Flac, plugin_folders: vec!["/x/plugins".into()], shortcut_hints: false, ..Settings::default() };
        let text = toml::to_string(&s).unwrap();
        assert!(text.contains("audio_export = \"flac\""), "{text}");
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(back, s);
        let partial: Settings = toml::from_str("preview_autoplay = false").unwrap();
        assert!(!partial.preview_autoplay);
        assert_eq!(partial.video_quality, Settings::default().video_quality);
    }

    #[test]
    fn the_old_files_fold_into_one() {
        let dir = std::env::temp_dir().join(format!("mms-config-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("appearance.toml"), "theme = \"Ember\"\nwaveforms = \"spectrum\"\n").unwrap();
        std::fs::write(dir.join("keys.xml"), r#"<keys hints="false"><bind action="transport.play"><key combo="ctrl+p"/></bind></keys>"#).unwrap();
        std::fs::write(dir.join("config.xml"), r#"<config><pluginFolder path="/opt/plugins"/></config>"#).unwrap();
        let layouts = crate::ui::layout::Layouts::default();
        let mut file = toml::Table::new();
        file.insert("current".into(), toml::Value::Integer(1));
        file.insert("layouts".into(), toml::Value::try_from(&layouts.list).unwrap());
        std::fs::write(dir.join("layouts.toml"), toml::to_string(&file).unwrap()).unwrap();

        let table = migrate(&dir).unwrap();
        assert_eq!(table["theme"].as_str(), Some("Ember"));
        assert_eq!(table["keys"]["transport.play"].as_array().unwrap()[0].as_str(), Some("ctrl+p"));
        let settings: Settings = table["settings"].clone().try_into().unwrap();
        assert!(!settings.shortcut_hints);
        assert_eq!(settings.plugin_folders, vec![PathBuf::from("/opt/plugins")]);
        assert_eq!(table["layout"].as_str(), Some(layouts.list[1].name.as_str()));
        assert_eq!(table["layouts"].as_array().unwrap().len(), layouts.list.len());
        assert!(dir.join("layouts").join(crate::ui::layout::file_name(&layouts.list[0].name)).exists());
        for gone in ["appearance.toml", "keys.xml", "layouts.toml", "config.xml"] {
            assert!(!dir.join(gone).exists(), "{gone} is folded in and removed");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
