//! The Beat Repeat's editor: the bar (or the bars its interval takes) the song is in, above with what
//! comes in and the pieces caught of it, below with what goes out and each repeat as loud, as long and
//! as far on as it is played. What chance has it catch is known before, so it is drawn before.

use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};

use super::axis::{SongTime, TimeAxis};
use super::spectrum::log_x;
use super::synth_editor::{choice, combo, knob, value};
use super::widgets::{Handle, Table, handles, note_cell, on_off};
use super::{theme, waveform};
use crate::audio::Probe;
use crate::audio::filter::response;
use crate::model::beat_repeat::{self as b, Settings};
use crate::model::division::Feel;
use crate::model::{ParamTarget, Track, Uid};
use crate::session::{Session, Snap};

const WIDTH: f32 = 720.0;
/// How tall the sound coming in is drawn, and what goes out.
const IN_H: f32 = 64.0;
const OUT_H: f32 = 132.0;
/// Narrower than this a repeat says nothing in words.
const WORDS: f32 = 26.0;

/// What came in and went out where in the bars shown, a column a pixel: what was heard there last.
#[derive(Clone, Default)]
struct Heard {
    /// The bars it is of, how many probes of the device it has taken in, and the column the last
    /// was in.
    span: (f64, f64),
    seen: u64,
    column: usize,
    levels: Vec<[f32; 2]>,
}

impl Heard {
    /// Takes in the newest of `history`, `seen` probes of which there were so far, for `columns`
    /// columns over `span`.
    fn take(&mut self, history: &std::collections::VecDeque<Probe>, seen: u64, span: (f64, f64), columns: usize) {
        if self.span != span || self.levels.len() != columns {
            *self = Self { span, seen: seen.saturating_sub(history.len() as u64), column: usize::MAX, levels: vec![[0.0; 2]; columns] };
        }
        let new = (seen.saturating_sub(self.seen) as usize).min(history.len());
        for p in history.range(history.len() - new..) {
            let along = (p.beat - span.0) / (span.1 - span.0);
            if !(0.0..1.0).contains(&along) {
                continue;
            }
            let column = ((along * columns as f64) as usize).min(columns - 1);
            if column != self.column {
                // The columns a probe skips are its own too.
                let from = if self.column < column && column - self.column < 4 { self.column + 1 } else { column };
                self.levels[from..=column].fill([0.0; 2]);
                self.levels[from..column].fill([p.input, p.output]);
                self.column = column;
            }
            let level = &mut self.levels[column];
            *level = [level[0].max(p.input), level[1].max(p.output)];
        }
        self.seen = seen;
    }
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, time: &SongTime) {
    table.set_width(WIDTH);
    let (when, cut, each, out) = (theme::accent(), theme::clip_loop(), theme::violet(), theme::solo());
    table.title("Bar", "drag the first dot for where it catches, the second for how long that is repeated");
    let doing = bar(table, track, device, session, time);
    table.blocks(2, |blocks| {
        blocks.block(|table| {
            table.heading_with("Mode", |ui| choice(ui, track, device, b::MODE, &b::MODES, out));
        });
        blocks.block(|table| {
            table.heading_with("Hold", |ui| {
                if let Some(p) = track.param_mut(ParamTarget::Device { device, param: b::HOLD }) {
                    let mut on = p.value >= 0.5;
                    if on_off(ui, &mut on).changed() {
                        p.value = if on { 1.0 } else { 0.0 };
                    }
                }
                note_cell(ui, doing.unwrap_or_default());
            });
        });
    });
    table.heading_with("Grid", |ui| {
        let grids = b::grids();
        choice(ui, track, device, b::GRID, &grids.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), cut);
        choice(ui, track, device, b::FEEL, &Feel::ALL.map(|f| f.label()), cut);
        choice(ui, track, device, b::RAMP, &b::RAMPS, cut);
    });
    let mut knobs = |table: &mut Table<'_>, track: &mut Track, color: Color32, list: &[(usize, &str)]| {
        // Four to each, so all of them stand on one grid; a cell more is the filter's picture.
        table.grid(4, |ui, k| match list.get(k) {
            Some((index, name)) => knob(ui, track, device, *index, name, color, session),
            None => passed(ui, track, device, color),
        });
    };
    table.blocks(2, |blocks| {
        blocks.block(|table| {
            table.heading_with("Every", |ui| choice(ui, track, device, b::INTERVAL, &b::INTERVALS, when));
            knobs(table, track, when, &[(b::OFFSET, "Offset"), (b::LENGTH, "Length"), (b::CHANCE, "Chance"), (b::SEED, "Seed")]);
        });
        blocks.block(|table| {
            table.heading("Pieces");
            knobs(table, track, cut, &[(b::VARIATION, "Variation"), (b::ACCELERATE, "Accelerate"), (b::GATE, "Gate"), (b::SMOOTH, "Smooth")]);
        });
    });
    table.blocks(2, |blocks| {
        blocks.block(|table| {
            table.heading("Repeats");
            knobs(table, track, each, &[(b::DECAY, "Decay"), (b::PITCH, "Pitch"), (b::REVERSE, "Reverse"), (b::MIX, "Mix")]);
        });
        blocks.block(|table| {
            table.heading_with("Filter", |ui| combo(ui, track, device, b::FILTER));
            knobs(table, track, out, &[(b::CUTOFF, "Cutoff"), (b::RESONANCE, "Resonance"), (b::CUTOFF_STEP, "Step")]);
        });
    });
    table.note("Hold catches from the grid's line just gone and repeats that until it is off: draw it, or have a modulator switch it. Decay, Pitch and Step are from each repeat to the next. Accelerate halves the pieces that many times over the Length (below 0 it doubles them). Chance, Variation and Reverse fall the same way at each place in the song; Seed throws their dice again.");
}

