//! The Organ's parameters, and what its nine drawbars are (`audio::organ` is what sounds).

use super::device::Curve;
use super::{Param, rotary};

pub const BARS: usize = 9;
/// The drawbars, each from 0 (in) to 8 (all the way out), counted from here.
pub const BAR: usize = 0;
pub const CLICK: usize = 9;
pub const LEAKAGE: usize = 10;
pub const PERCUSSION: usize = 11;
pub const PERCUSSION_LEVEL: usize = 12;
pub const PERCUSSION_DECAY: usize = 13;
pub const VIBRATO: usize = 14;
pub const SWELL: usize = 15;
pub const DRIVE: usize = 16;
pub const TONE: usize = 17;
pub const TUNE: usize = 18;
pub const VELOCITY: usize = 19;
pub const SPEAKER: usize = 20;
pub const VOLUME: usize = 21;
/// Where its rotary speaker's own start.
pub const ROTARY: usize = 22;
pub const COUNT: usize = ROTARY + rotary::COUNT;

/// Each drawbar by the length of the pipe it stands for, and how many semitones above the key it
/// sounds.
pub const FEET: [&str; BARS] = ["16'", "5 1/3'", "8'", "4'", "2 2/3'", "2'", "1 3/5'", "1 1/3'", "1'"];
pub const ABOVE: [i32; BARS] = [-12, 7, 0, 12, 19, 24, 28, 31, 36];
/// How far one comes out.
pub const OUT: f32 = 8.0;

pub const PERCUSSIONS: [&str; 3] = ["Off", "Second", "Third"];
pub const PERCUSSION_LEVELS: [&str; 2] = ["Normal", "Soft"];
pub const PERCUSSION_DECAYS: [&str; 2] = ["Fast", "Slow"];
pub const NORMAL: usize = 0;
pub const SOFT: usize = 1;
pub const FAST: usize = 0;
pub const SLOW: usize = 1;
/// The drawbar whose pitch each percussion strikes, and the one it takes the contacts of, which is
/// silent while it is on.
pub const STRUCK: [Option<usize>; 3] = [None, Some(3), Some(4)];
pub const TAKEN: usize = 8;

/// The scanner's settings in the order of its knob, a vibrato and the chorus it makes with the sound
/// itself, each deeper than the last.
pub const VIBRATOS: [&str; 7] = ["Off", "V1", "C1", "V2", "C2", "V3", "C3"];
pub const C3: usize = 6;

pub const SPEAKERS: [&str; 2] = ["Direct", "Rotary"];

/// The drawbars out as far as `bars`, as organists write them: 88 8000 000.
pub fn registration(bars: &[f32; BARS]) -> String {
    let digit = |i: usize| char::from_digit(bars[i].round().clamp(0.0, OUT) as u32, 10).unwrap_or('0');
    (0..BARS).flat_map(|i| [(i == 2 || i == 6).then_some(' '), Some(digit(i))]).flatten().collect()
}

pub fn params() -> Vec<Param> {
    let out = [8.0, 8.0, 8.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    let mut params: Vec<Param> = FEET.iter().zip(out).map(|(feet, out)| Param::new(&format!("Drawbar {feet}"), 0.0, OUT, out, "")).collect();
    params.extend([
        Param::new("Key Click", 0.0, 100.0, 40.0, "%"),
        Param::new("Leakage", 0.0, 100.0, 30.0, "%"),
        Param::choice("Percussion", &PERCUSSIONS, 2),
        Param::choice("Percussion Level", &PERCUSSION_LEVELS, SOFT),
        Param::choice("Percussion Decay", &PERCUSSION_DECAYS, FAST),
        Param::choice("Vibrato", &VIBRATOS, C3),
        Param::new("Swell", 0.0, 100.0, 100.0, "%"),
        Param::new("Drive", 0.0, 36.0, 10.0, "dB"),
        Param::with_curve("Tone", 500.0, 20000.0, 12000.0, "Hz", Curve::Log),
        Param::new("Tune", -100.0, 100.0, 0.0, "ct"),
        Param::new("Velocity", 0.0, 100.0, 0.0, "%"),
        Param::choice("Speaker", &SPEAKERS, 1),
        Param::new("Volume", -24.0, 6.0, 0.0, "dB"),
    ]);
    params.extend(rotary::cabinet(rotary::CHORALE));
    params
}
