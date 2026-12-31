//! Presets for devices: how one is set, kept in a file of its own with the samples it plays (a
//! `.mmsd`, see `file::preset`).
//!
//! Built-in presets come from `presets/` in the source; yours are kept in
//! `presets/devices/audio/<device>/` (instruments and audio and note effects) or
//! `presets/devices/video/<device>/` in the config directory, and replace a built-in one of the
//! same name. Loading a preset sets every parameter: those it doesn't name go back to their defaults,
//! and the Audio modulators moving the device's own parameters become the preset's, listening to what
//! those there did.
//!
//! A plugin's are kept in `presets/plugins/<format>/<id>/`. One has the state the plugin saves itself
//! in, so it is for that plugin in that format alone: only its maker knows what a state means, and
//! whether its other formats' are the same. An OFX plugin has nearly all of itself in its parameters,
//! which its presets have by name as a built-in device's do. The presets a plugin offers itself (see
//! `plugin::offered`) are listed with yours, where they are left.
//!
//! A built-in preset is made or changed in the app: saved, then its file copied to where it goes
//! under `presets/`. What it says it is (its `description`) stays with one saved over it.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use crate::file::preset::{self as file, EXTENSION};
use crate::media_store;
use crate::plugin::offered::{self, Offered, Origin};
use crate::model::drum_machine::{self as dm, Kit, Source};
use crate::model::sampler::Sampler;
use crate::model::{Cycle, Device, DeviceKind, Extra, Follow, MediaRef, ModSource, Modulation, Modulator, ParamTarget, Pattern, PluginFormat, Tuning};

/// A built-in preset: where it is under `presets/`, and its file.
type BuiltIn = (&'static str, &'static [u8]);

const BUILT_IN: &[BuiltIn] = include!(concat!(env!("OUT_DIR"), "/presets.rs"));

/// What presets are for: a built-in device, by its name, or a plugin, by its format and id.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Owner {
    Device(String, DeviceKind),
    Plugin(PluginFormat, String),
}

impl Owner {
    pub fn of(device: &Device) -> Self {
        match &device.plugin {
            Some(plugin) => Self::Plugin(plugin.format, plugin.id.clone()),
            None => Self::Device(device.name.clone(), device.kind),
        }
    }

    /// Whether `preset` is for this.
    fn has(&self, preset: &Preset) -> bool {
        match self {
            Self::Device(name, _) => preset.plugin.is_none() && preset.device == *name,
            Self::Plugin(format, id) => preset.plugin.as_ref().is_some_and(|(f, i)| f == format && i == id),
        }
    }

    fn built_in(&self) -> Vec<&'static Preset> {
        match self {
            Self::Device(name, _) => built_in(name),
            Self::Plugin(..) => Vec::new(),
        }
    }

    /// The folder your presets for it are kept in, under the config directory's `presets/`: for a
    /// device `devices/audio/` or `devices/video/` and its name in lower case with dashes, for a
    /// plugin `plugins/`, its format and its id.
    fn folder(&self) -> Option<PathBuf> {
        let presets = home()?.join("presets");
        Some(match self {
            Self::Device(name, kind) => presets.join("devices").join(if *kind == DeviceKind::VideoFx { "video" } else { "audio" }).join(slug(name)),
            Self::Plugin(format, id) => presets.join("plugins").join(format.key()).join(slug(id)),
        })
    }
}

/// The folder yours are kept in: the config directory, or in a test one of its own.
fn home() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(dir) = HOME.with_borrow(Clone::clone) {
        return Some(dir);
    }
    crate::config::dir()
}

