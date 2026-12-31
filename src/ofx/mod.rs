mod host;
pub mod probe;
pub mod remote;
pub(crate) mod shm;

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use eframe::egui::{self, ColorImage, TextureHandle, TextureId, TextureOptions};

use crate::model::{Device, DeviceKind, Param, PluginFormat, PluginRef, Uid};
use crate::plugin::PluginInfo;
use host::{Effect, OfxPlugin, PropSet, Status};

const CONTEXTS: [&str; 3] = ["OfxImageEffectContextGeneral", "OfxImageEffectContextFilter", "OfxImageEffectContextGenerator"];

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ParamSpec {
    pub id: u32,
    pub name: String,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub labels: Vec<String>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Description {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub params: Vec<ParamSpec>,
    pub inputs: Vec<crate::model::VideoInput>,
    pub extras: Vec<crate::model::Extra>,
}

pub use host::evaluate;
pub use remote::{HostStatus, restart, status, statuses};

fn extra_of(p: &host::Param) -> Option<crate::model::Extra> {
    if p.props.get_int("OfxParamPropSecret", 0).unwrap_or(0) != 0 {
        return None;
    }
    let label = p.props.get_str("OfxPropLabel", 0).filter(|s| !s.is_empty()).unwrap_or_else(|| p.name.clone());
    match p.kind.as_str() {
        "OfxParamTypeString" => {
            let mode = match p.props.get_str("OfxParamPropStringMode", 0).as_deref() {
                Some("OfxParamStringIsMultiLine") => "multi",
                Some("OfxParamStringIsFilePath") => "file",
                Some("OfxParamStringIsDirectoryPath") => "folder",
                Some("OfxParamStringIsLabel") => "label",
                _ => "line",
            };
            Some(crate::model::Extra { name: p.name.clone(), label, mode: mode.into(), text: p.props.get_str("OfxParamPropDefault", 0).unwrap_or_default(), ..Default::default() })
        }
        "OfxParamTypeParametric" => {
            let dims = p.props.get_int("OfxParamPropParametricDimension", 0).unwrap_or(1).max(1) as usize;
            let range = (p.props.get_double("OfxParamPropParametricRange", 0).unwrap_or(0.0), p.props.get_double("OfxParamPropParametricRange", 1).unwrap_or(1.0));
            let curves = (0..dims)
                .map(|d| {
                    let channel = |c: usize| (p.props.get_double("OfxParamPropParametricUIColour", d * 3 + c).unwrap_or(0.8).clamp(0.0, 1.0) * 255.0) as u8;
                    crate::model::ExtraCurve {
                        label: p.props.get_str("OfxParamPropDimensionLabel", d).unwrap_or_else(|| format!("{}", d + 1)),
                        colour: [channel(0), channel(1), channel(2)],
                        points: p.curves.get(d).cloned().unwrap_or_default(),
                    }
                })
                .collect();
            Some(crate::model::Extra { name: p.name.clone(), label, mode: "curves".into(), curves, range, ..Default::default() })
        }
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ExtraValue {
    Text(String),
    Curves(Vec<Vec<(f64, f64)>>),
}

pub fn stage_extras(device: &Device) -> Vec<(String, ExtraValue)> {
    device
        .extras
        .iter()
        .filter(|x| x.mode != "label")
        .map(|x| {
            let value = if x.is_curves() { ExtraValue::Curves(x.curves.iter().map(|c| c.points.clone()).collect()) } else { ExtraValue::Text(x.text.clone()) };
            (x.name.clone(), value)
        })
        .collect()
}

pub fn binary(bundle: &Path) -> Option<PathBuf> {
    if bundle.is_file() {
        return Some(bundle.to_path_buf());
    }
    let folder = match (std::env::consts::OS, cfg!(target_arch = "x86_64")) {
        ("windows", true) => "Win64",
        ("windows", false) => "Win32",
        ("macos", _) => "MacOS",
        (_, true) => "Linux-x86-64",
        (_, false) => "Linux-x86",
    };
    let dir = bundle.join("Contents").join(folder);
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "ofx"))
}

struct Library {
    _lib: libloading::Library,
    plugins: Vec<*const OfxPlugin>,
}

struct Plugin {
    raw: *const OfxPlugin,
    descriptor: Box<Effect>,
    context: &'static str,
}

impl Plugin {
    fn call(&self, action: &str, handle: *const c_void, args: Option<&mut PropSet>) -> Status {
        call(self.raw, action, handle, args, &mut PropSet::default())
    }
}

fn call(raw: *const OfxPlugin, action: &str, handle: *const c_void, args: Option<&mut PropSet>, out: &mut PropSet) -> Status {
    let action = CString::new(action).unwrap();
    let args = args.map_or(std::ptr::null_mut(), |a| a as *mut PropSet as *mut c_void);
    match unsafe { (*raw).main_entry } {
        Some(entry) => unsafe { entry(action.as_ptr(), handle, args, out as *mut PropSet as *mut c_void) },
        None => host::FAILED,
    }
}

const OPAQUE: &str = "OfxImageOpaque";
const PREMULTIPLIED: &str = "OfxImageAlphaPremultiplied";
const UNPREMULTIPLIED: &str = "OfxImageAlphaUnPremultiplied";

/// Asks the plugin how its output comes; what it leaves unsaid is as its input comes, as OFX has it.
fn clip_preferences(plugin: &Plugin, effect: &mut Effect, input: &str) -> String {
    let mut out = PropSet::default();
    out.strs("OfxImageEffectPropPreMultiplication", &[input]);
    for clip in &effect.clips {
        out.strs(&format!("OfxImageClipPropComponents_{}", clip.name), &[clip.components]);
        out.strs(&format!("OfxImageClipPropDepth_{}", clip.name), &[clip.depth]);
        out.doubles(&format!("OfxImageClipPropPAR_{}", clip.name), &[1.0]);
    }
    let handle = effect as *mut Effect as *const c_void;
    call(plugin.raw, "OfxImageEffectActionGetClipPreferences", handle, None, &mut out);
    for clip in effect.clips.iter_mut() {
        if let Some(components) = out.get_str(&format!("OfxImageClipPropComponents_{}", clip.name), 0).and_then(|c| host::known_components(&c)) {
            clip.set_components(components);
        }
    }
    out.get_str("OfxImageEffectPropPreMultiplication", 0).unwrap_or_else(|| input.to_string())
}

fn to_float(pixels: &[u8], size: [usize; 2], w: usize, h: usize, mask: bool) -> (Vec<f32>, &'static str) {
    let [sw, sh] = size;
    let mut out = vec![0f32; w * h * 4];
    if sw == 0 || sh == 0 || pixels.len() < sw * sh * 4 {
        return (out, OPAQUE);
    }
    let opaque = pixels.chunks_exact(4).all(|p| p[3] == 255);
    for y in 0..h {
        let sy = ((h - 1 - y) * sh / h).min(sh - 1);
        for x in 0..w {
            let sx = (x * sw / w).min(sw - 1);
            let s = &pixels[(sy * sw + sx) * 4..(sy * sw + sx) * 4 + 4];
            let d = &mut out[(y * w + x) * 4..(y * w + x) * 4 + 4];
            for c in 0..4 {
                d[c] = s[c] as f32 / 255.0;
            }
            if mask && opaque {
                d[3] = 0.2126 * d[0] + 0.7152 * d[1] + 0.0722 * d[2];
            }
        }
    }
    (out, if opaque && !mask { OPAQUE } else { UNPREMULTIPLIED })
}

fn ok(status: Status) -> bool {
    status == host::OK || status == host::REPLY_DEFAULT
}

struct Instance {
    plugin: (PathBuf, String),
    effect: Box<Effect>,
    size: (i32, i32),
    host: HashMap<u32, f64>,
    echo: HashMap<u32, f64>,
    primed: bool,
    state: Vec<u8>,
    disabled: Vec<u32>,
    premultiplication: String,
    /// How the input came when the plugin was last asked how its output comes.
    asked_for: &'static str,
    connections: Vec<bool>,
    extras: HashMap<String, ExtraValue>,
}

pub type Image = (Uid, Arc<Vec<u8>>, [usize; 2]);

struct Inputs<'a> {
    time: f64,
    fps: f64,
    images: &'a [Image],
    source: Option<&'a Path>,
}

