//! The LFO effects share: where it is in its turn, running at a rate of its own or synced to the
//! song by a note value, from which a wave (`model::lfo::Wave`) is read for each side.
//!
//! Synced, a turn is where the song's beat has it, through the swing: the same at a bar however
//! playback got there, live and in a render. At a rate of its own it starts, as playback does, where
//! that rate would have come to from the song's start, and runs on from there (through a loop too).
//! What is random in a wave is by the number of the turn, so it is the same each time as well.
//!
//! ```ignore
//! lfo.place(ctx, i, late, Rate::Beats(1.0)); // as often as it is wanted: each sample, or 16
//! let [left, right] = [0.0, 0.25].map(|offset| lfo.at(Wave::Sine, offset));
//! ```

use super::dsp::{Context, scrambled};
use crate::model::beats_to_seconds;
use crate::model::lfo::{Wave, beats};

/// How fast an LFO turns.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Rate {
    /// Turns a second.
    Hz(f64),
    /// Synced: the beats a turn takes.
    Beats(f64),
}

impl Rate {
    /// Synced to `model::lfo::DIVISIONS[division]` with its `feel` if `synced`, else at `hz`.
    pub(super) fn of(synced: bool, division: f64, feel: f64, hz: f64) -> Self {
        if synced { Rate::Beats(beats(division.round().max(0.0) as usize, feel.round().max(0.0) as usize)) } else { Rate::Hz(hz) }
    }
}

/// How long an LFO takes most of the way to another place in its turn, in seconds: where the song
/// jumps, or another note value is chosen. There at once it would click.
const CATCH_UP: f64 = 0.01;

#[derive(Clone, Copy, Default)]
pub(super) struct Lfo {
    /// Its turns since the song's start, and how far from there it still is after a jump.
    turns: f64,
    off: f64,
    /// The output frame it was placed at last; None before it was.
    frame: Option<u64>,
    playing: bool,
}

/// The random value of a turn, from -1 to 1.
fn held(turn: f64) -> f64 {
    scrambled(turn as i64 as u64) as f64 / u32::MAX as f64 * 2.0 - 1.0
}

/// Where `wave` is so many turns from the song's start, from -1 to 1.
pub fn wave_at(wave: Wave, turns: f64) -> f64 {
    let turn = turns.floor();
    wave.at(turns - turn, [held(turn), held(turn + 1.0)])
}

impl Lfo {
    /// To where it is at sample `i` of the block, for a sound that comes `late` samples late.
    pub(super) fn place(&mut self, ctx: &Context, i: usize, late: f64, rate: Rate) {
        let rate_hz = ctx.sample_rate as f64;
        let frame = ctx.frame + i as u64;
        // Samples since it was last placed.
        let passed = self.frame.map_or(0, |last| frame.saturating_sub(last)) as f64;
        let song = ctx.beats_per_sample > 0.0;
        let beat = ctx.beat + (i as f64 - late) * ctx.beats_per_sample;
        let (step, to) = match rate {
            Rate::Beats(length) => {
                let step = if song { ctx.beats_per_sample } else { crate::model::seconds_to_beats(1.0 / rate_hz, ctx.tempo) } * passed / length;
                (step, if song { ctx.swing.written(beat) / length } else { self.turns + step })
            }
            Rate::Hz(hz) => {
                let step = hz * passed / rate_hz;
                let starts = ctx.playing && song && !self.playing;
                (step, if starts { beats_to_seconds(beat, ctx.tempo) * hz } else { self.turns + step })
            }
        };
        self.playing = ctx.playing;
        self.off *= (-passed / (CATCH_UP * rate_hz)).exp();
        // Swung it goes up to twice its pace for part of a step, a jump further.
        let jump = self.turns + step - to;
        if self.frame.is_some() && jump.abs() > 2.0 * step + 1e-6 {
            self.off += jump - jump.round();
            self.off -= self.off.round();
        } else if self.off.abs() < 1e-6 {
            self.off = 0.0;
        }
        (self.turns, self.frame) = (to, Some(frame));
    }

    /// Where `wave` is, `offset` of a turn on, from -1 to 1.
    pub(super) fn at(&self, wave: Wave, offset: f64) -> f64 {
        wave_at(wave, self.turns + self.off + offset)
    }

    /// Where in its turn it is, from 0 to 1, for an editor to show.
    pub(super) fn phase(&self) -> f32 {
        (self.turns + self.off).rem_euclid(1.0) as f32
    }

