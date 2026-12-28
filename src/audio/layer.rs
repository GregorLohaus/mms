//! The Audio Layer and the Instrument Layer: each layer an output with a parallel chain, mixed back
//! at its level and pan. The Audio Layer gives every layer its input; the Instrument Layer renders
//! nothing itself, its chains' instruments playing the track's notes.

use super::dsp::{Block, Context, Effect, Instrument, NoteOn, db_to_gain, param};
use super::stereo;
use crate::audio_data::AudioBuffer;
use crate::model::layer::{self, MOST};

/// The layers' gains, each ramped over a block from the last; none yet, they start where they are.
struct Mix {
    gains: [[f64; 2]; MOST],
}

impl Default for Mix {
    fn default() -> Self {
        Self { gains: [[f64::NAN; 2]; MOST] }
    }
}

impl Mix {
    /// How many layers are in use.
    fn count(params: &[f32]) -> usize {
        (param(params, layer::LAYERS, 0.0).round().max(0.0) as usize + 2).min(MOST)
    }

    /// Layer `k`'s gain on each side: its level, panned as a track is; nothing past the count.
    fn target(params: &[f32], k: usize) -> [f64; 2] {
        let db = param(params, layer::level(k), 0.0);
        if k >= Self::count(params) || db <= -59.9 {
            return [0.0; 2];
        }
        stereo::pan(param(params, layer::pan(k), 0.0) / 100.0).map(|side| side * db_to_gain(db))
    }

    /// Adds `input` at layer `k`'s gain to `out`.
    fn add(&mut self, ctx: &Context, params: &[f32], k: usize, input: &Block, out: &mut Block) {
        let target = Self::target(params, k);
        if self.gains[k][0].is_nan() {
            self.gains[k] = target;
        }
        let n = ctx.len.max(1) as f64;
        for (ch, (from, to)) in self.gains[k].iter().zip(target).enumerate() {
            let (input, out) = if ch == 0 { (&input.l, &mut out.l) } else { (&input.r, &mut out.r) };
            for i in 0..ctx.len {
                out[i] += (input[i] as f64 * (from + (to - from) * (i + 1) as f64 / n)) as f32;
            }
        }
        self.gains[k] = target;
    }

    /// Weighs layer `k`'s output, as it comes out of its chain, by its gain.
    fn weigh(&mut self, ctx: &Context, params: &[f32], k: usize, block: &mut Block) {
        let input = block.clone();
        block.clear();
        self.add(ctx, params, k, &input, block);
    }
}

#[derive(Default)]
pub struct AudioLayer {
    mix: Mix,
}

impl Effect for AudioLayer {
    /// With no chains on its layers, its input at each layer's gain.
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let input = buf.clone();
        buf.clear();
        for k in 0..MOST {
            self.mix.add(ctx, params, k, &input, buf);
        }
    }

    fn split(&mut self, ctx: &Context, params: &[f32], input: &Block, outs: &mut [Block]) {
        let count = Mix::count(params);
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
        self.mix.weigh(ctx, params, output, block);
    }
}

#[derive(Default)]
pub struct InstrumentLayer {
    mix: Mix,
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
        self.mix.weigh(ctx, params, output, block);
    }
}
