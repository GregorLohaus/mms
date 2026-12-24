//! The Note Echo: every note again and again, each time later, softer or louder, higher or lower,
//! shorter or longer. `audio::note_echo` plays the echoes and its editor draws them, both from here.

use super::device::Curve;
use super::division::Timing;
use super::{NOTE_NAMES, Param, scale};

pub const TIME: usize = 0;
pub const SYNC: usize = 1;
pub const DIVISION: usize = 2;
pub const FEEL: usize = 3;
/// How many echoes there are, unless they go on until they are too quiet.
pub const REPEATS: usize = 4;
pub const UNTIL: usize = 5;
/// What each is of the one before it: how hard it is struck, how long it is and how long after it.
pub const VELOCITY: usize = 6;
pub const LENGTH: usize = 7;
pub const SPACING: usize = 8;
/// How far each is from the one before it, in notes of the scale (see `scale::choices`) on its root:
/// semitones, of all twelve. As many octaves from the note played as the range has, they start over.
pub const TRANSPOSE: usize = 9;
pub const SCALE: usize = 10;
pub const ROOT: usize = 11;
pub const RANGE: usize = 12;
/// Whether the note played is heard too.
pub const THROUGH: usize = 13;
/// The most echoes that sound at once.
pub const MOST: usize = 14;

pub const TIMING: Timing = Timing { time: TIME, sync: SYNC, division: DIVISION, feel: FEEL };
pub const UNTILS: [&str; 2] = ["Counted", "Too Quiet"];
pub const TOO_QUIET: usize = 1;

/// However loud they stay, a note has no more echoes than this.
pub const MOST_REPEATS: usize = 128;
/// Softer than this an echo isn't heard, and no more come: 2 of MIDI's 127.
pub const QUIET: f32 = 2.0 / 127.0;
/// Echoes closer together than this, in seconds, run into one; gathering, they end there.
const CLOSEST: f64 = 0.008;
/// The furthest apart echoes spread, and the longest they grow, in beats, unless they started so.
const FURTHEST: f64 = 32.0;
/// The shortest they get, in beats.
const SHORTEST: f64 = 1.0 / 64.0;

pub fn params() -> Vec<Param> {
    vec![
        Param::with_curve("Time", 10.0, 2000.0, 375.0, "ms", Curve::Log),
        Param::choice("Sync", &["Off", "On"], 1),
        Param::choice("Division", &super::device::note_value_names(), 3),
        Param::choice("Feel", &super::device::feel_names(), 0),
        Param::with_curve("Repeats", 1.0, 32.0, 4.0, "", Curve::Steps),
        Param::choice("Until", &UNTILS, 0),
        Param::new("Velocity", 10.0, 150.0, 70.0, "%"),
        Param::with_curve("Length", 25.0, 400.0, 100.0, "%", Curve::Log),
        Param::with_curve("Spacing", 50.0, 200.0, 100.0, "%", Curve::Log),
        Param::with_curve("Transpose", -24.0, 24.0, 0.0, "", Curve::Steps),
        Param::choice("Scale", &scale::choices(), 1),
        Param::choice("Root", &NOTE_NAMES, 0),
        Param::with_curve("Range", 1.0, 8.0, 8.0, "oct", Curve::Steps),
        Param::choice("Let Through", &["Off", "On"], 1),
        Param::with_curve("Most Echoes", 1.0, 64.0, 16.0, "", Curve::Steps),
    ]
}

/// How it echoes, from the real values of its parameters and the song's scale (0 for none).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    /// How long after the note its first echo is: a note value in beats, or milliseconds.
    pub beats: Option<f64>,
    pub ms: f64,
    pub repeats: usize,
    pub until_quiet: bool,
    pub velocity: f64,
    pub length: f64,
    pub spacing: f64,
    pub transpose: i32,
    pub scale: u16,
    pub range: i32,
    pub through: bool,
    pub most: usize,
}

impl Settings {
    pub fn read(params: &[f32], song: u16) -> Self {
        let p = |i: usize, fallback: f32| params.get(i).copied().unwrap_or(fallback);
        let count = |i: usize, fallback: f32, most: usize| (p(i, fallback).round().max(0.0) as usize).min(most);
        Self {
            beats: TIMING.beats(params),
            ms: p(TIME, 375.0).max(1.0) as f64,
            repeats: count(REPEATS, 4.0, MOST_REPEATS),
            until_quiet: count(UNTIL, 0.0, 1) == TOO_QUIET,
            velocity: (p(VELOCITY, 70.0) as f64 / 100.0).clamp(0.0, 2.0),
            length: (p(LENGTH, 100.0) as f64 / 100.0).clamp(0.01, 4.0),
            spacing: (p(SPACING, 100.0) as f64 / 100.0).clamp(0.1, 4.0),
            transpose: p(TRANSPOSE, 0.0).round() as i32,
            scale: scale::mask(count(SCALE, 1.0, 64), count(ROOT, 0.0, 11), song),
            range: p(RANGE, 8.0).round().max(1.0) as i32,
            through: p(THROUGH, 1.0) >= 0.5,
            most: count(MOST, 16.0, 128).max(1),
        }
    }

