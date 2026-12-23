#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScaleKind {
    Major,
    Minor,
    Dorian,
    Phrygian,
    Lydian,
    Mixolydian,
    Locrian,
    HarmonicMinor,
    MelodicMinor,
    MajorPentatonic,
    MinorPentatonic,
    Blues,
}

pub const NOTE_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

impl ScaleKind {
    pub const ALL: [ScaleKind; 12] = [
        ScaleKind::Major,
        ScaleKind::Minor,
        ScaleKind::Dorian,
        ScaleKind::Phrygian,
        ScaleKind::Lydian,
        ScaleKind::Mixolydian,
        ScaleKind::Locrian,
        ScaleKind::HarmonicMinor,
        ScaleKind::MelodicMinor,
        ScaleKind::MajorPentatonic,
        ScaleKind::MinorPentatonic,
        ScaleKind::Blues,
    ];

    pub fn key(self) -> &'static str {
        match self {
            ScaleKind::Major => "major",
            ScaleKind::Minor => "minor",
            ScaleKind::Dorian => "dorian",
            ScaleKind::Phrygian => "phrygian",
            ScaleKind::Lydian => "lydian",
            ScaleKind::Mixolydian => "mixolydian",
            ScaleKind::Locrian => "locrian",
            ScaleKind::HarmonicMinor => "harmonic-minor",
            ScaleKind::MelodicMinor => "melodic-minor",
            ScaleKind::MajorPentatonic => "major-pentatonic",
            ScaleKind::MinorPentatonic => "minor-pentatonic",
            ScaleKind::Blues => "blues",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            ScaleKind::Major => "Major",
            ScaleKind::Minor => "Minor",
            ScaleKind::Dorian => "Dorian",
            ScaleKind::Phrygian => "Phrygian",
            ScaleKind::Lydian => "Lydian",
            ScaleKind::Mixolydian => "Mixolydian",
            ScaleKind::Locrian => "Locrian",
            ScaleKind::HarmonicMinor => "Harmonic Minor",
            ScaleKind::MelodicMinor => "Melodic Minor",
            ScaleKind::MajorPentatonic => "Major Pentatonic",
            ScaleKind::MinorPentatonic => "Minor Pentatonic",
            ScaleKind::Blues => "Blues",
        }
    }

    pub fn intervals(self) -> &'static [u8] {
        match self {
            ScaleKind::Major => &[0, 2, 4, 5, 7, 9, 11],
            ScaleKind::Minor => &[0, 2, 3, 5, 7, 8, 10],
            ScaleKind::Dorian => &[0, 2, 3, 5, 7, 9, 10],
            ScaleKind::Phrygian => &[0, 1, 3, 5, 7, 8, 10],
            ScaleKind::Lydian => &[0, 2, 4, 6, 7, 9, 11],
            ScaleKind::Mixolydian => &[0, 2, 4, 5, 7, 9, 10],
            ScaleKind::Locrian => &[0, 1, 3, 5, 6, 8, 10],
            ScaleKind::HarmonicMinor => &[0, 2, 3, 5, 7, 8, 11],
            ScaleKind::MelodicMinor => &[0, 2, 3, 5, 7, 9, 11],
            ScaleKind::MajorPentatonic => &[0, 2, 4, 7, 9],
            ScaleKind::MinorPentatonic => &[0, 3, 5, 7, 10],
            ScaleKind::Blues => &[0, 3, 5, 6, 7, 10],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Scale {
    pub root: u8,
    pub kind: ScaleKind,
}

impl Scale {
    pub fn mask(self) -> u16 {
        self.kind
            .intervals()
            .iter()
            .fold(0, |m, i| m | 1 << ((self.root + i) % 12))
    }

    pub fn contains(self, pitch: u8) -> bool {
        self.mask() & 1 << (pitch % 12) != 0
    }

    pub fn is_root(self, pitch: u8) -> bool {
        pitch % 12 == self.root % 12
    }

    pub fn label(self) -> String {
        format!("{} {}", NOTE_NAMES[self.root as usize % 12], self.kind.label())
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (root, kind) = text.trim().split_once([' ', ':'])?;
        let root = NOTE_NAMES.iter().position(|n| n.eq_ignore_ascii_case(root))? as u8;
        let kind = ScaleKind::from_key(kind.trim()).or_else(|| ScaleKind::ALL.into_iter().find(|k| k.label().eq_ignore_ascii_case(kind.trim())))?;
        Some(Self { root, kind })
    }
}

/// What a device that follows a scale can follow: the song's where it plays, all twelve notes, or
/// one of its own, on a root of its own.
pub fn choices() -> Vec<&'static str> {
    ["Song", "Chromatic"].into_iter().chain(ScaleKind::ALL.iter().map(|k| k.label())).collect()
}

