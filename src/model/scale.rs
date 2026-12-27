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

    /// Where `pitch`, written in C in a scale of the notes `written`, is in this one: the same step
    /// of it, as much over or under it as it was. A scale of another size has no such step, and
    /// takes its note nearest to where the pitch is from its own root.
    pub fn takes(self, pitch: u8, written: &[u8]) -> Option<u8> {
        let (octave, over) = (pitch as i32 / 12 * 12, pitch as i32 % 12);
        // To the root the shorter way.
        let root = octave + (self.root as i32 + 5) % 12 - 5;
        let own = self.kind.intervals();
        if own.len() != written.len() {
            let moved = u8::try_from(root + over).ok().filter(|p| *p < 128)?;
            return crate::audio::note_fx::snap_to_scale(moved, self.mask(), 0);
        }
        let step = written.iter().rposition(|w| *w as i32 <= over)?;
        u8::try_from(root + own[step] as i32 + over - written[step] as i32).ok().filter(|p| *p < 128)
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

/// `pitch` so many `steps` up the scale of the notes in `mask` (down, below 0), wherever that is:
/// past the keys' ends too. From a note that isn't in it the first step is to the next that is.
pub fn stepped(pitch: i32, steps: i32, mask: u16) -> i32 {
    let mask = if mask & 0xFFF == 0 { 0xFFF } else { mask & 0xFFF };
    let count = mask.count_ones() as i32;
    let (mut at, way) = (pitch + 12 * (steps / count), steps.signum());
    for _ in 0..(steps % count).abs() {
        at += way;
        while mask & 1 << at.rem_euclid(12) == 0 {
            at += way;
        }
    }
    // Whole octaves alone leave a note outside of it there.
    while steps != 0 && mask & 1 << at.rem_euclid(12) == 0 {
        at -= way;
    }
    at
}

/// `pitch` as a key: past either end of them it comes back by octaves.
pub fn onto_keys(pitch: i32) -> u8 {
    let past = if pitch > 127 { pitch - 127 } else { -pitch };
    let octaves = (past.max(0) + 11) / 12;
    (pitch - pitch.signum() * 12 * octaves) as u8
}

/// The note nearest `x` (a MIDI note number, between notes) of those in `mask`, a bit for each of the
/// twelve; the nearest of all where it has none.
pub fn nearest_note(mask: u16, x: f64) -> f64 {
    let base = x.round();
    let inside = |note: &f64| mask & 1 << (*note as i64).rem_euclid(12) != 0;
    (0..=12).flat_map(|d| [base - d as f64, base + d as f64]).filter(inside).min_by(|a, b| (a - x).abs().total_cmp(&(b - x).abs())).unwrap_or(base)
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
    fn steps_follow_a_scale_and_what_leaves_the_keys_comes_back() {
        let c_major = Scale { root: 0, kind: ScaleKind::Major }.mask();
        assert_eq!([0, 1, 2, 7, 9, -1, -8].map(|s| stepped(60, s, c_major)), [60, 62, 64, 72, 76, 59, 47]);
        assert_eq!([1, 2, -1, 7, 8, -7].map(|s| stepped(61, s, c_major)), [62, 64, 60, 72, 74, 50], "from outside of it, into it");
        assert_eq!([5, -30].map(|s| stepped(61, s, 0)), [66, 31], "no scale is every note");
        assert_eq!([0, 127, 128, 139, 140, 200, -1, -12, -13].map(onto_keys), [0, 127, 116, 127, 116, 116, 11, 0, 11]);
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
}
