//! Modulators: shapes drawn with automation's points that repeat forever, a cycle every `length`
//! beats from the song's start, each moving any number of parameters of its track by an amount; or
//! the level of a sound moving them (see `follow`); or, on an instrument that plays each note apart,
//! one of a note's MPE expressions moving that instrument's parameters for that note alone.

use super::automation::{self, AutomationPoint};
use super::follow::Follow;
use super::ParamTarget;

/// A parameter a modulator moves, and how far: a share of the parameter's whole range, up or
/// (below zero) down, at the top of the modulator's shape.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Modulation {
    pub target: ParamTarget,
    pub amount: f32,
}

/// What moves a modulator's parameters.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// Its drawn cycle, repeating with the song.
    Cycle,
    /// The level of a sound, or its hits, 0 to 1.
    Audio,
    /// A note's pressure (aftertouch), 0 to 1.
    Pressure,
    /// A note's timbre (slide, CC 74), −1 to 1 around its middle.
    Timbre,
    /// A note's own pitch bend: the whole amount an octave up, the whole the other way an octave down.
    Pitch,
}

impl Source {
    pub const ALL: [Source; 5] = [Source::Cycle, Source::Audio, Source::Pressure, Source::Timbre, Source::Pitch];

    pub fn key(self) -> &'static str {
        match self {
            Source::Cycle => "cycle",
            Source::Audio => "audio",
            Source::Pressure => "pressure",
            Source::Timbre => "timbre",
            Source::Pitch => "pitch",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Source::Cycle => "Cycle",
            Source::Audio => "Audio",
            Source::Pressure => "Pressure",
            Source::Timbre => "Timbre",
            Source::Pitch => "Pitch",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key().eq_ignore_ascii_case(key) || s.label().eq_ignore_ascii_case(key))
    }

    /// Whether each note moves the parameters apart, rather than the song moving them all.
    pub fn per_note(self) -> bool {
        matches!(self, Source::Pressure | Source::Timbre | Source::Pitch)
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Modulator {
    /// Its own among its device's, from when it is added there (see `Device::add_modulator`).
    pub id: u32,
    /// What moves it; its cycle and what it follows are kept while something else does, for when
    /// they do again.
    pub source: Source,
    /// Beats in a cycle.
    pub length: f64,
    /// The shape over one cycle, from 0 to `length`: 0 leaves a parameter where it is, 1 moves it
    /// by the whole amount.
    pub points: Vec<AutomationPoint>,
    /// The sound it follows as an Audio modulator, and how.
    pub follow: Follow,
    pub targets: Vec<Modulation>,
}

/// The amount a parameter is mapped with to start.
pub const MAP_AMOUNT: f32 = 0.25;

/// Lengths offered for a cycle, short to long: note values from a 32nd to a half (each also dotted
/// or a triplet), then bars of `beats_per_bar`.
pub fn lengths(beats_per_bar: u32) -> Vec<super::division::Value> {
    let mut out = super::division::notes(2, 32);
    out.reverse();
    out.extend(super::division::bars(32, beats_per_bar));
    out
}

/// A cycle's length as a note value or bars where it is one, else in beats.
pub fn length_label(beats: f64, beats_per_bar: u32) -> String {
    super::division::label(beats, &lengths(beats_per_bar))
}

/// Reads a length: a note value or bars ("1/8", "1/8T", "2bars", "1 bar"), or beats.
pub fn parse_length(text: &str, beats_per_bar: u32) -> Option<f64> {
    super::division::parse(text, &lengths(beats_per_bar))
}

impl Modulator {
    /// Up and back down once a cycle.
    pub fn new(length: f64) -> Self {
        let points = vec![AutomationPoint::new(0.0, 0.0), AutomationPoint::new(length / 2.0, 1.0), AutomationPoint::new(length, 0.0)];
        Self { id: 0, source: Source::Cycle, length, points, follow: Follow::default(), targets: Vec::new() }
    }

    /// One moved by a note's `source`, with a cycle a bar of four long for if it becomes one.
    pub fn expression(source: Source, targets: Vec<Modulation>) -> Self {
        Self { source, targets, ..Self::new(4.0) }
    }

    /// One following the level of `from`, its own track's if None.
    pub fn audio(from: Option<super::AudioSource>, targets: Vec<Modulation>) -> Self {
        Self { source: Source::Audio, follow: Follow { from, ..Default::default() }, targets, ..Self::new(4.0) }
    }

    /// Where the shape is at `beat` of the song, or the sound now heard has it: nothing for one a
    /// note's expression moves, which its instrument applies to each note.
    pub fn value_at(&self, beat: f64) -> f32 {
        if self.source == Source::Audio {
            return self.follow.now.get();
        }
        if self.length <= 0.0 || self.source != Source::Cycle {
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
    fn one_an_expression_moves_moves_nothing_on_its_own() {
        let mut m = Modulator::new(4.0);
        m.source = Source::Pressure;
        assert_eq!(m.value_at(2.0), 0.0, "each note moves it, not the song");
        m.source = Source::Cycle;
        assert!((m.value_at(2.0) - 1.0).abs() < 1e-6, "its cycle kept");
        assert_eq!(Source::from_key("Timbre"), Some(Source::Timbre));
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
        assert_eq!(length_label(1.5, 4), "1/4D");
        assert_eq!(length_label(1.3, 4), "1.3 beats");
    }
}