/// The notes of the scale chosen, a bit for each of the twelve, from which of the `choices` and its
/// root and the song's scale `song` there (every note when the song has none).
pub fn mask(choice: usize, root: usize, song: u16) -> u16 {
    match choice {
        0 if song != 0 => song,
        0 | 1 => 0xFFF,
        k => ScaleKind::ALL.get(k - 2).map_or(0xFFF, |&kind| Scale { root: (root % 12) as u8, kind }.mask()),
    }
}

/// The note nearest `x` (a MIDI note number, between notes) of those in `mask`, a bit for each of the
/// twelve; the nearest of all where it has none.
pub fn nearest_note(mask: u16, x: f64) -> f64 {
    let base = x.round();
    let inside = |note: &f64| mask & 1 << (*note as i64).rem_euclid(12) != 0;
    (0..=12).flat_map(|d| [base - d as f64, base + d as f64]).filter(inside).min_by(|a, b| (a - x).abs().total_cmp(&(b - x).abs())).unwrap_or(base)
}

/// How many semitones over `note` the scale's `steps`th note over it is, or under it for fewer than
/// none, of those in `mask`. Every note being in it, there is no scale to count in: a step is a major
/// scale's on `note`, so two are a third and seven an octave all the same.
pub fn steps_from(mask: u16, note: i64, steps: i32) -> i32 {
    let (mask, note) = match mask & 0xFFF {
        0 | 0xFFF => (Scale { root: 0, kind: ScaleKind::Major }.mask(), 0),
        mask => (mask, note),
    };
    let inside = |by: i32| mask & 1 << (note + by as i64).rem_euclid(12) != 0;
    (0..steps.abs()).fold(0, |from, _| (1..=12).map(|d| from + d * steps.signum()).find(|by| inside(*by)).unwrap_or(from))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_follow_the_root() {
        let a_minor = Scale { root: 9, kind: ScaleKind::Minor };
        let c_major = Scale { root: 0, kind: ScaleKind::Major };
        assert_eq!(a_minor.mask(), c_major.mask());
        assert!(c_major.contains(64));
        assert!(!c_major.contains(61));
        assert!(a_minor.is_root(57));
        assert_eq!(Scale::parse("F# dorian"), Some(Scale { root: 6, kind: ScaleKind::Dorian }));
        assert_eq!(Scale::parse("d harmonic minor"), Some(Scale { root: 2, kind: ScaleKind::HarmonicMinor }));
    }

    #[test]
    fn the_nearest_note_is_one_of_the_scales() {
        let c_major = Scale { root: 0, kind: ScaleKind::Major }.mask();
        assert_eq!(nearest_note(c_major, 60.4), 60.0);
        assert_eq!(nearest_note(c_major, 61.2), 62.0);
        assert_eq!(nearest_note(c_major, 60.9), 60.0);
        assert_eq!(nearest_note(1 << 9, 60.0), 57.0);
        assert_eq!(nearest_note(0, 60.4), 60.0);
    }

    #[test]
    fn steps_are_counted_in_the_scale() {
        let c_major = Scale { root: 0, kind: ScaleKind::Major }.mask();
        // A third over each note of C major, and a fourth under it.
        assert_eq!([60, 62, 64, 65, 67, 69, 71].map(|n| steps_from(c_major, n, 2)), [4, 3, 3, 4, 4, 3, 3]);
        assert_eq!([60, 62, 64, 65, 67, 69, 71].map(|n| steps_from(c_major, n, -3)), [-5, -5, -5, -5, -5, -5, -6]);
        assert_eq!([7, -7, 0, 14].map(|k| steps_from(c_major, 62, k)), [12, -12, 0, 24]);
        let a_minor_pentatonic = Scale { root: 9, kind: ScaleKind::MinorPentatonic }.mask();
        assert_eq!([57, 60, 62, 64, 67].map(|n| steps_from(a_minor_pentatonic, n, 2)), [5, 4, 5, 5, 5]);
        // From a note that isn't in it, the scale's first over or under it.
        assert_eq!([1, -1].map(|k| steps_from(c_major, 61, k)), [1, -1]);
        for none in [0, 0xFFF] {
            assert_eq!([2, 4, -2, -3, 7].map(|k| steps_from(none, 61, k)), [4, 7, -3, -5, 12], "without a scale, a major scale's");
        }
    }
}