#[cfg(test)]
thread_local! {
    pub(crate) static HOME: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[derive(Clone, PartialEq, Debug)]
pub struct Preset {
    pub name: String,
    /// What its device is called.
    pub device: String,
    /// The plugin it is for, by format and id, when it is for one.
    pub plugin: Option<(PluginFormat, String)>,
    /// The state the plugin is in, as it was captured; one read from a file leaves it there (see
    /// `state`).
    pub(crate) state: Option<Arc<[u8]>>,
    /// Where it is, for one that a plugin offers itself.
    pub origin: Option<Origin>,
    /// What it is among there, which `name` starts with; empty for one in no group.
    pub group: String,
    /// An OFX plugin's settings that aren't numbers.
    pub(crate) extras: Vec<Extra>,
    /// What it is, in a sentence; empty for one that doesn't say.
    pub description: String,
    /// By name, each as `Param::written` has it.
    pub(crate) params: Vec<(String, String)>,
    /// By the device's slots.
    pub(crate) samples: Vec<(usize, Sample)>,
    pub(crate) cycle: Option<Cycle>,
    pub(crate) shapes: Vec<Cycle>,
    /// A Polysynth's tuning from a scale file: its name and its degrees in cents.
    pub(crate) tuning: Option<Tuning>,
    pub(crate) pattern: Option<Pattern>,
    /// What a Script has written in it.
    pub(crate) script: Option<crate::model::Script>,
    pub(crate) kit: Option<Kit>,
    /// A Sampler's zones and how it slices its loop, their files among the samples.
    pub(crate) sampler: Option<Sampler>,
    /// What each note's expressions move of the device's own parameters, `in_order`, when the
    /// preset says (one that doesn't leaves the device's as they are).
    pub(crate) expressions: Option<Vec<Expression>>,
    /// The sounds that move the device's own parameters.
    pub(crate) followers: Vec<Follower>,
    /// The file it was read from, for one of yours; built-in ones have none.
    pub path: Option<PathBuf>,
    pub(crate) built_in: Option<&'static BuiltIn>,
}

/// A sample a preset plays.
#[derive(Clone, PartialEq, Debug)]
pub struct Sample {
    /// What its preset's file keeps it as, made from what is in it; none for one that wasn't there
    /// to be kept.
    pub id: Option<String>,
    /// Where it was taken from; its name, in a preset read from a file that keeps it.
    pub file: PathBuf,
}

impl Sample {
    fn of(media: &MediaRef) -> Option<Self> {
        let file = media.path.clone()?;
        Some(Self { id: media_store::content_id(&file), file })
    }

    pub fn name(&self) -> String {
        self.file.file_name().map_or_else(|| "sample".into(), |n| n.to_string_lossy().into_owned())
    }

    fn media(&self) -> MediaRef {
        match &self.id {
            Some(id) => crate::file::media_ref(id, self.file.to_str()),
            None => {
                let mut media = MediaRef::default();
                media.set_path(self.file.clone());
                media
            }
        }
    }

    /// Whether `media` is this sample, wherever it is.
    fn is(&self, media: &MediaRef) -> bool {
        match &self.id {
            Some(id) => media.id.as_ref() == Some(id) || media.path.as_deref().and_then(media_store::content_id).as_ref() == Some(id),
            None => media.path.as_ref() == Some(&self.file),
        }
    }
}

/// A note's pressure, timbre or pitch moving a parameter of the device playing it: a share of the
/// parameter's range at full.
#[derive(Clone, PartialEq, Debug)]
pub struct Expression {
    pub source: ModSource,
    pub param: String,
    pub amount: f32,
}

/// Expressions in the order presets keep them: by what moves them, then by parameter.
pub(crate) fn in_order(mut all: Vec<Expression>) -> Vec<Expression> {
    all.sort_by(|a, b| (a.source.key(), &a.param).cmp(&(b.source.key(), &b.param)));
    all
}

/// What the notes' expressions move of `device`'s own parameters.
fn expressions(device: &Device) -> Vec<Expression> {
    let all = device.modulators.iter().filter(|m| m.source.per_note()).flat_map(|m| m.targets.iter().map(move |t| (m.source, t)));
    in_order(
        all.filter_map(|(source, t)| match t.target {
            ParamTarget::Device { device: id, param } if id == device.id => Some(Expression { source, param: device.params.get(param)?.name.clone(), amount: t.amount }),
            _ => None,
        })
        .collect(),
    )
}

/// What the notes' expressions move of `device`'s own parameters becomes `wanted`: each
/// expression's first modulator takes its mappings (one is added where there is none), keeping
/// whatever it maps on other devices; one left mapping nothing goes.
fn set_expressions(device: &mut Device, wanted: &[Expression]) {
    if expressions(device) == wanted {
        return;
    }
    let id = device.id;
    for m in device.modulators.iter_mut().filter(|m| m.source.per_note()) {
        m.targets.retain(|t| !matches!(t.target, ParamTarget::Device { device: d, .. } if d == id));
    }
    for source in [ModSource::Pressure, ModSource::Timbre, ModSource::Pitch] {
        let targets: Vec<Modulation> = wanted
            .iter()
            .filter(|e| e.source == source)
            .filter_map(|e| Some(Modulation { target: ParamTarget::Device { device: id, param: device.params.iter().position(|p| p.name == e.param)? }, amount: e.amount }))
            .collect();
        if targets.is_empty() {
            continue;
        }
        match device.modulators.iter_mut().find(|m| m.source == source) {
            Some(m) => m.targets.extend(targets),
            None => {
                device.add_modulator(Modulator::expression(source, targets));
            }
        }
    }
    device.modulators.retain(|m| !m.source.per_note() || !m.targets.is_empty());
}

/// An Audio modulator of a preset: how it follows what it listens to, and the parameters of its
/// device it moves, by name, each by a share of its range at full. Which sound it is belongs to the
/// project: a preset's has none.
#[derive(Clone, PartialEq, Debug)]
pub struct Follower {
    pub follow: Follow,
    pub targets: Vec<(String, f32)>,
}

/// The Audio modulators that move `device`'s own parameters.
fn followers(device: &Device) -> Vec<Follower> {
    let own = |t: &Modulation| match t.target {
        ParamTarget::Device { device: id, param } if id == device.id => Some((device.params.get(param)?.name.clone(), t.amount)),
        _ => None,
    };
    let all = device.modulators.iter().filter(|m| m.source == ModSource::Audio);
    all.map(|m| Follower { follow: Follow { from: None, ..m.follow.clone() }, targets: m.targets.iter().filter_map(own).collect() }).filter(|f| !f.targets.is_empty()).collect()
}

/// The Audio modulators that move `device`'s own parameters become `wanted`, each listening to what
/// the one in its place did. What they moved on other devices they go on moving.
fn set_followers(device: &mut Device, wanted: &[Follower]) {
    // The same but for the digits a file leaves out.
    let alike = |a: &Follower, b: &Follower| a.targets == b.targets && a.follow.params.iter().zip(&b.follow.params).all(|(p, q)| p.same(p.value, q.value));
    let has = followers(device);
    if has.len() == wanted.len() && has.iter().zip(wanted).all(|(a, b)| alike(a, b)) {
        return;
    }
    let id = device.id;
    let own = |t: &Modulation| matches!(t.target, ParamTarget::Device { device: d, .. } if d == id);
    let mut sources = Vec::new();
    device.modulators.retain_mut(|m| {
        if m.source != ModSource::Audio || !m.targets.iter().any(own) {
            return true;
        }
        sources.push(m.follow.from);
        m.targets.retain(|t| !own(t));
        !m.targets.is_empty()
    });
    for (i, f) in wanted.iter().enumerate() {
        let targets = f.targets.iter().filter_map(|(name, amount)| Some(Modulation { target: ParamTarget::Device { device: id, param: device.params.iter().position(|p| p.name == *name)? }, amount: *amount })).collect();
        let from = sources.get(i).or(sources.last()).copied().flatten();
        device.add_modulator(Modulator { follow: Follow { from, ..f.follow.clone() }, ..Modulator::audio(None, targets) });
    }
}

impl Preset {
    /// A preset of how `device` is set now, a plugin with the state it is in.
    pub fn capture(device: &Device, name: &str) -> Self {
        let plugin = device.plugin.as_ref();
        let state = plugin.and_then(|p| p.state.clone());
        // A state has them in it, but for an OFX plugin's.
        let told = plugin.is_none_or(|p| p.format == PluginFormat::Ofx) || state.is_none();
        Self {
            name: name.to_string(),
            device: device.name.clone(),
            plugin: plugin.map(|p| (p.format, p.id.clone())),
            state,
            origin: None,
            group: String::new(),
            extras: device.extras.clone(),
            description: String::new(),
            params: device.params.iter().filter(|_| told).map(|p| (p.name.clone(), p.written())).collect(),
            samples: device.media().into_iter().enumerate().filter_map(|(slot, media)| Some((slot, Sample::of(media?)?))).collect(),
            cycle: device.cycle.clone(),
            shapes: device.shapes.clone(),
            tuning: device.tuning.clone(),
            pattern: device.pattern,
            script: device.script.clone(),
            kit: device.kit.clone(),
            sampler: device.sampler.as_ref().map(bare),
            expressions: (plugin.is_none() && device.takes_expression()).then(|| expressions(device)),
            followers: if plugin.is_none() { followers(device) } else { Vec::new() },
            path: None,
            built_in: None,
        }
    }

    /// One that the plugin of `owner` offers.
    fn offered(offered: &Offered, format: PluginFormat, id: &str) -> Self {
        let name = if offered.group.is_empty() { offered.name.clone() } else { format!("{}/{}", offered.group, offered.name) };
        Self {
            name,
            device: String::new(),
            plugin: Some((format, id.to_string())),
            state: None,
            origin: Some(offered.origin.clone()),
            group: offered.group.clone(),
            extras: Vec::new(),
            description: offered.about.clone(),
            params: Vec::new(),
            samples: Vec::new(),
            cycle: None,
            shapes: Vec::new(),
            tuning: None,
            pattern: None,
            script: None,
            kit: None,
            sampler: None,
            expressions: None,
            followers: Vec::new(),
            path: None,
            built_in: None,
        }
    }

    /// What it is called in its group.
    pub fn title(&self) -> &str {
        self.name.strip_prefix(self.group.as_str()).map_or(&self.name, |rest| rest.trim_start_matches('/'))
    }

    /// The state it puts its plugin into, if it has one: a preset that only the plugin can read
    /// hasn't.
    pub fn state(&self) -> Result<Option<Arc<[u8]>>, String> {
        match (&self.state, &self.path, &self.origin, &self.plugin) {
            (None, Some(path), _, Some(_)) => file::load_state(path),
            (None, _, Some(Origin::File(path)), Some((format, id))) => Ok(Some(offered::state_in(*format, id, path)?.into())),
            _ => Ok(self.state.clone()),
        }
    }

    /// Its samples as a device takes them, by slot: those kept in its file written out to the media
    /// store the first time.
    fn media(&self) -> Vec<(usize, MediaRef)> {
        if self.samples.iter().filter_map(|(_, s)| s.id.as_ref()).any(|id| media_store::resolve(id).is_none()) {
            let written = match (&self.path, self.built_in) {
                (Some(path), _) => file::open(path).and_then(file::extract_samples),
                (None, Some((_, bytes))) => file::extract_samples(Cursor::new(*bytes)),
                (None, None) => Ok(()),
            };
            if let Err(e) = written {
                eprintln!("{}'s samples: {e}", self.name);
            }
        }
        self.samples.iter().map(|(slot, s)| (*slot, s.media())).collect()
    }

    /// The samples it names that aren't there.
    pub fn missing_samples(&self) -> Vec<PathBuf> {
        self.media().into_iter().filter_map(|(_, m)| m.path).filter(|p| !p.is_file()).collect()
    }

    /// Its first sample, as the device it is for takes it: a Kick Synth's click.
    pub fn first_sample(&self) -> Option<MediaRef> {
        self.media().into_iter().find(|(slot, _)| *slot == 0).map(|(_, m)| m)
    }

    /// Sets every parameter of `device` from the preset, the ones it doesn't name to their
    /// defaults, and its samples. Says what it has that the device doesn't: parameters, and choices
    /// of theirs.
    pub fn apply(&self, device: &mut Device) -> Vec<String> {
        let unknown = self.set(device);
        let media = self.media();
        for (slot, sample) in device.media_mut().into_iter().enumerate() {
            *sample = media.iter().find(|(s, _)| *s == slot).map(|(_, m)| m.clone());
        }
        unknown
    }

    /// `apply`, but for the samples: it reads and writes no files.
    fn set(&self, device: &mut Device) -> Vec<String> {
        device.preset = Some(self.name.clone());
        // A script has its knobs with it.
        if let Some(was) = &device.script {
            let script = self.script.clone().unwrap_or_else(|| crate::model::Script::new(was.language));
            device.set_script(script);
        }
        // What a plugin's state sets it says itself, once it is in it.
        if self.plugin.is_none() || !self.params.is_empty() {
            device.params.iter_mut().for_each(|p| p.value = p.default);
        }
        let mut unknown = Vec::new();
        let count = device.params.len();
        let mut next = 0;
        for (name, text) in &self.params {
            // They come in the device's order, so the next one is nearly always the one.
            let Some(at) = (next..count).chain(0..next).find(|i| device.params[*i].name == *name) else {
                unknown.push(name.clone());
                continue;
            };
            next = at + 1;
            let p = &mut device.params[at];
            match p.read(text) {
                Some(value) => p.value = value,
                None => unknown.push(format!("{name} {text}")),
            }
        }
        if self.plugin.is_some() {
            for extra in &mut device.extras {
                if let Some(wanted) = self.extras.iter().find(|x| x.name == extra.name) {
                    *extra = wanted.clone();
                }
            }
            return unknown;
        }
        // A drum machine takes the preset's kit, a device playing a pattern its pattern, and one
        // drawing over a cycle its shape, or the one it starts with where the preset has none.
        let (kind, id) = (device.name.clone(), device.id);
        let new = || Device::create(&kind, id);
        if device.kit.is_some() {
            device.kit = self.kit.clone().or_else(|| new()?.kit);
        }
        if device.sampler.is_some() {
            device.sampler = Some(self.sampler.clone().unwrap_or_default());
        }
        if device.pattern.is_some() {
            device.pattern = self.pattern.or_else(|| new()?.pattern);
        }
        if device.cycle.is_some() {
            device.cycle = self.cycle.clone().or_else(|| new()?.cycle);
        }
        if !device.shapes.is_empty() {
            device.shapes = if self.shapes.len() == device.shapes.len() { self.shapes.clone() } else { new().map(|d| d.shapes).unwrap_or_default() };
        }
        if let Some(wanted) = &self.expressions {
            set_expressions(device, wanted);
        }
        set_followers(device, &self.followers);
        if device.takes_tuning() {
            device.tuning = self.tuning.clone();
        }
        unknown
    }

    /// Whether `device` is set otherwise than this preset sets it.
    fn differs(&self, device: &Device) -> bool {
        let mut fresh = device.clone();
        self.set(&mut fresh);
        for (p, now) in fresh.params.iter_mut().zip(&device.params) {
            if p.same(p.value, now.value) {
                p.value = now.value;
            }
        }
        // A pad is what it plays: the sounds it keeps for its other sources aren't the preset's.
        for (pad, now) in fresh.kit.iter_mut().flat_map(|k| &mut k.pads).zip(device.kit.iter().flat_map(|k| &k.pads)) {
            let heard = |p: &dm::Pad| p.values(now.source).to_vec();
            if pad.source == now.source && dm::template(now.source).iter().zip(heard(pad).into_iter().zip(heard(now))).all(|(p, (a, b))| p.same(a, b)) {
                for source in Source::ALL {
                    *pad.values_mut(source) = now.values(source).to_vec();
                }
            }
        }
        // Its zones are the same wherever their files are, which come with the samples below.
        if let (Some(fresh), Some(now)) = (&mut fresh.sampler, &device.sampler)
            && *fresh == bare(now)
        {
            *fresh = now.clone();
        }
        let mut named = self.samples.iter().peekable();
        let samples = device.media().into_iter().enumerate().all(|(slot, now)| match (named.next_if(|(s, _)| *s == slot), now) {
            (Some((_, sample)), Some(media)) => sample.is(media),
            (None, None) => true,
            _ => false,
        });
        !samples || fresh != *device
    }
}

/// `sampler` without its files, which a preset has among its samples.
fn bare(sampler: &Sampler) -> Sampler {
    let mut bare = sampler.clone();
    for (n, zone) in bare.zones.iter_mut().enumerate() {
        (zone.media, zone.id) = (None, n as u32 + 1);
    }
    bare.slicing.media = None;
    bare
}

fn slug(name: &str) -> String {
    let slug: String = name.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() { "preset".into() } else { slug }
}

/// Whether a device takes presets: every plugin, and every built-in one that has something to set
/// (the Scope hasn't).
pub fn supported(device: &Device) -> bool {
    device.plugin.is_some() || !device.params.is_empty() || device.script.is_some()
}

/// Every built-in preset, by device and then by name, read once.
pub(crate) fn all_built_in() -> &'static [Preset] {
    static READ: LazyLock<Vec<Preset>> = LazyLock::new(|| {
        let mut presets: Vec<Preset> = BUILT_IN.iter().filter_map(|built_in| Some(Preset { built_in: Some(built_in), ..file::read(Cursor::new(built_in.1)).ok()? })).collect();
        presets.sort_by_cached_key(|p| (p.device.clone(), p.name.to_lowercase()));
        presets
    });
    &READ
}