    /// How long after the one before it echo `k` (from 1) of a note struck at `velocity` comes, in
    /// beats at `tempo`; none when there is no such echo.
    pub fn gap(&self, k: usize, velocity: f32, tempo: f64) -> Option<f64> {
        if k > if self.until_quiet { MOST_REPEATS } else { self.repeats } || self.velocity(k, velocity) < QUIET {
            return None;
        }
        let first = self.beats.unwrap_or_else(|| super::seconds_to_beats(self.ms / 1000.0, tempo));
        let gap = (first * self.spacing.powi(k as i32 - 1)).min(first.max(FURTHEST));
        (k == 1 || super::beats_to_seconds(gap, tempo) >= CLOSEST).then_some(gap)
    }

    /// How hard echo `k` of a note struck at `velocity` is.
    pub fn velocity(&self, k: usize, velocity: f32) -> f32 {
        (velocity as f64 * self.velocity.powi(k as i32)).min(1.0) as f32
    }

    /// How long echo `k` of a note `length` beats long is.
    pub fn length(&self, k: usize, length: f64) -> f64 {
        (length * self.length.powi(k as i32)).min(length.max(FURTHEST)).max(SHORTEST.min(length))
    }

    /// The key echo `k` of `pitch` plays.
    pub fn pitch(&self, k: usize, pitch: u8) -> u8 {
        let from = pitch as i32;
        let by = scale::stepped(from, self.transpose * k as i32, self.scale) - from;
        let reach = 12 * self.range;
        // Past its range it starts over, whole octaves back, on the same note.
        let within = (by.abs() - 1).rem_euclid(reach) + 1;
        scale::onto_keys(from + if by == 0 { 0 } else { by.signum() * within })
    }

    /// The echoes of a note `length` beats long: when each comes after it, in beats, how long it is,
    /// its key and its velocity.
    pub fn echoes(&self, pitch: u8, velocity: f32, length: f64, tempo: f64) -> Vec<(f64, f64, u8, f32)> {
        let mut at = 0.0;
        let all = (1..).map_while(|k| {
            at += self.gap(k, velocity, tempo)?;
            Some((at, self.length(k, length), self.pitch(k, pitch), self.velocity(k, velocity)))
        });
        all.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(values: &[(usize, f32)]) -> Settings {
        let mut all: Vec<f32> = params().iter().map(|p| p.denormalize(p.value)).collect();
        for (i, v) in values {
            all[*i] = *v;
        }
        Settings::read(&all, 0)
    }

    #[test]
    fn echoes_fall_away_by_their_shares_and_stop_when_counted_or_too_quiet() {
        let four = set(&[(LENGTH, 50.0), (SPACING, 200.0)]).echoes(60, 0.8, 1.0, 120.0);
        let starts: Vec<f64> = four.iter().map(|e| e.0).collect();
        assert_eq!(starts, [0.5, 1.5, 3.5, 7.5]);
        assert_eq!(four.iter().map(|e| e.1).collect::<Vec<_>>(), [0.5, 0.25, 0.125, 0.0625]);
        assert!(four.iter().zip([0.56, 0.392, 0.2744, 0.19208]).all(|(e, v)| (e.3 - v).abs() < 1e-5), "{four:?}");
        let quiet = set(&[(UNTIL, 1.0)]).echoes(60, 0.8, 1.0, 120.0);
        assert_eq!(quiet.len(), 11, "0.8 × 0.7¹¹ is still over 2 of 127, 0.7¹² isn't");
        assert_eq!(set(&[(UNTIL, 1.0), (VELOCITY, 130.0)]).echoes(60, 0.8, 1.0, 120.0).len(), MOST_REPEATS, "rising they end all the same");
        // Gathering to a half each, from a beat at 120: 500 ms, 250, 125, 62, 31, 16 and then too close.
        assert_eq!(set(&[(REPEATS, 32.0), (VELOCITY, 100.0), (SPACING, 50.0), (DIVISION, 2.0)]).echoes(60, 0.8, 1.0, 120.0).len(), 6);
    }

    #[test]
    fn a_free_time_is_milliseconds_and_a_note_value_beats() {
        let at = |values: &[(usize, f32)], tempo: f64| set(values).echoes(60, 0.8, 1.0, tempo)[0].0;
        assert_eq!([at(&[(FEEL, 1.0)], 90.0), at(&[(FEEL, 1.0)], 180.0)], [0.75, 0.75]);
        assert!((at(&[(SYNC, 0.0), (TIME, 500.0)], 90.0) - 0.75).abs() < 1e-9);
        assert!((at(&[(SYNC, 0.0), (TIME, 500.0)], 180.0) - 1.5).abs() < 1e-9);
    }

    #[test]
    fn echoes_climb_the_scale_and_start_over_past_their_range() {
        let pitches = |values: &[(usize, f32)], from: u8| set(&[values, &[(REPEATS, 6.0), (VELOCITY, 100.0)]].concat()).echoes(from, 0.8, 1.0, 120.0).iter().map(|e| e.2).collect::<Vec<_>>();
        assert_eq!(pitches(&[(TRANSPOSE, 7.0), (RANGE, 1.0)], 60), [67, 62, 69, 64, 71, 66]);
        assert_eq!(pitches(&[(TRANSPOSE, -12.0), (RANGE, 2.0)], 60), [48, 36, 48, 36, 48, 36]);
        assert_eq!(pitches(&[(TRANSPOSE, 12.0)], 100), [112, 124, 124, 124, 124, 124], "the last C or so the keys have");
        // Thirds of C major, from C.
        assert_eq!(pitches(&[(TRANSPOSE, 2.0), (SCALE, 2.0)], 60), [64, 67, 71, 74, 77, 81]);
    }
}
