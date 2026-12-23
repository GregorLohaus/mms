//! Chords: the ones with a name, and how one is built on a key: out of a scale, turned over, spread
//! out, and near the one before it. The Chord device plays them and its editor shows them; the
//! Polysynth plays the named ones.

use super::{NOTE_NAMES, Param, scale};
use crate::audio::note_fx::snap_to_scale;

/// Which chord: 0 is the notes below, then the named ones in order.
pub const CHORD: usize = 0;
/// The scale its notes are taken from (see `scale::choices`), and its root.
pub const SCALE: usize = 1;
pub const ROOT: usize = 2;
/// How many times it is turned over: its lowest note up an octave, or below 0 its highest down.
pub const INVERSION: usize = 3;
pub const VOICING: usize = 4;
/// Whether each chord lies as near the last as it can.
pub const LEADING: usize = 5;
/// How many octaves under the key its root plays again, and how loud.
pub const BASS: usize = 6;
pub const BASS_VELOCITY: usize = 7;
/// How loud the key itself plays, as a share of how hard it was struck.
pub const KEY_VELOCITY: usize = 8;

/// The most notes a chord adds to its key.
pub const MOST: usize = 6;

/// The parameter of added note `k`: how far from the key it is, in semitones; 0 is none.
pub const fn note(k: usize) -> usize {
    9 + 2 * k
}

/// The parameter of how loud added note `k` plays, of a named chord too.
pub const fn velocity(k: usize) -> usize {
    note(k) + 1
}

pub const VOICINGS: [&str; 5] = ["Close", "Open", "Drop 2", "Drop 3", "Drop 2 & 4"];
pub const BASSES: [&str; 3] = ["Off", "1 Octave", "2 Octaves"];

pub fn params() -> Vec<Param> {
    use super::device::Curve::Steps;
    let mut params = vec![
        Param::choice("Chord", &choices("Custom"), 4),
        Param::choice("Scale", &scale::choices(), 0),
        Param::choice("Root", &NOTE_NAMES, 0),
        Param::with_curve("Inversion", -6.0, 6.0, 0.0, "", Steps),
        Param::choice("Voicing", &VOICINGS, 0),
        Param::choice("Voice Leading", &["Off", "On"], 0),
        Param::choice("Bass", &BASSES, 0),
        Param::new("Bass Velocity", 0.0, 200.0, 100.0, "%"),
        Param::new("Key Velocity", 0.0, 200.0, 100.0, "%"),
    ];
    for (k, semitones) in [4.0, 7.0, 0.0, 0.0, 0.0, 0.0].into_iter().enumerate() {
        params.push(Param::with_curve(&format!("Note {}", k + 1), -24.0, 24.0, semitones, "st", Steps));
        params.push(Param::new(&format!("Velocity {}", k + 1), 0.0, 200.0, 100.0, "%"));
    }
    params
}

/// A note over a chord's root: how many semitones, and which degree of a scale it stands for,
/// counted in steps (2 is a third, 4 a fifth, 7 the octave).
pub type Interval = (i32, i32);

pub struct Kind {
    pub name: &'static str,
    /// What follows the root's name in the chord's.
    pub sign: &'static str,
    pub notes: &'static [Interval],
}

const fn kind(name: &'static str, sign: &'static str, notes: &'static [Interval]) -> Kind {
    Kind { name, sign, notes }
}

