//! The Visualizer: a sound drawn over a track's picture, in its place, or as a picture of its own.
//! Its parameters.

use super::Device;
use super::device::{Curve, Param};

pub const MODE: usize = 0;
pub const LAYOUT: usize = 1;
pub const STYLE: usize = 2;
pub const FIGURE: usize = 3;
pub const BAND: usize = 4;
pub const MIRROR: usize = 5;
pub const PICTURE: usize = 6;
pub const X: usize = 7;
pub const Y: usize = 8;
pub const WIDTH: usize = 9;
pub const HEIGHT: usize = 10;
pub const ROTATION: usize = 11;
pub const THICKNESS: usize = 12;
pub const CORNER: usize = 13;
pub const INNER: usize = 14;
pub const BARS: usize = 15;
pub const TIME: usize = 16;
pub const HISTORY: usize = 17;
pub const LOW: usize = 18;
pub const HIGH: usize = 19;
pub const GAIN: usize = 20;
pub const RANGE: usize = 21;
pub const SMOOTH: usize = 22;
pub const PEAKS: usize = 23;
pub const FILL: usize = 24;
pub const TRAIL: usize = 25;
pub const DRIFT: usize = 26;
pub const DEPTH: usize = 27;
pub const RINGS: usize = 28;
pub const DENSITY: usize = 29;
pub const GRAVITY: usize = 30;
pub const GLOW: usize = 31;
pub const GLOW_SIZE: usize = 32;
pub const COLOR_BY: usize = 33;
pub const OPACITY: usize = 34;
/// The three colours it goes through, each its red, green and blue.
pub const COLORS: [usize; 3] = [35, 38, 41];

pub const MODES: [&str; 7] = ["Waveform", "Spectrum", "Scope", "Terrain", "Spectrogram", "Sparks", "Pulse"];
pub const WAVEFORM: usize = 0;
pub const SPECTRUM: usize = 1;
pub const SCOPE: usize = 2;
pub const TERRAIN: usize = 3;
pub const SPECTROGRAM: usize = 4;
pub const SPARKS: usize = 5;
pub const PULSE: usize = 6;

/// Along a line, or round a circle.
pub const LAYOUTS: [&str; 2] = ["Straight", "Round"];
pub const ROUND: usize = 1;

/// How a spectrum is drawn.
pub const STYLES: [&str; 3] = ["Bars", "Blocks", "Line"];
pub const BLOCKS: usize = 1;
pub const LINE: usize = 2;

/// What a scope draws: the left side against the right, or the left against the right a moment
/// before, which opens a sound that is the same on both into loops.
pub const FIGURES: [&str; 2] = ["Stereo", "Loops"];
pub const LOOPS: usize = 1;

/// What a pulse and sparks listen to.
pub const BANDS: [&str; 4] = ["All", "Low", "Mid", "High"];

pub const MIRRORS: [&str; 4] = ["Off", "Up and Down", "Sides", "Both"];
pub const UP_AND_DOWN: usize = 1;
pub const SIDES: usize = 2;
pub const BOTH: usize = 3;

/// What is done with the picture that comes in: drawn over, or left out.
pub const PICTURES: [&str; 2] = ["Keep", "Hide"];
pub const HIDE: usize = 1;

/// What its colours go by: how loud it is there, or where it is (its pitch, or how far along).
pub const COLORED_BY: [&str; 2] = ["Level", "Place"];
pub const PLACE: usize = 1;

/// The most bars a spectrum has.
pub const MOST_BARS: usize = 128;

/// Smoothing at its most lets what was loud fall from the top to the bottom in this many seconds.
const SLOWEST: f64 = 2.0;

/// How long a `smooth` of 0 to 100 lets what was loud take to fall all the way, in seconds: most of
/// the knob for the short ones.
pub fn fall(smooth: f32) -> f64 {
    (smooth as f64 / 100.0).powi(2) * SLOWEST
}

/// How long a held peak takes to fall all the way once it is let go, in seconds.
pub const PEAK_FALL: f64 = 1.0;

