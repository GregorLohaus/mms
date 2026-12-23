//! The LFO effects share, running at a rate of its own: it starts, as playback does, where that rate
//! would have come to from the song's start, and runs on from there. What is random in a wave is by
//! the number of the turn, so it is the same each time as well.

use super::dsp::{Context, scrambled};
use crate::model::beats_to_seconds;
use crate::model::lfo::Wave;

/// How fast an LFO turns.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Rate {
    /// Turns a second.
    Hz(f64),
}

#[derive(Clone, Copy, Default)]
pub(super) struct Lfo {
    /// Its turns since the song's start.
    turns: f64,
    /// The output frame it was placed at last; None before it was.
    frame: Option<u64>,
    playing: bool,
}

/// The random value of a turn, from -1 to 1.
fn held(turn: f64) -> f64 {
    scrambled(turn as i64 as u64) as f64 / u32::MAX as f64 * 2.0 - 1.0
}

impl Lfo {
    /// To where it is at sample `i` of the block, for a sound that comes `late` samples late.
    pub(super) fn place(&mut self, ctx: &Context, i: usize, late: f64, Rate::Hz(hz): Rate) {
        let frame = ctx.frame + i as u64;
        let passed = self.frame.map_or(0, |last| frame.saturating_sub(last)) as f64;
        let starts = ctx.playing && ctx.beats_per_sample > 0.0 && !self.playing;
        self.turns = if starts { beats_to_seconds(ctx.beat + (i as f64 - late) * ctx.beats_per_sample, ctx.tempo) * hz } else { self.turns + hz * passed / ctx.sample_rate as f64 };
        self.playing = ctx.playing;
        self.frame = Some(frame);
    }

    /// Where `wave` is, `offset` of a turn on, from -1 to 1.
    pub(super) fn at(&self, wave: Wave, offset: f64) -> f64 {
        let turns = self.turns + offset;
        let turn = turns.floor();
        wave.at(turns - turn, [held(turn), held(turn + 1.0)])
    }
}
