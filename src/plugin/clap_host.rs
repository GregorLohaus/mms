use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use clap_sys::audio_buffer::clap_audio_buffer;
use clap_sys::entry::clap_plugin_entry;
use clap_sys::events::*;
use clap_sys::ext::audio_ports::*;
use clap_sys::ext::gui::*;
use clap_sys::ext::latency::*;
use clap_sys::ext::log::*;
use clap_sys::ext::note_ports::*;
use clap_sys::ext::params::*;
use clap_sys::ext::posix_fd_support::*;
use clap_sys::ext::preset_load::*;
use clap_sys::ext::state::*;
use clap_sys::ext::tail::*;
use clap_sys::ext::thread_check::*;
use clap_sys::ext::timer_support::*;
use clap_sys::factory::plugin_factory::*;
use clap_sys::factory::preset_discovery::*;
use clap_sys::fixedpoint::CLAP_BEATTIME_FACTOR;
use clap_sys::host::clap_host;
use clap_sys::id::clap_id;
use clap_sys::plugin::clap_plugin;
use clap_sys::plugin_features::CLAP_PLUGIN_FEATURE_INSTRUMENT;
use clap_sys::process::clap_process;
use clap_sys::stream::{clap_istream, clap_ostream};
use clap_sys::timestamp::clap_timestamp;
use clap_sys::universal_plugin_id::clap_universal_plugin_id;
use clap_sys::version::CLAP_VERSION;

use super::offered::{self, Offered, Origin};
use super::window::{self, Desktop};
use super::{Editor, Instance, NoteTracker, ParamInfo, ParamTracker, PluginEvent, PluginInfo, Port, Waker};
use crate::audio::dsp::{Block, Context, Expression, ExpressionBuffer, ExpressionKind, NoteOn, PluginProcessor, SLICE};
use crate::model::PluginFormat;

thread_local! {
    static AUDIO_THREAD: Cell<bool> = const { Cell::new(false) };
}

fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