pub const KINDS: [Kind; 32] = [
    kind("Octave", " octave", &[(12, 7)]),
    kind("Fifth", "5", &[(7, 4)]),
    kind("Octave & Fifth", "5", &[(7, 4), (12, 7)]),
    kind("Major", "", &[(4, 2), (7, 4)]),
    kind("Minor", "m", &[(3, 2), (7, 4)]),
    kind("Diminished", "dim", &[(3, 2), (6, 4)]),
    kind("Augmented", "aug", &[(4, 2), (8, 4)]),
    kind("Sus 2", "sus2", &[(2, 1), (7, 4)]),
    kind("Sus 4", "sus4", &[(5, 3), (7, 4)]),
    kind("Major 6", "6", &[(4, 2), (7, 4), (9, 5)]),
    kind("Minor 6", "m6", &[(3, 2), (7, 4), (9, 5)]),
    kind("Major 7", "maj7", &[(4, 2), (7, 4), (11, 6)]),
    kind("Minor 7", "m7", &[(3, 2), (7, 4), (10, 6)]),
    kind("Dominant 7", "7", &[(4, 2), (7, 4), (10, 6)]),
    kind("Half-Diminished", "m7b5", &[(3, 2), (6, 4), (10, 6)]),
    kind("Diminished 7", "dim7", &[(3, 2), (6, 4), (9, 6)]),
    kind("Minor Major 7", "m(maj7)", &[(3, 2), (7, 4), (11, 6)]),
    kind("Major 7 Sharp 5", "maj7#5", &[(4, 2), (8, 4), (11, 6)]),
    kind("7 Sus 4", "7sus4", &[(5, 3), (7, 4), (10, 6)]),
    kind("Add 9", "add9", &[(4, 2), (7, 4), (14, 8)]),
    kind("Minor Add 9", "m(add9)", &[(3, 2), (7, 4), (14, 8)]),
    kind("6/9", "6/9", &[(4, 2), (7, 4), (9, 5), (14, 8)]),
    kind("Major 9", "maj9", &[(4, 2), (7, 4), (11, 6), (14, 8)]),
    kind("Minor 9", "m9", &[(3, 2), (7, 4), (10, 6), (14, 8)]),
    kind("Dominant 9", "9", &[(4, 2), (7, 4), (10, 6), (14, 8)]),
    kind("7 Flat 9", "7b9", &[(4, 2), (7, 4), (10, 6), (13, 8)]),
    kind("7 Sharp 9", "7#9", &[(4, 2), (7, 4), (10, 6), (15, 8)]),
    kind("Minor 11", "m11", &[(3, 2), (7, 4), (10, 6), (14, 8), (17, 10)]),
    kind("Dominant 13", "13", &[(4, 2), (7, 4), (10, 6), (14, 8), (21, 12)]),
    kind("Major 13", "maj13", &[(4, 2), (7, 4), (11, 6), (14, 8), (21, 12)]),
    kind("Stacked Fourths", " fourths", &[(5, 3), (10, 6), (15, 9)]),
    kind("Stacked Fifths", " fifths", &[(7, 4), (14, 8), (21, 12)]),
];

/// The named chords as a parameter's choices, after `first`, which is none of them.
pub fn choices(first: &'static str) -> Vec<&'static str> {
    std::iter::once(first).chain(KINDS.iter().map(|k| k.name)).collect()
}

/// The notes of the chord a parameter with those choices is at, over its key; none at the first.
pub fn named(choice: usize) -> &'static [Interval] {
    choice.checked_sub(1).and_then(|k| KINDS.get(k)).map_or(&[], |k| k.notes)
}

/// The degree a note `semitones` over a root stands for on its own: 3 and 4 are thirds, 7 a fifth.
pub fn degree(semitones: i32) -> i32 {
    semitones.div_euclid(12) * 7 + [0, 1, 1, 2, 2, 3, 4, 4, 5, 5, 6, 6][semitones.rem_euclid(12) as usize]
}

/// `interval` over the note `root` of the scale `mask` (a bit for each of the twelve), in semitones:
/// in a scale of seven notes as many steps of it as the degree says, in any other its note nearest
/// to the interval. With all twelve, or none, it is as it was.
fn fitted(root: i32, interval: Interval, mask: u16) -> i32 {
    let (semitones, steps) = interval;
    let inside = |over: i32| mask & 1 << (root + over).rem_euclid(12) != 0;
    match mask.count_ones() {
        0 | 12 => semitones,
        7 => steps.div_euclid(7) * 12 + (0..12).filter(|over| inside(*over)).nth(steps.rem_euclid(7) as usize).unwrap_or(0),
        // Of two as near, the one that is still that degree.
        _ => (semitones - 6..=semitones + 6).filter(|over| inside(*over)).min_by_key(|over| ((over - semitones).abs(), degree(*over) != steps)).unwrap_or(semitones),
    }
}

/// What part of a chord a note is: 0 its root, then the notes added to it in order, and the bass.
pub const BASS_PART: usize = MOST + 1;
const PARTS: usize = MOST + 2;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Tone {
    pub pitch: u8,
    pub part: usize,
}

/// A chord as it is played: its notes from the lowest up.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Chord {
    tones: [Tone; PARTS],
    count: usize,
    pub root: u8,
    /// Its notes over the root, a bit for each of the twelve, whether it plays them or not.
    over: u16,
    /// The middle of the first of the chords led on from one another up to it: they stay round there.
    home: f32,
}

impl Chord {
    pub fn tones(&self) -> &[Tone] {
        &self.tones[..self.count]
    }

