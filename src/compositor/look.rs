//! What a track's video devices do to its picture at one moment, in the order of its chain. The
//! built-in effects up to its last OFX plugin run with the plugins, before the picture is
//! composited; those after it run in the compositor.

use super::{Effect, Glow, Grade, Key, Transform, visual};
use crate::audio::heard::Heard;
use crate::model::{Device, ParamTarget, PluginFormat, Track, key};
use crate::ofx::Step;

/// The built-in effects after a track's last OFX plugin, and how opaque its Transforms make it.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub effects: Vec<Effect>,
    pub opacity: f32,
}

impl Look {
    /// Where its Transforms put the picture, for drawing over it.
    pub fn transforms(&self) -> Vec<Transform> {
        self.effects.iter().filter_map(|e| if let Effect::Transform(t) = e { Some(*t) } else { None }).collect()
    }
}

fn is_plugin(d: &Device) -> bool {
    d.plugin.as_ref().is_some_and(|p| p.format == PluginFormat::Ofx)
}

/// The switched-on video devices of the track in order, and how many of them run before it is
/// composited: all up to its last OFX plugin.
fn chain(track: &Track) -> (Vec<&Device>, usize) {
    let devices: Vec<&Device> = track.devices.iter().filter(|d| d.on() && (is_plugin(d) || d.plugin.is_none())).collect();
    let before = devices.iter().rposition(|d| is_plugin(d)).map_or(0, |i| i + 1);
    (devices, before)
}

/// A built-in video device's effect at `beat`, drawing the sound `heard` has where it draws one, with
/// the opacity it gives (a Transform's). A plugin has none, whatever its name.
fn effect(track: &Track, d: &Device, beat: f64, heard: &Heard) -> Option<(Effect, f32)> {
    if d.plugin.is_some() {
        return None;
    }
    let value = |name: &str, fallback: f32| {
        let Some(index) = d.params.iter().position(|p| p.name == name) else { return fallback };
        let p = &d.params[index];
        p.denormalize(track.live_value(ParamTarget::Device { device: d.id, param: index }, beat).unwrap_or(p.value))
    };
    Some(match d.name.as_str() {
        "Transform" => (
            Effect::Transform(Transform {
                position: [value("X", 0.0) / 100.0, value("Y", 0.0) / 100.0, value("Z", 0.0) / 100.0],
                rotation: [value("Rotation X", 0.0).to_radians(), value("Rotation Y", 0.0).to_radians(), value("Rotation", 0.0).to_radians()],
                scale: value("Scale", 100.0) / 100.0,
            }),
            (value("Opacity", 100.0) / 100.0).clamp(0.0, 1.0),
        ),
        "Color" => (
            Effect::Grade(Grade {
                brightness: value("Brightness", 0.0) / 100.0,
                saturation: value("Saturation", 100.0) / 100.0,
                contrast: value("Contrast", 0.0) / 100.0,
                hue: value("Hue", 0.0),
            }),
            1.0,
        ),
        "Blur" => (Effect::Blur(value("Radius", 0.0)), 1.0),
        "Chroma Key" => (Effect::Key(chroma_key(track, d, beat)), 1.0),
        "Visualizer" => (Effect::Visual(visual(track, d, beat, heard)), 1.0),
        "Glow" => (Effect::Glow(glowing(track, d, beat)), 1.0),
        _ => return None,
    })
}

fn chroma_key(track: &Track, d: &Device, beat: f64) -> Key {
    let value = |index: usize| {
        let p = &d.params[index];
        p.denormalize(track.live_value(ParamTarget::Device { device: d.id, param: index }, beat).unwrap_or(p.value))
    };
    Key {
        color: [value(key::RED) / 255.0, value(key::GREEN) / 255.0, value(key::BLUE) / 255.0],
        strength: value(key::STRENGTH) / 100.0,
        balance: value(key::BALANCE) / 100.0,
        clip_black: value(key::CLIP_BLACK) / 100.0,
        clip_white: value(key::CLIP_WHITE) / 100.0,
        shrink: value(key::SHRINK),
        soften: value(key::SOFTEN),
        despill: value(key::DESPILL) / 100.0,
        crop: [value(key::CROP_LEFT), value(key::CROP_RIGHT), value(key::CROP_TOP), value(key::CROP_BOTTOM)].map(|c| c / 100.0),
        matte: value(key::VIEW).round() as usize == 1,
    }
}

