//! The Time device's editor: its input and output scrolling by, and its cycle's map drawn with
//! automation's points, from the moment of the cycle across to the moment of the input it plays.

use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::automation::{Lane, PAD};
use super::axis::TimeAxis;
use super::duck_editor::scope;
use super::synth_editor::{knob, panel};
use super::{theme, widgets};
use crate::model::{Bars, MOD_LENGTHS, Param, Track, Uid, mod_length_beats, mod_length_label, time};
use crate::session::{Session, Snap};

const WIDTH: f32 = 720.0;
const SCOPE_H: f32 = 110.0;
const MAP_H: f32 = 220.0;
const GUTTER: f32 = 74.0;
/// The longest cycle offered: the device keeps two cycles of four bars at 96 BPM.
const LONGEST: usize = 10;

pub fn body(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, bars: &Bars, beats_per_bar: u32) {
    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
    let color = theme::accent();
    panel(ui, WIDTH, |ui| {
        let Some(length) = track.devices.iter().find(|d| d.id == device).and_then(|d| d.cycle.as_ref()).map(|c| c.length) else { return };
        ui.horizontal(|ui| {
            ui.label(RichText::new("CYCLE").strong().size(12.0).color(theme::text()));
            let response = widgets::segment(ui, false, RichText::new(mod_length_label(length, beats_per_bar)).size(10.5)).on_hover_text("How long a cycle is; it repeats from the song's start");
            egui::Popup::menu(&response).id(response.id.with("lengths")).show(|ui| {
                for (i, (label, _, _)) in MOD_LENGTHS.iter().enumerate().take(LONGEST + 1) {
                    let beats = mod_length_beats(i, beats_per_bar);
                    if widgets::menu_choice(ui, (beats - length).abs() < 1e-9, *label).clicked() {
                        if let Some(cycle) = cycle_of(track, device) {
                            cycle.set_length(beats);
                        }
                        session.action_label = Some("Time Length".into());
                        ui.close();
                    }
                }
            });
            ui.add_space(8.0);
            widgets::segments(ui, |ui| {
                for name in time::PRESETS {
                    if widgets::segment(ui, false, RichText::new(name).size(10.5)).on_hover_text(preset_hint(name)).clicked()
                        && let Some(cycle) = cycle_of(track, device)
                    {
                        cycle.points = time::preset(name, cycle.length);
                        session.action_label = Some(format!("Time {name}"));
                    }
                }
            });
        });
        let seen = session.probes_seen.get(&device).copied().unwrap_or(0);
        scope(ui, device, session.probes.get(&device), seen, session.transport.playing, vec2(WIDTH, SCOPE_H), false, false);
        map(ui, track, device, session, bars);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (i, label) in [(time::SMOOTH, "Smooth"), (time::MIX, "Mix")] {
                knob(ui, track, device, i, label, color, session);
            }
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.set_max_width(WIDTH - 170.0);
                let text = "Across: the cycle. Up and down: the moment of the input played then. Rising with the line plays it as it comes, flat holds it, going down plays it backwards. Smooth fades over jumps.";
                ui.add(egui::Label::new(RichText::new(text).size(10.5).color(theme::text_dim())).wrap());
            });
        });
    });
}

fn cycle_of(track: &mut Track, device: Uid) -> Option<&mut crate::model::Cycle> {
    track.devices.iter_mut().find(|d| d.id == device)?.cycle.as_mut()
}

fn preset_hint(name: &str) -> &'static str {
    match name {
        "Reverse" => "Play the cycle before backwards",
        "Half Speed" => "Play the first half of the cycle across all of it",
        "Tape Stop" => "Play on, then slow to a stop through the second half",
        "Stutter" => "Repeat the cycle's first quarter four times",
        "Freeze" => "Hold the cycle's first moment",
        _ => "Play the input as it comes",
    }
}

/// The cycle's map: the cycle across, the moment played up and down, the line that plays the
/// input as it comes, and above it the input not heard yet.
fn map(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, bars: &Bars) {
    let (whole, _) = ui.allocate_exact_size(vec2(WIDTH, MAP_H), Sense::hover());
    let gutter = Rect::from_min_max(whole.min, pos2(whole.left() + GUTTER, whole.bottom()));
    let rect = Rect::from_min_max(pos2(gutter.right(), whole.top()), whole.max);
    let Some(cycle) = cycle_of(track, device) else { return };
    let length = cycle.length;
    let mut axis = TimeAxis::new((rect.width() / length as f32).max(1e-3));
    axis.left = rect.left();
    let y = |value: f32| rect.bottom() - PAD - value * (rect.height() - PAD * 2.0);
    let at = |beat: f64, value: f32| pos2(axis.x(beat), y(value));

    // A grid finer than the cycle, so a short one still takes a shape.
    let snap = match session.snap {
        Snap::Off => Snap::Off,
        Snap::Grid(grid) => Snap::Grid(grid.min(length / 8.0)),
    };
    let painter = ui.painter_at(whole);
    painter.rect_filled(rect, 0.0, theme::lane());
    super::axis::draw_grid(&painter, rect, &axis, bars, snap);
    // Above the rising line is input not heard yet.
    let ahead = vec![at(0.0, 0.5), at(0.0, 1.0), at(length, 1.0)];
    painter.add(Shape::convex_polygon(ahead, Color32::from_black_alpha(70), Stroke::NONE));
    painter.add(Shape::dashed_line(&[at(0.0, 0.5), at(length, 1.0)], Stroke::new(1.0_f32, theme::text_dim().gamma_multiply(0.7)), 5.0, 4.0));
    painter.hline(rect.x_range(), y(0.5), Stroke::new(1.0_f32, theme::grid_sub()));
    painter.text(at(length * 0.04, 0.97), Align2::LEFT_TOP, "not heard yet: holds at now", FontId::proportional(10.0), theme::text_dim().gamma_multiply(0.8));
    painter.rect_filled(gutter, 0.0, theme::panel());
    for (value, label) in [(1.0, "cycle's end"), (0.5, "cycle's start"), (0.0, "cycle before")] {
        let anchor = if value >= 1.0 { Align2::LEFT_TOP } else if value <= 0.0 { Align2::LEFT_BOTTOM } else { Align2::LEFT_CENTER };
        painter.text(pos2(gutter.left() + 6.0, y(value)), anchor, label, FontId::proportional(10.0), theme::text_dim());
    }

    let lane = Lane { span: (0.0, 1.0), bars: None, step: None, beats: (0.0, length), fill: true };
    let position = Param::new("Played", -100.0, 100.0, 0.0, "% of a cycle");
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    let response = super::automation::edit_points(&mut child, rect, ui.id().with(("time_map", device)), &mut cycle.points, &position, &axis, snap, theme::accent(), &lane, true);
    if response.changed() {
        session.action_label = Some("Edit Time".into());
    }

    // Where the song is in the cycle, and the moment it plays: never past now.
    let phase = session.transport.playhead.rem_euclid(length);
    let now = 0.5 + (phase / length) as f32 * 0.5;
    let value = crate::model::automation_value(&cycle.points, phase).unwrap_or(now).min(now);
    let painter = ui.painter_at(rect);
    painter.vline(axis.x(phase), rect.y_range(), Stroke::new(1.0_f32, theme::playhead()));
    painter.circle_filled(at(phase, value), 3.5, theme::playhead());
}
