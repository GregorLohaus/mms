use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, UNIX_EPOCH};

use super::{PluginInfo, Waker};
use crate::file::xml::Element;
use crate::model::PluginFormat;

pub const SUBCOMMAND: &str = "--scan-plugin";
const TIMEOUT: Duration = Duration::from_secs(30);

fn env_paths(var: &str) -> Vec<PathBuf> {
    std::env::var_os(var)
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default()
}

/// The folders always searched for plugins that are in files; none for Audio Units, which the system
/// keeps a list of.
pub fn search_paths(format: PluginFormat) -> Vec<PathBuf> {
    let (var, dir) = match format {
        PluginFormat::Clap => ("CLAP_PATH", "CLAP"),
        PluginFormat::Vst3 => ("VST3_PATH", "VST3"),
        PluginFormat::Ofx => ("OFX_PLUGIN_PATH", "OFX"),
        PluginFormat::Au => return Vec::new(),
    };
    let mut paths = env_paths(var);
    paths.extend(system_paths(format, dir));
    paths
}

#[cfg(target_os = "windows")]
fn system_paths(format: PluginFormat, dir: &str) -> Vec<PathBuf> {
    let common = std::env::var_os("COMMONPROGRAMFILES").map_or_else(|| PathBuf::from(r"C:\Program Files\Common Files"), PathBuf::from);
    let local = std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Programs").join("Common"));
    match format {
        PluginFormat::Ofx => vec![common.join("OFX").join("Plugins")],
        _ => local.map(|l| l.join(dir)).into_iter().chain([common.join(dir)]).collect(),
    }
}