    /// The pitches over its bass, which follows the root wherever the others are led.
    fn upper(&self) -> impl Iterator<Item = i32> + Clone {
        self.tones().iter().filter(|t| t.part != BASS_PART).map(|t| t.pitch as i32)
    }

    /// What it is called over the note `foot`, which it says where that isn't its root: `Am7`, `C/E`.
    /// None for one without a name.
    pub fn name(&self, foot: u8) -> Option<String> {
        let kind = KINDS.iter().find(|k| k.notes.iter().fold(1u16, |m, (over, _)| m | 1 << (over % 12)) == self.over).filter(|_| self.count > 1)?;
        let of = |pitch: u8| NOTE_NAMES[pitch as usize % 12];
        let under = if foot % 12 == self.root % 12 { String::new() } else { format!("/{}", of(foot)) };
        Some(format!("{}{}{under}", of(self.root), kind.sign))
    }
}

/// How the Chord device is set where it plays.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    notes: [Option<Interval>; MOST],
    mask: u16,
    inversion: i32,
    voicing: usize,
    pub leads: bool,
    bass: i32,
    /// How loud each part plays, as a share of how hard the key was struck.
    pub shares: [f32; PARTS],
}

impl Settings {
    /// From the parameters' values, the song's scale there `song` (0 for none).
    pub fn read(params: &[f32], song: u16) -> Self {
        let value = |i: usize| params.get(i).copied().unwrap_or(0.0);
        let choice = |i: usize| value(i).round().max(0.0) as usize;
        let mut notes = [None; MOST];
        if choice(CHORD) == 0 {
            for (k, n) in notes.iter_mut().enumerate() {
                let semitones = value(note(k)).round() as i32;
                *n = (semitones != 0).then(|| (semitones, degree(semitones)));
            }
        } else {
            for (n, interval) in notes.iter_mut().zip(named(choice(CHORD))) {
                *n = Some(*interval);
            }
        }
        let share = |i: usize| (value(i) / 100.0).clamp(0.0, 2.0);
        Self {
            notes,
            mask: scale::mask(choice(SCALE), choice(ROOT), song),
            inversion: value(INVERSION).round() as i32,
            voicing: choice(VOICING),
            leads: value(LEADING) >= 0.5,
            bass: choice(BASS) as i32,
            shares: std::array::from_fn(|part| match part {
                0 => share(KEY_VELOCITY),
                BASS_PART => share(BASS_VELOCITY),
                _ => share(velocity(part - 1)),
            }),
        }
    }

    /// The chord the key `key` plays; near `last`, the one before it, when they are led. A note
    /// whose velocity is turned down to nothing isn't in it.
    pub fn chord(&self, key: u8, last: Option<&Chord>) -> Chord {
        // A key outside the scale plays the chord of the nearest one in it.
        let root = snap_to_scale(key, self.mask, 0).unwrap_or(key) as i32;
        let mut close = Notes::default();
        let mut over = 1u16;
        if self.shares[0] > 0.0 {
            close.add(root, 0);
        }
        for (k, interval) in self.notes.iter().enumerate() {
            let Some(interval) = interval else { continue };
            let up = fitted(root, *interval, self.mask);
            over |= 1 << up.rem_euclid(12);
            if self.shares[k + 1] > 0.0 {
                close.add(root + up, k + 1);
            }
        }
        let count = close.count as i32;
        let mut laid = close.laid(self.inversion, self.voicing);
        let mut home = laid.middle();
        // After a leap of more than an octave it starts afresh, there.
        if let Some(last) = last.filter(|l| self.leads && l.upper().next().is_some() && (home - l.home).abs() <= 12.0) {
            home = last.home;
            // Of all the ways it turns over within an octave of where it would lie by itself, the one
            // nearest the last, drawn home about half as strongly: only the nearest climbs step by
            // step through a progression and then has to jump, and moves more in all. So each time
            // round is as the first. (At just half, ties are many.)
            laid = (self.inversion - count..=self.inversion + count)
                .map(|turns| close.laid(turns, self.voicing))
                .map(|laid| (laid, apart(&laid, last) + 0.6 * (laid.middle() - home).abs()))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map_or(laid, |(laid, _)| laid);
        }
        if self.bass > 0 && self.shares[BASS_PART] > 0.0 {
            laid.add(root - 12 * self.bass, BASS_PART);
        }
        // What falls off either end of the keyboard comes back by octaves.
        for (pitch, _) in &mut laid.list[..laid.count] {
            *pitch = if *pitch > 127 { 116 + (*pitch - 116) % 12 } else if *pitch < 0 { pitch.rem_euclid(12) } else { *pitch };
        }
        laid.sort();
        let mut chord = Chord { tones: [Tone::default(); PARTS], count: laid.count, root: root as u8, over, home };
        for (tone, (pitch, part)) in chord.tones.iter_mut().zip(laid.list) {
            *tone = Tone { pitch: pitch as u8, part };
        }
        chord
    }

