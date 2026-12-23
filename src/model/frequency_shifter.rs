//! The Frequency Shifter: every partial moved by the same number of Hz, up or down (Shift), or
//! ring modulation by a carrier at that frequency (Ring).

use super::Param;
use super::device::{Curve, feel_names, note_value_names};
use super::lfo::{DIVISIONS, Wave, labels};

pub const MODE: usize = 0;
pub const SHIFT: usize = 1;
/// Shifting: how much is heard of the sound moved the other way too, at full both alike.
pub const OTHER: usize = 2;
/// Ring: what the sound is multiplied by, and how much louder the key is made for it.
pub const CARRIER: usize = 3;
pub const KEY_GAIN: usize = 4;
/// How far the Shift follows the track's notes, from where it is set at `ROOT`.
pub const KEY_TRACK: usize = 5;
/// How much further up the right is moved than the Shift, and the left down.
pub const SPREAD: usize = 6;
pub const LFO_SHAPE: usize = 7;
pub const LFO_RATE: usize = 8;
pub const LFO_SYNC: usize = 9;
pub const LFO_DIVISION: usize = 10;
pub const LFO_FEEL: usize = 11;
pub const LFO_DEPTH: usize = 12;
/// How far round its wave the right's is from the left's, in degrees.
pub const LFO_PHASE: usize = 13;
pub const FEEDBACK: usize = 14;
/// How long what comes out takes to go in again, to be moved once more.
pub const TIME: usize = 15;
pub const SYNC: usize = 16;
pub const DIVISION: usize = 17;
pub const FEEL: usize = 18;
pub const LOW_CUT: usize = 19;
pub const HIGH_CUT: usize = 20;
pub const MIX: usize = 21;
pub const MODES: [&str; 2] = ["Shift", "Ring"];
pub const RING: usize = 1;
pub const CARRIERS: [&str; 4] = ["Sine", "Triangle", "Square", "Key"];
pub const KEY: usize = 3;
pub const WAVES: [Wave; 7] = [Wave::Sine, Wave::Triangle, Wave::Square, Wave::Saw, Wave::Ramp, Wave::Random, Wave::Wander];
pub const SHAPES: [&str; 7] = labels(WAVES);
pub const ROOT: u8 = 60;
/// The furthest anything is moved, in Hz, however the notes and the LFO add up.
pub const FURTHEST: f64 = 20000.0;

/// Moved up slowly and mixed with itself: notches that rise without end.
pub fn params() -> Vec<Param> {
    vec![
        Param::choice("Mode", &MODES, 0),
        Param::with_curve("Shift", -5000.0, 5000.0, 0.3, "Hz", Curve::Fine),
        Param::new("Other Sideband", 0.0, 100.0, 0.0, "%"),
        Param::choice("Carrier", &CARRIERS, 0),
        Param::new("Key Gain", -12.0, 36.0, 12.0, "dB"),
        Param::new("Key Track", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Spread", 0.0, 1000.0, 0.0, "Hz", Curve::Fine),
        Param::choice("LFO Shape", &SHAPES, 0),
        Param::with_curve("LFO Rate", 0.01, 20.0, 0.2, "Hz", Curve::Log),
        Param::choice("LFO Sync", &["Off", "On"], 0),
        Param::choice("LFO Division", &DIVISIONS, 3),
        Param::choice("LFO Feel", &feel_names(), 0),
        Param::with_curve("LFO Depth", 0.0, 2000.0, 0.0, "Hz", Curve::Fine),
        Param::new("LFO Phase", 0.0, 180.0, 0.0, "°"),
        Param::new("Feedback", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Delay", 2.0, 1000.0, 20.0, "ms", Curve::Log),
        Param::choice("Delay Sync", &["Off", "On"], 0),
        Param::choice("Delay Division", &note_value_names(), 4),
        Param::choice("Delay Feel", &feel_names(), 0),
        Param::with_curve("Low Cut", 20.0, 2000.0, 20.0, "Hz", Curve::Log),
        Param::with_curve("High Cut", 1000.0, 20000.0, 20000.0, "Hz", Curve::Log),
        Param::new("Mix", 0.0, 100.0, 50.0, "%"),
    ]
}

/// The note value a round of the feedback takes with Sync on, in beats; none with it off.
pub fn beats(params: &[f32]) -> Option<f64> {
    let p = |i: usize, fallback: f32| params.get(i).copied().unwrap_or(fallback);
    (p(SYNC, 0.0) >= 0.5).then(|| super::note_value(p(DIVISION, 4.0), p(FEEL, 0.0)))
}

/// How far each side is moved, in Hz, with the Shift at `shift` (as the notes have it), the sides
/// `spread` from it and the LFO, `depth` Hz deep, at `waves`.
pub fn sides(shift: f64, spread: f64, depth: f64, waves: [f64; 2]) -> [f64; 2] {
    [shift - spread + depth * waves[0], shift + spread + depth * waves[1]].map(|hz| hz.clamp(-FURTHEST, FURTHEST))
}
