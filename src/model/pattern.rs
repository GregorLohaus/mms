//! A step sequencer's pattern, as a 303-style bass line plays it: up to `MAX` steps, each a note,
//! a tie holding the note before on, or a rest, and each note maybe accented or sliding into the
//! next.

/// How a step plays.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Play {
    #[default]
    Note,
    /// Holds the note before on through this step.
    Tie,
    Rest,
}

impl Play {
    pub fn key(self) -> &'static str {
        match self {
            Play::Note => "note",
            Play::Tie => "tie",
            Play::Rest => "rest",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [Play::Note, Play::Tie, Play::Rest].into_iter().find(|p| p.key() == key)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Step {
    /// The MIDI note; kept on a rest or a tie, so switching it back to a note brings it back.
    pub note: u8,
    pub play: Play,
    /// Louder, with a sharper filter sweep.
    pub accent: bool,
    /// Glides into the next note without striking it again.
    pub slide: bool,
}

impl Step {
    pub const fn note(note: u8) -> Self {
        Self { note, play: Play::Note, accent: false, slide: false }
    }

    pub const fn rest(note: u8) -> Self {
        Self { note, play: Play::Rest, accent: false, slide: false }
    }

    pub const fn accented(self) -> Self {
        Self { accent: true, ..self }
    }

    pub const fn sliding(self) -> Self {
        Self { slide: true, ..self }
    }
}

impl Default for Step {
    fn default() -> Self {
        Self::rest(Pattern::ROOT)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Pattern {
    /// How many of the steps play before it starts again.
    pub length: usize,
    /// Every step there can be; those past the length are kept for when it grows again.
    pub steps: [Step; Pattern::MAX],
}

impl Pattern {
    pub const MAX: usize = 32;
    /// The note a pattern is written around; held keys transpose it by how far they are from C3.
    pub const ROOT: u8 = 36;

    /// A bar of a classic acid line to start from.
    pub fn starter() -> Self {
        let c = Self::ROOT;
        let line = [
            Step::note(c).accented(),
            Step::note(c),
            Step::note(c + 12).sliding(),
            Step::note(c),
            Step::rest(c),
            Step::note(c + 10).accented(),
            Step::note(c),
            Step::note(c + 3).sliding(),
            Step::note(c + 5),
            Step::note(c),
            Step::note(c + 12).accented().sliding(),
            Step::note(c + 15),
            Step::rest(c),
            Step::note(c + 7).accented(),
            Step::note(c + 3),
            Step::note(c).sliding(),
        ];
        Self::from_steps(&line)
    }

    pub fn from_steps(steps: &[Step]) -> Self {
        let mut pattern = Self { length: steps.len().clamp(1, Self::MAX), steps: [Step::default(); Self::MAX] };
        pattern.steps[..pattern.length].copy_from_slice(&steps[..pattern.length]);
        pattern
    }

    /// The steps that play.
    pub fn playing(&self) -> &[Step] {
        &self.steps[..self.length.clamp(1, Self::MAX)]
    }

    pub fn set_length(&mut self, length: usize) {
        self.length = length.clamp(1, Self::MAX);
    }

    /// Every step a rest, at the root.
    pub fn clear(&mut self) {
        self.steps = [Step::default(); Self::MAX];
    }

    /// Moves the playing steps `by` places later, the last ones coming round to the start.
    pub fn shift(&mut self, by: isize) {
        let n = self.length.clamp(1, Self::MAX);
        self.steps[..n].rotate_right(by.rem_euclid(n as isize) as usize);
    }

    /// Moves every note by `semitones`, keeping them in MIDI's range.
    pub fn transpose(&mut self, semitones: i32) {
        for s in &mut self.steps {
            s.note = (s.note as i32 + semitones).clamp(0, 127) as u8;
        }
    }

    /// A new line from `seed`: notes of a minor scale over two octaves from the root, with rests,
    /// ties, accents and slides scattered through it.
    pub fn randomize(&mut self, seed: u64) {
        const SCALE: [u8; 8] = [0, 3, 5, 7, 10, 12, 15, 19];
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        for i in 0..self.length.clamp(1, Self::MAX) {
            let note = Self::ROOT + SCALE[(next() * next() * SCALE.len() as f64) as usize % SCALE.len()];
            let roll = next();
            let play = if i == 0 || roll < 0.72 { Play::Note } else if roll < 0.86 { Play::Rest } else { Play::Tie };
            self.steps[i] = Step { note, play, accent: next() < 0.25, slide: next() < 0.2 };
        }
    }
}

impl Default for Pattern {
    fn default() -> Self {
        Self::starter()
    }
}

/// A seed for a new random line, from the clock.
pub fn fresh_seed() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64)
}

/// A note's name, as the editor and socket write it: C3 is MIDI 60.
pub fn note_name(note: u8) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    format!("{}{}", NAMES[note as usize % 12], note as i32 / 12 - 2)
}

/// A note from its name (C3, F#1, Bb2) or its number.
pub fn parse_note(text: &str) -> Option<u8> {
    if let Ok(n) = text.parse::<u8>() {
        return (n < 128).then_some(n);
    }
    let mut chars = text.chars();
    let base = match chars.next()?.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest: String = chars.collect();
    let (shift, octave) = match rest.chars().next() {
        Some('#') => (1, &rest[1..]),
        Some('b') => (-1, &rest[1..]),
        _ => (0, rest.as_str()),
    };
    let octave: i32 = octave.parse().ok()?;
    let note = (octave + 2) * 12 + base + shift;
    (0..128).contains(&note).then_some(note as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_read_and_write_by_name() {
        assert_eq!(note_name(60), "C3");
        assert_eq!(note_name(36), "C1");
        assert_eq!(parse_note("F#1"), Some(42));
        assert_eq!(parse_note("Bb2"), Some(58));
        assert_eq!(parse_note("c3"), Some(60));
        assert_eq!(parse_note("H2"), None);
        for n in 0..128 {
            assert_eq!(parse_note(&note_name(n)), Some(n));
        }
    }

    #[test]
    fn shifting_and_lengths_keep_the_steps() {
        let mut p = Pattern::starter();
        let first = p.steps[0];
        p.shift(1);
        assert_eq!(p.steps[1], first);
        p.shift(-1);
        assert_eq!(p, Pattern::starter());
        p.set_length(4);
        p.set_length(16);
        assert_eq!(p, Pattern::starter(), "steps past a shorter length come back");
        p.set_length(99);
        assert_eq!(p.length, Pattern::MAX);
        let mut r = Pattern::starter();
        r.randomize(7);
        let mut again = Pattern::starter();
        again.randomize(7);
        assert_eq!(r, again, "the same seed, the same line");
        assert_eq!(r.steps[0].play, Play::Note);
    }
}
