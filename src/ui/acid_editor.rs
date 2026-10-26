//! The Acid Synth's editor: its sound, then its step sequencer, a grid of notes over three
//! octaves with rows for accents, slides and ties under it.

use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};

use super::synth_editor::{choice, knob, panel, value};
use super::{theme, widgets};
use crate::model::pattern::{Play, note_name};
use crate::model::{Pattern, Track, Uid, acid};
use crate::session::Session;

const WIDTH: f32 = 664.0;
const KEYS_W: f32 = 30.0;
const ROW_H: f32 = 6.5;
const OCTAVES: u8 = 3;
const FLAG_H: f32 = 16.0;

fn pattern(track: &Track, device: Uid) -> Option<Pattern> {
    track.devices.iter().find(|d| d.id == device).and_then(|d| d.pattern)
}

fn set_pattern(track: &mut Track, device: Uid, session: &mut Session, pattern: Pattern) {
    if let Some(d) = track.devices.iter_mut().find(|d| d.id == device)
        && d.pattern != Some(pattern)
    {
        d.pattern = Some(pattern);
        session.action_label = Some("Edit Pattern".into());
    }
}

/// The step playing now, while the song runs the sequencer.
fn playing_step(track: &Track, device: Uid, session: &Session, length: usize) -> Option<usize> {
    let playhead = session.transport.playhead;
    let mode = value(track, device, acid::SEQUENCER, playhead).round() as usize;
    if mode != acid::SONG || !session.transport.playing {
        return None;
    }
    let step = crate::model::note_value(value(track, device, acid::RATE, playhead), value(track, device, acid::FEEL, playhead));
    Some(((playhead / step).floor() as i64).rem_euclid(length as i64) as usize)
}

fn grid(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, mut p: Pattern) {
    let color = theme::accent();
    let n = p.length;
    let rows = OCTAVES as usize * 12 + 1;
    // Three octaves from the C at or below the lowest note.
    let lowest = p.playing().iter().filter(|s| s.play != Play::Rest).map(|s| s.note).min().unwrap_or(Pattern::ROOT);
    let base = (lowest / 12 * 12).min(127 - OCTAVES * 12);
    let height = rows as f32 * ROW_H + FLAG_H * 3.0 + 6.0;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::bg());
    let notes = Rect::from_min_size(rect.min + vec2(KEYS_W, 0.0), vec2(rect.width() - KEYS_W, rows as f32 * ROW_H));
    let cell_w = notes.width() / n as f32;
    let y_of = |note: u8| notes.bottom() - (note.saturating_sub(base) as f32 + 1.0) * ROW_H;
    // Rows: the black keys darker, each C labelled.
    for r in 0..rows {
        let note = base + r as u8;
        let y = y_of(note);
        if [1, 3, 6, 8, 10].contains(&(note % 12)) {
            painter.rect_filled(Rect::from_min_size(pos2(notes.left(), y), vec2(notes.width(), ROW_H)), 0.0, Color32::from_black_alpha(60));
        }
        if note.is_multiple_of(12) {
            painter.line_segment([pos2(rect.left(), y + ROW_H), pos2(notes.right(), y + ROW_H)], Stroke::new(1.0_f32, theme::grid_beat()));
            painter.text(pos2(rect.left() + 3.0, y + ROW_H * 0.5), Align2::LEFT_CENTER, note_name(note), FontId::proportional(9.0), theme::text_dim());
        }
    }
    let flags_top = notes.bottom() + 6.0;
    for (row, name) in ["Accent", "Slide", "Tie"].into_iter().enumerate() {
        let y = flags_top + row as f32 * FLAG_H + FLAG_H * 0.5;
        painter.text(pos2(rect.left() + 3.0, y), Align2::LEFT_CENTER, name, FontId::proportional(9.0), theme::text_dim());
    }
    // Steps: every fourth line stronger, the playing one lit.
    let playing = playing_step(track, device, session, n);
    for i in 0..=n {
        let x = notes.left() + i as f32 * cell_w;
        let stroke = if i % 4 == 0 { theme::grid_beat() } else { theme::grid_sub() };
        painter.line_segment([pos2(x, notes.top()), pos2(x, rect.bottom())], Stroke::new(1.0_f32, stroke));
    }
    if let Some(i) = playing {
        painter.rect_filled(Rect::from_min_size(pos2(notes.left() + i as f32 * cell_w, rect.top()), vec2(cell_w, rect.height())), 0.0, theme::text().gamma_multiply(0.08));
        ui.ctx().request_repaint();
    }
    // The notes, a tie carrying the one before on, a slide reaching into the next.
    let steps = p.playing().to_vec();
    let mut sounding: Option<u8> = None;
    for (i, step) in steps.iter().enumerate() {
        let x = notes.left() + i as f32 * cell_w;
        sounding = match step.play {
            Play::Note => Some(step.note),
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
            let to = pos2(x + cell_w + 2.0, y_of(next.note) + ROW_H * 0.5);
            painter.line_segment([pos2(x + cell_w - 2.0, y_of(note) + ROW_H * 0.5), to], Stroke::new(1.5_f32, fill));
        }
    }
    for (i, step) in steps.iter().enumerate() {
        let x = notes.left() + (i as f32 + 0.5) * cell_w;
        for (row, on) in [step.accent, step.slide, step.play == Play::Tie].into_iter().enumerate() {
            let at = pos2(x, flags_top + row as f32 * FLAG_H + FLAG_H * 0.5);
            if on {
                painter.circle_filled(at, 4.0, color);
            } else {
                painter.circle_stroke(at, 3.5, Stroke::new(1.0_f32, theme::text_dim().gamma_multiply(0.5)));
            }
        }
    }
    let hover = response.hover_pos();
    if let Some(pos) = hover.filter(|p| p.x >= notes.left()) {
        let i = (((pos.x - notes.left()) / cell_w) as usize).min(n - 1);
        if notes.contains(pos) {
            let note = (base as f32 + ((notes.bottom() - pos.y) / ROW_H).floor()).clamp(0.0, 127.0) as u8;
            painter.rect_stroke(Rect::from_min_size(pos2(notes.left() + i as f32 * cell_w, y_of(note)), vec2(cell_w, ROW_H)), 0.0, Stroke::new(1.0_f32, theme::text()), egui::StrokeKind::Inside);
            painter.text(pos2(notes.left() + (i as f32 + 1.0) * cell_w + 3.0, y_of(note)), Align2::LEFT_CENTER, note_name(note), FontId::proportional(9.5), theme::text());
            if response.clicked() {
                let step = &mut p.steps[i];
                if step.play == Play::Note && step.note == note {
                    step.play = Play::Rest;
                } else {
                    step.note = note;
                    step.play = Play::Note;
                }
            }
        } else if pos.y >= flags_top && response.clicked() {
            let step = &mut p.steps[i];
            match ((pos.y - flags_top) / FLAG_H) as usize {
                0 => step.accent = !step.accent,
                1 => step.slide = !step.slide,
                _ => step.play = if step.play == Play::Tie { Play::Note } else { Play::Tie },
            }
        }
    }
    set_pattern(track, device, session, p);
}

