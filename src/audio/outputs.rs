//! What a device's outputs are weighed by as they are mixed (see `model::OutputMix`): each at its
//! level and pan, and not at all where it is muted or another is soloed.

use super::dsp::{Block, Context, Eased, db_to_gain, param};
use super::stereo;
use crate::model::OutputMix;

/// The most outputs a device's mix has: a Drum Machine's pads.
const MOST: usize = crate::model::drum_machine::PADS;

/// How long each of the two stages takes in which an output comes and goes as it is muted and soloed,
/// in seconds: cut off within a slice, a bass would tick.
const SWITCH: f64 = 0.002;

/// An output's gain on each side: its level ramped over a slice from the last, and how much of it is
/// heard. None yet, it starts where it is.
#[derive(Clone, Copy)]
pub struct Gain {
    from: [f64; 2],
    to: [f64; 2],
    heard: Eased<1>,
}

impl Default for Gain {
    fn default() -> Self {
        Self { from: [f64::NAN; 2], to: [f64::NAN; 2], heard: Eased::new(SWITCH, 48000.0) }
    }
}

impl Gain {
    /// Sets off for `level` by the end of the slice, and for being `heard` or not.
    pub fn ask(&mut self, ctx: &Context, level: [f64; 2], heard: bool) {
        if self.to[0].is_nan() {
            (self.to, self.heard) = (level, Eased::new(SWITCH, ctx.sample_rate as f64));
        }
        (self.from, self.to) = (self.to, level);
        self.heard.ask([if heard { 1.0 } else { 0.0 }]);
    }

    /// What it is at sample `i` of a slice `len` long, asked for one after another.
    #[inline]
    pub fn step(&mut self, i: usize, len: usize) -> [f64; 2] {
        self.heard.step();
        let ([heard], share) = (self.heard.at(), (i + 1) as f64 / len as f64);
        std::array::from_fn(|side| (self.from[side] + (self.to[side] - self.from[side]) * share) * heard)
    }

    /// Whether it leaves all of the slice as it is.
    fn rests(&self) -> bool {
        self.from == [1.0; 2] && self.to == self.from && self.heard.rests_at([1.0])
    }
}

/// The gains of all a device's outputs.
#[derive(Default)]
pub struct Gains(pub [Gain; MOST]);

impl Gains {
    /// Adds the slice of `input`, output `k`, to `out`, at its `level` where it is `heard`.
    pub fn add(&mut self, ctx: &Context, k: usize, level: [f64; 2], heard: bool, input: &Block, out: &mut Block) {
        let gain = &mut self.0[k];
        gain.ask(ctx, level, heard);
        for i in 0..ctx.len {
            let [l, r] = gain.step(i, ctx.len);
            out.l[i] += (input.l[i] as f64 * l) as f32;
            out.r[i] += (input.r[i] as f64 * r) as f32;
        }
    }

    /// Weighs the slice of `block`, output `k`, by it.
    pub fn weigh(&mut self, ctx: &Context, k: usize, level: [f64; 2], heard: bool, block: &mut Block) {
        let gain = &mut self.0[k];
        gain.ask(ctx, level, heard);
        if gain.rests() {
            return;
        }
        for i in 0..ctx.len {
            let [l, r] = gain.step(i, ctx.len);
            block.l[i] = (block.l[i] as f64 * l) as f32;
            block.r[i] = (block.r[i] as f64 * r) as f32;
        }
    }
}

/// Output `k`'s gain on each side: its level in dB, silent at the lowest, panned as a track is.
pub fn level(mix: OutputMix, values: &[f32], k: usize) -> [f64; 2] {
    let db = param(values, mix.level(k), 0.0);
    if db <= -59.9 {
        return [0.0; 2];
    }
    stereo::pan(param(values, mix.pan(k), 0.0) / 100.0).map(|side| side * db_to_gain(db))
}