struct Reader {
    path: PathBuf,
    fps: f64,
    size: [usize; 2],
}

thread_local! {
    static READER: std::cell::RefCell<Option<Reader>> = const { std::cell::RefCell::new(None) };
    static SOURCES: std::cell::RefCell<HashMap<(PathBuf, [usize; 2]), crate::render::Source>> = std::cell::RefCell::new(HashMap::new());
}

fn with_source<T>(path: &Path, size: [usize; 2], f: impl FnOnce(&mut crate::render::Source) -> T) -> Option<T> {
    SOURCES.with(|s| {
        let mut sources = s.borrow_mut();
        if sources.len() > 8 {
            sources.clear();
        }
        let key = (path.to_path_buf(), size);
        if !sources.contains_key(&key) {
            sources.insert(key.clone(), crate::render::Source::open(path, size[0], size[1]).ok()?);
        }
        sources.get_mut(&key).map(f)
    })
}

fn fetch(time: f64, channels: usize, w: usize, h: usize) -> Option<Vec<f32>> {
    READER.with(|r| {
        let reader = r.borrow();
        let reader = reader.as_ref()?;
        let fps = reader.fps.max(1.0);
        with_source(&reader.path, reader.size, |source| {
            let size = source.size();
            let pixels = source.frame(time.max(0.0) / fps)?.to_vec();
            let (data, _) = to_float(&pixels, size, w, h, false);
            Some(host::pack(&data, channels))
        })
        .flatten()
    })
}

fn frame_count(path: &Path, size: [usize; 2], fps: f64) -> Option<f64> {
    with_source(path, size, |s| (s.info.duration * fps).floor().max(1.0))
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Feedback {
    pub values: Vec<(u32, f64)>,
    pub disabled: Option<Vec<u32>>,
    pub state: Option<Vec<u8>>,
}

fn unbounded(param: &host::Param) -> bool {
    param.kind.starts_with("OfxParamTypeInteger")
        && ["OfxParamPropMin", "OfxParamPropMax", "OfxParamPropDisplayMin", "OfxParamPropDisplayMax"]
            .iter()
            .all(|k| param.props.get_double(k, 0).is_none_or(|v| v.abs() >= 1e9))
}

fn hidden(param: &host::Param) -> bool {
    let secret = param.props.get_int("OfxParamPropSecret", 0).unwrap_or(0) != 0;
    (secret || param.textual() || unbounded(param)) && (param.dimensions() > 0 || param.textual())
}

fn save_state(effect: &Effect) -> Vec<u8> {
    let mut out = String::new();
    for p in effect.params.params.iter().filter(|p| hidden(p)) {
        let values: Vec<String> = p.values.iter().map(|v| v.to_string()).collect();
        let text = p.text.to_string_lossy().replace(['\t', '\n'], " ");
        out.push_str(&format!("{}\t{}\t{}\n", p.name, values.join(","), text));
    }
    out.into_bytes()
}

fn load_state(effect: &mut Effect, state: &[u8]) {
    for line in String::from_utf8_lossy(state).lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(name), Some(values), text) = (parts.next(), parts.next(), parts.next()) else { continue };
        let Some(param) = effect.params.params.iter_mut().find(|p| p.name == name && hidden(p)) else { continue };
        for (d, v) in values.split(',').enumerate().take(4) {
            if let Ok(v) = v.parse() {
                param.values[d] = v;
            }
        }
        if param.textual() {
            param.text = CString::new(text.unwrap_or_default()).unwrap_or_default();
        }
    }
}

#[derive(Default)]
struct Worker {
    libraries: HashMap<PathBuf, Library>,
    plugins: HashMap<(PathBuf, String), Plugin>,
    instances: HashMap<Uid, Instance>,
    feedback: Vec<(Uid, Feedback)>,
}

fn identifier(raw: *const OfxPlugin) -> String {
    unsafe { CStr::from_ptr((*raw).identifier) }.to_string_lossy().into_owned()
}

fn api(raw: *const OfxPlugin) -> String {
    unsafe { CStr::from_ptr((*raw).api) }.to_string_lossy().into_owned()
}

impl Worker {
    fn library(&mut self, bundle: &Path) -> Result<&Library, String> {
        if !self.libraries.contains_key(bundle) {
            if !bundle.exists() {
                return Err(format!("OFX plugin {} is not installed on this computer. Put it in a plugin folder and rescan.", bundle.file_name().map_or_else(|| bundle.display().to_string(), |n| n.to_string_lossy().into_owned())));
            }
            let path = binary(bundle).ok_or_else(|| format!("{}: no binary for this platform in the bundle", bundle.display()))?;
            let lib = unsafe { libloading::Library::new(&path) }.map_err(|e| format!("{}: {e}", path.display()))?;
            let plugins = unsafe {
                if let Ok(set_host) = lib.get::<unsafe extern "C" fn(*const host::OfxHost) -> Status>(b"OfxSetHost") {
                    set_host(host::host());
                }
                let count = lib.get::<unsafe extern "C" fn() -> c_int>(b"OfxGetNumberOfPlugins").map_err(|e| e.to_string())?;
                let get = lib.get::<unsafe extern "C" fn(c_int) -> *const OfxPlugin>(b"OfxGetPlugin").map_err(|e| e.to_string())?;
                (0..count()).map(|i| get(i)).filter(|p| !p.is_null()).collect()
            };
            self.libraries.insert(bundle.to_path_buf(), Library { _lib: lib, plugins });
        }
        Ok(&self.libraries[bundle])
    }