/// The built-in presets for a device, by name.
pub fn built_in(device: &str) -> Vec<&'static Preset> {
    all_built_in().iter().filter(|p| p.device == device).collect()
}

/// A built-in preset of a device by name.
pub(crate) fn built_in_named(device: &str, name: &str) -> Option<&'static Preset> {
    all_built_in().iter().find(|p| p.device == device && p.name == name)
}

/// A preset file as it was read, with when it was changed and its size then.
type OnDisk = (Option<std::time::SystemTime>, u64, Option<Preset>);

/// The files read so far: only those changed since are again.
static FILES: LazyLock<Mutex<HashMap<PathBuf, OnDisk>>> = LazyLock::new(Default::default);

fn read_file(path: &Path) -> Option<Preset> {
    let meta = std::fs::metadata(path).ok()?;
    let (changed, size) = (meta.modified().ok(), meta.len());
    let mut files = FILES.lock().unwrap_or_else(|e| e.into_inner());
    match files.get(path) {
        Some((at, was, preset)) if (*at, *was) == (changed, size) => preset.clone(),
        _ => {
            let preset = file::load(path).ok();
            files.insert(path.to_path_buf(), (changed, size, preset.clone()));
            preset
        }
    }
}

fn read_folder(dir: &Path, owner: &Owner) -> Vec<Preset> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == EXTENSION)).collect();
    files.sort();
    files.iter().filter_map(|path| read_file(path)).filter(|p| owner.has(p)).collect()
}

