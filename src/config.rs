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
//! everything else in the file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use serde::{Deserialize, Serialize};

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
    /// Find the tempo of audio and video files when importing and stretch them to the song's.
    pub auto_stretch: bool,
    /// The format audio clips are exported in.
    pub audio_export: AudioExport,
    /// Video quality as an x264 CRF: lower is better and bigger.
    pub video_quality: u32,
    /// Folders searched for plugins besides the system ones.
    pub plugin_folders: Vec<PathBuf>,
    /// Show shortcut hints along the bottom of panels.
    pub shortcut_hints: bool,
    /// The parts of the top bar left out, by key (see `ui::transport::BarItem`).
    pub hidden_bar_items: Vec<String>,
    /// The sections of the Meters panel left out, by key (see `ui::meters::Section`).
    pub hidden_meter_sections: Vec<String>,
    /// How wide those are that were resized, in points, with the panel lying along the window, and how
    /// tall with it standing at a side, by key. The graphs share what the others leave in proportion.
    pub meter_section_widths: BTreeMap<String, f32>,
    pub meter_section_heights: BTreeMap<String, f32>,
    /// How many seconds a spectrogram spans, and the levels in dB its colours go from and to.
    pub spectrogram_seconds: f32,
    pub spectrogram_floor: f32,
    pub spectrogram_ceiling: f32,
    /// The plugins that run in a process of their own, by format and id ("clap:com.example.synth").
    pub isolated_plugins: Vec<String>,
    /// How the device panel shows built-in devices' parameters.
    pub device_params: DeviceParams,
    /// What the list a device is added from is sorted by.
    pub device_sort: DeviceSort,
    /// How opaque clips' bodies are in the arranger, 0 to 1: below 1 the grid shows through.
    pub clip_opacity: f64,
    /// How much faster than the output built-in devices may run what they shape while playing.
    pub oversampling: Oversampling,
    /// The same when rendering, bouncing and exporting, where time matters less than while playing.
    pub render_oversampling: Oversampling,
    /// On how many threads the tracks play and render: 0 for as many as the computer runs at once.
    pub audio_threads: u32,
    /// What others see one as when editing a project together; empty for the name one is logged in
    /// with on this computer.
    pub name: String,
    /// The address of a relay of one's own (iroh-relay), for when two computers can't reach one
    /// another directly; empty for the public ones.
    pub relay: String,
    /// The input device tracks record and monitor, by name; none for the output device's own
    /// inputs when it has them, else the system's default input.
    pub audio_input: Option<String>,
    /// What is played on: the driver (a host's name, as "ASIO") and its output device, none for the system's
    /// own, and how many samples are asked for at a time, none for as many as the driver likes.
    pub audio_host: Option<String>,
    pub audio_output: Option<String>,
    pub audio_buffer: Option<u32>,
    pub agents: Agents,
}

/// How coding agents reach mms (see `mcp::server`), in a table of its own.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Agents {
    pub on: bool,
    /// The port agents were told, once there is one.
    pub port: Option<u16>,
    /// What only those who were given the address know, so that no one else on this computer can
    /// work mms.
    pub key: String,
    /// The port is another than agents were told, and hasn't been copied or used since.
    pub moved: bool,
    /// The one the settings show the command for.
    pub shown: crate::mcp::agents::Agent,
}

impl Default for Agents {
    fn default() -> Self {
        Self { on: true, port: None, key: String::new(), moved: false, shown: Default::default() }
    }
}

/// How many times faster than the output built-in devices may run what they shape (a synth's
/// voices, a waveshaper), so what the shaping adds above what the output can hold is filtered away
/// rather than folding back into what is heard. More is cleaner and costs more.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Oversampling {
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "2x")]
    Two,
    #[default]
    #[serde(rename = "4x")]
    Four,
}

impl Oversampling {
    pub const ALL: [Self; 3] = [Self::Off, Self::Two, Self::Four];

    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Two => "2x",
            Self::Four => "4x",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Two => "2×",
            Self::Four => "4×",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|o| o.key() == key)
    }

    /// The most times faster than the output a device may run.
    pub fn factor(self) -> usize {
        match self {
            Self::Off => 1,
            Self::Two => 2,
            Self::Four => 4,
        }
    }
}

