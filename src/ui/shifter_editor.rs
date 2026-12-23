//! The Frequency Shifter's editor: how far each side is moved over a turn of the LFO, where a tone's
//! partials go, and the spectrum before and after.

use eframe::egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};

use super::devices::sidechain_row;
use super::fx_editor::{PLOT_H, SIDE_W, latest, set, wave_phase};
use super::spectrum::{self, frequency_grid, log_x, x_hz};
use super::synth_editor::{choice, knobs, value};
use super::theme;
use super::widgets::{self, Handle, Table, handles};
use crate::model::frequency_shifter as f;
use crate::model::{Sidechain, Track, Uid, beats_to_seconds};
use crate::session::Session;

/// The tone whose partials are drawn, how many of them, and the one to take hold of, in Hz.
const TONE: f32 = 100.0;
const PARTIALS: usize = 24;
const HELD: f32 = 1000.0;
/// What a wave with random turns is drawn from.
const DRAWN: [f64; 2] = [0.7, -0.5];

/// `values`' parameter `index` as its knob says it.
fn said(track: &Track, device: Uid, values: &[f32], index: usize) -> String {
    let param = track.devices.iter().find(|d| d.id == device).and_then(|d| d.params.get(index));
    param.map_or_else(String::new, |p| p.format(p.normalize(values[index])))
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, tempo: f64, keys: &[(Sidechain, String)]) {
    let playhead = session.transport.playhead;
    let (color, right) = (theme::accent(), theme::violet());
    let values: Vec<f32> = (0..=f::MIX).map(|i| value(track, device, i, playhead)).collect();
    let picked = |i: usize| values[i].round() as usize;
    let ring = picked(f::MODE) == f::RING;
    let keyed = ring && picked(f::CARRIER) == f::KEY;
    table.blocks(2, |row| {
        row.block_of(SIDE_W, |table| {
            table.title("Shift", "over a turn of the LFO");
            motion(table, track, device, session, &values, tempo, [color, right]);
        });
        row.block(|table| {
            table.title("Partials", "where a tone's go, from the bottom to the top");
            partials(table, track, device, session, &values, [color, right]);
        });
    });
    table.title("Spectrum", "before, and after in colour");
    let (painter, response) = table.graph("Spectrum", PLOT_H * 0.75, Sense::hover());
    let rect = response.rect;
    frequency_grid(&painter, rect);
    spectrum::paint(table.ui(), &painter, rect, device, session, [color; 3], [rect.right(); 2]);
    if let Some(p) = latest(session, device) {
        let db = |v: f32| 20.0 * v.max(1e-5).log10();
        painter.text(rect.right_top() + vec2(-8.0, 6.0), Align2::RIGHT_TOP, format!("in {:.1} dB  out {:.1} dB", db(p.input), db(p.output)), FontId::monospace(10.0), theme::text_dim());
    }
    let mut picks = |table: &mut Table<'_>, track: &mut Track, heading: &str, index: usize, labels: &[&str], about: &str| {
        table.heading_with(heading, |ui| {
            if choice(ui, track, device, index, labels, color) {
                session.action_label = Some("Frequency Shifter".into());
            }
            widgets::note_cell(ui, about);
        });
    };
    picks(table, track, "Mode", f::MODE, &f::MODES, if ring { "the sound times a carrier: its partials moved both ways by each of the carrier's" } else { "every partial moved by as many Hz, up or down" });
    if ring {
        let about = match picked(f::CARRIER) {
            f::KEY => "the sidechain, or the sound itself without one",
            0 => "one partial: moved up and down at once",
            _ => "its odd partials too, held under what the output holds",
        };
        picks(table, track, "Carrier", f::CARRIER, &f::CARRIERS, about);
    }
    if keyed {
        sidechain_row(table, track, device, keys, |_| {});
    }
    let moved: &[(usize, &str)] = match (ring, keyed) {
        (_, true) => &[(f::KEY_GAIN, "Key Gain"), (f::MIX, "Mix")],
        (true, _) => &[(f::SHIFT, "Carrier"), (f::SPREAD, "Spread"), (f::KEY_TRACK, "Key Track"), (f::MIX, "Mix")],
        _ => &[(f::SHIFT, "Shift"), (f::SPREAD, "Spread"), (f::KEY_TRACK, "Key Track"), (f::OTHER, "Other Way"), (f::MIX, "Mix")],
    };
    knobs(table, track, device, session, color, moved);
    if !keyed {
        table.title("LFO", "moves the shift, each side's its own way round");
        let mut picks = |table: &mut Table<'_>, track: &mut Track, heading: &str, index: usize, labels: &[&str]| {
            table.heading_with(heading, |ui| {
                if choice(ui, track, device, index, labels, color) {
                    session.action_label = Some("Frequency Shifter".into());
                }
            });
        };
        picks(table, track, "Shape", f::LFO_SHAPE, &f::SHAPES);
        picks(table, track, "Sync", f::LFO_SYNC, &["Off", "On"]);
        let mut list = if values[f::LFO_SYNC] >= 0.5 { vec![(f::LFO_DIVISION, "Division"), (f::LFO_FEEL, "Feel")] } else { vec![(f::LFO_RATE, "Rate")] };
        list.extend([(f::LFO_DEPTH, "Depth"), (f::LFO_PHASE, "Phase")]);
        knobs(table, track, device, session, color, &list);
    }
    table.title("Feedback", "what comes out goes in again after the Delay, to be moved once more");
    table.heading_with("Sync", |ui| {
        if choice(ui, track, device, f::SYNC, &["Off", "On"], color) {
            session.action_label = Some("Frequency Shifter".into());
        }
        widgets::note_cell(ui, "the Delay as a note value of the tempo");
    });
    let mut list = vec![(f::FEEDBACK, "Feedback")];
    list.extend(if values[f::SYNC] >= 0.5 { vec![(f::DIVISION, "Division"), (f::FEEL, "Feel")] } else { vec![(f::TIME, "Delay")] });
    list.extend([(f::LOW_CUT, "Low Cut"), (f::HIGH_CUT, "High Cut")]);
    knobs(table, track, device, session, color, &list);
}

