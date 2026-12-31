#[cfg(windows)]
mod aside;
#[cfg(target_os = "macos")]
mod au_host;
mod clap_host;
#[cfg(test)]
pub mod fake;
pub mod offered;
mod plugins;
#[cfg(unix)]
pub mod remote;
mod resting;
pub mod scan;
mod vst3_host;
mod window;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::audio::dsp::{Block, NoteOn, PluginProcessor, SLICE};
use crate::model::{Device, DeviceKind, Param, PluginFormat, PluginRef, Project, Track, Uid};
use offered::{Offered, Origin};
use resting::{Resting, Word};
pub use plugins::{Apart, Plugins};
use window::{Desktop, WindowEvent};
#[cfg(editors_inside)]
pub use window::Place;

#[derive(Clone, Debug, PartialEq)]
pub struct PluginInfo {
    pub format: PluginFormat,
    pub id: String,
    pub name: String,
    pub vendor: String,
    /// Empty for an Audio Unit, which the system finds by its id.
    pub path: PathBuf,
    pub instrument: bool,
}

impl PluginInfo {
    pub fn kind(&self) -> DeviceKind {
        if self.format == PluginFormat::Ofx {
            DeviceKind::VideoFx
        } else if self.instrument {
            DeviceKind::Instrument
        } else {
            DeviceKind::AudioFx
        }
    }
}

#[derive(Clone, Debug)]
pub struct ParamInfo {
    pub id: u32,
    pub name: String,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub value: f64,
}

#[derive(Clone, Debug)]
pub enum PluginEvent {
    Value { id: u32, plain: f64 },
    Rescan,
    /// The plugin asked to be restarted, as it must be when its latency changes.
    Restart,
    /// It went to one of the presets it offers, or away from any one can tell: so many of its
    /// parameters moved at once that it isn't one being turned.
    Preset(Option<Origin>),
}

pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// How the error of a plugin whose process crashed begins.
pub const CRASHED: &str = "Crashed";

fn known() -> &'static std::sync::Mutex<Vec<PluginInfo>> {
    static KNOWN: std::sync::OnceLock<std::sync::Mutex<Vec<PluginInfo>>> = std::sync::OnceLock::new();
    KNOWN.get_or_init(Default::default)
}

pub fn set_known(plugins: Vec<PluginInfo>) {
    *known().lock().unwrap() = plugins;
}

/// The file of a plugin that is in one: where it was, or where the last scan found it.
pub fn locate(format: PluginFormat, id: &str, path: &std::path::Path) -> Option<PathBuf> {
    if path.exists() {
        return Some(path.to_path_buf());
    }
    known().lock().unwrap().iter().find(|p| p.format == format && p.id == id).map(|p| p.path.clone())
}

/// Whether `plugin` is on this computer.
pub fn installed(plugin: &PluginRef) -> bool {
    match plugin.format {
        PluginFormat::Au => au_installed(&plugin.id),
        _ => locate(plugin.format, &plugin.id, &plugin.path).is_some(),
    }
}

#[cfg(target_os = "macos")]
use au_host::installed as au_installed;

#[cfg(not(target_os = "macos"))]
fn au_installed(_id: &str) -> bool {
    false
}

fn missing(format: PluginFormat, id: &str) -> String {
    if format == PluginFormat::Au {
        let why = if cfg!(target_os = "macos") { "is not installed on this computer" } else { "can't be used here: only macOS has Audio Units" };
        return format!("{} plugin \"{id}\" {why}.", format.label());
    }
    format!("{} plugin \"{id}\" is not installed on this computer. Put it in a plugin folder and rescan.", format.label())
}

pub struct Editor {
    pub window: window::Handle,
    pub resizable: bool,
}

pub trait Instance {
    fn params(&mut self) -> Vec<ParamInfo>;
    fn processor(&mut self, sample_rate: f32, param_ids: Vec<u32>, send_initial: bool) -> Option<Box<dyn PluginProcessor>>;
    fn save_state(&mut self) -> Option<Vec<u8>>;
    fn load_state(&mut self, data: &[u8]) -> bool;
    fn has_editor(&mut self) -> bool;
    fn open_editor(&mut self, desktop: &Desktop, title: &str) -> Result<Editor, String>;
    fn close_editor(&mut self);
    fn editor_resized(&mut self, width: u32, height: u32) -> Option<(u32, u32)>;
    fn take_resize(&mut self) -> Option<(u32, u32)>;
    fn idle(&mut self, events: &mut Vec<PluginEvent>) -> Option<Duration>;
    fn set_param(&mut self, id: u32, plain: f64);
    /// The presets it tells of itself: a VST3's programs, an Audio Unit's factory presets.
    fn offers(&mut self) -> Vec<Offered> {
        Vec::new()
    }
    /// Sets it to one of the presets it offers, but for those in files that are states of its own.
    fn load_offered(&mut self, _preset: &Origin) -> Result<(), String> {
        Err("The plugin takes no presets from mms".into())
    }
    /// How many samples late the plugin's output is, as it reports after being activated.
    fn latency(&mut self) -> u32 {
        0
    }
    /// How long it goes on sounding after the last that went into it, in seconds, as it reports.
    fn tail(&mut self) -> f64 {
        0.0
    }
    /// Whether the process it runs in has crashed or hung (never, for one running in mms).
    fn crashed(&mut self) -> bool {
        false
    }
    /// Whether the user closed its editor's window somewhere mms doesn't see (in the plugin's own
    /// process), since last asked.
    fn editor_closed(&mut self) -> bool {
        false
    }
}

/// Where a plugin instance runs.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Process {
    /// In mms itself.
    #[default]
    Shared,
    /// In a process of its own (the device's id).
    Own(Uid),
    /// In its track's process, with the track's other plugins.
    Track(Uid),
}

