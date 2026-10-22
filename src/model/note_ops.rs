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

/// Moves note starts onto the grid, keeping their lengths.
pub fn quantize(notes: &mut [Note], selected: &BTreeSet<u32>, grid: f64) -> BTreeSet<u32> {
    quantize_with(notes, selected, grid, &LayerSettings::default())
}

/// Moves notes toward the grid by the settings' strength, delaying every second step by its swing,
/// and their ends too when it says so.
pub fn quantize_with(notes: &mut [Note], selected: &BTreeSet<u32>, grid: f64, settings: &LayerSettings) -> BTreeSet<u32> {
    let picked = chosen(notes, selected);
    let target = |t: f64| {
        let step = (t / grid).round();
        step * grid + if (step as i64).rem_euclid(2) == 1 { settings.swing * grid / 3.0 } else { 0.0 }
    };
    let pull = |t: f64, to: f64| t + (to - t) * settings.strength;
    for &i in &picked {
        let (start, end) = (notes[i].start, notes[i].end());
        let snapped = target(start);
        let new_start = pull(start, snapped).max(0.0);
        let new_end = if settings.ends { pull(end, target(end).max(snapped + grid)) } else { new_start + notes[i].length };
        notes[i].start = new_start;
        notes[i].length = (new_end - new_start).max(1e-3);
    }
    ids(notes, &picked)
}

/// Stretches each note to where the next later note starts, so the line plays legato. Only the notes
/// being edited count as "next", which lets one voice be tied without touching the rest.
pub fn legato(notes: &mut [Note], selected: &BTreeSet<u32>) -> BTreeSet<u32> {
    legato_with(notes, selected, 0.0)
}

/// Legato that stops `gap` beats before the next note, or overlaps it when `gap` is negative.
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

/// Turns every chord (two or more notes starting together) into a rising arpeggio that steps through
/// its pitches once per grid step for as long as the chord lasted. Single notes are left alone.
pub fn arpeggiate(notes: &mut Vec<Note>, selected: &BTreeSet<u32>, grid: f64) -> BTreeSet<u32> {
    arpeggiate_with(notes, selected, grid, &LayerSettings::default())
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
}

/// Arpeggiates chords in the settings' direction over its number of octaves, each step sounding for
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
        let order: Vec<usize> = match settings.direction {
            Direction::Up | Direction::Random => (0..voices.len()).collect(),
            Direction::Down => (0..voices.len()).rev().collect(),
            Direction::UpDown => (0..voices.len()).chain((1..voices.len().saturating_sub(1)).rev()).collect(),
        };
        let start = chord_notes[0].start;
        let end = chord_notes.iter().map(Note::end).fold(start, f64::max);
        let steps = ((end - start) / grid).round().max(1.0) as usize;
        // Random steps are picked from the chord's start, so a chord always plays the same way.
        let mut seed = (start * 960.0).round() as u64 ^ 0x9E37_79B9_7F4A_7C15;
        for k in 0..steps {
            let voice = match settings.direction {
                Direction::Random => {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    &voices[(seed % voices.len() as u64) as usize]
                }
                _ => &voices[order[k % order.len()]],
            };
            let at = start + k as f64 * grid;
            arpeggios.push(Note { start: at, length: (grid * settings.gate.clamp(0.05, 1.0)).min(end - at), ..voice.clone() });
        }
        gone.extend(chord.iter().map(|i| notes[*i].id));
    }
    notes.retain(|n| !gone.contains(&n.id));
    for mut note in arpeggios {
        note.id = fresh_note_id(notes);
        keep.insert(note.id);
        notes.push(note);
    }
    keep
}

/// Makes each chosen note slide, over its second half, into the pitch of the next chosen note, the
/// way a 303 slide ties a line together. When every chosen note already slides, the slides go instead.
pub fn slide_to_next(notes: &mut [Note], selected: &BTreeSet<u32>) -> BTreeSet<u32> {
    let picked = chosen(notes, selected);
    if picked.iter().all(|i| !notes[*i].slide.is_empty()) {
        for &i in &picked {
            notes[i].slide.clear();
        }
        return ids(notes, &picked);
    }
    let mut order = picked.clone();
    order.sort_by(|a, b| notes[*a].start.total_cmp(&notes[*b].start));
    for (k, &i) in order.iter().enumerate() {
        let start = notes[i].start;
        let Some(&next) = order[k + 1..].iter().find(|j| notes[**j].start > start + 1e-6) else { continue };
        let interval = notes[next].pitch as f32 - notes[i].pitch as f32;
        if interval != 0.0 {
            notes[i].set_slide(0.5, interval);
        }
    }
    ids(notes, &picked)
}

