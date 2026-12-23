//! The Strum: a chord's notes one after the other, as a hand goes over strings. Its parameters, and
//! when each string is struck and how hard, for the device and for its picture.

use super::device::Curve;
use super::fretboard::{self, STRINGS, TUNINGS};
use super::note_ops::Direction;
use super::{Param, division, seconds_to_beats};
use crate::audio::dsp::bent;

/// Which way the hand goes: from the lowest note up, down, by turns, or in no order.
pub const DIRECTION: usize = 0;
/// How long it takes, in ms, or as a note value with Sync on.
pub const TIME: usize = 1;
pub const SYNC: usize = 2;
pub const DIVISION: usize = 3;
pub const FEEL: usize = 4;
/// Whether it speeds up as it goes (above 0) or slows down.
pub const CURVE: usize = 5;
/// How much softer the last note is than the first (below 0), or the first than the last.
pub const VELOCITY: usize = 6;
/// How far apart notes may start and still be one chord. A key waits this long for the others.
pub const WITHIN: usize = 7;
/// Which of the strings falls on the beat.
pub const BEAT: usize = 8;
/// Whether the notes end together or each as much later as it came.
pub const RELEASE: usize = 9;
/// By turns, how often the hand turns: it goes up over a chord on one of these from the bar's start
/// and down on the next.
pub const TURNS: usize = 10;
/// The strings the chord is laid over, by their tuning, or none: its notes are played as they are.
/// And the fret the hand is at.
pub const TUNING: usize = 11;
pub const POSITION: usize = 12;

pub const BEATS: [&str; 2] = ["First Note", "Last Note"];
pub const RELEASES: [&str; 2] = ["Together", "In Turn"];
pub const EVERY: [(&str, f64); 7] = [("1/2", 2.0), ("1/4", 1.0), ("1/4T", 2.0 / 3.0), ("1/8", 0.5), ("1/8T", 1.0 / 3.0), ("1/16", 0.25), ("1/16T", 1.0 / 6.0)];
/// The note values it takes, a half note to a 64th.
const LONGEST: u32 = 2;
const SHORTEST: u32 = 64;
/// How many times faster the hand is at one end than at the other with the Curve all the way: e to it.
const BEND: f64 = 3.0;

pub fn params() -> Vec<Param> {
    let tunings: Vec<&str> = std::iter::once("As Played").chain(TUNINGS.iter().map(|t| t.0)).collect();
    let feels: Vec<&str> = division::Feel::ALL.iter().map(|f| f.label()).collect();
    let values: Vec<String> = division::notes(LONGEST, SHORTEST).into_iter().map(|v| v.name).collect();
    vec![
        Param::choice("Direction", &Direction::ALL.map(Direction::strum_label), 2),
        Param::with_curve("Time", 0.0, 500.0, 60.0, "ms", Curve::Square),
        Param::choice("Sync", &["Off", "On"], 0),
        Param::choice("Division", &values, 4),
        Param::choice("Feel", &feels, 0),
        Param::new("Curve", -100.0, 100.0, 0.0, "%"),
        Param::new("Velocity", -100.0, 100.0, -20.0, "%"),
        Param::new("Within", 0.0, 100.0, 30.0, "ms"),
        Param::choice("On the Beat", &BEATS, 0),
        Param::choice("Release", &RELEASES, 0),
        Param::choice("Turns Every", &EVERY.map(|e| e.0), 3),
        Param::choice("Strings", &tunings, 0),
        Param::with_curve("Position", 0.0, fretboard::HIGHEST as f32, 0.0, "", Curve::Steps),
    ]
}

/// What the parameters come to at a tempo, times in beats.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Hand {
    pub direction: Direction,
    pub time: f64,
    pub curve: f64,
    pub tilt: f64,
    pub within: f64,
    /// The last note falls on the beat rather than the first.
    pub ends_on_beat: bool,
    pub in_turn: bool,
    pub every: f64,
    pub tuning: Option<[u8; STRINGS]>,
    pub position: u8,
}

/// One note of a chord as it is struck.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Stroke {
    /// Which of the chord's notes it plays, and the pitch it does at.
    pub note: usize,
    pub pitch: u8,
    /// The string it is on, from the lowest.
    pub string: usize,
    /// How long after the first it is struck, in beats.
    pub after: f64,
    /// How loud, as a share of its note's.
    pub level: f64,
}

