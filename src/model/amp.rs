//! The Amp: a guitar's or a bass's amplifier, its loudspeakers and the microphone in front of them.
//! Each of the three can be switched off, so it is an amplifier alone, or a cabinet.

use super::Param;
use super::device::Curve;

/// Which amplifier.
pub const AMP: usize = 0;
/// The knobs, from 0 to 10 as an amplifier's are.
pub const GAIN: usize = 1;
/// How much of the highs goes round the Gain, the more the lower that is.
pub const BRIGHT: usize = 2;
pub const BASS: usize = 3;
pub const MIDDLE: usize = 4;
pub const TREBLE: usize = 5;
/// How much of the highs, and of the lows, the power amp's feedback leaves out, so they come out louder
/// and looser.
pub const PRESENCE: usize = 6;
pub const DEPTH: usize = 7;
/// How hard the power amp is driven.
pub const MASTER: usize = 8;
/// How far the power amp draws its supply down.
pub const SAG: usize = 9;
/// Whether each part is there.
pub const PREAMP: usize = 10;
pub const POWER: usize = 11;
pub const CABINET: usize = 12;
pub const SPEAKER: usize = 13;
pub const MICROPHONE: usize = 14;
/// Where the microphone is: from the cone's middle to its edge, how far off, and how far turned away.
pub const POSITION: usize = 15;
pub const DISTANCE: usize = 16;
pub const ANGLE: usize = 17;
/// Under what the sound is shut out before it gets to the amplifier (at its least, never).
pub const GATE: usize = 18;
/// What of a stereo sound is played: both sides, each through an amplifier of its own, or one.
pub const INPUT: usize = 19;
pub const MAKEUP_MODE: usize = 20;
pub const OUTPUT: usize = 21;
pub const MIX: usize = 22;

pub const AMPS: [&str; 6] = ["Clean", "Edge", "Crunch", "Lead", "High Gain", "Bass"];
pub const CLEAN: usize = 0;
pub const EDGE: usize = 1;
pub const CRUNCH: usize = 2;
pub const LEAD: usize = 3;
pub const HIGH_GAIN: usize = 4;
pub const BASS_AMP: usize = 5;

/// The loudspeakers there are, and the last: an impulse response of the user's own.
pub const SPEAKERS: [&str; 9] = ["1x12 Open", "2x12 Open", "2x12 Closed", "4x12 Vintage", "4x12 Modern", "8x10 Bass", "1x15 Bass", "Radio", "Loaded"];
pub const LOADED: usize = 8;
pub const MICROPHONES: [&str; 3] = ["Dynamic", "Ribbon", "Condenser"];
pub const INPUTS: [&str; 4] = ["Stereo", "Mono", "Left", "Right"];
pub const STEREO: usize = 0;
pub const MONO: usize = 1;
pub const LEFT: usize = 2;
pub const NO_GATE: f64 = -90.0;
/// How far a microphone is turned away at the most, in degrees, and how far off it gets, in centimetres.
pub const MOST_ANGLE: f64 = 60.0;
pub const MOST_DISTANCE: f64 = 100.0;

pub(super) fn params() -> Vec<Param> {
    let knob = |name: &str, default: f32| Param::new(name, 0.0, 10.0, default, "");
    vec![
        Param::choice("Amp", &AMPS, EDGE),
        knob("Gain", 5.0),
        knob("Bright", 4.0),
        knob("Bass", 5.0),
        knob("Middle", 5.0),
        knob("Treble", 5.0),
        knob("Presence", 4.0),
        knob("Depth", 4.0),
        knob("Master", 5.0),
        knob("Sag", 4.0),
        Param::choice("Preamp", &["Off", "On"], 1),
        Param::choice("Power Amp", &["Off", "On"], 1),
        Param::choice("Cabinet", &["Off", "On"], 1),
        Param::choice("Speaker", &SPEAKERS, 1),
        Param::choice("Microphone", &MICROPHONES, 0),
        Param::new("Position", 0.0, 100.0, 35.0, "%"),
        Param::with_curve("Distance", 0.0, MOST_DISTANCE as f32, 3.0, "cm", Curve::Square),
        Param::new("Angle", 0.0, MOST_ANGLE as f32, 0.0, "°"),
        Param::new("Gate", NO_GATE as f32, -20.0, NO_GATE as f32, "dB"),
        Param::choice("Input", &INPUTS, STEREO),
        Param::choice("Makeup Mode", &super::makeup::MODES, super::makeup::AUTO),
        Param::new("Output", -24.0, 12.0, 0.0, "dB"),
        Param::new("Mix", 0.0, 100.0, 100.0, "%"),
    ]
}
