//! The Note Echo's editor: the echoes of a note over time, how hard, how long and which each is, a
//! keyboard to play it with and to see them sound on, and under it what each echo is of the one
//! before it.

use super::echoes::{self, Graph};
use super::piano::{Mark, Piano, Shown};
use super::piano_roll::note_name;
use super::synth_editor::{choice, combo, knobs, value};
use super::theme;
use super::widgets::{self, Handle, Table, handles};
use crate::model::note_echo::{self as echo, Settings};
use crate::model::{NOTE_NAMES, ParamTarget, Track, Uid, beats_to_seconds};
use crate::session::Session;

const WIDTH: f32 = 640.0;
/// How many octaves the keyboard has.
const OCTAVES: u8 = 5;
/// The note whose echoes are drawn: how hard it is struck and how many beats it lasts.
const NOTE: (f32, f64) = (0.8, 0.25);

/// `song` is the scale's notes at the playhead (a bit for each of the twelve), 0 for none.
pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, tempo: f64, song: u16) {
    table.set_width(WIDTH);
    let playhead = session.transport.playhead;
    let (color, second, note) = (theme::solo(), theme::accent(), theme::clip_loop());
    let values: Vec<f32> = (0..=echo::MOST).map(|i| value(track, device, i, playhead)).collect();
    let settings = Settings::read(&values, song);
    let mut shown = Shown::new(table, device, session);
    let key = shown.key;
    let (velocity, length) = NOTE;
    let all = settings.echoes(key, velocity, length, tempo);
    let ms = |beats: f64| (beats_to_seconds(beats, tempo) * 1000.0) as f32;
    let first = ms(settings.gap(1, 1.0, tempo).unwrap_or(0.0));
    let shade = |velocity: f32| color.gamma_multiply(0.4 + 0.6 * velocity);

    table.heading("Echoes");
    table.explain("Drag the foot of the first echo for the time, and the ring on the second for how hard each is of the one before it. A double-click on a handle puts it back.");
    let end = all.iter().map(|(at, length, ..)| ms(at + length)).fold(0.0, f32::max);
    let graph = Graph::new(table, device, echoes::HEIGHT, (end * 1.05).clamp(500.0, 16000.0).max(first * 2.2));
    let own = if settings.through { note } else { note.gamma_multiply(0.3) };
    // Named where they climb, and where there is room beside the last name.
    let mut named = f32::NEG_INFINITY;
    let mut name = |at: f32, pitch: u8| {
        let room = settings.transpose != 0 && at - named > 26.0;
        named = if room { at } else { named };
        room.then(|| note_name(pitch))
    };
    graph.held(0.0, ms(length), velocity, name(graph.x(0.0), key), own);
    for (at, length, pitch, velocity) in &all {
        graph.held(ms(*at), ms(*length), *velocity, name(graph.x(ms(*at)), *pitch), shade(*velocity));
    }
    let velocities = all.get(1).map(|(at, .., velocity)| Handle::new(echo::VELOCITY, "Velocity", eframe::egui::pos2(graph.x(ms(*at)), graph.y(*velocity)), second).bends());
    let on: Vec<Handle<'_, usize>> = velocities.into_iter().chain((!all.is_empty()).then(|| graph.foot(echo::TIME, first))).collect();
    let held = handles(&graph.painter, &graph.response, &on);
    if let Some(on) = held.on.filter(|_| graph.response.double_clicked()) {
        echoes::reset(track, device, echo::TIMING, on.sets);
        session.action_label = Some("Note Echo".into());
    } else if let Some((index, pos)) = held.dragged() {
        if index == echo::TIME {
            echoes::set_time(track, device, echo::TIMING, settings.beats.is_some(), graph.ms(pos.x), tempo);
        } else if let Some(p) = track.param_mut(ParamTarget::Device { device, param: index }) {
            // The second is that share of a share.
            p.value = p.normalize((graph.level(pos.y).max(0.0) / velocity).sqrt() * 100.0);
        }
        session.action_label = Some("Note Echo".into());
    }
    graph.caption(format!("{} · {} echo{}", echoes::time_text(track, device, echo::TIMING, playhead, first), all.len(), if all.len() == 1 { "" } else { "es" }));

    table.title("Keys", &if shown.sounding != 0 { "what is sounding".into() } else { format!("{} and its echoes", note_name(key)) });
    let piano = Piano::new(table, "Keys", OCTAVES, all.iter().map(|e| e.2).chain([key]));
    // All twelve are no scale to mark.
    piano.paint(if settings.scale == 0xFFF { 0 } else { settings.scale }, |pitch| {
        let echoed = || all.iter().filter(|e| e.2 == pitch).map(|e| e.3).reduce(f32::max);
        let color = if shown.sounding != 0 {
            if shown.sounding & 1 << pitch == 0 {
                return None;
            }
            if shown.down & 1 << pitch != 0 { note } else { color }
        } else if pitch == key {
            own
        } else {
            shade(echoed()?)
        };
        Some(Mark { color, label: NOTE_NAMES[pitch as usize % 12].into() })
    });
    piano.play(table, device, session, &mut shown);
    piano.response.on_hover_text("Click a key to see and hear its echoes");

    let synced = settings.beats.is_some();
    table.blocks(2, |row| {
        row.block(|table| {
            table.heading_with("Sync", |ui| {
                choice(ui, track, device, echo::SYNC, &["Off", "On"], color);
                widgets::explain_cell(ui, if synced { "swings with the song" } else { "by the clock" });
            });
            let list: Vec<(usize, &str)> = echo::TIMING.knobs(synced).into_iter().chain([(echo::SPACING, "Spacing")]).collect();
            knobs(table, track, device, session, color, &list);
        });
        row.block(|table| {
            table.heading_with("Until", |ui| choice(ui, track, device, echo::UNTIL, &echo::UNTILS, color));
            let counted: &[(usize, &str)] = if settings.until_quiet { &[] } else { &[(echo::REPEATS, "Repeats")] };
            let list: Vec<(usize, &str)> = counted.iter().copied().chain([(echo::VELOCITY, "Velocity"), (echo::LENGTH, "Length")]).collect();
            knobs(table, track, device, session, color, &list);
        });
    });
    table.blocks(2, |row| {
        row.block(|table| {
            table.heading("Pitch");
            table.row("Steps of", |ui| {
                if values[echo::SCALE].round() >= 2.0 {
                    widgets::columns(ui, 2, |ui, k| {
                        combo(ui, track, device, if k == 0 { echo::SCALE } else { echo::ROOT });
                    });
                } else {
                    combo(ui, track, device, echo::SCALE);
                }
            });
            knobs(table, track, device, session, second, &[(echo::TRANSPOSE, "Transpose"), (echo::RANGE, "Range")]);
        });
        row.block(|table| {
            table.heading("Notes");
            table.row("Played note", |ui| choice(ui, track, device, echo::THROUGH, &["Left Out", "Let Through"], second));
            knobs(table, track, device, session, second, &[(echo::MOST, "Most Echoes")]);
        });
    });
    table.explain("Velocity, Length, Spacing and Transpose are each echo's of the one before it. Steps of Chromatic are semitones; past its Range an echo starts over, octaves back on the same note. With more than Most Echoes to sound, those gone round most give way");
}
