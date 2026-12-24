//! The Displace: what moves the picture's pixels about, how far, and what shows where they came from.

use super::device::Curve;
use super::{Param, lfo};

pub const SOURCE: usize = 0;
pub const SOURCES: [&str; 5] = ["Noise", "Waves", "Twist", "Blocks", "Track"];
pub const NOISE: usize = 0;
pub const WAVES: usize = 1;
pub const TWISTED: usize = 2;
pub const BLOCKS: usize = 3;
pub const TRACK: usize = 4;
/// How far the picture is moved, right and up, in pixels of a 1080-line picture.
pub const AMOUNT_X: usize = 1;
pub const AMOUNT_Y: usize = 2;
/// How much further red is moved, and how much less blue.
pub const FRINGE: usize = 3;
/// What is past the picture's edges.
pub const EDGES: usize = 4;
pub const EDGE: [&str; 4] = ["Transparent", "Stretch", "Repeat", "Mirror"];
pub const TRANSPARENT: usize = 0;
/// The middle of round waves and of the twist, from the picture's in half pictures.
pub const CENTRE_X: usize = 5;
pub const CENTRE_Y: usize = 6;
/// How large the noise's swirls are, how long a wave is, how high a block.
pub const SIZE: usize = 7;
/// How much finer noise there is on the noise.
pub const DETAIL: usize = 8;
/// How fast the noise changes and the waves run, in patterns and waves per beat.
pub const SPEED: usize = 9;
/// How far the noise passes along the Angle while it changes once, in its Sizes.
pub const DRIFT: usize = 10;
pub const ANGLE: usize = 11;
/// Which noise it is, and which blocks.
pub const PATTERN: usize = 12;
pub const PATTERNS: f32 = 32.0;
pub const FORM: usize = 13;
pub const FORMS: [&str; 2] = ["Straight", "Round"];
pub const ROUND: usize = 1;
/// How far from the middle round waves and the twist reach.
pub const REACH: usize = 14;
pub const TWIST: usize = 15;
pub const BULGE: usize = 16;
pub const CUT: usize = 17;
pub const CUTS: [&str; 3] = ["Rows", "Tiles", "Both"];
/// How many of the blocks are moved at each step.
pub const CHANCE: usize = 18;
pub const DIVISION: usize = 19;
pub const FEEL: usize = 20;
/// How much of a step the blocks stay where they were moved.
pub const HOLD: usize = 21;
pub const MAP: usize = 22;
pub const MAPS: [&str; 3] = ["Brightness", "Colour", "Slope"];
pub const SLOPE: usize = 2;
pub const SOFTEN: usize = 23;

pub fn params() -> Vec<Param> {
    vec![
        Param::choice("Source", &SOURCES, NOISE),
        Param::with_curve("Amount X", -1000.0, 1000.0, 40.0, "px", Curve::Fine),
        Param::with_curve("Amount Y", -1000.0, 1000.0, 40.0, "px", Curve::Fine),
        Param::new("Fringe", 0.0, 100.0, 0.0, "%"),
        Param::choice("Edges", &EDGE, 3),
        Param::new("Centre X", -100.0, 100.0, 0.0, "%"),
        Param::new("Centre Y", -100.0, 100.0, 0.0, "%"),
        Param::with_curve("Size", 20.0, 2000.0, 300.0, "px", Curve::Log),
        Param::new("Detail", 0.0, 100.0, 40.0, "%"),
        Param::with_curve("Speed", -8.0, 8.0, 0.25, "/beat", Curve::Fine),
        Param::new("Drift", 0.0, 400.0, 0.0, "%"),
        Param::new("Angle", -180.0, 180.0, 0.0, "°"),
        Param::with_curve("Pattern", 1.0, PATTERNS, 1.0, "", Curve::Steps),
        Param::choice("Form", &FORMS, 0),
        Param::with_curve("Reach", 50.0, 3000.0, 600.0, "px", Curve::Log),
        Param::new("Twist", -720.0, 720.0, 90.0, "°"),
        Param::new("Bulge", -100.0, 100.0, 0.0, "%"),
        Param::choice("Cut", &CUTS, 2),
        Param::new("Chance", 0.0, 100.0, 40.0, "%"),
        Param::choice("Division", &lfo::DIVISIONS, 6),
        Param::choice("Feel", &super::division::Feel::ALL.map(|f| f.label()), 0),
        Param::new("Hold", 0.0, 100.0, 100.0, "%"),
        Param::choice("Map", &MAPS, 0),
        Param::with_curve("Soften", 0.0, 200.0, 10.0, "px", Curve::Square),
    ]
}

/// Whether a parameter does anything with this source, its waves in this form.
pub fn in_use(source: usize, form: usize, param: usize) -> bool {
    match param {
        SOURCE | FRINGE | EDGES => true,
        AMOUNT_X | AMOUNT_Y => source != TWISTED,
        CENTRE_X | CENTRE_Y | REACH => source == TWISTED || source == WAVES && form == ROUND,
        SIZE => matches!(source, NOISE | WAVES | BLOCKS),
        SPEED => matches!(source, NOISE | WAVES),
        ANGLE => source == NOISE || source == WAVES && form != ROUND,
        DETAIL | DRIFT => source == NOISE,
        PATTERN => matches!(source, NOISE | BLOCKS),
        FORM => source == WAVES,
        TWIST | BULGE => source == TWISTED,
        CUT | CHANCE | DIVISION | FEEL | HOLD => source == BLOCKS,
        MAP | SOFTEN => source == TRACK,
        _ => false,
    }
}
