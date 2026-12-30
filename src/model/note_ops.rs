//! Edits applied to several notes at once. They act on the selected notes, or on every note when
//! nothing is selected, and return the notes to select afterwards.

use std::collections::BTreeSet;

use super::{Note, Uid, fresh_note_id};

fn chosen(notes: &[Note], selected: &BTreeSet<u32>) -> Vec<usize> {
    (0..notes.len()).filter(|i| selected.is_empty() || selected.contains(&notes[*i].id)).collect()
}

fn ids(notes: &[Note], picked: &[usize]) -> BTreeSet<u32> {
    picked.iter().map(|i| notes[*i].id).collect()
}

/// The feel a quantize pulls notes to: steps of its grid, written straight and played through a
/// groove of their own (on top of the song's swing), or the grid's triplets.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Pattern {
    #[default]
    Grid,
    Triplets,
    /// Every second step a little late.
    Swing,
    /// Every second step a triplet's third late: long, short.
    Shuffle,
    /// Every second step half a step late: dotted, then the short one.
    Dotted,
    /// Every second step a little early.
    Push,
}

impl Pattern {
    pub const ALL: [Pattern; 6] = [Pattern::Grid, Pattern::Triplets, Pattern::Swing, Pattern::Shuffle, Pattern::Dotted, Pattern::Push];

    pub fn key(self) -> &'static str {
        match self {
            Pattern::Grid => "grid",
            Pattern::Triplets => "triplets",
            Pattern::Swing => "swing",
            Pattern::Shuffle => "shuffle",
            Pattern::Dotted => "dotted",
            Pattern::Push => "push",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Pattern::Grid => "Grid",
            Pattern::Triplets => "Triplets",
            Pattern::Swing => "Swing",
            Pattern::Shuffle => "Shuffle",
            Pattern::Dotted => "Dotted",
            Pattern::Push => "Push",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }

    /// Its steps on a `grid`: how far apart they are written, and the groove they are heard through
    /// (the song's swing's own, with the step as its unit).
    fn steps(self, grid: f64) -> (f64, super::Groove) {
        let groove = |amount: f64| super::Groove { origin: 0.0, unit: grid, amount };
        match self {
            Pattern::Grid => (grid, groove(0.0)),
            Pattern::Triplets => (grid * 2.0 / 3.0, groove(0.0)),
            Pattern::Swing => (grid, groove(0.5)),
            Pattern::Shuffle => (grid, groove(1.0)),
            Pattern::Dotted => (grid, groove(1.5)),
            Pattern::Push => (grid, groove(-0.5)),
        }
    }
}

/// How strong a step written at `beat` is: on the beat the strongest, on the half beat less, the
/// steps between the softest. What a quantize's velocity pulls notes toward.
fn accent(beat: f64) -> f64 {
    let on = |k: f64| ((beat * k) - (beat * k).round()).abs() < 1e-6;
    if on(1.0) {
        1.0
    } else if on(2.0) {
        0.8
    } else {
        0.65
    }
}

/// Moves notes toward the settings' pattern on the grid by its strength, and their ends too when it
/// says so, and their velocities toward the pattern's accents by its velocity. The pattern is its
/// own: the song's swing plays it swung on top.
pub fn quantize_with(notes: &mut [Note], selected: &BTreeSet<u32>, grid: f64, settings: &LayerSettings) -> BTreeSet<u32> {
    let picked = chosen(notes, selected);
    let (step, groove) = settings.pattern.steps(grid);
    let target = |t: f64| groove.snap(t, step);
    let pull = |t: f64, to: f64| t + (to - t) * settings.strength;
    for &i in &picked {
        let (start, end) = (notes[i].start, notes[i].end());
        let snapped = target(start);
        let new_start = pull(start, snapped).max(0.0);
        let new_end = if settings.ends { pull(end, target(end).max(groove.heard(groove.written(snapped) + step))) } else { new_start + notes[i].length };
        notes[i].start = new_start;
        notes[i].length = (new_end - new_start).max(1e-3);
        let weight = 1.0 - settings.accent * (1.0 - accent(groove.written(snapped)));
        notes[i].velocity = (notes[i].velocity as f64 * weight).clamp(1.0 / 127.0, 1.0) as f32;
    }
    ids(notes, &picked)
}

/// Stretches each note to where the next later note starts, so the line plays legato. Only the notes
/// being edited count as "next", which lets one voice be tied without touching the rest.
/// It stops `gap` beats before the next note, or overlaps it when `gap` is negative.
pub fn legato_with(notes: &mut [Note], selected: &BTreeSet<u32>, gap: f64) -> BTreeSet<u32> {
    let picked = chosen(notes, selected);
    let mut starts: Vec<f64> = picked.iter().map(|i| notes[*i].start).collect();
    starts.sort_by(f64::total_cmp);
    for &i in &picked {
        let start = notes[i].start;
        if let Some(next) = starts.iter().find(|s| **s > start + 1e-6) {
            notes[i].length = (next - start - gap).max((next - start) * 0.1);
        }
    }
    ids(notes, &picked)
}

/// How far notes can be stretched when asked for `factor`, the shortest being `shortest` beats: none
/// gets shorter than a 128th, unless it was already.
pub fn stretch_factor(factor: f64, shortest: f64) -> f64 {
    factor.max((1.0 / 32.0 / shortest).min(1.0))
}

/// Stretches notes as a clip of sound is: from where the first starts, the starts and lengths of all
/// become `factor` times what they were, so they stay as they are to one another.
pub fn stretch(notes: &mut [Note], selected: &BTreeSet<u32>, factor: f64) -> BTreeSet<u32> {
    let picked = chosen(notes, selected);
    let least = |of: fn(&Note) -> f64| picked.iter().map(|i| of(&notes[*i])).fold(f64::MAX, f64::min);
    let (from, factor) = (least(|n| n.start), stretch_factor(factor, least(|n| n.length)));
    for &i in &picked {
        notes[i].start = from + (notes[i].start - from) * factor;
        notes[i].length *= factor;
    }
    ids(notes, &picked)
}

/// The order an arpeggio steps through a chord.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Direction {
    #[default]
    Up,
    Down,
    UpDown,
    Random,
}

impl Direction {
    pub const ALL: [Direction; 4] = [Direction::Up, Direction::Down, Direction::UpDown, Direction::Random];

    pub fn key(self) -> &'static str {
        match self {
            Direction::Up => "up",
            Direction::Down => "down",
            Direction::UpDown => "updown",
            Direction::Random => "random",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Direction::Up => "Up",
            Direction::Down => "Down",
            Direction::UpDown => "Up & Down",
            Direction::Random => "Random",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.key() == key)
    }

    /// The arpeggio's pattern it is, of `arp::PATTERNS`.
    fn pattern(self) -> usize {
        match self {
            Direction::Up => super::arp::UP,
            Direction::Down => super::arp::DOWN,
            Direction::UpDown => super::arp::UP_DOWN,
            Direction::Random => super::arp::RANDOM,
        }
    }

    /// Its name for a strum, where up and down takes turns chord by chord.
    pub fn strum_label(self) -> &'static str {
        match self {
            Direction::UpDown => "Alternate",
            d => d.label(),
        }
    }

    /// Whether a strum goes from the highest note down: always, or over the chords `turned`.
    pub fn down(self, turned: bool) -> bool {
        self == Direction::Down || self == Direction::UpDown && turned
    }

    /// Puts a chord's `notes`, given from the lowest up, in the order a strum plays them; `random` is
    /// from 0 to 1, for no order.
    pub fn strike<T>(self, notes: &mut [T], turned: bool, mut random: impl FnMut() -> f64) {
        if self.down(turned) {
            notes.reverse();
        }
        if self == Direction::Random {
            for j in (1..notes.len()).rev() {
                notes.swap(j, (random() * (j + 1) as f64) as usize % (j + 1));
            }
        }
    }
}