/// What the list a device is added from is sorted by, within each kind of device.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceSort {
    #[default]
    Name,
    /// Who makes them, then the name.
    Maker,
    /// The plugins' format, then the name.
    Format,
}

impl DeviceSort {
    pub const ALL: [Self; 3] = [Self::Name, Self::Maker, Self::Format];

    pub fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Maker => "maker",
            Self::Format => "format",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Maker => "Maker",
            Self::Format => "Format",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }
}

/// How the device panel shows built-in devices' parameters. Plugins always get bars.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceParams {
    /// A scrollable list of bars, as plugins have.
    #[default]
    Bars,
    /// Knobs, scrolling when they don't fit.
    Knobs,
}

impl DeviceParams {
    pub const ALL: [Self; 2] = [Self::Bars, Self::Knobs];

    pub fn key(self) -> &'static str {
        match self {
            Self::Bars => "bars",
            Self::Knobs => "knobs",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Bars => "Bars",
            Self::Knobs => "Knobs",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            browser_folders: crate::model::default_roots(),
            preview_autoplay: true,
            preview_volume: -6.0,
            auto_stretch: true,
            audio_export: AudioExport::Wav,
            video_quality: 20,
            plugin_folders: Vec::new(),
            shortcut_hints: true,
            hidden_bar_items: Vec::new(),
            hidden_meter_sections: Vec::new(),
            meter_section_widths: BTreeMap::new(),
            meter_section_heights: BTreeMap::new(),
            spectrogram_seconds: 8.0,
            spectrogram_floor: -90.0,
            spectrogram_ceiling: 0.0,
            isolated_plugins: Vec::new(),
            device_params: DeviceParams::Bars,
            device_sort: DeviceSort::Name,
            clip_opacity: 1.0,
            oversampling: Oversampling::Four,
            render_oversampling: Oversampling::Four,
            audio_threads: 0,
            name: String::new(),
            relay: String::new(),
            audio_input: None,
            audio_host: None,
            audio_output: None,
            audio_buffer: None,
            agents: Agents::default(),
        }
    }
}

impl Settings {
    /// What others see one as.
    pub fn person(&self) -> String {
        Some(self.name.trim()).filter(|n| !n.is_empty()).map_or_else(crate::platform::user, String::from)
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

/// The whole configuration.
pub fn read() -> toml::Table {
    let Some(path) = path() else { return toml::Table::new() };
    let _guard = FILE.lock().unwrap_or_else(|e| e.into_inner());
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
    if write_private(&tmp, &text).is_ok() {
        let _ = std::fs::rename(tmp, path);
    }
}

/// Writes a file only this user can read: with the key in it anyone could work mms.
pub fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let file = options.mode(0o600).open(path)?;
        // One that was left there may have been anyone's to read.
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    std::io::Write::write_all(&mut options.open(path)?, text.as_bytes())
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
    // One after another, or of two at once the first would be lost.
    static EDITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _editing = EDITING.lock().unwrap_or_else(|e| e.into_inner());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_through_toml_and_fill_in_missing_keys() {
        let agents = Agents { port: Some(23456), key: "abc".into(), shown: crate::mcp::agents::Agent::OpenCode, ..Agents::default() };
        let s = Settings { agents, preview_volume: -12.0, audio_export: AudioExport::Flac, plugin_folders: vec!["/x/plugins".into()], shortcut_hints: false, render_oversampling: Oversampling::Two, ..Settings::default() };
        let text = toml::to_string(&s).unwrap();
        assert!(text.contains("audio_export = \"flac\""), "{text}");
        assert!(text.contains("render_oversampling = \"2x\""), "{text}");
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(back, s);
        let partial: Settings = toml::from_str("preview_autoplay = false").unwrap();
        assert!(!partial.preview_autoplay);
        assert!(partial.agents.on);
        assert_eq!(partial.video_quality, Settings::default().video_quality);
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("mms-config-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut table = toml::Table::new();
        for value in [1, 2] {
            table.insert("value".into(), value.into());
            save(&path, &table);
            assert_eq!(load(&path), table);
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
}
