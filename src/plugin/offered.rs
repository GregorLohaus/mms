//! The presets plugins offer themselves, each format in its ways:
//!
//! - CLAP: those its preset discovery factory finds, in files or in the plugin, which the plugin's
//!   `preset-load` extension takes. Looking for them runs the plugin's code, so that is done in a
//!   process of its own, `mms --plugin-presets`, as a scan is.
//! - VST3: the programs of its program lists, picked by a parameter, and `.vstpreset` files.
//! - Audio Units: factory presets, and `.aupreset` files.
//!
//! All of that is optional: a plugin that has none of it offers nothing. Programs and factory
//! presets are told by the plugin when it is loaded (`tell`); the rest is looked for on a thread of
//! its own once someone wants to see a plugin's presets (`of`), and again when they open the list of
//! them and that was a while ago (`look_again`).
//! What a file has becomes a state of the plugin's here (`state_in`), so that one loads as one of
//! your presets does.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use super::scan;
use crate::model::{PluginFormat, PluginRef};

pub const SUBCOMMAND: &str = "--plugin-presets";

/// How long what was found stands before it is looked for again, when it is asked for.
const KEPT: Duration = Duration::from_secs(60);

/// How long a plugin may look for its presets: there can be thousands.
const TIMEOUT: Duration = Duration::from_secs(120);

/// How deep in the folders of presets they are looked for.
pub(super) const DEPTH: usize = 8;

/// Where one of a plugin's presets is.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Origin {
    /// CLAP: in a file, or in the plugin itself; the key tells it from others there.
    Clap { file: Option<String>, key: Option<String> },
    /// VST3: what the parameter picking a program is for it.
    Program { param: u32, value: f64 },
    /// Audio Units: a factory preset's number.
    Factory(i32),
    /// A `.vstpreset` or an `.aupreset`.
    File(PathBuf),
}

impl Origin {
    /// Whether it is the same preset, a program's value being close enough.
    pub fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Program { param: a, value: x }, Self::Program { param: b, value: y }) => a == b && (x - y).abs() < 1e-5,
            _ => self == other,
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Offered {
    pub name: String,
    /// What it is among: its folder, or what the plugin says, with "/" between those in one another;
    /// empty for none.
    pub group: String,
    /// What the plugin says of it, on lines of their own; empty for nothing.
    pub about: String,
    pub origin: Origin,
}

/// What is known of a plugin's presets.
#[derive(Default)]
struct Shelf {
    /// The plugin, as it was last loaded.
    plugin: Option<PluginRef>,
    told: Vec<Offered>,
    found: Vec<Offered>,
    /// Both, no two called the same.
    all: Arc<Vec<Offered>>,
    looked: Option<Instant>,
    looking: bool,
}

impl Shelf {
    fn sort(&mut self) {
        self.all = Arc::new(apart(self.told.iter().chain(&self.found).cloned()));
        crate::presets::forget_listed();
    }

    /// Looks for the presets on a thread of its own, unless it is at it.
    fn look(&mut self) {
        let Some(plugin) = self.plugin.clone().filter(|p| !self.looking && p.format != PluginFormat::Ofx) else { return };
        let look = move || {
            let found = look(&plugin);
            with_shelf(plugin.format, &plugin.id, |shelf| {
                (shelf.looking, shelf.looked) = (false, Some(Instant::now()));
                if shelf.found != found {
                    shelf.found = found;
                    shelf.sort();
                }
            });
        };
        self.looking = std::thread::Builder::new().name("plugin-presets".into()).spawn(look).is_ok();
    }
}

/// `all` with those of a group called the same numbered, as a preset is known by its name.
fn apart(all: impl Iterator<Item = Offered>) -> Vec<Offered> {
    let mut taken: HashSet<(String, String)> = HashSet::new();
    all.map(|mut o| {
        let name = o.name.clone();
        let mut n = 2;
        while !taken.insert((o.group.to_lowercase(), o.name.to_lowercase())) {
            o.name = format!("{name} {n}");
            n += 1;
        }
        o
    })
    .collect()
}