/// Turns every chord (two or more notes starting together) into an arpeggio that steps through its
/// pitches once per grid step for as long as the chord lasted; single notes are left alone. It goes in
/// the settings' direction over its number of octaves, each step sounding for
/// its gate (a fraction of the step).
pub fn arpeggiate_with(notes: &mut Vec<Note>, selected: &BTreeSet<u32>, grid: f64, settings: &LayerSettings) -> BTreeSet<u32> {
    let picked = chosen(notes, selected);
    let mut chords: Vec<Vec<usize>> = Vec::new();
    for &i in &picked {
        match chords.iter_mut().find(|c| (notes[c[0]].start - notes[i].start).abs() < 1e-6) {
            Some(chord) => chord.push(i),
            None => chords.push(vec![i]),
        }
    }
    let mut keep: BTreeSet<u32> = BTreeSet::new();
    let mut arpeggios = Vec::new();
    let mut gone = BTreeSet::new();
    for chord in chords {
        if chord.len() < 2 {
            keep.extend(chord.iter().map(|i| notes[*i].id));
            continue;
        }
        let mut chord_notes: Vec<Note> = chord.iter().map(|i| notes[*i].clone()).collect();
        chord_notes.sort_by_key(|n| n.pitch);
        let mut voices: Vec<Note> = Vec::new();
        for octave in 0..settings.octaves.max(1) {
            voices.extend(chord_notes.iter().filter(|n| n.pitch as u32 + 12 * octave as u32 <= 127).map(|n| Note { pitch: n.pitch + 12 * octave, ..n.clone() }));
        }
        let start = chord_notes[0].start;
        let end = chord_notes.iter().map(Note::end).fold(start, f64::max);
        let steps = ((end - start) / grid).round().max(1.0) as usize;
        // Random steps are picked from the chord's start, so a chord always plays the same way.
        let seed = (start * 960.0).round() as u64;
        for k in 0..steps {
            let voice = &voices[super::arp::rung(settings.direction.pattern(), voices.len(), k as u64, seed)];
            let at = start + k as f64 * grid;
            arpeggios.push(Note { start: at, length: (grid * settings.gate.clamp(0.05, 1.0)).min(end - at), ..voice.clone() });
        }
        gone.extend(chord.iter().map(|i| notes[*i].id));
    }
    // New ids come after every id there was, so no step takes the id of a note it replaced.
    let mut next = fresh_note_id(notes);
    notes.retain(|n| !gone.contains(&n.id));
    for mut note in arpeggios {
        note.id = next;
        next = super::ids::next_inside(next + 1);
        keep.insert(note.id);
        notes.push(note);
    }
    keep
}

/// Cuts each chosen note into steps of `grid` from where it starts, each sounding for `gate` (a
/// fraction of the step) and with its part of the note's curves. What is left at the end is a step too.
pub fn slice_with(notes: &mut Vec<Note>, selected: &BTreeSet<u32>, grid: f64, gate: f64) -> BTreeSet<u32> {
    let picked = chosen(notes, selected);
    let mut keep = ids(notes, &picked);
    let mut next = fresh_note_id(notes);
    for i in picked {
        let steps = ((notes[i].length / grid - 1e-6).ceil() as usize).max(1);
        let start = notes[i].start;
        let mut rest = notes[i].clone();
        for k in 1..=steps {
            let mut step = if k < steps {
                let (step, after) = rest.split_at(start + k as f64 * grid);
                rest = after;
                step
            } else {
                rest.clone()
            };
            if gate < 1.0 {
                step = step.split_at(step.start + step.length * gate.max(0.05)).0;
            }
            if k == 1 {
                notes[i] = step;
            } else {
                keep.insert(next);
                notes.push(Note { id: next, ..step });
                next = super::ids::next_inside(next + 1);
            }
        }
    }
    keep
}

/// Makes each chosen note slide into the pitch of the note after it (the nearest in pitch when a
/// chord follows) over the last `glide` of its length, the way a 303 slide ties a line together. A
/// note with a pitch curve of its own keeps it.
pub fn slide_with(notes: &mut [Note], selected: &BTreeSet<u32>, glide: f64) -> BTreeSet<u32> {
    let picked = chosen(notes, selected);
    for &i in &picked {
        let (start, pitch) = (notes[i].start, notes[i].pitch);
        let Some(next) = notes.iter().filter(|n| n.start > start + 1e-6).map(|n| n.start).min_by(f64::total_cmp) else { continue };
        let Some(to) = notes.iter().filter(|n| (n.start - next).abs() < 1e-6).min_by_key(|n| n.pitch.abs_diff(pitch)).map(|n| n.pitch) else { continue };
        if notes[i].slide.is_empty() && to != pitch {
            notes[i].set_slide((1.0 - glide.clamp(0.02, 1.0)) as f32, to as f32 - pitch as f32);
        }
    }
    ids(notes, &picked)
}

/// The chords among `picked`, one after another, each from its lowest note up: two or more notes that
/// sound together, each starting less than `apart` beats after the one before it.
fn chords(notes: &[Note], picked: &[usize], apart: f64) -> Vec<Vec<usize>> {
    let mut order = picked.to_vec();
    order.sort_by(|a, b| notes[*a].start.total_cmp(&notes[*b].start));
    let mut chords: Vec<Vec<usize>> = Vec::new();
    for i in order {
        let start = notes[i].start;
        match chords.last_mut().filter(|c| start - notes[c[c.len() - 1]].start < apart && c.iter().all(|k| notes[*k].end() > start)) {
            Some(chord) => chord.push(i),
            None => chords.push(vec![i]),
        }
    }
    chords.retain(|c| c.len() > 1);
    for chord in &mut chords {
        chord.sort_by_key(|i| notes[*i].pitch);
    }
    chords
}

/// How far apart the notes of a chord that was strummed start at the most, in beats, to be taken for
/// one by what is dragged.
const STRUMMED: f64 = 0.125;

/// The note at `index` of `notes` and those it is a chord with, strummed or not.
pub fn chord_of(notes: &[Note], index: usize) -> BTreeSet<usize> {
    let all: Vec<usize> = (0..notes.len()).collect();
    chords(notes, &all, STRUMMED).into_iter().find(|c| c.contains(&index)).map_or_else(|| BTreeSet::from([index]), |c| c.into_iter().collect())
}

/// How far up its chord each of `notes` is, from 0, the lowest, to 1, the highest; none for one on its
/// own. Where all are, how far along they are from the first to the last.
pub fn ramp(notes: &[Note]) -> Vec<Option<f32>> {
    let mut all: Vec<usize> = (0..notes.len()).collect();
    let mut groups = chords(notes, &all, STRUMMED);
    if groups.is_empty() && all.len() > 1 {
        all.sort_by(|a, b| notes[*a].start.total_cmp(&notes[*b].start));
        groups.push(all);
    }
    let mut places = vec![None; notes.len()];
    for group in groups {
        let last = (group.len() - 1) as f32;
        for (k, i) in group.into_iter().enumerate() {
            places[i] = Some(k as f32 / last);
        }
    }
    places
}

/// Strums the chords of `notes` by hand: the one at `grabbed` starts `by` beats later (or earlier), the
/// note at the far end of its chord stays, and the ones between are spread out evenly, in every chord
/// alike. The notes still end where they did.
pub fn strum_by(notes: &mut [Note], grabbed: usize, by: f64) {
    let all: Vec<usize> = (0..notes.len()).collect();
    let chords = chords(notes, &all, STRUMMED);
    let Some((place, last)) = chords.iter().find_map(|c| Some((c.iter().position(|i| *i == grabbed)?, c.len() - 1))) else { return };
    // From the lowest up where the note is in the upper half, else from the highest down.
    let up = place * 2 >= last;
    let far = if up { place } else { last - place } as f64 / last as f64;
    for chord in chords {
        let last = chord.len() - 1;
        for (k, &i) in chord.iter().enumerate() {
            let along = if up { k } else { last - k } as f64 / last as f64;
            let n = &mut notes[i];
            let end = n.end();
            n.start = (n.start + by * along / far).min(end - n.length * 0.1).max(0.0);
            n.length = end - n.start;
        }
    }
}

