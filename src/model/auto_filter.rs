//! The Auto Filter: any of the filters there are (`filter::KINDS`) on a sound, its cutoff moved by an
//! LFO and by how loud the sound, or a key, is. Both move it by so many octaves from where the
//! Cutoff has it, so a sweep is as far to the ear wherever it starts.

use super::Param;
use super::device::{Curve, feel_names};
use super::filter;
use super::lfo::{DIVISIONS, Wave, labels};

pub const FILTER: usize = 0;
pub const CUTOFF: usize = 1;
pub const RESONANCE: usize = 2;
/// How hard the sound is pushed into saturation before the filter.
pub const DRIVE: usize = 3;
/// How far the LFO moves the cutoff either way, in octaves, and its wave.
pub const LFO_DEPTH: usize = 4;
pub const LFO_WAVE: usize = 5;
/// Its rate as a note value of the song's tempo (with a feel) instead of in Hz.
pub const LFO_SYNC: usize = 6;
pub const LFO_RATE: usize = 7;
pub const LFO_DIVISION: usize = 8;
pub const LFO_FEEL: usize = 9;
/// Where in its turn it starts, and how far round it the right side is from the left, in degrees.
pub const LFO_PHASE: usize = 10;
pub const LFO_STEREO: usize = 11;
/// How far the envelope follower moves the cutoff at its loudest, up or down, in octaves; how much
/// what it hears is turned up for it; and how fast it follows that up and down.
pub const ENV_AMOUNT: usize = 12;
pub const ENV_SENSITIVITY: usize = 13;
pub const ENV_ATTACK: usize = 14;
pub const ENV_RELEASE: usize = 15;
pub const MIX: usize = 16;
pub const OUTPUT: usize = 17;

pub const WAVES: [Wave; 7] = [Wave::Sine, Wave::Triangle, Wave::Square, Wave::Saw, Wave::Ramp, Wave::Random, Wave::Wander];
pub const WAVE_NAMES: [&str; 7] = labels(WAVES);

/// The wave chosen by `LFO_WAVE`.
pub fn wave(choice: f64) -> Wave {
    WAVES[(choice.round().max(0.0) as usize).min(WAVES.len() - 1)]
}

/// The lowest and the highest the cutoff goes, however far it is moved, in Hz.
const LOWEST: f64 = 20.0;
const HIGHEST: f64 = 20000.0;

/// The cutoff moved by so many octaves.
pub fn moved(cutoff: f64, octaves: f64) -> f64 {
    (cutoff * 2f64.powf(octaves)).clamp(LOWEST, HIGHEST)
}

pub(super) fn params() -> Vec<Param> {
    vec![
        Param::choice("Filter", &filter::KINDS, filter::STEEP + filter::LOW_PASS),
        Param::with_curve("Cutoff", LOWEST as f32, HIGHEST as f32, 700.0, "Hz", Curve::Log),
        Param::new("Resonance", 0.0, 100.0, 35.0, "%"),
        Param::new("Drive", 0.0, 100.0, 0.0, "%"),
        Param::new("LFO Depth", 0.0, 5.0, 1.5, "oct"),
        Param::choice("LFO Wave", &WAVE_NAMES, 0),
        Param::choice("LFO Sync", &["Off", "On"], 1),
        Param::with_curve("LFO Rate", 0.02, 30.0, 0.5, "Hz", Curve::Log),
        Param::choice("LFO Division", &DIVISIONS, 4),
        Param::choice("LFO Feel", &feel_names(), 0),
        Param::new("LFO Phase", 0.0, 360.0, 0.0, "°"),
        Param::new("LFO Stereo", 0.0, 180.0, 0.0, "°"),
        Param::new("Env Amount", -6.0, 6.0, 0.0, "oct"),
        Param::new("Env Sensitivity", 0.0, 36.0, 6.0, "dB"),
        Param::with_curve("Env Attack", 0.1, 500.0, 5.0, "ms", Curve::Log),
        Param::with_curve("Env Release", 5.0, 2000.0, 150.0, "ms", Curve::Log),
        Param::new("Mix", 0.0, 100.0, 100.0, "%"),
        Param::new("Output", -24.0, 12.0, 0.0, "dB"),
    ]
}