/// How far each side is moved over a turn of the LFO, with where it is now as it plays; the LFO's Depth
/// to drag.
fn motion(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, values: &[f32], tempo: f64, colors: [Color32; 2]) {
    let (painter, response) = table.graph("Shift", table.width(), Sense::drag());
    let rect = response.rect;
    let plot = Rect::from_min_max(rect.min + vec2(8.0, 22.0), rect.max - vec2(8.0, 18.0));
    let (shift, spread, depth) = (values[f::SHIFT] as f64, values[f::SPREAD] as f64, values[f::LFO_DEPTH] as f64);
    let wave = f::WAVES[(values[f::LFO_SHAPE].round() as usize).min(f::WAVES.len() - 1)];
    let apart = values[f::LFO_PHASE] as f64 / 360.0;
    let at = |turn: f64| f::sides(shift, spread, depth, [0.0, apart].map(|offset| wave.at((turn + offset).fract(), DRAWN)));
    // The scale holds still while a handle is dragged: it follows how far they go, which the drag changes.
    let far_key = Id::new(("shifter_far", device));
    let natural = ((shift.abs() + spread + depth) * 1.25).max(1.0);
    let far = if response.dragged() { table.ui().data(|d| d.get_temp::<f64>(far_key)).unwrap_or(natural) } else { natural };
    table.ui().data_mut(|d| d.insert_temp(far_key, far));
    let to_x = |turn: f64| plot.left() + turn as f32 * plot.width();
    let to_y = |hz: f64| plot.center().y - (hz / far).clamp(-1.0, 1.0) as f32 * plot.height() * 0.5;
    for turn in [0.25, 0.5, 0.75] {
        painter.line_segment([pos2(to_x(turn), plot.top()), pos2(to_x(turn), plot.bottom())], Stroke::new(1.0_f32, theme::grid_sub()));
    }
    painter.line_segment([pos2(plot.left(), to_y(0.0)), pos2(plot.right(), to_y(0.0))], Stroke::new(1.0_f32, theme::grid_beat()));
    painter.text(pos2(plot.left(), to_y(0.0) - 2.0), Align2::LEFT_BOTTOM, "0 Hz", FontId::proportional(9.0), theme::text_dim());
    // The right's under the left's, wider, so where they are the same both show.
    for (side, stroke) in [(1, Stroke::new(3.2_f32, colors[1].gamma_multiply(0.55))), (0, Stroke::new(1.5_f32, colors[0]))] {
        let line: Vec<Pos2> = (0..=160).map(|i| i as f64 / 160.0).map(|turn| pos2(to_x(turn), to_y(at(turn.min(0.9999))[side]))).collect();
        painter.add(Shape::line(line, stroke));
    }
    let phase = wave_phase(table.ui(), session, device);
    if let Some(p) = latest(session, device) {
        painter.line_segment([pos2(to_x(phase), plot.top()), pos2(to_x(phase), plot.bottom())], Stroke::new(1.0_f32, theme::text().gamma_multiply(0.3)));
        for side in [1, 0] {
            painter.circle_filled(pos2(to_x(phase), to_y(p.swept[side] as f64)), if side == 0 { 3.0 } else { 4.5 }, colors[side]);
        }
    }
    let handle = Handle::new((), "LFO Depth", pos2(to_x(0.25), to_y((shift - spread + depth).clamp(-far, far))), theme::text());
    if let Some((_, pos)) = handles(&painter, &response, &[handle]).dragged() {
        let hz = (plot.center().y - pos.y) as f64 / (plot.height() as f64 * 0.5) * far;
        set(track, device, f::LFO_DEPTH, (hz - shift + spread).clamp(0.0, 2000.0) as f32);
        session.action_label = Some("Frequency Shifter".into());
    }
    painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, said(track, device, values, f::SHIFT), FontId::monospace(10.0), theme::text_dim());
    if depth > 0.0 {
        painter.text(rect.right_top() + vec2(-6.0, 4.0), Align2::RIGHT_TOP, format!("± {}", said(track, device, values, f::LFO_DEPTH)), FontId::monospace(10.0), theme::text_dim());
    }
    let turn = if values[f::LFO_SYNC] >= 0.5 { beats_to_seconds(crate::model::lfo::beats(values[f::LFO_DIVISION].round() as usize, values[f::LFO_FEEL].round() as usize), tempo) } else { 1.0 / values[f::LFO_RATE].max(1e-3) as f64 };
    painter.text(rect.right_bottom() + vec2(-6.0, -3.0), Align2::RIGHT_BOTTOM, format!("{turn:.2} s"), FontId::proportional(9.0), theme::text_dim());
    for (x, side, name) in [(6.0, 0, "left"), (44.0, 1, "right")] {
        let at = rect.left_bottom() + vec2(x + 4.0, -8.0);
        painter.circle_filled(at, 3.0, colors[side]);
        painter.text(at + vec2(7.0, 0.0), Align2::LEFT_CENTER, name, FontId::proportional(9.0), theme::text_dim());
    }
}

