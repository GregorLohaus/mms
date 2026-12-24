//! The Velocity's parameters (see `audio::velocity`). Velocities are in the steps of a MIDI one, 1 to
//! 127.

use super::device::Curve::Steps;
use super::{Param, pattern::note_name};

/// Whether the curve sets how hard a note plays, or one velocity for them all.
pub const MODE: usize = 0;
/// What comes in at In Low goes out at Out Low, at In High at Out High. Either pair may be the other
/// way round.
pub const IN_LOW: usize = 1;
pub const IN_HIGH: usize = 2;
/// What becomes of a note softer or harder than those.
pub const OUTSIDE: usize = 3;
pub const OUT_LOW: usize = 4;
pub const OUT_HIGH: usize = 5;
/// How the curve runs between them: harder or softer all through, and to both ends or to the middle.
pub const DRIVE: usize = 6;
pub const COMPAND: usize = 7;
/// The one velocity.
pub const VELOCITY: usize = 8;
/// How much harder or softer a note plays at the most, drawn from where it is in the song.
pub const RANDOM: usize = 9;
/// How much harder a key plays for each octave it is over the centre, and softer under it.
pub const KEY_TILT: usize = 10;
pub const KEY_CENTER: usize = 11;
pub const AMOUNT: usize = 12;

pub const MODES: [&str; 2] = ["Curve", "Fixed"];
pub const FIXED: usize = 1;
pub const OUTSIDES: [&str; 2] = ["Clamp", "Drop"];
pub const DROP: usize = 1;

/// The hardest velocity there is; the softest is 1.
pub const HARDEST: f32 = 127.0;

pub fn params() -> Vec<Param> {
    let velocity = |name: &str, default: f32| Param::with_curve(name, 1.0, HARDEST, default, "", Steps);
    vec![
        Param::choice("Mode", &MODES, 0),
        velocity("In Low", 1.0),
        velocity("In High", HARDEST),
        Param::choice("Outside", &OUTSIDES, 0),
        velocity("Out Low", 1.0),
        velocity("Out High", HARDEST),
        Param::new("Drive", -100.0, 100.0, 0.0, "%"),
        Param::new("Compand", -100.0, 100.0, 0.0, "%"),
        velocity("Velocity", 100.0),
        Param::with_curve("Random", 0.0, 64.0, 0.0, "", Steps),
        Param::new("Key Tilt", -24.0, 24.0, 0.0, "/oct"),
        Param::choice("Key Center", &(0..128).map(note_name).collect::<Vec<_>>(), 60),
        Param::new("Amount", 0.0, 100.0, 100.0, "%"),
    ]
}