/// The key a plugin goes by in the settings: its format and id.
pub fn plugin_key(plugin: &PluginRef) -> String {
    format!("{}:{}", plugin.format.key(), plugin.id)
}

/// Whether every instance of `plugin` runs in a process of its own; saved in the settings.
pub fn isolated(plugin: &PluginRef) -> bool {
    crate::config::settings().isolated_plugins.contains(&plugin_key(plugin))
}

pub fn set_isolated(plugin: &PluginRef, own: bool) {
    let key = plugin_key(plugin);
    crate::config::edit_settings(|s| {
        s.isolated_plugins.retain(|k| *k != key);
        if own {
            s.isolated_plugins.push(key);
        }
    });
}

/// Where each plugin device of `project` should run, by its settings and its track's.
pub fn places(project: &Project, isolated: &[String]) -> HashMap<Uid, Process> {
    let mut places = HashMap::new();
    for track in project.tracks.iter().chain(std::iter::once(&project.master)) {
        for device in &track.devices {
            let Some(plugin) = device.plugin.as_ref().filter(|p| p.format != PluginFormat::Ofx) else { continue };
            let process = if cfg!(not(unix)) {
                Process::Shared
            } else if track.own_process {
                Process::Track(track.id)
            } else if isolated.contains(&plugin_key(plugin)) {
                Process::Own(device.id)
            } else {
                Process::Shared
            };
            places.insert(device.id, process);
        }
    }
    places
}

pub struct NoteTracker {
    end: [f64; 128],
    on: [bool; 128],
    channel: [u8; 128],
    release: bool,
    release_timed: bool,
}

impl Default for NoteTracker {
    fn default() -> Self {
        Self {
            end: [0.0; 128],
            on: [false; 128],
            channel: [0; 128],
            release: false,
            release_timed: false,
        }
    }
}

impl NoteTracker {
    pub fn release_all(&mut self) {
        self.release = true;
    }

    pub fn release_timed(&mut self) {
        self.release_timed = true;
    }

    pub fn offs(&mut self, beat: f64, mut off: impl FnMut(u8, u8)) {
        let release = std::mem::take(&mut self.release);
        let timed = std::mem::take(&mut self.release_timed);
        for pitch in 0..128 {
            let finite = self.end[pitch].is_finite();
            if self.on[pitch] && (release || (timed && finite) || self.end[pitch] <= beat) {
                self.on[pitch] = false;
                off(pitch as u8, self.channel[pitch]);
            }
        }
    }

    /// Whether a note is held.
    pub fn holds(&self) -> bool {
        self.on.contains(&true)
    }

    /// The pitches sounding on a member channel: a note's own, or all of the chord made of it.
    pub fn pitches_on(&self, channel: u8) -> impl Iterator<Item = u8> {
        (0..128).filter(move |p| self.on[*p] && self.channel[*p] == channel).map(|p| p as u8)
    }

    /// Feeds note starts and stops; `off` and `on` get the pitch, (velocity) and channel to send.
    pub fn ons(&mut self, notes: &[NoteOn], mut off: impl FnMut(u8, u8), mut on: impl FnMut(u8, f32, u8)) {
        for n in notes {
            let p = n.pitch as usize & 127;
            if n.is_off() {
                if self.on[p] && n.ends(self.end[p]) {
                    self.on[p] = false;
                    off(n.pitch, self.channel[p]);
                }
                continue;
            }
            // Struck again while it sounds, it plays on for as long as the longer of the two.
            let sounding = if self.on[p] { self.end[p] } else { f64::NEG_INFINITY };
            if self.on[p] {
                off(n.pitch, self.channel[p]);
            }
            self.on[p] = true;
            self.end[p] = n.end.max(sounding);
            self.channel[p] = n.channel;
            on(n.pitch, n.velocity, n.channel);
        }
    }
}

pub struct ParamTracker {
    ids: Vec<u32>,
    index: HashMap<u32, usize>,
    last: Vec<f32>,
    hold: Vec<u64>,
    primed: bool,
}

impl ParamTracker {
    pub fn new(ids: Vec<u32>, send_initial: bool) -> Self {
        let index = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
        Self {
            last: vec![f32::NAN; ids.len()],
            hold: vec![0; ids.len()],
            index,
            ids,
            primed: send_initial,
        }
    }

    pub fn changes(&mut self, values: &[f32], now: u64, mut emit: impl FnMut(u32, f64)) {
        let n = values.len().min(self.ids.len());
        if !self.primed {
            self.last[..n].copy_from_slice(&values[..n]);
            self.primed = true;
            return;
        }
        for (i, (value, last)) in values[..n].iter().zip(&mut self.last[..n]).enumerate() {
            if value != last {
                *last = *value;
                if now >= self.hold[i] {
                    emit(self.ids[i], *value as f64);
                }
            }
        }
    }

    pub fn plugin_set(&mut self, id: u32, value: f64, until: u64) {
        if let Some(&i) = self.index.get(&id) {
            self.last[i] = value as f32;
            self.hold[i] = until;
        }
    }

    pub fn plugin_hold(&mut self, id: u32, until: u64) {
        if let Some(&i) = self.index.get(&id) {
            self.hold[i] = until;
        }
    }
}

pub struct Port {
    pub channels: Vec<[f32; SLICE]>,
    pub pointers: Vec<*mut f32>,
}

impl Port {
    pub fn new(count: u32) -> Self {
        let mut channels: Vec<[f32; SLICE]> = (0..count).map(|_| [0.0; SLICE]).collect();
        let pointers = channels.iter_mut().map(|c| c.as_mut_ptr()).collect();
        Self { channels, pointers }
    }
}

