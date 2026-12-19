//! Presets for built-in devices. A preset is a TOML file naming its device and giving the device's
//! parameters by name, in their own units, a choice by its label:
//!
//! ```toml
//! name = "Snare"
//! device = "Drum Synth"
//! samples = ["snare/hit.wav"]  # a device's samples, if it takes any: in a folder beside the file
//!
//! [params]
//! Pitch = 185.0
//! "Noise Filter" = "High-pass"
//!
//! [pattern]                   # a device's step sequence (the Acid Synth's bass line)
//! length = 16
//! steps = [
//!     { note = "C1", accent = true },
//!     { note = "C2", slide = true },
//!     { note = "C1", play = "rest" },
//! ]
//!
//! [[pads]]                    # a drum machine's pads, in order, each with its sound by name
//! name = "Kick"
//! note = "C1"
//! source = "kick"             # synth, kick or sample (the sample is in samples above)
//! choke = 0
//! preset = "House"            # a built-in preset of the Kick Synth or Drum Synth to start from
//! [pads.sound]                # and the sound's parameters, the preset's or the defaults otherwise
//! Pitch = 55.0
//!
//! [[patterns]]                # and its patterns: steps by pad number, . o x X for off to accent
//! note = "C0"
//! length = 16
//! [patterns.steps]
//! 1 = "x...x...x...x..."
//!
//! [mpe]                       # what each note's pressure, timbre and pitch bend move, of its own
//! pressure = { Breath = 0.25 }  # parameters, by name: a share of each one's range at full
//! timbre = { Tone = 0.3 }
//!
//! [cycle]                     # a device's drawn shape over its cycle (the Time device's map)
//! length = 4.0
//! points = [
//!     { beat = 0.0, value = 1.0 },
//!     { beat = 2.0, value = 0.75, shape = "bezier", handles = [[0.2, 0.0], [0.8, 0.1]] },
//! ]
//! ```
//!
//! Built-in presets come from `presets/` in the source; yours are kept in
//! `presets/devices/audio/<device>/` (instruments and audio and note effects) or
//! `presets/devices/video/<device>/` in the config directory, and replace a built-in one of the
//! same name. Loading a preset sets every parameter: those it doesn't name go back to their defaults.
//!
//! Saving a preset copies its samples into a folder named like its file, beside it, and names them
//! from the file: the preset and its folder go anywhere together. A path in a preset is taken from
//! where the file is, unless it is absolute. A built-in preset's samples are built in with it, from
//! beside it under `presets/`, and written out to the data folder's `presets/` the first time one is
//! loaded (and again when a new build has them otherwise), for the media to read as files.

use std::path::{Path, PathBuf};

use crate::model::drum_machine::{self as dm, Kit, Source};
use crate::model::pattern::{Play, note_name, parse_note};
use crate::model::{AutomationPoint, AutomationShape, Cycle, Device, DeviceKind, MediaRef, ModSource, Modulation, Modulator, ParamTarget, Pattern, Step, Uid};

/// Each built-in preset by where it is under `presets/`, and its text.
pub(crate) const BUILT_IN: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/presets.rs"));
/// The samples beside them, by where each is under `presets/`.
const BUILT_IN_SAMPLES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/preset_samples.rs"));

#[derive(Clone, PartialEq, Debug)]
pub struct Preset {
    pub name: String,
    pub device: String,
    /// In the device's order, as the file lists them.
    params: Vec<(String, toml::Value)>,
    /// As the file names them: from where the file is, unless absolute.
    samples: Vec<Option<PathBuf>>,
    cycle: Option<Cycle>,
    /// A Polysynth's tuning from a scale file: its name and its degrees in cents.
    tuning: Option<crate::model::Tuning>,
    pattern: Option<Pattern>,
    kit: Option<Kit>,
    /// What each note's expressions move of the device's own parameters, by name, when the preset
    /// says (one without leaves the device's as they are).
    mpe: Option<Vec<(ModSource, String, f32)>>,
    /// The file it was read from, for one of yours; built-in ones have none.
    pub path: Option<PathBuf>,
    /// Where a built-in one is under `presets/`.
    built_in: Option<&'static str>,
}

impl Preset {
    pub fn parse(text: &str) -> Result<Self, String> {
        let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.message().to_string())?;
        let text = |key: &str| table.get(key).and_then(|v| v.as_str()).map(str::to_string).ok_or(format!("a preset needs a {key}"));
        let samples = table.get("samples").and_then(|v| v.as_array()).map_or_else(Vec::new, |a| a.iter().map(|v| v.as_str().filter(|p| !p.is_empty()).map(PathBuf::from)).collect());
        let params = table.get("params").and_then(|v| v.as_table()).map_or_else(Vec::new, |t| t.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
        let cycle = table.get("cycle").and_then(|v| v.as_table()).map(read_cycle).transpose()?;
        let tuning = table.get("tuning").and_then(|v| v.as_table()).map(|t| {
            let cents: Vec<f64> = t.get("cents").and_then(|v| v.as_array()).map_or_else(Vec::new, |a| a.iter().filter_map(|x| x.as_float().or_else(|| x.as_integer().map(|i| i as f64))).collect());
            crate::model::Tuning { name: t.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(), cents }
        }).filter(|t| !t.cents.is_empty());
        let pattern = table.get("pattern").and_then(|v| v.as_table()).map(read_pattern).transpose()?;
        let kit = (table.contains_key("pads") || table.contains_key("patterns")).then(|| read_kit(&table)).transpose()?;
        let mpe = table.get("mpe").and_then(|v| v.as_table()).map(read_mpe).transpose()?;
        Ok(Self { name: text("name")?, device: text("device")?, params, samples, cycle, tuning, pattern, kit, mpe, path: None, built_in: None })
    }