/// Spreads every chord (two or more notes starting together) out like a strum, each note `spread`
/// beats after the one before it in the settings' direction (Up & Down alternates chord by chord),
/// each louder or softer than the one before by the settings' ramp, up to it by the last. The notes
/// still end where they did.
pub fn strum_with(notes: &mut [Note], selected: &BTreeSet<u32>, settings: &LayerSettings) -> BTreeSet<u32> {
    let picked = chosen(notes, selected);
    for (k, mut chord) in chords(notes, &picked, 1e-6).into_iter().enumerate() {
        let mut seed = Seed::new(notes[chord[0]].start, 0, 0);
        settings.direction.strike(&mut chord, k % 2 == 1, || seed.next());
        let last = (chord.len() - 1) as f64;
        for (step, &i) in chord.iter().enumerate() {
            let delay = step as f64 * settings.spread;
            let n = &mut notes[i];
            n.velocity = (n.velocity as f64 + settings.ramp * step as f64 / last).clamp(1.0 / 127.0, 1.0) as f32;
            let end = n.end();
            n.start += delay.min(n.length * 0.9);
            n.length = end - n.start;
        }
    }
    ids(notes, &picked)
}

/// Varies each chosen note's velocity, pan, pressure and timbre by up to the settings' amounts
/// (fractions of each one's range), either way. A note's pressure and timbre curves keep their
/// shape and move as one. Each note varies the same way every time it plays, as its start, pitch
/// and the settings' seed say.
pub fn humanize_with(notes: &mut [Note], selected: &BTreeSet<u32>, settings: &LayerSettings) -> BTreeSet<u32> {
    use super::ExpressionKind;
    let picked = chosen(notes, selected);
    for &i in &picked {
        let n = &mut notes[i];
        let mut seed = Seed::new(n.start, n.pitch, settings.seed);
        let mut vary = |amount: f64| (seed.next() * 2.0 - 1.0) * amount;
        n.velocity = (n.velocity as f64 + vary(settings.velocity)).clamp(1.0 / 127.0, 1.0) as f32;
        n.pan = (n.pan as f64 + vary(settings.pan) * 2.0).clamp(-1.0, 1.0) as f32;
        for (kind, amount) in [(ExpressionKind::Pressure, settings.pressure), (ExpressionKind::Timbre, settings.timbre)] {
            let offset = vary(amount) as f32;
            if amount <= 0.0 {
                continue;
            }
            let curve = n.curve_mut(kind);
            if curve.is_empty() {
                curve.push(super::AutomationPoint::new(0.0, kind.normalize(kind.rest())));
            }
            for p in curve.iter_mut() {
                p.value = (p.value + offset).clamp(0.0, 1.0);
            }
            super::simplify_curve(curve, kind);
        }
    }
    ids(notes, &picked)
}

/// Random numbers that come out the same for the same note: from its start, pitch and a seed.
struct Seed(u64);

impl Seed {
    fn new(start: f64, pitch: u8, seed: u32) -> Self {
        let mut s = Self(((start * 960.0).round() as i64 as u64) ^ ((pitch as u64) << 40) ^ ((seed as u64) << 20) ^ 0x9E37_79B9_7F4A_7C15);
        s.next();
        s
    }

    /// The next one, from 0 up to 1.
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// What a note layer does to the notes under it, and what the note editor does to notes at once.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum LayerKind {
    Quantize,
    Arpeggiate,
    Legato,
    Slide,
    Strum,
    Humanize,
    Slice,
}

impl LayerKind {
    pub const ALL: [LayerKind; 7] = [LayerKind::Quantize, LayerKind::Arpeggiate, LayerKind::Legato, LayerKind::Slide, LayerKind::Strum, LayerKind::Humanize, LayerKind::Slice];

    pub fn key(self) -> &'static str {
        match self {
            LayerKind::Quantize => "quantize",
            LayerKind::Arpeggiate => "arpeggiate",
            LayerKind::Legato => "legato",
            LayerKind::Slide => "slide",
            LayerKind::Strum => "strum",
            LayerKind::Humanize => "humanize",
            LayerKind::Slice => "slice",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LayerKind::Quantize => "Quantize",
            LayerKind::Arpeggiate => "Arpeggiate",
            LayerKind::Legato => "Legato",
            LayerKind::Slide => "Slide",
            LayerKind::Strum => "Strum",
            LayerKind::Humanize => "Humanize",
            LayerKind::Slice => "Slice",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }

    /// Applies this edit to the chosen notes (all of them when `selected` is empty).
    pub fn apply(self, notes: &mut Vec<Note>, selected: &BTreeSet<u32>, grid: f64, settings: &LayerSettings) -> BTreeSet<u32> {
        match self {
            LayerKind::Quantize => quantize_with(notes, selected, grid, settings),
            LayerKind::Arpeggiate => arpeggiate_with(notes, selected, grid, settings),
            LayerKind::Legato => legato_with(notes, selected, settings.gap),
            LayerKind::Slide => slide_with(notes, selected, settings.glide),
            LayerKind::Strum => strum_with(notes, selected, settings),
            LayerKind::Humanize => humanize_with(notes, selected, settings),
            LayerKind::Slice => slice_with(notes, selected, grid, settings.gate),
        }
    }

    /// Whether it steps on a grid, the layer's own, which its label shows.
    pub fn gridded(self) -> bool {
        matches!(self, LayerKind::Quantize | LayerKind::Arpeggiate | LayerKind::Slice)
    }
}

/// A non-destructive note edit a clip applies to the notes starting in its range of the clip's
/// content, as its slices play them. The notes themselves stay as they were written.
#[derive(Clone, PartialEq, Debug)]
pub struct NoteLayer {
    pub id: Uid,
    pub kind: LayerKind,
    pub start: f64,
    pub end: f64,
    pub grid: f64,
    pub enabled: bool,
    pub settings: LayerSettings,
}

impl NoteLayer {
    pub fn new(id: Uid, kind: LayerKind, start: f64, end: f64, grid: f64) -> Self {
        Self { id, kind, start, end, grid, enabled: true, settings: LayerSettings::default() }
    }
}

/// How a layer does its edit. Each kind reads only its own fields.
#[derive(Clone, PartialEq, Debug)]
pub struct LayerSettings {
    /// Quantize: how far notes move toward the grid, from 0 to 1.
    pub strength: f64,
    /// Quantize: whether note ends move onto the grid too.
    pub ends: bool,
    /// Quantize: the feel notes are pulled to.
    pub pattern: Pattern,
    /// Quantize: how far velocities follow the pattern's accents, from 0 to 1.
    pub accent: f64,
    /// Arpeggiate: the order of the steps. Strum: the order the notes come in.
    pub direction: Direction,
    /// Arpeggiate: how many octaves the arpeggio climbs through, from 1.
    pub octaves: u8,
    /// Arpeggiate and Slice: how long each step sounds, as a fraction of the step.
    pub gate: f64,
    /// Legato: beats left free before the next note; negative overlaps it.
    pub gap: f64,
    /// Slide: how much of each note's end glides into the next, from 0 to 1.
    pub glide: f64,
    /// Strum: beats between one note of a chord and the next.
    pub spread: f64,
    /// Strum: how much louder (or softer, below 0) the last note of a chord comes than the first,
    /// a fraction of velocity's range, the notes between in step.
    pub ramp: f64,
    /// Humanize: how far velocity, pan, pressure and timbre vary either way, as fractions of their ranges.
    pub velocity: f64,
    pub pan: f64,
    pub pressure: f64,
    pub timbre: f64,
    /// Humanize: which of the ways to vary is taken.
    pub seed: u32,
}

