//! What a note effect plays at random: numbers drawn from where a note is in the song, so it is the
//! same however often it plays, live or rendered and on every computer.
//!
//! What players leave to chance is no white noise. How far they are off the beat, and how hard they
//! hit, wanders: the fluctuations are as large over many bars as over a few notes (1/f noise), in
//! drummers as in singers and tapping fingers, and listeners prefer music shaken that way to one
//! with every note off by itself (H. Hennig et al., "The Nature and Perception of Fluctuations in
//! Human Musical Rhythms", PLoS ONE 6, 2011; E. Räsänen et al. for a drummer's hi-hat, timing and
//! loudness, PLoS ONE 10, 2015). `Draw::wander` is such a line through the song.

use std::f64::consts::FRAC_PI_2;

use super::dsp::scrambled;

/// The parts of a beat places are told apart by: triplets and quintuplets fall on them, and what a
/// place loses in reckoning (moved by a loop's length and back) is far less than one.
const TICKS: f64 = 3840.0;

/// Random numbers that are always the same ones: a device's by its Seed, narrowed down to one thing
/// it leaves to chance (`of`), a place in the song (`at`) and a key (`on`). None has to do with
/// another, and each stays what it is whatever else is drawn.
///
/// ```ignore
/// let louder = Draw::new(seed).of(VELOCITY).at(note.beat).on(note.pitch).bell();
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Draw(u32);

impl Draw {
    pub fn new(seed: u32) -> Self {
        Self(scrambled(seed as u64))
    }

    pub fn of(self, what: u32) -> Self {
        self.with(what as u64)
    }

    pub fn at(self, beat: f64) -> Self {
        self.with(1 << 62 ^ (beat * TICKS).round() as i64 as u64)
    }

    pub fn on(self, pitch: u8) -> Self {
        self.with(1 << 61 | pitch as u64)
    }

    fn with(self, what: u64) -> Self {
        Self(scrambled((self.0 as u64) << 32 ^ what))
    }

    /// A number to draw many more by where that many places would be too much to tell apart: grains.
    pub fn seed(self) -> u32 {
        self.0
    }

    /// From 0 to 1 (never 1), all as likely.
    pub fn even(self) -> f64 {
        self.0 as f64 / (1u64 << 32) as f64
    }

    /// From -1 to 1, the more likely the nearer to 0: two dice, less their mean. It strays by 0.41
    /// (its standard deviation).
    pub fn bell(self) -> f64 {
        self.with(1 << 60).even() + self.with(1 << 59).even() - 1.0
    }

    /// A line through the song from -1 to 1 that wanders as players do, at `beat`: as much from beat
    /// to beat as over eight bars (1/f noise, one part for each octave), straying by 0.41 as `bell`
    /// does.
    pub fn wander(self, beat: f64) -> f64 {
        let sum: f64 = (0..OCTAVES)
            .map(|octave| {
                let own = self.of(octave);
                // Not all turning on the bar lines.
                let at = beat / (SLOWEST / (1 << octave) as f64) + own.even();
                let turn = |k: i64| own.of(k as u32).bell();
                let (k, (after, before)) = (at.floor() as i64, (at.fract() * FRAC_PI_2).sin_cos());
                // Two that have nothing to do with one another, crossfaded so that it strays as far
                // between turns as at them.
                turn(k) * before + turn(k + 1) * after
            })
            .sum();
        (sum / (OCTAVES as f64).sqrt()).clamp(-1.0, 1.0)
    }
}

/// How many beats the slowest part of a wandering takes from one turn to the next, and how many parts
/// there are, each twice as fast as the one before, down to a beat.
const SLOWEST: f64 = 32.0;
const OCTAVES: u32 = 6;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_draws_the_same_moved_round_a_loop_and_back() {
        for k in 0..2000 {
            let (beat, length) = (k as f64 / 12.0, 10.7 + k as f64 / 7.0);
            let back = beat + length - length;
            let draw = Draw::new(3);
            assert_eq!(draw.at(beat).even(), draw.at(back).even());
            assert!((draw.wander(beat) - draw.wander(back)).abs() < 1e-9);
        }
    }
}
