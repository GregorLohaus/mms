//! The Freeze: a moment of the sound held in the air for as long as it is on. **Spectral** holds the
//! moment's spectrum, so a chord hangs there as it was; **Grain** plays a cloud of short pieces of the
//! last seconds. The moment is caught once, when it is switched on, or again at every hit or every
//! note value of the song, one fading over to the next.

use super::Param;
use super::device::{Curve, feel_names};
use super::lfo::DIVISIONS;

pub const MODE: usize = 0;
/// Whether it holds: what automation, a modulator or a MIDI controller switches.
pub const FREEZE: usize = 1;
pub const WHEN: usize = 2;
/// How loud a hit has to be, in dB, of the sidechain if there is one.
pub const THRESHOLD: usize = 3;
pub const DIVISION: usize = 4;
pub const FEEL: usize = 5;
/// How long after the switch, hit or note value the moment is that is caught, in ms; before it
/// under 0.
pub const CATCH: usize = 6;
pub const FADE_IN: usize = 7;
pub const FADE_OUT: usize = 8;
/// How long a moment takes to fade over to the next, and how much of those before stays under it.
pub const CROSSFADE: usize = 9;
pub const BLUR: usize = 10;
/// How long a stretch of the sound Spectral holds the average of, in ms.
pub const SPAN: usize = 11;
/// How far each partial, or grain, wanders in pitch (a partial in level too).
pub const DRIFT: usize = 12;
/// How far back from the moment caught grains are taken, in ms, and how far either side of there.
pub const POSITION: usize = 13;
pub const SIZE: usize = 14;
pub const DENSITY: usize = 15;
pub const SPRAY: usize = 16;
/// How many of the grains are played backwards.
pub const REVERSE: usize = 17;
/// How far each partial or grain is put to a side of its own.
pub const SPREAD: usize = 18;
pub const PITCH: usize = 19;
pub const LOW_CUT: usize = 20;
pub const HIGH_CUT: usize = 21;
/// How many dB the highs are turned up and the lows down, about `TILTS_AT`.
pub const TILT: usize = 22;
/// How wide what is held is between the sides: in the middle at none, as it was at 100%.
pub const WIDTH: usize = 23;
pub const LEVEL: usize = 24;
/// Whether what comes in is heard while a moment is held.
pub const INPUT: usize = 25;
pub const MIX: usize = 26;

pub const MODES: [&str; 2] = ["Spectral", "Grain"];
pub const SPECTRAL: usize = 0;
pub const GRAIN: usize = 1;
pub const WHENS: [&str; 3] = ["Once", "On Hits", "In Time"];
pub const ONCE: usize = 0;
pub const HITS: usize = 1;
pub const TIME: usize = 2;
pub const INPUTS: [&str; 2] = ["Replaced", "Passes"];
pub const PASSES: usize = 1;

/// How much of the sound before the moment grains can be taken from, in seconds: as far back as the
/// Position goes and the Spray past it.
pub const REACH: f64 = 4.0;
/// Where the Tilt turns about, in Hz.
pub const TILTS_AT: f64 = 1000.0;

pub fn params() -> Vec<Param> {
    vec![
        Param::choice("Mode", &MODES, SPECTRAL),
        Param::choice("Freeze", &["Off", "On"], 0),
        Param::choice("When", &WHENS, ONCE),
        Param::new("Threshold", -60.0, 0.0, -30.0, "dB"),
        Param::choice("Division", &DIVISIONS, 4),
        Param::choice("Feel", &feel_names(), 0),
        Param::new("Catch", -500.0, 500.0, 100.0, "ms"),
        Param::with_curve("Fade In", 0.0, 10000.0, 60.0, "ms", Curve::Square),
        Param::with_curve("Fade Out", 0.0, 10000.0, 600.0, "ms", Curve::Square),
        Param::with_curve("Crossfade", 0.0, 5000.0, 150.0, "ms", Curve::Square),
        Param::new("Blur", 0.0, 100.0, 0.0, "%"),
        Param::new("Span", 0.0, 500.0, 60.0, "ms"),
        Param::new("Drift", 0.0, 100.0, 30.0, "%"),
        Param::with_curve("Position", 0.0, 3000.0, 150.0, "ms", Curve::Square),
        Param::with_curve("Size", 10.0, 500.0, 200.0, "ms", Curve::Square),
        Param::with_curve("Density", 1.0, 100.0, 30.0, "/s", Curve::Square),
        Param::with_curve("Spray", 0.0, 1000.0, 120.0, "ms", Curve::Square),
        Param::new("Reverse", 0.0, 100.0, 0.0, "%"),
        Param::new("Spread", 0.0, 100.0, 30.0, "%"),
        Param::new("Pitch", -24.0, 24.0, 0.0, "st"),
        Param::with_curve("Low Cut", 20.0, 2000.0, 20.0, "Hz", Curve::Log),
        Param::with_curve("High Cut", 500.0, 20000.0, 20000.0, "Hz", Curve::Log),
        Param::new("Tilt", -12.0, 12.0, 0.0, "dB"),
        Param::new("Width", 0.0, 200.0, 100.0, "%"),
        Param::new("Level", -24.0, 12.0, 0.0, "dB"),
        Param::choice("Input", &INPUTS, 0),
        Param::new("Mix", 0.0, 100.0, 100.0, "%"),
    ]
}
