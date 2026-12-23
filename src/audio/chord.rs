//! The Chord: each note plays a chord, built by `model::chord`.

use super::dsp::{Context, NoteBuffer, NoteEffect, NoteOn};
use super::note_fx::Played;
use crate::model::chord::{self, Settings};

/// The most notes of a clip that are found sounding where playback starts.
const FOUND: usize = 128;

pub struct Chord {
    played: Played,
    /// The chord before, which a led one stays near, and whether a clip's note played it.
    last: Option<(chord::Chord, bool)>,
    /// The notes found sounding where playback starts, with the chords they play.
    found: Vec<(NoteOn, chord::Chord)>,
}

impl Default for Chord {
    fn default() -> Self {
        Self { played: Played::default(), last: None, found: Vec::with_capacity(FOUND) }
    }
}

impl Chord {
    /// The chord `n` plays, which the next is led on from.
    fn next(&mut self, settings: &Settings, n: &NoteOn) -> chord::Chord {
        let chord = settings.chord(n.pitch, self.last.as_ref().map(|(chord, _)| chord));
        self.last = Some((chord, n.end.is_finite()));
        chord
    }
}

/// The notes of `chord` as `n` plays them, on its channel, so what is bent or pressed is the whole
/// chord.
fn notes(settings: &Settings, chord: &chord::Chord, n: &NoteOn) -> impl Iterator<Item = NoteOn> {
    chord.tones().iter().map(|tone| NoteOn { pitch: tone.pitch, velocity: n.velocity * settings.shares[tone.part], ..*n })
}

impl NoteEffect for Chord {
    fn process(&mut self, ctx: &Context, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        let settings = Settings::read(params, ctx.scale);
        for n in input.as_slice() {
            if self.played.ends(ctx, n) {
                continue;
            }
            let chord = match self.found.iter().position(|(f, _)| (f.pitch, f.end) == (n.pitch, n.end)) {
                Some(i) => self.found.swap_remove(i).1,
                None => self.next(&settings, n),
            };
            for note in notes(&settings, &chord, n) {
                self.played.play(ctx, n, note);
            }
        }
        self.found.clear();
        self.played.run(ctx, output);
    }

    fn recall(&mut self, ctx: &Context, params: &[f32], note: &NoteOn, output: &mut NoteBuffer) {
        let settings = Settings::read(params, ctx.scale);
        let chord = self.next(&settings, note);
        notes(&settings, &chord, note).for_each(|n| output.push(n));
        if note.end > ctx.beat && self.found.len() < FOUND {
            self.found.push((*note, chord));
        }
    }

    fn played(&mut self) -> Option<&mut Played> {
        Some(&mut self.played)
    }

    fn release_timed(&mut self) {
        self.played.release_timed();
        // Each time round the loop goes on from what is before it (see `recall`), as the first did.
        self.last = self.last.filter(|(_, timed)| !timed);
    }

    fn reset(&mut self) {
        self.played.clear();
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::super::note_fx::rig::*;
    use super::*;
    use crate::model::Device;

    fn set(values: &[(usize, f32)]) -> Vec<f32> {
        let device = Device::create("Chord", crate::model::Uid(1)).unwrap();
        let mut all: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        for (i, v) in values {
            all[*i] = *v;
        }
        all
    }

    fn starts(heard: &[NoteOn]) -> Vec<(u8, u8)> {
        heard.iter().filter(|n| !n.is_off()).map(|n| (n.pitch, (n.velocity * 100.0).round() as u8)).collect()
    }

    #[test]
    fn each_note_plays_a_chord_with_its_own_velocities_on_its_channel() {
        let own = set(&[(chord::CHORD, 0.0), (chord::note(1), -5.0), (chord::velocity(0), 50.0), (chord::velocity(1), 25.0), (chord::note(2), 12.0), (chord::velocity(2), 0.0)]);
        let heard = run(&mut Chord::default(), |_| own.clone(), &[down(0.25, 60).on_channel(3), timed(0.5, 0.5, 72)], 0, 1.0, 64);
        assert_eq!(starts(&heard), [(55, 20), (60, 80), (64, 40), (67, 20), (72, 80), (76, 40)]);
        assert!(heard.iter().filter(|n| n.beat < 0.5).all(|n| n.channel == 3 && n.end == f64::INFINITY));
        assert!(heard.iter().filter(|n| n.beat >= 0.5).all(|n| n.channel == 0 && n.end == 1.0), "{heard:?}");
    }

    #[test]
    fn a_chord_ends_whole_however_it_was_changed_while_held() {
        let moving = |beat: f64| set(&[(chord::CHORD, (beat * 40.0) as f32 % 33.0), (chord::INVERSION, (beat * 23.0).sin() as f32 * 4.0), (chord::VOICING, (beat * 9.0) as f32 % 5.0), (chord::LEADING, 1.0), (chord::BASS, (beat * 5.0) as f32 % 3.0)]);
        // Overlapping keys whose chords share notes, played and in a clip, the scale the song's.
        let mut notes = Vec::new();
        for k in 0..40 {
            let (beat, pitch) = (k as f64 * 0.11, 50 + (k * 7 % 12) as u8);
            notes.extend([down(beat, pitch), up(beat + 0.35, pitch), timed(beat + 0.05, 0.4, pitch + 3)]);
        }
        notes.sort_by(|a, b| a.beat.total_cmp(&b.beat));
        let heard = run(&mut Chord::default(), moving, &notes, 0b1010_1011_0101, 6.0, 64);
        assert!(hanging(&heard).is_empty());
        assert!(starts(&heard).len() > 200);
    }

    #[test]
    fn blocks_of_any_length_play_the_same() {
        let led = set(&[(chord::LEADING, 1.0), (chord::CHORD, 13.0)]);
        let notes: Vec<NoteOn> = [60, 65, 67, 62, 69, 64].iter().enumerate().map(|(k, p)| timed(k as f64 * 0.37, 0.3, *p)).collect();
        let play = |len: usize| run(&mut Chord::default(), |_| led.clone(), &notes, 0b1010_1011_0101, 3.0, len).iter().map(|n| (n.pitch, n.beat.to_bits(), n.end.to_bits())).collect::<Vec<_>>();
        assert_eq!(play(64), play(64));
        for len in [7, 50] {
            assert_eq!(play(64), play(len));
        }
    }

    #[test]
    fn two_keys_whose_chords_share_a_note_play_it_once() {
        // C and E minor: E and G are in both.
        let heard = run(&mut Chord::default(), |_| set(&[]), &[timed(0.0, 1.0, 60), timed(0.0, 2.0, 64)], 0b1010_1011_0101, 1.0, 64);
        assert_eq!(heard.iter().map(|n| (n.pitch, n.end)).collect::<Vec<_>>(), [(60, 1.0), (64, 2.0), (67, 2.0), (71, 2.0)]);
    }
}
