//! The Chord's editor: the chord a key plays on a keyboard to play it with, the notes sounding over
//! it, and under it which chord it is, how it is laid out and how loud each of its notes is.

use eframe::egui::{self, Color32, Ui};

use super::devices::param_row;
use super::piano::{Mark, Piano};
use super::piano_roll::note_name;
use super::synth_editor::{choice, combo, knob, value};
use super::theme;
use super::widgets::{self, Table};
use crate::model::chord::{self, BASS_PART, MOST, Settings};
use crate::model::{NOTE_NAMES, ParamTarget, Track, Uid};
use crate::session::Session;

/// A knob's cell, less the line it shares with the next. The key has one, each note added and the bass.
const KNOB: f32 = 93.0;
const COLUMNS: usize = MOST + 2;
const WIDTH: f32 = KNOB * COLUMNS as f32 + 1.0;
/// How many octaves the keyboard has.
const OCTAVES: u8 = 5;

fn part_color(part: usize) -> Color32 {
    match part {
        0 => theme::clip_loop(),
        BASS_PART => theme::violet(),
        _ => theme::accent(),
    }
}

/// What a note `over` semitones over a chord's root is in it.
fn interval_name(over: i32) -> String {
    const CLOSE: [&str; 12] = ["1", "b2", "2", "b3", "3", "4", "b5", "5", "#5", "6", "b7", "7"];
    const HIGH: [&str; 12] = ["8", "b9", "9", "#9", "10", "11", "#11", "12", "b13", "13", "b14", "14"];
    let within = over.rem_euclid(12) as usize;
    match over {
        ..0 => format!("low {}", CLOSE[within]),
        0..12 => CLOSE[within].into(),
        12..24 => HIGH[within].into(),
        24 => "15".into(),
        _ => format!("high {}", CLOSE[within]),
    }
}

fn set(track: &mut Track, device: Uid, index: usize, real: f32) {
    if let Some(p) = track.param_mut(ParamTarget::Device { device, param: index }) {
        p.value = p.normalize(real);
    }
}