pub fn fill_inputs(inputs: &mut [Port], buf: &Block, key: Option<&Block>, len: usize) {
    for (i, port) in inputs.iter_mut().enumerate() {
        let count = port.channels.len();
        let source = match (i, key) {
            (0, _) => Some(buf),
            (1, Some(key)) => Some(key),
            _ => None,
        };
        for (c, data) in port.channels.iter_mut().enumerate() {
            for (s, x) in data.iter_mut().take(len).enumerate() {
                *x = match (source, count, c) {
                    (Some(b), 1, _) => (b.l[s] + b.r[s]) * 0.5,
                    (Some(b), _, 0) => b.l[s],
                    (Some(b), _, 1) => b.r[s],
                    _ => 0.0,
                };
            }
        }
    }
}

pub fn take_outputs(outputs: &[Port], add: bool, buf: &mut Block, len: usize) {
    let Some(port) = outputs.first() else { return };
    let Some(left) = port.channels.first() else { return };
    let right = port.channels.get(1).unwrap_or(left);
    for s in 0..len {
        if add {
            buf.l[s] += left[s];
            buf.r[s] += right[s];
        } else {
            buf.l[s] = left[s];
            buf.r[s] = right[s];
        }
    }
}

pub fn device_params(infos: &[ParamInfo]) -> Vec<Param> {
    infos
        .iter()
        .map(|p| {
            let (min, max) = (p.min as f32, p.max as f32);
            let span = if max > min { max - min } else { 1.0 };
            let mut param = Param::new(&p.name, min, max, p.default as f32, "");
            param.id = p.id;
            param.value = ((p.value as f32 - min) / span).clamp(0.0, 1.0);
            param
        })
        .collect()
}

/// Sets the parameters of `device` to what its plugin says they are.
pub fn follow(device: &mut Device, infos: &[ParamInfo]) {
    let count = infos.len();
    let mut next = 0;
    for param in &mut device.params {
        // They come in the order the device has them, so the next one is nearly always the one.
        let Some(at) = (next..count).chain(0..next).find(|i| infos[*i].id == param.id) else { continue };
        next = at + 1;
        let value = param.normalize(infos[at].value as f32);
        if (value - param.value).abs() > 1e-5 {
            param.value = value;
        }
    }
}

/// The devices of `project` that are plugins.
fn used(project: &Project) -> HashSet<Uid> {
    project.with_master().flat_map(|t| &t.devices).filter(|d| d.plugin.is_some()).map(|d| d.id).collect()
}

/// What the parameters of `device`, a plugin on `track`, are at `playhead`: by their ids, as the plugin counts them.
fn live_params(track: &Track, device: &Device, playhead: f64) -> impl Iterator<Item = (u32, f64)> {
    device.params.iter().enumerate().map(move |(index, param)| {
        let target = crate::model::ParamTarget::Device { device: device.id, param: index };
        let normalized = track.live_value(target, playhead).unwrap_or(param.value);
        (param.id, param.denormalize(normalized) as f64)
    })
}

struct Slot {
    process: Process,
    instance: Box<dyn Instance>,
    editor: Option<Editor>,
    next_idle: Instant,
    pushed: HashMap<u32, f64>,
    /// Until when what it says of its parameters is only about the state it was just put into.
    settling: Option<Instant>,
    /// Until when what it is on is mms's doing, and not picked in its own window.
    told_until: Instant,
    /// The parameters it moved lately by itself, since when.
    moved: (Instant, HashSet<u32>),
    /// What its processor is told. Held by each made from it as well, so it is counted more than once
    /// while the engine still has one.
    word: Arc<Word>,
}

/// How long a plugin may take to say how its parameters are after it was put into a state.
pub const SETTLES: Duration = Duration::from_millis(500);

/// How long one just loaded may take to be as its state has it.
const STARTS: Duration = Duration::from_secs(3);

/// How close together parameters move that were moved at once.
const AT_ONCE: Duration = Duration::from_millis(300);

/// The most parameters one turns at once in a plugin's window: a pad or a knob for several moves a few.
const BY_HAND: usize = 4;

impl Slot {
    /// Has what it is on from now stay as mms tells it for `time`.
    fn told(&mut self, time: Duration) {
        self.told_until = self.told_until.max(Instant::now() + time);
        self.moved.1.clear();
    }

    /// Whether `events` make it that another preset was picked in its window, so far as its
    /// parameters show that.
    fn left_preset(&mut self, events: &[PluginEvent], now: Instant) -> bool {
        // Its parameters as they are written down needn't be to the last digit what they were.
        let differs = |a: f64, b: f64| (a - b).abs() > 1e-3 * a.abs().max(b.abs()).max(0.01);
        if now.duration_since(self.moved.0) > AT_ONCE {
            self.moved = (now, HashSet::new());
        }
        for event in events {
            if let PluginEvent::Value { id, plain } = event
                && self.pushed.get(id).is_some_and(|p| differs(*p, *plain))
            {
                self.moved.1.insert(*id);
            }
        }
        // One that has mms read them all again says that several changed.
        let read = events.iter().any(|e| matches!(e, PluginEvent::Rescan)) && {
            let pushed = &self.pushed;
            self.moved.1.extend(self.instance.params().iter().filter(|p| pushed.get(&p.id).is_some_and(|was| differs(*was, p.value))).map(|p| p.id));
            self.moved.1.len() > 1
        };
        let left = read || self.moved.1.len() > BY_HAND;
        if left {
            self.moved.1.clear();
        }
        left
    }
}

/// A plugin loaded to be played apart from the song: what is to be kept for as long as its processor plays.
struct Alone {
    instance: Box<dyn Instance>,
    processor: Option<Box<dyn PluginProcessor>>,
    latency: u32,
}