    /// Which turn that is.
    pub(super) fn turn(&self) -> i64 {
        (self.turns + self.off).floor() as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::SLICE;
    use crate::model::Groove;

    const RATE: f64 = 48000.0;

    fn ctx(beat: f64, frame: u64, tempo: f64, playing: bool, swing: Groove) -> Context {
        Context { sample_rate: RATE as f32, beat, position: beat, beats_per_sample: tempo / 60.0 / RATE, len: SLICE, tempo, playing, frame, scale: 0, swing, oversample: 4, behind: 0.0 }
    }

    /// Where `wave` is at each sample of `blocks` blocks played from `beat`, on the left and a
    /// quarter of a turn on.
    fn play(lfo: &mut Lfo, wave: Wave, rate: Rate, beat: f64, first: u64, blocks: u64, tempo: f64) -> Vec<[f64; 2]> {
        let bps = tempo / 60.0 / RATE;
        (0..blocks)
            .flat_map(|k| (0..SLICE).map(move |i| (k, i)))
            .map(|(k, i)| {
                let ctx = ctx(beat + (k * SLICE as u64) as f64 * bps, (first + k) * SLICE as u64, tempo, true, Groove::default());
                lfo.place(&ctx, i, 0.0, rate);
                [0.0, 0.25].map(|offset| lfo.at(wave, offset))
            })
            .collect()
    }

    #[test]
    fn it_is_in_the_same_place_in_the_song_however_playback_starts() {
        for rate in [Rate::Beats(1.0), Rate::Beats(1.5), Rate::Hz(0.7)] {
            for wave in [Wave::Sine, Wave::Random, Wave::Wander] {
                // From the start, and from beat 8 on (block 3000 at 120), after a while of something else.
                let whole = play(&mut Lfo::default(), wave, rate, 0.0, 0, 3400, 120.0);
                let part = play(&mut Lfo::default(), wave, rate, 8.0, 77, 400, 120.0);
                let most = whole[3000 * SLICE..].iter().zip(&part).map(|(a, b)| (a[0] - b[0]).abs().max((a[1] - b[1]).abs())).fold(0.0, f64::max);
                assert!(most < 1e-6, "{rate:?} {wave:?}: {most}");
            }
        }
        // Synced to a beat, it is at the top of a sine a quarter of a beat in, whatever the tempo.
        for tempo in [90.0, 174.0] {
            let turn = play(&mut Lfo::default(), Wave::Sine, Rate::Beats(1.0), 4.25, 0, 1, tempo);
            assert!((turn[0][0] - 1.0).abs() < 1e-9 && turn[0][1].abs() < 1e-9, "{:?}", turn[0]);
        }
    }

    #[test]
    fn it_swings_with_the_song_and_waits_for_what_comes_late() {
        let swing = Groove { amount: 1.0, ..Groove::default() };
        let mut lfo = Lfo::default();
        // The second sixteenth is heard a third of one late, and an LFO of a beat a turn with it.
        lfo.place(&ctx(swing.heard(0.25), 0, 120.0, true, swing), 0, 0.0, Rate::Beats(1.0));
        assert!((lfo.phase() - 0.25).abs() < 1e-6, "{}", lfo.phase());
        let mut late = Lfo::default();
        late.place(&ctx(1.0, 0, 120.0, true, Groove::default()), 0, 6000.0, Rate::Beats(1.0));
        assert!((late.phase() - 0.75).abs() < 1e-6, "a sound a quarter of a beat late: {}", late.phase());
    }

    #[test]
    fn it_glides_where_the_song_jumps_and_runs_on_when_free() {
        let mut lfo = Lfo::default();
        let mut way = play(&mut lfo, Wave::Sine, Rate::Beats(1.0), 0.0, 0, 200, 120.0);
        way.extend(play(&mut lfo, Wave::Sine, Rate::Beats(1.0), 6.4, 200, 200, 120.0));
        let step = way.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f64::max);
        let there = play(&mut Lfo::default(), Wave::Sine, Rate::Beats(1.0), 6.4, 0, 200, 120.0);
        assert!(step < 0.02, "{step} in a sample at most");
        assert!((way[way.len() - 1][0] - there[there.len() - 1][0]).abs() < 1e-6, "and is where the song has it");
        // Free, a loop coming round leaves it be.
        let mut free = Lfo::default();
        play(&mut free, Wave::Sine, Rate::Hz(1.0), 0.0, 0, 300, 120.0);
        let before = free.phase();
        play(&mut free, Wave::Sine, Rate::Hz(1.0), 0.0, 300, 75, 120.0);
        assert!((free.phase() - before - 0.1).abs() < 1e-3, "{before} to {}", free.phase());
    }

    #[test]
    fn its_random_values_are_spread_over_the_range() {
        let values: Vec<f64> = (0..4000).map(|k| held(k as f64)).collect();
        let mean = values.iter().sum::<f64>() / 4000.0;
        let power = values.iter().map(|v| v * v).sum::<f64>() / 4000.0;
        let next = values.windows(2).map(|w| w[0] * w[1]).sum::<f64>() / 4000.0;
        assert!(mean.abs() < 0.03 && (power - 1.0 / 3.0).abs() < 0.02 && next.abs() < 0.02, "mean {mean:.3}, power {power:.3}, with the next one {next:.3}");
    }
}