/// Where the partials of a tone go: each a line from where it is to where it comes out, on each side,
/// the way it is heard; the one at `HELD` to drag for the Shift.
fn partials(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, values: &[f32], colors: [Color32; 2]) {
    let (painter, response) = table.graph("Partials", SIDE_W, Sense::drag());
    let rect = response.rect;
    frequency_grid(&painter, rect);
    let plot = Rect::from_min_max(rect.min + vec2(0.0, 22.0), rect.max - vec2(0.0, 18.0));
    let ring = values[f::MODE].round() as usize == f::RING;
    let carrier = values[f::CARRIER].round() as usize;
    if ring && carrier == f::KEY {
        widgets::placeholder(&painter, plot, "Each of the sound's partials moved up and down by each of the key's");
        return;
    }
    let sides = latest(session, device).map_or_else(|| f::sides(values[f::SHIFT] as f64, values[f::SPREAD] as f64, 0.0, [0.0; 2]).map(|hz| hz as f32), |p| p.swept);
    // How far, and how loud, each of what a side makes of a partial is moved.
    let ways = |hz: f32| -> Vec<(f32, f32)> {
        if !ring {
            let other = values[f::OTHER] / 100.0;
            return vec![(hz, 1.0), (-hz, other)];
        }
        // A triangle's and a square's partials, the first few.
        let count = if carrier == 0 { 1 } else { 4 };
        (0..count).map(|k| (2 * k + 1) as f32).flat_map(|k| {
            let loud = match carrier {
                0 => 1.0,
                1 => 1.0 / (k * k),
                _ => 1.0 / k,
            };
            [(hz * k, loud), (-hz * k, loud)]
        }).collect()
    };
    for side in [1, 0] {
        let width = if side == 1 && sides[0] == sides[1] { 3.2_f32 } else { 1.3 };
        for (by, loud) in ways(sides[side]) {
            for from in (1..=PARTIALS).map(|k| k as f32 * TONE) {
                let to = from + by;
                let shade = colors[side].gamma_multiply(loud.sqrt() * if side == 1 { 0.45 } else { 0.85 });
                if loud < 0.02 || to.abs() > 20000.0 {
                    continue;
                }
                let line = [pos2(log_x(rect, from), plot.bottom()), pos2(log_x(rect, to.abs().max(20.0)).max(rect.left()), plot.top())];
                // Moved past zero it comes back up.
                if to < 0.0 {
                    painter.extend(Shape::dashed_line(&line, Stroke::new(width, shade.gamma_multiply(0.7)), 3.0, 3.0));
                } else {
                    painter.line_segment(line, Stroke::new(width, shade));
                }
            }
        }
    }
    let shift = values[f::SHIFT];
    let handle = Handle::new((), "Shift", pos2(log_x(rect, (HELD + shift).abs().clamp(20.0, 20000.0)), plot.top()), theme::text());
    if let Some((_, pos)) = handles(&painter, &response, &[handle]).dragged() {
        set(track, device, f::SHIFT, (x_hz(rect, pos.x) - HELD).clamp(-5000.0, 5000.0));
        session.action_label = Some("Frequency Shifter".into());
    }
    painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, format!("1 kHz → {:.0} Hz", (HELD + shift).abs()), FontId::monospace(10.0), theme::text_dim());
}