/// How soon to look again while a plugin waits to restart.
const RESTART_POLL: Duration = Duration::from_millis(10);

/// How long a plugin goes at least between two restarts.
const RESTART_GAP: Duration = Duration::from_secs(2);

/// Opens a plugin's library. On macOS it stays in memory for good once opened, though the plugin is
/// still shut down: AppKit goes on asking windows a plugin has closed, and the classes of those are in
/// its library, so mms would crash as soon as that was gone.
fn open_library(path: &std::path::Path) -> Result<libloading::Library, String> {
    let open = || unsafe { libloading::Library::new(path) }.map_err(|e| e.to_string());
    if cfg!(target_os = "macos") {
        // A handle never closed: RTLD_NODELETE does nothing for a bundle.
        std::mem::forget(open()?);
    }
    open()
}

/// What loads plugins into this process, one for each format that keeps its libraries.
#[derive(Default)]
struct Loaders {
    clap: clap_host::Loader,
    vst3: vst3_host::Loader,
}

impl Loaders {
    fn instantiate(&mut self, format: PluginFormat, path: &std::path::Path, id: &str, waker: Waker) -> Result<Box<dyn Instance>, String> {
        match format {
            PluginFormat::Clap => self.clap.instantiate(path, id, waker),
            PluginFormat::Vst3 => self.vst3.instantiate(path, id, waker),
            #[cfg(target_os = "macos")]
            PluginFormat::Au => au_host::instantiate(id, waker),
            #[cfg(not(target_os = "macos"))]
            PluginFormat::Au => Err(missing(format, id)),
            PluginFormat::Ofx => Err("OFX plugins process video".into()),
        }
    }

    /// Lets go of the libraries no instance uses any more.
    fn release_unused(&mut self) {
        self.clap.release_unused();
        self.vst3.release_unused();
    }
}

pub struct PluginHost {
    loaders: Loaders,
    slots: HashMap<Uid, Slot>,
    desktop: Option<Desktop>,
    waker: Waker,
    pub errors: HashMap<Uid, String>,
    graveyard: HashMap<Uid, Arc<[u8]>>,
    offline: Option<Vec<Box<dyn Instance>>>,
    latencies: HashMap<Uid, u32>,
    /// Where each plugin device should run, as of the last `retain`.
    places: HashMap<Uid, Process>,
    /// Plugins unloaded to load afresh, which the engine has yet to give new processors.
    reloads: Vec<Uid>,
    /// When each plugin was last restarted for a latency change, so one that keeps asking can't
    /// restart over and over.
    restarted: HashMap<Uid, Instant>,
    /// Restarts asked for within `RESTART_GAP` of the last, with when they are to be.
    deferred: HashMap<Uid, Instant>,
    /// Plugins to be activated again where they are, for a latency change, once the engine has
    /// let go of the processors they had (see `processor`).
    restarting: HashSet<Uid>,
    /// The plugin processes running, by what they are for.
    #[cfg(unix)]
    hosts: HashMap<Process, std::sync::Weak<remote::Host>>,
    /// The editor in mms's window clicked last (see `take_clicked`).
    #[cfg(editors_inside)]
    clicked: Option<Uid>,
}

#[cfg(target_os = "linux")]
fn pin_x11_libraries() {
    static PINNED: std::sync::Once = std::sync::Once::new();
    PINNED.call_once(|| {
        for name in [
            "libX11.so.6",
            "libXext.so.6",
            "libXrandr.so.2",
            "libXinerama.so.1",
            "libXcursor.so.1",
            "libXrender.so.1",
        ] {
            if let Ok(lib) = unsafe { libloading::Library::new(name) } {
                std::mem::forget(lib);
            }
        }
    });
}

impl PluginHost {
    pub fn new(waker: Waker) -> Self {
        #[cfg(target_os = "linux")]
        pin_x11_libraries();
        Self {
            loaders: Loaders::default(),
            slots: HashMap::new(),
            desktop: None,
            #[cfg(editors_inside)]
            clicked: None,
            waker,
            errors: HashMap::new(),
            graveyard: HashMap::new(),
            offline: None,
            latencies: HashMap::new(),
            places: HashMap::new(),
            reloads: Vec::new(),
            restarted: HashMap::new(),
            deferred: HashMap::new(),
            restarting: std::collections::HashSet::new(),
            #[cfg(unix)]
            hosts: HashMap::new(),
        }
    }

    /// Where a plugin device runs.
    pub fn process(&self, id: Uid) -> Process {
        self.places.get(&id).copied().unwrap_or_default()
    }

    /// Whether a device's plugin process has crashed or hung.
    pub fn crashed(&self, id: Uid) -> bool {
        self.errors.get(&id).is_some_and(|e| e.starts_with(CRASHED))
    }

    /// Unloads a plugin (one that crashed, say) so it loads afresh, in the state it was last in.
    pub fn reload(&mut self, id: Uid) {
        self.unload(id);
        self.errors.remove(&id);
        self.reloads.push(id);
    }

    pub fn take_reloads(&mut self) -> Vec<Uid> {
        std::mem::take(&mut self.reloads)
    }

    fn unload(&mut self, id: Uid) {
        self.close_editor(id);
        self.restarting.remove(&id);
        self.deferred.remove(&id);
        if let Some(mut slot) = self.slots.remove(&id)
            && let Some(state) = slot.instance.save_state()
        {
            self.graveyard.insert(id, state.into());
        }
    }

