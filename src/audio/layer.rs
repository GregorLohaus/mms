//! The Audio Layer and the Instrument Layer: each layer an output with a parallel chain, mixed back
//! at its level and pan. The Audio Layer gives every layer its input; the Instrument Layer renders
//! nothing itself, its chains' instruments playing the track's notes.

use super::dsp::{Block, Context, Effect, Instrument, NoteOn};
use super::outputs::{self, Gains};
use crate::audio_data::AudioBuffer;
use crate::model::OutputMix;
use crate::model::layer::MIX;

/// Layer `k`'s gain on each side as `by` has it; nothing past the count, whatever its chain plays.
fn gain(by: impl Fn(OutputMix, &[f32], usize) -> [f64; 2], params: &[f32], k: usize) -> [f64; 2] {
    if k < MIX.count(params) { by(MIX, params, k) } else { [0.0; 2] }
}

#[derive(Default)]
pub struct AudioLayer {
    gains: Gains,
}

impl Effect for AudioLayer {
    /// With no chains on its layers, its input at each layer's gain.
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let input = buf.clone();
        buf.clear();
        for k in 0..MIX.most {
            self.gains.add(ctx.len, k, gain(outputs::gain, params, k), &input, buf);
        }
    }

    fn split(&mut self, ctx: &Context, params: &[f32], input: &Block, outs: &mut [Block]) {
        let count = MIX.count(params);
        for (k, out) in outs.iter_mut().enumerate() {
            if k < count {
                out.l[..ctx.len].copy_from_slice(&input.l[..ctx.len]);
                out.r[..ctx.len].copy_from_slice(&input.r[..ctx.len]);
            } else {
                out.clear();
            }
        }
    }

    fn mix_output(&mut self, ctx: &Context, params: &[f32], output: usize, block: &mut Block) {
        self.gains.weigh(ctx.len, output, gain(outputs::level, params, output), block);
    }
}

#[derive(Default)]
pub struct InstrumentLayer {
    gains: Gains,
}

impl Instrument for InstrumentLayer {
    fn note_on(&mut self, _note: NoteOn, _params: &[f32]) {}
    fn release_all(&mut self) {}
    fn kill_all(&mut self) {}
    fn rests(&self, _ctx: &Context, _params: &[f32]) -> Option<super::rest::After> {
        Some(super::rest::After::fed(0.5))
    }

    fn render(&mut self, _ctx: &Context, _params: &[f32], _samples: &[Option<std::sync::Arc<AudioBuffer>>], _out: &mut Block) {}

    fn mix_output(&mut self, ctx: &Context, params: &[f32], output: usize, block: &mut Block) {
        self.gains.weigh(ctx.len, output, gain(outputs::level, params, output), block);
    }
}