    /// A preset of how `device` is set now.
    pub fn capture(device: &Device, name: &str) -> Self {
        let params = device
            .params
            .iter()
            .map(|p| {
                let v = p.denormalize(p.value);
                let value = match p.labels.get(v.round().max(0.0) as usize) {
                    Some(label) => toml::Value::String(label.clone()),
                    // Rounded to what the knobs show, so the files stay readable.
                    None => toml::Value::Float(((v as f64) * 1e4).round() / 1e4),
                };
                (p.name.clone(), value)
            })
            .collect();
        let samples = device.samples.iter().map(|s| s.as_ref().and_then(|m| m.path.clone())).collect();
        // What the notes' expressions move of its own parameters.
        let mpe: Vec<(ModSource, String, f32)> = device
            .modulators
            .iter()
            .filter(|m| m.source.per_note())
            .flat_map(|m| m.targets.iter().map(move |t| (m.source, t)))
            .filter_map(|(source, t)| match t.target {
                ParamTarget::Device { device: id, param } if id == device.id => Some((source, device.params.get(param)?.name.clone(), t.amount)),
                _ => None,
            })
            .collect();
        let mpe = (!mpe.is_empty()).then_some(mpe);
        Self { name: name.to_string(), device: device.name.clone(), params, samples, cycle: device.cycle.clone(), tuning: device.tuning.clone(), pattern: device.pattern, kit: device.kit.clone(), mpe, path: None, built_in: None }
    }

    /// The file, its parameters in the device's order.
    pub fn to_toml(&self) -> String {
        let quote = |text: &str| toml::Value::String(text.to_string()).to_string();
        let mut out = format!("name = {}\ndevice = {}\n", quote(&self.name), quote(&self.device));
        if self.samples.iter().any(Option::is_some) {
            let paths: Vec<String> = self.samples.iter().map(|p| quote(&p.as_ref().map_or(String::new(), |p| p.display().to_string()))).collect();
            out.push_str(&format!("samples = [{}]\n", paths.join(", ")));
        }
        out.push_str("\n[params]\n");
        for (key, value) in &self.params {
            let bare = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            out.push_str(&format!("{} = {value}\n", if bare { key.clone() } else { quote(key) }));
        }
        if let Some(pattern) = &self.pattern {
            out.push_str(&format!("\n[pattern]\nlength = {}\nsteps = [\n", pattern.length));
            for step in pattern.playing() {
                out.push_str(&format!("    {{ note = {}", quote(&note_name(step.note))));
                if step.play != Play::Note {
                    out.push_str(&format!(", play = {}", quote(step.play.key())));
                }
                if step.accent {
                    out.push_str(", accent = true");
                }
                if step.slide {
                    out.push_str(", slide = true");
                }
                out.push_str(" },\n");
            }
            out.push_str("]\n");
        }
        if let Some(mpe) = &self.mpe {
            out.push_str("\n[mpe]\n");
            for source in [ModSource::Pressure, ModSource::Timbre, ModSource::Pitch] {
                let targets: Vec<String> = mpe.iter().filter(|(s, _, _)| *s == source).map(|(_, name, amount)| format!("{} = {}", quote(name), number(*amount as f64))).collect();
                if !targets.is_empty() {
                    out.push_str(&format!("{} = {{ {} }}\n", source.key(), targets.join(", ")));
                }
            }
        }
        if let Some(kit) = &self.kit {
            write_kit(kit, &mut out);
        }
        if let Some(cycle) = &self.cycle {
            out.push_str(&format!("\n[cycle]\nlength = {}\npoints = [\n", number(cycle.length)));
            for p in &cycle.points {
                out.push_str(&format!("    {{ beat = {}, value = {}", number(p.beat), number(p.value as f64)));
                if p.shape != AutomationShape::Curve {
                    out.push_str(&format!(", shape = {}", quote(p.shape.key())));
                }
                if p.tension != 0.0 {
                    out.push_str(&format!(", tension = {}", number(p.tension as f64)));
                }
                if p.shape == AutomationShape::Bezier {
                    let [[t1, v1], [t2, v2]] = p.handles.map(|h| h.map(|x| number(x as f64)));
                    out.push_str(&format!(", handles = [[{t1}, {v1}], [{t2}, {v2}]]"));
                }
                out.push_str(" },\n");
            }
            out.push_str("]\n");
        }
        if let Some(tuning) = &self.tuning {
            out.push_str(&format!("\n[tuning]\nname = {}\ncents = [{}]\n", quote(&tuning.name), tuning.cents.iter().map(|c| number(*c)).collect::<Vec<_>>().join(", ")));
        }
        out
    }

    /// Where its samples are: a path the file gives taken from where the file is, a built-in one's
    /// written out from the program.
    fn sample_paths(&self) -> Vec<Option<PathBuf>> {
        self.samples
            .iter()
            .map(|p| {
                p.as_ref().map(|p| match (&self.path, self.built_in) {
                    (Some(file), _) => file.parent().map_or_else(|| p.clone(), |dir| dir.join(p)),
                    (None, Some(at)) => built_in_dir().and_then(|dir| built_in_sample(BUILT_IN_SAMPLES, &dir, at, p)).unwrap_or_else(|| p.clone()),
                    (None, None) => p.clone(),
                })
            })
            .collect()
    }

    /// The samples it names that aren't there.
    pub fn missing_samples(&self) -> Vec<PathBuf> {
        self.sample_paths().into_iter().flatten().filter(|p| !p.is_file()).collect()
    }

    /// Its first sample, as the device it is for takes it: a Kick Synth's click.
    pub fn first_sample(&self) -> Option<MediaRef> {
        self.sample_paths().into_iter().next().flatten().map(media)
    }