/// What the filter passes of the first repeats, each fainter, from 20 Hz to 20 kHz.
fn passed(ui: &mut Ui, track: &Track, device: Uid, color: Color32) {
    const RANGE: [f64; 2] = [-36.0, 18.0];
    const RATE: f64 = 48000.0;
    let rect = ui.max_rect();
    let painter = ui.painter().with_clip_rect(rect);
    let set = |i: usize| value(track, device, i, 0.0) as f64;
    let y = |db: f64| rect.bottom() - ((db - RANGE[0]) / (RANGE[1] - RANGE[0])) as f32 * rect.height();
    painter.hline(rect.x_range(), y(0.0).round() + 0.5, Stroke::new(1.0_f32, theme::grid_sub()));
    let Some(kind) = (set(b::FILTER).round() as usize).checked_sub(1) else { return };
    let freqs: Vec<f32> = (0..=96).map(|k| 20.0 * 1000f32.powf(k as f32 / 96.0)).collect();
    for k in (1..=4).rev() {
        let cutoff = (set(b::CUTOFF) * (set(b::CUTOFF_STEP) * k as f64 / 12.0).exp2()).clamp(20.0, 20000.0);
        let passes = response(kind, cutoff, set(b::RESONANCE) / 100.0, RATE, &freqs);
        let points = freqs.iter().zip(passes).map(|(hz, by)| pos2(log_x(rect, *hz), y(20.0 * by.norm().max(1e-6).log10()))).collect();
        painter.add(Shape::line(points, Stroke::new(1.5_f32, color.gamma_multiply(1.0 / k as f32))));
    }
}

