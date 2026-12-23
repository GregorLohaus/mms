//! The Humanize's parameters (see `audio::humanize`).

use super::Param;
use super::device::Curve;

/// How far off a note comes at the most, early or late.
pub const TIMING: usize = 0;
/// Where all of them lie: before the beat, below 0, or behind it.
pub const LEAN: usize = 1;
/// How much of what timing and velocity do wanders from note to note, rather than being each note's
/// own.
pub const DRIFT: usize = 2;
pub const VELOCITY: usize = 3;
pub const LENGTH: usize = 4;
/// How often a note jumps an octave, and how often a step of the scale.
pub const OCTAVES: usize = 5;
pub const STEPS: usize = 6;
pub const DIRECTION: usize = 7;
/// How likely a note plays at all, and how much less so the softer it is (below 0: the harder).
pub const CHANCE: usize = 8;
pub const BY_VELOCITY: usize = 9;
/// Whether a chord's notes play and jump each by a chance of its own, or as one.
pub const CHORDS: usize = 10;
/// Whether each pass of the song's loop is as the first, or goes on as the song would.
pub const PASSES: usize = 11;
pub const SEED: usize = 12;

pub const DIRECTIONS: [&str; 3] = ["Either", "Up", "Down"];
pub const UP: usize = 1;
pub const DOWN: usize = 2;

pub const CHORD_CHOICES: [&str; 2] = ["Each Note", "As One"];
pub const AS_ONE: usize = 1;

pub const PASS_CHOICES: [&str; 2] = ["Alike", "Each Anew"];
pub const ANEW: usize = 1;

/// The velocity a note has just the Chance to play at, whatever By Velocity does: a new note's.
pub const PLAIN: f64 = 0.8;

pub fn params() -> Vec<Param> {
    vec![
        Param::with_curve("Timing", 0.0, 60.0, 12.0, "ms", Curve::Square),
        Param::new("Lean", -30.0, 30.0, 0.0, "ms"),
        Param::new("Drift", 0.0, 100.0, 60.0, "%"),
        Param::new("Velocity", 0.0, 100.0, 10.0, "%"),
        Param::new("Length", 0.0, 100.0, 0.0, "%"),
        Param::new("Octaves", 0.0, 100.0, 0.0, "%"),
        Param::new("Steps", 0.0, 100.0, 0.0, "%"),
        Param::choice("Direction", &DIRECTIONS, 0),
        Param::new("Chance", 0.0, 100.0, 100.0, "%"),
        Param::new("By Velocity", -100.0, 100.0, 0.0, "%"),
        Param::choice("Chords", &CHORD_CHOICES, 0),
        Param::choice("Passes", &PASS_CHOICES, 0),
        Param::with_curve("Seed", 1.0, 999.0, 1.0, "", Curve::Steps),
    ]
}