/// Every preset for a device: the built-in ones, then yours, which replace a built-in one of the
/// same name. For a plugin yours come first, before those it offers, which can be thousands.
pub fn list(owner: &Owner) -> Vec<Preset> {
    let yours = owner.folder().map_or_else(Vec::new, |dir| read_folder(&dir, owner));
    if let Owner::Plugin(format, id) = owner {
        let own = offered::of(*format, id).0;
        let names: std::collections::HashSet<String> = yours.iter().map(|y| y.name.clone()).collect();
        let own = own.iter().map(|o| Preset::offered(o, *format, id)).filter(|p| !names.contains(&p.name));
        return yours.into_iter().chain(own).collect();
    }
    owner.built_in().into_iter().filter(|p| !yours.iter().any(|y| y.name == p.name)).cloned().chain(yours.iter().cloned()).collect()
}

/// The preset called `name`: whole, or as it is in its group.
pub fn find(owner: &Owner, name: &str) -> Option<Preset> {
    let all = listed(owner);
    all.iter().find(|p| p.name.eq_ignore_ascii_case(name)).or_else(|| all.iter().find(|p| p.title().eq_ignore_ascii_case(name))).cloned()
}

/// A device's presets as read, and when.
type Read = (std::time::Instant, Arc<Vec<Preset>>);

/// The presets read last, by device: `list` reads your folder, too slow for a window's header to do
/// each frame.
static READ: LazyLock<Mutex<HashMap<Owner, Read>>> = LazyLock::new(Default::default);

/// How long a device's presets are kept before they are read again, for files added by hand.
const KEPT: std::time::Duration = std::time::Duration::from_secs(2);

/// `list`, read again at most every couple of seconds and at once after saving or deleting one.
pub fn listed(owner: &Owner) -> Arc<Vec<Preset>> {
    let kept = |read: &HashMap<Owner, Read>| read.get(owner).filter(|(at, _)| at.elapsed() < KEPT).map(|(_, presets)| presets.clone());
    if let Some(presets) = kept(&READ.lock().unwrap_or_else(|e| e.into_inner())) {
        return presets;
    }
    // Not while it is locked: what a plugin offers is noted by other threads, which have it forgotten.
    let presets = Arc::new(list(owner));
    READ.lock().unwrap_or_else(|e| e.into_inner()).insert(owner.clone(), (std::time::Instant::now(), presets.clone()));
    presets
}