impl Default for LayerSettings {
    fn default() -> Self {
        Self {
            strength: 1.0,
            ends: false,
            pattern: Pattern::Grid,
            accent: 0.0,
            direction: Direction::Up,
            octaves: 1,
            gate: 1.0,
            gap: 0.0,
            glide: 0.5,
            spread: 1.0 / 32.0,
            ramp: 0.0,
            velocity: 0.1,
            pan: 0.1,
            pressure: 0.1,
            timbre: 0.1,
            seed: 0,
        }
    }
}

impl LayerSettings {
    /// What differs from the defaults for this kind, for the layer's label.
    pub fn summary(&self, kind: LayerKind) -> String {
        let d = Self::default();
        let mut parts = Vec::new();
        match kind {
            LayerKind::Quantize => {
                if self.strength != d.strength {
                    parts.push(format!("{:.0}%", self.strength * 100.0));
                }
                if self.ends {
                    parts.push("ends".into());
                }
                if self.pattern != d.pattern {
                    parts.push(self.pattern.label().to_lowercase());
                }
                if self.accent > 1e-9 {
                    parts.push(format!("vel {:.0}%", self.accent * 100.0));
                }
            }
            LayerKind::Arpeggiate => {
                if self.direction != d.direction {
                    parts.push(self.direction.label().to_lowercase());
                }
                if self.octaves > 1 {
                    parts.push(format!("{} oct", self.octaves));
                }
                if self.gate != d.gate {
                    parts.push(format!("gate {:.0}%", self.gate * 100.0));
                }
            }
            LayerKind::Slice => {
                if self.gate != d.gate {
                    parts.push(format!("gate {:.0}%", self.gate * 100.0));
                }
            }
            LayerKind::Legato => {
                if self.gap > 1e-9 {
                    parts.push(format!("gap {}", beats(self.gap)));
                } else if self.gap < -1e-9 {
                    parts.push(format!("overlap {}", beats(-self.gap)));
                }
            }
            LayerKind::Slide => {
                if self.glide != d.glide {
                    parts.push(format!("glide {:.0}%", self.glide * 100.0));
                }
            }
            LayerKind::Strum => {
                parts.push(beats(self.spread));
                if self.direction != d.direction {
                    parts.push(self.direction.strum_label().to_lowercase());
                }
                if self.ramp.abs() > 1e-9 {
                    parts.push(format!("vel {:+.0}%", self.ramp * 100.0));
                }
            }
            LayerKind::Humanize => {
                let amounts = [("vel", self.velocity, d.velocity), ("pan", self.pan, d.pan), ("pressure", self.pressure, d.pressure), ("timbre", self.timbre, d.timbre)];
                for (name, amount, default) in amounts {
                    if amount != default {
                        parts.push(format!("{name} {:.0}%", amount * 100.0));
                    }
                }
            }
        }
        parts.join(" · ")
    }
}

/// A short length in beats as a note value where it is one (1/16 for a quarter beat, 3/128 for
/// three 128ths).
pub fn beats(length: f64) -> String {
    // In 768ths of a whole note, which 256ths and 384ths both are.
    let parts = length * 192.0;
    let n = parts.round() as u64;
    if (parts - n as f64).abs() > 1e-6 || n == 0 || n > 768 {
        return format!("{length:.3} beats");
    }
    let gcd = (1..=n).rev().find(|d| n.is_multiple_of(*d) && 768u64.is_multiple_of(*d)).unwrap_or(1);
    format!("{}/{}", n / gcd, 768 / gcd)
}

/// Where every layer acts, whatever its kind: on the notes starting inside `window` (song beats),
/// and only there. Nothing it makes leaves the window: a note it would move out stays where it was,
/// a note it lengthens or adds stops at the window's end (unless the note already went further),
/// and a chord it replaces plays on as written from the end of the window. The same edit made to notes
/// at once names those `picked`. Says which notes are there now for those it was made to.
pub fn apply_in(kind: LayerKind, notes: &mut Vec<Note>, picked: Option<&BTreeSet<u32>>, (a, b): (f64, f64), grid: f64, settings: &LayerSettings) -> BTreeSet<u32> {
    let inside = |t: f64| t >= a - 1e-9 && t < b - 1e-9;
    let before: std::collections::HashMap<u32, Note> = notes.iter().filter(|n| inside(n.start) && picked.is_none_or(|p| p.contains(&n.id))).map(|n| (n.id, n.clone())).collect();
    if before.is_empty() || b <= a {
        return BTreeSet::new();
    }
    let chosen: BTreeSet<u32> = before.keys().copied().collect();
    let mut made = kind.apply(notes, &chosen, grid, settings);
    for n in notes.iter_mut().filter(|n| made.contains(&n.id)) {
        let old = before.get(&n.id);
        if let Some(old) = old.filter(|_| !inside(n.start)) {
            *n = old.clone();
            continue;
        }
        let reach = old.map_or(b, |o| o.end().max(b));
        if n.end() > reach {
            n.length = reach - n.start;
        }
    }
    notes.retain(|n| !made.contains(&n.id) || inside(n.start));
    let mut next = super::ids::past(notes.iter().map(|n| n.id).chain(before.keys().copied()));
    let present: BTreeSet<u32> = notes.iter().map(|n| n.id).collect();
    let mut tails: Vec<&Note> = before.values().filter(|o| !present.contains(&o.id) && o.end() > b + 1e-9).collect();
    tails.sort_by(|x, y| x.start.total_cmp(&y.start).then(x.pitch.cmp(&y.pitch)));
    for old in tails {
        notes.push(Note { id: next, ..old.split_at(b).1 });
        next = super::ids::next_inside(next + 1);
    }
    made.retain(|id| notes.iter().any(|n| n.id == *id));
    made
}

/// Runs a clip's layers, in order, over the notes its slices play: each takes what the ones before
/// it made.
pub fn apply_layers(layers: &[NoteLayer], mut notes: Vec<Note>) -> Vec<Note> {
    for layer in layers.iter().filter(|l| l.enabled) {
        apply_in(layer.kind, &mut notes, None, (layer.start, layer.end), layer.grid, &layer.settings);
    }
    notes
}

/// Numbers a clip's notes as its slices play them and runs its layers over them, sorted by start.
pub fn layered(layers: &[NoteLayer], mut laid: Vec<Note>) -> Vec<Note> {
    for (i, n) in laid.iter_mut().enumerate() {
        n.id = i as u32 + 1;
    }
    let mut notes = apply_layers(layers, laid);
    notes.sort_by(|a, b| a.start.total_cmp(&b.start));
    notes
}

/// A note as a track's layers play it, where they changed it.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerResult {
    pub note: Note,
    /// The layer it comes from: the last one over its start, else the nearest.
    pub layer: usize,
    /// Whether it plays somewhere else, or longer, higher or sliding, rather than only sounding
    /// different (its velocity, pan, pressure or timbre).
    pub moved: bool,
}

/// The notes a clip's layers change or add, in its content as they play from `a` to `b` after every
/// layer. Notes the layers leave exactly as they were are left out.
pub fn layer_results(midi: &super::MidiData, (a, b): (f64, f64)) -> Vec<LayerResult> {
    let on = |l: &NoteLayer| l.enabled && l.end > l.start;
    if !midi.layers.iter().any(on) {
        return Vec::new();
    }
    // What the comp and slices play, before the layers.
    let mut laid = if midi.slices.is_empty() { midi.comped() } else { midi.slices.notes(&midi.comped(), a, b) };
    laid.sort_by(|x, y| x.start.total_cmp(&y.start));
    let result = layered(&midi.layers, laid.clone());
    let layers = &midi.layers;
    let source = |n: &Note| {
        let inside = layers.iter().rposition(|l| on(l) && n.start >= l.start - 1e-9 && n.start < l.end - 1e-9);
        let distance = |l: &NoteLayer| if n.start < l.start { l.start - n.start } else { n.start - l.end };
        inside.or_else(|| (0..layers.len()).filter(|k| on(&layers[*k])).min_by(|a, b| distance(&layers[*a]).total_cmp(&distance(&layers[*b])))).unwrap_or(0)
    };
    changed(&laid, result).map(|(note, moved)| LayerResult { layer: source(&note), moved, note }).collect()
}