/// `song` is the scale's notes at the playhead (a bit for each of the twelve), 0 for none.
pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, song: u16) {
    table.set_width(WIDTH);
    let playhead = session.transport.playhead;
    let read = |track: &Track| Settings::read(&(0..chord::params().len()).map(|i| value(track, device, i, playhead)).collect::<Vec<_>>(), song);
    let settings = read(track);

    // The key shown: the one played, as long as it is, or the last one that was.
    let shown = egui::Id::new(("chord_key", device));
    let [down, sounding] = session.probes.get(&device).and_then(|h| h.back()).filter(|_| session.hearing(device)).map_or([0; 2], |p| p.notes);
    let mut key: u8 = table.ui().data(|d| d.get_temp(shown)).unwrap_or(60);
    if down != 0 && down & 1 << key == 0 {
        key = down.trailing_zeros() as u8;
    }
    let of_key = settings.chord(key, None);
    let live = sounding != 0;
    // One key's chord is written as it sounds, led on from the one before.
    let pitches: Vec<u8> = if live && down.count_ones() == 1 { (0..128).filter(|p| sounding & 1 << p != 0).collect() } else { of_key.tones().iter().map(|t| t.pitch).collect() };
    let named = pitches.first().and_then(|foot| of_key.name(*foot)).map_or_else(String::new, |n| format!("{n}: "));
    let names: Vec<String> = pitches.iter().map(|p| note_name(*p)).collect();
    table.title("Keys", &format!("{} plays {named}{}", note_name(key), names.join(" ")));
    let piano = Piano::new(table, "Keys", OCTAVES, of_key.tones().iter().map(|t| t.pitch).chain([key]));
    let held = piano.held();
    piano.paint(settings.scale(), |pitch| {
        // A note led to another octave is the same part of the chord.
        let part = |same: &dyn Fn(u8) -> bool| of_key.tones().iter().find(|t| same(t.pitch)).map(|t| t.part);
        let itself = part(&|p| p == pitch);
        let color = match live {
            true if sounding & 1 << pitch != 0 => part_color(itself.or_else(|| part(&|p| p % 12 == pitch % 12)).unwrap_or(1)),
            true => return None,
            false => part_color(itself?).gamma_multiply(0.7),
        };
        Some(Mark { color, label: NOTE_NAMES[pitch as usize % 12].into() })
    });
    piano.response.on_hover_text("Click a key to see and hear the chord it plays");
    if let Some(pitch) = held {
        key = pitch;
    }
    // Held down with the mouse, a key is one of the keyboard live notes come from.
    let playing = held.map(|pitch| (device, pitch));
    if playing != session.key_play.filter(|(d, _)| *d == device) {
        session.key_play = playing;
        table.ui().ctx().request_repaint();
    }
    table.ui().data_mut(|d| d.insert_temp(shown, key));

    let color = theme::accent();
    let own = value(track, device, chord::CHORD, playhead).round() as usize == 0;
    table.blocks(2, |row| {
        row.block(|table| {
            table.heading("Chord");
            table.row("Kind", |ui| combo(ui, track, device, chord::CHORD));
            table.row("Scale", |ui| {
                if value(track, device, chord::SCALE, playhead).round() >= 2.0 {
                    widgets::columns(ui, 2, |ui, k| {
                        combo(ui, track, device, if k == 0 { chord::SCALE } else { chord::ROOT });
                    });
                } else {
                    combo(ui, track, device, chord::SCALE);
                }
            });
            if own {
                table.note("Note 1 to 6 are how far each is from the key; in a scale each goes to the scale's note of that degree (3 and 4 to its third)");
            } else {
                if table.button("Change its notes", true).on_hover_text("Make it a Custom chord of the same notes, each with a knob of its own").clicked() {
                    for (k, semitones) in settings.own_notes().into_iter().enumerate() {
                        set(track, device, chord::note(k), semitones as f32);
                    }
                    set(track, device, chord::CHORD, 0.0);
                    session.action_label = Some("Change Chord Notes".into());
                }
                table.note("In a scale each key plays the chord of this kind that fits: Major plays every triad of it, Major 7 every seventh. Song is the song's scale, and the chord as named where it has none");
            }
        });
        row.block(|table| {
            table.heading("Voicing");
            table.line(|ui| choice(ui, track, device, chord::VOICING, &chord::VOICINGS, color));
            table.row("Bass", |ui| choice(ui, track, device, chord::BASS, &chord::BASSES, part_color(BASS_PART)));
            for param in [chord::INVERSION, chord::LEADING] {
                param_row(table, track, ParamTarget::Device { device, param }, color, session);
            }
            table.note("Voice Leading turns each chord over to where its notes move little from the one before, and stays round the first; a key more than an octave off is a new place to stay. The bass keeps to the root");
        });
    });

    table.title("Notes", "how loud each is, of how hard the key was struck");
    let settings = read(track);
    let mut notes = |table: &mut Table<'_>, cell: &mut dyn FnMut(&mut Ui, usize, &mut Track, &mut Session)| table.grid(COLUMNS, |ui, part| cell(ui, part, track, session));
    if own {
        notes(table, &mut |ui, part, track, session| {
            if (1..=MOST).contains(&part) {
                knob(ui, track, device, chord::note(part - 1), &format!("Note {part}"), part_color(part), session);
            }
        });
    }
    notes(table, &mut |ui, part, track, session| {
        let (index, label) = match part {
            0 => (chord::KEY_VELOCITY, format!("Key {}", note_name(of_key.root))),
            BASS_PART => (chord::BASS_VELOCITY, "Bass".into()),
            _ => match settings.over(of_key.root, part - 1) {
                Some(over) => (chord::velocity(part - 1), format!("{} · {}", interval_name(over), NOTE_NAMES[(of_key.root as i32 + over).rem_euclid(12) as usize])),
                None => return,
            },
        };
        if part != BASS_PART || settings.has_bass() {
            knob(ui, track, device, index, &label, part_color(part), session);
        }
    });
}
