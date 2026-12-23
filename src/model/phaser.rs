//! The Phaser: the sound added to a copy of itself that went through a chain of allpass stages.
//! They leave its level alone and turn its phase, by half a turn each from the lows to the highs;
//! where the chain has turned it by an odd number of half turns the two cancel, a notch for every
//! two stages, and where by an even number they add up, a peak between the notches. A slow wave
//! moves the stages' frequencies, and the notches with them, an equal way in pitch.

use std::f64::consts::PI;

use super::Param;
use super::device::{Curve, feel_names};
use super::lfo::{DIVISIONS, Wave, labels};

pub const STAGES: usize = 0;
pub const CHARACTER: usize = 1;
pub const WAVE: usize = 2;
/// The middle of the sweep, which the notches lie around.
pub const CENTRE: usize = 3;
/// How far the sweep goes either way from the Centre, in octaves.
pub const DEPTH: usize = 4;
pub const RATE: usize = 5;
/// What comes out of the chain sent through it again: above 0 the peaks stand out, below it the
/// notches grow narrower.
pub const FEEDBACK: usize = 6;
/// How far round the wave the right side is from the left, at its whole halfway.
pub const SPREAD: usize = 7;
/// How far apart the stages' frequencies are, and so the notches.
pub const STAGE_SPREAD: usize = 8;
/// How much of what comes out went through the chain: at half the notches are whole, at all of it
/// there are none and the pitch wavers.
pub const MIX: usize = 9;
/// The rate as a note value of the song's tempo instead.
pub const SYNC: usize = 10;
pub const DIVISION: usize = 11;
pub const FEEL: usize = 12;

pub const COUNTS: [&str; 6] = ["2", "4", "6", "8", "10", "12"];
/// The most stages there can be.
pub const MOST: usize = 12;
pub const CHARACTERS: [&str; 3] = ["Clean", "Pedal", "Lamp"];
pub const CLEAN: usize = 0;
pub const PEDAL: usize = 1;
pub const LAMP: usize = 2;
pub const WAVES: [Wave; 7] = [Wave::Sine, Wave::Triangle, Wave::Ramp, Wave::Saw, Wave::Square, Wave::Random, Wave::Wander];
pub const SHAPES: [&str; 7] = labels(WAVES);
/// The most of itself the chain is sent, either way.
pub const MOST_FEEDBACK: f64 = 0.95;

/// How far from the Centre a Uni-Vibe's outer notches are, in octaves: where its four stages, with
/// capacitors of 15, 220, 0.47 and 4.7 nF beside one lamp, have turned the sound by one half turn
/// and by three.
const LAMP_OUTER: f64 = 2.86;
/// How much of a turn the Lamp's sweep takes on its way up: a photocell is lit sooner than it goes
/// dark again.
const LAMP_RISE: f64 = 0.36;

pub fn params() -> Vec<Param> {
    vec![
        Param::choice("Stages", &COUNTS, 2),
        Param::choice("Character", &CHARACTERS, CLEAN),
        Param::choice("Wave", &SHAPES, 0),
        Param::with_curve("Centre", 50.0, 10000.0, 900.0, "Hz", Curve::Log),
        Param::new("Depth", 0.0, 4.0, 1.5, "oct"),
        Param::with_curve("Rate", 0.02, 10.0, 0.3, "Hz", Curve::Log),
        Param::new("Feedback", -95.0, 95.0, 40.0, "%"),
        Param::new("Spread", 0.0, 100.0, 30.0, "%"),
        Param::new("Stage Spread", -100.0, 100.0, 0.0, "%"),
        Param::new("Mix", 0.0, 100.0, 50.0, "%"),
        Param::choice("Sync", &["Off", "On"], 0),
        Param::choice("Division", &DIVISIONS, 2),
        Param::choice("Feel", &feel_names(), 0),
    ]
}

/// How many stages the Stages choice `picked` has.
pub fn stages(picked: f64) -> usize {
    2 * (picked.round().clamp(0.0, COUNTS.len() as f64 - 1.0) as usize + 1)
}