    /// The notes added, as a chord of one's own has them: semitones over the key, 0 for none. In a
    /// scale those that count as another degree by themselves (a diminished seventh) as they count.
    pub fn own_notes(&self) -> [i32; MOST] {
        let fits = !matches!(self.mask.count_ones(), 0 | 12);
        self.notes.map(|n| match n {
            None => 0,
            Some((semitones, steps)) if fits && degree(semitones) != steps => steps.div_euclid(7) * 12 + [0, 2, 4, 5, 7, 9, 11][steps.rem_euclid(7) as usize],
            Some((semitones, _)) => semitones,
        })
    }

    /// The notes of the scale it follows, a bit for each of the twelve; 0 where it follows none.
    pub fn scale(&self) -> u16 {
        if self.mask.count_ones() == 12 { 0 } else { self.mask }
    }

    pub fn has_bass(&self) -> bool {
        self.bass > 0
    }

    /// How many semitones over the note `root` added note `k` plays, where it does.
    pub fn over(&self, root: u8, k: usize) -> Option<i32> {
        self.notes[k].map(|n| fitted(root as i32, n, self.mask))
    }
}

/// A chord's notes as they are laid out: pitch and part, from the lowest up.
#[derive(Clone, Copy, Default)]
struct Notes {
    list: [(i32, usize); PARTS],
    count: usize,
}

impl Notes {
    fn add(&mut self, pitch: i32, part: usize) {
        self.list[self.count] = (pitch, part);
        self.count += 1;
    }

    fn sort(&mut self) {
        self.list[..self.count].sort_unstable();
    }

    fn middle(&self) -> f32 {
        self.list[..self.count].iter().map(|(p, _)| *p).sum::<i32>() as f32 / self.count.max(1) as f32
    }

    /// Turned over `turns` times, then spread as `voicing` has it.
    fn laid(&self, turns: i32, voicing: usize) -> Self {
        let mut laid = *self;
        laid.sort();
        let n = laid.count;
        if n == 0 {
            return laid;
        }
        for _ in 0..turns.abs() {
            let (at, by) = if turns > 0 { (0, 12) } else { (n - 1, -12) };
            laid.list[at].0 += by;
            laid.sort();
        }
        // The drops count from the top; a chord too small for one keeps the others.
        let drop = |laid: &mut Self, k: usize| if n >= k { laid.list[n - k].0 -= 12 };
        match voicing {
            1 => laid.list[..n].iter_mut().skip(1).step_by(2).for_each(|t| t.0 += 12),
            2 => drop(&mut laid, 2),
            3 => drop(&mut laid, 3),
            4 => {
                drop(&mut laid, 2);
                drop(&mut laid, 4);
            }
            _ => {}
        }
        laid.sort();
        laid
    }
}