    fn identifiers(&mut self, bundle: &Path) -> Result<Vec<String>, String> {
        let lib = self.library(bundle)?;
        let mut ids: Vec<String> = Vec::new();
        for id in lib.plugins.iter().filter(|p| api(**p) == "OfxImageEffectPluginAPI").map(|p| identifier(*p)) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    fn plugin(&mut self, bundle: &Path, id: &str) -> Result<&Plugin, String> {
        let key = (bundle.to_path_buf(), id.to_string());
        if !self.plugins.contains_key(&key) {
            let raw = *self
                .library(bundle)?
                .plugins
                .iter()
                .filter(|p| api(**p) == "OfxImageEffectPluginAPI" && identifier(**p) == id)
                .max_by_key(|p| unsafe { ((***p).version_major, (***p).version_minor) })
                .ok_or_else(|| format!("{id} not found in {}", bundle.display()))?;
            if let Some(set_host) = unsafe { (*raw).set_host } {
                unsafe { set_host(host::host()) };
            }
            let status = call(raw, "OfxActionLoad", std::ptr::null(), None, &mut PropSet::default());
            if !ok(status) && status != host::UNSUPPORTED {
                return Err(format!("{id}: load failed ({status})"));
            }
            let mut descriptor = Effect::descriptor();
            let handle = &mut *descriptor as *mut Effect as *const c_void;
            let status = call(raw, "OfxActionDescribe", handle, None, &mut PropSet::default());
            if !ok(status) {
                return Err(format!("{id}: describe failed ({status})"));
            }
            let supported = descriptor.props.all_strs("OfxImageEffectPropSupportedContexts");
            let context = CONTEXTS
                .into_iter()
                .find(|c| supported.iter().any(|s| s == c))
                .ok_or_else(|| format!("{id}: no filter context (supports {})", supported.join(", ")))?;
            let mut args = PropSet::default();
            args.strs("OfxImageEffectPropContext", &[context]);
            let status = call(raw, "OfxImageEffectActionDescribeInContext", handle, Some(&mut args), &mut PropSet::default());
            if !ok(status) {
                return Err(format!("{id}: describe in context failed ({status})"));
            }
            self.plugins.insert(key.clone(), Plugin { raw, descriptor, context });
        }
        Ok(&self.plugins[&key])
    }

    fn describe(&mut self, bundle: &Path, id: &str) -> Result<Description, String> {
        let plugin = self.plugin(bundle, id)?;
        let props = &plugin.descriptor.props;
        let label = props.get_str("OfxPropLabel", 0).filter(|s| !s.is_empty()).unwrap_or_else(|| id.to_string());
        let vendor = props.get_str("OfxImageEffectPluginPropGrouping", 0).unwrap_or_default();
        let mut params = Vec::new();
        for (index, p) in plugin.descriptor.params.params.iter().enumerate() {
            if p.props.get_int("OfxParamPropSecret", 0).unwrap_or(0) != 0 || unbounded(p) {
                continue;
            }
            let label = p.props.get_str("OfxPropLabel", 0).filter(|s| !s.is_empty()).unwrap_or_else(|| p.name.clone());
            let dims = p.dimensions();
            let suffix = |d: usize| -> String {
                if dims <= 1 {
                    return String::new();
                }
                let dim = p.props.get_str("OfxParamPropDimensionLabel", d).unwrap_or_else(|| d.to_string());
                format!(" {}", dim.to_uppercase())
            };
            match p.kind.as_str() {
                "OfxParamTypeBoolean" => params.push(ParamSpec {
                    id: (index as u32) << 2,
                    name: label,
                    min: 0.0,
                    max: 1.0,
                    default: p.props.get_double("OfxParamPropDefault", 0).unwrap_or(0.0),
                    labels: vec!["Off".into(), "On".into()],
                }),
                "OfxParamTypeChoice" => {
                    let labels = p.props.all_strs("OfxParamPropChoiceOption");
                    if labels.is_empty() {
                        continue;
                    }
                    params.push(ParamSpec {
                        id: (index as u32) << 2,
                        name: label,
                        min: 0.0,
                        max: (labels.len() - 1) as f64,
                        default: p.props.get_double("OfxParamPropDefault", 0).unwrap_or(0.0),
                        labels,
                    });
                }
                _ if dims > 0 => {
                    for d in 0..dims {
                        let pick = |a: &str, b: &str, fallback: f64| {
                            let v = p.props.get_double(a, d).filter(|v| v.abs() < 1e9).or_else(|| p.props.get_double(b, d).filter(|v| v.abs() < 1e9));
                            v.unwrap_or(fallback)
                        };
                        let default = p.default_value(d, (host::REFERENCE_WIDTH, host::REFERENCE_WIDTH * 9.0 / 16.0));
                        let rgb = p.kind.contains("RGB");
                        let mut min = pick("OfxParamPropDisplayMin", "OfxParamPropMin", if rgb { 0.0 } else { default.min(0.0) - 1.0 });
                        let mut max = pick("OfxParamPropDisplayMax", "OfxParamPropMax", if rgb { 1.0 } else { default.max(0.0) + 1.0 });
                        if max <= min {
                            max = min + 1.0;
                        }
                        min = min.min(default);
                        max = max.max(default);
                        params.push(ParamSpec { id: ((index as u32) << 2) | d as u32, name: format!("{label}{}", suffix(d)), min, max, default, labels: Vec::new() });
                    }
                }
                _ => {}
            }
        }
        let groups: HashMap<&str, String> = plugin
            .descriptor
            .params
            .params
            .iter()
            .filter(|p| p.kind == "OfxParamTypeGroup")
            .map(|p| (p.name.as_str(), p.props.get_str("OfxPropLabel", 0).filter(|s| !s.is_empty()).unwrap_or_else(|| p.name.clone())))
            .collect();
        let mut counts: HashMap<String, usize> = HashMap::new();
        for p in &params {
            *counts.entry(p.name.clone()).or_default() += 1;
        }
        for p in &mut params {
            if counts[&p.name] > 1
                && let Some(param) = plugin.descriptor.params.params.get((p.id >> 2) as usize)
                && let Some(group) = param.props.get_str("OfxParamPropParent", 0).and_then(|g| groups.get(g.as_str()))
            {
                p.name = format!("{group} · {}", p.name);
            }
        }
        let mut inputs: Vec<crate::model::VideoInput> = plugin
            .descriptor
            .clips
            .iter()
            .filter(|c| c.name != "Output")
            .map(|c| crate::model::VideoInput {
                clip: c.name.clone(),
                label: c.props.get_str("OfxPropLabel", 0).filter(|s| !s.is_empty()).unwrap_or_else(|| c.name.clone()),
                mask: c.props.get_int("OfxImageClipPropIsMask", 0).unwrap_or(0) != 0,
                optional: c.props.get_int("OfxImageClipPropOptional", 0).unwrap_or(0) != 0,
                main: false,
                source: None,
            })
            .collect();
        let main = inputs.iter().position(|i| i.clip == "Source").or_else(|| inputs.iter().position(|i| !i.mask));
        if let Some(main) = main {
            inputs[main].main = true;
        }
        let extras = plugin.descriptor.params.params.iter().filter_map(|p| extra_of(p)).collect();
        Ok(Description { id: id.to_string(), name: label, vendor, params, inputs, extras })
    }

    #[allow(clippy::too_many_arguments)]
    fn instance(&mut self, device: Uid, bundle: &Path, id: &str, width: i32, height: i32, fps: f64, values: &[(u32, f64)], state: Option<&[u8]>) -> Result<&mut Instance, String> {
        let key = (bundle.to_path_buf(), id.to_string());
        let stale = self.instances.get(&device).is_some_and(|i| i.plugin != key || i.size != (width, height));
        if stale {
            self.destroy(device);
        }
        if !self.instances.contains_key(&device) {
            let plugin = self.plugin(bundle, id)?;
            let mut effect = plugin.descriptor.instance(plugin.context, width, height, fps);
            let mut pushed = HashMap::new();
            for (pid, value) in values {
                if let Some(param) = effect.params.params.get_mut((pid >> 2) as usize) {
                    let slot = &mut param.values[(pid & 3) as usize];
                    if state.is_some() {
                        *slot = *value;
                    }
                    pushed.insert(*pid, *slot);
                }
            }
            if let Some(state) = state {
                load_state(&mut effect, state);
            }
            let status = plugin.call("OfxActionCreateInstance", &mut *effect as *mut Effect as *const c_void, None);
            if !ok(status) {
                return Err(format!("{id}: create instance failed ({status})"));
            }
            let premultiplication = clip_preferences(plugin, &mut effect, OPAQUE);
            let primed = state.is_some();
            let state = save_state(&effect);
            self.instances.insert(device, Instance { plugin: key, effect, size: (width, height), host: pushed, echo: HashMap::new(), primed, state, disabled: Vec::new(), premultiplication, asked_for: OPAQUE, connections: Vec::new(), extras: HashMap::new() });
        }
        Ok(self.instances.get_mut(&device).unwrap())
    }

    fn destroy(&mut self, device: Uid) {
        if let Some(mut instance) = self.instances.remove(&device)
            && let Some(plugin) = self.plugins.get(&instance.plugin)
        {
            plugin.call("OfxActionDestroyInstance", &mut *instance.effect as *mut Effect as *const c_void, None);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render(&mut self, stage: &Stage, frame: &Inputs, input: &mut [f32], input_premult: &str, output: &mut [f32], width: i32, height: i32) -> Result<String, String> {
        let (time, fps) = (frame.time, frame.fps);
        let plugin_key = (stage.path.clone(), stage.id.clone());
        let instance = self.instance(stage.device, &stage.path, &stage.id, width, height, fps, &stage.values, stage.state.as_deref())?;
        if !instance.primed {
            instance.primed = true;
            let warm = Stage { values: instance.host.iter().map(|(k, v)| (*k, *v)).collect(), ..stage.clone() };
            self.render(&warm, frame, input, input_premult, output, width, height)?;
        }
        let instance = self.instances.get_mut(&stage.device).ok_or("instance vanished")?;
        let handle = &mut *instance.effect as *mut Effect as *const c_void;
        let mut changed = Vec::new();
        let close = |a: f64, b: f64| (a - b).abs() <= 1e-4 * a.abs().max(1.0);
        for (pid, value) in &stage.values {
            if !value.is_finite() || instance.host.get(pid).is_some_and(|v| close(*v, *value)) {
                continue;
            }
            instance.host.insert(*pid, *value);
            if instance.echo.remove(pid).is_some_and(|v| close(v, *value)) {
                continue;
            }
            let (index, dim) = ((pid >> 2) as usize, (pid & 3) as usize);
            if let Some(param) = instance.effect.params.params.get_mut(index) {
                param.values[dim] = *value;
                changed.push(param.name.clone());
            }
        }
        for (name, value) in &stage.extras {
            if instance.extras.get(name) == Some(value) {
                continue;
            }
            instance.extras.insert(name.clone(), value.clone());
            let Some(param) = instance.effect.params.params.iter_mut().find(|p| p.name == *name) else { continue };
            match value {
                ExtraValue::Text(text) => param.text = CString::new(text.as_str()).unwrap_or_default(),
                ExtraValue::Curves(curves) => param.curves = curves.clone(),
            }
            changed.push(name.clone());
        }
        let mut extra: Vec<(String, Vec<f32>, &'static str)> = Vec::new();
        for (clip, track) in &stage.inputs {
            let Some((_, pixels, size)) = frame.images.iter().find(|i| i.0 == *track) else { continue };
            let Some(target) = instance.effect.clips.iter().find(|c| c.name == *clip) else { continue };
            let mask = target.props.get_int("OfxImageClipPropIsMask", 0).unwrap_or(0) != 0;
            let (data, premult) = to_float(pixels, *size, width as usize, height as usize, mask);
            extra.push((clip.clone(), host::pack(&data, host::channels(target.components)), premult));
        }
        let channels_of = |name: &str, effect: &Effect| effect.clips.iter().find(|c| c.name == name).map_or(4, |c| host::channels(c.components));
        let main = stage.main.as_deref().unwrap_or("");
        let source_channels = channels_of(main, &instance.effect);
        let output_channels = channels_of("Output", &instance.effect);
        let mut packed_source = (source_channels != 4).then(|| host::pack(input, source_channels));
        let mut packed_output = (output_channels != 4).then(|| vec![0f32; width as usize * height as usize * output_channels]);
        let frames = frame.source.and_then(|p| frame_count(p, [width as usize, height as usize], fps));
        for clip in instance.effect.clips.iter_mut() {
            clip.temporal = clip.name == main && frame.source.is_some();
            if clip.temporal
                && let Some(frames) = frames
            {
                clip.props.doubles("OfxImageEffectPropFrameRange", &[0.0, frames - 1.0]);
                clip.props.doubles("OfxImageEffectPropUnmappedFrameRange", &[0.0, frames - 1.0]);
            }
            let (data, connected, premult) = match clip.name.as_str() {
                name if name == main => (packed_source.as_mut().map_or(input.as_mut_ptr(), |p| p.as_mut_ptr()), true, input_premult),
                "Output" => (packed_output.as_mut().map_or(output.as_mut_ptr(), |p| p.as_mut_ptr()), true, OPAQUE),
                name => match extra.iter_mut().find(|e| e.0 == name) {
                    Some((_, data, premult)) => (data.as_mut_ptr(), true, *premult),
                    None => (std::ptr::null_mut(), false, OPAQUE),
                },
            };
            clip.data = data;
            (clip.width, clip.height) = (width, height);
            clip.props.ints("OfxImageClipPropConnected", &[connected as i32]);
            clip.props.strs("OfxImageEffectPropPreMultiplication", &[premult]);
            clip.premultiplication = match premult {
                PREMULTIPLIED => PREMULTIPLIED,
                UNPREMULTIPLIED => UNPREMULTIPLIED,
                _ => OPAQUE,
            };
        }
        *host::TIME.lock().unwrap() = time;
        let plugin = &self.plugins[&plugin_key];
        if std::env::var_os("MMS_OFX_DEBUG").is_some() && !changed.is_empty() {
            eprintln!("ofx: pushing {changed:?}");
        }
        if !changed.is_empty() {
            let reason = "OfxChangeUserEdited";
            let mut begin = PropSet::default();
            begin.strs("OfxPropChangeReason", &[reason]);
            plugin.call("OfxActionBeginInstanceChanged", handle, Some(&mut begin));
            for name in &changed {
                let mut args = PropSet::default();
                args.strs("OfxPropType", &["OfxTypeParameter"]);
                args.strs("OfxPropName", &[name]);
                args.strs("OfxPropChangeReason", &[reason]);
                args.doubles("OfxPropTime", &[time]);
                args.doubles("OfxImageEffectPropRenderScale", &[host::scale_for(width), host::scale_for(width)]);
                plugin.call("OfxActionInstanceChanged", handle, Some(&mut args));
            }
            plugin.call("OfxActionEndInstanceChanged", handle, Some(&mut begin));
        }
        let connections: Vec<bool> = stage.inputs.iter().map(|(_, track)| frame.images.iter().any(|i| i.0 == *track)).collect();
        let input = match input_premult {
            PREMULTIPLIED => PREMULTIPLIED,
            UNPREMULTIPLIED => UNPREMULTIPLIED,
            _ => OPAQUE,
        };
        if !changed.is_empty() || instance.connections != connections || instance.asked_for != input {
            instance.connections = connections;
            instance.asked_for = input;
            instance.premultiplication = clip_preferences(plugin, &mut instance.effect, input);
        }
        let output_premult = instance.premultiplication.clone();
        let mut sequence = PropSet::default();
        sequence.doubles("OfxImageEffectPropFrameRange", &[time, time]);
        sequence.doubles("OfxImageEffectPropFrameStep", &[1.0]);
        sequence.ints("OfxPropIsInteractive", &[1]);
        sequence.doubles("OfxImageEffectPropRenderScale", &[host::scale_for(width), host::scale_for(width)]);
        sequence.ints("OfxImageEffectPropSequentialRenderStatus", &[0]);
        sequence.ints("OfxImageEffectPropInteractiveRenderStatus", &[1]);
        sequence.ints("OfxImageEffectPropRenderQualityDraft", &[0]);
        plugin.call("OfxImageEffectActionBeginSequenceRender", handle, Some(&mut sequence));
        let mut args = PropSet::default();
        args.doubles("OfxPropTime", &[time]);
        args.strs("OfxImageEffectPropFieldToRender", &["OfxFieldNone"]);
        args.ints("OfxImageEffectPropRenderWindow", &[0, 0, width, height]);
        args.doubles("OfxImageEffectPropRenderScale", &[host::scale_for(width), host::scale_for(width)]);
        args.ints("OfxImageEffectPropSequentialRenderStatus", &[0]);
        args.ints("OfxImageEffectPropInteractiveRenderStatus", &[1]);
        args.ints("OfxImageEffectPropRenderQualityDraft", &[0]);
        args.ints("OfxImageEffectPropNoSpatialAwareness", &[0]);
        args.ints("OfxImageEffectPropThumbnailRender", &[0]);
        for gpu in ["Cuda", "OpenCL", "OpenGL", "Metal"] {
            args.ints(&format!("OfxImageEffectProp{gpu}Enabled"), &[0]);
        }
        args.ptr("OfxImageEffectPropMetalCommandQueue", std::ptr::null_mut());
        args.ptr("OfxImageEffectPropCudaStream", std::ptr::null_mut());
        args.ptr("OfxImageEffectPropOpenCLCommandQueue", std::ptr::null_mut());
        let status = plugin.call("OfxImageEffectActionRender", handle, Some(&mut args));
        host::write_back_outstanding();
        plugin.call("OfxImageEffectActionEndSequenceRender", handle, Some(&mut sequence));
        if let Some(packed) = &packed_output {
            host::unpack(packed, output_channels, output);
        }
        drop(packed_source);
        if let Some(instance) = self.instances.get_mut(&stage.device) {
            for clip in &mut instance.effect.clips {
                clip.data = std::ptr::null_mut();
            }
            if stage.device.0 & EXPORT == 0 {
                let mut feedback = Feedback::default();
                let mut disabled = Vec::new();
                for (pid, _) in &stage.values {
                    let Some(param) = instance.effect.params.params.get((pid >> 2) as usize) else { continue };
                    let actual = param.values[(pid & 3) as usize];
                    let believed = instance.host.get(pid).copied().unwrap_or(actual);
                    let reported = instance.echo.get(pid).is_some_and(|v| (v - actual).abs() <= 1e-4 * actual.abs().max(1.0));
                    if (actual - believed).abs() > 1e-4 * actual.abs().max(1.0) && !reported {
                        feedback.values.push((*pid, actual));
                        instance.echo.insert(*pid, actual);
                    }
                    if param.props.get_int("OfxParamPropEnabled", 0) == Some(0) {
                        disabled.push(*pid);
                    }
                }
                if disabled != instance.disabled {
                    instance.disabled = disabled.clone();
                    feedback.disabled = Some(disabled);
                }
                let state = save_state(&instance.effect);
                if state != instance.state {
                    instance.state = state.clone();
                    feedback.state = Some(state);
                }
                self.feedback.push((stage.device, feedback));
            }
        }
        if ok(status) {
            Ok(output_premult)
        } else {
            let message = host::MESSAGES.lock().unwrap().pop();
            Err(message.unwrap_or_else(|| format!("{}: render failed ({status})", stage.id)))
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn run_stage(&mut self, stage: &Stage, frame: &Inputs, input: &mut [f32], premult: &str, output: &mut [f32], width: i32, height: i32) -> Result<String, String> {
        let size = [width as usize, height as usize];
        READER.with(|r| *r.borrow_mut() = frame.source.map(|path| Reader { path: path.to_path_buf(), fps: frame.fps, size }));
        self.render(stage, frame, input, premult, output, width, height)
    }

    fn chain(&mut self, job: &RenderJob) -> Result<Vec<u8>, String> {
        let frame = Inputs { time: job.time, fps: job.fps, images: &job.images, source: job.source.as_deref() };
        let (w, h) = (job.width as i32, job.height as i32);
        run_chain(job, |stage, input, premult, output| self.run_stage(stage, &frame, input, premult, output, w, h))
    }
}

/// Converts the frame to float, passes it through each step in turn and back to 8-bit RGBA:
/// plugins by `stage`, built-in effects on the GPU.
fn run_chain(job: &RenderJob, mut stage: impl FnMut(&Stage, &mut [f32], &str, &mut [f32]) -> Result<String, String>) -> Result<Vec<u8>, String> {
    let (w, h) = (job.width as usize, job.height as usize);
    let (mut a, premult) = to_float(&job.pixels, [w, h], w, h, false);
    let mut premult = premult.to_string();
    let mut b = vec![0f32; w * h * 4];
    for step in &job.chain {
        match step {
            Step::Plugin(s) => {
                b.iter_mut().for_each(|x| *x = 0.0);
                premult = stage(s, &mut a, &premult, &mut b)?;
                std::mem::swap(&mut a, &mut b);
            }
            Step::Builtin(effects) => {
                let pixels = to_bytes(&a, &premult, w, h);
                let image = crate::compositor::Image::raw(0, Arc::new(pixels), [w as u32, h as u32]);
                let out = builtin(&image, effects)?;
                let (frame, kind) = to_float(&out, [w, h], w, h, false);
                a = frame;
                premult = kind.to_string();
            }
        }
    }
    Ok(to_bytes(&a, &premult, w, h))
}

/// Runs built-in effects between plugins, on a GPU of their own.
fn builtin(image: &crate::compositor::Image, effects: &[crate::compositor::Effect]) -> Result<Vec<u8>, String> {
    crate::compositor::offscreen(|c| c.process(image, effects)).map_err(|e| format!("built-in effects between plugins: {e}"))
}

/// A float frame (rows from the bottom, as OFX has them) as 8-bit RGBA rows from the top.
fn to_bytes(a: &[f32], premult: &str, w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * h * 4];
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    for y in 0..h {
        let dst = &mut out[(h - 1 - y) * w * 4..(h - y) * w * 4];
        for (d, s) in dst.chunks_exact_mut(4).zip(a[y * w * 4..(y + 1) * w * 4].chunks_exact(4)) {
            let alpha = s[3].clamp(0.0, 1.0);
            let scale = if premult == PREMULTIPLIED && alpha > 1e-6 { 1.0 / alpha } else { 1.0 };
            for c in 0..3 {
                d[c] = byte(s[c] * scale);
            }
            d[3] = if premult == OPAQUE { 255 } else { byte(alpha) };
        }
    }
    out
}

/// A step of a track's video chain run before its picture is composited: a plugin, or built-in
/// effects that come before one.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Plugin(Stage),
    Builtin(Vec<crate::compositor::Effect>),
}

impl Step {
    /// The other tracks' pictures a plugin reads.
    pub fn inputs(&self) -> &[(String, Uid)] {
        match self {
            Step::Plugin(s) => &s.inputs,
            Step::Builtin(_) => &[],
        }
    }

    /// The built-in effects of a step that has them.
    pub fn effects_mut(&mut self) -> &mut [crate::compositor::Effect] {
        match self {
            Step::Plugin(_) => &mut [],
            Step::Builtin(effects) => effects,
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Stage {
    pub device: Uid,
    pub path: PathBuf,
    pub id: String,
    pub values: Vec<(u32, f64)>,
    pub state: Option<Arc<[u8]>>,
    pub inputs: Vec<(String, Uid)>,
    pub main: Option<String>,
    pub extras: Vec<(String, ExtraValue)>,
}

struct RenderJob {
    track: Uid,
    key: u64,
    width: u32,
    height: u32,
    pixels: Arc<Vec<u8>>,
    time: f64,
    fps: f64,
    chain: Vec<Step>,
    images: Vec<Image>,
    source: Option<PathBuf>,
    reply: Sender<Done>,
}

enum Job {
    Describe(PathBuf, String, Sender<Result<Description, String>>),
    List(PathBuf, Sender<Result<Vec<String>, String>>),
    Render(Box<RenderJob>),
    Retain(HashSet<Uid>),
    Destroy(Vec<Uid>),
}

struct Done {
    track: Uid,
    key: u64,
    size: [usize; 2],
    result: Result<Vec<u8>, String>,
    warning: Option<String>,
    feedback: Vec<(Uid, Feedback)>,
}

/// The plugins of this process, used when OFX runs in-process (tests and the plugin scanner).
fn worker() -> Sender<Job> {
    static SENDER: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    SENDER.get_or_init(|| Mutex::new(spawn_worker())).lock().unwrap().clone()
}

/// Renders a chain in the background and sends the result to the job's reply channel.
fn submit(job: RenderJob) -> Result<(), String> {
    if remote::in_process() {
        return worker().send(Job::Render(Box::new(job))).map_err(|_| "OFX worker stopped".to_string());
    }
    std::thread::Builder::new().name("ofx-chain".into()).spawn(move || remote::render(job)).map(|_| ()).map_err(|e| e.to_string())
}

fn spawn_worker() -> Sender<Job> {
    let (tx, rx) = channel::<Job>();
    std::thread::Builder::new()
        .name("ofx".into())
        .stack_size(host::STACK)
                .spawn(move || {
                    host::background();
                    let _ = host::FETCH.set(fetch);
                    let mut worker = Worker::default();
                    let mut pending: Vec<Job> = Vec::new();
                    while let Ok(job) = rx.recv() {
                        pending.push(job);
                        pending.extend(rx.try_iter());
                        let mut latest: HashMap<Uid, usize> = HashMap::new();
                        for (i, job) in pending.iter().enumerate() {
                            if let Job::Render(r) = job {
                                latest.insert(r.track, i);
                            }
                        }
                        for (i, job) in pending.drain(..).enumerate() {
                            match job {
                                Job::Describe(path, id, reply) => {
                                    let _ = reply.send(worker.describe(&path, &id));
                                }
                                Job::List(path, reply) => {
                                    let _ = reply.send(worker.identifiers(&path));
                                }
                                Job::Destroy(devices) => {
                                    for d in devices {
                                        worker.destroy(d);
                                    }
                                }
                                Job::Retain(live) => {
                                    let dead: Vec<Uid> = worker.instances.keys().filter(|d| d.0 & EXPORT == 0 && !live.contains(d)).copied().collect();
                                    for d in dead {
                                        worker.destroy(d);
                                    }
                                }
                                Job::Render(r) => {
                                    if latest.get(&r.track) != Some(&i) {
                                        let _ = r.reply.send(Done { track: r.track, key: u64::MAX, size: [0, 0], result: Err(String::new()), warning: None, feedback: Vec::new() });
                                        continue;
                                    }
                                    let started = std::time::Instant::now();
                                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| worker.chain(&r)))
                                        .unwrap_or_else(|_| Err("OFX plugin panicked".into()));
                                    if std::env::var_os("MMS_OFX_DEBUG").is_some() {
                                        eprintln!("ofx: rendered {}x{} through {} stages in {:?}", r.width, r.height, r.chain.len(), started.elapsed());
                                    }
                                    let feedback = std::mem::take(&mut worker.feedback);
                                    let _ = r.reply.send(Done { track: r.track, key: r.key, size: [r.width as usize, r.height as usize], result, warning: None, feedback });
                                }
                            }
                        }
                    }
                })
        .expect("spawn ofx worker");
    tx
}

const EXPORT: u64 = 1 << 63;

#[allow(clippy::too_many_arguments)]
pub fn render_frame(pixels: Arc<Vec<u8>>, size: [usize; 2], time: f64, fps: f64, chain: &[Step], images: Vec<Image>, source: Option<PathBuf>) -> Result<Vec<u8>, String> {
    let (tx, rx) = channel();
    let chain = chain
        .iter()
        .map(|step| match step {
            Step::Plugin(s) => Step::Plugin(Stage { device: Uid(s.device.0 | EXPORT), ..s.clone() }),
            builtin => builtin.clone(),
        })
        .collect();
    let job = RenderJob { track: Uid(EXPORT), key: 0, width: size[0] as u32, height: size[1] as u32, pixels, time, fps, chain, images, source, reply: tx };
    submit(job)?;
    let done = rx.recv_timeout(Duration::from_secs(600)).map_err(|_| "OFX render timed out".to_string())?;
    match done.warning {
        Some(warning) => Err(format!("{warning}. Remove or disable it to export.")),
        None => done.result,
    }
}

pub fn release_export(devices: impl IntoIterator<Item = Uid>) {
    let devices = devices.into_iter().map(|d| Uid(d.0 | EXPORT)).collect();
    if remote::in_process() {
        let _ = worker().send(Job::Destroy(devices));
    } else {
        remote::destroy(devices);
    }
}

pub fn describe(bundle: &Path, id: &str) -> Result<Description, String> {
    if !remote::in_process() {
        return remote::describe(bundle, id);
    }
    let (tx, rx) = channel();
    worker().send(Job::Describe(bundle.to_path_buf(), id.to_string(), tx)).map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(60)).map_err(|_| "OFX plugin did not respond".to_string())?
}

pub fn identifiers(bundle: &Path) -> Result<Vec<String>, String> {
    if !remote::in_process() {
        return remote::identifiers(bundle);
    }
    let (tx, rx) = channel();
    worker().send(Job::List(bundle.to_path_buf(), tx)).map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(60)).map_err(|_| "OFX plugin did not respond".to_string())?
}

pub fn scan(bundle: &Path) -> Result<Vec<PluginInfo>, String> {
    let ids = identifiers(bundle)?;
    let mut out = Vec::new();
    for id in ids {
        match describe(bundle, &id) {
            Ok(d) => out.push(PluginInfo {
                format: PluginFormat::Ofx,
                id: d.id,
                name: d.name,
                vendor: d.vendor,
                path: bundle.to_path_buf(),
                instrument: false,
            }),
            Err(e) => eprintln!("ofx scan: {e}"),
        }
    }
    Ok(out)
}

pub fn device_params(description: &Description) -> Vec<Param> {
    description
        .params
        .iter()
        .map(|p| {
            let input = description.params.iter().find(|q| q.name.to_lowercase().contains("input colo")).is_some_and(|q| q.id == p.id);
            let default = match p.labels.iter().position(|l| l == "sRGB") {
                Some(srgb) if input => srgb,
                _ => p.default.round().max(0.0) as usize,
            };
            let mut param = if p.labels.is_empty() {
                Param::new(&p.name, p.min as f32, p.max as f32, p.default as f32, "")
            } else {
                Param::choice(&p.name, &p.labels, default)
            };
            param.id = p.id;
            param
        })
        .collect()
}

pub fn create_device(id: Uid, info: &PluginInfo) -> Result<Device, String> {
    let description = describe(&info.path, &info.id)?;
    Ok(Device {
        samples: Vec::new(),
        sidechain: None,
        inputs: description.inputs.clone(),
        extras: description.extras.clone(),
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
        kind: DeviceKind::VideoFx,
        enabled: true,
        params: device_params(&description),
        plugin: Some(PluginRef { format: PluginFormat::Ofx, id: info.id.clone(), path: info.path.clone(), state: None }),
    })
}

pub fn stage_inputs(device: &Device) -> Vec<(String, Uid)> {
    device.inputs.iter().filter(|i| !i.main).filter_map(|i| Some((i.clip.clone(), i.source?))).collect()
}

struct Output {
    requested: Option<u64>,
    shown: Option<u64>,
    since: Option<std::time::Instant>,
    busy: bool,
    texture: Option<TextureHandle>,
    error: Option<String>,
    image: Option<Image>,
    /// How long its frames take, on average: playback asks this far ahead so they come in time.
    render: Option<Duration>,
}

pub struct Rack {
    tx: Sender<Done>,
    rx: Receiver<Done>,
    outputs: HashMap<Uid, Output>,
    waker: crate::plugin::Waker,
    live: HashSet<Uid>,
    wanted: HashSet<Uid>,
    updates: Vec<(Uid, u32, f64)>,
    pub disabled: HashMap<Uid, Arc<HashSet<u32>>>,
    states: HashMap<Uid, Arc<[u8]>>,
}

pub struct Frame<'a> {
    pub track: Uid,
    pub pixels: Arc<Vec<u8>>,
    pub size: [usize; 2],
    pub time: f64,
    pub fps: f64,
    pub chain: &'a [Step],
    pub images: Vec<Image>,
    pub source: Option<PathBuf>,
}

impl Rack {
    pub fn new(waker: crate::plugin::Waker) -> Self {
        let (tx, rx) = channel();
        Self { tx, rx, outputs: HashMap::new(), waker, live: HashSet::new(), wanted: HashSet::new(), updates: Vec::new(), disabled: HashMap::new(), states: HashMap::new() }
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        for done in self.rx.try_iter().collect::<Vec<_>>() {
            for (device, feedback) in &done.feedback {
                self.updates.extend(feedback.values.iter().map(|(pid, v)| (*device, *pid, *v)));
                if let Some(disabled) = &feedback.disabled {
                    self.disabled.insert(*device, Arc::new(disabled.iter().copied().collect()));
                }
                if let Some(state) = &feedback.state {
                    self.states.insert(*device, Arc::from(state.as_slice()));
                }
            }
            let Some(out) = self.outputs.get_mut(&done.track) else { continue };
            out.busy = false;
            if let Some(since) = out.since {
                let took = since.elapsed();
                out.render = Some(out.render.map_or(took, |r| r.mul_f32(0.7) + took.mul_f32(0.3)));
            }
            if done.key == u64::MAX {
                continue;
            }
            match done.result {
                Ok(pixels) => {
                    let image = ColorImage::from_rgba_unmultiplied(done.size, &pixels);
                    out.image = Some((done.track, Arc::new(pixels), done.size));
                    match &mut out.texture {
                        Some(t) => t.set(image, TextureOptions::LINEAR),
                        None => out.texture = Some(ctx.load_texture(format!("ofx:{}", done.track.0), image, TextureOptions::LINEAR)),
                    }
                    out.shown = Some(done.key);
                    out.error = done.warning;
                }
                Err(e) => {
                    out.shown = Some(done.key);
                    out.error = Some(e);
                }
            }
        }
    }

    pub fn process(&mut self, ctx: &egui::Context, frame: Frame) -> (Option<TextureId>, Option<String>) {
        self.poll(ctx);
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (Arc::as_ptr(&frame.pixels) as usize).hash(&mut h);
            frame.size.hash(&mut h);
            for (track, pixels, size) in &frame.images {
                track.hash(&mut h);
                (Arc::as_ptr(pixels) as usize).hash(&mut h);
                size.hash(&mut h);
            }
            for step in frame.chain {
                let stage = match step {
                    Step::Plugin(stage) => stage,
                    Step::Builtin(effects) => {
                        format!("{effects:?}").hash(&mut h);
                        continue;
                    }
                };
                stage.device.hash(&mut h);
                stage.id.hash(&mut h);
                for (id, v) in &stage.values {
                    id.hash(&mut h);
                    v.to_bits().hash(&mut h);
                }
                stage.inputs.hash(&mut h);
                stage.main.hash(&mut h);
                for (name, value) in &stage.extras {
                    name.hash(&mut h);
                    match value {
                        ExtraValue::Text(text) => text.hash(&mut h),
                        ExtraValue::Curves(curves) => {
                            for (x, y) in curves.iter().flatten() {
                                x.to_bits().hash(&mut h);
                                y.to_bits().hash(&mut h);
                            }
                        }
                    }
                }
            }
            h.finish() & (u64::MAX >> 1)
        };
        let out = self.outputs.entry(frame.track).or_insert(Output { requested: None, shown: None, since: None, busy: false, texture: None, error: None, image: None, render: None });
        let gap = Duration::from_millis(42);
        let waited = out.since.map_or(gap, |t| t.elapsed());
        if out.requested != Some(key) && !out.busy && waited < gap {
            ctx.request_repaint_after(gap - waited);
        }
        if out.requested != Some(key) && !out.busy && waited >= gap {
            out.requested = Some(key);
            out.busy = true;
            out.since = Some(std::time::Instant::now());
            let reply = self.tx.clone();
            let waker = self.waker.clone();
            let (wtx, wrx) = channel::<Done>();
            std::thread::spawn(move || {
                if let Ok(done) = wrx.recv() {
                    let _ = reply.send(done);
                    waker();
                }
            });
            let job = RenderJob {
                track: frame.track,
                key,
                width: frame.size[0] as u32,
                height: frame.size[1] as u32,
                pixels: frame.pixels,
                time: frame.time,
                fps: frame.fps,
                chain: frame.chain.to_vec(),
                images: frame.images,
                source: frame.source,
                reply: wtx,
            };
            if let Err(e) = submit(job) {
                out.busy = false;
                out.error = Some(e);
            }
        }
        if out.requested != out.shown || out.busy {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        (out.texture.as_ref().map(|t| t.id()), out.error.clone())
    }

    pub fn messages(&self) -> Vec<(Uid, String)> {
        self.outputs.iter().filter_map(|(track, o)| Some((*track, o.error.clone()?))).collect()
    }

    pub fn image(&self, track: Uid) -> Option<Image> {
        self.outputs.get(&track).and_then(|o| o.image.clone())
    }

    /// How far ahead of the playhead to ask for a track's frames while playing, in seconds: as long
    /// as they take to render, so each is ready when its moment is heard.
    pub fn lead(&self, track: Uid) -> f64 {
        self.outputs.get(&track).and_then(|o| o.render).map_or(0.0, |r| r.as_secs_f64().min(1.0))
    }

    pub fn busy(&self, track: Uid) -> bool {
        self.outputs.get(&track).is_some_and(|o| o.busy && o.since.is_some_and(|t| t.elapsed() > Duration::from_millis(300)))
    }

    pub fn apply(&mut self, project: &mut crate::model::Project) -> bool {
        let mut changed = false;
        for (device, pid, value) in self.updates.drain(..) {
            let Some(d) = project.tracks.iter_mut().flat_map(|t| t.devices.iter_mut()).find(|d| d.id == device) else { continue };
            if let Some(p) = d.params.iter_mut().find(|p| p.id == pid) {
                if p.labels.is_empty() {
                    p.min = p.min.min(value as f32);
                    p.max = p.max.max(value as f32);
                }
                let normalized = p.normalize(value as f32);
                if (p.value - normalized).abs() > 1e-6 {
                    p.value = normalized;
                    changed = true;
                }
            }
        }
        for track in &mut project.tracks {
            for d in &mut track.devices {
                if let (Some(plugin), Some(state)) = (&mut d.plugin, self.states.get(&d.id))
                    && plugin.state.as_ref() != Some(state)
                {
                    plugin.state = Some(state.clone());
                    changed = true;
                }
            }
        }
        changed
    }

    /// Unloads the plugins of devices that were removed or disabled.
    pub fn retain(&mut self, project: &crate::model::Project) {
        let devices = || project.tracks.iter().flat_map(|t| &t.devices).filter(|d| d.plugin.as_ref().is_some_and(|p| p.format == PluginFormat::Ofx));
        let live: HashSet<Uid> = devices().filter(|d| d.on()).map(|d| d.id).collect();
        if live == self.live {
            return;
        }
        let present: HashSet<Uid> = devices().map(|d| d.id).collect();
        let tracks: HashSet<Uid> = project.tracks.iter().filter(|t| t.devices.iter().any(|d| present.contains(&d.id))).map(|t| t.id).collect();
        self.outputs.retain(|t, _| tracks.contains(t));
        self.disabled.retain(|d, _| present.contains(d));
        self.states.retain(|d, _| present.contains(d));
        self.tell_live(live);
    }

    /// Has only the plugins of these devices loaded.
    fn tell_live(&mut self, live: HashSet<Uid>) {
        self.live = live.clone();
        if remote::in_process() {
            let _ = worker().send(Job::Retain(live));
        } else {
            remote::retain(&live);
        }
    }

    /// Puts a plugin into `state`, as someone else has it: it is made again in it when its picture
    /// is next drawn.
    pub fn set_state(&mut self, device: Uid, state: &Arc<[u8]>) {
        self.states.insert(device, state.clone());
        let mut others = self.live.clone();
        // The next `retain` has it again.
        if others.remove(&device) {
            self.tell_live(others);
        }
    }

    /// Unloads every plugin, for a project going into the background. Their states are already in
    /// the project.
    pub fn unload_all(&mut self) {
        self.retain(&crate::model::Project::empty());
        self.updates.clear();
    }

    /// Keeps the plugins of tracks with video at or just ahead of the playhead loaded, and loads them early.
    /// The rest are unloaded once they have been idle for a while.
    pub fn schedule(&mut self, project: &crate::model::Project, beat: f64) {
        if remote::in_process() {
            return;
        }
        let ahead = project.seconds_to_beats(LOOKAHEAD);
        let soon = |t: &crate::model::Track| {
            crate::ui::preview::generates(t) || t.plays_films() || t.clips.iter().any(|c| !c.muted && c.kind().is_picture() && c.end() > beat && c.start < beat + ahead)
        };
        let devices = || project.tracks.iter().filter(|t| soon(t)).flat_map(|t| &t.devices).filter(|d| self.live.contains(&d.id));
        let wanted: HashSet<Uid> = devices().map(|d| d.id).collect();
        if wanted == self.wanted {
            return;
        }
        let list = devices()
            .filter_map(|d| {
                let plugin = d.plugin.as_ref()?;
                let path = crate::plugin::locate(plugin.format, &plugin.id, &plugin.path).unwrap_or_else(|| plugin.path.clone());
                Some((d.id, path, plugin.id.clone()))
            })
            .collect();
        remote::want(list);
        self.wanted = wanted;
    }
}

/// How far ahead of the playhead, in seconds, plugins are loaded.
const LOOKAHEAD: f64 = 6.0;

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(name: &str) -> Option<PathBuf> {
        let root = std::env::var_os("MMS_OFX_TEST").map(PathBuf::from)?;
        Some(root.join(format!("{name}.ofx.bundle")))
    }

    #[test]
    fn built_in_effects_in_a_chain_run_on_its_frame() {
        if crate::compositor::Gpu::headless().is_err() {
            return;
        }
        // A frame red at the top, blue at the bottom, greyed by a Color device in the chain.
        let (w, h) = (4usize, 2usize);
        let pixels: Vec<u8> = (0..w * h).flat_map(|i| if i < w { [200, 40, 40, 255] } else { [40, 40, 200, 255] }).collect();
        let grey = crate::compositor::Effect::Grade(crate::compositor::Grade { saturation: 0.0, ..Default::default() });
        let (reply, _) = channel();
        let job = RenderJob { track: Uid(1), key: 0, width: w as u32, height: h as u32, pixels: Arc::new(pixels), time: 0.0, fps: 25.0, chain: vec![Step::Builtin(vec![grey])], images: Vec::new(), source: None, reply };
        let out = run_chain(&job, |_, _, _, _| unreachable!("no plugins in this chain")).unwrap();
        let (top, bottom) = (&out[..4], &out[w * 4..w * 4 + 4]);
        assert!(top[0].abs_diff(top[2]) <= 2 && bottom[0].abs_diff(bottom[2]) <= 2, "greyed: {top:?} {bottom:?}");
        let luma = |p: [f32; 3]| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
        assert!(top[0] as f32 > luma([200.0, 40.0, 40.0]) - 3.0 && (bottom[0] as f32) < luma([40.0, 40.0, 200.0]) + 3.0, "and the right way up: {top:?} {bottom:?}");
    }

    #[test]
    #[ignore]
    fn spektrafilm_describes_and_renders() {
        let Some(path) = bundle("spektrafilm") else { return };
        let infos = scan(&path).unwrap();
        assert!(!infos.is_empty(), "no plugins");
        let info = &infos[0];
        let d = describe(&path, &info.id).unwrap();
        eprintln!("{} ({}) {} params", d.name, d.id, d.params.len());
        for p in d.params.iter().take(12) {
            eprintln!("  {} [{}..{}] = {} {:?}", p.name, p.min, p.max, p.default, p.labels);
        }
        let (w, h) = (64usize, 36usize);
        let pixels: Vec<u8> = (0..w * h).flat_map(|i| [((i % w) * 4) as u8, ((i / w) * 7) as u8, 128, 255]).collect();
        let (tx, rx) = channel();
        let job = RenderJob {
            track: Uid(1),
            key: 1,
            width: w as u32,
            height: h as u32,
            pixels: Arc::new(pixels.clone()),
            time: 0.0,
            fps: 25.0,
            chain: vec![Step::Plugin(Stage { device: Uid(2), path: path.clone(), id: info.id.clone(), values: Vec::new(), state: None, inputs: Vec::new(), main: Some("Source".into()), extras: Vec::new() })],
            images: Vec::new(),
            source: None,
            reply: tx,
        };
        worker().send(Job::Render(Box::new(job))).unwrap();
        let done = rx.recv_timeout(Duration::from_secs(120)).unwrap();
        let out = done.result.unwrap();
        assert_eq!(out.len(), pixels.len());
        let diff: u64 = out.iter().zip(&pixels).map(|(a, b)| (*a as i64 - *b as i64).unsigned_abs()).sum();
        eprintln!("mean change {}", diff as f64 / out.len() as f64);
        assert!(out.iter().any(|v| *v != 0));
    }

    /// With `MMS_OFX_TEST` a folder holding Natron's Misc.ofx.bundle (openfx-misc).
    #[test]
    #[ignore]
    fn a_keyed_picture_keeps_its_transparency_through_a_plugin() {
        let Some(path) = bundle("Misc") else { return };
        // Green on the left half, a person on the right, keyed, then inverted (but not its alpha).
        let (w, h) = (8usize, 4usize);
        let pixels: Vec<u8> = (0..w * h).flat_map(|i| if i % w < w / 2 { [0, 177, 64, 255] } else { [224, 172, 140, 255] }).collect();
        let key = crate::compositor::Effect::Key(crate::compositor::Key::default());
        let invert = Stage { device: Uid(2), path, id: "net.sf.openfx.Invert".into(), values: vec![(16, 0.0)], state: None, inputs: Vec::new(), main: Some("Source".into()), extras: Vec::new() };
        let (tx, rx) = channel();
        let job = RenderJob { track: Uid(1), key: 1, width: w as u32, height: h as u32, pixels: Arc::new(pixels), time: 0.0, fps: 25.0, chain: vec![Step::Builtin(vec![key]), Step::Plugin(invert)], images: Vec::new(), source: None, reply: tx };
        worker().send(Job::Render(Box::new(job))).unwrap();
        let out = rx.recv_timeout(Duration::from_secs(120)).unwrap().result.unwrap();
        let at = |x: usize| &out[(w + x) * 4..(w + x) * 4 + 4];
        assert_eq!(at(0)[3], 0, "the screen stays see-through: {:?}", at(0));
        assert_eq!(at(w - 1)[3], 255, "the person stays whole: {:?}", at(w - 1));
        assert!(at(w - 1)[..3].iter().zip([224u8, 172, 140]).all(|(a, b)| a.abs_diff(255 - b) <= 3), "and inverted: {:?}", at(w - 1));
    }
}


#[cfg(test)]
mod parameters {
    use super::*;