fn glowing(track: &Track, d: &Device, beat: f64) -> Glow {
    Glow::new(|index| {
        let p = &d.params[index];
        p.denormalize(track.live_value(ParamTarget::Device { device: d.id, param: index }, beat).unwrap_or(p.value))
    })
}

/// The built-in effects the compositor runs (those after the last OFX plugin). Every Transform's
/// opacity counts, wherever it is, as fading commutes with the rest.
pub fn look(track: &Track, beat: f64, heard: &Heard) -> Look {
    let (devices, before) = chain(track);
    let mut opacity = 1.0;
    let mut effects = Vec::new();
    for (i, d) in devices.iter().enumerate() {
        let Some((effect, fade)) = effect(track, d, beat, heard) else { continue };
        opacity *= fade;
        if i >= before {
            effects.push(effect);
        }
    }
    Look { effects, opacity }
}

/// The chain run before the picture is composited, up to its last OFX plugin: each plugin made
/// into a stage by `stage`, the built-in effects between them run in turn. Empty without plugins.
pub fn steps(track: &Track, beat: f64, heard: &Heard, stage: impl Fn(&Device) -> Option<crate::ofx::Stage>) -> Vec<Step> {
    let (devices, before) = chain(track);
    let mut steps = Vec::new();
    let mut effects = Vec::new();
    for d in &devices[..before] {
        if is_plugin(d) {
            if !effects.is_empty() {
                steps.push(Step::Builtin(std::mem::take(&mut effects)));
            }
            steps.extend(stage(d).map(Step::Plugin));
        } else if let Some((effect, _)) = effect(track, d, beat, heard) {
            effects.push(effect);
        }
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{PluginRef, Uid};

    #[test]
    fn built_in_effects_before_a_plugin_run_with_it_and_after_it_in_the_compositor() {
        let mut track = Track::new(Uid(1), "Video", eframe::egui::Color32::WHITE);
        let mut plugin = Device::create("Blur", Uid(3)).unwrap();
        plugin.name = "Glow".into();
        plugin.plugin = Some(PluginRef { format: PluginFormat::Ofx, id: "glow".into(), path: "/glow.ofx.bundle".into(), state: None });
        track.devices = vec![Device::create("Color", Uid(2)).unwrap(), Device::create("Chroma Key", Uid(5)).unwrap(), plugin, Device::create("Blur", Uid(4)).unwrap()];
        let stage = |d: &Device| Some(crate::ofx::Stage { device: d.id, path: "/glow.ofx.bundle".into(), id: "glow".into(), values: Vec::new(), state: None, inputs: Vec::new(), main: None, extras: Vec::new() });
        let steps = steps(&track, 0.0, &Heard::default(), stage);
        assert!(matches!(&steps[..], [Step::Builtin(e), Step::Plugin(s)] if matches!(e[..], [Effect::Grade(_), Effect::Key(_)]) && s.device == Uid(3)), "{steps:?}");
        assert!(matches!(look(&track, 0.0, &Heard::default()).effects[..], [Effect::Blur(_)]));
        track.devices[2].enabled = false;
        assert!(steps_of(&track).is_empty(), "with the plugin off, everything is the compositor's");
        assert!(matches!(look(&track, 0.0, &Heard::default()).effects[..], [Effect::Grade(_), Effect::Key(_), Effect::Blur(_)]));
    }

    fn steps_of(track: &Track) -> Vec<Step> {
        steps(track, 0.0, &Heard::default(), |_| None)
    }
}
