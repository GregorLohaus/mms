//! Wow and flutter: a tape that doesn't run past its head at one pace, so the pitch wanders, slowly
//! (wow, what is out of round in the reels) and quickly (flutter, in the capstan and the rollers).
//!
//! Each is a slow sine with something of a wander beside it, so no turn is quite like the last, and the
//! two together bend the pitch no further than they are asked to. Both are where the song has them
//! (`lfo`), so a stretch of it wanders the same way each time it is played, live and in a render.
//!
//! A tape running slow is heard late: the sound comes from as late as `LATENCY` on, up to
//! (`cents` / 1200 octaves) × 0.48 / `hz` seconds later, half of that on average. That is a millisecond
//! or two for what tape machines do, and is not part of what the device says it is late by.

use std::f64::consts::TAU;

use super::dsp::{Context, SLICE};
use super::lfo::{Lfo, Rate};
use crate::model::lfo::Wave;

/// How late what it plays is with nothing wandering, in samples: a read between samples reaches as far
/// after a place as before it.
pub const LATENCY: usize = 16;
/// How much of the bend the wander makes, and how often it goes elsewhere for each turn of the sine.
const WANDER: f64 = 0.25;
const PACE: f64 = 0.7;
/// The steepest a wander gets, in its range (-1 to 1) a turn: from one end to the other, eased.
const STEEPEST: f64 = 3.0;

/// How far the pitch wanders at most, in cents, and how often, in Hz.
#[derive(Clone, Copy, Debug)]
pub struct Motion {
    pub cents: f64,
    pub hz: f64,
}

impl Motion {
    /// How far the sine and the wander move the place the sound comes from, either way, in seconds.
    fn reach(&self) -> [f64; 2] {
        let bend = 2f64.powf(self.cents / 1200.0) - 1.0;
        [bend * (1.0 - WANDER) / (TAU * self.hz), bend * WANDER / (STEEPEST * PACE * self.hz)]
    }

    /// How late it makes the sound at most, in seconds.
    fn latest(&self) -> f64 {
        2.0 * self.reach().iter().sum::<f64>()
    }
}

/// The sine and the wander of a motion.
#[derive(Clone, Copy, Default)]
struct Pair {
    sine: Lfo,
    wander: Lfo,
}

impl Pair {
    /// To where they are at sample `i` of the block.
    fn place(&mut self, ctx: &Context, i: usize, motion: &Motion) {
        self.sine.place(ctx, i, 0.0, Rate::Hz(motion.hz));
        self.wander.place(ctx, i, 0.0, Rate::Hz(motion.hz * PACE));
    }

    /// How late they make the sound there, in seconds.
    fn late(&self, motion: &Motion) -> f64 {
        let [swung, wandered] = motion.reach();
        swung * (1.0 + self.sine.at(Wave::Sine, 0.0)) + wandered * (1.0 + self.wander.at(Wave::Wander, 0.0))
    }
}

/// How far the two motions bend the pitch, in cents, at each `step` seconds from the song's start: for
/// an editor's picture.
pub fn bends(motions: [Motion; 2], step: f64, count: usize) -> Vec<f64> {
    let late = |seconds: f64| {
        let ctx = Context { sample_rate: 48000.0, beat: seconds, position: seconds, beats_per_sample: 1.0 / 48000.0, behind: 0.0, len: 1, tempo: 60.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 1 };
        motions.iter().map(|motion| {
            let mut pair = Pair::default();
            pair.place(&ctx, 0, motion);
            pair.late(motion)
        }).sum::<f64>()
    };
    const WITHIN: f64 = 1e-4;
    (0..count).map(|k| k as f64 * step).map(|t| 1200.0 * (1.0 - (late(t + WITHIN) - late(t)) / WITHIN).log2()).collect()
}

/// Both sides of a sound going past a head at a pace that wanders.
pub struct Wow {
    line: Vec<[f64; 2]>,
    write: usize,
    pairs: [Pair; 2],
    /// How late the last sample was read.
    was: f64,
}

impl Wow {
    /// With room for motions as far as each of `most` at once.
    pub fn new(rate: f64, most: [Motion; 2]) -> Self {
        let latest = most.iter().map(Motion::latest).sum::<f64>() * rate;
        // A power of two, so a place in the line is found by masking.
        Self { line: vec![[0.0; 2]; (latest as usize + 128).next_power_of_two()], write: 0, pairs: Default::default(), was: LATENCY as f64 }
    }