/// The notes of `result` that weren't there in `laid` (sorted by start), each with whether it plays
/// somewhere else (see `LayerResult::moved`).
pub fn changed(laid: &[Note], result: Vec<Note>) -> impl Iterator<Item = (Note, bool)> {
    let at = |n: &Note| {
        let from = laid.partition_point(|o| o.start < n.start - 1e-6);
        laid[from..].iter().take_while(|o| o.start <= n.start + 1e-6).cloned().collect::<Vec<_>>()
    };
    let placed = |o: &Note, n: &Note| o.pitch == n.pitch && (o.length - n.length).abs() < 1e-6 && o.slide == n.slide;
    let sounds = move |o: &Note, n: &Note| placed(o, n) && o.velocity == n.velocity && o.pan == n.pan && o.pressure == n.pressure && o.timbre == n.timbre;
    result
        .into_iter()
        .filter_map(move |n| {
            let there = at(&n);
            if there.iter().any(|o| sounds(o, &n)) {
                return None;
            }
            let moved = !there.iter().any(|o| placed(o, &n));
            Some((n, moved))
        })
}

/// Writes layer `index` of a clip into what it plays (inside its range of the content) and removes
/// it. The layers above it that are on and overlap it are written too, since its notes are what
/// they made. Given `within` (content beats), only that part is written; the parts of each written
/// layer outside it stay layers, the later part taking the next of `spares` when both remain. An
/// unsliced clip's notes change, in the takes they come from; a sliced clip gets the result as a
/// slice of its own over the range, with material of its own. Says whether anything was written.
pub fn bake_layer(midi: &mut super::MidiData, index: usize, within: Option<(f64, f64)>, spares: &[Uid]) -> bool {
    let Some(layer) = midi.layers.get(index).cloned() else { return false };
    let (a, b) = within.map_or((layer.start, layer.end), |(a, b)| (a.max(layer.start), b.min(layer.end)));
    if b <= a + 1e-9 {
        return false;
    }
    let above = layers_above(&midi.layers, index, (a, b));
    let written: Vec<usize> = (0..=index).filter(|k| *k == index || above.contains(k)).collect();
    let baked: Vec<NoteLayer> = written.iter().map(|k| midi.layers[*k].clone()).collect();
    let mut spares = spares.iter().copied();
    for &k in written.iter().rev() {
        let l = midi.layers.remove(k);
        let mut rest = Vec::new();
        if a > l.start + 1e-9 {
            rest.push(NoteLayer { end: a, ..l.clone() });
        }
        if b < l.end - 1e-9 {
            let id = if rest.is_empty() { l.id } else { spares.next().unwrap_or(l.id) };
            rest.push(NoteLayer { id, start: b, ..l.clone() });
        }
        for (j, part) in rest.into_iter().enumerate() {
            midi.layers.insert(k + j, part);
        }
    }
    let run = |notes: &mut Vec<Note>| {
        for l in &baked {
            apply_in(l.kind, notes, None, (a.max(l.start), b.min(l.end)), l.grid, &l.settings);
        }
    };
    if midi.slices.is_empty() {
        let mut notes = midi.comped();
        let before = notes.clone();
        run(&mut notes);
        if notes != before {
            midi.set_comped(notes);
        }
        return true;
    }
    let mut notes = midi.slices.notes(&midi.comped(), a, b);
    for (i, n) in notes.iter_mut().enumerate() {
        n.id = i as u32 + 1;
    }
    run(&mut notes);
    let source = midi.slices.fresh_material(b - a, midi.material_end());
    for n in notes.into_iter().filter(|n| n.start >= a - 1e-9 && n.start < b - 1e-9) {
        let n = if n.end() > b { n.split_at(b).0 } else { n };
        let id = fresh_note_id(&midi.notes);
        midi.notes.push(Note { id, start: n.start - a + source, ..n });
    }
    midi.slices.insert(a, b - a, source);
    true
}