pub fn body(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
    let color = theme::accent();
    panel(ui, WIDTH, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("SOUND").strong().size(12.0).color(theme::text()));
            choice(ui, track, device, acid::WAVE, &acid::WAVES, color);
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
            for (i, label) in [(acid::TUNE, "Tune"), (acid::CUTOFF, "Cutoff"), (acid::RESONANCE, "Reso"), (acid::ENV_MOD, "Env Mod"), (acid::DECAY, "Decay"), (acid::ACCENT, "Accent"), (acid::SLIDE, "Slide"), (acid::DRIVE, "Drive"), (acid::VOLUME, "Volume")] {
                knob(ui, track, device, i, label, color, session);
            }
        });
    });
    let Some(mut p) = pattern(track, device) else { return };
    let seq = theme::clip_loop();
    panel(ui, WIDTH, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("SEQUENCER").strong().size(12.0).color(theme::text()));
            choice(ui, track, device, acid::SEQUENCER, &acid::SEQUENCERS, seq);
            ui.label(
                RichText::new(match value(track, device, acid::SEQUENCER, session.transport.playhead).round() as usize {
                    acid::OFF => "notes play it",
                    acid::KEYS => "runs while a key is held, from C3",
                    _ => "runs with the song; held keys transpose it from C3",
                })
                .size(10.0)
                .color(theme::text_dim()),
            );
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
            for (i, label) in [(acid::RATE, "Rate"), (acid::FEEL, "Feel"), (acid::GATE, "Gate")] {
                knob(ui, track, device, i, label, seq, session);
            }
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{} steps", p.length)).size(10.5).color(theme::text_dim()));
                    if widgets::segment(ui, false, "−").on_hover_text("One step fewer").clicked() {
                        p.set_length(p.length - 1);
                    }
                    if widgets::segment(ui, false, "+").on_hover_text("One step more").clicked() {
                        p.set_length(p.length + 1);
                    }
                    for (label, tip, steps) in [("◀", "Move every step one earlier", -1), ("▶", "Move every step one later", 1)] {
                        if widgets::segment(ui, false, label).on_hover_text(tip).clicked() {
                            p.shift(steps);
                        }
                    }
                });
                ui.horizontal(|ui| {
                    for (label, tip, semitones) in [("Oct −", "Every note an octave down", -12), ("Oct +", "Every note an octave up", 12)] {
                        if widgets::segment(ui, false, label).on_hover_text(tip).clicked() {
                            p.transpose(semitones);
                        }
                    }
                    if widgets::segment(ui, false, "Random").on_hover_text("A new line in a minor scale").clicked() {
                        p.randomize(crate::model::pattern::fresh_seed());
                    }
                    if widgets::segment(ui, false, "Clear").on_hover_text("Every step a rest").clicked() {
                        p.clear();
                    }
                });
            });
        });
        set_pattern(track, device, session, p);
        grid(ui, track, device, session, p);
        ui.label(RichText::new("Click a cell for a note, again for a rest. Accents are louder with a sharper sweep; a slide glides into the next note; a tie holds the note before on.").size(10.0).color(theme::text_dim()));
    });
}