pub(crate) fn forget_listed() {
    READ.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// The preset `by` places on from the one `device` is on, round the list's ends; from none, the
/// first going on and the last going back.
pub fn step(device: &Device, by: i32) -> Option<Preset> {
    let presets = listed(&Owner::of(device));
    let count = presets.len() as i32;
    if count == 0 {
        return None;
    }
    let at = device.preset.as_deref().and_then(|name| presets.iter().position(|p| p.name == name));
    let index = match at {
        Some(i) => (i as i32 + by).rem_euclid(count),
        None if by > 0 => 0,
        None => count - 1,
    };
    presets.get(index as usize).cloned()
}

/// Whether `device` has been changed from the preset it is on: set from it again, it would differ.
/// Of a plugin that can't be said, as one may write down the same state otherwise each time.
pub fn edited(device: &Device) -> bool {
    let Some(name) = device.preset.as_deref().filter(|_| device.plugin.is_none()) else { return false };
    listed(&Owner::of(device)).iter().find(|p| p.name == name).is_none_or(|p| p.differs(device))
}

/// Saves how `device` is set now as one of your presets, replacing one of the same name. A plugin has
/// the state it is in with it.
pub fn save(device: &Device, name: &str) -> Result<PathBuf, String> {
    let dir = Owner::of(device).folder().ok_or("there is no config folder to keep presets in")?;
    let path = save_in(&dir, device, name)?;
    forget_listed();
    Ok(path)
}

fn save_in(dir: &Path, device: &Device, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("a preset needs a name".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let owner = Owner::of(device);
    let existing = read_folder(dir, &owner).into_iter().find(|p| p.name == name);
    let description = existing.as_ref().or(owner.built_in().into_iter().find(|p| p.name == name)).map_or_else(String::new, |p| p.description.clone());
    // Names that differ only in what a file's can't have get files of their own.
    let slug = slug(name);
    let free = || (1..).map(|n| dir.join(if n == 1 { format!("{slug}.{EXTENSION}") } else { format!("{slug}-{n}.{EXTENSION}") })).find(|p| !p.exists());
    let path = existing.and_then(|p| p.path).or_else(free).ok_or("no name is free for its file")?;
    file::save(&Preset { description, ..Preset::capture(device, name) }, &path)?;
    Ok(path)
}

/// Deletes one of your presets. Built-in ones can't be.
pub fn delete(owner: &Owner, name: &str) -> Result<(), String> {
    let dir = owner.folder().ok_or("there is no config folder")?;
    let path = read_folder(&dir, owner).into_iter().find(|p| p.name == name).and_then(|p| p.path).ok_or_else(|| format!("{name} is not one of your presets"))?;
    std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    forget_listed();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::pattern::{Play, Row};
    use crate::model::{AutomationPoint, AutomationShape, Step, Uid};

    fn device(name: &str) -> Device {
        Device::create(name, Uid(1)).unwrap_or_else(|| panic!("{name} is not a device"))
    }

    fn owner(name: &str) -> Owner {
        Owner::of(&device(name))
    }

    /// A preset of `device` that says nothing.
    fn bare(device: &str) -> Preset {
        Preset { name: "Bare".into(), device: device.into(), plugin: None, state: None, origin: None, group: String::new(), extras: Vec::new(), description: String::new(), params: Vec::new(), samples: Vec::new(), cycle: None, shapes: Vec::new(), tuning: None, pattern: None, script: None, kit: None, sampler: None, expressions: None, followers: Vec::new(), path: None, built_in: None }
    }

    fn bytes(preset: &Preset) -> Vec<u8> {
        file::write(Cursor::new(Vec::new()), preset).unwrap().into_inner()
    }

    fn through_file(preset: &Preset) -> Preset {
        through_file_of(&bytes(preset))
    }

    fn through_file_of(bytes: &[u8]) -> Preset {
        file::read(Cursor::new(bytes)).unwrap()
    }

    /// A folder of the test's own, gone when it is done.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("mms-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn media(path: &Path) -> Option<MediaRef> {
        let mut media = MediaRef::default();
        media.set_path(path.to_path_buf());
        Some(media)
    }

    /// `device` with everything a preset keeps set otherwise than it starts, its samples from
    /// `folder`.
    fn changed(name: &str, folder: &Folder) -> Device {
        let mut d = device(name);
        for (i, p) in d.params.iter_mut().enumerate() {
            p.value = (0.137 + i as f32 * 0.377).fract();
        }
        for (slot, sample) in d.samples.iter_mut().enumerate().skip(name.len() % 2) {
            *sample = media(&folder.file(&format!("{name} {slot}.wav"), format!("{name}'s sample {slot}").as_bytes()));
        }
        for (k, shape) in d.shapes.iter_mut().enumerate() {
            *shape = Cycle { length: 1.0 + k as f64, points: vec![AutomationPoint::new(0.0, 0.1 * k as f32), AutomationPoint::new(0.5, 0.9)] };
        }
        if let Some(cycle) = &mut d.cycle {
            let bent = AutomationPoint { shape: AutomationShape::Bezier, handles: [[0.2, 0.3], [0.8, -0.1]], ..AutomationPoint::new(1.1, 0.7) };
            let wavy = AutomationPoint { shape: AutomationShape::Sine, tension: 0.3, ..AutomationPoint::new(2.3, 0.1) };
            *cycle = Cycle { length: 3.3, points: vec![AutomationPoint::new(0.0, 1.0), bent, wavy] };
        }
        if let Some(pattern) = &mut d.pattern {
            pattern.randomize(5);
            pattern.steps[2] = Step { play: Play::Tie, velocity: 35, ratchet: 3, ..pattern.steps[2] };
            pattern.steps[20] = Step::note(50).accented().sliding();
            pattern.set_length(9);
        }
        if let Some(kit) = &mut d.kit {
            for (i, pad) in kit.pads.iter_mut().enumerate() {
                pad.name = format!("Pad \"{i}\" & <Co>");
                pad.note = 60 + i as u8;
                pad.source = Source::ALL[i % 3];
                pad.choke = (i % 5) as u8;
                for source in Source::ALL {
                    pad.values_mut(source).iter_mut().enumerate().for_each(|(k, v)| *v = (0.21 + (i * 7 + k) as f32 * 0.313).fract());
                }
                // Set from one of yours, which needn't be there when the kit is read.
                pad.preset = (i % 2 == 0).then(|| format!("Mine {i}"));
            }
            let added = kit.add_pattern(None).unwrap();
            kit.patterns[added].set_line(7, "X.o.x...........xX");
            kit.patterns[added].set_length(18);
            kit.patterns.remove(0);
        }
        if d.takes_tuning() {
            d.tuning = Some(Tuning { name: "Odd & Even".into(), cents: vec![111.73, 203.91, 1200.0] });
        }
        if d.takes_expression() {
            d.modulators = vec![Modulator::expression(ModSource::Timbre, vec![Modulation { target: ParamTarget::Device { device: d.id, param: 3 }, amount: -0.37 }])];
        }
        for (k, band) in [1, 3].into_iter().enumerate().take(d.params.len()) {
            let mut m = Modulator::audio(None, vec![Modulation { target: ParamTarget::Device { device: d.id, param: k }, amount: 0.21 - 0.5 * k as f32 }]);
            m.follow.set_band(band);
            m.follow.params[crate::model::follow::RELEASE].value = 0.313;
            d.add_modulator(m);
        }
        d
    }

    fn every_device() -> impl Iterator<Item = &'static str> {
        DeviceKind::ALL.into_iter().flat_map(Device::catalog).copied()
    }

    #[test]
    fn every_built_in_device_goes_through_a_presets_file_whole() {
        let folder = Folder::new("preset-devices");
        assert!(every_device().count() >= 28);
        for name in every_device() {
            let mut d = changed(name, &folder);
            let preset = through_file(&Preset { description: "Two\nlines & <tags>".into(), ..Preset::capture(&d, "Odd \"One\"") });
            assert_eq!((preset.name.as_str(), preset.device.as_str(), preset.description.as_str()), ("Odd \"One\"", name, "Two\nlines & <tags>"));
            d.preset = Some(preset.name.clone());
            assert!(!preset.differs(&d), "{name} is as it was saved");
            // Loaded into a new one, it sets that one the same.
            let mut other = device(name);
            assert!(preset.set(&mut other).is_empty(), "{name} has everything of its own");
            for (a, b) in d.params.iter().zip(&other.params) {
                assert!(a.same(a.value, b.value), "{name} {}: {} then {}", a.name, a.format(a.value), b.format(b.value));
            }
            assert_eq!((&d.cycle, &d.shapes, &d.tuning, &d.pattern), (&other.cycle, &other.shapes, &other.tuning, &other.pattern), "{name}");
            assert_eq!(expressions(&d), expressions(&other), "{name}");
            for (a, b) in followers(&d).iter().zip(&followers(&other)) {
                assert_eq!(a.targets, b.targets, "{name}");
                assert!(a.follow.params.iter().zip(&b.follow.params).all(|(p, q)| p.same(p.value, q.value)), "{name} follows {b:?}, not {a:?}");
            }
            assert_eq!(followers(&other).len(), d.params.len().min(2), "{name}");
            assert_eq!(d.kit.as_ref().map(|k| &k.patterns), other.kit.as_ref().map(|k| &k.patterns));
            for (a, b) in d.kit.iter().flat_map(|k| &k.pads).zip(other.kit.iter().flat_map(|k| &k.pads)) {
                assert_eq!((&a.name, a.note, a.source, a.choke, &a.preset), (&b.name, b.note, b.source, b.choke, &b.preset));
                for (p, q) in a.params(a.source).iter().zip(b.params(b.source)) {
                    assert!(p.same(p.value, q.value), "{} {}", a.name, p.name);
                }
            }
            // The least turn of any of its knobs shows.
            for i in 0..d.params.len() {
                let mut turned = d.clone();
                let p = &mut turned.params[i];
                p.value = if p.stepped() { (p.value + 0.5).fract() } else { (p.value + 0.0005).min(1.0) };
                assert!(preset.differs(&turned) || p_same(&d, &turned, i), "{name}'s {} was turned", d.params[i].name);
            }
        }
    }

    fn p_same(a: &Device, b: &Device, i: usize) -> bool {
        a.params[i].same(a.params[i].value, b.params[i].value)
    }

    #[test]
    fn a_device_knows_its_preset_steps_round_them_and_tells_when_it_is_changed() {
        let mut device = device("Polysynth");
        assert_eq!(device.preset, None);
        let presets = listed(&owner("Polysynth"));
        assert!(presets.len() > 2);
        // From none, on to the first and back to the last.
        assert_eq!(step(&device, 1).unwrap().name, presets[0].name);
        assert_eq!(step(&device, -1).unwrap().name, presets.last().unwrap().name);
        presets[0].apply(&mut device);
        assert_eq!(device.preset.as_deref(), Some(presets[0].name.as_str()));
        assert!(!edited(&device), "as the preset set it");
        assert_eq!(step(&device, 1).unwrap().name, presets[1].name);
        assert_eq!(step(&device, -1).unwrap().name, presets.last().unwrap().name, "round the start");
        device.params[0].value = (device.params[0].value + 0.25).fract();
        assert!(edited(&device), "changed since");
        // A kit's pads keep the preset their sound was set from.
        let mut machine = Device::create("Drum Machine", Uid(2)).unwrap();
        built_in("Drum Machine")[0].apply(&mut machine);
        let pads = &machine.kit.as_ref().unwrap().pads;
        let pad = pads.iter().find(|p| p.preset.is_some()).expect("a kit names its pads' presets");
        assert_eq!(pad.as_device(Uid(3), None).unwrap().preset, pad.preset, "and the pad's own editor shows it");
    }

    #[test]
    fn what_a_preset_leaves_out_goes_back_to_how_the_device_starts() {
        use crate::model::drum;
        let folder = Folder::new("preset-bare");
        let mut synth = changed("Drum Synth", &folder);
        let sparse = Preset { params: [("Pitch", "90"), ("Nope", "1"), ("Wave", "Triangle"), ("Noise Filter", "Sideways")].map(|(k, v)| (k.to_string(), v.to_string())).to_vec(), ..bare("Drum Synth") };
        assert_eq!(through_file(&sparse).apply(&mut synth), ["Nope", "Noise Filter Sideways"], "what the device hasn't");
        assert!((synth.params[drum::PITCH].denormalize(synth.params[drum::PITCH].value) - 90.0).abs() < 0.01);
        assert_eq!(synth.params[drum::WAVE].written(), "Triangle");
        assert!(synth.params.iter().enumerate().filter(|(i, _)| ![drum::PITCH, drum::WAVE].contains(i)).all(|(_, p)| p.value == p.default));
        for name in every_device() {
            let mut d = changed(name, &folder);
            through_file(&bare(name)).apply(&mut d);
            let new = device(name);
            assert_eq!((&d.params, &d.samples, &d.cycle, &d.pattern, &d.kit, &d.tuning), (&new.params, &new.samples, &new.cycle, &new.pattern, &new.kit, &new.tuning), "{name}");
        }
        // A device that has none of these is given none.
        let mut synth = device("Drum Synth");
        through_file(&Preset::capture(&changed("Time", &folder), "Bent")).apply(&mut synth);
        assert!(synth.cycle.is_none());
    }

    #[test]
    fn a_number_is_written_with_no_more_digits_than_bring_it_back() {
        let mut d = device("Polysynth");
        for p in d.params.iter_mut().filter(|p| !p.stepped()) {
            for wanted in [p.min, p.max, p.min + (p.max - p.min) * 0.25] {
                let text = wanted.to_string();
                p.value = p.read(&text).unwrap();
                let written = p.written();
                assert_eq!(p.read(&written), Some(p.value), "{}: {text} written {written}", p.name);
                assert!(written.len() <= text.len(), "{}: {text} written {written}", p.name);
            }
        }
        let cutoff = &mut d.params[crate::model::poly::CUTOFF];
        assert_eq!((cutoff.read("loud"), cutoff.read("NaN")), (None, None));
    }

    #[test]
    fn samples_travel_inside_the_file() {
        let folder = Folder::new("preset-samples");
        let (one, two) = (folder.file("one/hit.wav", b"one"), folder.file("two/hit.wav", b"two"));
        let copy = folder.file("copy of one.wav", b"one");
        let gone = folder.0.join("gone.wav");
        let mut d = device("Polysynth");
        d.samples = vec![media(&one), media(&two), media(&copy), media(&gone)];
        let dir = folder.0.join("presets");
        let path = save_in(&dir, &d, "Hits").unwrap();
        let saved = std::fs::read(&path).unwrap();
        assert_eq!(save_in(&dir, &d, "Hits").unwrap(), path);
        assert!(std::fs::read(&path).unwrap() == saved, "saved again, it is the same to the byte");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "one file holds it all");
        let packed = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(packed.file_names().filter(|n| n.as_ref().is_ok_and(|n| n.starts_with("media/"))).count(), 2, "the same sample once");
        let preset = read_folder(&dir, &owner("Polysynth")).remove(0);
        d.preset = Some("Hits".into());
        assert!(!preset.differs(&d), "just saved");
        // It plays what it was saved with, whatever becomes of the files that came from.
        std::fs::write(&two, b"something else").unwrap();
        std::fs::remove_file(&one).unwrap();
        let mut fresh = device("Polysynth");
        preset.apply(&mut fresh);
        let paths: Vec<PathBuf> = fresh.samples.iter().flatten().filter_map(|m| m.path.clone()).collect();
        let contents: Vec<_> = paths.iter().map(|p| std::fs::read(p).ok()).collect();
        assert_eq!(contents, [Some(b"one".to_vec()), Some(b"two".to_vec()), Some(b"one".to_vec()), None]);
        assert_eq!(preset.missing_samples(), [gone], "one that wasn't there to keep is looked for where it was");
        assert_eq!(preset.first_sample().and_then(|m| m.path), Some(paths[0].clone()));
        assert!(!preset.differs(&fresh) && preset.differs(&d), "a sample changed since is another");
        // Saved from what it plays now, the samples written out of the file go back into one.
        save_in(&dir, &fresh, "Hits").unwrap();
        let kept = |p: &Preset| p.samples.iter().map(|(slot, s)| (*slot, s.id.clone())).collect::<Vec<_>>();
        assert_eq!(kept(&read_folder(&dir, &owner("Polysynth"))[0]), kept(&preset));
    }

    #[test]
    fn a_built_in_preset_brings_its_samples() {
        let folder = Folder::new("preset-built-in");
        let click = folder.file("click.wav", b"a built-in click");
        let mut kick = device("Kick Synth");
        kick.samples[0] = media(&click);
        let preset = Preset::capture(&kick, "Clicky");
        let file: &'static BuiltIn = Box::leak(Box::new(("devices/audio/kick-synth/clicky.mmsd", &*bytes(&preset).leak())));
        std::fs::remove_file(&click).unwrap();
        let built_in = Preset { built_in: Some(file), ..through_file_of(file.1) };
        // As a pad's sound, too, which takes it as its sample.
        let sample = built_in.first_sample().and_then(|m| m.path).unwrap();
        assert_eq!(std::fs::read(sample).unwrap(), b"a built-in click");
        assert!(built_in.missing_samples().is_empty());
    }

    #[test]
    fn a_file_that_is_no_preset_says_so() {
        let zip = |entries: &[(&str, &str)]| {
            let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
            for (name, text) in entries {
                zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
                std::io::Write::write_all(&mut zip, text.as_bytes()).unwrap();
            }
            zip.finish().unwrap().into_inner()
        };
        let read = |xml: &str| file::read(Cursor::new(zip(&[("preset.xml", xml)])));
        let of = |device: &str, inside: &str| read(&format!("<mmsd version=\"1\"><preset name=\"X\" device=\"{device}\">{inside}</preset></mmsd>"));
        // One zipped by hand is one; a value that is no number is the device's to refuse.
        let made = of("Drum Synth", "<param name=\"Pitch\" value=\"high\"/>").unwrap();
        assert_eq!(made.apply(&mut device("Drum Synth")), ["Pitch high"]);
        assert!(file::read(Cursor::new(b"no zip".to_vec())).is_err());
        assert!(file::read(Cursor::new(zip(&[("project.xml", "<mmsp/>")]))).is_err());
        assert!(read("<mmsp version=\"1\"/>").is_err());
        assert!(read("<mmsd version=\"2\"><preset name=\"X\" device=\"EQ\"/></mmsd>").unwrap_err().contains("newer"));
        assert!(read("<mmsd version=\"1\"><preset device=\"EQ\"/></mmsd>").is_err(), "no name");
        for (name, inside) in [
            ("Time", "<cycle length=\"2\"><point beat=\"0\" value=\"0.5\" shape=\"wobble\"/></cycle>"),
            ("Acid Synth", "<pattern length=\"4\"><step note=\"36\" play=\"loud\"/></pattern>"),
            ("Drum Machine", "<kit><pad name=\"Kick\" note=\"36\" source=\"kick\"/></kit>"),
            ("Wind Synth", "<expressions><target source=\"cycle\" param=\"Breath\" amount=\"0.5\"/></expressions>"),
        ] {
            assert!(of(name, inside).is_err(), "{inside}");
        }
        // Its media stay in the store's folders.
        let name = format!("mms-outside-{}.wav", std::process::id());
        file::extract_samples(Cursor::new(zip(&[(&format!("media/../{name}"), "out"), (&format!("media/./{name}"), "out")]))).unwrap();
        let store = media_store::store_dir().unwrap();
        assert!(!store.join("..").join(&name).exists() && !store.join(&name).exists());
    }

    #[test]
    fn saving_replaces_the_preset_of_that_name_and_no_other() {
        let folder = Folder::new("preset-names");
        let mut d = device("Drum Synth");
        let save = |d: &Device, name: &str| save_in(&folder.0, d, name).unwrap();
        // Two names one file name could stand for.
        assert_ne!(save(&d, "Kick!"), save(&d, "Kick?"));
        d.params[0].value = 0.75;
        let path = save(&d, " Kick? ");
        let read = read_folder(&folder.0, &owner("Drum Synth"));
        let mut names: Vec<&str> = read.iter().map(|p| p.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["Kick!", "Kick?"]);
        for preset in &read {
            let mut fresh = device("Drum Synth");
            preset.apply(&mut fresh);
            assert_eq!(fresh.params[0].value == 0.75, preset.path.as_ref() == Some(&path), "{}", preset.name);
        }
        assert!(save_in(&folder.0, &d, "  ").is_err());
        // One of yours over a built-in one still says what it is; a file that is no preset is left out.
        let snare = built_in_named("Drum Synth", "Snare").unwrap();
        save(&d, "Snare");
        folder.file("broken.mmsd", b"no zip");
        folder.file("old.toml", b"name = \"Old\"\ndevice = \"Drum Synth\"\n");
        let read = read_folder(&folder.0, &owner("Drum Synth"));
        assert_eq!(read.len(), 3);
        assert!(read.iter().any(|p| p.name == "Snare" && !p.description.is_empty() && p.description == snare.description));
        assert!(read_folder(&folder.0, &owner("Kick Synth")).is_empty(), "another device's aren't its");
    }

    #[test]
    fn a_preset_keeps_what_each_notes_expressions_move() {
        use crate::model::strings as st;
        let mut d = device("String Synth");
        let other = ParamTarget::Device { device: Uid(9), param: 0 };
        d.modulators[0].set_amount(other, 0.5);
        d.modulators[1].set_amount(ParamTarget::Device { device: Uid(1), param: st::HARDNESS }, -0.4);
        let preset = through_file(&Preset::capture(&d, "Mine"));
        // Its own mappings, by name, through the file; another device's isn't the preset's.
        let mut fresh = device("String Synth");
        fresh.modulators.clear();
        preset.apply(&mut fresh);
        let mapped = |d: &Device, source: ModSource| {
            let mut all: Vec<(ParamTarget, f32)> = d.modulators.iter().filter(|m| m.source == source).flat_map(|m| m.targets.iter().map(|t| (t.target, (t.amount * 100.0).round()))).collect();
            all.sort_by_key(|(t, _)| format!("{t:?}"));
            all
        };
        let own = |param| ParamTarget::Device { device: Uid(1), param };
        assert_eq!(mapped(&fresh, ModSource::Pressure), [(own(st::DAMPING), -30.0)]);
        assert_eq!(mapped(&fresh, ModSource::Timbre), [(own(st::POSITION), 30.0), (own(st::HARDNESS), -40.0)]);
        // Loaded over a device whose pressure also moves another device, that stays.
        preset.apply(&mut d);
        assert!(d.modulators.iter().any(|m| m.source == ModSource::Pressure && m.targets.contains(&Modulation { target: other, amount: 0.5 })));
        // One that says nothing of them leaves them be; one saved with none takes them away.
        let before = d.modulators.clone();
        bare("String Synth").apply(&mut d);
        assert_eq!(d.modulators, before);
        let mut none = device("String Synth");
        none.modulators.clear();
        let none = through_file(&Preset::capture(&none, "Plain"));
        none.apply(&mut d);
        assert!(expressions(&d).is_empty() && d.modulators.iter().any(|m| m.targets.iter().any(|t| t.target == other)));
    }

    #[test]
    fn a_presets_audio_modulators_go_on_hearing_what_the_devices_did() {
        use crate::model::{AudioSource, follow};
        let mut d = Device::create("Transform", Uid(1)).unwrap();
        let (own, other) = (ParamTarget::Device { device: Uid(1), param: 0 }, ParamTarget::Device { device: Uid(2), param: 5 });
        let mut m = Modulator::audio(Some(AudioSource::Track(Uid(40))), vec![Modulation { target: own, amount: 0.2 }, Modulation { target: other, amount: 0.7 }]);
        m.follow.set(follow::RELEASE, 90.0);
        d.add_modulator(m);
        d.add_modulator(Modulator::new(4.0));
        let saved = through_file(&Preset::capture(&d, "Pumped"));
        assert_eq!(saved.followers.len(), 1);
        assert!(saved.followers[0].follow.from.is_none(), "which track it hears is the project's");
        assert_eq!(saved.followers[0].targets, [(d.params[0].name.clone(), 0.2)]);
        // Another setting of the modulator is another sound of the device; loading takes it back.
        d.modulators[0].follow.set(follow::RELEASE, 900.0);
        assert!(saved.differs(&d));
        saved.apply(&mut d);
        assert!(!saved.differs(&d));
        let heard: Vec<_> = d.modulators.iter().filter(|m| m.source == ModSource::Audio).collect();
        assert!(heard.iter().all(|m| m.follow.from == Some(AudioSource::Track(Uid(40)))), "{heard:?}");
        assert!(heard.iter().any(|m| m.amount(other) == Some(0.7)) && heard.iter().any(|m| m.amount(own) == Some(0.2)));
        assert_eq!(d.modulators.iter().filter(|m| m.source == ModSource::Cycle).count(), 1);
        // One without any takes away those moving the device, not those moving others.
        Preset::capture(&Device::create("Transform", Uid(3)).unwrap(), "Plain").apply(&mut d);
        assert!(d.modulators.iter().all(|m| m.amount(own).is_none()) && d.modulators.iter().any(|m| m.amount(other).is_some()));
    }

    #[test]
    fn every_built_in_preset_reads_and_has_only_what_its_device_has() {
        let presets = all_built_in();
        assert_eq!(presets.len(), BUILT_IN.len(), "every file under presets/ reads");
        let mut names = std::collections::HashSet::new();
        for preset in presets {
            assert!(names.insert((&preset.device, &preset.name)), "two {} presets are called {}", preset.device, preset.name);
            assert!(!preset.description.is_empty(), "{} says what it is", preset.name);
            let mut d = device(&preset.device);
            assert_eq!(preset.apply(&mut d), Vec::<String>::new(), "{}", preset.name);
            assert!(preset.missing_samples().is_empty(), "{}", preset.name);
            assert!(!preset.differs(&d), "{} is as it was loaded", preset.name);
            for e in preset.expressions.iter().flatten() {
                assert!(d.params.iter().any(|p| p.name == e.param), "{}: {}", preset.name, e.param);
            }
            for (name, text) in &preset.params {
                let p = d.params.iter().find(|p| p.name == *name).unwrap();
                assert!(text.parse().map_or(true, |v: f32| !p.labels.is_empty() || (p.min..=p.max).contains(&v)), "{}: {name} {text} is out of its range", preset.name);
            }
            for pad in preset.kit.iter().flat_map(|k| &k.pads) {
                let Some(from) = &pad.preset else { continue };
                let synth = dm::source_device(pad.source).unwrap();
                assert!(built_in_named(synth, from).is_some(), "{}'s {} is from {from}, no {synth} preset", preset.name, pad.name);
            }
            // Where a file is says whose it is.
            let (at, _) = preset.built_in.unwrap();
            let media = if d.kind == DeviceKind::VideoFx { "video" } else { "audio" };
            assert!(at.starts_with(&format!("devices/{media}/{}/", slug(&preset.device))), "{} is at {at}", preset.name);
        }
    }

    #[test]
    fn a_preset_sounds_at_the_key_played_or_whole_octaves_from_it() {
        // Nine were tuned a fourth or a fifth off (a Viola at -7 st, a Solo Cello at -19), and out
        // of key with everything else that played the same notes.
        for device_name in ["String Synth", "Wind Synth", "Acid Synth"] {
            for preset in built_in(device_name) {
                let mut d = device(device_name);
                preset.apply(&mut d);
                let tune = d.params.iter().find(|p| p.name == "Tune").map(|p| p.denormalize(p.value)).unwrap();
                assert!((tune / 12.0 - (tune / 12.0).round()).abs() < 1e-4, "{} ({device_name}) is {tune} st off the key", preset.name);
            }
        }
    }

    /// What `sampler` plays, its samples read.
    fn zones_of(sampler: &Sampler) -> Arc<crate::audio::sampler::Set> {
        let mut media = crate::media_cache::MediaCache::new(Arc::new(|| {}));
        while crate::audio::sampler::waiting(sampler, &mut media) > 0 {
            media.poll_audio();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        crate::audio::sampler::Set::new(Uid(1), sampler, &mut media)
    }

    /// What `script` reads of `samples`, once that is ready.
    fn read_by(script: &crate::model::Script, samples: &[Option<MediaRef>]) -> std::sync::Arc<crate::audio::sampler::Set> {
        let mut media = crate::media_cache::MediaCache::new(std::sync::Arc::new(|| {}));
        let said = script.said();
        let plan = said.as_ref().as_ref().unwrap().instrument().unwrap();
        for _ in 0..1000 {
            media.poll_audio();
            let set = crate::audio::sampler::Set::of_script(Uid(1), plan, samples, &mut media);
            if crate::audio::sampler::script_waiting(plan, samples, &mut media) == 0 {
                return set;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("its samples don't load");
    }

    #[test]
    fn every_built_in_instrument_preset_sounds_without_clipping() {
        use crate::audio::dsp::{Block, Context, NoteOn, Processor, SLICE, create};
        let rate = 48000.0;
        let presets = all_built_in();
        for device in ["Polysynth", "FM Synth", "Kick Synth", "Drum Synth"] {
            assert!(built_in(device).len() >= 5, "{device} has its presets");
        }
        let mut heard = std::collections::HashMap::new();
        for preset in presets.iter().filter(|p| Device::create(&p.device, Uid(1)).is_some_and(|d| d.kind == DeviceKind::Instrument)) {
            let mut device = Device::create(&preset.device, Uid(1)).unwrap();
            preset.apply(&mut device);
            let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            let chords: &[&[u8]] = match preset.device.as_str() {
                "Polysynth" | "FM Synth" => &[&[48], &[60, 64, 67]],
                "Kick Synth" => &[&[36]],
                // A kit's kick, snare and closed hat.
                "Drum Machine" => &[&[36], &[38], &[42]],
                "Sampler" if device.sampler.as_ref().is_some_and(|s| s.slices) => &[&[36], &[38], &[40]],
                "Sampler" => &[&[60], &[48, 60, 64, 67]],
                _ => &[&[60]],
            };
            for chord in chords {
                let made = match &device.script {
                    Some(script) => Some(crate::audio::instrument_script::processor(&script.plays, rate)),
                    None => create(&preset.device, rate),
                };
                let Some(Processor::Instrument(mut synth)) = made else { panic!("{} is not an instrument", preset.device) };
                if let Some(kit) = &device.kit {
                    synth.follow_kit(&crate::audio::drum_machine::Compiled::new(kit));
                }
                if let Some(script) = &device.script {
                    synth.follow_zones(&read_by(script, &device.samples));
                }
                if let Some(sampler) = &device.sampler {
                    synth.follow_zones(&zones_of(sampler));
                }
                for pitch in *chord {
                    synth.note_on(NoteOn::held(*pitch, 1.0), &params);
                }
                let mut peak = 0.0f32;
                let mut out = Vec::new();
                for frame in 0..(1.5 * rate / SLICE as f32) as u64 {
                    let beat = frame as f64 * SLICE as f64 / rate as f64 * 2.0;
                    let ctx = Context { sample_rate: rate, beat, position: beat, beats_per_sample: 2.0 / rate as f64, len: SLICE, tempo: 120.0, playing: true, frame, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                    let mut block = Block::default();
                    synth.render(&ctx, &params, &[], &mut block);
                    assert!(block.l.iter().chain(&block.r).all(|v| v.is_finite()), "{} {chord:?} goes wrong", preset.name);
                    peak = block.l.iter().chain(&block.r).fold(peak, |m, v| m.max(v.abs()));
                    out.extend_from_slice(&block.l);
                }
                assert!(peak > 0.1 && peak <= 1.0, "{} ({}) {chord:?} peaks at {peak}", preset.name, preset.device);
                heard.insert((preset.name.clone(), chord.len()), out);
            }
        }
        // Each sounds like its name over time: the level in a stretch of a single note.
        let level = |name: &str, from: f32, to: f32| {
            let out = &heard[&(name.to_string(), 1)];
            let part = &out[(from * rate) as usize..(to * rate) as usize];
            (part.iter().map(|v| v * v).sum::<f32>() / part.len() as f32).sqrt()
        };
        assert!(level("Pluck", 1.2, 1.5) < level("Pluck", 0.0, 0.1) * 0.05, "a pluck dies away");
        assert!(level("Warm Pad", 0.0, 0.05) < level("Warm Pad", 0.8, 1.0) * 0.5, "a pad swells in");
        assert!(level("Keys", 1.0, 1.5) < level("Keys", 0.0, 0.2), "keys fade while held");
        assert!(level("Long 808", 0.8, 1.0) > 0.05, "an 808 rings on");
        assert!(level("Tight", 0.4, 0.6) < 1e-3, "a tight kick is gone");
    }

    #[test]
    fn every_built_in_device_names_its_parameters_once() {
        for kind in [DeviceKind::Instrument, DeviceKind::NoteFx, DeviceKind::AudioFx, DeviceKind::VideoFx] {
            for name in Device::catalog(kind) {
                let device = Device::create(name, Uid(1)).unwrap();
                let mut seen = std::collections::HashSet::new();
                for p in &device.params {
                    assert!(seen.insert(&p.name), "{name} has two parameters called {}", p.name);
                }
            }
        }
    }
}