/// What a note layer does to the notes under it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LayerKind {
    Quantize,
    Arpeggiate,
    Legato,
}

impl LayerKind {
    pub const ALL: [LayerKind; 3] = [LayerKind::Quantize, LayerKind::Arpeggiate, LayerKind::Legato];

    pub fn key(self) -> &'static str {
        match self {
            LayerKind::Quantize => "quantize",
            LayerKind::Arpeggiate => "arpeggiate",
            LayerKind::Legato => "legato",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LayerKind::Quantize => "Quantize",
            LayerKind::Arpeggiate => "Arpeggiate",
            LayerKind::Legato => "Legato",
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
        }
    }
}

/// A non-destructive note edit a track applies to the notes starting in its time range (in song
/// beats) when they play. The notes themselves stay as they were written.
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
    /// Quantize: how late every second grid step lands, from 0 (straight) to 1 (a triplet shuffle).
    pub swing: f64,
    /// Quantize: whether note ends move onto the grid too.
    pub ends: bool,
    /// Arpeggiate: the order of the steps.
    pub direction: Direction,
    /// Arpeggiate: how many octaves the arpeggio climbs through, from 1.
    pub octaves: u8,
    /// Arpeggiate: how long each step sounds, as a fraction of the step.
    pub gate: f64,
    /// Legato: beats left free before the next note; negative overlaps it.
    pub gap: f64,
}

impl Default for LayerSettings {
    fn default() -> Self {
        Self { strength: 1.0, swing: 0.0, ends: false, direction: Direction::Up, octaves: 1, gate: 1.0, gap: 0.0 }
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
                if self.swing != d.swing {
                    parts.push(format!("swing {:.0}%", self.swing * 100.0));
                }
                if self.ends {
                    parts.push("ends".into());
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
            LayerKind::Legato => {
                if self.gap > 1e-9 {
                    parts.push(format!("gap {}", beats(self.gap)));
                } else if self.gap < -1e-9 {
                    parts.push(format!("overlap {}", beats(-self.gap)));
                }
            }
        }
        parts.join(" · ")
    }
}

/// A short length in beats as a note value where it is one (1/16 for a quarter beat).
pub fn beats(length: f64) -> String {
    let notes = 1.0 / (length / 4.0);
    if (notes - notes.round()).abs() < 1e-6 && notes >= 1.0 { format!("1/{}", notes.round() as u32) } else { format!("{length:.3} beats") }
}

/// Runs a track's layers, in order, over notes laid out in song time.
pub fn apply_layers(layers: &[NoteLayer], mut notes: Vec<Note>) -> Vec<Note> {
    for layer in layers.iter().filter(|l| l.enabled && l.end > l.start) {
        let chosen: BTreeSet<u32> = notes.iter().filter(|n| n.start >= layer.start - 1e-9 && n.start < layer.end - 1e-9).map(|n| n.id).collect();
        if !chosen.is_empty() {
            layer.kind.apply(&mut notes, &chosen, layer.grid, &layer.settings);
        }
    }
    notes
}

/// Numbers notes laid out in song time and runs the layers over them, sorted by start.
pub fn layered(layers: &[NoteLayer], mut laid: Vec<Note>) -> Vec<Note> {
    for (i, n) in laid.iter_mut().enumerate() {
        n.id = i as u32 + 1;
    }
    let mut notes = apply_layers(layers, laid);
    notes.sort_by(|a, b| a.start.total_cmp(&b.start));
    notes
}

/// The notes a track's layers change or add, in song time, as they play after every layer, each with
/// the index of the layer it comes from (the last one over its start, else the nearest). Notes the
/// layers leave as they were are left out.
pub fn layer_results(track: &super::Track) -> Vec<(Note, usize)> {
    if !track.note_layers.iter().any(|l| l.enabled && l.end > l.start) {
        return Vec::new();
    }
    let laid = track.laid_notes(&|_, _| true);
    let result = layered(&track.note_layers, laid.clone());
    let unchanged = |n: &Note| {
        let from = laid.partition_point(|o| o.start < n.start - 1e-6);
        laid[from..].iter().take_while(|o| o.start <= n.start + 1e-6).any(|o| o.pitch == n.pitch && (o.length - n.length).abs() < 1e-6)
    };
    let source = |n: &Note| {
        let on = |l: &NoteLayer| l.enabled && l.end > l.start;
        let inside = track.note_layers.iter().rposition(|l| on(l) && n.start >= l.start - 1e-9 && n.start < l.end - 1e-9);
        let distance = |l: &NoteLayer| if n.start < l.start { l.start - n.start } else { n.start - l.end };
        inside.or_else(|| (0..track.note_layers.len()).filter(|k| on(&track.note_layers[*k])).min_by(|a, b| distance(&track.note_layers[*a]).total_cmp(&distance(&track.note_layers[*b])))).unwrap_or(0)
    };
    result.into_iter().filter(|n| !unchanged(n)).map(|n| {
        let k = source(&n);
        (n, k)
    }).collect()
}

