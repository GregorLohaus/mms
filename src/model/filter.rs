//! The kinds of filter there are, as a device's choice of one lists them; `audio::filter` is their
//! sound, and draws them.

/// Low, band and high, 12 dB an octave and then 24; a four-pole ladder that sings on its own at
/// full resonance; a comb at the cutoff; and vowel formants the cutoff moves through.
pub const KINDS: [&str; 9] = ["Low-pass", "Band-pass", "High-pass", "Low-pass 24", "Band-pass 24", "High-pass 24", "Ladder", "Comb", "Formant"];
pub const LOW_PASS: usize = 0;
pub const BAND_PASS: usize = 1;
pub const HIGH_PASS: usize = 2;
/// The first of the three that cut at 24 dB an octave, in the order of the three at 12.
pub const STEEP: usize = 3;
pub const LADDER: usize = 6;
pub const COMB: usize = 7;
pub const FORMANT: usize = 8;