impl Hand {
    /// From the real values of the parameters. For the audio thread too: it allocates nothing.
    pub fn new(params: &[f32], tempo: f64) -> Self {
        let p = |i: usize, fallback: f32| params.get(i).copied().unwrap_or(fallback);
        let pick = |i: usize, fallback: f32| p(i, fallback).round().max(0.0) as usize;
        let ms = |i: usize, fallback: f32| seconds_to_beats(p(i, fallback).max(0.0) as f64 / 1000.0, tempo);
        Self {
            direction: Direction::ALL[pick(DIRECTION, 2.0).min(3)],
            time: if p(SYNC, 0.0) >= 0.5 { division::beats(LONGEST, SHORTEST, pick(DIVISION, 4.0), pick(FEEL, 0.0)) } else { ms(TIME, 60.0) },
            curve: (p(CURVE, 0.0) as f64 / 100.0).clamp(-1.0, 1.0),
            tilt: (p(VELOCITY, -20.0) as f64 / 100.0).clamp(-1.0, 1.0),
            within: ms(WITHIN, 30.0),
            ends_on_beat: p(BEAT, 0.0) >= 0.5,
            in_turn: p(RELEASE, 0.0) >= 0.5,
            every: EVERY[pick(TURNS, 3.0).min(EVERY.len() - 1)].1,
            tuning: pick(TUNING, 0.0).checked_sub(1).map(|t| TUNINGS[t.min(TUNINGS.len() - 1)].1),
            position: p(POSITION, 0.0).round().clamp(0.0, fretboard::HIGHEST as f32) as u8,
        }
    }

    /// Whether it leaves every note as it is.
    pub fn rests(&self) -> bool {
        self.time <= 0.0 && self.tilt == 0.0 && self.tuning.is_none()
    }

    /// How far ahead of a chord's first note it has to know the chord, in beats: all that may belong
    /// to it, and the whole way over the strings where that is over by the beat.
    pub fn ahead(&self) -> f64 {
        if self.rests() { 0.0 } else { self.within + if self.ends_on_beat { self.time } else { 0.0 } }
    }

    /// Whether a chord written `beat` beats into a bar of `bar` is one the hand goes down over, by
    /// turns: on every other `every`, the nearest, the first of them up.
    pub fn turned(&self, beat: f64, bar: f64) -> bool {
        let step = (beat / self.every).round();
        // Just before the next bar it is that one's first.
        step * self.every < bar - 1e-6 && step.rem_euclid(2.0) == 1.0
    }

    /// When and how hard each note of `chord` is struck, its pitches from the lowest up, into `out` in
    /// the order they are; `turned` for the chords the hand goes the other way over by turns, `random`
    /// (0 to 1) for no order.
    pub fn strokes(&self, chord: &[u8], turned: bool, random: impl FnMut() -> f64, out: &mut Vec<Stroke>) {
        out.clear();
        let stroke = |note: usize, pitch: u8, string: usize| Stroke { note, pitch, string, after: 0.0, level: 1.0 };
        let one = chord.iter().all(|p| p % 12 == chord[0] % 12);
        let strings = match self.tuning.filter(|_| !one) {
            Some(open) => {
                let frets = fretboard::grip(chord, &open, self.position);
                for (string, fret) in frets.into_iter().enumerate() {
                    let Some(pitch) = fret.map(|f| open[string] + f) else { continue };
                    // It is the string of the nearest of its notes in the chord, which ends it; of a key
                    // struck twice, the later.
                    let same = chord.iter().enumerate().filter(|(_, p)| *p % 12 == pitch % 12);
                    if let Some((note, _)) = same.rev().min_by_key(|(_, p)| p.abs_diff(pitch)) {
                        out.push(stroke(note, pitch, string));
                    }
                }
                STRINGS
            }
            None => {
                let mut strings = 0;
                for (i, pitch) in chord.iter().enumerate() {
                    // One pitch played twice is on one string.
                    strings += (i == 0 || chord[i - 1] != *pitch) as usize;
                    out.push(stroke(i, *pitch, strings - 1));
                }
                strings
            }
        };
        let Some(last) = out.len().checked_sub(1) else { return };
        // How far the hand has come, over all the strings, as it gets to each in turn.
        let across = (strings.max(2) - 1) as f64;
        let down = self.direction.down(turned);
        let mut order = [0f64; 128];
        for (k, x) in order[..=last].iter_mut().enumerate() {
            *x = if down { (strings - 1 - out[last - k].string) as f64 } else { out[k].string as f64 } / across;
        }
        self.direction.strike(out, turned, random);
        let (first, whole) = (order[0], order[last] - order[0]);
        for (stroke, x) in out.iter_mut().zip(order) {
            stroke.after = self.time * (self.at(x) - self.at(first));
            let y = if whole > 0.0 { (x - first) / whole } else { 0.0 };
            // The loudest is as loud as it was played, so none is held back by going past full.
            stroke.level = 1.0 - if whole <= 0.0 { 0.0 } else if self.tilt > 0.0 { self.tilt * (1.0 - y) } else { -self.tilt * y };
        }
    }