    fn param(&self, name: &str) -> Option<&toml::Value> {
        self.params.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    /// Sets every parameter of `device` from the preset, the ones it doesn't name to their
    /// defaults, and its samples. Says which names it has that the device doesn't.
    pub fn apply(&self, device: &mut Device) -> Vec<String> {
        device.preset = Some(self.name.clone());
        for p in &mut device.params {
            p.value = match self.param(&p.name) {
                Some(toml::Value::String(label)) => p.labels.iter().position(|l| l == label).map_or(p.default, |i| p.normalize(i as f32)),
                Some(toml::Value::Float(v)) => p.normalize(*v as f32),
                Some(toml::Value::Integer(v)) => p.normalize(*v as f32),
                _ => p.default,
            };
        }
        let paths = self.sample_paths();
        for (slot, sample) in device.samples.iter_mut().enumerate() {
            *sample = paths.get(slot).cloned().flatten().map(media);
        }
        // A drum machine takes the preset's kit, or the one it starts with.
        if device.kit.is_some() {
            device.kit = self.kit.clone().or_else(|| Device::create(&device.name, device.id).and_then(|d| d.kit));
        }
        // A device playing a pattern takes the preset's, or its own to start with.
        if device.pattern.is_some() {
            device.pattern = self.pattern.or_else(|| Device::create(&device.name, device.id).and_then(|d| d.pattern));
        }
        // A device drawing over a cycle takes the preset's shape, or its own to start with.
        if device.cycle.is_some() {
            device.cycle = self.cycle.clone().or_else(|| Device::create(&device.name, device.id).and_then(|d| d.cycle));
        }
        if let Some(mpe) = &self.mpe {
            apply_mpe(device, mpe);
        }
        if device.name == "Polysynth" {
            device.tuning = self.tuning.clone();
        }
        self.params.iter().map(|(k, _)| k).filter(|k| !device.params.iter().any(|p| p.name == **k)).cloned().collect()
    }
}

/// What the notes' expressions move of `device`'s own parameters becomes `mpe`'s (by their names):
/// each expression's first modulator takes its mappings (one is added where there is none), keeping
/// whatever it maps on other devices; one left mapping nothing goes.
fn apply_mpe(device: &mut Device, mpe: &[(ModSource, String, f32)]) {
    let id = device.id;
    let own = |t: &Modulation| matches!(t.target, ParamTarget::Device { device: d, .. } if d == id);
    for m in device.modulators.iter_mut().filter(|m| m.source.per_note()) {
        m.targets.retain(|t| !own(t));
    }
    for source in [ModSource::Pressure, ModSource::Timbre, ModSource::Pitch] {
        let targets: Vec<Modulation> = mpe
            .iter()
            .filter(|(s, _, _)| *s == source)
            .filter_map(|(_, name, amount)| Some(Modulation { target: ParamTarget::Device { device: id, param: device.params.iter().position(|p| p.name == *name)? }, amount: amount.clamp(-1.0, 1.0) }))
            .collect();
        if targets.is_empty() {
            continue;
        }
        match device.modulators.iter_mut().find(|m| m.source == source) {
            Some(m) => m.targets.extend(targets),
            None => device.modulators.push(Modulator::expression(source, targets)),
        }
    }
    device.modulators.retain(|m| !m.source.per_note() || !m.targets.is_empty());
}

/// An `[mpe]` table: for each expression, the parameters it moves by name, and how far.
fn read_mpe(table: &toml::Table) -> Result<Vec<(ModSource, String, f32)>, String> {
    let mut out = Vec::new();
    for (key, targets) in table {
        let source = ModSource::from_key(key).filter(|s| s.per_note()).ok_or_else(|| format!("unknown expression {key}: expected pressure, timbre or pitch"))?;
        let targets = targets.as_table().ok_or_else(|| format!("{key} maps parameter names to amounts"))?;
        for (name, amount) in targets {
            let amount = amount.as_float().or_else(|| amount.as_integer().map(|i| i as f64)).ok_or_else(|| format!("{key}.{name} needs an amount"))?;
            out.push((source, name.clone(), amount as f32));
        }
    }
    Ok(out)
}

fn media(path: PathBuf) -> MediaRef {
    let mut media = MediaRef::default();
    media.set_path(path);
    media
}

/// A number as TOML writes it, rounded to a ten-thousandth so the files stay readable.
fn number(x: f64) -> String {
    toml::Value::Float((x * 1e4).round() / 1e4).to_string()
}

/// A value as TOML writes it: a choice by its label, a number rounded to a ten-thousandth.
fn param_value(p: &crate::model::Param) -> String {
    let v = p.denormalize(p.value);
    match p.labels.get(v.round().max(0.0) as usize) {
        Some(label) => toml::Value::String(label.clone()).to_string(),
        None => number(v as f64),
    }
}

/// Sets `params` from a table of their values by name, the ones it doesn't name to their defaults.
/// Sets the parameters `table` names, leaving the others as they are.
fn read_params(params: &mut [crate::model::Param], table: Option<&toml::Table>) {
    for p in params.iter_mut() {
        p.value = match table.and_then(|t| t.get(&p.name)) {
            Some(toml::Value::String(label)) => p.labels.iter().position(|l| l == label).map_or(p.default, |i| p.normalize(i as f32)),
            Some(toml::Value::Float(v)) => p.normalize(*v as f32),
            Some(toml::Value::Integer(v)) => p.normalize(*v as f32),
            _ => continue,
        };
    }
}

fn key(name: &str) -> String {
    let bare = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if bare { name.to_string() } else { toml::Value::String(name.to_string()).to_string() }
}

fn write_kit(kit: &Kit, out: &mut String) {
    let quote = |text: &str| toml::Value::String(text.to_string()).to_string();
    for pad in &kit.pads {
        out.push_str(&format!("\n[[pads]]\nname = {}\nnote = {}\nsource = {}\nchoke = {}\n", quote(&pad.name), quote(&note_name(pad.note)), quote(pad.source.key()), pad.choke));
        if let Some(preset) = &pad.preset {
            out.push_str(&format!("preset = {}\n", quote(preset)));
        }
        if pad.source != Source::Sample || pad.sample != dm::template(Source::Sample).iter().map(|p| p.default).collect::<Vec<_>>() {
            out.push_str("[pads.sound]\n");
            for p in pad.params(pad.source) {
                out.push_str(&format!("{} = {}\n", key(&p.name), param_value(&p)));
            }
        }
    }
    for pattern in &kit.patterns {
        out.push_str(&format!("\n[[patterns]]\nnote = {}\nlength = {}\n", quote(&note_name(pattern.note)), pattern.length));
        let rows: Vec<usize> = (0..dm::PADS).filter(|pad| pattern.steps[*pad][..pattern.length].iter().any(|l| *l > 0)).collect();
        if !rows.is_empty() {
            out.push_str("[patterns.steps]\n");
            for pad in rows {
                out.push_str(&format!("{} = {}\n", pad + 1, quote(&pattern.line(pad))));
            }
        }
    }
}

/// A kit from a preset: the pads it gives, in order, over the starter kit's, and the patterns it
/// gives in place of the starter kit's.
fn read_kit(table: &toml::Table) -> Result<Kit, String> {
    let mut kit = Kit::starter();
    let note = |t: &toml::Table| -> Result<u8, String> {
        match t.get("note") {
            Some(toml::Value::String(name)) => parse_note(name).ok_or_else(|| format!("{name} is not a note")),
            Some(toml::Value::Integer(n)) => u8::try_from(*n).ok().filter(|n| *n < 128).ok_or_else(|| "a note is 0 to 127".to_string()),
            _ => Err("a pad and a pattern need a note".into()),
        }
    };
    let tables = |key: &str| table.get(key).and_then(|v| v.as_array()).map_or(Vec::new(), |a| a.iter().filter_map(|v| v.as_table()).collect::<Vec<_>>());
    for (slot, t) in kit.pads.iter_mut().zip(tables("pads")) {
        let source = match t.get("source").and_then(|v| v.as_str()) {
            Some(key) => Source::from_key(key).ok_or_else(|| format!("a pad plays synth, kick or sample, not {key}"))?,
            None => Source::Synth,
        };
        let mut pad = dm::Pad::new(t.get("name").and_then(|v| v.as_str()).unwrap_or("Pad"), note(t)?, source);
        pad.choke = t.get("choke").and_then(|v| v.as_integer()).unwrap_or(0).clamp(0, 4) as u8;
        // The sound starts from a built-in preset of the pad's synth, if the pad names one.
        let mut params = dm::template(source);
        if let Some(name) = t.get("preset").and_then(|v| v.as_str()) {
            let device = dm::source_device(source).ok_or_else(|| format!("{}: a sample pad takes no preset", pad.name))?;
            let preset = built_in_named(device, name).ok_or_else(|| format!("{}: {name} is not a {device} preset", pad.name))?;
            let mut synth = Device::create(device, Uid(0)).ok_or_else(|| format!("no {device}"))?;
            preset.apply(&mut synth);
            params = synth.params;
            pad.preset = synth.preset;
        }
        read_params(&mut params, t.get("sound").and_then(|v| v.as_table()));
        pad.set_params(source, &params);
        *slot = pad;
    }
    let patterns = tables("patterns");
    if !patterns.is_empty() {
        kit.patterns.clear();
        for t in patterns.into_iter().take(dm::PATTERNS) {
            let mut slot = dm::DrumPattern::new(note(t)?);
            if let Some(length) = t.get("length").and_then(|v| v.as_integer()) {
                slot.set_length(length.max(1) as usize);
            }
            for (pad, line) in t.get("steps").and_then(|v| v.as_table()).into_iter().flatten() {
                let pad: usize = pad.parse().map_err(|_| format!("steps are by pad number, not {pad}"))?;
                if (1..=dm::PADS).contains(&pad) {
                    slot.set_line(pad - 1, line.as_str().unwrap_or_default());
                }
            }
            kit.patterns.push(slot);
        }
    }
    Ok(kit)
}

fn read_pattern(table: &toml::Table) -> Result<Pattern, String> {
    let mut steps = Vec::new();
    for step in table.get("steps").and_then(|v| v.as_array()).map_or(&[][..], |a| a.as_slice()) {
        let t = step.as_table().ok_or("each step of a pattern is a { note } table")?;
        let note = match t.get("note") {
            Some(toml::Value::String(name)) => parse_note(name).ok_or_else(|| format!("{name} is not a note"))?,
            Some(toml::Value::Integer(n)) => u8::try_from(*n).ok().filter(|n| *n < 128).ok_or("a note is 0 to 127")?,
            _ => return Err("each step of a pattern needs a note".into()),
        };
        let play = match t.get("play").and_then(|v| v.as_str()) {
            Some(key) => Play::from_key(key).ok_or_else(|| format!("a step plays as note, tie or rest, not {key}"))?,
            None => Play::Note,
        };
        let flag = |key: &str| t.get(key).and_then(|v| v.as_bool()).unwrap_or(false);
        steps.push(Step { note, play, accent: flag("accent"), slide: flag("slide") });
    }
    if steps.is_empty() {
        return Err("a pattern needs steps".into());
    }
    let mut pattern = Pattern::from_steps(&steps);
    if let Some(length) = table.get("length").and_then(|v| v.as_integer()) {
        pattern.set_length(length.max(1) as usize);
    }
    Ok(pattern)
}

fn read_cycle(table: &toml::Table) -> Result<Cycle, String> {
    let float = |t: &toml::Table, key: &str| t.get(key).and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)));
    let length = float(table, "length").filter(|l| *l > 0.0).ok_or("a cycle needs a length in beats")?;
    let mut points = Vec::new();
    for point in table.get("points").and_then(|v| v.as_array()).map_or(&[][..], |a| a.as_slice()) {
        let p = point.as_table().ok_or("each point of a cycle is a { beat, value } table")?;
        let (Some(beat), Some(value)) = (float(p, "beat"), float(p, "value")) else { return Err("each point of a cycle needs a beat and a value".into()) };
        let shape = match p.get("shape").and_then(|v| v.as_str()) {
            Some(key) => AutomationShape::from_key(key).ok_or_else(|| format!("unknown shape {key}"))?,
            None => AutomationShape::Curve,
        };
        let mut point = AutomationPoint { shape, tension: float(p, "tension").unwrap_or(0.0) as f32, ..AutomationPoint::new(beat, value as f32) };
        if let Some(handles) = p.get("handles").and_then(|v| v.as_array()) {
            for (slot, pair) in handles.iter().take(2).enumerate() {
                let pair: Vec<f32> = pair.as_array().map_or_else(Vec::new, |a| a.iter().filter_map(|x| x.as_float().or_else(|| x.as_integer().map(|i| i as f64))).map(|x| x as f32).collect());
                if let [t, v] = pair[..] {
                    point.handles[slot] = [t, v];
                }
            }
        }
        points.push(point);
    }
    points.sort_by(|a, b| a.beat.total_cmp(&b.beat));
    Ok(Cycle { length, points })
}

