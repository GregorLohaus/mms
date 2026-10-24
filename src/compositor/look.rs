use super::{Grade, Key, Transform};
use crate::model::{ParamTarget, Track, key};

/// What a track's Transform, Color, Blur and Chroma Key devices do to its picture at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub transform: Transform,
    pub grade: Grade,
    pub key: Option<Key>,
    pub opacity: f32,
}

fn device_value(track: &Track, device: &str, param: &str, beat: f64, fallback: f32) -> f32 {
    let Some(d) = track.devices.iter().find(|d| d.enabled && d.name == device) else {
        return fallback;
    };
    let Some(index) = d.params.iter().position(|p| p.name == param) else {
        return fallback;
    };
    let p = &d.params[index];
    let v = track.live_value(ParamTarget::Device { device: d.id, param: index }, beat).unwrap_or(p.value);
    p.denormalize(v)
}

pub fn look(track: &Track, beat: f64) -> Look {
    let value = |device, param, fallback| device_value(track, device, param, beat, fallback);
    Look {
        transform: Transform {
            position: [value("Transform", "X", 0.0) / 100.0, value("Transform", "Y", 0.0) / 100.0, value("Transform", "Z", 0.0) / 100.0],
            rotation: [value("Transform", "Rotation X", 0.0).to_radians(), value("Transform", "Rotation Y", 0.0).to_radians(), value("Transform", "Rotation", 0.0).to_radians()],
            scale: value("Transform", "Scale", 100.0) / 100.0,
        },
        grade: Grade {
            brightness: value("Color", "Brightness", 0.0) / 100.0,
            saturation: value("Color", "Saturation", 100.0) / 100.0,
            contrast: value("Color", "Contrast", 0.0) / 100.0,
            hue: value("Color", "Hue", 0.0),
            blur: value("Blur", "Radius", 0.0),
        },
        key: chroma_key(track, beat),
        opacity: (value("Transform", "Opacity", 100.0) / 100.0).clamp(0.0, 1.0),
    }
}

/// The track's Chroma Key, when it has one switched on.
fn chroma_key(track: &Track, beat: f64) -> Option<Key> {
    let d = track.devices.iter().find(|d| d.enabled && d.plugin.is_none() && d.name == "Chroma Key")?;
    let value = |index: usize| {
        let p = &d.params[index];
        p.denormalize(track.live_value(ParamTarget::Device { device: d.id, param: index }, beat).unwrap_or(p.value))
    };
    Some(Key {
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
    })
}