/// Whether a Visualizer whose choices are `of` draws by `param`.
pub fn used(of: impl Fn(usize) -> usize, param: usize) -> bool {
    let mode = of(MODE);
    let line = mode == WAVEFORM || mode == SPECTRUM && of(STYLE) == LINE;
    let bars = mode == SPECTRUM && !line;
    match param {
        LAYOUT => matches!(mode, WAVEFORM | SPECTRUM | SPECTROGRAM | SPARKS),
        STYLE => mode == SPECTRUM,
        FIGURE => mode == SCOPE,
        BAND => matches!(mode, SPARKS | PULSE),
        MIRROR => matches!(mode, WAVEFORM | SPECTRUM | TERRAIN | SPECTROGRAM),
        // A disc looks the same turned.
        ROTATION => mode != PULSE,
        THICKNESS => mode != SPECTROGRAM,
        CORNER | BARS | PEAKS => bars,
        INNER => matches!(mode, WAVEFORM | SPECTRUM | SPECTROGRAM) && of(LAYOUT) == ROUND,
        TIME => matches!(mode, WAVEFORM | SCOPE),
        HISTORY => matches!(mode, TERRAIN | SPECTROGRAM | SPARKS | PULSE),
        LOW | HIGH => matches!(mode, SPECTRUM | TERRAIN | SPECTROGRAM),
        RANGE => !matches!(mode, WAVEFORM | SCOPE),
        SMOOTH => mode != SPARKS,
        FILL => line || matches!(mode, TERRAIN | PULSE),
        TRAIL | DRIFT => line,
        DEPTH => mode == TERRAIN,
        RINGS => mode == PULSE,
        DENSITY | GRAVITY => mode == SPARKS,
        _ => true,
    }
}

/// How much of its sound before now the Visualizer `d` draws, in seconds.
pub fn looks_back(d: &Device) -> f64 {
    let value = |index: usize| if used(|i| d.choice(i), index) { d.params[index].denormalize(d.params[index].value) as f64 } else { 0.0 };
    value(HISTORY).max(value(TRAIL)) + fall(value(SMOOTH) as f32) + if value(PEAKS) > 0.0 { value(PEAKS) + PEAK_FALL } else { 0.0 } + 0.2
}

pub(super) fn params() -> Vec<Param> {
    let percent = |name: &str, default: f32| Param::new(name, 0.0, 100.0, default, "%");
    let mut params = vec![
        Param::choice("Mode", &MODES, SPECTRUM),
        Param::choice("Layout", &LAYOUTS, 0),
        Param::choice("Style", &STYLES, 0),
        Param::choice("Figure", &FIGURES, 0),
        Param::choice("Band", &BANDS, 0),
        Param::choice("Mirror", &MIRRORS, 0),
        Param::choice("Picture", &PICTURES, 0),
        Param::new("X", -100.0, 100.0, 0.0, "%"),
        Param::new("Y", -100.0, 100.0, 0.0, "%"),
        Param::new("Width", 1.0, 200.0, 80.0, "%"),
        Param::new("Height", 1.0, 200.0, 50.0, "%"),
        Param::new("Rotation", -180.0, 180.0, 0.0, "°"),
        Param::new("Thickness", 1.0, 100.0, 50.0, "%"),
        percent("Corner", 30.0),
        Param::new("Inner", 0.0, 95.0, 50.0, "%"),
        Param::with_curve("Bars", 4.0, MOST_BARS as f32, 48.0, "", Curve::Steps),
        Param::with_curve("Time", 5.0, 200.0, 30.0, "ms", Curve::Log),
        Param::with_curve("History", 0.25, 4.0, 2.0, "s", Curve::Log),
        Param::with_curve("Low", 20.0, 20000.0, 40.0, "Hz", Curve::Log),
        Param::with_curve("High", 20.0, 20000.0, 16000.0, "Hz", Curve::Log),
        Param::new("Gain", -24.0, 36.0, 0.0, "dB"),
        Param::new("Range", 12.0, 84.0, 48.0, "dB"),
        percent("Smooth", 40.0),
        Param::new("Peaks", 0.0, 2.0, 0.0, "s"),
        percent("Fill", 25.0),
        Param::new("Trail", 0.0, 1.0, 0.0, "s"),
        Param::new("Drift", -100.0, 100.0, 0.0, "%"),
        percent("Depth", 50.0),
        percent("Rings", 50.0),
        percent("Density", 50.0),
        Param::new("Gravity", -100.0, 100.0, 0.0, "%"),
        percent("Glow", 25.0),
        Param::with_curve("Glow Size", 4.0, 300.0, 60.0, "px", Curve::Log),
        Param::choice("Color By", &COLORED_BY, 0),
        percent("Opacity", 100.0),
    ];
    for (name, color) in [("First", [64.0, 196.0, 255.0]), ("Second", [150.0, 110.0, 255.0]), ("Third", [255.0, 92.0, 168.0])] {
        for (part, value) in ["Red", "Green", "Blue"].iter().zip(color) {
            params.push(Param::with_curve(&format!("{name} {part}"), 0.0, 255.0, value, "", Curve::Steps));
        }
    }
    params
}