#[cfg(target_os = "macos")]
fn system_paths(format: PluginFormat, dir: &str) -> Vec<PathBuf> {
    let home = crate::sandbox::user_home();
    match format {
        PluginFormat::Ofx => vec![PathBuf::from("/Library/OFX/Plugins")],
        _ => home
            .map(|h| h.join("Library/Audio/Plug-Ins").join(dir))
            .into_iter()
            .chain([PathBuf::from("/Library/Audio/Plug-Ins").join(dir)])
            .collect(),
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn system_paths(format: PluginFormat, dir: &str) -> Vec<PathBuf> {
    let home = crate::platform::home();
    if format == PluginFormat::Ofx {
        let mut paths: Vec<PathBuf> = home.map(|h| h.join("OFX/Plugins")).into_iter().collect();
        paths.push(PathBuf::from("/usr/OFX/Plugins"));
        paths.push(PathBuf::from("/usr/local/OFX/Plugins"));
        return paths;
    }
    let dir = dir.to_lowercase();
    let mut paths: Vec<PathBuf> = home.map(|h| h.join(format!(".{dir}"))).into_iter().collect();
    paths.push(PathBuf::from(format!("/usr/lib/{dir}")));
    paths.push(PathBuf::from(format!("/usr/local/lib/{dir}")));
    paths
}

/// The plugin folders added in the settings, searched besides the system ones.
pub fn extra_paths() -> Vec<PathBuf> {
    crate::config::settings().plugin_folders
}

pub fn save_extra_paths(paths: &[PathBuf]) -> Result<(), String> {
    crate::config::edit_settings(|c| c.plugin_folders = paths.to_vec());
    Ok(())
}

/// Plugins and apps are bundles: folders that are one thing, whose insides are not searched.
const BUNDLES: [&str; 6] = ["clap", "vst3", "bundle", "component", "app", "aaxplugin"];

pub(super) fn extension(path: &Path) -> &str {
    path.extension().and_then(|e| e.to_str()).unwrap_or_default()
}

/// Everything under `dir` that is `wanted`, as far as `depth` folders down.
pub(super) fn collect(dir: &Path, wanted: &dyn Fn(&Path) -> bool, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if wanted(&path) {
            out.push(path);
        } else if path.is_dir() && depth > 0 && !BUNDLES.contains(&extension(&path)) {
            collect(&path, wanted, depth - 1, out);
        }
    }
}

pub fn bundles() -> Vec<(PluginFormat, PathBuf)> {
    let mut out = Vec::new();
    for format in [PluginFormat::Clap, PluginFormat::Vst3, PluginFormat::Ofx] {
        let mut found = Vec::new();
        let ext = if format == PluginFormat::Ofx { "bundle" } else { format.key() };
        for dir in search_paths(format).into_iter().chain(extra_paths()) {
            collect(&dir, &|p| extension(p) == ext, 3, &mut found);
        }
        found.sort();
        found.dedup();
        out.extend(found.into_iter().map(|p| (format, p)));
    }
    out
}

fn info_element(info: &PluginInfo) -> Element {
    Element::new("plugin")
        .attr("format", info.format.key())
        .attr("id", &info.id)
        .attr("name", &info.name)
        .attr("vendor", &info.vendor)
        .attr("path", info.path.display())
        .attr("instrument", info.instrument)
}

fn info_from(el: &Element) -> Option<PluginInfo> {
    Some(PluginInfo {
        format: PluginFormat::from_key(el.get("format")?)?,
        id: el.get("id")?.into(),
        name: el.get("name")?.into(),
        vendor: el.get("vendor").unwrap_or_default().into(),
        path: el.get("path")?.into(),
        instrument: el.parse_or("instrument", false).ok()?,
    })
}

pub fn scan_in_process(format: PluginFormat, path: &Path) -> Result<Vec<PluginInfo>, String> {
    match format {
        PluginFormat::Clap => super::clap_host::scan(path),
        PluginFormat::Vst3 => super::vst3_host::scan(path),
        PluginFormat::Ofx => crate::ofx::scan(path),
        PluginFormat::Au => Err("Audio Units aren't scanned: the system lists them".into()),
    }
}

pub fn run_subcommand(args: &[String]) -> i32 {
    let (Some(format), Some(path)) = (args.first().and_then(|f| PluginFormat::from_key(f)), args.get(1)) else {
        eprintln!("usage: mms {SUBCOMMAND} <clap|vst3> <path>");
        return 2;
    };
    match scan_in_process(format, Path::new(path)) {
        Ok(infos) => {
            let xml = Element::new("plugins").children(infos.iter().map(info_element)).to_xml();
            print!("{}", String::from_utf8_lossy(&xml));
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// The Audio Units there are. The system knows them without loading them, so there is nothing to
/// keep from crashing mms or to remember.
pub fn audio_units() -> Vec<PluginInfo> {
    #[cfg(target_os = "macos")]
    return super::au_host::list();
    #[cfg(not(target_os = "macos"))]
    Vec::new()
}

/// Runs mms again with `args`, where a plugin that crashes or hangs does no harm: what it printed.
pub(super) fn in_child(args: &[&OsStr], timeout: Duration) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = crate::platform::command(exe).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    let mut out = child.stdout.take().ok_or("no stdout")?;
    // Read while it runs: it would wait for ever with more to say than a pipe holds.
    let said = std::thread::spawn(move || {
        let mut said = Vec::new();
        out.read_to_end(&mut said).map(|_| said)
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Timed out".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(e.to_string()),
        }
    };
    if !status.success() {
        return Err(format!("Exited with {status}"));
    }
    let said = said.join().map_err(|_| "its output couldn't be read")?.map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&said).into_owned())
}

fn scan_subprocess(format: PluginFormat, path: &Path) -> Result<Vec<PluginInfo>, String> {
    let root = Element::from_xml(&in_child(&[SUBCOMMAND.as_ref(), format.key().as_ref(), path.as_os_str()], TIMEOUT)?)?;
    Ok(root.all("plugin").filter_map(info_from).collect())
}

fn cache_path() -> Option<PathBuf> {
    Some(crate::platform::cache_dir()?.join("plugins.xml"))
}

fn modified(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

struct CacheEntry {
    modified: u64,
    plugins: Vec<PluginInfo>,
}

fn load_cache() -> HashMap<PathBuf, CacheEntry> {
    let mut cache = HashMap::new();
    let Some(text) = cache_path().and_then(|p| std::fs::read_to_string(p).ok()) else {
        return cache;
    };
    let Ok(root) = Element::from_xml(&text) else { return cache };
    for bundle in root.all("bundle") {
        let (Some(path), Ok(modified)) = (bundle.get("path"), bundle.parse::<u64>("modified")) else {
            continue;
        };
        cache.insert(
            PathBuf::from(path),
            CacheEntry {
                modified,
                plugins: bundle.all("plugin").filter_map(info_from).collect(),
            },
        );
    }
    cache
}

fn save_cache(cache: &HashMap<PathBuf, CacheEntry>) {
    let Some(path) = cache_path() else { return };
    let mut entries: Vec<_> = cache.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    let root = Element::new("cache").children(entries.into_iter().map(|(path, entry)| {
        Element::new("bundle")
            .attr("path", path.display())
            .attr("modified", entry.modified)
            .children(entry.plugins.iter().map(info_element))
    }));
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, root.to_xml());
}

pub struct Scanner {
    rx: Option<Receiver<Vec<PluginInfo>>>,
    pub plugins: Vec<PluginInfo>,
}

impl Scanner {
    pub fn start(waker: Waker, force: bool) -> Self {
        // It would have this program, which is the tests there, look into each plugin.
        if cfg!(test) {
            return Self { rx: None, plugins: Vec::new() };
        }
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("plugin-scan".into())
            .spawn(move || {
                let mut cache = if force { HashMap::new() } else { load_cache() };
                let mut fresh = HashMap::new();
                for (format, path) in bundles() {
                    let stamp = modified(&path);
                    let entry = match cache.remove(&path) {
                        Some(e) if e.modified == stamp => e,
                        _ => CacheEntry {
                            modified: stamp,
                            plugins: scan_subprocess(format, &path).unwrap_or_default(),
                        },
                    };
                    fresh.insert(path, entry);
                }
                save_cache(&fresh);
                let mut plugins: Vec<PluginInfo> = fresh.into_values().flat_map(|e| e.plugins).collect();
                plugins.extend(audio_units());
                // Audio Units after the others of a name, so a name alone doesn't come to mean one
                // where there is a CLAP or VST3 of it.
                let order = |p: &PluginInfo| (p.name.to_lowercase(), p.format == PluginFormat::Au, p.format.key());
                plugins.sort_by_cached_key(order);
                let _ = tx.send(plugins);
                waker();
            })
            .ok();
        Self {
            rx: Some(rx),
            plugins: Vec::new(),
        }
    }

    pub fn scanning(&self) -> bool {
        self.rx.is_some()
    }

    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        match rx.try_recv() {
            Ok(plugins) => {
                self.plugins = plugins;
                self.rx = None;
                true
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.rx = None;
                false
            }
            Err(_) => false,
        }
    }
}
