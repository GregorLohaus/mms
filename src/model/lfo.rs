//! The waves an LFO has. A device lists those it offers, in the order its choice has them, and takes
//! their names from here; `audio::lfo` runs them, and the editors draw them.

use std::f64::consts::TAU;

/// An LFO's wave, from -1 to 1 over a turn from 0 to 1.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Wave {
    Sine,
    Triangle,
    Square,
    /// Falling, and jumping back up.
    Saw,
    /// Rising, and falling at once.
    Ramp,
    /// Another value each turn, held for it.
    Random,
    /// Eased from each turn's random value to the next one's.
    Wander,
    /// A slow sine with a fast one on it, as a string machine's ensemble moves its copies. The fast
    /// one goes round 11 times for the slow one's once, so two, three or four copies are as evenly
    /// spread round it as round the slow.
    Ensemble,
}

impl Wave {
    pub const fn label(self) -> &'static str {
        match self {
            Wave::Sine => "Sine",
            Wave::Triangle => "Triangle",
            Wave::Square => "Square",
            Wave::Saw => "Saw",
            Wave::Ramp => "Ramp",
            Wave::Random => "Random",
            Wave::Wander => "Wander",
            Wave::Ensemble => "Ensemble",
        }
    }

    /// Where it is at `phase` (0 to 1) of a turn whose random value is `held[0]`, the next turn's
    /// `held[1]`.
    pub fn at(self, phase: f64, held: [f64; 2]) -> f64 {
        match self {
            Wave::Sine => (TAU * phase).sin(),
            Wave::Triangle => triangle(phase),
            Wave::Square => if phase < 0.5 { 1.0 } else { -1.0 },
            Wave::Saw => 1.0 - 2.0 * phase,
            Wave::Ramp => 2.0 * phase - 1.0,
            Wave::Random => held[0],
            Wave::Wander => held[0] + (held[1] - held[0]) * phase * phase * (3.0 - 2.0 * phase),
            Wave::Ensemble => ((TAU * phase).sin() + (TAU * (phase * 11.0)).sin() * 0.12) / 1.12,
        }
    }
}

/// A triangle rising and falling steadily, in phase with a sine.
pub fn triangle(phase: f64) -> f64 {
    1.0 - 4.0 * ((phase + 0.25).fract() - 0.5).abs()
}

/// The names of `waves`, for a choice of them.
pub const fn labels<const N: usize>(waves: [Wave; N]) -> [&'static str; N] {
    let mut names = [""; N];
    let mut i = 0;
    while i < N {
        names[i] = waves[i].label();
        i += 1;
    }
    names
}

/// The note values an LFO's turn is synced to, from eight whole notes down to a 64th: slower than
/// what a note effect steps on, for sweeps over bars.
pub const DIVISIONS: [&str; 10] = ["8/1", "4/1", "2/1", "1/1", "1/2", "1/4", "1/8", "1/16", "1/32", "1/64"];

/// How many beats a turn synced to `DIVISIONS[division]` takes, with its `feel` among
/// `division::Feel`'s. Made without allocating, for the audio thread.
pub fn beats(division: usize, feel: usize) -> f64 {
    32.0 * 0.5f64.powi(division.min(DIVISIONS.len() - 1) as i32) * super::division::Feel::ALL[feel.min(2)].factor()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waves_stay_within_one_and_divisions_are_their_names() {
        for wave in [Wave::Sine, Wave::Triangle, Wave::Square, Wave::Saw, Wave::Ramp, Wave::Random, Wave::Wander, Wave::Ensemble] {
            let most = (0..1000).map(|i| wave.at(i as f64 / 1000.0, [0.9, -1.0]).abs()).fold(0.0, f64::max);
            assert!((0.89..=1.0).contains(&most), "{} reaches {most}", wave.label());
        }
        assert_eq!(labels([Wave::Ramp, Wave::Saw]), ["Ramp", "Saw"]);
        for (i, name) in DIVISIONS.iter().enumerate() {
            let (over, under) = name.split_once('/').unwrap();
            assert_eq!(beats(i, 0), 4.0 * over.parse::<f64>().unwrap() / under.parse::<f64>().unwrap(), "{name}");
        }
        assert_eq!(beats(5, 1), 1.5, "dotted");
        assert!((beats(5, 2) - 2.0 / 3.0).abs() < 1e-12, "triplet");
    }
}