    /// Plays the first `n` samples of `sound` back `LATENCY` samples late and as the two motions `at`
    /// gives for each sample have it.
    pub fn run(&mut self, ctx: &Context, at: impl Fn(usize) -> [Motion; 2], sound: &mut [[f64; SLICE]; 2], n: usize) {
        let (rate, mask) = (ctx.sample_rate as f64, self.line.len() - 1);
        let [l, r] = sound;
        for (i, (l, r)) in l.iter_mut().zip(r).enumerate().take(n) {
            let mut late = 0.0;
            for (pair, motion) in self.pairs.iter_mut().zip(at(i)) {
                // Still, they only keep up with the song.
                if motion.cents > 0.0 || i + 1 == n {
                    pair.place(ctx, i, &motion);
                }
                if motion.cents > 0.0 {
                    late += pair.late(&motion);
                }
            }
            let late = (LATENCY as f64 + late * rate).min((self.line.len() - 65) as f64);
            let speed = (1.0 - (late - self.was)).abs();
            self.was = late;
            self.line[self.write] = [*l, *r];
            let read = self.write as f64 - late + self.line.len() as f64;
            let line = &self.line;
            // Faster than it came the read would reach further, past what there is yet.
            [*l, *r] = super::stretch::sinc(read, speed.min(late / LATENCY as f64), |k| line[k as usize & mask]);
            self.write = (self.write + 1) & mask;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48000.0;
    const MOST: [Motion; 2] = [Motion { cents: 50.0, hz: 0.3 }, Motion { cents: 25.0, hz: 4.0 }];

    /// `seconds` of a 3 kHz tone from `from` seconds into a song, in blocks of `len`.
    fn play(motions: [Motion; 2], from: f64, seconds: f64, len: usize) -> Vec<f64> {
        let mut wow = Wow::new(RATE, MOST);
        let first = (from * RATE) as usize;
        let mut out = Vec::new();
        for start in (0..(seconds * RATE) as usize).step_by(len) {
            let beat = (first + start) as f64 / RATE * 2.0;
            let ctx = Context { sample_rate: RATE as f32, beat, position: beat, beats_per_sample: 2.0 / RATE, len, tempo: 120.0, playing: true, frame: start as u64, scale: 0, swing: Default::default(), oversample: 1, behind: 0.0 };
            let mut sound = [[0.0; SLICE]; 2];
            for i in 0..len {
                sound[0][i] = (TAU * 3000.0 * (first + start + i) as f64 / RATE).sin();
            }
            wow.run(&ctx, |_| motions, &mut sound, len);
            out.extend_from_slice(&sound[0][..len]);
        }
        out
    }

    /// The pitch of what was a 3 kHz tone every 2 ms, in cents from it: from how far its phase moves.
    fn cents(x: &[f64]) -> Vec<f64> {
        let w = TAU * 3000.0 / RATE;
        let phases: Vec<f64> = (0..(x.len() - 192) / 96).map(|k| {
            let (mut re, mut im) = (0.0, 0.0);
            for i in k * 96..k * 96 + 192 {
                let v = x[i] * (0.5 - 0.5 * (TAU * (i - k * 96) as f64 / 192.0).cos());
                (re, im) = (re + v * (w * i as f64).cos(), im - v * (w * i as f64).sin());
            }
            im.atan2(re)
        }).collect();
        phases.windows(2).map(|p| {
            let moved = (p[1] - p[0] + TAU / 2.0).rem_euclid(TAU) - TAU / 2.0;
            1200.0 * (1.0 + moved / (w * 96.0)).log2()
        }).collect()
    }

    #[test]
    fn the_pitch_wanders_as_far_as_it_is_asked_to() {
        let still = Motion { cents: 0.0, hz: 1.0 };
        for (motion, both) in [(Motion { cents: 10.0, hz: 0.8 }, false), (Motion { cents: 50.0, hz: 0.3 }, false), (Motion { cents: 5.0, hz: 9.0 }, true), (Motion { cents: 25.0, hz: 30.0 }, true)] {
            let motions = if both { [still, motion] } else { [motion, still] };
            let pitch = cents(&play(motions, 0.0, 10.0, SLICE)[4800..]);
            let most = pitch.iter().fold(0f64, |m, v| m.max(v.abs()));
            assert!(most < motion.cents * 1.02 && most > motion.cents * 0.75, "{motion:?} reaches {most:.2} cents");
            // The picture is of the same.
            let drawn = bends(motions, 0.002, 5000).iter().fold(0f64, |m, v| m.max(v.abs()));
            assert!((drawn - most).abs() < motion.cents * 0.05, "{motion:?} is drawn reaching {drawn:.2}, and reaches {most:.2}");
        }
    }

    #[test]
    fn it_wanders_the_same_from_anywhere_in_the_song_and_however_the_blocks_fall() {
        let motions = [Motion { cents: 20.0, hz: 0.7 }, Motion { cents: 5.0, hz: 11.0 }];
        let whole = play(motions, 0.0, 6.0, SLICE);
        let apart = |a: &[f64], b: &[f64]| a.iter().zip(b).fold(0f64, |m, (a, b)| m.max((a - b).abs()));
        // From 5 seconds in, once what was before has gone by.
        let part = play(motions, 5.0, 1.0, SLICE);
        assert!(apart(&whole[245000..], &part[5000..]) < 1e-6, "{}", apart(&whole[245000..], &part[5000..]));
        assert!(apart(&whole, &play(motions, 0.0, 6.0, 25)) < 1e-9);
    }

    #[test]
    fn still_it_passes_the_sound_as_it_is() {
        let out = play([Motion { cents: 0.0, hz: 1.0 }; 2], 0.0, 0.1, SLICE);
        for (i, y) in out.iter().enumerate().skip(LATENCY) {
            assert_eq!(*y, (TAU * 3000.0 * (i - LATENCY) as f64 / RATE).sin(), "sample {i}");
        }
    }
}