/// The folder your presets for a device are kept in: `audio` or `video`, then the device's name in
/// lower case with dashes.
fn folder(device: &str, kind: DeviceKind) -> Option<PathBuf> {
    let media = if kind == DeviceKind::VideoFx { "video" } else { "audio" };
    Some(crate::config::dir()?.join("presets").join("devices").join(media).join(slug(device)))
}

fn slug(name: &str) -> String {
    let slug: String = name.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() { "preset".into() } else { slug }
}

/// Whether a device takes presets: every built-in one, not plugins, which keep their own.
pub fn supported(device: &Device) -> bool {
    device.plugin.is_none()
}

/// Where built-in presets' samples are written out to.
fn built_in_dir() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("mms-built-in-presets-{}", std::process::id())));
    }
    Some(crate::platform::data_dir()?.join("presets"))
}

/// The sample `sample` of the built-in preset at `preset` (both as under `presets/`) from `samples`,
/// as a file under `dir`: written there unless it already is, as it is.
fn built_in_sample(samples: &[(&str, &[u8])], dir: &Path, preset: &str, sample: &Path) -> Option<PathBuf> {
    let at = Path::new(preset).parent()?.join(sample);
    let bytes = samples.iter().find(|(key, _)| Path::new(key) == at)?.1;
    let file = dir.join(&at);
    if std::fs::read(&file).ok().as_deref() != Some(bytes) {
        std::fs::create_dir_all(file.parent()?).ok()?;
        let part = file.with_extension("part");
        std::fs::write(&part, bytes).ok()?;
        std::fs::rename(&part, &file).ok()?;
    }
    Some(file)
}