    #[test]
    #[ignore]
    fn edits_reach_a_running_instance() {
        let Some(root) = std::env::var_os("MMS_OFX_TEST").map(PathBuf::from) else { return };
        let path = root.join("spektrafilm.ofx.bundle");
        let d = describe(&path, "org.spektrafilm").unwrap();
        let set = |values: &mut Vec<(u32, f64)>, id: u32, v: f64| values.iter_mut().find(|x| x.0 == id).unwrap().1 = v;
        let mut values: Vec<(u32, f64)> = device_params(&d).iter().map(|p| (p.id, p.denormalize(p.default) as f64)).collect();
        let run = |values: &[(u32, f64)]| {
            let (tx, rx) = channel();
            let pixels: Vec<u8> = (0..160 * 90).flat_map(|_| [100u8, 120, 140, 255]).collect();
            let job = RenderJob { track: Uid(5), key: 1, width: 160, height: 90, pixels: Arc::new(pixels), time: 0.0, fps: 25.0, chain: vec![Step::Plugin(Stage { device: Uid(500), path: path.clone(), id: d.id.clone(), values: values.to_vec(), state: None, inputs: Vec::new(), main: Some("Source".into()), extras: Vec::new() })], images: Vec::new(), source: None, reply: tx };
            worker().send(Job::Render(Box::new(job))).unwrap();
            let done = rx.recv_timeout(Duration::from_secs(120)).unwrap();
            (done.result.unwrap()[..3].to_vec(), done.feedback)
        };
        let (stale, fb) = run(&values);
        let before = run(&values).0;
        assert_eq!(stale, before, "a stale request undid the plugin's own changes");
        for (id, v) in fb.iter().flat_map(|f| f.1.values.clone()) {
            set(&mut values, id, v);
        }
        assert_eq!(run(&values).0, before);
        set(&mut values, 1708, 3.0);
        let (after, fb) = run(&values);
        assert_ne!(before, after, "exposure change had no effect");
        assert!(fb.iter().flat_map(|f| f.1.values.clone()).all(|v| v.0 != 1708), "plugin reverted exposure");
    }
}
