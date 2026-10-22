use super::{Grade, Transform};
use crate::model::{ParamTarget, Track};

/// What a track's Transform, Color and Blur devices do to its picture at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub transform: Transform,
    pub grade: Grade,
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
    let v = track.automated_value(ParamTarget::Device { device: d.id, param: index }, beat).unwrap_or(p.value);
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
        opacity: (value("Transform", "Opacity", 100.0) / 100.0).clamp(0.0, 1.0),
    }
}