    /// How far through the strum the hand is once it is `x` (0 to 1) of the way over the strings.
    fn at(&self, x: f64) -> f64 {
        bent(x, BEND * self.curve)
    }

    /// When the hand is at `string` of `strings`, which may be between two, in beats after the
    /// string `from` it struck first.
    pub fn reaches(&self, string: f64, from: f64, strings: usize) -> f64 {
        let across = (strings.max(2) - 1) as f64;
        // Coming down, it starts over the highest.
        let x = |s: f64| if string < from { (across - s) / across } else { s / across };
        self.time * (self.at(x(string)) - self.at(x(from)))
    }

    /// Where a note ends that was held for `length` and let go at `end`, struck at `struck` in a chord
    /// whose last note is at `last`. In turn each lasts as long as it was held. Together all end where
    /// they were let go, though not before the last has sounded for half as long.
    pub fn end(&self, struck: f64, last: f64, end: f64, length: f64) -> f64 {
        if self.in_turn { struck + length } else { end.max(last + length / 2.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hand(set: &[(usize, f32)]) -> Hand {
        let mut values: Vec<f32> = params().iter().map(|p| p.denormalize(p.value)).collect();
        for (i, v) in [(DIRECTION, 0.0), (TIME, 90.0), (VELOCITY, 0.0)].iter().chain(set) {
            values[*i] = *v;
        }
        // A beat a second, so its times are in seconds.
        Hand::new(&values, 60.0)
    }

    fn strokes(hand: &Hand, chord: &[u8]) -> Vec<Stroke> {
        let mut out = Vec::new();
        hand.strokes(chord, false, || 0.3, &mut out);
        out
    }

    fn times(strokes: &[Stroke]) -> Vec<(u8, f64)> {
        strokes.iter().map(|s| (s.pitch, (s.after * 1e4).round() / 1e4)).collect()
    }

    #[test]
    fn the_hand_goes_over_the_notes_up_or_down_speeding_up_or_slowing_down() {
        let chord = [48, 52, 55, 60];
        assert_eq!(times(&strokes(&hand(&[]), &chord)), [(48, 0.0), (52, 0.03), (55, 0.06), (60, 0.09)]);
        assert_eq!(times(&strokes(&hand(&[(DIRECTION, 1.0)]), &chord)), [(60, 0.0), (55, 0.03), (52, 0.06), (48, 0.09)]);
        for (curve, faster) in [(50.0, true), (-50.0, false)] {
            let at: Vec<f64> = strokes(&hand(&[(CURVE, curve)]), &chord).iter().map(|s| s.after).collect();
            assert!((at[3] - 0.09).abs() < 1e-6, "as long all the same");
            assert_eq!(at[1] - at[0] > at[2] - at[1] && at[2] - at[1] > at[3] - at[2], faster, "{at:?}");
        }
        // One note twice is on one string.
        assert_eq!(times(&strokes(&hand(&[]), &[48, 48, 60])), [(48, 0.0), (48, 0.0), (60, 0.09)]);
        assert_eq!(times(&strokes(&hand(&[]), &[48])), [(48, 0.0)]);
        assert!(strokes(&hand(&[]), &[]).is_empty());
        // A note value, whatever the tempo: a 32nd is an eighth of a beat.
        assert_eq!(hand(&[(SYNC, 1.0)]).time, 0.125);
    }

    #[test]
    fn velocity_softens_one_end_and_leaves_the_other_as_it_was() {
        let levels = |tilt: f32| strokes(&hand(&[(VELOCITY, tilt)]), &[48, 52, 55]).iter().map(|s| (s.level * 100.0).round()).collect::<Vec<_>>();
        assert_eq!(levels(-40.0), [100.0, 80.0, 60.0]);
        assert_eq!(levels(40.0), [60.0, 80.0, 100.0]);
        assert_eq!(levels(0.0), [100.0; 3]);
    }

    #[test]
    fn a_string_left_out_is_passed_over_all_the_same() {
        // C on six strings: the low E left out, so it takes four fifths of the way.
        let hand = hand(&[(TUNING, 1.0)]);
        let c = strokes(&hand, &[60, 64, 67]);
        assert_eq!(times(&c), [(48, 0.0), (52, 0.018), (55, 0.036), (60, 0.054), (64, 0.072)]);
        assert_eq!(c.iter().map(|s| s.note).collect::<Vec<_>>(), [0, 1, 2, 0, 1], "each string of the note it is");
        for stroke in &c {
            assert!((hand.reaches(stroke.string as f64, 1.0, STRINGS) - stroke.after).abs() < 1e-9, "the way drawn is the one taken");
        }
    }
}