/// The bars its interval takes around the playhead, what it catches there and what becomes of it.
/// Says what it is doing now.
fn bar(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, time: &SongTime) -> Option<String> {
    let playhead = session.transport.playhead;
    let set = Settings::read(&(0..=b::MIX).map(|i| value(track, device, i, playhead)).collect::<Vec<_>>());
    let now = time.swing.written(playhead);
    let (painter, graph) = table.graph("Repeats", IN_H + OUT_H, Sense::click_and_drag());
    let (ui, rect) = (table.ui(), graph.rect);
    let (_, start, long) = time.bars.bar_at(now);
    let interval = set.interval_at(&time.bars, now);
    let span = if interval.1 - interval.0 > long + 1e-6 { interval } else { (start, start + long) };
    let mut axis = TimeAxis::at(rect.left(), span.0, (rect.width() / (span.1 - span.0) as f32).max(1e-3));
    axis.swing(time.swing.clone());
    let (above, below) = (Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + IN_H)), Rect::from_min_max(pos2(rect.left(), rect.top() + IN_H), rect.max));
    painter.rect_filled(below, 0.0, theme::lane());
    super::axis::draw_grid(&painter, rect, &axis, &time.bars, Snap::Grid(set.grid));
    painter.hline(rect.x_range(), above.bottom().round() + 0.5, Stroke::new(1.0_f32, theme::separator()));

    // What it repeats now, a hold too, where the sound says so; then all it is going to catch.
    let live = session.probes.get(&device).and_then(|h| h.back().copied()).filter(|_| session.hearing(device) && session.transport.playing);
    let holding = live.filter(|_| set.hold).and_then(|p| p.caught);
    let mut lines = Vec::new();
    let mut from = set.going_on(&time.bars, span.0).unwrap_or(span.0);
    while lines.len() < 256 {
        let line = set.line_from(&time.bars, from);
        if line >= span.1 - 1e-6 {
            break;
        }
        lines.push((line, set.fires(line)));
        from = line + 1e-4;
    }
    let mut current = None;
    for (i, (line, fires)) in lines.iter().enumerate() {
        if holding.is_some_and(|h| *line >= h - 1e-6) {
            break;
        }
        if !fires {
            // The dice fell otherwise.
            let first = set.first(*line);
            let place = Rect::from_x_y_ranges(axis.x_written(*line)..=axis.x_written(line + first.length), above.shrink(4.0).y_range());
            painter.extend(Shape::dashed_line(&[place.left_top(), place.right_top(), place.right_bottom(), place.left_bottom(), place.left_top()], Stroke::new(1.0_f32, theme::text_dim().gamma_multiply(0.6)), 3.0, 3.0));
            continue;
        }
        let next = lines[i + 1..].iter().find(|l| l.1).map_or(f64::INFINITY, |l| l.0).min(holding.unwrap_or(f64::INFINITY));
        current = repeat(&painter, (above, below), &axis, &set, *line, set.length.min(next - line), live.map(|_| now)).or(current);
    }
    if let Some(start) = holding {
        current = repeat(&painter, (above, below), &axis, &set, start, span.1 - start, Some(now)).or(current);
    }

    // The sound that came in and went out, over them.
    if let Some(history) = session.probes.get(&device) {
        let id = ui.id().with(("beat_repeat_heard", device));
        let mut heard: Arc<Heard> = ui.data(|d| d.get_temp(id)).unwrap_or_default();
        let columns = waveform::columns_for(&painter, rect);
        // By where it is heard, as the bar is laid out.
        Arc::make_mut(&mut heard).take(history, session.probes_seen.get(&device).copied().unwrap_or(0), span, columns);
        ui.data_mut(|d| d.insert_temp(id, heard.clone()));
        let top = heard.levels.iter().flatten().fold(0.05f32, |m, v| m.max(*v));
        let side = |k: usize| {
            (0..columns)
                .map(|c| {
                    let along = axis.written(rect.left() + (c as f32 + 0.5) / columns as f32 * rect.width());
                    let at = (along - span.0) / (span.1 - span.0) * columns as f64;
                    let v = heard.levels[(at.max(0.0) as usize).min(columns - 1)][k] / top * 0.92;
                    [-v, v]
                })
                .collect::<Vec<_>>()
        };
        waveform::paint(&painter, above, side(0), theme::text_dim().gamma_multiply(0.8));
        waveform::paint(&painter, below, side(1), theme::solo().gamma_multiply(0.75));
    }
    let small = FontId::proportional(9.0);
    painter.text(above.left_top() + vec2(5.0, 3.0), Align2::LEFT_TOP, "IN", small.clone(), theme::text_dim());
    painter.text(below.left_bottom() + vec2(5.0, -3.0), Align2::LEFT_BOTTOM, "OUT", small, theme::text_dim());
    painter.vline(axis.x_written(now), rect.y_range(), Stroke::new(1.0_f32, theme::playhead()));
    if session.hearing(device) {
        ui.ctx().request_repaint();
    }

    // Where it catches first in what is shown, and until when that is repeated.
    let Some((line, _)) = lines.iter().find(|l| l.0 >= span.0 - 1e-6) else { return current };
    let ends = axis.x_written(line + set.length).min(rect.right() - 7.0);
    let dots = [Handle::new(b::LENGTH, "Length", pos2(ends, above.bottom()), theme::clip_loop()), Handle::new(b::OFFSET, "Offset", pos2(axis.x_written(*line).max(rect.left() + 7.0), above.bottom()), theme::accent())];
    if let Some((index, to)) = handles(&painter, &graph, &dots).dragged() {
        let to = axis.written(to.x.clamp(rect.left(), rect.right()));
        let steps = if index == b::OFFSET {
            let (from, until) = set.interval_at(&time.bars, *line);
            ((to - from) / b::SIXTEENTH).round().clamp(0.0, ((until - from) / b::SIXTEENTH - 1.0).max(0.0))
        } else {
            ((to - line) / b::SIXTEENTH).round().max(1.0)
        };
        if let Some(p) = track.param_mut(ParamTarget::Device { device, param: index }) {
            p.value = p.normalize(steps as f32);
        }
        session.action_label = Some(if index == b::OFFSET { "Offset" } else { "Length" }.into());
    }
    current
}