/// Every built-in preset, read.
pub(crate) fn all_built_in() -> Vec<Preset> {
    BUILT_IN.iter().filter_map(|(at, text)| Preset::parse(text).ok().map(|p| Preset { built_in: Some(at), ..p })).collect()
}

/// A built-in preset of a device by name, read from the device's own folder alone: a kit's pads
/// take their sounds from one while the kit itself is read, and reading every preset would read
/// the kits, whose pads start from a Drum Synth's or Kick Synth's presets again.
pub(crate) fn built_in_named(device: &str, name: &str) -> Option<Preset> {
    let folder = slug(device);
    BUILT_IN
        .iter()
        .filter(|(at, _)| Path::new(at).parent().and_then(|p| p.file_name()).is_some_and(|f| f == folder.as_str()))
        .filter_map(|(at, text)| Preset::parse(text).ok().map(|p| Preset { built_in: Some(at), ..p }))
        .find(|p| p.name == name)
}

/// The built-in presets for a device, by name.
pub fn built_in(device: &str) -> Vec<Preset> {
    let mut list: Vec<Preset> = all_built_in().into_iter().filter(|p| p.device == device).collect();
    list.sort_by_key(|p| p.name.to_lowercase());
    list
}

fn read_folder(dir: &Path, device: &str) -> Vec<Preset> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "toml")).collect();
    files.sort();
    files
        .into_iter()
        .filter_map(|path| {
            let preset = Preset::parse(&std::fs::read_to_string(&path).ok()?).ok()?;
            (preset.device == device).then_some(Preset { path: Some(path), ..preset })
        })
        .collect()
}

/// Every preset for a device: the built-in ones, then yours, which replace a built-in one of the
/// same name.
pub fn list(device: &str, kind: DeviceKind) -> Vec<Preset> {
    let mut list = built_in(device);
    if let Some(dir) = folder(device, kind) {
        for preset in read_folder(&dir, device) {
            list.retain(|p| p.name != preset.name);
            list.push(preset);
        }
    }
    list
}

pub fn find(device: &str, kind: DeviceKind, name: &str) -> Option<Preset> {
    list(device, kind).into_iter().find(|p| p.name.eq_ignore_ascii_case(name))
}

/// A device's presets as read, and when.
type Read = (std::time::Instant, std::sync::Arc<Vec<Preset>>);

/// The presets read last, by device: `list` reads your folder and every built-in one, too slow for
/// a window's header to do each frame.
static READ: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, Read>>> = std::sync::LazyLock::new(Default::default);

/// How long a device's presets are kept before they are read again, for files added by hand.
const KEPT: std::time::Duration = std::time::Duration::from_secs(2);

/// `list`, read again at most every couple of seconds and at once after saving or deleting one.
pub fn listed(device: &str, kind: DeviceKind) -> std::sync::Arc<Vec<Preset>> {
    let mut read = READ.lock().unwrap_or_else(|e| e.into_inner());
    match read.get(device) {
        Some((at, presets)) if at.elapsed() < KEPT => presets.clone(),
        _ => {
            let presets = std::sync::Arc::new(list(device, kind));
            read.insert(device.to_string(), (std::time::Instant::now(), presets.clone()));
            presets
        }
    }
}

fn forget_listed() {
    READ.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// The preset `by` places on from the one `device` is on, round the list's ends; from none, the
/// first going on and the last going back.
pub fn step(device: &Device, by: i32) -> Option<Preset> {
    let presets = listed(&device.name, device.kind);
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
pub fn edited(device: &Device) -> bool {
    let Some(name) = device.preset.as_deref() else { return false };
    let presets = listed(&device.name, device.kind);
    let Some(preset) = presets.iter().find(|p| p.name == name) else { return true };
    let mut fresh = device.clone();
    preset.apply(&mut fresh);
    fresh != *device
}

/// Saves how `device` is set now as one of your presets, replacing one of the same name.
pub fn save(device: &Device, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("a preset needs a name".into());
    }
    let dir = folder(&device.name, device.kind).ok_or("there is no config folder to keep presets in")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let existing = read_folder(&dir, &device.name).into_iter().find(|p| p.name == name);
    let path = existing.as_ref().and_then(|p| p.path.clone()).unwrap_or_else(|| dir.join(format!("{}.toml", slug(name))));
    let mut preset = Preset::capture(device, name);
    preset.samples = keep_samples(&path, &preset.samples)?;
    std::fs::write(&path, preset.to_toml()).map_err(|e| e.to_string())?;
    forget_listed();
    // The samples the preset it replaces had of its own that this one doesn't.
    if let Some(old) = existing {
        let kept: Vec<PathBuf> = preset.sample_paths().into_iter().flatten().filter_map(|p| p.canonicalize().ok()).collect();
        remove_samples(&path, &old.sample_paths(), &kept);
    }
    Ok(path)
}

/// The folder of the preset at `path` keeping its samples: beside it, named like it.
fn samples_folder(path: &Path) -> Option<PathBuf> {
    Some(path.with_file_name(path.file_stem()?))
}

/// Copies `samples` into the folder of the preset at `path`, giving their paths from where it is.
/// One already there stays as it is; two files of the same name get numbered.
fn keep_samples(path: &Path, samples: &[Option<PathBuf>]) -> Result<Vec<Option<PathBuf>>, String> {
    let folder = samples_folder(path).ok_or("a preset file needs a name")?;
    let folder_name = PathBuf::from(folder.file_name().ok_or("a preset file needs a name")?);
    let here = folder.canonicalize().ok();
    let mut taken: Vec<(String, PathBuf)> = Vec::new();
    let mut out = Vec::new();
    for sample in samples {
        let Some(source) = sample else {
            out.push(None);
            continue;
        };
        // One that isn't there keeps its path, to be found missing when the preset is loaded.
        let Ok(real) = source.canonicalize() else {
            out.push(Some(source.clone()));
            continue;
        };
        let name = real.file_name().map_or_else(|| "sample".to_string(), |n| n.to_string_lossy().into_owned());
        if here.as_deref().is_some_and(|h| real.parent() == Some(h)) {
            taken.push((name.clone(), real));
            out.push(Some(folder_name.join(name)));
            continue;
        }
        if let Some((n, _)) = taken.iter().find(|(_, r)| *r == real) {
            out.push(Some(folder_name.join(n)));
            continue;
        }
        let (stem, extension) = match name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() => (stem.to_string(), format!(".{ext}")),
            _ => (name.clone(), String::new()),
        };
        let mut unique = name.clone();
        let mut n = 2;
        while taken.iter().any(|(t, _)| *t == unique) {
            unique = format!("{stem}-{n}{extension}");
            n += 1;
        }
        std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let target = folder.join(&unique);
        std::fs::copy(&real, &target).map_err(|e| format!("{}: {e}", real.display()))?;
        taken.push((unique.clone(), real));
        out.push(Some(folder_name.join(unique)));
    }
    Ok(out)
}