    fn instantiate(&mut self, format: PluginFormat, path: &std::path::Path, id: &str, process: Process) -> Result<Box<dyn Instance>, String> {
        let path = &match format {
            PluginFormat::Au if au_installed(id) => PathBuf::new(),
            PluginFormat::Au => return Err(missing(format, id)),
            _ => locate(format, id, path).ok_or_else(|| missing(format, id))?,
        };
        #[cfg(unix)]
        if process != Process::Shared && format != PluginFormat::Ofx {
            let host = match self.hosts.get(&process).and_then(|h| h.upgrade()).filter(|h| !h.dead()) {
                Some(host) => host,
                None => {
                    let host = remote::Host::spawn()?;
                    self.hosts.insert(process, Arc::downgrade(&host));
                    host
                }
            };
            self.hosts.retain(|_, h| h.strong_count() > 0);
            return host.instantiate(format, path, id);
        }
        let _ = process;
        self.loaders.instantiate(format, path, id, self.waker.clone())
    }

    /// Keeps `instance`, which is one of `plugin`, for the device `id`.
    fn insert(&mut self, id: Uid, process: Process, plugin: &PluginRef, mut instance: Box<dyn Instance>) {
        offered::tell(plugin, instance.offers());
        self.slots.insert(
            id,
            Slot {
                process,
                instance,
                editor: None,
                next_idle: Instant::now(),
                pushed: HashMap::new(),
                settling: None,
                told_until: Instant::now() + STARTS,
                moved: (Instant::now(), HashSet::new()),
                word: Arc::default(),
            },
        );
    }

    pub fn create_device(&mut self, id: Uid, info: &PluginInfo) -> Result<Device, String> {
        if info.format == PluginFormat::Ofx {
            return crate::ofx::create_device(id, info);
        }
        let mut instance = self.instantiate(info.format, &info.path, &info.id, Process::Shared)?;
        let params = device_params(&instance.params());
        let plugin = PluginRef { format: info.format, id: info.id.clone(), path: info.path.clone(), state: None };
        self.insert(id, Process::Shared, &plugin, instance);
        Ok(Device {
            samples: Vec::new(),
            sidechain: None,
            inputs: Vec::new(),
            extras: Vec::new(),
            modulators: Vec::new(),
            cycle: None,
            shapes: Vec::new(),
            tuning: None,
            pattern: None,
            kit: None,
            sampler: None,
            script: None,
            branch: None,
            stands_in_for: None,
            spare: Default::default(),
            preset: None,
            folded: false,
            modulators_folded: false,
            id,
            name: info.name.clone(),
            kind: info.kind(),
            enabled: true,
            params,
            plugin: Some(plugin),
        })
    }

    pub fn begin_offline(&mut self) {
        self.offline = Some(Vec::new());
    }

    pub fn end_offline(&mut self) -> Vec<Box<dyn Instance>> {
        self.offline.take().unwrap_or_default()
    }

    fn offline_processor(&mut self, device: &Device, sample_rate: f32) -> Option<Box<dyn PluginProcessor>> {
        let Alone { instance, processor, latency } = self.load_alone(device, sample_rate)?;
        if processor.is_some() {
            self.latencies.insert(device.id, latency);
        }
        self.offline.as_mut()?.push(instance);
        processor
    }

    /// Loads the plugin of `device` once more, in the state it is in, to be played apart from the song.
    fn load_alone(&mut self, device: &Device, sample_rate: f32) -> Option<Alone> {
        let plugin = device.plugin.as_ref()?;
        let mut instance = self.instantiate(plugin.format, &plugin.path, &plugin.id, Process::Shared).ok()?;
        let state = self.slots.get_mut(&device.id).and_then(|s| s.instance.save_state()).map(Arc::from).or_else(|| plugin.state.clone());
        let send_initial = match state {
            Some(state) => !instance.load_state(&state),
            None => true,
        };
        if send_initial {
            for param in &device.params {
                instance.set_param(param.id, param.denormalize(param.value) as f64);
            }
        }
        let ids = device.params.iter().map(|p| p.id).collect();
        let processor = instance.processor(sample_rate, ids, send_initial);
        let latency = if processor.is_some() { instance.latency() } else { 0 };
        let word = Arc::<Word>::default();
        word.set_tail(instance.tail());
        let processor = processor.map(|p| Box::new(Resting::new(p, word, device.kind == DeviceKind::Instrument, device.params.len())) as _);
        Some(Alone { instance, processor, latency })
    }

    pub fn processor(&mut self, device: &Device, sample_rate: f32) -> Option<Box<dyn PluginProcessor>> {
        if self.offline.is_some() {
            return self.offline_processor(device, sample_rate);
        }
        let plugin = device.plugin.as_ref()?;
        let mut send_initial = false;
        if self.errors.get(&device.id).is_some_and(|e| e.starts_with(CRASHED)) {
            return None;
        }
        if !self.slots.contains_key(&device.id) {
            let process = self.process(device.id);
            match self.instantiate(plugin.format, &plugin.path, &plugin.id, process) {
                Ok(mut instance) => {
                    let state = self.graveyard.remove(&device.id).or_else(|| plugin.state.clone());
                    match state {
                        Some(state) => {
                            instance.load_state(&state);
                        }
                        None => send_initial = true,
                    }
                    self.errors.remove(&device.id);
                    self.insert(device.id, process, plugin, instance);
                }
                Err(e) => {
                    self.errors.insert(device.id, e);
                    return None;
                }
            }
        }
        let slot = self.slots.get_mut(&device.id)?;
        // A plugin restarting comes back only once the engine has let go of the processor it had,
        // which calls it until then: activating it under that would race the audio thread.
        if self.restarting.contains(&device.id) && Arc::strong_count(&slot.word) > 1 {
            return None;
        }
        self.restarting.remove(&device.id);
        if send_initial {
            for param in &device.params {
                let plain = param.denormalize(param.value) as f64;
                slot.instance.set_param(param.id, plain);
                slot.pushed.insert(param.id, plain);
            }
        }
        let ids = device.params.iter().map(|p| p.id).collect();
        let processor = slot.instance.processor(sample_rate, ids, send_initial);
        slot.told(SETTLES);
        match processor {
            Some(processor) => {
                let latency = slot.instance.latency();
                self.latencies.insert(device.id, latency);
                slot.word.set_tail(slot.instance.tail());
                Some(Box::new(Resting::new(processor, slot.word.clone(), device.kind == DeviceKind::Instrument, device.params.len())))
            }
            None => {
                self.errors.insert(device.id, "Plugin failed to activate".into());
                None
            }
        }
    }