/// By the plugins' formats and ids.
static SHELVES: LazyLock<Mutex<HashMap<(PluginFormat, String), Shelf>>> = LazyLock::new(Default::default);

fn with_shelf<R>(format: PluginFormat, id: &str, act: impl FnOnce(&mut Shelf) -> R) -> R {
    act(SHELVES.lock().unwrap_or_else(|e| e.into_inner()).entry((format, id.to_string())).or_default())
}

/// Notes the presets that `plugin` tells of itself, now it is loaded. A lone one is no choice: many
/// that have none say they have one, as they start.
pub fn tell(plugin: &PluginRef, mut presets: Vec<Offered>) {
    if presets.len() == 1 {
        presets.clear();
    }
    with_shelf(plugin.format, &plugin.id, |shelf| {
        shelf.plugin = Some(PluginRef { state: None, ..plugin.clone() });
        if shelf.told != presets {
            shelf.told = presets;
            shelf.sort();
        }
    });
}

/// The presets a plugin offers, as far as they are known, and whether they are being looked for for
/// the first time.
pub fn of(format: PluginFormat, id: &str) -> (Arc<Vec<Offered>>, bool) {
    with_shelf(format, id, |shelf| {
        if shelf.looked.is_none() {
            shelf.look();
        }
        (shelf.all.clone(), shelf.looking && shelf.looked.is_none())
    })
}

/// Looks for a plugin's presets once more, if they weren't lately.
pub fn look_again(format: PluginFormat, id: &str) {
    with_shelf(format, id, |shelf| {
        if shelf.looked.is_none_or(|at| at.elapsed() > KEPT) {
            shelf.look();
        }
    });
}

/// Looks for the presets of `plugin` that it doesn't tell of when it is loaded.
fn look(plugin: &PluginRef) -> Vec<Offered> {
    match plugin.format {
        PluginFormat::Clap => super::locate(plugin.format, &plugin.id, &plugin.path).map_or_else(Vec::new, |path| ask(&path, &plugin.id).unwrap_or_default()),
        PluginFormat::Vst3 | PluginFormat::Au => in_files(plugin.format, &plugin.id, &folders(plugin.format)),
        PluginFormat::Ofx => Vec::new(),
    }
}

/// Has another process ask a CLAP plugin.
fn ask(path: &Path, id: &str) -> Result<Vec<Offered>, String> {
    // It would have this program, which is the tests there, ask.
    if cfg!(test) {
        return Ok(Vec::new());
    }
    let said = scan::in_child(&[SUBCOMMAND.as_ref(), path.as_os_str(), id.as_ref()], TIMEOUT)?;
    // Plugins may say things of their own before.
    serde_json::from_str(said.lines().last().unwrap_or_default()).map_err(|e| e.to_string())
}

