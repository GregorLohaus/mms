//! Modulators: shapes drawn with automation's points that repeat forever, a cycle every `length`
//! beats from the song's start, each moving any number of parameters of its track by an amount.

use super::automation::{self, AutomationPoint};
use super::ParamTarget;

/// A parameter a modulator moves, and how far: a share of the parameter's whole range, up or
/// (below zero) down, at the top of the modulator's shape.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Modulation {
    pub target: ParamTarget,
    pub amount: f32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Modulator {
    /// Beats in a cycle.
    pub length: f64,
    /// The shape over one cycle, from 0 to `length`: 0 leaves a parameter where it is, 1 moves it
    /// by the whole amount.
    pub points: Vec<AutomationPoint>,
    pub targets: Vec<Modulation>,
}

/// The amount a parameter is mapped with to start.
pub const MAP_AMOUNT: f32 = 0.25;

/// Lengths offered for a cycle: a name, then quarter notes, or bars where the flag is set.
pub const LENGTHS: [(&str, f64, bool); 14] = [
    ("1/32", 0.125, false),
    ("1/16T", 1.0 / 6.0, false),
    ("1/16", 0.25, false),
    ("1/8T", 1.0 / 3.0, false),
    ("1/8", 0.5, false),
    ("1/4T", 2.0 / 3.0, false),
    ("1/4", 1.0, false),
    ("1/2", 2.0, false),
    ("1 bar", 1.0, true),
    ("2 bars", 2.0, true),
    ("4 bars", 4.0, true),
    ("8 bars", 8.0, true),
    ("16 bars", 16.0, true),
    ("32 bars", 32.0, true),
];

/// A length's beats: bars count `beats_per_bar` each.
pub fn length_beats(index: usize, beats_per_bar: u32) -> f64 {
    let (_, n, bars) = LENGTHS[index.min(LENGTHS.len() - 1)];
    if bars { n * beats_per_bar as f64 } else { n }
}

/// A cycle's length as a note value or bars where it is one, else in beats.
pub fn length_label(beats: f64, beats_per_bar: u32) -> String {
    match (0..LENGTHS.len()).find(|&i| (length_beats(i, beats_per_bar) - beats).abs() < 1e-9) {
        Some(i) => LENGTHS[i].0.to_string(),
        None => format!("{} beats", (beats * 1000.0).round() / 1000.0),
    }
}

/// Reads a length: a note value or bars as `LENGTHS` names them ("1/8", "2bars", "1 bar"), or beats.
pub fn parse_length(text: &str, beats_per_bar: u32) -> Option<f64> {
    let squash = |s: &str| s.replace(' ', "").to_lowercase();
    let wanted = squash(text);
    if let Some(i) = LENGTHS.iter().position(|(l, _, _)| squash(l) == wanted || squash(l).trim_end_matches('s') == wanted.trim_end_matches('s')) {
        return Some(length_beats(i, beats_per_bar));
    }
    text.trim().parse::<f64>().ok().filter(|b| *b > 0.0 && b.is_finite())
}

impl Modulator {
    /// Up and back down once a cycle.
    pub fn new(length: f64) -> Self {
        let points = vec![AutomationPoint::new(0.0, 0.0), AutomationPoint::new(length / 2.0, 1.0), AutomationPoint::new(length, 0.0)];
        Self { length, points, targets: Vec::new() }
    }

    /// Where the shape is at `beat` of the song.
    pub fn value_at(&self, beat: f64) -> f32 {
        if self.length <= 0.0 {
            return 0.0;
        }
        automation::value_at(&self.points, beat.rem_euclid(self.length)).unwrap_or(0.0)
    }

    /// How far into its cycle the modulator is at `beat`, from 0 to 1.
    pub fn phase(&self, beat: f64) -> f64 {
        if self.length <= 0.0 { 0.0 } else { beat.rem_euclid(self.length) / self.length }
    }

    /// Makes a cycle `length` beats long, the shape stretched along with it.
    pub fn set_length(&mut self, length: f64) {
        if length <= 0.0 || !length.is_finite() {
            return;
        }
        let k = length / self.length.max(1e-9);
        for p in &mut self.points {
            p.beat = (p.beat * k).min(length);
        }
        self.length = length;
    }

    pub fn amount(&self, target: ParamTarget) -> Option<f32> {
        self.targets.iter().find(|m| m.target == target).map(|m| m.amount)
    }

    /// Moves `target` by `amount`, mapping it if it wasn't; an amount of 0 unmaps it.
    pub fn set_amount(&mut self, target: ParamTarget, amount: f32) {
        let amount = amount.clamp(-1.0, 1.0);
        match self.targets.iter_mut().find(|m| m.target == target) {
            Some(m) => m.amount = amount,
            None => self.targets.push(Modulation { target, amount }),
        }
    }

    pub fn unmap(&mut self, target: ParamTarget) {
        self.targets.retain(|m| m.target != target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modulators_repeat_their_shape_from_the_songs_start() {
        let m = Modulator::new(4.0);
        assert_eq!(m.value_at(0.0), 0.0);
        assert!((m.value_at(2.0) - 1.0).abs() < 1e-6);
        assert!((m.value_at(1.0) - 0.5).abs() < 1e-6);
        assert!((m.value_at(9.0) - m.value_at(1.0)).abs() < 1e-6, "cycle after cycle");
        assert!((m.value_at(-3.0) - m.value_at(1.0)).abs() < 1e-6, "before the start too");
        assert!((m.phase(5.0) - 0.25).abs() < 1e-9);
    }

    #[test]
    fn a_longer_cycle_stretches_the_shape() {
        let mut m = Modulator::new(4.0);
        m.set_length(8.0);
        assert_eq!(m.points.iter().map(|p| p.beat).collect::<Vec<_>>(), vec![0.0, 4.0, 8.0]);
        assert!((m.value_at(4.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn lengths_read_as_note_values_or_bars() {
        assert_eq!(parse_length("1/8", 4), Some(0.5));
        assert_eq!(parse_length("2bars", 3), Some(6.0));
        assert_eq!(parse_length("1 bar", 4), Some(4.0));
        assert_eq!(parse_length("1bars", 4), Some(4.0));
        assert_eq!(parse_length("1.5", 4), Some(1.5));
        assert_eq!(length_label(8.0, 4), "2 bars");
        assert_eq!(length_label(1.0 / 3.0, 4), "1/8T");
        assert_eq!(length_label(1.5, 4), "1.5 beats");
    }
}
