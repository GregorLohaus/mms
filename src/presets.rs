//! Presets for built-in devices. A preset is a TOML file naming its device and giving the device's
//! parameters by name, in their own units, a choice by its label:
//!
//! ```toml
//! name = "Snare"
//! device = "Drum Synth"
//! samples = []                # the paths of a device's samples, if it takes any
//!
//! [params]
//! Pitch = 185.0
//! "Noise Filter" = "High-pass"
//! ```
//!
//! Built-in presets come from `presets/` in the source; yours are kept in
//! `presets/devices/audio/<device>/` (instruments and audio and note effects) or
//! `presets/devices/video/<device>/` in the config directory, and replace a built-in one of the
//! same name. Loading a preset sets every parameter: those it doesn't name go back to their defaults.

use std::path::{Path, PathBuf};

use crate::model::{Device, DeviceKind, MediaRef};

const BUILT_IN: &[&str] = include!(concat!(env!("OUT_DIR"), "/presets.rs"));

#[derive(Clone, PartialEq, Debug)]
pub struct Preset {
    pub name: String,
    pub device: String,
    /// In the device's order, as the file lists them.
    params: Vec<(String, toml::Value)>,
    samples: Vec<Option<PathBuf>>,
    /// The file it was read from, for one of yours; built-in ones have none.
    pub path: Option<PathBuf>,
}

impl Preset {
    pub fn parse(text: &str) -> Result<Self, String> {
        let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.message().to_string())?;
        let text = |key: &str| table.get(key).and_then(|v| v.as_str()).map(str::to_string).ok_or(format!("a preset needs a {key}"));
        let samples = table.get("samples").and_then(|v| v.as_array()).map_or_else(Vec::new, |a| a.iter().map(|v| v.as_str().filter(|p| !p.is_empty()).map(PathBuf::from)).collect());
        let params = table.get("params").and_then(|v| v.as_table()).map_or_else(Vec::new, |t| t.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
        Ok(Self { name: text("name")?, device: text("device")?, params, samples, path: None })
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
        Self { name: name.to_string(), device: device.name.clone(), params, samples, path: None }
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
        out
    }

    fn param(&self, name: &str) -> Option<&toml::Value> {
        self.params.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    /// Sets every parameter of `device` from the preset, the ones it doesn't name to their
    /// defaults, and its samples. Says which names it has that the device doesn't.
    pub fn apply(&self, device: &mut Device) -> Vec<String> {
        for p in &mut device.params {
            p.value = match self.param(&p.name) {
                Some(toml::Value::String(label)) => p.labels.iter().position(|l| l == label).map_or(p.default, |i| p.normalize(i as f32)),
                Some(toml::Value::Float(v)) => p.normalize(*v as f32),
                Some(toml::Value::Integer(v)) => p.normalize(*v as f32),
                _ => p.default,
            };
        }
        for (slot, sample) in device.samples.iter_mut().enumerate() {
            *sample = self.samples.get(slot).cloned().flatten().map(|path| {
                let mut media = MediaRef::default();
                media.set_path(path);
                media
            });
        }
        self.params.iter().map(|(k, _)| k).filter(|k| !device.params.iter().any(|p| p.name == **k)).cloned().collect()
    }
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

/// The built-in presets for a device, by name.
pub fn built_in(device: &str) -> Vec<Preset> {
    let mut list: Vec<Preset> = BUILT_IN.iter().filter_map(|t| Preset::parse(t).ok()).filter(|p| p.device == device).collect();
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

/// Saves how `device` is set now as one of your presets, replacing one of the same name.
pub fn save(device: &Device, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("a preset needs a name".into());
    }
    let dir = folder(&device.name, device.kind).ok_or("there is no config folder to keep presets in")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let existing = read_folder(&dir, &device.name).into_iter().find(|p| p.name == name).and_then(|p| p.path);
    let path = existing.unwrap_or_else(|| dir.join(format!("{}.toml", slug(name))));
    std::fs::write(&path, Preset::capture(device, name).to_toml()).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Deletes one of your presets. Built-in ones can't be.
pub fn delete(device: &str, kind: DeviceKind, name: &str) -> Result<(), String> {
    let dir = folder(device, kind).ok_or("there is no config folder")?;
    let preset = read_folder(&dir, device).into_iter().find(|p| p.name == name).ok_or_else(|| format!("{name} is not one of your presets"))?;
    std::fs::remove_file(preset.path.ok_or("no file")?).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Uid;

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
    fn built_in_presets_name_only_parameters_their_device_has() {
        assert!(!BUILT_IN.is_empty());
        for text in BUILT_IN {
            let preset = Preset::parse(text).unwrap();
            let mut device = Device::create(&preset.device, Uid(1)).unwrap_or_else(|| panic!("{} is not a device", preset.device));
            assert_eq!(preset.apply(&mut device), Vec::<String>::new(), "{}", preset.name);
        }
        let names: Vec<String> = built_in("Drum Synth").into_iter().map(|p| p.name).collect();
        for name in ["Snare", "Hi-Hat", "Tom", "Cymbal", "Clap"] {
            assert!(names.iter().any(|n| n == name), "{name} missing from {names:?}");
        }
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
