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
    let picked = chosen(notes, selected);
    for &i in &picked {
        notes[i].start = ((notes[i].start / grid).round() * grid).max(0.0);
    }
    ids(notes, &picked)
}

/// Stretches each note to where the next later note starts, so the line plays legato. Only the notes
/// being edited count as "next", which lets one voice be tied without touching the rest.
pub fn legato(notes: &mut [Note], selected: &BTreeSet<u32>) -> BTreeSet<u32> {
    let picked = chosen(notes, selected);
    let mut starts: Vec<f64> = picked.iter().map(|i| notes[*i].start).collect();
    starts.sort_by(f64::total_cmp);
    for &i in &picked {
        let start = notes[i].start;
        if let Some(next) = starts.iter().find(|s| **s > start + 1e-6) {
            notes[i].length = next - start;
        }
    }
    ids(notes, &picked)
}

/// Turns every chord (two or more notes starting together) into a rising arpeggio that steps through
/// its pitches once per grid step for as long as the chord lasted. Single notes are left alone.
pub fn arpeggiate(notes: &mut Vec<Note>, selected: &BTreeSet<u32>, grid: f64) -> BTreeSet<u32> {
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
        let mut voices: Vec<Note> = chord.iter().map(|i| notes[*i].clone()).collect();
        voices.sort_by_key(|n| n.pitch);
        let start = voices[0].start;
        let end = voices.iter().map(Note::end).fold(start, f64::max);
        let steps = ((end - start) / grid).round().max(1.0) as usize;
        for k in 0..steps {
            let voice = &voices[k % voices.len()];
            let at = start + k as f64 * grid;
            arpeggios.push(Note { start: at, length: grid.min(end - at), ..voice.clone() });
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
    pub fn apply(self, notes: &mut Vec<Note>, selected: &BTreeSet<u32>, grid: f64) -> BTreeSet<u32> {
        match self {
            LayerKind::Quantize => quantize(notes, selected, grid),
            LayerKind::Arpeggiate => arpeggiate(notes, selected, grid),
            LayerKind::Legato => legato(notes, selected),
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
}

/// Runs a track's layers, in order, over notes laid out in song time.
pub fn apply_layers(layers: &[NoteLayer], mut notes: Vec<Note>) -> Vec<Note> {
    for layer in layers.iter().filter(|l| l.enabled && l.end > l.start) {
        let chosen: BTreeSet<u32> = notes.iter().filter(|n| n.start >= layer.start - 1e-9 && n.start < layer.end - 1e-9).map(|n| n.id).collect();
        if !chosen.is_empty() {
            layer.kind.apply(&mut notes, &chosen, layer.grid);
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

/// The notes a track's layers change or add, in song time, as they play after every layer. Notes
/// the layers leave as they were are left out.
pub fn layer_results(track: &super::Track) -> Vec<Note> {
    if !track.note_layers.iter().any(|l| l.enabled && l.end > l.start) {
        return Vec::new();
    }
    let laid = track.laid_notes(&|_, _| true);
    let result = layered(&track.note_layers, laid.clone());
    let unchanged = |n: &Note| {
        let from = laid.partition_point(|o| o.start < n.start - 1e-6);
        laid[from..].iter().take_while(|o| o.start <= n.start + 1e-6).any(|o| o.pitch == n.pitch && (o.length - n.length).abs() < 1e-6)
    };
    result.into_iter().filter(|n| !unchanged(n)).collect()
}

/// Writes a layer into the notes of the track's MIDI clips (where they play inside its range) and
/// removes it. A looped clip's notes change in every repeat, since the repeats share one set of notes.
pub fn bake_layer(track: &mut super::Track, index: usize) {
    if index >= track.note_layers.len() {
        return;
    }
    let layer = track.note_layers.remove(index);
    for clip in &mut track.clips {
        let origin = clip.start - clip.offset;
        let (from, to) = (clip.start, clip.end());
        let super::ClipContent::Midi(midi) = &mut clip.content else { continue };
        let mut laid: Vec<Note> = midi.notes.iter().map(|n| Note { start: n.start + origin, ..n.clone() }).collect();
        let chosen: BTreeSet<u32> = laid.iter().filter(|n| n.start >= layer.start.max(from) - 1e-9 && n.start < layer.end.min(to) - 1e-9).map(|n| n.id).collect();
        if chosen.is_empty() {
            continue;
        }
        layer.kind.apply(&mut laid, &chosen, layer.grid);
        midi.notes = laid.into_iter().map(|n| Note { start: n.start - origin, ..n }).collect();
    }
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
        let quantize = NoteLayer { id: Uid(1), kind: LayerKind::Quantize, start: 0.0, end: 4.0, grid: 0.25, enabled: true };
        let arp = NoteLayer { id: Uid(2), kind: LayerKind::Arpeggiate, start: 4.0, end: 8.0, grid: 0.25, enabled: true };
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
        track.note_layers.push(NoteLayer { id: Uid(9), kind: LayerKind::Quantize, start: 8.0, end: 12.0, grid: 0.25, enabled: true });
        bake_layer(track, 0);
        assert!(track.note_layers.is_empty());
        let super::super::ClipContent::Midi(m) = &track.clips[0].content else { unreachable!() };
        assert_eq!(shape(&m.notes), vec![(60, 2.0, 0.5), (62, 9.1, 0.5)], "only notes playing inside the layer move");
    }
}
