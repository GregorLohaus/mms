//! The Acid Synth's editor: its sound, then its step sequencer, a grid of notes over three
//! octaves with rows for accents, slides and ties under it. The rows are shaded by the project's
//! scale at the playhead, as the piano roll's are; with Snap on, notes go only where it has them.

use eframe::egui::{self, Align2, Color32, FontId, Rect, Stroke, pos2, vec2};

use super::axis::SongTime;
use super::step_row::{self, Graph, Lane, Shows, Timing, pattern, set_pattern};
use super::synth_editor::{choice, knobs, value};
use super::widgets::Table;
use super::{theme, widgets};
use crate::audio::note_fx::snap_to_scale;
use crate::model::pattern::{Play, note_name};
use crate::model::{Groove, ParamTarget, Pattern, Scale, Track, Uid, acid};
use crate::session::Session;

const WIDTH: f32 = 712.0;
const ROW_H: f32 = 6.5;
const OCTAVES: u8 = 3;
const FLAGS: [Lane; 3] = [Lane { name: "Accent", shows: Shows::Dot }, Lane { name: "Slide", shows: Shows::Dot }, Lane { name: "Tie", shows: Shows::Dot }];

/// The step playing now, while the song runs the sequencer.
fn playing_step(track: &Track, device: Uid, session: &Session, time: &SongTime, length: usize) -> Option<usize> {
    let playhead = session.transport.playhead;
    let mode = value(track, device, acid::SEQUENCER, playhead).round() as usize;
    if mode != acid::SONG || !session.transport.playing {
        return None;
    }
    let step = crate::model::note_value(value(track, device, acid::RATE, playhead), value(track, device, acid::FEEL, playhead));
    // On the song's grid, so swung as the song is.
    Some(((time.swing.written(playhead) / step).floor() as i64).rem_euclid(length as i64) as usize)
}

/// Where a note plays: in the scale, when the notes snap to it.
fn played(note: u8, scale: Option<Scale>, snap: bool) -> u8 {
    match scale {
        Some(s) if snap => snap_to_scale(note, s.mask(), 0).unwrap_or(note),
        _ => note,
    }
}

#[allow(clippy::too_many_arguments)]
fn grid(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, time: &SongTime, mut p: Pattern, scale: Option<Scale>, snap: bool) {
    let color = theme::accent();
    let n = p.length;
    let rows = OCTAVES as usize * 12 + 1;
    let played = |note: u8| played(note, scale, snap);
    // Three octaves from the C at or below the lowest note.
    let lowest = p.playing().iter().filter(|s| s.play != Play::Rest).map(|s| played(s.note)).min().unwrap_or(Pattern::ROOT);
    let base = (lowest / 12 * 12).min(127 - OCTAVES * 12);
    let playhead = session.transport.playhead;
    let beats = crate::model::note_value(value(track, device, acid::RATE, playhead), value(track, device, acid::FEEL, playhead));
    let graph = Graph::new(table, rows as f32 * ROW_H + 6.0, &FLAGS, &Timing { song: time, at: playhead, count: n, beats, own: Groove::default() });
    let painter = &graph.painter;
    let rect = graph.response.rect;
    let notes = Rect::from_min_size(graph.above.min, vec2(graph.above.width(), rows as f32 * ROW_H));
    let span = |i: usize| graph.span(i);
    let y_of = |note: u8| notes.bottom() - (note.saturating_sub(base) as f32 + 1.0) * ROW_H;
    // Rows: shaded by the scale (its root picked out and named), else the black keys darker; each C
    // labelled.
    for r in 0..rows {
        let note = base + r as u8;
        let y = y_of(note);
        let row = Rect::from_min_size(pos2(notes.left(), y), vec2(notes.width(), ROW_H));
        match scale {
            Some(s) => {
                let fill = if s.is_root(note) { theme::scale_root() } else if s.contains(note) { theme::scale_row() } else { theme::scale_out() };
                painter.rect_filled(row, 0.0, fill);
                if s.is_root(note) && !note.is_multiple_of(12) {
                    painter.text(pos2(notes.left() - 3.0, y + ROW_H * 0.5), Align2::RIGHT_CENTER, note_name(note), FontId::proportional(8.5), theme::accent());
                }
            }
            None if [1, 3, 6, 8, 10].contains(&(note % 12)) => {
                painter.rect_filled(row, 0.0, Color32::from_black_alpha(60));
            }
            None => {}
        }
        if note.is_multiple_of(12) {
            painter.line_segment([pos2(rect.left(), y + ROW_H), pos2(notes.right(), y + ROW_H)], Stroke::new(1.0_f32, theme::grid_beat()));
            painter.text(pos2(rect.left() + 3.0, y + ROW_H * 0.5), Align2::LEFT_CENTER, note_name(note), FontId::proportional(9.0), theme::text_dim());
        }
    }
    graph.lines(playing_step(track, device, session, time, n));
    // The notes, a tie carrying the one before on, a slide reaching into the next.
    let steps = p.playing().to_vec();
    let mut sounding: Option<u8> = None;
    for (i, step) in steps.iter().enumerate() {
        let (x, end) = span(i);
        let cell_w = end - x;
        sounding = match step.play {
            Play::Note => Some(played(step.note)),
            Play::Tie => sounding,
            Play::Rest => None,
        };
        let Some(note) = sounding.filter(|n| *n >= base && *n <= base + OCTAVES * 12) else { continue };
        let fill = if step.accent { color } else { color.gamma_multiply(0.6) };
        let bar = Rect::from_min_size(pos2(x + 1.0, y_of(note) + 0.5), vec2(cell_w - 2.0, ROW_H - 1.0));
        let bar = if step.play == Play::Tie { bar.with_min_x(x - 1.0) } else { bar };
        painter.rect_filled(bar, 1.0, fill);
        if step.slide
            && let Some(next) = steps.get((i + 1) % n).filter(|s| s.play == Play::Note)
        {
            let to = pos2(x + cell_w + 2.0, y_of(played(next.note)) + ROW_H * 0.5);
            painter.line_segment([pos2(x + cell_w - 2.0, y_of(note) + ROW_H * 0.5), to], Stroke::new(1.5_f32, fill));
        }
    }
    if let Some(pos) = graph.response.hover_pos().filter(|p| notes.contains(*p)) {
        let i = graph.steps.at(pos.x);
        let (a, b) = span(i);
        // With Snap on, the row pointed at gives the nearest note of the scale.
        let note = played((base as f32 + ((notes.bottom() - pos.y) / ROW_H).floor()).clamp(0.0, 127.0) as u8);
        painter.rect_stroke(Rect::from_x_y_ranges(a..=b, y_of(note)..=y_of(note) + ROW_H), 0.0, Stroke::new(1.0_f32, theme::text()), egui::StrokeKind::Inside);
        painter.text(pos2(b + 3.0, y_of(note)), Align2::LEFT_CENTER, note_name(note), FontId::proportional(9.5), theme::text());
        if graph.response.clicked() {
            let step = &mut p.steps[i];
            if step.play == Play::Note && played(step.note) == note {
                step.play = Play::Rest;
            } else {
                step.note = note;
                step.play = Play::Note;
            }
        }
    }
    for edit in graph.lanes(|lane, i| [steps[i].accent, steps[i].slide, steps[i].play == Play::Tie][lane] as i32) {
        let (step, on) = (&mut p.steps[edit.step], edit.value != 0);
        match edit.lane {
            0 => step.accent = on,
            1 => step.slide = on,
            _ => step.play = if on { Play::Tie } else { Play::Note },
        }
    }
    set_pattern(track, device, session, p);
}