pub fn run_subcommand(args: &[String]) -> i32 {
    let (Some(path), Some(id)) = (args.first(), args.get(1)) else {
        eprintln!("usage: mms {SUBCOMMAND} <path of a .clap> <plugin id>");
        return 2;
    };
    match super::clap_host::presets(Path::new(path), id) {
        Ok(presets) => {
            println!("\n{}", serde_json::to_string(&presets).unwrap_or_default());
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// Where preset files are, by what each format says; the makers' folders are in them, and in those
/// one for each plugin.
fn folders(format: PluginFormat) -> Vec<PathBuf> {
    let home = crate::sandbox::user_home();
    if cfg!(target_os = "macos") {
        return home.map(|h| h.join("Library/Audio/Presets")).into_iter().chain([PathBuf::from("/Library/Audio/Presets")]).collect();
    }
    if format != PluginFormat::Vst3 {
        return Vec::new();
    }
    if cfg!(windows) {
        let set = |name| std::env::var_os(name).map(PathBuf::from);
        let places = [home.map(|h| h.join("Documents")), set("APPDATA"), set("PROGRAMDATA")];
        return places.into_iter().flatten().map(|p| p.join("VST3 Presets")).collect();
    }
    home.map(|h| h.join(".vst3/presets")).into_iter().chain(["/usr/share/vst3/presets", "/usr/local/share/vst3/presets"].map(PathBuf::from)).collect()
}

/// Whose preset a file is, by its plugin's id, and when it was changed as that was read.
type Read = (Option<SystemTime>, Option<String>);

/// The preset files looked into so far: only those changed since are again.
static FILES: LazyLock<Mutex<HashMap<PathBuf, Read>>> = LazyLock::new(Default::default);

fn owner(format: PluginFormat, path: &Path) -> Option<String> {
    let changed = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    if let Some((then, owner)) = FILES.lock().unwrap_or_else(|e| e.into_inner()).get(path)
        && *then == changed
    {
        return owner.clone();
    }
    let owner = match format {
        PluginFormat::Vst3 => super::vst3_host::preset_owner(path),
        #[cfg(target_os = "macos")]
        PluginFormat::Au => std::fs::read(path).ok().and_then(|bytes| super::au_host::state_owner(&bytes)),
        _ => None,
    };
    FILES.lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf(), (changed, owner.clone()));
    owner
}

/// The presets for the plugin `id` in files under `folders`: by what is in them, as the folders are
/// called after names, which plugins write as they like.
pub(super) fn in_files(format: PluginFormat, id: &str, folders: &[PathBuf]) -> Vec<Offered> {
    let extension = if format == PluginFormat::Au { "aupreset" } else { "vstpreset" };
    let mut presets = Vec::new();
    for folder in folders {
        let mut files = Vec::new();
        scan::collect(folder, &|p| scan::extension(p).eq_ignore_ascii_case(extension), DEPTH, &mut files);
        presets.extend(files.into_iter().filter(|path| owner(format, path).as_deref() == Some(id)).map(|path| {
            // Past the maker's folder and the plugin's.
            let group = grouped(&path, folder, 2);
            Offered { name: stem(&path), group, about: String::new(), origin: Origin::File(path) }
        }));
    }
    in_order(presets)
}

/// The folders `path` is in under `root`, but the first `skip`.
pub(super) fn grouped(path: &Path, root: &Path, skip: usize) -> String {
    let folders = path.parent().and_then(|p| p.strip_prefix(root).ok());
    folders.into_iter().flat_map(|p| p.components()).skip(skip).map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

pub(super) fn stem(path: &Path) -> String {
    path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned())
}

/// By their groups, those in none first, and then by name.
pub(super) fn in_order(mut presets: Vec<Offered>) -> Vec<Offered> {
    presets.sort_by_cached_key(|o| (o.group.to_lowercase(), o.name.to_lowercase()));
    presets
}

/// What a preset file has, as a state of the plugin `id`'s.
pub fn state_in(format: PluginFormat, id: &str, path: &Path) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    match format {
        PluginFormat::Vst3 => super::vst3_host::state_of_preset(&bytes, id),
        // An .aupreset is a unit's state as it is.
        _ => Ok(bytes),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(group: &str, name: &str) -> Offered {
        Offered { name: name.into(), group: group.into(), about: String::new(), origin: Origin::Factory(0) }
    }

    #[test]
    fn presets_called_the_same_are_told_apart() {
        let all = [one("Bass", "Init"), one("Lead", "Init"), one("Bass", "init"), one("Bass", "Init 2"), one("Bass", "Init")];
        let names: Vec<String> = apart(all.into_iter()).into_iter().map(|o| format!("{}/{}", o.group, o.name)).collect();
        assert_eq!(names, ["Bass/Init", "Lead/Init", "Bass/init 2", "Bass/Init 2 2", "Bass/Init 3"]);
    }

    #[test]
    fn what_a_plugin_tells_comes_before_what_was_found() {
        let plugin = PluginRef { format: PluginFormat::Ofx, id: "a shelf of the test's own".into(), path: PathBuf::new(), state: None };
        tell(&plugin, vec![one("", "One"), one("", "Two")]);
        with_shelf(plugin.format, &plugin.id, |shelf| {
            shelf.found = vec![one("Mine", "Three"), one("", "One")];
            shelf.sort();
        });
        let (all, looking) = of(plugin.format, &plugin.id);
        assert_eq!(all.iter().map(|o| o.name.as_str()).collect::<Vec<_>>(), ["One", "Two", "Three", "One 2"]);
        assert!(!looking);
    }
}