    /// The latency a plugin device reported when it was last activated, in samples.
    pub fn latency(&self, id: Uid) -> u32 {
        self.latencies.get(&id).copied().unwrap_or(0)
    }

    /// Unloads the plugins no longer in `project`, and the ones whose place changed so they load
    /// again there. Says which moved: they need new processors.
    pub fn retain(&mut self, project: &Project, isolated: &[String]) -> Vec<Uid> {
        self.places = places(project, isolated);
        let moved: Vec<Uid> = self.slots.iter().filter(|(id, s)| self.places.get(id).is_some_and(|p| *p != s.process)).map(|(id, _)| *id).collect();
        for id in &moved {
            self.unload(*id);
        }
        self.keep(&used(project));
        moved
    }

    /// Unloads the plugins that aren't among `live`.
    fn keep(&mut self, live: &HashSet<Uid>) {
        let dead: Vec<Uid> = self.slots.keys().filter(|id| !live.contains(id)).copied().collect();
        for id in dead {
            self.close_editor(id);
            self.restarting.remove(&id);
            self.deferred.remove(&id);
            if let Some(mut slot) = self.slots.remove(&id)
                && let Some(state) = slot.instance.save_state()
            {
                self.graveyard.insert(id, state.into());
            }
        }
        self.errors.retain(|id, _| live.contains(id));
        self.loaders.release_unused();
    }

    pub fn editor_open(&self, id: Uid) -> bool {
        self.slots.get(&id).is_some_and(|s| s.editor.is_some())
    }

    /// The open editors that are in mms's window: how large each is in pixels, and whether that can be
    /// changed.
    #[cfg(editors_inside)]
    pub fn editors_inside(&self) -> Vec<(Uid, (u32, u32), bool)> {
        let Some(desktop) = &self.desktop else { return Vec::new() };
        let mut open: Vec<_> = self.slots.iter().filter_map(|(id, s)| s.editor.as_ref().and_then(|e| Some((*id, desktop.inside(e.window)?, e.resizable)))).collect();
        open.sort_by_key(|(id, ..)| *id);
        open
    }

    /// Puts an editor that is in mms's window somewhere in it, or hides it.
    #[cfg(editors_inside)]
    pub fn place_editor(&self, id: Uid, place: Option<Place>) {
        if let (Some(desktop), Some(editor)) = (&self.desktop, self.slots.get(&id).and_then(|s| s.editor.as_ref())) {
            desktop.place(editor.window, place);
        }
    }

    /// Asks an editor in mms's window to be of this size, in pixels. The plugin may make it another.
    #[cfg(editors_inside)]
    pub fn resize_editor(&self, id: Uid, width: u32, height: u32) {
        if let (Some(desktop), Some(editor)) = (&self.desktop, self.slots.get(&id).and_then(|s| s.editor.as_ref())) {
            desktop.ask(editor.window, width, height, editor.resizable);
        }
    }

    /// Gives mms the keyboard, should an editor in its window have it.
    #[cfg(editors_inside)]
    pub fn take_keyboard(&self) {
        if let Some(desktop) = &self.desktop {
            desktop.take_keyboard();
        }
    }

