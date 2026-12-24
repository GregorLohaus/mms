//! A step sequencer's pattern: up to `MAX` steps, each a note, a tie holding the note before on, or a
//! rest. A 303-style bass line plays its notes, maybe accented or sliding into the next; an
//! arpeggio plays the keys held, each step as hard, as often and as far up or down as it says.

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
    /// The MIDI note, held keys moving it by how far they are from `Pattern::ROOT`; an arpeggio's
    /// says the same the other way round, how far from `ROOT` it moves the key it plays. Kept on a
    /// rest or a tie, so switching it back to a note brings it back.
    pub note: u8,
    pub play: Play,
    /// Louder, with a sharper filter sweep.
    pub accent: bool,
    /// Glides into the next note without striking it again.
    pub slide: bool,
    /// How hard an arpeggio's step plays, in percent of how hard its key was struck.
    pub velocity: u8,
    /// How many times an arpeggio's step strikes, evenly over its time.
    pub ratchet: u8,
}

impl Step {
    /// How hard a step can play, in percent, and how often it can strike.
    pub const HARDEST: u8 = 200;
    pub const MOST_RATCHET: u8 = 8;
    /// How far, in semitones either way, an arpeggio's step moves its key.
    pub const FURTHEST: i32 = 24;

    pub const fn note(note: u8) -> Self {
        Self { note, play: Play::Note, accent: false, slide: false, velocity: 100, ratchet: 1 }
    }

    pub const fn rest(note: u8) -> Self {
        Self { play: Play::Rest, ..Self::note(note) }
    }

    /// How far it is from `Pattern::ROOT`, in semitones.
    pub fn semitones(&self) -> i32 {
        self.note as i32 - Pattern::ROOT as i32
    }

    /// Moves it to `semitones` from `Pattern::ROOT`.
    pub fn set_semitones(&mut self, semitones: i32) {
        self.note = (Pattern::ROOT as i32 + semitones.clamp(-Self::FURTHEST, Self::FURTHEST)) as u8;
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

/// What can be done to any row of steps, whatever its steps are: a pattern's, or those of every pad
/// of a drum pattern. Steps past the length are kept, for when it grows again.
pub trait Row {
    /// The most steps it has.
    const MOST: usize;
    fn length(&self) -> usize;
    fn set_length(&mut self, length: usize);
    /// Moves the playing steps `by` places later, the last ones coming round to the start.
    fn shift(&mut self, by: isize);
    /// Twice as long, the steps there are played again in the new half; as it is where that is
    /// longer than it can be.
    fn double(&mut self);
}

/// `Row::shift` over the first `length` of `steps`.
pub fn shift<T>(steps: &mut [T], length: usize, by: isize) {
    steps[..length].rotate_right(by.rem_euclid(length as isize) as usize);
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

    /// A bar of sixteenths that all play alike: an arpeggio as its other settings make it.
    pub const fn even() -> Self {
        Self { length: 16, steps: [Step::note(Self::ROOT); Self::MAX] }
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

    /// Every step a rest, at the root.
    pub fn clear(&mut self) {
        self.steps = [Step::default(); Self::MAX];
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
        let mut next = draws(seed);
        for i in 0..self.length.clamp(1, Self::MAX) {
            let note = Self::ROOT + SCALE[(next() * next() * SCALE.len() as f64) as usize % SCALE.len()];
            let roll = next();
            let play = if i == 0 || roll < 0.72 { Play::Note } else if roll < 0.86 { Play::Rest } else { Play::Tie };
            self.steps[i] = Step { play, accent: next() < 0.25, slide: next() < 0.2, ..Step::note(note) };
        }
    }

    /// New steps for an arpeggio from `seed`: accents and quieter ones, some rests and ties, a
    /// ratchet or a jump by a fifth or an octave here and there.
    pub fn vary(&mut self, seed: u64) {
        const JUMPS: [i32; 4] = [12, 7, 12, -12];
        let mut next = draws(seed);
        for (i, step) in self.steps[..self.length.clamp(1, Self::MAX)].iter_mut().enumerate() {
            let roll = next();
            *step = Step::note(Self::ROOT);
            step.play = if i == 0 || roll < 0.76 { Play::Note } else if roll < 0.9 { Play::Rest } else { Play::Tie };
            step.velocity = if i % 4 == 0 { 120 } else { 60 + (next() * 12.0) as u8 * 5 };
            step.ratchet = if next() < 0.88 { 1 } else { 2 + (next() * 2.0) as u8 };
            if next() < 0.15 {
                step.set_semitones(JUMPS[(next() * JUMPS.len() as f64) as usize % JUMPS.len()]);
            }
        }
    }
}

impl Row for Pattern {
    const MOST: usize = Self::MAX;

    fn length(&self) -> usize {
        self.length.clamp(1, Self::MAX)
    }

    fn set_length(&mut self, length: usize) {
        self.length = length.clamp(1, Self::MAX);
    }

    fn shift(&mut self, by: isize) {
        let n = self.length();
        shift(&mut self.steps, n, by);
    }

    fn double(&mut self) {
        let n = self.length();
        if n * 2 <= Self::MAX {
            self.steps.copy_within(..n, n);
            self.length = n * 2;
        }
    }
}

/// Numbers from 0 up to 1, drawn from `seed`.
fn draws(seed: u64) -> impl FnMut() -> f64 {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1u64 << 53) as f64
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
        p.set_length(12);
        p.double();
        assert_eq!((p.length, p.steps[12], p.steps[23]), (24, p.steps[0], p.steps[11]), "the same again");
        p.double();
        assert_eq!(p.length, 24, "no longer than a pattern can be");
    }

    #[test]
    fn an_arpeggios_steps_vary_within_what_they_can_be() {
        for seed in 1..200 {
            let mut p = Pattern::even();
            p.vary(seed);
            assert_eq!(p.steps[0].play, Play::Note, "it starts with a note");
            for s in p.playing() {
                assert!((1..=Step::HARDEST).contains(&s.velocity) && (1..=Step::MOST_RATCHET).contains(&s.ratchet) && s.semitones().abs() <= Step::FURTHEST, "{s:?}");
            }
        }
        let mut step = Step::note(Pattern::ROOT);
        step.set_semitones(-40);
        assert_eq!(step.semitones(), -24);
    }
}
