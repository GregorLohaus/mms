//! What a device's outputs are weighed by as they are mixed (see `model::OutputMix`): each at its
//! level and pan, and not at all where it is muted or another is soloed.

use super::dsp::{Block, db_to_gain, param};
use super::stereo;
use crate::model::OutputMix;

/// The most outputs a device's mix has: a Drum Machine's pads.
const MOST: usize = crate::model::drum_machine::PADS;

/// The outputs' gains on each side, each ramped over a block from the last; none yet, they start
/// where they are.
pub struct Gains([[f64; 2]; MOST]);

impl Default for Gains {
    fn default() -> Self {
        Self([[f64::NAN; 2]; MOST])
    }
}

impl Gains {
    /// Where output `k` starts from on its way to `to`, which is where the next block does.
    fn on_to(&mut self, k: usize, to: [f64; 2]) -> [f64; 2] {
        let from = std::mem::replace(&mut self.0[k], to);
        if from[0].is_nan() { to } else { from }
    }

    /// Adds the first `len` samples of `input`, output `k`, to `out`, at the gain `to` by their end.
    pub fn add(&mut self, len: usize, k: usize, to: [f64; 2], input: &Block, out: &mut Block) {
        let from = self.on_to(k, to);
        for (side, (input, out)) in [(&input.l, &mut out.l), (&input.r, &mut out.r)].into_iter().enumerate() {
            for i in 0..len {
                out[i] += (input[i] as f64 * ramp(from[side], to[side], i, len)) as f32;
            }
        }
    }

    /// Weighs `block`, output `k`, by it.
    pub fn weigh(&mut self, len: usize, k: usize, to: [f64; 2], block: &mut Block) {
        let from = self.on_to(k, to);
        if from == [1.0; 2] && to == from {
            return;
        }
        for (side, samples) in [&mut block.l, &mut block.r].into_iter().enumerate() {
            for (i, x) in samples[..len].iter_mut().enumerate() {
                *x = (*x as f64 * ramp(from[side], to[side], i, len)) as f32;
            }
        }
    }
}

fn ramp(from: f64, to: f64, i: usize, len: usize) -> f64 {
    from + (to - from) * (i + 1) as f64 / len as f64
}

/// Output `k`'s gain on each side: its level in dB, silent at the lowest, panned as a track is.
pub fn level(mix: OutputMix, values: &[f32], k: usize) -> [f64; 2] {
    let db = param(values, mix.level(k), 0.0);
    if db <= -59.9 {
        return [0.0; 2];
    }
    stereo::pan(param(values, mix.pan(k), 0.0) / 100.0).map(|side| side * db_to_gain(db))
}

/// Whether output `k` is heard, as a gain.
pub fn switch(mix: OutputMix, values: &[f32], k: usize) -> [f64; 2] {
    [if mix.heard(values, k) { 1.0 } else { 0.0 }; 2]
}

/// Both at once, for a device that mixes its outputs itself.
pub fn gain(mix: OutputMix, values: &[f32], k: usize) -> [f64; 2] {
    if mix.heard(values, k) { level(mix, values, k) } else { [0.0; 2] }
}