    /// Has mms get what is typed, and not the plugin that was clicked last.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn keep_keys(&self, keep: bool) {
        if let Some(desktop) = &self.desktop {
            desktop.keep_keys(keep);
        }
    }

    #[cfg(target_os = "linux")]
    pub fn guest_has_keyboard(&self) -> bool {
        self.desktop.as_ref().is_some_and(|desktop| desktop.guest_has_keyboard())
    }

    #[cfg(target_os = "linux")]
    pub fn typed(&self) -> Option<(eframe::egui::Modifiers, Vec<eframe::egui::Event>)> {
        self.desktop.as_ref().map(|desktop| desktop.typed())
    }

    /// Whether an editor is what one sees at this place in mms's window, in pixels.
    #[cfg(target_os = "macos")]
    pub fn editor_at(&self, x: f32, y: f32) -> bool {
        self.desktop.as_ref().is_some_and(|desktop| desktop.is_over(x.into(), y.into()))
    }

    /// The editor in mms's window that was clicked last, since last asked.
    #[cfg(editors_inside)]
    pub fn take_clicked(&mut self) -> Option<Uid> {
        self.clicked.take()
    }

    pub fn has_editor(&mut self, id: Uid) -> bool {
        self.slots.get_mut(&id).is_some_and(|s| s.instance.has_editor())
    }

    pub fn open_editor(&mut self, id: Uid, title: &str) -> Result<(), String> {
        if self.desktop.is_none() {
            let desktop = Desktop::connect()?;
            #[cfg(target_os = "linux")]
            desktop.wake(self.waker.clone());
            self.desktop = Some(desktop);
        }
        let desktop = self.desktop.as_ref().unwrap();
        let slot = self.slots.get_mut(&id).ok_or("Plugin is not loaded")?;
        if slot.editor.is_none() {
            slot.editor = Some(slot.instance.open_editor(desktop, title)?);
        }
        Ok(())
    }

    pub fn close_editor(&mut self, id: Uid) {
        if let Some(slot) = self.slots.get_mut(&id)
            && let Some(editor) = slot.editor.take()
        {
            slot.instance.close_editor();
            if let Some(desktop) = &self.desktop {
                desktop.destroy(editor.window);
            }
        }
    }

    pub fn idle(&mut self) -> (Vec<(Uid, PluginEvent)>, Option<Duration>) {
        let mut out = Vec::new();
        if let Some(desktop) = &self.desktop {
            for event in desktop.poll() {
                #[cfg(editors_inside)]
                if let WindowEvent::Clicked(window) = event {
                    let of = |s: &Slot| s.editor.as_ref().is_some_and(|e| e.window == window);
                    self.clicked = self.slots.iter().find(|(_, s)| of(s)).map(|(id, _)| *id).or(self.clicked);
                    continue;
                }
                let (window, size) = match event {
                    WindowEvent::Close(w) => (w, None),
                    WindowEvent::Resized(w, width, height) => (w, Some((width, height))),
                    #[cfg(editors_inside)]
                    WindowEvent::Clicked(_) => continue,
                };
                let Some((&id, slot)) = self
                    .slots
                    .iter_mut()
                    .find(|(_, s)| s.editor.as_ref().is_some_and(|e| e.window == window))
                else {
                    continue;
                };
                match size {
                    None => {
                        slot.instance.close_editor();
                        slot.editor = None;
                        desktop.destroy(window);
                        let _ = id;
                    }
                    Some((w, h)) => {
                        if let Some((aw, ah)) = slot.instance.editor_resized(w, h)
                            && (aw, ah) != (w, h)
                        {
                            desktop.resize(window, aw, ah, true);
                        }
                    }
                }
            }
        }
        let now = Instant::now();
        let mut next: Option<Duration> = None;
        let mut events = Vec::new();
        let mut restarts = Vec::new();
        for (id, slot) in &mut self.slots {
            slot.word.watch(slot.editor.is_some());
            if slot.instance.crashed() {
                if !self.errors.get(id).is_some_and(|e| e.starts_with(CRASHED)) {
                    let place = if matches!(slot.process, Process::Track(_)) { "its track's plugin process" } else { "its process" };
                    self.errors.insert(*id, format!("{CRASHED}: {place} stopped. Reload to start it again."));
                }
                continue;
            }
            if let (Some(desktop), Some(editor)) = (&self.desktop, &slot.editor)
                && let Some((w, h)) = slot.instance.take_resize()
            {
                desktop.resize(editor.window, w, h, editor.resizable);
            }
            if now >= slot.next_idle || slot.editor.is_some() {
                events.clear();
                let wait = slot.instance.idle(&mut events);
                slot.word.set_tail(slot.instance.tail());
                if !events.is_empty() {
                    slot.word.stir();
                }
                if slot.settling.take_if(|until| now > *until).is_none() && slot.settling.is_some() {
                    events.retain(|e| matches!(e, PluginEvent::Restart));
                }
                if now < slot.told_until {
                    events.retain(|e| !matches!(e, PluginEvent::Preset(_)));
                } else if events.iter().any(|e| matches!(e, PluginEvent::Preset(_))) {
                    // How it sets its parameters for that may yet be to come.
                    slot.told(SETTLES);
                } else if slot.left_preset(&events, now) {
                    events.push(PluginEvent::Preset(None));
                }
                for event in &events {
                    match event {
                        PluginEvent::Value { id: pid, plain } => {
                            slot.pushed.insert(*pid, *plain);
                        }
                        PluginEvent::Restart => {
                            if self.latencies.get(id).is_some_and(|l| *l != slot.instance.latency()) {
                                restarts.push(*id);
                            }
                        }
                        PluginEvent::Rescan | PluginEvent::Preset(_) => {}
                    }
                    out.push((*id, event.clone()));
                }
                let wait = wait.unwrap_or(Duration::from_millis(250));
                slot.next_idle = now + wait;
                if slot.editor.is_some() && slot.instance.editor_closed() {
                    slot.editor = None;
                }
            }
            let wait = slot.next_idle.saturating_duration_since(now);
            next = Some(next.map_or(wait, |n| n.min(wait)));
        }
        // Editors in plugin processes show while mms (or one of them) is the app in front, and hide
        // behind any other, as mms's own do.
        #[cfg(target_os = "macos")]
        {
            let hosts: Vec<_> = self.hosts.values().filter_map(|h| h.upgrade()).collect();
            if !hosts.is_empty() {
                let front = window::front_process();
                let ours = front.is_some_and(|p| p == std::process::id() || hosts.iter().any(|h| h.pid() == p));
                for host in &hosts {
                    host.show_editors(ours);
                }
            }
        }
        // The plugin stays as it is, its editor open: the engine lets go of its processor, and it
        // is then activated again with its new latency, which compensation follows. A restart asked
        // for too soon after the last waits for its turn, and follows the latency it has then.
        for id in restarts {
            let turn = self.restarted.get(&id).map_or(now, |t| *t + RESTART_GAP);
            self.deferred.entry(id).or_insert(turn);
        }
        let due: Vec<Uid> = self.deferred.iter().filter(|(_, turn)| **turn <= now).map(|(id, _)| *id).collect();
        for id in due {
            self.deferred.remove(&id);
            self.restarted.insert(id, now);
            self.restarting.insert(id);
        }
        if let Some(turn) = self.deferred.values().min() {
            let wait = turn.saturating_duration_since(now);
            next = Some(next.map_or(wait, |n| n.min(wait)));
        }
        // A restart is finished by the engine's next look at the project (see `processor`).
        if !self.restarting.is_empty() {
            next = Some(next.map_or(RESTART_POLL, |n| n.min(RESTART_POLL)));
        }
        (out, next)
    }

    /// The plugins waiting to be activated again: the engine leaves them out of what it plays
    /// until `processor` gives them a new processor.
    pub fn restarting(&self) -> impl Iterator<Item = Uid> + '_ {
        self.restarting.iter().copied()
    }

    pub fn push_params(&mut self, project: &Project, playhead: f64) {
        for track in project.with_master() {
            for device in track.devices.iter().filter(|d| d.plugin.is_some()) {
                self.push(device.id, live_params(track, device, playhead));
            }
        }
    }

    /// Sets those parameters of a plugin that are to be something else than it was last told.
    fn push(&mut self, id: Uid, values: impl IntoIterator<Item = (u32, f64)>) {
        let Some(slot) = self.slots.get_mut(&id) else { return };
        for (param, plain) in values {
            let previous = slot.pushed.insert(param, plain);
            if previous.is_some_and(|p| (p - plain).abs() > 1e-9) {
                slot.instance.set_param(param, plain);
                // It may move others along.
                slot.told(SETTLES);
            }
        }
    }

    pub fn with_states(&mut self, project: &Project) -> Project {
        let mut project = project.clone();
        for track in project.tracks.iter_mut().chain(std::iter::once(&mut project.master)) {
            for device in &mut track.devices {
                let (Some(plugin), Some(slot)) = (&mut device.plugin, self.slots.get_mut(&device.id)) else {
                    continue;
                };
                if let Some(state) = slot.instance.save_state() {
                    plugin.state = Some(state.into());
                }
            }
        }
        project
    }

    pub fn loaded(&self, id: Uid) -> bool {
        self.slots.contains_key(&id)
    }

    /// The state a loaded plugin is in.
    pub fn state(&mut self, id: Uid) -> Option<Vec<u8>> {
        self.slots.get_mut(&id)?.instance.save_state()
    }

    /// Puts a plugin into `state`, as someone else has it, now or when it loads. Its parameters
    /// take the project's values after it (see `push_params`), which are newer than it.
    pub fn set_state(&mut self, id: Uid, state: &Arc<[u8]>) {
        let Some(slot) = self.slots.get_mut(&id) else {
            self.graveyard.insert(id, state.clone());
            return;
        };
        if slot.instance.load_state(state) {
            slot.word.stir();
            slot.pushed = slot.instance.params().into_iter().map(|p| (p.id, p.value)).collect();
            slot.settling = Some(Instant::now() + SETTLES);
            slot.told(SETTLES);
        }
    }

    /// Has the plugin of the device `id` do `what`, a preset's loading: gives the state it was in
    /// before, which it is put back into should that fail. What it says of its parameters from then
    /// on is the preset's doing.
    fn set_to(&mut self, id: Uid, what: impl FnOnce(&mut dyn Instance) -> Result<(), String>) -> Result<Vec<u8>, String> {
        let slot = self.slots.get_mut(&id).ok_or("The plugin isn't loaded")?;
        if slot.instance.crashed() {
            return Err("The plugin crashed".into());
        }
        let before = slot.instance.save_state().ok_or("The plugin doesn't tell its state")?;
        let done = what(&mut *slot.instance);
        if done.is_err() {
            slot.instance.load_state(&before);
        }
        slot.word.stir();
        slot.pushed = slot.instance.params().into_iter().map(|p| (p.id, p.value)).collect();
        slot.settling = None;
        slot.told(SETTLES);
        done.map(|()| before)
    }

    /// Puts a plugin into the state a preset has (see `set_to`).
    pub fn load_state(&mut self, id: Uid, state: &[u8]) -> Result<Vec<u8>, String> {
        self.set_to(id, |plugin| plugin.load_state(state).then_some(()).ok_or_else(|| "The plugin didn't take it".into()))
    }

    /// Sets a plugin to one of the presets it offers (see `set_to`).
    pub fn load_offered(&mut self, id: Uid, preset: &Origin) -> Result<Vec<u8>, String> {
        self.set_to(id, |plugin| plugin.load_offered(preset))
    }

    /// Unloads every plugin, for a project going into the background. Says what state each was
    /// in, and the states of the plugins it was keeping for an undo, so `restore` can bring them back.
    pub fn unload_all(&mut self) -> HashMap<Uid, Arc<[u8]>> {
        let ids: Vec<Uid> = self.slots.keys().copied().collect();
        for id in ids {
            self.close_editor(id);
            if let Some(mut slot) = self.slots.remove(&id)
                && let Some(state) = slot.instance.save_state()
            {
                self.graveyard.insert(id, state.into());
            }
        }
        self.errors.clear();
        self.latencies.clear();
        self.restarting.clear();
        self.deferred.clear();
        self.loaders.release_unused();
        std::mem::take(&mut self.graveyard)
    }

    /// The states `unload_all` gave, for the project coming back to the front: its plugins load in
    /// them as they are needed again.
    pub fn restore(&mut self, states: HashMap<Uid, Arc<[u8]>>) {
        self.graveyard = states;
    }

    /// Has whatever a plugin says from now on be of its own doing.
    #[cfg(test)]
    pub fn stand_still(&mut self, id: Uid) {
        let slot = self.slots.get_mut(&id).unwrap();
        (slot.told_until, slot.settling, slot.next_idle) = (Instant::now(), None, Instant::now());
    }

    pub fn rescan_params(&mut self, id: Uid) -> Option<Vec<ParamInfo>> {
        self.slots.get_mut(&id).map(|s| s.instance.params())
    }
}