/// Draws the repeat caught at `start` that goes on for `length`: what it caught above, in `lanes`, and
/// each time it is played again below. Says what it is at, with `now` in it.
fn repeat(painter: &egui::Painter, (above, below): (Rect, Rect), axis: &TimeAxis, set: &Settings, start: f64, length: f64, now: Option<f64>) -> Option<String> {
    let pieces = set.pieces(start, length);
    let across = |from: f64, to: f64, y: egui::Rangef| Rect::from_x_y_ranges(axis.x_written(start + from)..=axis.x_written(start + to), y);
    let mut at = None;
    for p in &pieces {
        let going = now.is_some_and(|now| (start + p.from..start + p.end()).contains(&now));
        if p.index == 0 {
            let place = across(p.from, p.end(), above.shrink(2.0).y_range());
            painter.rect_filled(place, 0.0, theme::accent().gamma_multiply(if going { 0.45 } else { 0.25 }));
            painter.rect_stroke(place, 0.0, Stroke::new(1.0_f32, theme::accent()), StrokeKind::Inside);
            at = if going { Some("catching".to_string()) } else { at };
            continue;
        }
        let color = if p.backwards { theme::violet() } else { theme::accent() };
        // As tall as it is loud, over 48 dB, and as long as its gate leaves it.
        let tall = ((48.0 + p.level) / 48.0).clamp(0.04, 1.0) as f32;
        let whole = across(p.from, p.end(), below.y_range());
        let place = Rect::from_center_size(whole.center(), vec2(whole.width(), (below.height() - 8.0) * tall)).with_max_x(whole.left() + (whole.width() * set.gate as f32).max(2.0));
        painter.rect_filled(place.shrink2(vec2(0.5, 0.0)), 0.0, color.gamma_multiply(if going { 0.5 } else { 0.22 }));
        painter.vline(place.left() + 0.5, place.y_range(), Stroke::new(1.0_f32, color));
        if whole.width() >= WORDS {
            // Which way it goes, and how much higher or lower than it was caught.
            let mark = if p.backwards { "◀" } else { "▶" };
            let text = if p.semitones == 0.0 { mark.to_string() } else { format!("{mark} {:+.0}", p.semitones) };
            painter.text(pos2(place.left() + 4.0, below.top() + 16.0), Align2::LEFT_TOP, text, FontId::proportional(8.5), color);
        }
        at = if going { Some(format!("repeat {}", p.index)) } else { at };
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_heard_is_kept_by_where_in_the_bar_until_it_comes_round() {
        let probe = |beat: f64, input: f32| Probe { beat, input, output: input * 0.5, ..Default::default() };
        let mut heard = Heard::default();
        let mut history: std::collections::VecDeque<Probe> = (0..400).map(|k| probe(4.0 + k as f64 / 100.0, 0.8)).collect();
        heard.take(&history, 400, (4.0, 8.0), 100);
        assert!(heard.levels.iter().all(|l| *l == [0.8, 0.4]), "a bar of it");
        // The loop comes round, quieter: the first quarter is the new one's, the rest still the last's.
        history.extend((0..100).map(|k| probe(4.0 + k as f64 / 100.0, 0.2)));
        heard.take(&history, 500, (4.0, 8.0), 100);
        assert!(heard.levels[..25].iter().all(|l| l[0] == 0.2) && heard.levels[25..].iter().all(|l| l[0] == 0.8));
        heard.take(&history, 500, (8.0, 12.0), 100);
        assert!(heard.levels.iter().all(|l| *l == [0.0; 2]), "another bar has nothing yet");
    }
}
