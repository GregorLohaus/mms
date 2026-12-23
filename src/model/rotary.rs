//! The rotary speaker's parameters: a horn for the highs and a drum for the lows, turning each at its
//! own pace in one cabinet, before two microphones. The Rotary has them, and the Organ has them after
//! its own (`audio::rotary` is what sounds).

use super::Param;
use super::device::Curve;

/// The cabinet's own, counted from where a device's list has them (`BASE` for the Rotary).
pub const SPEED: usize = 0;
/// How fast the horn turns at Slow and at Fast; the drum follows at its share of it.
pub const SLOW: usize = 1;
pub const FAST: usize = 2;
/// How long the rotors take to change speed, against how long a real cabinet's do.
pub const RUN_UP: usize = 3;
pub const BALANCE: usize = 4;
pub const CROSSOVER: usize = 5;
/// How far the microphones stand from the cabinet, and how far apart they are round it.
pub const DISTANCE: usize = 6;
pub const SPREAD: usize = 7;
/// How high the horn reaches.
pub const TONE: usize = 8;
pub const COUNT: usize = 9;

/// The Rotary's own, after the cabinet's.
pub const BASE: usize = 0;
pub const DRIVE: usize = COUNT;
pub const MIX: usize = COUNT + 1;
pub const OUTPUT: usize = COUNT + 2;

pub const SPEEDS: [&str; 3] = ["Stop", "Slow", "Fast"];
pub const STOP: usize = 0;
pub const CHORALE: usize = 1;
pub const TREMOLO: usize = 2;

/// The drum's speed against the horn's at Slow and at Fast: 40 and 342 turns a minute to the horn's 48
/// and 400.
pub const DRUM: [f64; 2] = [40.0 / 48.0, 342.0 / 400.0];

/// How far from its axis the horn's mouth is and the drum's, how far the cabinet's side is from it, in
/// metres.
pub const HORN_RADIUS: f64 = 0.19;
pub const DRUM_RADIUS: f64 = 0.09;
pub const CABINET: f64 = 0.27;

/// How many turns a second the horn and the drum are to make at the switch's `speed`.
pub fn rates(speed: usize, slow: f64, fast: f64) -> [f64; 2] {
    match speed {
        STOP => [0.0; 2],
        CHORALE => [slow, slow * DRUM[0]],
        _ => [fast, fast * DRUM[1]],
    }
}

/// The cabinet's parameters, its switch at `speed`.
pub fn cabinet(speed: usize) -> Vec<Param> {
    vec![
        Param::choice("Speed", &SPEEDS, speed),
        Param::with_curve("Slow Rate", 0.2, 3.0, 0.8, "Hz", Curve::Log),
        Param::with_curve("Fast Rate", 3.0, 12.0, 6.67, "Hz", Curve::Log),
        Param::new("Run-up", 0.0, 300.0, 100.0, "%"),
        Param::new("Horn and Drum", -100.0, 100.0, 0.0, "%"),
        Param::with_curve("Crossover", 200.0, 3000.0, 800.0, "Hz", Curve::Log),
        Param::with_curve("Mic Distance", 5.0, 300.0, 30.0, "cm", Curve::Log),
        Param::new("Mic Spread", 0.0, 180.0, 120.0, "°"),
        Param::with_curve("Horn Tone", 2000.0, 20000.0, 9000.0, "Hz", Curve::Log),
    ]
}

pub fn params() -> Vec<Param> {
    let mut params = cabinet(TREMOLO);
    params.extend([
        Param::new("Drive", 0.0, 36.0, 6.0, "dB"),
        Param::new("Mix", 0.0, 100.0, 100.0, "%"),
        Param::new("Output", -24.0, 12.0, 0.0, "dB"),
    ]);
    params
}
