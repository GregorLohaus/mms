//! The waves an LFO has.

use std::f64::consts::TAU;

/// An LFO's wave, from -1 to 1 over a turn from 0 to 1.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Wave {
    Sine,
    /// Eased from each turn's random value to the next one's.
    Wander,
}

impl Wave {
    /// Where it is at `phase` (0 to 1) of a turn whose random value is `held[0]`, the next turn's
    /// `held[1]`.
    pub fn at(self, phase: f64, held: [f64; 2]) -> f64 {
        match self {
            Wave::Sine => (TAU * phase).sin(),
            Wave::Wander => held[0] + (held[1] - held[0]) * phase * phase * (3.0 - 2.0 * phase),
        }
    }
}
