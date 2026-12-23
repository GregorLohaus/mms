//! The Harmonizer's editor: the pitch sung and each voice's moving over the notes of the scale, and
//! the voices side by side, each with its interval, its place and how loosely it sings.

use eframe::egui::Color32;

use super::duck_editor::scope;
use super::pitch_editor::{Line, Plot, plot};
use super::synth_editor::{choice, knobs, scale_row, value};
use super::theme;
use super::widgets::{self, Table};
use crate::audio::Probe;
use crate::model::{Track, Uid, harmonizer as h, pattern::note_name};
use crate::session::Session;

const WIDTH: f32 = 720.0;
const PLOT_H: f32 = 220.0;
/// How far past the lowest and highest voice the plot reaches, in semitones, and how far from the
/// line at least.
const ROUND: f32 = 4.0;
const LEAST: f32 = 7.0;

fn color(voice: usize) -> Color32 {
    [theme::accent(), theme::clip_loop(), theme::solo(), theme::violet()][voice % h::COUNT]
}

/// The notes of the scale `mask` over an octave from middle C, and each voice's over them: what is
/// drawn until something is sung.
fn example(params: &[f32], mask: u16) -> Vec<Vec<f32>> {
    let notes: Vec<i64> = (60..=72).filter(|note| mask & 1 << (note % 12) != 0).collect();
    let voices = (0..h::COUNT).map(|k| notes.iter().map(|&note| h::interval(params, k, mask, note).map_or(0.0, |by| (note + by as i64) as f32)).collect());
    voices.chain([notes.iter().map(|note| *note as f32).collect()]).collect()
}

/// `song` is the scale's notes at the playhead (a bit for each of the twelve), 0 for none.
pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, song: u16) {
    table.set_width(WIDTH);
    let playhead = session.transport.playhead;
    let params: Vec<f32> = (0..h::voice(h::COUNT, 0)).map(|i| value(track, device, i, playhead)).collect();
    let chords = params[h::MODE].round() as usize == h::CHORDS;
    let mut changed = false;
    table.heading_with("Mode", |ui| {
        changed |= choice(ui, track, device, h::MODE, &h::MODES, theme::accent());
        widgets::note_cell(ui, if chords { "for chords: a chord is on no one note, so every step is as far all through" } else { "for one voice: its steps are counted from the note it is on" });
    });
    let mask = h::mask(&params, song);
    if !chords {
        changed |= scale_row(table, track, device, [h::SCALE, h::ROOT], playhead);
    }
    let on = |k: usize| params[h::voice(k, h::BY)].round() as usize != h::OFF;
    if chords {
        table.title("Levels", "input and output");
        scope(table, device, session, PLOT_H, false, false);
    } else {
        table.heading_with("Pitch", |ui| {
            widgets::at_end(ui, |ui| {
                for k in (0..h::COUNT).rev().filter(|k| on(*k)) {
                    widgets::caption_cell_of(ui, color(k), &format!("Voice {}", k + 1));
                }
                widgets::caption_cell_of(ui, theme::text(), "Sung");
            });
        });
        let voices: [_; h::COUNT] = std::array::from_fn(|k| move |p: &Probe| p.voices[k]);
        let mut lines: Vec<Line> = voices.iter().enumerate().map(|(k, pitch)| Line { color: color(k), width: 1.8, held: false, pitch }).collect();
        lines.push(Line { color: theme::text(), width: 1.4, held: false, pitch: &|p| p.pitch[0] });
        // As far as the voices go over a scale's first note, which is about as far as over the others.
        let far = |pick: fn(f32, f32) -> f32| (0..h::COUNT).filter_map(|k| h::interval(&params, k, mask, 60)).fold(0.0, |far, by| pick(far, by as f32));
        let span = [(far(f32::min) - ROUND).min(-LEAST), (far(f32::max) + ROUND).max(LEAST)];
        let says = |now: Option<&Probe>| {
            let Some(p) = now else { return vec![("no pitch".to_string(), theme::text_dim())] };
            let name = |pitch: f32| note_name(pitch.round().clamp(0.0, 127.0) as u8);
            [(name(p.pitch[0]), theme::text())].into_iter().chain((0..h::COUNT).filter(|k| p.voices[*k] > 0.0).map(|k| (name(p.voices[k]), color(k)))).collect()
        };
        plot(table, device, session, &lines, &Plot { height: PLOT_H, mask, span, says: &says, until: &example(&params, mask), waits: "the scale sung up and its voices, until something is sung" });
    }
    let overall: &[(usize, &str)] = if chords {
        &[(h::GLIDE, "Glide"), (h::SPREAD, "Spread"), (h::DRY, "Dry"), (h::VOICES, "Voices")]
    } else {
        &[(h::GLIDE, "Glide"), (h::BREATH, "Breath"), (h::SPREAD, "Spread"), (h::DRY, "Dry"), (h::VOICES, "Voices")]
    };
    knobs(table, track, device, session, theme::text(), overall);
    let notes = if matches!(mask, 0 | 0xFFF) { 7 } else { mask.count_ones() };
    table.blocks(h::COUNT, |row| {
        for k in 0..h::COUNT {
            row.block(|table| {
                let own = |field: usize| h::voice(k, field);
                let (picked, color) = (params[own(h::BY)].round() as usize, color(k));
                let interval = match picked {
                    h::BY_STEPS => h::called(params[own(h::STEPS)].round() as i32, notes),
                    h::BY_SEMITONES => format!("{:+.0} semitones", params[own(h::SEMITONES)]),
                    _ => String::new(),
                };
                table.title_in(&format!("Voice {}", k + 1), &interval, if on(k) { color } else { theme::text_dim() }, |_| {});
                table.line(|ui| changed |= choice(ui, track, device, own(h::BY), &h::COUNTED, color));
                let by = if picked == h::BY_SEMITONES { (own(h::SEMITONES), "Semitones") } else { (own(h::STEPS), "Steps") };
                let list = [by, (own(h::LEVEL), "Level"), (own(h::PAN), "Pan"), (own(h::FORMANT), "Formant"), (own(h::DETUNE), "Detune"), (own(h::DRIFT), "Drift"), (own(h::DELAY), "Delay"), (own(h::TIMING), "Timing")];
                knobs(table, track, device, session, if on(k) { color } else { theme::text_dim() }, &list);
            });
        }
    });
    if changed {
        session.action_label = Some("Harmonizer".into());
    }
    table.note("Timing is how much later than its Delay a voice may come, and Drift how far off its pitch it may be: both wander with the song, each voice's its own way. Formant is the size of its throat: up a smaller one, down a larger one");
}