/// The layers above `index` that are on and overlap `range`: applying the layer writes them too.
pub fn layers_above(layers: &[NoteLayer], index: usize, (a, b): (f64, f64)) -> Vec<usize> {
    (0..index.min(layers.len())).filter(|k| {
        let l = &layers[*k];
        l.enabled && l.start < b - 1e-9 && l.end > a + 1e-9
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quantize(notes: &mut [Note], selected: &BTreeSet<u32>, grid: f64) -> BTreeSet<u32> {
        quantize_with(notes, selected, grid, &LayerSettings::default())
    }

    fn legato(notes: &mut [Note], selected: &BTreeSet<u32>) -> BTreeSet<u32> {
        legato_with(notes, selected, 0.0)
    }

    fn arpeggiate(notes: &mut Vec<Note>, selected: &BTreeSet<u32>, grid: f64) -> BTreeSet<u32> {
        arpeggiate_with(notes, selected, grid, &LayerSettings::default())
    }

    fn notes(spec: &[(u8, f64, f64)]) -> Vec<Note> {
        spec.iter().enumerate().map(|(i, &(pitch, start, length))| Note { id: i as u32 + 1, ..Note::new(pitch, start, length, 0.8) }).collect()
    }

    fn shape(notes: &[Note]) -> Vec<(u8, f64, f64)> {
        let mut v: Vec<_> = notes.iter().map(|n| (n.pitch, n.start, n.length)).collect();
        v.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        v
    }

    #[test]
    fn quantize_snaps_starts_and_keeps_lengths() {
        let mut n = notes(&[(60, 0.13, 0.5), (62, 0.9, 0.3), (64, 2.37, 1.0)]);
        quantize(&mut n, &BTreeSet::from([1, 3]), 0.25);
        assert_eq!(shape(&n), vec![(60, 0.25, 0.5), (62, 0.9, 0.3), (64, 2.25, 1.0)]);
    }

    #[test]
    fn legato_ties_each_note_to_the_next() {
        let mut n = notes(&[(60, 0.0, 0.25), (64, 0.0, 0.25), (62, 1.0, 0.25), (65, 3.0, 0.5)]);
        legato(&mut n, &BTreeSet::new());
        assert_eq!(shape(&n), vec![(60, 0.0, 1.0), (64, 0.0, 1.0), (62, 1.0, 2.0), (65, 3.0, 0.5)]);
    }

    #[test]
    fn stretching_keeps_notes_as_they_are_to_one_another() {
        let mut n = notes(&[(60, 1.0, 0.5), (62, 2.0, 1.0), (64, 2.5, 0.25), (65, 4.0, 1.0)]);
        stretch(&mut n, &BTreeSet::from([1, 2, 3]), 2.0);
        assert_eq!(shape(&n), vec![(60, 1.0, 1.0), (62, 3.0, 2.0), (64, 4.0, 0.5), (65, 4.0, 1.0)], "from the first one's start, the one not picked left alone");
        stretch(&mut n, &BTreeSet::from([1, 2, 3]), 0.001);
        assert_eq!(shape(&n), vec![(60, 1.0, 0.0625), (62, 1.125, 0.125), (64, 1.1875, 0.03125), (65, 4.0, 1.0)], "as short as the shortest can get, all by as much");
    }

    #[test]
    fn arpeggiate_spreads_chords_and_leaves_single_notes() {
        let mut n = notes(&[(67, 0.0, 1.0), (60, 0.0, 1.0), (64, 0.0, 1.0), (72, 2.0, 0.5)]);
        let picked = arpeggiate(&mut n, &BTreeSet::new(), 0.25);
        assert_eq!(shape(&n), vec![(60, 0.0, 0.25), (64, 0.25, 0.25), (67, 0.5, 0.25), (60, 0.75, 0.25), (72, 2.0, 0.5)]);
        assert_eq!(picked.len(), 5);
        let unique: BTreeSet<u32> = n.iter().map(|x| x.id).collect();
        assert_eq!(unique.len(), n.len(), "every note keeps a distinct id");
    }

    #[test]
    fn a_chord_is_strummed_by_the_note_pulled_and_can_be_again() {
        let near = |n: &[Note], want: [f64; 3]| assert!(n.iter().zip(want).all(|(n, w)| (n.start - w).abs() < 1e-9 && (n.end() - 2.0).abs() < 1e-9), "{:?}", shape(n));
        let chord = notes(&[(60, 1.0, 1.0), (64, 1.0, 1.0), (67, 1.0, 1.0)]);
        // The highest pulled: up from the lowest. The lowest: down from the highest.
        let mut up = chord.clone();
        strum_by(&mut up, 2, 0.1);
        near(&up, [1.0, 1.05, 1.1]);
        let mut down = chord.clone();
        strum_by(&mut down, 0, 0.1);
        near(&down, [1.1, 1.05, 1.0]);
        // It is a chord still, and put back.
        strum_by(&mut up, 2, -0.1);
        near(&up, [1.0, 1.0, 1.0]);
        // Never past its end, and a line of notes is no chord.
        strum_by(&mut down, 0, 9.0);
        assert!(down.iter().all(|n| n.length > 0.0));
        let line = notes(&[(60, 0.0, 0.5), (64, 0.5, 0.5)]);
        let mut same = line.clone();
        strum_by(&mut same, 1, 0.1);
        assert_eq!(same, line);
        assert_eq!(ramp(&chord), [Some(0.0), Some(0.5), Some(1.0)]);
        assert_eq!(ramp(&line), [Some(0.0), Some(1.0)]);
        assert_eq!(chord_of(&chord, 1).len(), 3);
    }

    #[test]
    fn slicing_cuts_notes_into_steps_from_where_they_start() {
        let mut n = notes(&[(60, 0.1, 1.0), (62, 2.0, 0.6), (64, 3.0, 0.25), (65, 4.0, 1.0)]);
        let made = slice_with(&mut n, &BTreeSet::from([1, 2, 3]), 0.25, 1.0);
        let near = |got: Vec<(u8, f64, f64)>, want: &[(u8, f64, f64)]| {
            assert_eq!(got.len(), want.len(), "{got:?}");
            assert!(got.iter().zip(want).all(|(g, w)| g.0 == w.0 && (g.1 - w.1).abs() < 1e-9 && (g.2 - w.2).abs() < 1e-9), "{got:?}");
        };
        near(shape(&n), &[(60, 0.1, 0.25), (60, 0.35, 0.25), (60, 0.6, 0.25), (60, 0.85, 0.25), (62, 2.0, 0.25), (62, 2.25, 0.25), (62, 2.5, 0.1), (64, 3.0, 0.25), (65, 4.0, 1.0)]);
        assert_eq!(made.len(), 8);
        assert_eq!(n.iter().map(|x| x.id).collect::<BTreeSet<_>>().len(), n.len(), "every note keeps a distinct id");
        let mut gated = notes(&[(60, 0.0, 0.5)]);
        slice_with(&mut gated, &BTreeSet::new(), 0.25, 0.5);
        near(shape(&gated), &[(60, 0.0, 0.125), (60, 0.25, 0.125)]);
    }

    #[test]
    fn an_edit_made_at_once_is_what_a_layer_there_does_to_the_notes_picked() {
        for kind in LayerKind::ALL {
            let all = notes(&[(60, 0.1, 1.0), (64, 0.1, 1.0), (67, 0.1, 1.0), (60, 1.3, 0.5), (62, 2.0, 2.0)]);
            let settings = LayerSettings::default();
            let layered = apply_layers(&[NoteLayer::new(Uid(1), kind, 0.0, 8.0, 0.25)], all.clone());
            let mut at_once = all.clone();
            let made = apply_in(kind, &mut at_once, Some(&(1..=5).collect()), (0.0, 8.0), 0.25, &settings);
            assert_eq!(at_once, layered, "{}", kind.key());
            assert_eq!(made.len(), at_once.len());
            let mut one = all.clone();
            apply_in(kind, &mut one, Some(&BTreeSet::from([4])), (0.0, f64::INFINITY), 0.25, &settings);
            assert!(all.iter().filter(|n| n.id != 4).all(|n| one.contains(n)), "{} leaves those not picked", kind.key());
        }
    }

    #[test]
    fn splitting_a_note_shares_out_its_curves() {
        use crate::model::{ExpressionKind, curve_at};
        let mut note = Note::new(60, 0.0, 4.0, 0.8);
        note.pressure = ExpressionKind::Pressure.curve(&[(0.0, 0.0), (1.0, 1.0)]);
        note.timbre = ExpressionKind::Timbre.curve(&[(0.0, 0.5), (0.25, 0.5), (1.0, 0.9)]);
        let (left, right) = note.split_at(1.0);
        assert_eq!((left.length, right.start, right.length), (1.0, 1.0, 3.0));
        let pressure = ExpressionKind::Pressure;
        assert_eq!(curve_at(&left.pressure, 1.0, pressure), 0.25, "the left half ends where the cut was");
        assert_eq!(curve_at(&right.pressure, 0.0, pressure), 0.25, "and the right half starts there");
        assert!(left.timbre.is_empty(), "a half that stays at rest has no curve");
        assert!((curve_at(&right.timbre, 1.0, ExpressionKind::Timbre) - 0.9).abs() < 1e-6);
    }

    #[test]
    fn simplifying_keeps_the_shape() {
        use crate::model::{AutomationShape, ExpressionKind, simplify_curve};
        let kind = ExpressionKind::Pressure;
        let mut curve = kind.curve(&[(0.0, 0.0), (0.25, 0.25), (0.5, 0.5), (0.75, 0.2), (1.0, 0.2)]);
        simplify_curve(&mut curve, kind);
        assert_eq!(kind.pairs(&curve), vec![(0.0, 0.0), (0.5, 0.5), (0.75, 0.2), (1.0, 0.2)]);
        let mut flat = kind.curve(&[(0.0, 0.3), (0.5, 0.3), (1.0, 0.3)]);
        simplify_curve(&mut flat, kind);
        assert_eq!(kind.pairs(&flat), vec![(0.0, 0.3)], "a level is one point");
        let mut shaped = kind.curve(&[(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)]);
        shaped[1].shape = AutomationShape::Sine;
        simplify_curve(&mut shaped, kind);
        assert_eq!(shaped.len(), 3, "a shaped segment keeps its points");
        let mut resting = kind.curve(&[(0.0, 0.0), (1.0, 0.0)]);
        simplify_curve(&mut resting, kind);
        assert!(resting.is_empty(), "a curve at rest throughout is none");
    }

    #[test]
    fn a_slide_layer_glides_into_the_next_note_and_leaves_drawn_curves() {
        let pitch = crate::model::ExpressionKind::Pitch;
        let mut n = notes(&[(60, 0.0, 1.0), (67, 1.0, 1.0), (64, 2.0, 1.0), (72, 2.0, 1.0), (50, 3.0, 1.0)]);
        n[2].set_slide(0.0, 1.0);
        let layer = NoteLayer::new(Uid(1), LayerKind::Slide, 0.0, 2.0, 0.25);
        let out = apply_layers(&[layer], n.clone());
        let slides: Vec<_> = out.iter().map(|x| pitch.pairs(&x.slide)).collect();
        assert_eq!(slides[0], vec![(0.5, 0.0), (1.0, 7.0)]);
        assert_eq!(slides[1].last(), Some(&(1.0, -3.0)), "into the nearer of the chord after it");
        assert!(out[2].slide == n[2].slide && out[4].slide.is_empty(), "only notes starting in the layer slide, a drawn curve stays");
        let long = NoteLayer { settings: LayerSettings { glide: 0.25, ..Default::default() }, ..NoteLayer::new(Uid(1), LayerKind::Slide, 0.0, 1.0, 0.25) };
        assert_eq!(pitch.pairs(&apply_layers(&[long], n)[0].slide)[0], (0.75, 0.0));
    }

    #[test]
    fn quantize_patterns_pull_every_second_step_their_way_and_velocity_follows_the_accents() {
        let starts = |pattern: Pattern| {
            let mut n = notes(&[(60, 0.02, 0.1), (60, 0.27, 0.1), (60, 0.48, 0.1), (60, 0.8, 0.1)]);
            let settings = LayerSettings { pattern, ..Default::default() };
            quantize_with(&mut n, &BTreeSet::new(), 0.25, &settings);
            n.iter().map(|n| (n.start * 1000.0).round() / 1000.0).collect::<Vec<_>>()
        };
        assert_eq!(starts(Pattern::Grid), vec![0.0, 0.25, 0.5, 0.75]);
        // Every second sixteenth a sixth of one late, a third (a triplet's feel), half (dotted).
        assert_eq!(starts(Pattern::Swing), vec![0.0, 0.292, 0.5, 0.792]);
        assert_eq!(starts(Pattern::Shuffle), vec![0.0, 0.333, 0.5, 0.833]);
        assert_eq!(starts(Pattern::Dotted), vec![0.0, 0.375, 0.5, 0.875]);
        // Early instead.
        assert_eq!(starts(Pattern::Push), vec![0.0, 0.208, 0.5, 0.708]);
        // The grid's triplets: sixths of a beat.
        assert_eq!(starts(Pattern::Triplets), vec![0.0, 0.333, 0.5, 0.833]);
        // Velocity: full on the beat, less on the half beat, least between; none at 0.
        let mut n = notes(&[(60, 0.0, 0.1), (60, 0.25, 0.1), (60, 0.5, 0.1)]);
        quantize_with(&mut n, &BTreeSet::new(), 0.25, &LayerSettings { accent: 1.0, ..Default::default() });
        let v: Vec<f32> = n.iter().map(|n| n.velocity).collect();
        assert!((v[0] - 0.8).abs() < 1e-6 && (v[1] - 0.8 * 0.65).abs() < 1e-6 && (v[2] - 0.8 * 0.8).abs() < 1e-6, "{v:?}");
        let mut n = notes(&[(60, 0.25, 0.1)]);
        quantize_with(&mut n, &BTreeSet::new(), 0.25, &LayerSettings::default());
        assert_eq!(n[0].velocity, 0.8, "untouched without it");
    }

    #[test]
    fn a_strums_velocity_ramps_from_the_first_note_to_the_last() {
        let mut n = notes(&[(60, 0.0, 1.0), (64, 0.0, 1.0), (67, 0.0, 1.0)]);
        strum_with(&mut n, &BTreeSet::new(), &LayerSettings { ramp: -0.2, ..Default::default() });
        let mut by_pitch: Vec<(u8, f32)> = n.iter().map(|n| (n.pitch, n.velocity)).collect();
        by_pitch.sort_by_key(|p| p.0);
        let v: Vec<f32> = by_pitch.iter().map(|p| p.1).collect();
        assert!((v[0] - 0.8).abs() < 1e-6 && (v[1] - 0.7).abs() < 1e-6 && (v[2] - 0.6).abs() < 1e-6, "up, each softer: {v:?}");
    }

    #[test]
    fn a_strum_spreads_chords_and_keeps_their_ends() {
        let chord = notes(&[(64, 0.0, 2.0), (60, 0.0, 2.0), (67, 0.0, 2.0), (72, 2.0, 1.0), (62, 4.0, 2.0), (65, 4.0, 2.0)]);
        let layer = NoteLayer { settings: LayerSettings { spread: 0.25, direction: Direction::UpDown, ..Default::default() }, ..NoteLayer::new(Uid(1), LayerKind::Strum, 0.0, 8.0, 0.25) };
        let out = apply_layers(&[layer], chord);
        let mut got: Vec<_> = out.iter().map(|n| (n.pitch, n.start, n.end())).collect();
        got.sort_by_key(|g| g.0);
        assert_eq!(got, vec![(60, 0.0, 2.0), (62, 4.25, 6.0), (64, 0.25, 2.0), (65, 4.0, 6.0), (67, 0.5, 2.0), (72, 2.0, 3.0)], "up, then down the next chord; a single note stays");
    }

    #[test]
    fn humanize_varies_all_but_pitch_the_same_way_each_time() {
        let n = notes(&[(60, 0.0, 1.0), (62, 1.0, 1.0), (64, 2.0, 1.0)]);
        let layer = NoteLayer::new(Uid(1), LayerKind::Humanize, 0.0, 4.0, 0.25);
        let (once, again) = (apply_layers(std::slice::from_ref(&layer), n.clone()), apply_layers(std::slice::from_ref(&layer), n.clone()));
        assert_eq!(once, again);
        for (a, b) in n.iter().zip(&once) {
            assert_eq!((a.pitch, a.start, a.length), (b.pitch, b.start, b.length));
            assert!(b.slide.is_empty() && (a.velocity - b.velocity).abs() <= 0.1 + 1e-6 && b.pan.abs() <= 0.2 + 1e-6);
        }
        assert!(once.iter().any(|b| (b.velocity - 0.8).abs() > 1e-3) && once.iter().any(|b| !b.timbre.is_empty()));
        let other = NoteLayer { settings: LayerSettings { seed: 7, ..Default::default() }, ..layer };
        assert_ne!(apply_layers(&[other], n.clone()), once, "another seed varies them otherwise");
        let none = NoteLayer { settings: LayerSettings { velocity: 0.0, pan: 0.0, pressure: 0.0, timbre: 0.0, ..Default::default() }, ..NoteLayer::new(Uid(1), LayerKind::Humanize, 0.0, 4.0, 0.25) };
        assert_eq!(apply_layers(&[none], n.clone()), n);
    }

    #[test]
    fn lengths_read_as_note_values() {
        assert_eq!((beats(0.25), beats(0.09375), beats(4.0), beats(0.1)), ("1/16".into(), "3/128".into(), "1/1".into(), "0.100 beats".into()));
    }

    #[test]
    fn splitting_a_note_splits_its_slide() {
        let mut note = notes(&[(60, 0.0, 2.0)]).remove(0);
        note.set_slide(0.5, 4.0);
        let (left, right) = note.split_at(1.5);
        let n = [left, right];
        let pitch = crate::model::ExpressionKind::Pitch;
        assert_eq!(pitch.pairs(&n[0].slide), vec![(0.6667, 0.0), (1.0, 2.0)]);
        assert_eq!(pitch.pairs(&n[1].slide).first(), Some(&(0.0, 2.0)));
        assert!((n[1].expression(pitch, 1.0) - 4.0).abs() < 1e-4);
    }

    #[test]
    fn layers_only_touch_notes_starting_in_their_range() {
        let notes = notes(&[(60, 0.1, 0.5), (64, 4.1, 0.5), (67, 4.1, 0.5)]);
        let quantize = NoteLayer::new(Uid(1), LayerKind::Quantize, 0.0, 4.0, 0.25);
        let arp = NoteLayer::new(Uid(2), LayerKind::Arpeggiate, 4.0, 8.0, 0.25);
        let out = apply_layers(&[quantize.clone(), arp.clone()], notes.clone());
        assert_eq!(shape(&out), vec![(60, 0.0, 0.5), (64, 4.1, 0.25), (67, 4.35, 0.25)]);
        let off = NoteLayer { enabled: false, ..quantize };
        assert_eq!(shape(&apply_layers(&[off], notes.clone())), shape(&notes), "a switched-off layer does nothing");
    }

    fn midi(spec: &[(u8, f64, f64)]) -> super::super::MidiData {
        super::super::MidiData { notes: notes(spec), ..Default::default() }
    }

    #[test]
    fn results_show_notes_a_layer_only_varies() {
        let mut m = midi(&[(60, 0.0, 1.0), (64, 1.0, 1.0)]);
        m.layers.push(NoteLayer::new(Uid(1), LayerKind::Humanize, 0.0, 4.0, 0.25));
        let results = layer_results(&m, (0.0, 4.0));
        assert_eq!(results.len(), 2, "both notes sound different: {results:?}");
        assert!(results.iter().all(|r| !r.moved && r.layer == 0), "humanize moves nothing");
        assert!(results.iter().any(|r| r.note.velocity != 0.8 || !r.note.pressure.is_empty()));
    }

    #[test]
    fn applying_a_layer_writes_it_into_the_clip() {
        let mut m = midi(&[(60, 2.1, 0.5), (62, 9.1, 0.5)]);
        m.layers.push(NoteLayer::new(Uid(9), LayerKind::Quantize, 2.0, 6.0, 0.25));
        bake_layer(&mut m, 0, None, &[Uid(10)]);
        assert!(m.layers.is_empty());
        assert_eq!(shape(&m.notes), vec![(60, 2.0, 0.5), (62, 9.1, 0.5)], "only notes playing inside the layer move");
    }

    #[test]
    fn applying_a_layer_to_a_sliced_clip_makes_a_slice_of_the_result() {
        // Two slices both playing the first bar: quantizing the second writes a slice of its own.
        let mut m = midi(&[(60, 0.1, 0.5)]);
        m.slices.cut(4.0, (0.0, 8.0));
        let second = m.slices.at(5.0).unwrap().id;
        m.slices.slip(second, 0.0);
        m.layers.push(NoteLayer::new(Uid(9), LayerKind::Quantize, 4.0, 8.0, 0.25));
        assert!(bake_layer(&mut m, 0, None, &[Uid(10)]));
        let played: Vec<(u8, f64)> = m.played(0.0, 8.0).iter().map(|n| (n.pitch, n.start)).collect();
        assert_eq!(played, vec![(60, 0.1), (60, 4.0)], "the second plays quantized, the first as it was");
        let shared = m.slices.at(1.0).unwrap();
        assert!((shared.source - 0.0).abs() < 1e-9, "the first slice still plays the bar it cut");
        assert!(m.slices.at(5.0).unwrap().source >= 8.0, "the written one plays material of its own");
    }

    #[test]
    fn applying_inside_a_time_range_keeps_the_rest_of_the_layer() {
        let mut m = midi(&[(60, 1.1, 0.5), (62, 5.1, 0.5), (64, 9.1, 0.5)]);
        m.layers.push(NoteLayer::new(Uid(9), LayerKind::Quantize, 0.0, 12.0, 0.25));
        assert!(!bake_layer(&mut m, 0, Some((20.0, 24.0)), &[Uid(10)]), "nothing to write outside the layer");
        assert!(bake_layer(&mut m, 0, Some((4.0, 8.0)), &[Uid(10)]));
        let spans: Vec<(Uid, f64, f64)> = m.layers.iter().map(|l| (l.id, l.start, l.end)).collect();
        assert_eq!(spans, vec![(Uid(9), 0.0, 4.0), (Uid(10), 8.0, 12.0)]);
        assert_eq!(shape(&m.notes), vec![(60, 1.1, 0.5), (62, 5.0, 0.5), (64, 9.1, 0.5)]);
    }

    #[test]
    fn layer_settings_shape_the_edit() {
        let half = LayerSettings { strength: 0.5, ends: true, ..Default::default() };
        let mut n = notes(&[(60, 0.1, 0.3), (62, 0.3, 0.3)]);
        quantize_with(&mut n, &BTreeSet::new(), 0.25, &half);
        let s = shape(&n);
        assert!((s[0].1 - 0.05).abs() < 1e-9 && (s[0].2 - 0.4).abs() < 1e-9, "halfway to the grid, end included: {s:?}");
        assert!((s[1].1 - 0.275).abs() < 1e-9, "on a straight grid: {s:?}");

        let arp = LayerSettings { direction: Direction::Down, octaves: 2, gate: 0.5, ..Default::default() };
        let mut n = notes(&[(60, 0.0, 1.0), (64, 0.0, 1.0)]);
        arpeggiate_with(&mut n, &BTreeSet::new(), 0.25, &arp);
        assert_eq!(shape(&n), vec![(76, 0.0, 0.125), (72, 0.25, 0.125), (64, 0.5, 0.125), (60, 0.75, 0.125)]);

        let mut n = notes(&[(60, 0.0, 0.25), (62, 1.0, 0.25)]);
        legato_with(&mut n, &BTreeSet::new(), 0.125);
        assert_eq!(shape(&n)[0], (60, 0.0, 0.875));
        assert_eq!(LayerSettings { gap: -0.125, ..Default::default() }.summary(LayerKind::Legato), "overlap 1/32");
    }

    #[test]
    fn layers_act_only_inside_their_range() {
        // A chord held past the arpeggio's end arpeggiates up to the end and is held as written after.
        let chord = notes(&[(60, 6.0, 4.0), (64, 6.0, 4.0)]);
        let arp = NoteLayer::new(Uid(1), LayerKind::Arpeggiate, 0.0, 8.0, 0.5);
        assert_eq!(shape(&apply_layers(&[arp], chord)), vec![(60, 6.0, 0.5), (64, 6.5, 0.5), (60, 7.0, 0.5), (64, 7.5, 0.5), (60, 8.0, 2.0), (64, 8.0, 2.0)]);

        // Quantize does not pull a note out of its range, nor legato stretch one past its end.
        let n = notes(&[(60, 3.9, 0.5), (62, 1.1, 0.5)]);
        let q = NoteLayer::new(Uid(2), LayerKind::Quantize, 0.0, 4.0, 1.0);
        assert_eq!(shape(&apply_layers(&[q], n)), vec![(62, 1.0, 0.5), (60, 3.9, 0.5)]);
        let n = notes(&[(60, 0.0, 0.5), (62, 1.0, 0.5), (64, 6.0, 0.5)]);
        let legato = NoteLayer::new(Uid(3), LayerKind::Legato, 0.0, 2.0, 0.25);
        let l = NoteLayer { settings: LayerSettings { gap: -0.5, ..Default::default() }, ..legato };
        assert_eq!(shape(&apply_layers(&[l], n)), vec![(60, 0.0, 1.5), (62, 1.0, 0.5), (64, 6.0, 0.5)]);
    }

    #[test]
    fn layers_apply_in_order_to_what_the_ones_before_made() {
        // Quantizing first lines the notes up into a chord the arpeggio then spreads; the other way
        // round the arpeggio finds no chord.
        let n = notes(&[(60, 0.05, 1.0), (64, 0.0, 1.0)]);
        let q = NoteLayer::new(Uid(1), LayerKind::Quantize, 0.0, 4.0, 0.25);
        let arp = NoteLayer::new(Uid(2), LayerKind::Arpeggiate, 0.0, 4.0, 0.5);
        assert_eq!(shape(&apply_layers(&[q.clone(), arp.clone()], n.clone())), vec![(60, 0.0, 0.5), (64, 0.5, 0.5)]);
        assert_eq!(shape(&apply_layers(&[arp.clone(), q.clone()], n.clone())), vec![(60, 0.0, 1.0), (64, 0.0, 1.0)]);

        // Applying the arpeggio writes the quantize above it too, so the notes play as they did.
        let mut m = super::super::MidiData { notes: n.clone(), layers: vec![q, arp], ..Default::default() };
        assert_eq!(layers_above(&m.layers, 1, (0.0, 4.0)), vec![0]);
        assert!(bake_layer(&mut m, 1, Some((0.0, 2.0)), &[Uid(5), Uid(6)]));
        let spans: Vec<(LayerKind, f64, f64)> = m.layers.iter().map(|l| (l.kind, l.start, l.end)).collect();
        assert_eq!(spans, vec![(LayerKind::Quantize, 2.0, 4.0), (LayerKind::Arpeggiate, 2.0, 4.0)]);
        assert_eq!(shape(&m.notes), vec![(60, 0.0, 0.5), (64, 0.5, 0.5)]);
    }
}