/// Writes a layer into the notes of the track's MIDI clips (where they play inside its range) and
/// removes it. A looped clip's notes change in every repeat, since the repeats share one set of notes.
/// Given `within` (song beats), only that part of the layer is written; the parts outside it stay
/// layers, the later one taking the id `spare` when both remain. Says whether anything was written.
pub fn bake_layer(track: &mut super::Track, index: usize, within: Option<(f64, f64)>, spare: Uid) -> bool {
    let Some(layer) = track.note_layers.get(index).cloned() else { return false };
    let (a, b) = within.map_or((layer.start, layer.end), |(a, b)| (a.max(layer.start), b.min(layer.end)));
    if b <= a + 1e-9 {
        return false;
    }
    track.note_layers.remove(index);
    let mut rest = Vec::new();
    if a > layer.start + 1e-9 {
        rest.push(NoteLayer { end: a, ..layer.clone() });
    }
    if b < layer.end - 1e-9 {
        rest.push(NoteLayer { id: if rest.is_empty() { layer.id } else { spare }, start: b, ..layer.clone() });
    }
    for (k, l) in rest.into_iter().enumerate() {
        track.note_layers.insert(index + k, l);
    }
    for clip in &mut track.clips {
        let origin = clip.start - clip.offset;
        let (from, to) = (clip.start, clip.end());
        let super::ClipContent::Midi(midi) = &mut clip.content else { continue };
        let mut laid: Vec<Note> = midi.notes.iter().map(|n| Note { start: n.start + origin, ..n.clone() }).collect();
        let chosen: BTreeSet<u32> = laid.iter().filter(|n| n.start >= a.max(from) - 1e-9 && n.start < b.min(to) - 1e-9).map(|n| n.id).collect();
        if chosen.is_empty() {
            continue;
        }
        layer.kind.apply(&mut laid, &chosen, layer.grid, &layer.settings);
        midi.notes = laid.into_iter().map(|n| Note { start: n.start - origin, ..n }).collect();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn arpeggiate_spreads_chords_and_leaves_single_notes() {
        let mut n = notes(&[(67, 0.0, 1.0), (60, 0.0, 1.0), (64, 0.0, 1.0), (72, 2.0, 0.5)]);
        let picked = arpeggiate(&mut n, &BTreeSet::new(), 0.25);
        assert_eq!(shape(&n), vec![(60, 0.0, 0.25), (64, 0.25, 0.25), (67, 0.5, 0.25), (60, 0.75, 0.25), (72, 2.0, 0.5)]);
        assert_eq!(picked.len(), 5);
        let unique: BTreeSet<u32> = n.iter().map(|x| x.id).collect();
        assert_eq!(unique.len(), n.len(), "every note keeps a distinct id");
    }

    #[test]
    fn slides_reach_the_next_note_and_toggle_off() {
        let mut n = notes(&[(60, 0.0, 1.0), (67, 1.0, 1.0), (64, 2.0, 1.0)]);
        slide_to_next(&mut n, &BTreeSet::new());
        let slides: Vec<_> = n.iter().map(|x| x.slide.last().map(|p| p.1)).collect();
        assert_eq!(slides, vec![Some(7.0), Some(-3.0), None], "the last note has nothing to slide into");
        assert_eq!(crate::model::bend_at(&n[0].slide, 0.25), 0.0);
        assert_eq!(crate::model::bend_at(&n[0].slide, 0.75), 3.5);
        slide_to_next(&mut n, &BTreeSet::from([2, 3]));
        assert!(!n[1].slide.is_empty(), "one chosen note without a slide means add, not remove");
        slide_to_next(&mut n, &BTreeSet::from([2]));
        assert!(n[1].slide.is_empty());
    }

    #[test]
    fn splitting_a_note_splits_its_slide() {
        let mut n = notes(&[(60, 0.0, 2.0)]);
        n[0].set_slide(0.5, 4.0);
        crate::model::split_note(&mut n, 0, 1.5).unwrap();
        assert_eq!(n[0].slide, vec![(0.5 / 0.75, 0.0), (1.0, 2.0)]);
        assert_eq!(n[1].slide.first(), Some(&(0.0, 2.0)));
        assert_eq!(crate::model::bend_at(&n[1].slide, 1.0), 4.0);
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

    #[test]
    fn applying_a_layer_writes_it_into_the_clip() {
        let mut project = super::super::Project::empty();
        let t = project.add_track("Keys");
        let mut clip = project.new_clip(super::super::ClipKind::Midi, 8.0, 8.0);
        clip.offset = 2.0;
        if let super::super::ClipContent::Midi(m) = &mut clip.content {
            m.notes = notes(&[(60, 2.1, 0.5), (62, 9.1, 0.5)]);
        }
        let track = project.track_mut(t).unwrap();
        track.clips.push(clip);
        track.note_layers.push(NoteLayer::new(Uid(9), LayerKind::Quantize, 8.0, 12.0, 0.25));
        bake_layer(track, 0, None, Uid(10));
        assert!(track.note_layers.is_empty());
        let super::super::ClipContent::Midi(m) = &track.clips[0].content else { unreachable!() };
        assert_eq!(shape(&m.notes), vec![(60, 2.0, 0.5), (62, 9.1, 0.5)], "only notes playing inside the layer move");
    }

    #[test]
    fn applying_inside_a_time_range_keeps_the_rest_of_the_layer() {
        let mut project = super::super::Project::empty();
        let t = project.add_track("Keys");
        let mut clip = project.new_clip(super::super::ClipKind::Midi, 0.0, 16.0);
        if let super::super::ClipContent::Midi(m) = &mut clip.content {
            m.notes = notes(&[(60, 1.1, 0.5), (62, 5.1, 0.5), (64, 9.1, 0.5)]);
        }
        let track = project.track_mut(t).unwrap();
        track.clips.push(clip);
        track.note_layers.push(NoteLayer::new(Uid(9), LayerKind::Quantize, 0.0, 12.0, 0.25));
        assert!(!bake_layer(track, 0, Some((20.0, 24.0)), Uid(10)), "nothing to write outside the layer");
        assert!(bake_layer(track, 0, Some((4.0, 8.0)), Uid(10)));
        let spans: Vec<(Uid, f64, f64)> = track.note_layers.iter().map(|l| (l.id, l.start, l.end)).collect();
        assert_eq!(spans, vec![(Uid(9), 0.0, 4.0), (Uid(10), 8.0, 12.0)]);
        let super::super::ClipContent::Midi(m) = &track.clips[0].content else { unreachable!() };
        assert_eq!(shape(&m.notes), vec![(60, 1.1, 0.5), (62, 5.0, 0.5), (64, 9.1, 0.5)]);
    }

    #[test]
    fn layer_settings_shape_the_edit() {
        let half = LayerSettings { strength: 0.5, swing: 1.0, ends: true, ..Default::default() };
        let mut n = notes(&[(60, 0.1, 0.3), (62, 0.3, 0.3)]);
        quantize_with(&mut n, &BTreeSet::new(), 0.25, &half);
        let s = shape(&n);
        assert!((s[0].1 - 0.05).abs() < 1e-9 && (s[0].2 - 0.4).abs() < 1e-9, "halfway to the grid, end included: {s:?}");
        assert!((s[1].1 - (0.3 + (0.25 + 0.25 / 3.0 - 0.3) * 0.5)).abs() < 1e-9, "odd steps swing late: {s:?}");

        let arp = LayerSettings { direction: Direction::Down, octaves: 2, gate: 0.5, ..Default::default() };
        let mut n = notes(&[(60, 0.0, 1.0), (64, 0.0, 1.0)]);
        arpeggiate_with(&mut n, &BTreeSet::new(), 0.25, &arp);
        assert_eq!(shape(&n), vec![(76, 0.0, 0.125), (72, 0.25, 0.125), (64, 0.5, 0.125), (60, 0.75, 0.125)]);

        let mut n = notes(&[(60, 0.0, 0.25), (62, 1.0, 0.25)]);
        legato_with(&mut n, &BTreeSet::new(), 0.125);
        assert_eq!(shape(&n)[0], (60, 0.0, 0.875));
        assert_eq!(LayerSettings { gap: -0.125, ..Default::default() }.summary(LayerKind::Legato), "overlap 1/32");
    }
}
