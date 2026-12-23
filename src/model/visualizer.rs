//! The Visualizer: a sound drawn over a track's picture, in its place, or as a picture of its own.
//! Its parameters.

use super::device::{Curve, Param};

pub const MODE: usize = 0;
pub const PICTURE: usize = 1;
pub const X: usize = 2;
pub const Y: usize = 3;
pub const WIDTH: usize = 4;
pub const HEIGHT: usize = 5;
pub const ROTATION: usize = 6;
pub const THICKNESS: usize = 7;
pub const BARS: usize = 8;
pub const MIRROR: usize = 9;
pub const TIME: usize = 10;
pub const LOW: usize = 11;
pub const HIGH: usize = 12;
pub const GAIN: usize = 13;
pub const SMOOTH: usize = 14;
pub const OPACITY: usize = 15;
/// The two colours it goes between, each its red, green and blue.
pub const COLOR: usize = 16;
pub const COLOR_LOUD: usize = 19;

pub const MODES: [&str; 4] = ["Waveform", "Spectrum", "Circle", "Pulse"];
pub const WAVEFORM: usize = 0;
pub const SPECTRUM: usize = 1;
pub const CIRCLE: usize = 2;
pub const PULSE: usize = 3;

/// What is done with the picture that comes in: drawn over, or left out.
pub const PICTURES: [&str; 2] = ["Keep", "Hide"];
pub const HIDE: usize = 1;

/// The most bars a spectrum has.
pub const MOST_BARS: usize = 128;

/// The parameters `mode` draws by, the colours aside.
pub fn used(mode: usize, param: usize) -> bool {
    match param {
        BARS | LOW | HIGH => matches!(mode, SPECTRUM | CIRCLE),
        MIRROR => mode != PULSE,
        TIME => mode == WAVEFORM,
        // A circle is as wide as it is high, by the smaller, and a disc looks the same turned.
        ROTATION => mode != PULSE,
        _ => true,
    }
}

pub(super) fn params() -> Vec<Param> {
    let mut params = vec![
        Param::choice("Mode", &MODES, SPECTRUM),
        Param::choice("Picture", &PICTURES, 0),
        Param::new("X", -100.0, 100.0, 0.0, "%"),
        Param::new("Y", -100.0, 100.0, 0.0, "%"),
        Param::new("Width", 1.0, 200.0, 80.0, "%"),
        Param::new("Height", 1.0, 200.0, 50.0, "%"),
        Param::new("Rotation", -180.0, 180.0, 0.0, "°"),
        Param::new("Thickness", 1.0, 100.0, 50.0, "%"),
        Param::with_curve("Bars", 4.0, MOST_BARS as f32, 48.0, "", Curve::Steps),
        Param::choice("Mirror", &["Off", "On"], 0),
        Param::with_curve("Time", 5.0, 200.0, 30.0, "ms", Curve::Log),
        Param::with_curve("Low", 20.0, 20000.0, 40.0, "Hz", Curve::Log),
        Param::with_curve("High", 20.0, 20000.0, 16000.0, "Hz", Curve::Log),
        Param::new("Gain", -24.0, 36.0, 0.0, "dB"),
        Param::new("Smooth", 0.0, 100.0, 40.0, "%"),
        Param::new("Opacity", 0.0, 100.0, 100.0, "%"),
    ];
    for (name, color) in [("Color", [64.0, 196.0, 255.0]), ("Loud", [255.0, 92.0, 168.0])] {
        for (part, value) in ["Red", "Green", "Blue"].iter().zip(color) {
            params.push(Param::with_curve(&format!("{name} {part}"), 0.0, 255.0, value, "", Curve::Steps));
        }
    }
    params
}