fn name_from(buf: &[c_char]) -> String {
    let bytes: Vec<u8> = buf.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

struct Module {
    _lib: libloading::Library,
    entry: *const clap_plugin_entry,
    factory: *const clap_plugin_factory,
}

unsafe impl Send for Module {}
unsafe impl Sync for Module {}

impl Drop for Module {
    fn drop(&mut self) {
        unsafe {
            if let Some(deinit) = (*self.entry).deinit {
                deinit();
            }
        }
    }
}

/// On macOS a `.clap` is a bundle directory; the loadable binary sits in Contents/MacOS.
fn binary_path(path: &Path) -> PathBuf {
    if !path.is_dir() {
        return path.to_path_buf();
    }
    let dir = path.join("Contents").join("MacOS");
    let named = path.file_stem().map(|stem| dir.join(stem));
    match named.filter(|p| p.is_file()) {
        Some(p) => p,
        None => std::fs::read_dir(&dir).ok().and_then(|d| d.flatten().map(|e| e.path()).find(|p| p.is_file())).unwrap_or(dir),
    }
}

fn load_module(path: &Path) -> Result<Module, String> {
    unsafe {
        let lib = super::open_library(&binary_path(path))?;
        let entry = *lib
            .get::<*const clap_plugin_entry>(b"clap_entry\0")
            .map_err(|e| e.to_string())?;
        if entry.is_null() {
            return Err("clap_entry is null".into());
        }
        let c_path = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let init = (*entry).init.ok_or("Missing init")?;
        if !init(c_path.as_ptr()) {
            return Err("Plugin entry init failed".into());
        }
        let get_factory = (*entry).get_factory.ok_or("Missing get_factory")?;
        let factory = get_factory(CLAP_PLUGIN_FACTORY_ID.as_ptr()) as *const clap_plugin_factory;
        if factory.is_null() {
            if let Some(deinit) = (*entry).deinit {
                deinit();
            }
            return Err("No plugin factory".into());
        }
        Ok(Module {
            _lib: lib,
            entry,
            factory,
        })
    }
}

pub fn scan(path: &Path) -> Result<Vec<PluginInfo>, String> {
    let module = load_module(path)?;
    let mut infos = Vec::new();
    unsafe {
        let f = &*module.factory;
        let count = f.get_plugin_count.map_or(0, |c| c(module.factory));
        for i in 0..count {
            let Some(get) = f.get_plugin_descriptor else { break };
            let d = get(module.factory, i);
            if d.is_null() {
                continue;
            }
            let d = &*d;
            let mut instrument = false;
            if !d.features.is_null() {
                let mut p = d.features;
                while !(*p).is_null() {
                    let feature = CStr::from_ptr(*p);
                    if feature == CLAP_PLUGIN_FEATURE_INSTRUMENT {
                        instrument = true;
                    }
                    p = p.add(1);
                }
            }
            infos.push(PluginInfo {
                format: PluginFormat::Clap,
                id: cstr(d.id),
                name: cstr(d.name),
                vendor: cstr(d.vendor),
                path: path.to_path_buf(),
                instrument,
            });
        }
    }
    Ok(infos)
}

/// The presets there are for the plugin `id`, asked of the plugins' preset discovery in `path`.
/// Runs their code: see `offered::ask`.
pub fn presets(path: &Path, id: &str) -> Result<Vec<Offered>, String> {
    let module = load_module(path)?;
    unsafe {
        let Some(get) = (*module.entry).get_factory else { return Ok(Vec::new()) };
        let factory = [CLAP_PRESET_DISCOVERY_FACTORY_ID, CLAP_PRESET_DISCOVERY_FACTORY_ID_COMPAT].iter().find_map(|f| get(f.as_ptr()).cast::<clap_preset_discovery_factory>().as_ref());
        Ok(factory.map_or_else(Vec::new, |f| discover(f, id)))
    }
}

/// Where a provider says presets are, and in files of which extensions: any, without one.
#[derive(Default)]
struct Declared {
    extensions: Vec<String>,
    locations: Vec<(String, Option<PathBuf>)>,
}

unsafe extern "C" fn declare_filetype(indexer: *const clap_preset_discovery_indexer, filetype: *const clap_preset_discovery_filetype) -> bool {
    let extension = cstr(unsafe { (*filetype).file_extension });
    unsafe { &mut *(*indexer).indexer_data.cast::<Declared>() }.extensions.push(extension);
    true
}

unsafe extern "C" fn declare_location(indexer: *const clap_preset_discovery_indexer, location: *const clap_preset_discovery_location) -> bool {
    let location = unsafe { &*location };
    let file = match location.kind {
        CLAP_PRESET_DISCOVERY_LOCATION_FILE if !location.location.is_null() => Some(cstr(location.location).into()),
        CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN => None,
        _ => return false,
    };
    unsafe { &mut *(*indexer).indexer_data.cast::<Declared>() }.locations.push((cstr(location.name), file));
    true
}

unsafe extern "C" fn declare_soundpack(_indexer: *const clap_preset_discovery_indexer, _soundpack: *const clap_preset_discovery_soundpack) -> bool {
    true
}

unsafe extern "C" fn indexer_extension(_indexer: *const clap_preset_discovery_indexer, _id: *const c_char) -> *const c_void {
    ptr::null()
}

/// A preset as a provider tells of it.
#[derive(Default)]
struct Told {
    name: String,
    key: Option<String>,
    plugins: Vec<String>,
    about: Vec<String>,
    features: Vec<String>,
}

/// What a provider tells goes to the preset it began last.
unsafe fn told<'a>(receiver: *const clap_preset_discovery_metadata_receiver) -> &'a mut Vec<Told> {
    unsafe { &mut *(*receiver).receiver_data.cast() }
}

unsafe extern "C" fn told_error(_receiver: *const clap_preset_discovery_metadata_receiver, _os: i32, message: *const c_char) {
    eprintln!("[clap] {}", cstr(message));
}

unsafe extern "C" fn told_preset(receiver: *const clap_preset_discovery_metadata_receiver, name: *const c_char, key: *const c_char) -> bool {
    let key = (!key.is_null()).then(|| cstr(key));
    unsafe { told(receiver) }.push(Told { name: cstr(name), key, ..Default::default() });
    true
}

unsafe extern "C" fn told_plugin(receiver: *const clap_preset_discovery_metadata_receiver, id: *const clap_universal_plugin_id) {
    let (abi, id) = unsafe { (cstr((*id).abi), cstr((*id).id)) };
    if let Some(preset) = unsafe { told(receiver) }.last_mut().filter(|_| abi == "clap") {
        preset.plugins.push(id);
    }
}

unsafe extern "C" fn told_about(receiver: *const clap_preset_discovery_metadata_receiver, text: *const c_char) {
    if let Some(preset) = unsafe { told(receiver) }.last_mut() {
        preset.about.push(cstr(text));
    }
}

unsafe extern "C" fn told_feature(receiver: *const clap_preset_discovery_metadata_receiver, feature: *const c_char) {
    if let Some(preset) = unsafe { told(receiver) }.last_mut() {
        preset.features.push(cstr(feature));
    }
}

unsafe extern "C" fn told_id(_receiver: *const clap_preset_discovery_metadata_receiver, _id: *const c_char) {}
unsafe extern "C" fn told_flags(_receiver: *const clap_preset_discovery_metadata_receiver, _flags: u32) {}
unsafe extern "C" fn told_times(_receiver: *const clap_preset_discovery_metadata_receiver, _made: clap_timestamp, _changed: clap_timestamp) {}
unsafe extern "C" fn told_extra(_receiver: *const clap_preset_discovery_metadata_receiver, _key: *const c_char, _value: *const c_char) {}

unsafe fn discover(factory: &clap_preset_discovery_factory, id: &str) -> Vec<Offered> {
    let mut presets = Vec::new();
    let mut declared = Declared::default();
    let mut indexer = clap_preset_discovery_indexer {
        clap_version: CLAP_VERSION,
        name: HOST_NAME.as_ptr(),
        vendor: HOST_VENDOR.as_ptr(),
        url: HOST_URL.as_ptr(),
        version: HOST_VERSION.as_ptr(),
        indexer_data: ptr::null_mut(),
        declare_filetype: Some(declare_filetype),
        declare_location: Some(declare_location),
        declare_soundpack: Some(declare_soundpack),
        get_extension: Some(indexer_extension),
    };
    indexer.indexer_data = (&raw mut declared).cast();
    let (Some(count), Some(descriptor), Some(create)) = (factory.count, factory.get_descriptor, factory.create) else { return presets };
    unsafe {
        for i in 0..count(factory) {
            let Some(d) = descriptor(factory, i).as_ref() else { continue };
            let Some(provider) = create(factory, &indexer, d.id).as_ref() else { continue };
            *indexer.indexer_data.cast::<Declared>() = Declared::default();
            if provider.init.is_some_and(|init| init(provider)) {
                let Declared { extensions, locations } = std::mem::take(&mut *indexer.indexer_data.cast::<Declared>());
                for (name, root) in &locations {
                    // Told apart by where they are, where they are in more than one place.
                    let place = if locations.len() > 1 { name.as_str() } else { "" };
                    presets.extend(presets_in(provider, root.as_deref(), &extensions, place, id));
                }
            }
            if let Some(destroy) = provider.destroy {
                destroy(provider);
            }
        }
    }
    offered::in_order(presets)
}

/// The presets for the plugin `id` a provider knows in `root`, or in the plugin without one.
unsafe fn presets_in(provider: &clap_preset_discovery_provider, root: Option<&Path>, extensions: &[String], place: &str, id: &str) -> Vec<Offered> {
    let Some(ask) = provider.get_metadata else { return Vec::new() };
    let mut files = Vec::new();
    match root {
        None => files.push(None),
        Some(root) if root.is_dir() => {
            let any = extensions.iter().all(|e| e.is_empty());
            let wanted = |p: &Path| p.is_file() && (any || extensions.iter().any(|e| e.eq_ignore_ascii_case(super::scan::extension(p))));
            let mut found = Vec::new();
            super::scan::collect(root, &wanted, offered::DEPTH, &mut found);
            files.extend(found.into_iter().map(Some));
        }
        Some(root) => files.push(Some(root.to_path_buf())),
    }
    let mut presets = Vec::new();
    for file in files {
        let Ok(location) = file.as_ref().map(|f| CString::new(f.to_string_lossy().as_bytes())).transpose() else { continue };
        let mut all: Vec<Told> = Vec::new();
        let receiver = clap_preset_discovery_metadata_receiver {
            receiver_data: (&raw mut all).cast(),
            on_error: Some(told_error),
            begin_preset: Some(told_preset),
            add_plugin_id: Some(told_plugin),
            set_soundpack_id: Some(told_id),
            set_flags: Some(told_flags),
            add_creator: Some(told_about),
            set_description: Some(told_about),
            set_timestamps: Some(told_times),
            add_feature: Some(told_feature),
            add_extra_info: Some(told_extra),
        };
        let kind = if location.is_some() { CLAP_PRESET_DISCOVERY_LOCATION_FILE } else { CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN };
        if !unsafe { ask(provider, kind, location.as_ref().map_or(ptr::null(), |l| l.as_ptr()), &receiver) } {
            continue;
        }
        let mut group = vec![place.to_string()];
        if let (Some(file), Some(root)) = (&file, root) {
            group.push(offered::grouped(file, root, 0));
            if all.len() > 1 {
                group.push(offered::stem(file));
            }
        }
        group.retain(|g| !g.is_empty());
        let group = group.join("/");
        presets.extend(all.into_iter().filter(|t| t.plugins.iter().any(|p| p == id)).map(|mut t| {
            t.about.push(t.features.join(", "));
            t.about.retain(|a| !a.trim().is_empty());
            Offered {
                name: if t.name.trim().is_empty() { file.as_deref().map_or_else(|| "Untitled".into(), offered::stem) } else { t.name },
                group: group.clone(),
                about: t.about.join("\n"),
                origin: Origin::Clap { file: file.as_ref().map(|f| f.to_string_lossy().into_owned()), key: t.key },
            }
        }));
    }
    presets
}

struct Timer {
    id: clap_id,
    period: Duration,
    next: Instant,
}

struct HostData {
    main_thread: ThreadId,
    callback: AtomicBool,
    /// The plugin asked to be restarted (its latency changed, say).
    restart: AtomicBool,
    rescan: AtomicBool,
    flush: AtomicBool,
    /// The plugin asked to be run, which one that rests isn't.
    process: AtomicBool,
    resize: Mutex<Option<(u32, u32)>>,
    closed: AtomicBool,
    fds: Mutex<Vec<(i32, clap_posix_fd_flags)>>,
    timers: Mutex<Vec<Timer>>,
    next_timer: AtomicU32,
    /// Why the last preset didn't load.
    refused: Mutex<Option<String>>,
    /// The preset it says it has loaded.
    preset: Mutex<Option<Origin>>,
    waker: Waker,
}

struct Host {
    raw: clap_host,
    data: HostData,
}

unsafe fn host_data<'a>(host: *const clap_host) -> &'a HostData {
    unsafe { &(*((*host).host_data as *const Host)).data }
}

unsafe extern "C" fn get_extension(_host: *const clap_host, id: *const c_char) -> *const c_void {
    let id = unsafe { CStr::from_ptr(id) };
    if id == CLAP_EXT_LOG {
        &HOST_LOG as *const _ as *const c_void
    } else if id == CLAP_EXT_THREAD_CHECK {
        &HOST_THREAD_CHECK as *const _ as *const c_void
    } else if id == CLAP_EXT_PARAMS {
        &HOST_PARAMS as *const _ as *const c_void
    } else if id == CLAP_EXT_GUI {
        &HOST_GUI as *const _ as *const c_void
    } else if id == CLAP_EXT_POSIX_FD_SUPPORT {
        &HOST_FD as *const _ as *const c_void
    } else if id == CLAP_EXT_TIMER_SUPPORT {
        &HOST_TIMER as *const _ as *const c_void
    } else if id == CLAP_EXT_STATE {
        &HOST_STATE as *const _ as *const c_void
    } else if id == CLAP_EXT_AUDIO_PORTS {
        &HOST_AUDIO_PORTS as *const _ as *const c_void
    } else if id == CLAP_EXT_NOTE_PORTS {
        &HOST_NOTE_PORTS as *const _ as *const c_void
    } else if id == CLAP_EXT_LATENCY {
        &HOST_LATENCY as *const _ as *const c_void
    } else if id == CLAP_EXT_PRESET_LOAD || id == CLAP_EXT_PRESET_LOAD_COMPAT {
        &HOST_PRESET_LOAD as *const _ as *const c_void
    } else {
        ptr::null()
    }
}

unsafe extern "C" fn request_restart(host: *const clap_host) {
    let data = unsafe { host_data(host) };
    data.restart.store(true, Ordering::Release);
    (data.waker)();
}

/// Plugins call this while being activated, after which mms reads their latency anyway; a change
/// while active comes as `request_restart`.
unsafe extern "C" fn latency_changed(_host: *const clap_host) {}

static HOST_LATENCY: clap_host_latency = clap_host_latency { changed: Some(latency_changed) };

unsafe extern "C" fn preset_refused(host: *const clap_host, _kind: clap_preset_discovery_location_kind, _location: *const c_char, _key: *const c_char, _os: i32, message: *const c_char) {
    *unsafe { host_data(host) }.refused.lock().unwrap() = Some(cstr(message));
}

unsafe extern "C" fn preset_loaded(host: *const clap_host, kind: clap_preset_discovery_location_kind, location: *const c_char, key: *const c_char) {
    let data = unsafe { host_data(host) };
    let text = |s: *const c_char| Some(cstr(s)).filter(|s| !s.is_empty());
    let file = text(location).filter(|_| kind == CLAP_PRESET_DISCOVERY_LOCATION_FILE);
    *data.preset.lock().unwrap() = Some(Origin::Clap { file, key: text(key) });
    (data.waker)();
}

static HOST_PRESET_LOAD: clap_host_preset_load = clap_host_preset_load { on_error: Some(preset_refused), loaded: Some(preset_loaded) };

unsafe extern "C" fn request_process(host: *const clap_host) {
    unsafe { host_data(host) }.process.store(true, Ordering::Release);
}

unsafe extern "C" fn request_callback(host: *const clap_host) {
    let data = unsafe { host_data(host) };
    data.callback.store(true, Ordering::Release);
    (data.waker)();
}

unsafe extern "C" fn log(_host: *const clap_host, severity: clap_log_severity, msg: *const c_char) {
    if severity >= CLAP_LOG_WARNING {
        eprintln!("[clap] {}", cstr(msg));
    }
}

unsafe extern "C" fn is_main_thread(host: *const clap_host) -> bool {
    unsafe { host_data(host) }.main_thread == std::thread::current().id()
}

unsafe extern "C" fn is_audio_thread(_host: *const clap_host) -> bool {
    AUDIO_THREAD.with(|a| a.get())
}

unsafe extern "C" fn params_rescan(host: *const clap_host, _flags: clap_param_rescan_flags) {
    unsafe { host_data(host) }.rescan.store(true, Ordering::Release);
}

unsafe extern "C" fn params_clear(_host: *const clap_host, _id: clap_id, _flags: clap_param_clear_flags) {}

unsafe extern "C" fn params_request_flush(host: *const clap_host) {
    let data = unsafe { host_data(host) };
    data.flush.store(true, Ordering::Release);
    // While it is active that is done by running it.
    data.process.store(true, Ordering::Release);
    (data.waker)();
}

unsafe extern "C" fn gui_resize_hints_changed(_host: *const clap_host) {}

unsafe extern "C" fn gui_request_resize(host: *const clap_host, width: u32, height: u32) -> bool {
    let data = unsafe { host_data(host) };
    *data.resize.lock().unwrap() = Some((width, height));
    (data.waker)();
    true
}

unsafe extern "C" fn gui_request_show(_host: *const clap_host) -> bool {
    false
}

unsafe extern "C" fn gui_request_hide(_host: *const clap_host) -> bool {
    false
}

unsafe extern "C" fn gui_closed(host: *const clap_host, _was_destroyed: bool) {
    unsafe { host_data(host) }.closed.store(true, Ordering::Release);
}

unsafe extern "C" fn register_fd(host: *const clap_host, fd: i32, flags: clap_posix_fd_flags) -> bool {
    let mut fds = unsafe { host_data(host) }.fds.lock().unwrap();
    fds.retain(|(f, _)| *f != fd);
    fds.push((fd, flags));
    true
}

unsafe extern "C" fn modify_fd(host: *const clap_host, fd: i32, flags: clap_posix_fd_flags) -> bool {
    let mut fds = unsafe { host_data(host) }.fds.lock().unwrap();
    match fds.iter_mut().find(|(f, _)| *f == fd) {
        Some(entry) => {
            entry.1 = flags;
            true
        }
        None => false,
    }
}

unsafe extern "C" fn unregister_fd(host: *const clap_host, fd: i32) -> bool {
    let mut fds = unsafe { host_data(host) }.fds.lock().unwrap();
    let before = fds.len();
    fds.retain(|(f, _)| *f != fd);
    fds.len() != before
}

unsafe extern "C" fn register_timer(host: *const clap_host, period_ms: u32, timer_id: *mut clap_id) -> bool {
    let data = unsafe { host_data(host) };
    let id = data.next_timer.fetch_add(1, Ordering::Relaxed);
    let period = Duration::from_millis(period_ms.max(1) as u64);
    data.timers.lock().unwrap().push(Timer {
        id,
        period,
        next: Instant::now() + period,
    });
    unsafe { *timer_id = id };
    (data.waker)();
    true
}

unsafe extern "C" fn unregister_timer(host: *const clap_host, timer_id: clap_id) -> bool {
    let mut timers = unsafe { host_data(host) }.timers.lock().unwrap();
    let before = timers.len();
    timers.retain(|t| t.id != timer_id);
    timers.len() != before
}

unsafe extern "C" fn state_mark_dirty(_host: *const clap_host) {}

unsafe extern "C" fn audio_ports_is_rescan_flag_supported(_host: *const clap_host, _flag: u32) -> bool {
    false
}

unsafe extern "C" fn audio_ports_rescan(_host: *const clap_host, _flags: u32) {}

unsafe extern "C" fn note_ports_supported_dialects(_host: *const clap_host) -> clap_note_dialect {
    CLAP_NOTE_DIALECT_CLAP | CLAP_NOTE_DIALECT_MIDI
}

unsafe extern "C" fn note_ports_rescan(_host: *const clap_host, _flags: u32) {}

static HOST_LOG: clap_host_log = clap_host_log { log: Some(log) };
static HOST_THREAD_CHECK: clap_host_thread_check = clap_host_thread_check {
    is_main_thread: Some(is_main_thread),
    is_audio_thread: Some(is_audio_thread),
};
static HOST_PARAMS: clap_host_params = clap_host_params {
    rescan: Some(params_rescan),
    clear: Some(params_clear),
    request_flush: Some(params_request_flush),
};
static HOST_GUI: clap_host_gui = clap_host_gui {
    resize_hints_changed: Some(gui_resize_hints_changed),
    request_resize: Some(gui_request_resize),
    request_show: Some(gui_request_show),
    request_hide: Some(gui_request_hide),
    closed: Some(gui_closed),
};
static HOST_FD: clap_host_posix_fd_support = clap_host_posix_fd_support {
    register_fd: Some(register_fd),
    modify_fd: Some(modify_fd),
    unregister_fd: Some(unregister_fd),
};
static HOST_TIMER: clap_host_timer_support = clap_host_timer_support {
    register_timer: Some(register_timer),
    unregister_timer: Some(unregister_timer),
};
static HOST_STATE: clap_host_state = clap_host_state {
    mark_dirty: Some(state_mark_dirty),
};
static HOST_AUDIO_PORTS: clap_host_audio_ports = clap_host_audio_ports {
    is_rescan_flag_supported: Some(audio_ports_is_rescan_flag_supported),
    rescan: Some(audio_ports_rescan),
};
static HOST_NOTE_PORTS: clap_host_note_ports = clap_host_note_ports {
    supported_dialects: Some(note_ports_supported_dialects),
    rescan: Some(note_ports_rescan),
};

const HOST_NAME: &CStr = c"mms";
const HOST_VENDOR: &CStr = c"mms";
const HOST_URL: &CStr = c"";
const HOST_VERSION: &CStr = c"0.1.0";

struct Inner {
    plugin: *const clap_plugin,
    host: Box<Host>,
    active: AtomicBool,
    _module: Arc<Module>,
}

unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

impl Inner {
    fn ext<T>(&self, id: &CStr) -> Option<&T> {
        unsafe {
            let get = (*self.plugin).get_extension?;
            let p = get(self.plugin, id.as_ptr()) as *const T;
            p.as_ref()
        }
    }

    fn deactivate(&self) {
        if self.active.swap(false, Ordering::AcqRel) {
            unsafe {
                if let Some(f) = (*self.plugin).deactivate {
                    f(self.plugin);
                }
            }
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.deactivate();
        unsafe {
            if let Some(destroy) = (*self.plugin).destroy {
                destroy(self.plugin);
            }
        }
    }
}

#[derive(Default)]
pub struct Loader {
    modules: HashMap<PathBuf, Arc<Module>>,
}

impl Loader {
    /// Lets go of the libraries no instance uses any more, so they are shut down and, but on macOS, unloaded.
    pub fn release_unused(&mut self) {
        self.modules.retain(|_, m| Arc::strong_count(m) > 1);
    }

    pub fn instantiate(&mut self, path: &Path, id: &str, waker: Waker) -> Result<Box<dyn Instance>, String> {
        let module = match self.modules.get(path) {
            Some(m) => m.clone(),
            None => {
                let m = Arc::new(load_module(path)?);
                self.modules.insert(path.to_path_buf(), m.clone());
                m
            }
        };
        let mut host = Box::new(Host {
            raw: clap_host {
                clap_version: CLAP_VERSION,
                host_data: ptr::null_mut(),
                name: HOST_NAME.as_ptr(),
                vendor: HOST_VENDOR.as_ptr(),
                url: HOST_URL.as_ptr(),
                version: HOST_VERSION.as_ptr(),
                get_extension: Some(get_extension),
                request_restart: Some(request_restart),
                request_process: Some(request_process),
                request_callback: Some(request_callback),
            },
            data: HostData {
                main_thread: std::thread::current().id(),
                callback: AtomicBool::new(false),
                restart: AtomicBool::new(false),
                rescan: AtomicBool::new(false),
                flush: AtomicBool::new(false),
                process: AtomicBool::new(false),
                resize: Mutex::new(None),
                closed: AtomicBool::new(false),
                fds: Mutex::new(Vec::new()),
                timers: Mutex::new(Vec::new()),
                next_timer: AtomicU32::new(1),
                refused: Mutex::new(None),
                preset: Mutex::new(None),
                waker,
            },
        });
        host.raw.host_data = &*host as *const Host as *mut c_void;
        let c_id = CString::new(id).map_err(|e| e.to_string())?;
        let plugin = unsafe {
            let f = &*module.factory;
            let create = f.create_plugin.ok_or("Factory cannot create plugins")?;
            create(module.factory, &host.raw, c_id.as_ptr())
        };
        if plugin.is_null() {
            return Err(format!("Plugin {id} could not be created"));
        }
        let ok = unsafe { (*plugin).init.is_some_and(|init| init(plugin)) };
        if !ok {
            unsafe {
                if let Some(destroy) = (*plugin).destroy {
                    destroy(plugin);
                }
            }
            return Err(format!("Plugin {id} failed to initialize"));
        }
        Ok(Box::new(ClapInstance {
            inner: Arc::new(Inner {
                plugin,
                host,
                active: AtomicBool::new(false),
                _module: module,
            }),
            events: None,
            sample_rate: 0.0,
            gui: false,
            can_resize: false,
        }))
    }
}

struct ClapInstance {
    inner: Arc<Inner>,
    events: Option<rtrb::Consumer<PluginEvent>>,
    sample_rate: f32,
    gui: bool,
    can_resize: bool,
}

struct OStream(Vec<u8>);

unsafe extern "C" fn ostream_write(stream: *const clap_ostream, buffer: *const c_void, size: u64) -> i64 {
    let out = unsafe { &mut *((*stream).ctx as *mut OStream) };
    let bytes = unsafe { std::slice::from_raw_parts(buffer as *const u8, size as usize) };
    out.0.extend_from_slice(bytes);
    size as i64
}

struct IStream<'a> {
    data: &'a [u8],
    pos: usize,
}

unsafe extern "C" fn istream_read(stream: *const clap_istream, buffer: *mut c_void, size: u64) -> i64 {
    let input = unsafe { &mut *((*stream).ctx as *mut IStream) };
    let n = (input.data.len() - input.pos).min(size as usize);
    unsafe {
        ptr::copy_nonoverlapping(input.data.as_ptr().add(input.pos), buffer as *mut u8, n);
    }
    input.pos += n;
    n as i64
}

impl ClapInstance {
    fn gui_ext(&self) -> Option<&clap_plugin_gui> {
        self.inner.ext::<clap_plugin_gui>(CLAP_EXT_GUI)
    }

    fn port_channels(&self, input: bool) -> Vec<u32> {
        let Some(ports) = self.inner.ext::<clap_plugin_audio_ports>(CLAP_EXT_AUDIO_PORTS) else {
            return if input { Vec::new() } else { vec![2] };
        };
        let p = self.inner.plugin;
        unsafe {
            let count = ports.count.map_or(0, |c| c(p, input));
            (0..count)
                .map(|i| {
                    let mut info: clap_audio_port_info = std::mem::zeroed();
                    match ports.get {
                        Some(get) if get(p, i, input, &mut info) => info.channel_count,
                        _ => 2,
                    }
                })
                .collect()
        }
    }

    fn cookies(&self, ids: &[u32]) -> Vec<usize> {
        let mut map = HashMap::new();
        if let Some(params) = self.inner.ext::<clap_plugin_params>(CLAP_EXT_PARAMS) {
            let p = self.inner.plugin;
            unsafe {
                for i in 0..params.count.map_or(0, |c| c(p)) {
                    let mut info: clap_param_info = std::mem::zeroed();
                    if params.get_info.is_some_and(|g| g(p, i, &mut info)) {
                        map.insert(info.id, info.cookie as usize);
                    }
                }
            }
        }
        ids.iter().map(|id| map.get(id).copied().unwrap_or(0)).collect()
    }

    fn midi_only(&self) -> bool {
        let Some(ports) = self.inner.ext::<clap_plugin_note_ports>(CLAP_EXT_NOTE_PORTS) else {
            return false;
        };
        let p = self.inner.plugin;
        unsafe {
            if ports.count.map_or(0, |c| c(p, true)) == 0 {
                return false;
            }
            let mut info: clap_note_port_info = std::mem::zeroed();
            match ports.get {
                Some(get) if get(p, 0, true, &mut info) => {
                    info.supported_dialects & CLAP_NOTE_DIALECT_CLAP == 0
                }
                _ => false,
            }
        }
    }

    fn flush(&mut self, events: &mut Vec<PluginEvent>) {
        let Some(params) = self.inner.ext::<clap_plugin_params>(CLAP_EXT_PARAMS) else { return };
        let Some(flush) = params.flush else { return };
        let mut queue = InQueue::default();
        let mut out = OutQueue::default();
        let in_events = queue.list();
        let out_events = out.list();
        unsafe { flush(self.inner.plugin, &in_events, &out_events) };
        for e in out.events.drain(..) {
            if let OutEvent::Value(id, plain) = e {
                events.push(PluginEvent::Value { id, plain });
            }
        }
    }
}

impl Instance for ClapInstance {
    fn params(&mut self) -> Vec<ParamInfo> {
        let Some(params) = self.inner.ext::<clap_plugin_params>(CLAP_EXT_PARAMS) else {
            return Vec::new();
        };
        let p = self.inner.plugin;
        let mut out = Vec::new();
        unsafe {
            let count = params.count.map_or(0, |c| c(p));
            for i in 0..count {
                let mut info: clap_param_info = std::mem::zeroed();
                if !params.get_info.is_some_and(|g| g(p, i, &mut info)) {
                    continue;
                }
                if info.flags & (CLAP_PARAM_IS_HIDDEN | CLAP_PARAM_IS_READONLY) != 0
                    || info.flags & CLAP_PARAM_IS_AUTOMATABLE == 0
                {
                    continue;
                }
                let mut value = info.default_value;
                if let Some(get) = params.get_value {
                    get(p, info.id, &mut value);
                }
                out.push(ParamInfo {
                    id: info.id,
                    name: name_from(&info.name),
                    min: info.min_value,
                    max: info.max_value,
                    default: info.default_value,
                    value,
                });
            }
        }
        out
    }

    fn processor(&mut self, sample_rate: f32, param_ids: Vec<u32>, send_initial: bool) -> Option<Box<dyn PluginProcessor>> {
        self.inner.deactivate();
        let ok = unsafe {
            (*self.inner.plugin)
                .activate
                .is_some_and(|a| a(self.inner.plugin, sample_rate as f64, 1, SLICE as u32))
        };
        if !ok {
            return None;
        }
        self.inner.active.store(true, Ordering::Release);
        self.sample_rate = sample_rate;
        let inputs = self.port_channels(true);
        let outputs = self.port_channels(false);
        let (tx, rx) = rtrb::RingBuffer::new(4096);
        self.events = Some(rx);
        let cookies = self.cookies(&param_ids);
        Some(Box::new(ClapProcessor::new(
            self.inner.clone(),
            inputs,
            outputs,
            self.midi_only(),
            param_ids.into_iter().zip(cookies).collect(),
            send_initial,
            sample_rate,
            tx,
        )))
    }

    fn latency(&mut self) -> u32 {
        match self.inner.ext::<clap_plugin_latency>(CLAP_EXT_LATENCY).and_then(|l| l.get) {
            Some(get) => unsafe { get(self.inner.plugin) },
            None => 0,
        }
    }

    fn tail(&mut self) -> f64 {
        match self.inner.ext::<clap_plugin_tail>(CLAP_EXT_TAIL).and_then(|t| t.get) {
            Some(get) => super::resting::tail_of(unsafe { get(self.inner.plugin) }, i32::MAX as u32, self.sample_rate),
            None => 0.0,
        }
    }

    fn save_state(&mut self) -> Option<Vec<u8>> {
        let state = self.inner.ext::<clap_plugin_state>(CLAP_EXT_STATE)?;
        let mut out = OStream(Vec::new());
        let stream = clap_ostream {
            ctx: &mut out as *mut OStream as *mut c_void,
            write: Some(ostream_write),
        };
        let ok = unsafe { state.save.is_some_and(|s| s(self.inner.plugin, &stream)) };
        ok.then_some(out.0)
    }

    fn load_state(&mut self, data: &[u8]) -> bool {
        let Some(state) = self.inner.ext::<clap_plugin_state>(CLAP_EXT_STATE) else {
            return false;
        };
        let mut input = IStream { data, pos: 0 };
        let stream = clap_istream {
            ctx: &mut input as *mut IStream as *mut c_void,
            read: Some(istream_read),
        };
        unsafe { state.load.is_some_and(|l| l(self.inner.plugin, &stream)) }
    }

    fn load_offered(&mut self, preset: &Origin) -> Result<(), String> {
        let Origin::Clap { file, key } = preset else { return Err("Not a preset of a CLAP plugin".into()) };
        let ext = self.inner.ext::<clap_plugin_preset_load>(CLAP_EXT_PRESET_LOAD).or_else(|| self.inner.ext(CLAP_EXT_PRESET_LOAD_COMPAT));
        let load = ext.and_then(|e| e.from_location).ok_or("The plugin takes no presets from mms")?;
        let text = |s: &Option<String>| s.as_deref().map(CString::new).transpose().map_err(|e| e.to_string());
        let (location, key) = (text(file)?, text(key)?);
        let at = |s: &Option<CString>| s.as_ref().map_or(ptr::null(), |s| s.as_ptr());
        let kind = if location.is_some() { CLAP_PRESET_DISCOVERY_LOCATION_FILE } else { CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN };
        let refused = &self.inner.host.data.refused;
        refused.lock().unwrap().take();
        if unsafe { load(self.inner.plugin, kind, at(&location), at(&key)) } {
            return Ok(());
        }
        Err(refused.lock().unwrap().take().filter(|why| !why.is_empty()).unwrap_or_else(|| "The plugin didn't take the preset".into()))
    }

    fn has_editor(&mut self) -> bool {
        let Some(gui) = self.gui_ext() else { return false };
        unsafe {
            gui.is_api_supported
                .is_some_and(|f| f(self.inner.plugin, window::CLAP_API.as_ptr(), false))
        }
    }

    fn open_editor(&mut self, desktop: &Desktop, title: &str) -> Result<Editor, String> {
        let gui = *self.gui_ext().ok_or("Plugin has no GUI")?;
        let p = self.inner.plugin;
        unsafe {
            if !gui.create.is_some_and(|c| c(p, window::CLAP_API.as_ptr(), false)) {
                return Err("Plugin could not create its editor".into());
            }
            self.gui = true;
            self.inner.host.data.closed.store(false, Ordering::Release);
            let (mut w, mut h) = (640u32, 480u32);
            if let Some(get_size) = gui.get_size {
                get_size(p, &mut w, &mut h);
            }
            self.can_resize = gui.can_resize.is_some_and(|c| c(p));
            let handle = desktop.create(title, w, h, self.can_resize)?;
            let parent = window::clap_parent(handle);
            if !gui.set_parent.is_some_and(|s| s(p, &parent)) {
                desktop.destroy(handle);
                self.close_editor();
                return Err("Plugin refused the editor window".into());
            }
            if let Some(show) = gui.show {
                show(p);
            }
            Ok(Editor {
                window: handle,
                resizable: self.can_resize,
            })
        }
    }

    fn close_editor(&mut self) {
        if !std::mem::take(&mut self.gui) {
            return;
        }
        if let Some(gui) = self.gui_ext().copied() {
            unsafe {
                if let Some(hide) = gui.hide {
                    hide(self.inner.plugin);
                }
                if let Some(destroy) = gui.destroy {
                    destroy(self.inner.plugin);
                }
            }
        }
    }

    fn editor_resized(&mut self, width: u32, height: u32) -> Option<(u32, u32)> {
        if !self.gui || !self.can_resize {
            return None;
        }
        let gui = *self.gui_ext()?;
        let (mut w, mut h) = (width, height);
        unsafe {
            if let Some(adjust) = gui.adjust_size {
                adjust(self.inner.plugin, &mut w, &mut h);
            }
            if let Some(set) = gui.set_size {
                set(self.inner.plugin, w, h);
            }
        }
        Some((w, h))
    }

    fn take_resize(&mut self) -> Option<(u32, u32)> {
        self.inner.host.data.resize.lock().unwrap().take()
    }

    fn idle(&mut self, events: &mut Vec<PluginEvent>) -> Option<Duration> {
        let inner = self.inner.clone();
        let data = &inner.host.data;
        if data.callback.swap(false, Ordering::AcqRel) {
            unsafe {
                if let Some(f) = (*self.inner.plugin).on_main_thread {
                    f(self.inner.plugin);
                }
            }
        }
        if data.rescan.swap(false, Ordering::AcqRel) {
            events.push(PluginEvent::Rescan);
        }
        if data.restart.swap(false, Ordering::AcqRel) {
            events.push(PluginEvent::Restart);
        }
        events.extend(data.preset.lock().unwrap().take().map(|preset| PluginEvent::Preset(Some(preset))));
        if data.flush.swap(false, Ordering::AcqRel) && !self.inner.active.load(Ordering::Acquire) {
            self.flush(events);
        }
        if let Some(rx) = &mut self.events {
            while let Ok(e) = rx.pop() {
                events.push(e);
            }
        }
        let fds: Vec<(i32, u32)> = data.fds.lock().unwrap().clone();
        if !fds.is_empty()
            && let Some(support) = self.inner.ext::<clap_plugin_posix_fd_support>(CLAP_EXT_POSIX_FD_SUPPORT)
            && let Some(on_fd) = support.on_fd
        {
            use crate::platform::{FD_ERROR, FD_READ, FD_WRITE};
            let wanted: Vec<(i32, u32)> = fds
                .iter()
                .map(|&(fd, flags)| (fd, (if flags & CLAP_POSIX_FD_READ != 0 { FD_READ } else { 0 }) | (if flags & CLAP_POSIX_FD_WRITE != 0 { FD_WRITE } else { 0 })))
                .collect();
            for (fd, ready) in crate::platform::ready_fds(&wanted) {
                let mut flags = 0;
                if ready & FD_READ != 0 {
                    flags |= CLAP_POSIX_FD_READ;
                }
                if ready & FD_WRITE != 0 {
                    flags |= CLAP_POSIX_FD_WRITE;
                }
                if ready & FD_ERROR != 0 {
                    flags |= CLAP_POSIX_FD_ERROR;
                }
                unsafe { on_fd(self.inner.plugin, fd, flags) };
            }
        }
        let now = Instant::now();
        let due: Vec<clap_id> = {
            let mut timers = data.timers.lock().unwrap();
            timers
                .iter_mut()
                .filter(|t| t.next <= now)
                .map(|t| {
                    t.next = now + t.period;
                    t.id
                })
                .collect()
        };
        if !due.is_empty()
            && let Some(support) = self.inner.ext::<clap_plugin_timer_support>(CLAP_EXT_TIMER_SUPPORT)
            && let Some(on_timer) = support.on_timer
        {
            for id in due {
                unsafe { on_timer(self.inner.plugin, id) };
            }
        }
        if data.closed.swap(false, Ordering::AcqRel) {
            self.gui = false;
        }
        let mut wait: Option<Duration> = data
            .timers
            .lock()
            .unwrap()
            .iter()
            .map(|t| t.next.saturating_duration_since(now))
            .min();
        if !data.fds.lock().unwrap().is_empty() || self.gui {
            wait = Some(wait.map_or(Duration::from_millis(10), |w| w.min(Duration::from_millis(10))));
        }
        wait
    }

    fn set_param(&mut self, _id: u32, _plain: f64) {}
}

impl Drop for ClapInstance {
    fn drop(&mut self) {
        self.close_editor();
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
union EventSlot {
    header: clap_event_header,
    note: clap_event_note,
    expression: clap_event_note_expression,
    midi: clap_event_midi,
    param: clap_event_param_value,
    transport: clap_event_transport,
}

struct InQueue {
    events: Vec<EventSlot>,
    len: usize,
}

impl Default for InQueue {
    fn default() -> Self {
        Self {
            events: vec![unsafe { std::mem::zeroed() }; 1024],
            len: 0,
        }
    }
}

unsafe extern "C" fn in_size(list: *const clap_input_events) -> u32 {
    unsafe { (*((*list).ctx as *const InQueue)).len as u32 }
}

unsafe extern "C" fn in_get(list: *const clap_input_events, index: u32) -> *const clap_event_header {
    let q = unsafe { &*((*list).ctx as *const InQueue) };
    if (index as usize) < q.len {
        unsafe { &q.events[index as usize].header }
    } else {
        ptr::null()
    }
}

impl InQueue {
    fn push(&mut self, slot: EventSlot) {
        if self.len < self.events.len() {
            self.events[self.len] = slot;
            self.len += 1;
        }
    }

    fn list(&mut self) -> clap_input_events {
        clap_input_events {
            ctx: self as *mut InQueue as *mut c_void,
            size: Some(in_size),
            get: Some(in_get),
        }
    }
}

enum OutEvent {
    Value(u32, f64),
    Begin(u32),
    End(u32),
}

#[derive(Default)]
struct OutQueue {
    events: Vec<OutEvent>,
}

unsafe extern "C" fn out_push(list: *const clap_output_events, event: *const clap_event_header) -> bool {
    let q = unsafe { &mut *((*list).ctx as *mut OutQueue) };
    let h = unsafe { &*event };
    if h.space_id != CLAP_CORE_EVENT_SPACE_ID || q.events.len() >= q.events.capacity().max(256) {
        return true;
    }
    match h.type_ {
        CLAP_EVENT_PARAM_VALUE => {
            let e = unsafe { &*(event as *const clap_event_param_value) };
            q.events.push(OutEvent::Value(e.param_id, e.value));
        }
        CLAP_EVENT_PARAM_GESTURE_BEGIN => {
            let e = unsafe { &*(event as *const clap_event_param_gesture) };
            q.events.push(OutEvent::Begin(e.param_id));
        }
        CLAP_EVENT_PARAM_GESTURE_END => {
            let e = unsafe { &*(event as *const clap_event_param_gesture) };
            q.events.push(OutEvent::End(e.param_id));
        }
        _ => {}
    }
    true
}

impl OutQueue {
    fn list(&mut self) -> clap_output_events {
        clap_output_events {
            ctx: self as *mut OutQueue as *mut c_void,
            try_push: Some(out_push),
        }
    }
}

impl Port {
    fn buffer(&mut self) -> clap_audio_buffer {
        clap_audio_buffer {
            data32: self.pointers.as_mut_ptr(),
            data64: ptr::null_mut(),
            channel_count: self.pointers.len() as u32,
            latency: 0,
            constant_mask: 0,
        }
    }
}

struct ClapProcessor {
    inner: Arc<Inner>,
    started: bool,
    /// It said that it needn't be run until something comes.
    sleeps: bool,
    notes: NoteTracker,
    params: ParamTracker,
    queue: InQueue,
    out: OutQueue,
    inputs: Vec<Port>,
    outputs: Vec<Port>,
    in_buffers: Vec<clap_audio_buffer>,
    out_buffers: Vec<clap_audio_buffer>,
    midi: bool,
    hold: u64,
    cookies: HashMap<u32, usize>,
    tx: rtrb::Producer<PluginEvent>,
    controls: [[u8; 3]; 64],
    control_count: usize,
    /// Note expression waiting for the next process call, to follow that block's note starts.
    expressions: ExpressionBuffer,
}

unsafe impl Send for ClapProcessor {}

impl ClapProcessor {
    #[allow(clippy::too_many_arguments)]
    fn new(
        inner: Arc<Inner>,
        inputs: Vec<u32>,
        outputs: Vec<u32>,
        midi: bool,
        params: Vec<(u32, usize)>,
        send_initial: bool,
        sample_rate: f32,
        tx: rtrb::Producer<PluginEvent>,
    ) -> Self {
        let param_ids = params.iter().map(|(id, _)| *id).collect();
        let cookies = params.into_iter().collect();
        let mut inputs: Vec<Port> = inputs.into_iter().map(Port::new).collect();
        let mut outputs: Vec<Port> = outputs.into_iter().map(Port::new).collect();
        let in_buffers = inputs.iter_mut().map(|p| p.buffer()).collect();
        let out_buffers = outputs.iter_mut().map(|p| p.buffer()).collect();
        Self {
            inner,
            started: false,
            sleeps: false,
            notes: NoteTracker::default(),
            params: ParamTracker::new(param_ids, send_initial),
            queue: InQueue::default(),
            out: OutQueue {
                events: Vec::with_capacity(512),
            },
            inputs,
            outputs,
            in_buffers,
            out_buffers,
            midi,
            hold: (sample_rate / 4.0) as u64,
            cookies,
            tx,
            controls: [[0; 3]; 64],
            control_count: 0,
            expressions: Default::default(),
        }
    }

    fn note(&mut self, on: bool, pitch: u8, velocity: f32, channel: u8) {
        let header = |size: usize, type_| clap_event_header {
            size: size as u32,
            time: 0,
            space_id: CLAP_CORE_EVENT_SPACE_ID,
            type_,
            flags: 0,
        };
        let slot = if self.midi {
            EventSlot {
                midi: clap_event_midi {
                    header: header(std::mem::size_of::<clap_event_midi>(), CLAP_EVENT_MIDI),
                    port_index: 0,
                    data: [
                        if on { 0x90 } else { 0x80 } | (channel & 15),
                        pitch & 127,
                        if on { ((velocity * 127.0) as u8).clamp(1, 127) } else { 0 },
                    ],
                },
            }
        } else {
            EventSlot {
                note: clap_event_note {
                    header: header(
                        std::mem::size_of::<clap_event_note>(),
                        if on { CLAP_EVENT_NOTE_ON } else { CLAP_EVENT_NOTE_OFF },
                    ),
                    note_id: -1,
                    port_index: 0,
                    channel: channel as i16,
                    key: pitch as i16,
                    velocity: velocity as f64,
                },
            }
        };
        self.queue.push(slot);
    }
}

impl PluginProcessor for ClapProcessor {
    fn process(&mut self, ctx: &Context, notes: &[NoteOn], params: &[f32], buf: &mut Block, key: Option<&Block>) {
        AUDIO_THREAD.with(|a| a.set(true));
        let plugin = self.inner.plugin;
        if !self.started {
            self.started = unsafe { (*plugin).start_processing.is_none_or(|s| s(plugin)) };
            if !self.started {
                return;
            }
        }
        self.queue.len = 0;
        let mut transport: clap_event_transport = unsafe { std::mem::zeroed() };
        transport.header = clap_event_header {
            size: std::mem::size_of::<clap_event_transport>() as u32,
            time: 0,
            space_id: CLAP_CORE_EVENT_SPACE_ID,
            type_: CLAP_EVENT_TRANSPORT,
            flags: 0,
        };
        transport.flags = CLAP_TRANSPORT_HAS_TEMPO
            | CLAP_TRANSPORT_HAS_BEATS_TIMELINE
            | CLAP_TRANSPORT_HAS_TIME_SIGNATURE
            | if ctx.playing { CLAP_TRANSPORT_IS_PLAYING } else { 0 };
        transport.tempo = ctx.tempo;
        transport.song_pos_beats = (ctx.position * CLAP_BEATTIME_FACTOR as f64) as i64;
        transport.tsig_num = 4;
        transport.tsig_denom = 4;
        self.queue.push(EventSlot { transport });

        let mut pending: [(bool, u8, f32, u8); 256] = [(false, 0, 0.0, 0); 256];
        let mut count = 0;
        let mut push = |on: bool, pitch: u8, vel: f32, ch: u8| {
            if count < pending.len() {
                pending[count] = (on, pitch, vel, ch);
                count += 1;
            }
        };
        self.notes.offs(ctx.beat, |p, ch| push(false, p, 0.0, ch));
        let mut ons: [(bool, u8, f32, u8); 256] = [(false, 0, 0.0, 0); 256];
        let mut n_ons = 0;
        self.notes.ons(
            notes,
            |p, ch| push(false, p, 0.0, ch),
            |p, v, ch| {
                if n_ons < ons.len() {
                    ons[n_ons] = (true, p, v, ch);
                    n_ons += 1;
                }
            },
        );
        for &(on, pitch, vel, ch) in pending[..count].iter().chain(ons[..n_ons].iter()) {
            self.note(on, pitch, vel, ch);
        }
        for i in 0..self.expressions.as_slice().len() {
            let e = self.expressions.as_slice()[i];
            let (expression_id, value) = match e.kind {
                ExpressionKind::Pitch => (CLAP_NOTE_EXPRESSION_TUNING, e.value as f64),
                ExpressionKind::Pressure => (CLAP_NOTE_EXPRESSION_PRESSURE, e.value as f64),
                ExpressionKind::Timbre => (CLAP_NOTE_EXPRESSION_BRIGHTNESS, e.value as f64),
                ExpressionKind::Pan => (CLAP_NOTE_EXPRESSION_PAN, (e.value as f64 + 1.0) * 0.5),
            };
            self.queue.push(EventSlot {
                expression: clap_event_note_expression {
                    header: clap_event_header {
                        size: std::mem::size_of::<clap_event_note_expression>() as u32,
                        time: 0,
                        space_id: CLAP_CORE_EVENT_SPACE_ID,
                        type_: CLAP_EVENT_NOTE_EXPRESSION,
                        flags: 0,
                    },
                    expression_id,
                    note_id: -1,
                    port_index: 0,
                    channel: e.channel as i16,
                    key: -1,
                    value,
                },
            });
        }
        self.expressions.clear();
        for i in 0..std::mem::take(&mut self.control_count) {
            let data = self.controls[i];
            self.queue.push(EventSlot {
                midi: clap_event_midi {
                    header: clap_event_header {
                        size: std::mem::size_of::<clap_event_midi>() as u32,
                        time: 0,
                        space_id: CLAP_CORE_EVENT_SPACE_ID,
                        type_: CLAP_EVENT_MIDI,
                        flags: 0,
                    },
                    port_index: 0,
                    data,
                },
            });
        }
        let mut changes: [(u32, f64); 1024] = [(0, 0.0); 1024];
        let mut n_changes = 0;
        self.params.changes(params, ctx.frame, |id, value| {
            if n_changes < changes.len() {
                changes[n_changes] = (id, value);
                n_changes += 1;
            }
        });
        for &(id, value) in &changes[..n_changes] {
            self.queue.push(EventSlot {
                param: clap_event_param_value {
                    header: clap_event_header {
                        size: std::mem::size_of::<clap_event_param_value>() as u32,
                        time: 0,
                        space_id: CLAP_CORE_EVENT_SPACE_ID,
                        type_: CLAP_EVENT_PARAM_VALUE,
                        flags: 0,
                    },
                    param_id: id,
                    cookie: self.cookies.get(&id).copied().unwrap_or(0) as *mut c_void,
                    note_id: -1,
                    port_index: -1,
                    channel: -1,
                    key: -1,
                    value,
                },
            });
        }

        super::fill_inputs(&mut self.inputs, buf, key, ctx.len);

        self.out.events.clear();
        let in_events = self.queue.list();
        let out_events = self.out.list();
        let process = clap_process {
            steady_time: ctx.frame as i64,
            frames_count: ctx.len as u32,
            transport: unsafe { &self.queue.events[0].transport },
            audio_inputs: self.in_buffers.as_ptr(),
            audio_outputs: self.out_buffers.as_mut_ptr(),
            audio_inputs_count: self.in_buffers.len() as u32,
            audio_outputs_count: self.out_buffers.len() as u32,
            in_events: &in_events,
            out_events: &out_events,
        };
        let status = unsafe { (*plugin).process.map_or(0, |p| p(plugin, &process)) };
        self.sleeps = status == clap_sys::process::CLAP_PROCESS_SLEEP;

        if status != clap_sys::process::CLAP_PROCESS_ERROR {
            super::take_outputs(&self.outputs, self.inputs.is_empty(), buf, ctx.len);
        }

        for e in self.out.events.drain(..) {
            match e {
                OutEvent::Value(id, plain) => {
                    self.params.plugin_set(id, plain, ctx.frame + self.hold);
                    let _ = self.tx.push(PluginEvent::Value { id, plain });
                }
                OutEvent::Begin(id) => self.params.plugin_hold(id, u64::MAX),
                OutEvent::End(id) => self.params.plugin_hold(id, ctx.frame + self.hold),
            }
        }
    }

    fn release_all(&mut self) {
        self.notes.release_all();
    }

    fn release_timed(&mut self) {
        self.notes.release_timed();
    }

    fn sleeps(&self) -> bool {
        self.sleeps
    }

    fn asks(&mut self) -> bool {
        self.inner.host.data.process.swap(false, Ordering::AcqRel)
    }

    fn midi(&mut self, message: [u8; 3]) {
        if self.control_count < self.controls.len() {
            self.controls[self.control_count] = message;
            self.control_count += 1;
        }
    }

    fn expression(&mut self, e: Expression) {
        if self.midi {
            self.midi(e.message());
        } else {
            self.expressions.push(e);
        }
    }

    fn stop(&mut self) {
        if std::mem::take(&mut self.started) {
            unsafe {
                if let Some(stop) = (*self.inner.plugin).stop_processing {
                    stop(self.inner.plugin);
                }
            }
        }
    }
}

impl Drop for ClapProcessor {
    fn drop(&mut self) {
        if AUDIO_THREAD.with(|a| a.get()) {
            self.stop();
        }
    }
}

/// The presets of a plugin of the tests' own, some in it and some in files, found and loaded as those
/// of any are.
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;

    static FOLDER: OnceLock<CString> = OnceLock::new();
    static LOADED: Mutex<Vec<(u32, String, String)>> = Mutex::new(Vec::new());

    static PROVIDER: clap_preset_discovery_provider_descriptor = clap_preset_discovery_provider_descriptor { clap_version: CLAP_VERSION, id: c"presets".as_ptr(), name: c"Presets".as_ptr(), vendor: c"mms".as_ptr() };

    unsafe extern "C" fn count(_: *const clap_preset_discovery_factory) -> u32 {
        1
    }

    unsafe extern "C" fn descriptor(_: *const clap_preset_discovery_factory, _: u32) -> *const clap_preset_discovery_provider_descriptor {
        &PROVIDER
    }

    unsafe extern "C" fn create(_: *const clap_preset_discovery_factory, indexer: *const clap_preset_discovery_indexer, _: *const c_char) -> *const clap_preset_discovery_provider {
        let provider = clap_preset_discovery_provider { desc: &PROVIDER, provider_data: indexer.cast_mut().cast(), init: Some(init), destroy: Some(destroy), get_metadata: Some(metadata), get_extension: None };
        Box::into_raw(Box::new(provider))
    }

    unsafe extern "C" fn destroy(provider: *const clap_preset_discovery_provider) {
        drop(unsafe { Box::from_raw(provider.cast_mut()) });
    }

    unsafe extern "C" fn init(provider: *const clap_preset_discovery_provider) -> bool {
        unsafe {
            let indexer = (*provider).provider_data.cast::<clap_preset_discovery_indexer>();
            let filetype = clap_preset_discovery_filetype { name: c"Sound".as_ptr(), description: ptr::null(), file_extension: c"snd".as_ptr() };
            let inside = clap_preset_discovery_location { flags: 0, name: c"Factory".as_ptr(), kind: CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN, location: ptr::null() };
            let folder = clap_preset_discovery_location { flags: 0, name: c"Library".as_ptr(), kind: CLAP_PRESET_DISCOVERY_LOCATION_FILE, location: FOLDER.get().unwrap().as_ptr() };
            let indexer: *const clap_preset_discovery_indexer = indexer;
            (*indexer).declare_filetype.unwrap()(indexer, &filetype) && (*indexer).declare_location.unwrap()(indexer, &inside) && (*indexer).declare_location.unwrap()(indexer, &folder)
        }
    }

    unsafe extern "C" fn metadata(_: *const clap_preset_discovery_provider, kind: u32, location: *const c_char, to: *const clap_preset_discovery_metadata_receiver) -> bool {
        let r = unsafe { &*to };
        let id = |id: &'static CStr| clap_universal_plugin_id { abi: c"clap".as_ptr(), id: id.as_ptr() };
        unsafe {
            if kind == CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN {
                for (name, key, of) in [(c"Init", c"0", c"mms.synth"), (c"Lead", c"1", c"mms.synth"), (c"Not Ours", c"2", c"mms.other")] {
                    r.begin_preset.unwrap()(to, name.as_ptr(), key.as_ptr());
                    r.add_plugin_id.unwrap()(to, &id(of));
                }
                return true;
            }
            // Its name is the file's, where the file says none.
            assert!(cstr(location).ends_with(".snd"), "only files of the type it declared");
            r.begin_preset.unwrap()(to, ptr::null(), ptr::null());
            r.add_plugin_id.unwrap()(to, &id(c"mms.synth"));
            r.add_creator.unwrap()(to, c"Someone".as_ptr());
            r.add_feature.unwrap()(to, c"bass".as_ptr());
            r.add_feature.unwrap()(to, c"mono".as_ptr());
        }
        true
    }

    unsafe extern "C" fn from_location(plugin: *const clap_plugin, kind: u32, location: *const c_char, key: *const c_char) -> bool {
        LOADED.lock().unwrap().push((kind, cstr(location), cstr(key)));
        if cstr(key) == "broken" {
            unsafe {
                let host = (*plugin).plugin_data.cast::<clap_host>().cast_const();
                let ext = (*host).get_extension.unwrap()(host, CLAP_EXT_PRESET_LOAD.as_ptr()).cast::<clap_host_preset_load>();
                (*ext).on_error.unwrap()(host, kind, location, key, 0, c"It is broken".as_ptr());
            }
            return false;
        }
        true
    }

    static LOAD: clap_plugin_preset_load = clap_plugin_preset_load { from_location: Some(from_location) };

    unsafe extern "C" fn extension(_: *const clap_plugin, id: *const c_char) -> *const c_void {
        if unsafe { CStr::from_ptr(id) } == CLAP_EXT_PRESET_LOAD { (&raw const LOAD).cast() } else { ptr::null() }
    }

    unsafe extern "C" fn create_plugin(_: *const clap_plugin_factory, host: *const clap_host, _: *const c_char) -> *const clap_plugin {
        unsafe extern "C" fn start(_: *const clap_plugin) -> bool {
            true
        }
        unsafe extern "C" fn end(plugin: *const clap_plugin) {
            drop(unsafe { Box::from_raw(plugin.cast_mut()) });
        }
        let plugin = clap_plugin { plugin_data: host.cast_mut().cast(), init: Some(start), destroy: Some(end), get_extension: Some(extension), ..unsafe { std::mem::zeroed() } };
        Box::into_raw(Box::new(plugin))
    }

    static PRESETS: clap_preset_discovery_factory = clap_preset_discovery_factory { count: Some(count), get_descriptor: Some(descriptor), create: Some(create) };
    static PLUGINS: clap_plugin_factory = clap_plugin_factory { get_plugin_count: None, get_plugin_descriptor: None, create_plugin: Some(create_plugin) };
    static ENTRY: clap_plugin_entry = clap_plugin_entry { clap_version: CLAP_VERSION, init: None, deinit: None, get_factory: None };

    #[cfg(unix)]
    #[test]
    fn presets_are_found_in_a_plugin_and_in_its_files_and_loaded() {
        let dir = std::env::temp_dir().join(format!("mms-clap-presets-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Bass/Deep")).unwrap();
        for file in ["Top.snd", "Bass/Deep/Rumble.snd", "Bass/Deep/readme.txt"] {
            std::fs::write(dir.join(file), "").unwrap();
        }
        FOLDER.set(CString::new(dir.to_str().unwrap()).unwrap()).unwrap();
        let found = unsafe { discover(&PRESETS, "mms.synth") };
        let names: Vec<String> = found.iter().map(|o| format!("{}: {}", o.group, o.name)).collect();
        assert_eq!(names, ["Factory: Init", "Factory: Lead", "Library: Top", "Library/Bass/Deep: Rumble"]);
        assert_eq!(found[3].about, "Someone\nbass, mono");
        assert!(unsafe { discover(&PRESETS, "mms.none") }.is_empty());

        let module = Module { _lib: libloading::os::unix::Library::this().into(), entry: &ENTRY, factory: &PLUGINS };
        let mut loader = Loader::default();
        loader.modules.insert("/fake".into(), Arc::new(module));
        let mut plugin = loader.instantiate(Path::new("/fake"), "mms.synth", Arc::new(|| {})).unwrap();
        plugin.load_offered(&found[1].origin).unwrap();
        plugin.load_offered(&found[3].origin).unwrap();
        let path = dir.join("Bass/Deep/Rumble.snd").to_str().unwrap().to_string();
        assert_eq!(*LOADED.lock().unwrap(), [(CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN, String::new(), "1".into()), (CLAP_PRESET_DISCOVERY_LOCATION_FILE, path, String::new())]);
        let broken = Origin::Clap { file: None, key: Some("broken".into()) };
        assert_eq!(plugin.load_offered(&broken), Err("It is broken".into()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
