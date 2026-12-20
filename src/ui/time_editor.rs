//! The Time device's editor: its input and output scrolling by, and its cycle's map drawn with
//! automation's points, the cycle across and how far back the input played then is up and down.

use eframe::egui::{self, Align2, FontId, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::automation::{Lane, PAD};
use super::axis::{SongTime, TimeAxis};
use super::duck_editor::scope;
use super::synth_editor::knob;
use super::{theme, widgets};
use crate::model::{Param, Track, Uid, automation_value, mod_length_label, mod_lengths, time};
use crate::session::{Session, Snap};

const WIDTH: f32 = 720.0;
const SCOPE_H: f32 = 110.0;
const MAP_H: f32 = 220.0;
const GUTTER: f32 = 74.0;
/// The longest cycle offered, in bars: the device keeps two cycles of four bars at 96 BPM.
const LONGEST_BARS: u32 = 4;
/// The map's steps up and down: an eighth of a cycle back each, sixteen down to its bottom.
const STEP: f32 = 1.0 / (time::REACH as f32 * 8.0);

pub fn body(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, time: &SongTime, beats_per_bar: u32) {
    let color = theme::accent();
    let Some(length) = track.devices.iter().find(|d| d.id == device).and_then(|d| d.cycle.as_ref()).map(|c| c.length) else { return };
    widgets::block(ui, WIDTH, |table| {
        table.heading_with("Cycle", |ui| {
            widgets::Dropdown::new(("time_length", device))
                .show(ui, mod_length_label(length, beats_per_bar), |ui| {
                    let values: Vec<_> = mod_lengths(beats_per_bar).into_iter().filter(|v| v.beats <= (LONGEST_BARS * beats_per_bar) as f64).collect();
                    let mut beats = length;
                    if widgets::division_menu(ui, &mut beats, &values, true) {
                        if let Some(cycle) = cycle_of(track, device) {
                            cycle.set_length(beats);
                        }
                        session.action_label = Some("Time Length".into());
                    }
                })
                .on_hover_text("How long a cycle is; it repeats from the song's start");
        });
        let seen = session.probes_seen.get(&device).copied().unwrap_or(0);
        table.area(|ui| scope(ui, device, session.probes.get(&device), seen, session.hearing(device), vec2(WIDTH, SCOPE_H), false, false));
        table.area(|ui| map(ui, track, device, session, time));
        let knobs = [(time::SMOOTH, "Smooth"), (time::MIX, "Mix")];
        table.grid(knobs.len(), |ui, k| knob(ui, track, device, knobs[k].0, knobs[k].1, color, session));
        table.note("Across: the cycle. Up and down: how far back the input played then is, each step an eighth of a cycle. Along the top it plays as it comes, sloping down it slows (a cycle down over the cycle holds it, two plays it backwards), rising it catches up. Smooth fades over jumps.");
    });
}

fn cycle_of(track: &mut Track, device: Uid) -> Option<&mut crate::model::Cycle> {
    track.devices.iter_mut().find(|d| d.id == device)?.cycle.as_mut()
}

/// The cycle's map: the cycle across, how far back the input played then is up and down (now along
/// the top, a cycle back half way down), on a grid of eighths of a cycle the points move in.
fn map(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, time: &SongTime) {
    let (whole, _) = ui.allocate_exact_size(vec2(WIDTH, MAP_H), Sense::hover());
    let gutter = Rect::from_min_max(whole.min, pos2(whole.left() + GUTTER, whole.bottom()));
    let rect = Rect::from_min_max(pos2(gutter.right(), whole.top()), whole.max);
    let Some(cycle) = cycle_of(track, device) else { return };
    let length = cycle.length;
    let mut axis = TimeAxis::at(rect.left(), 0.0, (rect.width() / length as f32).max(1e-3));
    // The cycle repeats from the song's start, its points written on the song's grid.
    axis.swing(time.swing.clone());
    let y = |value: f32| rect.bottom() - PAD - value * (rect.height() - PAD * 2.0);
    let at = |beat: f64, value: f32| pos2(axis.x_written(beat), y(value));

    // A grid finer than the cycle, so a short one still takes a shape.
    let snap = match session.grid.snap(axis.px_per_beat) {
        Snap::Off => Snap::Off,
        Snap::Grid(grid) => Snap::Grid(grid.min(length / 8.0)),
    };
    let painter = ui.painter_at(whole);
    painter.rect_filled(rect, 0.0, theme::lane());
    super::axis::draw_grid(&painter, rect, &axis, &time.bars, snap);
    // A line at each step down, whole cycles back standing out, halves a little.
    let steps = (1.0 / STEP).round() as usize;
    for k in 1..=steps {
        let color = if k % 8 == 0 {
            theme::grid_beat()
        } else if k % 4 == 0 {
            theme::grid_sub().lerp_to_gamma(theme::grid_beat(), 0.5)
        } else {
            theme::grid_sub()
        };
        painter.hline(rect.x_range(), y(1.0 - k as f32 * STEP).round() + 0.5, Stroke::new(1.0_f32, color));
    }
    // Along the top the input plays as it comes.
    painter.add(Shape::dashed_line(&[at(0.0, 1.0), at(length, 1.0)], Stroke::new(1.0_f32, theme::text_dim().gamma_multiply(0.7)), 5.0, 4.0));
    painter.rect_filled(gutter, 0.0, theme::panel());
    for (value, label) in [(1.0, "now"), (0.75, "half a cycle back"), (0.5, "a cycle back"), (0.0, "two cycles back")] {
        let anchor = if value >= 1.0 { Align2::LEFT_TOP } else if value <= 0.0 { Align2::LEFT_BOTTOM } else { Align2::LEFT_CENTER };
        painter.text(pos2(gutter.left() + 6.0, y(value)), anchor, label, FontId::proportional(10.0), theme::text_dim());
    }

    let lane = Lane { span: (0.0, 1.0), bars: None, step: Some(STEP), beats: (0.0, length), fill: true, adds: true };
    let position = Param::new("Heard", -(time::REACH as f32) * 100.0, 0.0, 0.0, "% of a cycle");
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    let response = super::automation::edit_points(&mut child, rect, ui.id().with(("time_map", device)), &mut cycle.points, &position, &axis, snap, theme::accent(), &lane, true);
    if response.changed() {
        session.action_label = Some("Edit Time".into());
    }

    // Where the song is in the cycle, as written (it plays on the grid), and how far back it plays.
    let phase = time.swing.written(session.transport.playhead).rem_euclid(length);
    let value = automation_value(&cycle.points, phase).unwrap_or(1.0);
    let painter = ui.painter_at(rect);
    painter.vline(axis.x_written(phase), rect.y_range(), Stroke::new(1.0_f32, theme::playhead()));
    painter.circle_filled(at(phase, value), 3.5, theme::playhead());
}