/// How far the notes of `to` are from those of `from`, in semitones for each: voice by voice where
/// there are as many, else each to the nearest, both ways.
fn apart(to: &Notes, from: &Chord) -> f32 {
    let to = to.list[..to.count].iter().map(|(p, _)| *p);
    let from = from.upper();
    let (n, m) = (to.clone().count(), from.clone().count());
    if n == 0 || m == 0 {
        return 0.0;
    }
    if n == m {
        return to.zip(from).map(|(a, b)| (a - b).abs()).sum::<i32>() as f32 / n as f32;
    }
    fn nearest(p: i32, others: impl Iterator<Item = i32>) -> i32 {
        others.map(|q| (p - q).abs()).min().unwrap_or(0)
    }
    let there = to.clone().map(|p| nearest(p, from.clone())).sum::<i32>() as f32 / n as f32;
    let back = from.map(|p| nearest(p, to.clone())).sum::<i32>() as f32 / m as f32;
    (there + back) * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Scale, ScaleKind};

    fn set(values: &[(usize, f32)]) -> Vec<f32> {
        let mut all: Vec<f32> = params().iter().map(|p| p.denormalize(p.value)).collect();
        for (i, v) in values {
            all[*i] = *v;
        }
        all
    }

    fn choice(name: &str) -> f32 {
        choices("Custom").iter().position(|c| *c == name).unwrap() as f32
    }

    fn pitches(params: &[f32], song: u16, key: u8) -> Vec<u8> {
        Settings::read(params, song).chord(key, None).tones().iter().map(|t| t.pitch).collect()
    }

    fn named_on(params: &[f32], song: u16, key: u8) -> String {
        let chord = Settings::read(params, song).chord(key, None);
        chord.name(chord.tones()[0].pitch).unwrap_or_default()
    }

    const C_MAJOR: u16 = 0b1010_1011_0101;

    #[test]
    fn every_named_chord_has_its_notes_and_its_name() {
        for (k, kind) in KINDS.iter().enumerate() {
            let params = set(&[(CHORD, k as f32 + 1.0)]);
            let wanted: Vec<u8> = std::iter::once(60).chain(kind.notes.iter().map(|(over, _)| 60 + *over as u8)).collect();
            assert_eq!(pitches(&params, 0, 60), wanted, "{}", kind.name);
            assert!(kind.notes.len() <= MOST && kind.notes.windows(2).all(|w| w[0] < w[1]), "{}", kind.name);
        }
        for (name, sign) in [("Minor 7", "Em7"), ("Major", "E"), ("Half-Diminished", "Em7b5"), ("Fifth", "E5"), ("6/9", "E6/9")] {
            assert_eq!(named_on(&set(&[(CHORD, choice(name))]), 0, 64), sign);
        }
        assert_eq!(named_on(&set(&[(CHORD, choice("Major")), (INVERSION, 1.0)]), 0, 60), "C/E");
    }

    #[test]
    fn in_the_songs_scale_every_key_plays_the_chord_that_fits() {
        let triad = set(&[]);
        let keys = [60, 62, 64, 65, 67, 69, 71];
        assert_eq!(keys.map(|k| named_on(&triad, C_MAJOR, k)), ["C", "Dm", "Em", "F", "G", "Am", "Bdim"]);
        let seventh = set(&[(CHORD, choice("Dominant 7"))]);
        assert_eq!(keys.map(|k| named_on(&seventh, C_MAJOR, k)), ["Cmaj7", "Dm7", "Em7", "Fmaj7", "G7", "Am7", "Bm7b5"]);
        // A harmonic minor of the device's own, whatever the song's is.
        let minor = scale::choices().iter().position(|s| *s == ScaleKind::HarmonicMinor.label()).unwrap() as f32;
        let own = set(&[(CHORD, choice("Major 7")), (SCALE, minor), (ROOT, 9.0)]);
        assert_eq!([69, 71, 72, 74, 76, 77, 80].map(|k| named_on(&own, C_MAJOR, k)), ["Am(maj7)", "Bm7b5", "Cmaj7#5", "Dm7", "E7", "Fmaj7", "G#dim7"]);
        // Every note of every chord on every key is in the scale, whichever the scale and the chord.
        for kind in ScaleKind::ALL {
            let mask = Scale { root: 2, kind }.mask();
            for c in 0..=KINDS.len() {
                for key in 0..=127 {
                    let chord = Settings::read(&set(&[(CHORD, c as f32), (note(2), 10.0), (note(3), -5.0)]), mask).chord(key, None);
                    assert!(chord.tones().iter().all(|t| mask & 1 << (t.pitch % 12) != 0), "{kind:?} {c} {key}: {chord:?}");
                }
            }
        }
        // Without a scale, or with all twelve notes, it is the chord named.
        assert_eq!(named_on(&triad, 0, 62), "D");
        assert_eq!(named_on(&set(&[(SCALE, 1.0)]), C_MAJOR, 62), "D");
        // Five notes have no thirds to stack: the nearest there are.
        let pentatonic = Scale { root: 9, kind: ScaleKind::MinorPentatonic }.mask();
        assert_eq!([69, 72, 74].map(|k| named_on(&triad, pentatonic, k)), ["Am", "C", "Dsus4"]);
    }

    #[test]
    fn a_chord_turns_over_and_spreads() {
        let seventh = |more: &[(usize, f32)]| pitches(&set(&[&[(CHORD, choice("Major 7"))], more].concat()), 0, 60);
        assert_eq!(seventh(&[]), [60, 64, 67, 71]);
        assert_eq!(seventh(&[(INVERSION, 1.0)]), [64, 67, 71, 72]);
        assert_eq!(seventh(&[(INVERSION, -1.0)]), [59, 60, 64, 67]);
        assert_eq!(seventh(&[(INVERSION, 4.0)]), [72, 76, 79, 83]);
        assert_eq!(seventh(&[(VOICING, 1.0)]), [60, 67, 76, 83]);
        assert_eq!(seventh(&[(VOICING, 2.0)]), [55, 60, 64, 71]);
        assert_eq!(seventh(&[(VOICING, 3.0)]), [52, 60, 67, 71]);
        assert_eq!(seventh(&[(VOICING, 4.0)]), [48, 55, 64, 71]);
        assert_eq!(seventh(&[(BASS, 2.0), (KEY_VELOCITY, 0.0)]), [36, 64, 67, 71], "the root in the bass alone");
        // Off the keyboard's ends they come back by octaves.
        assert_eq!(pitches(&set(&[]), 0, 125), [120, 125, 117].into_iter().collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<u8>>());
        assert_eq!(pitches(&set(&[(BASS, 1.0)]), 0, 5), [5, 5, 9, 12]);
    }

    #[test]
    fn led_chords_move_as_little_as_they_can_and_never_wander() {
        let read = |leading: f32| Settings::read(&set(&[(CHORD, choice("Major")), (LEADING, leading)]), C_MAJOR);
        let play = |settings: &Settings, keys: &[u8]| {
            let mut chords: Vec<Chord> = Vec::new();
            for key in keys {
                chords.push(settings.chord(*key, chords.last()));
            }
            chords
        };
        let shown = |chords: &[Chord]| chords.iter().map(|c| c.tones().iter().map(|t| t.pitch).collect::<Vec<_>>()).collect::<Vec<_>>();
        // I IV V I, as a pianist has it.
        assert_eq!(shown(&play(&read(1.0), &[60, 65, 67, 60])), [[60, 64, 67], [60, 65, 69], [59, 62, 67], [60, 64, 67]]);
        // Down in fifths round the scale, and up in seconds: the mean way a voice goes from chord to chord.
        let moved = |chords: &[Chord]| chords.windows(2).map(|w| w[0].upper().zip(w[1].upper()).map(|(a, b)| (a - b).abs()).sum::<i32>() as f32 / 3.0).sum::<f32>() / (chords.len() - 1) as f32;
        let fifths: Vec<u8> = [60, 65, 71, 64, 69, 62, 67].repeat(8);
        let (led, plain) = (play(&read(1.0), &fifths), play(&read(0.0), &fifths));
        assert!(moved(&led) < 1.7 && moved(&plain) > 5.0, "{} led, {} not", moved(&led), moved(&plain));
        assert!(led.iter().flat_map(|c| c.upper()).all(|p| (59..=71).contains(&p)), "{:?}", shown(&led));
        for progression in [&[60, 65, 71, 64, 69, 62, 67][..], &[60, 65, 67], &[60, 67, 69, 65], &[60, 62, 64, 65, 67, 69, 71], &[60, 67, 69, 64, 65, 60, 65, 67]] {
            let round = play(&read(1.0), &progression.repeat(6));
            assert!(round.chunks(progression.len()).all(|pass| pass == &round[..progression.len()]), "{:?}", shown(&round));
        }
        // An octave and more away is another place, where it stays in turn.
        assert_eq!(shown(&play(&read(1.0), &[60, 81, 77])), [[60, 64, 67], [81, 84, 88], [81, 84, 89]]);
        // The bass keeps to the root.
        let bass = Settings::read(&set(&[(LEADING, 1.0), (BASS, 1.0)]), C_MAJOR);
        assert_eq!(play(&bass, &[60, 65, 67]).iter().map(|c| c.tones()[0]).collect::<Vec<_>>(), [48, 53, 55].map(|pitch| Tone { pitch, part: BASS_PART }));
    }

    #[test]
    fn a_named_chord_becomes_ones_own() {
        for (song, chord) in [(0, "Diminished 7"), (C_MAJOR, "Diminished 7"), (C_MAJOR, "Augmented"), (0, "Dominant 13"), (C_MAJOR, "Minor 11")] {
            let was = set(&[(CHORD, choice(chord))]);
            let own = Settings::read(&was, song).own_notes();
            let mut now = set(&[(CHORD, 0.0)]);
            for (k, semitones) in own.iter().enumerate() {
                now[note(k)] = *semitones as f32;
            }
            for key in 48..72 {
                assert_eq!(pitches(&now, song, key), pitches(&was, song, key), "{chord} on {key}");
            }
        }
    }
}