/// How far apart, in pitch, the notches of `stages` are for how far those of equal stages would be,
/// at a Stage Spread of `spread` (-1 to 1): half as far at the least, twice at the most. The Lamp's
/// stages are apart by themselves.
pub fn spacing(stages: usize, character: usize, spread: f64) -> f64 {
    let outer = ((stages - 1) as f64 * PI / (2 * stages) as f64).tan().log2();
    let own = match (character, stages) {
        // One notch has none to be apart from: it is as wide as with two stages this far apart.
        (LAMP, 2) => 2.0,
        (LAMP, _) => (LAMP_OUTER / outer).max(1.0),
        _ => 1.0,
    };
    own * 2f64.powf(spread.clamp(-1.0, 1.0))
}

/// Where the chain has turned the sound by one half turn, by two, and so on, as multiples of the
/// sweep's frequency: the first, third, ... are its notches, the second, fourth, ... the peaks
/// between them. The rest of the list is 0.
///
/// Equal stages each turn it by twice the arctangent of how far above theirs a frequency is.
pub fn places(stages: usize, spacing: f64) -> [f64; MOST - 1] {
    std::array::from_fn(|j| if j + 1 < stages { ((j + 1) as f64 * PI / (2 * stages) as f64).tan().powf(spacing) } else { 0.0 })
}

/// How far from the Centre the sweep is, in octaves, with its wave at `wave` (-1 to 1).
///
/// Clean moves evenly in pitch. In a pedal the wave opens transistors, each stage's frequency
/// following how far: evenly in Hz, so it lingers high and dips. A lamp's light grows faster than
/// what it is fed, so it stays low longer before it swells.
pub fn sweep(character: usize, depth: f64, wave: f64) -> f64 {
    let bent = match character {
        PEDAL => 1.0,
        LAMP => 1.6,
        _ => return depth * wave,
    };
    let up = (0.5 + 0.5 * wave).clamp(0.0, 1.0).powf(bent);
    (1.0 + (4f64.powf(depth) - 1.0) * up).log2() - depth
}

/// How far round the wave from `phase` (in turns) a character reads it: the Lamp's comes up
/// faster than it goes down.
pub fn ahead(character: usize, phase: f64) -> f64 {
    if character != LAMP {
        return 0.0;
    }
    // From the bottom of a sine, where it starts up.
    let along = (phase + 0.25).rem_euclid(1.0);
    let read = if along < LAMP_RISE { 0.5 * along / LAMP_RISE } else { 0.5 + 0.5 * (along - LAMP_RISE) / (1.0 - LAMP_RISE) };
    read - along
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lamps_notches_are_a_uni_vibes() {
        // The stages' frequencies go as one over their capacitors, about their middle.
        let farads = [15.0, 220.0, 0.47, 4.7f64];
        let middle = farads.iter().product::<f64>().powf(0.25);
        let turned = |at: f64| farads.iter().map(|c| 2.0 * (at * c / middle).atan()).sum::<f64>() / PI;
        let at = places(4, spacing(4, LAMP, 0.0));
        for (k, half_turns) in [(0, 1.0), (1, 2.0), (2, 3.0)] {
            assert!((turned(at[k]) - half_turns).abs() < 0.05, "at {:.3} of the centre it has turned {:.3} half turns, not {half_turns}", at[k], turned(at[k]));
        }
    }

    #[test]
    fn every_character_sweeps_as_far() {
        for character in [CLEAN, PEDAL, LAMP] {
            for depth in [0.0, 1.0, 3.0] {
                assert!((sweep(character, depth, 1.0) - depth).abs() < 1e-9 && (sweep(character, depth, -1.0) + depth).abs() < 1e-9, "{}", CHARACTERS[character]);
            }
            // Once round it reads the whole wave, forward all the way.
            let read: Vec<f64> = (0..=1000).map(|i| i as f64 / 1000.0 + ahead(character, i as f64 / 1000.0)).collect();
            assert!((read[1000] - read[0] - 1.0).abs() < 1e-9 && read.windows(2).all(|w| w[1] > w[0]), "{}", CHARACTERS[character]);
        }
    }

    #[test]
    fn notches_and_peaks_take_turns_however_far_apart() {
        for stages in [2, 4, 6, 8, 10, 12] {
            for character in [CLEAN, LAMP] {
                for spread in [-1.0, 0.0, 1.0] {
                    let at = places(stages, spacing(stages, character, spread));
                    assert!(at[..stages - 1].windows(2).all(|w| w[1] > w[0] * 1.05), "{stages} stages at {spread}: {at:?}");
                    assert!((at[..stages - 1].iter().product::<f64>() - 1.0).abs() < 1e-6, "they lie around the centre");
                }
            }
        }
    }
}
