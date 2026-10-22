//! Edits applied to several notes at once. They act on the selected notes, or on every note when
//! nothing is selected, and return the notes to select afterwards.

use std::collections::BTreeSet;

use super::{Note, fresh_note_id};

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
}