/// Takes away the samples in the folder of the preset at `path` among `samples`, but those in
/// `keep`, and the folder once nothing else is in it. Nothing outside the folder is touched.
fn remove_samples(path: &Path, samples: &[Option<PathBuf>], keep: &[PathBuf]) {
    let Some(folder) = samples_folder(path).and_then(|f| f.canonicalize().ok()) else { return };
    for sample in samples.iter().flatten() {
        if let Ok(real) = sample.canonicalize()
            && real.parent() == Some(folder.as_path())
            && !keep.contains(&real)
        {
            let _ = std::fs::remove_file(&real);
        }
    }
    // Only an empty folder goes.
    let _ = std::fs::remove_dir(&folder);
}

/// Deletes one of your presets. Built-in ones can't be.
pub fn delete(device: &str, kind: DeviceKind, name: &str) -> Result<(), String> {
    let dir = folder(device, kind).ok_or("there is no config folder")?;
    let preset = read_folder(&dir, device).into_iter().find(|p| p.name == name).ok_or_else(|| format!("{name} is not one of your presets"))?;
    let path = preset.path.clone().ok_or("no file")?;
    std::fs::remove_file(&path).map_err(|e| e.to_string())?;
    forget_listed();
    remove_samples(&path, &preset.sample_paths(), &[]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Uid;

    #[test]
    fn a_device_knows_its_preset_steps_round_them_and_tells_when_it_is_changed() {
        let mut device = Device::create("Polysynth", Uid(1)).unwrap();
        assert_eq!(device.preset, None);
        // Built in, then yours from the config folder: whatever it holds, the order stepped through.
        let built = listed("Polysynth", device.kind);
        assert!(built.len() > 2);
        // From none, on to the first and back to the last.
        assert_eq!(step(&device, 1).unwrap().name, built[0].name);
        assert_eq!(step(&device, -1).unwrap().name, built.last().unwrap().name);
        built[0].apply(&mut device);
        assert_eq!(device.preset.as_deref(), Some(built[0].name.as_str()));
        assert!(!edited(&device), "as the preset set it");
        assert_eq!(step(&device, 1).unwrap().name, built[1].name);
        assert_eq!(step(&device, -1).unwrap().name, built.last().unwrap().name, "round the start");
        device.params[0].value = (device.params[0].value + 0.25).fract();
        assert!(edited(&device), "changed since");
        // A kit's pads keep the preset their sound was set from.
        let mut machine = Device::create("Drum Machine", Uid(2)).unwrap();
        if let Some(kit) = built_in("Drum Machine").first() {
            kit.apply(&mut machine);
            let pads = &machine.kit.as_ref().unwrap().pads;
            assert!(pads.iter().any(|p| p.preset.is_some()), "a kit names its pads' presets");
            let pad = pads.iter().find(|p| p.preset.is_some()).unwrap();
            assert_eq!(pad.as_device(Uid(3), None).unwrap().preset, pad.preset, "and the pad's own editor shows it");
        }
    }

    #[test]
    fn a_preset_round_trips_and_sets_every_parameter() {
        let mut device = Device::create("Drum Synth", Uid(1)).unwrap();
        for (i, p) in device.params.iter_mut().enumerate() {
            p.value = (i as f32 * 0.37).fract();
        }
        let preset = Preset::parse(&Preset::capture(&device, "Odd").to_toml()).unwrap();
        assert_eq!((preset.name.as_str(), preset.device.as_str()), ("Odd", "Drum Synth"));
        let mut fresh = Device::create("Drum Synth", Uid(2)).unwrap();
        assert!(preset.apply(&mut fresh).is_empty());
        for (a, b) in device.params.iter().zip(&fresh.params) {
            if !a.labels.is_empty() {
                assert_eq!(a.format(a.value), b.format(b.value), "{}", a.name);
                continue;
            }
            assert!((a.denormalize(a.value) - b.denormalize(b.value)).abs() <= 1e-3 * (a.max - a.min).abs().max(1.0), "{}: {} vs {}", a.name, a.format(a.value), b.format(b.value));
        }
        // What a preset leaves out goes back to its default.
        let sparse = Preset::parse("name = \"Bare\"\ndevice = \"Drum Synth\"\n[params]\nPitch = 90.0\nWave = \"Triangle\"\nNope = 1\n").unwrap();
        assert_eq!(sparse.apply(&mut fresh), vec!["Nope".to_string()]);
        let pitch = &fresh.params[crate::model::drum::PITCH];
        assert!((pitch.denormalize(pitch.value) - 90.0).abs() < 0.01);
        assert_eq!(fresh.params[crate::model::drum::WAVE].format(fresh.params[crate::model::drum::WAVE].value), "Triangle");
        assert!(fresh.params.iter().enumerate().filter(|(i, _)| ![crate::model::drum::PITCH, crate::model::drum::WAVE].contains(i)).all(|(_, p)| p.value == p.default));
    }

    #[test]
    fn the_time_devices_map_goes_with_its_preset() {
        use crate::model::time;
        let mut device = Device::create("Time", Uid(1)).unwrap();
        let mut bent = AutomationPoint { shape: AutomationShape::Bezier, handles: [[0.2, 0.3], [0.8, -0.1]], ..AutomationPoint::new(1.5, 0.75) };
        bent.value = 0.8125;
        let wavy = AutomationPoint { shape: AutomationShape::Sine, tension: 0.25, ..AutomationPoint::new(3.0, 0.25) };
        device.cycle = Some(Cycle { length: 3.0, points: vec![AutomationPoint::new(0.0, 1.0), bent, wavy] });
        let text = Preset::capture(&device, "Bent").to_toml();
        assert!(text.contains("[cycle]") && text.contains("shape = \"bezier\"") && text.contains("handles = [[0.2, 0.3], [0.8, -0.1]]"), "{text}");
        let preset = Preset::parse(&text).unwrap();
        let mut fresh = Device::create("Time", Uid(2)).unwrap();
        assert!(preset.apply(&mut fresh).is_empty());
        assert_eq!(fresh.cycle, device.cycle, "the map comes back as drawn");
        // A preset without one puts the map back to playing straight through.
        Preset::parse("name = \"Plain\"\ndevice = \"Time\"\n").unwrap().apply(&mut fresh);
        assert_eq!(fresh.cycle.as_ref().map(|c| (c.length, c.points.clone())), Some((4.0, time::straight(4.0))));
        // And a device that draws nothing is given no map.
        let mut drum = Device::create("Drum Synth", Uid(3)).unwrap();
        preset.apply(&mut drum);
        assert!(drum.cycle.is_none());
        assert!(Preset::parse("name = \"X\"\ndevice = \"Time\"\n[cycle]\nlength = 2.0\npoints = [{ beat = 0.0, value = 0.5, shape = \"wobble\" }]\n").is_err(), "an unknown shape is an error");
    }

    #[test]
    fn the_acid_synths_pattern_goes_with_its_preset() {
        let mut device = Device::create("Acid Synth", Uid(1)).unwrap();
        let pattern = device.pattern.as_mut().unwrap();
        pattern.randomize(5);
        pattern.steps[2] = Step { play: Play::Tie, ..pattern.steps[2] };
        pattern.set_length(9);
        let text = Preset::capture(&device, "Line").to_toml();
        assert!(text.contains("[pattern]") && text.contains("length = 9") && text.contains("play = \"tie\""), "{text}");
        let mut fresh = Device::create("Acid Synth", Uid(2)).unwrap();
        Preset::parse(&text).unwrap().apply(&mut fresh);
        assert_eq!(fresh.pattern.map(|p| p.playing().to_vec()), device.pattern.map(|p| p.playing().to_vec()));
        Preset::parse("name = \"Plain\"\ndevice = \"Acid Synth\"\n").unwrap().apply(&mut fresh);
        assert_eq!(fresh.pattern, Some(Pattern::starter()), "without one it starts from the starter line");
        assert!(Preset::parse("name = \"X\"\ndevice = \"Acid Synth\"\n[pattern]\nsteps = [{ note = \"H2\" }]\n").is_err());
    }

    #[test]
    fn a_drum_machines_kit_goes_with_its_preset() {
        let mut device = Device::create("Drum Machine", Uid(1)).unwrap();
        let kit = device.kit.as_mut().unwrap();
        kit.pads[1].name = "Rimshot".into();
        kit.pads[1].note = 75;
        kit.pads[1].choke = 2;
        let mut params = kit.pads[1].params(Source::Synth);
        params[crate::model::drum::PITCH].value = params[crate::model::drum::PITCH].normalize(500.0);
        kit.pads[1].set_params(Source::Synth, &params);
        let added = kit.add_pattern(None).unwrap();
        kit.patterns[added].set_line(1, "x.X.o...");
        kit.patterns[added].set_length(8);
        let text = Preset::capture(&device, "Kit").to_toml();
        assert!(text.contains("[[pads]]") && text.contains("[patterns.steps]") && text.contains("2 = \"x.X.o...\""), "{text}");
        let mut fresh = Device::create("Drum Machine", Uid(2)).unwrap();
        Preset::parse(&text).unwrap().apply(&mut fresh);
        let (a, b) = (device.kit.as_ref().unwrap(), fresh.kit.as_ref().unwrap());
        for (x, y) in a.pads.iter().zip(&b.pads) {
            assert_eq!((&x.name, x.note, x.source, x.choke), (&y.name, y.note, y.source, y.choke));
            for (p, q) in x.params(x.source).iter().zip(y.params(y.source)) {
                assert_eq!(p.format(p.value), q.format(q.value), "{} {}", x.name, p.name);
            }
        }
        assert_eq!(a.patterns.iter().map(|p| (p.note, p.length, p.line(1))).collect::<Vec<_>>(), b.patterns.iter().map(|p| (p.note, p.length, p.line(1))).collect::<Vec<_>>());
        Preset::parse("name = \"Plain\"\ndevice = \"Drum Machine\"\n").unwrap().apply(&mut fresh);
        assert_eq!(fresh.kit, Some(Kit::starter()), "without one it is the starter kit");
    }

    #[test]
    fn a_presets_samples_are_copied_beside_it_and_found_from_there() {
        let dir = std::env::temp_dir().join(format!("mms-preset-samples-{}", std::process::id()));
        let (one, two, presets) = (dir.join("one"), dir.join("two"), dir.join("presets"));
        for d in [&one, &two, &presets] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(one.join("hit.wav"), b"one").unwrap();
        std::fs::write(two.join("hit.wav"), b"two").unwrap();
        let path = presets.join("kit.toml");
        let gone = dir.join("gone.wav");
        let samples = vec![Some(one.join("hit.wav")), None, Some(two.join("hit.wav")), Some(one.join("hit.wav")), Some(gone.clone())];
        let kept = keep_samples(&path, &samples).unwrap();
        let rel = |name: &str| Some(PathBuf::from("kit").join(name));
        assert_eq!(kept, vec![rel("hit.wav"), None, rel("hit-2.wav"), rel("hit.wav"), Some(gone.clone())], "same names numbered, one file once");
        assert_eq!(std::fs::read(presets.join("kit").join("hit-2.wav")).unwrap(), b"two");
        let mut device = Device::create("Polysynth", Uid(1)).unwrap();
        device.samples = kept.iter().take(3).map(|p| p.as_ref().map(|p| media(presets.join(p)))).collect();
        let preset = Preset { samples: kept.clone(), path: Some(path.clone()), ..Preset::capture(&device, "Kit") };
        let text = preset.to_toml();
        assert!(text.contains("samples = [\"kit/hit.wav\", \"\", \"kit/hit-2.wav\""), "{text}");
        let read = Preset { path: Some(path.clone()), ..Preset::parse(&text).unwrap() };
        assert_eq!(read.missing_samples(), vec![gone.clone()]);
        let mut fresh = Device::create("Polysynth", Uid(2)).unwrap();
        read.apply(&mut fresh);
        assert_eq!(fresh.samples[2].as_ref().and_then(|m| m.path.clone()), Some(presets.join("kit").join("hit-2.wav")), "found from where the preset is");
        // Saved again from where it loads its samples, nothing more is copied.
        assert_eq!(keep_samples(&path, &read.sample_paths()).unwrap(), kept);
        assert_eq!(std::fs::read_dir(presets.join("kit")).unwrap().count(), 2);
        // Its samples go with it, the files they were copied from stay.
        remove_samples(&path, &read.sample_paths(), &[]);
        assert!(!presets.join("kit").exists());
        assert!(one.join("hit.wav").is_file() && two.join("hit.wav").is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_built_in_presets_samples_are_written_out_beside_where_it_is() {
        let dir = std::env::temp_dir().join(format!("mms-built-in-samples-{}", std::process::id()));
        let samples: &[(&str, &[u8])] = &[("devices/audio/kick-synth/clicky/click.wav", b"click")];
        let at = "devices/audio/kick-synth/clicky.toml";
        let file = built_in_sample(samples, &dir, at, Path::new("clicky/click.wav")).unwrap();
        assert_eq!(file, dir.join("devices/audio/kick-synth/clicky/click.wav"));
        assert_eq!(std::fs::read(&file).unwrap(), b"click");
        std::fs::write(&file, b"other").unwrap();
        built_in_sample(samples, &dir, at, Path::new("clicky/click.wav")).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"click", "a changed copy is put back as built");
        assert_eq!(built_in_sample(samples, &dir, at, Path::new("clicky/none.wav")), None);
        // A built-in preset takes its samples from there; one of yours, from beside its file.
        let built = Preset { samples: vec![Some(PathBuf::from("clicky/click.wav"))], built_in: Some(at), ..Preset::parse("name = \"Clicky\"\ndevice = \"Kick Synth\"\n").unwrap() };
        let yours = Preset { path: Some(dir.join("mine.toml")), built_in: None, ..built.clone() };
        assert_eq!(yours.sample_paths(), vec![Some(dir.join("clicky/click.wav"))]);
        assert!(built.sample_paths()[0].as_ref().is_some_and(|p| p.ends_with("clicky/click.wav")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn built_in_presets_name_only_parameters_their_device_has() {
        assert!(!BUILT_IN.is_empty());
        for preset in all_built_in() {
            let mut device = Device::create(&preset.device, Uid(1)).unwrap_or_else(|| panic!("{} is not a device", preset.device));
            assert_eq!(preset.apply(&mut device), Vec::<String>::new(), "{}", preset.name);
        }
        let names: Vec<String> = built_in("Drum Synth").into_iter().map(|p| p.name).collect();
        for name in ["Snare", "Hi-Hat", "Tom", "Cymbal", "Clap"] {
            assert!(names.iter().any(|n| n == name), "{name} missing from {names:?}");
        }
    }

    #[test]
    fn a_preset_keeps_what_each_notes_expressions_move() {
        use crate::model::{ModSource, Modulation, ParamTarget, Uid, strings as st};
        let mut device = Device::create("String Synth", Uid(1)).unwrap();
        let other = ParamTarget::Device { device: Uid(9), param: 0 };
        device.modulators[0].set_amount(other, 0.5);
        device.modulators[1].set_amount(ParamTarget::Device { device: Uid(1), param: st::HARDNESS }, -0.4);
        let preset = Preset::parse(&Preset::capture(&device, "Mine").to_toml()).unwrap();
        // Its own mappings, by name, through the file; another device's isn't the preset's.
        let mut fresh = Device::create("String Synth", Uid(1)).unwrap();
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
        preset.apply(&mut device);
        assert!(device.modulators.iter().any(|m| m.source == ModSource::Pressure && m.targets.contains(&Modulation { target: other, amount: 0.5 })));
        // One that says nothing of them leaves them be.
        let plain = Preset::parse("name = \"Plain\"\ndevice = \"String Synth\"\n[params]\n").unwrap();
        let before = device.modulators.clone();
        plain.apply(&mut device);
        assert_eq!(device.modulators, before);
    }

    #[test]
    fn the_built_in_presets_map_parameters_their_devices_have() {
        for preset in all_built_in() {
            let Some(device) = Device::create(&preset.device, crate::model::Uid(1)) else { continue };
            for (_, name, _) in preset.mpe.iter().flatten() {
                assert!(device.params.iter().any(|p| p.name == *name), "{}: {name}", preset.name);
            }
        }
    }

    #[test]
    fn every_built_in_instrument_preset_sounds_without_clipping() {
        use crate::audio::dsp::{Block, Context, NoteOn, Processor, SLICE, create};
        let rate = 48000.0;
        let presets = all_built_in();
        for device in ["Polysynth", "Kick Synth", "Drum Synth"] {
            assert!(presets.iter().filter(|p| p.device == device).count() >= 5, "{device} has its presets");
        }
        let mut heard = std::collections::HashMap::new();
        for preset in presets.iter().filter(|p| Device::create(&p.device, Uid(1)).is_some_and(|d| d.kind == DeviceKind::Instrument)) {
            let mut device = Device::create(&preset.device, Uid(1)).unwrap();
            preset.apply(&mut device);
            let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            let chords: &[&[u8]] = match preset.device.as_str() {
                "Polysynth" => &[&[48], &[60, 64, 67]],
                "Kick Synth" => &[&[36]],
                // A kit's kick, snare and closed hat.
                "Drum Machine" => &[&[36], &[38], &[42]],
                _ => &[&[60]],
            };
            for chord in chords {
                let Some(Processor::Instrument(mut synth)) = create(&preset.device, rate) else { panic!("{} is not an instrument", preset.device) };
                if let Some(kit) = &device.kit {
                    synth.follow_kit(&crate::audio::drum_machine::Compiled::new(kit));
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
        assert!(level("808 Boom", 0.8, 1.0) > 0.05, "an 808 rings on");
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