/// `scale`: the project's at the playhead.
pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, time: &SongTime, scale: Option<Scale>) {
    table.set_width(WIDTH);
    let color = theme::accent();
    table.heading_with("Sound", |ui| choice(ui, track, device, acid::WAVE, &acid::WAVES, color));
    knobs(table, track, device, session, color, &[(acid::TUNE, "Tune"), (acid::CUTOFF, "Cutoff"), (acid::RESONANCE, "Reso"), (acid::ENV_MOD, "Env Mod"), (acid::DECAY, "Decay"), (acid::ACCENT, "Accent"), (acid::SLIDE, "Slide"), (acid::DRIVE, "Drive"), (acid::VOLUME, "Volume")]);
    let Some(mut p) = pattern(track, device) else { return };
    let seq = theme::clip_loop();
    let snap = value(track, device, acid::SNAP, session.transport.playhead) >= 0.5;
    table.heading_with("Sequencer", |ui| {
        choice(ui, track, device, acid::SEQUENCER, &acid::SEQUENCERS, seq);
        widgets::explain_cell(
            ui,
            match value(track, device, acid::SEQUENCER, session.transport.playhead).round() as usize {
                acid::OFF => "notes play it",
                acid::KEYS => "runs while a key is held, from C3",
                _ => "runs with the song; held keys transpose it from C3",
            },
        );
    });
    knobs(table, track, device, session, seq, &[(acid::RATE, "Rate"), (acid::FEEL, "Feel"), (acid::GATE, "Gate")]);
    table.row("Steps", |ui| {
        step_row::tools(ui, &mut p, seq, session);
        for (label, tip, semitones) in [("Oct −", "Every note an octave down", -12), ("Oct +", "Every note an octave up", 12)] {
            if widgets::segment(ui, false, label).on_hover_text(tip).clicked() {
                p.transpose(semitones);
            }
        }
        let tip = match scale {
            Some(s) if snap => format!("A new line in {}", s.label()),
            _ => "A new line in a minor scale".into(),
        };
        if widgets::segment(ui, false, "Random").on_hover_text(tip).clicked() {
            p.randomize(crate::model::pattern::fresh_seed());
            for step in &mut p.steps {
                step.note = played(step.note, scale, snap);
            }
        }
        if widgets::segment(ui, false, "Clear").on_hover_text("Every step a rest").clicked() {
            p.clear();
        }
    });
    table.row("Scale", |ui| {
        if widgets::segment_in(ui, snap, "Snap", seq).on_hover_text("Every note it plays to the nearest of the project's scale where it plays, and notes drawn here only in it").clicked()
            && let Some(param) = track.param_mut(ParamTarget::Device { device, param: acid::SNAP })
        {
            param.value = if snap { 0.0 } else { 1.0 };
            session.action_label = Some(if snap { "Snap Off" } else { "Snap to Scale" }.into());
        }
        let text = match scale {
            Some(s) => format!("{}, the project's scale at the playhead", s.label()),
            None => "The project has no scale at the playhead".into(),
        };
        widgets::note_cell(ui, text);
    });
    set_pattern(track, device, session, p);
    grid(table, track, device, session, time, p, scale, snap);
    table.explain("Click a cell for a note, again for a rest. Accents are louder with a sharper sweep; a slide glides into the next note; a tie holds the note before on.");
}
