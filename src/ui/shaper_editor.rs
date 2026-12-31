use eframe::egui::{Align2, Color32, FontId, Id, Rect, Sense, Shape, Stroke, pos2};

use super::automation::Span;
use super::axis::SongTime;
use super::synth_editor::{combo, knobs, value};
use super::waveform::{self, Column, Tint};
use super::widgets::{Table, on_off};
use super::{theme, widgets};
use crate::model::shaper::{self as s, Part};
use crate::audio::scope::Trace;
use crate::model::{Param, ParamTarget, Track, Uid, automation_value, mod_length_label, mod_lengths};
use crate::session::Session;

const WIDTH: f32 = 720.0;
const MAP_H: f32 = 260.0;
const GUTTER: f32 = 74.0;
/// Sound that gets no further than this is drawn small.
const QUIET: f32 = 0.05;

fn color(part: Part) -> Color32 {
    match part {
        Part::Time | Part::Pan => theme::accent(),
        Part::Drive | Part::Crush => theme::arm(),
        Part::Filter | Part::Width => theme::violet(),
        Part::Volume => theme::solo(),
    }
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, time: &SongTime, beats_per_bar: u32, tempo: f64) {
    table.set_width(WIDTH);
    let id = Id::new(("shaper_part", device));
    let first = Part::ALL.into_iter().find(|p| value(track, device, p.on(), 0.0) >= 0.5).unwrap_or(Part::Volume);
    let mut part = table.ui().data(|d| d.get_temp::<usize>(id)).and_then(|k| Part::ALL.get(k).copied()).unwrap_or(first);
    let lit = Part::ALL.map(|p| value(track, device, p.on(), session.transport.playhead) >= 0.5);
    table.heading_with("Shape", |ui| {
        for (p, on) in Part::ALL.into_iter().zip(lit) {
            let label = if on { format!("• {}", p.label()) } else { p.label().to_string() };
            if widgets::segment_in(ui, p == part, label, color(p)).clicked() {
                part = p;
            }
        }
    });
    table.ui().data_mut(|d| d.insert_temp(id, part as usize));
    let Some(length) = shape_of(track, device, part).map(|c| c.length) else { return };
    table.heading_with(part.label(), |ui| {
        if let Some(p) = track.param_mut(ParamTarget::Device { device, param: part.on() }) {
            let mut on = p.value >= 0.5;
            if on_off(ui, &mut on).changed() {
                p.value = if on { 1.0 } else { 0.0 };
                session.action_label = Some(format!("Shaper {}", part.label()));
            }
        }
        widgets::Dropdown::new(("shaper_length", device))
            .show(ui, mod_length_label(length, beats_per_bar), |ui| {
                let values: Vec<_> = mod_lengths(beats_per_bar).into_iter().filter(|v| v.beats <= (s::LONGEST_BARS * beats_per_bar) as f64).collect();
                let mut beats = length;
                if widgets::division_menu(ui, &mut beats, &values, true) {
                    if let Some(shape) = shape_of(track, device, part) {
                        shape.set_length(beats);
                    }
                    session.action_label = Some("Shape Length".into());
                }
            })
            .on_hover_text("How long the shape is; it repeats from the song's start");
    });
    if part == Part::Filter {
        table.heading_with("Type", |ui| combo(ui, track, device, s::FILTER_KIND));
    }
    table.heading_with("Draw", |ui| {
        for (k, name) in s::QUICK.iter().enumerate() {
            if widgets::segment_in(ui, false, *name, color(part)).clicked()
                && let Some(shape) = shape_of(track, device, part)
            {
                shape.points = s::quick(k, part, shape.length);
                session.action_label = Some("Edit Shape".into());
            }
        }
    });
    map(table, track, device, part, session, time, tempo);
    let mut list = part.knobs().to_vec();
    list.extend([(s::SMOOTH, "Smooth"), (s::MIX, "Mix")]);
    knobs(table, track, device, session, color(part), &list);
    table.explain("Each part has a shape of its own that repeats with the song, and those that are on play one after another: Time, Drive, Crush, Filter, Volume, Pan, Width. Smooth is how long a jump in a shape takes, before it jumps there: what starts at a jump keeps its attack.");
}

fn shape_of(track: &mut Track, device: Uid, part: Part) -> Option<&mut crate::model::Cycle> {
    track.devices.iter_mut().find(|d| d.id == device)?.shapes.get_mut(part as usize)
}

fn said(track: &Track, device: Uid, part: Part, playhead: f64) -> [String; 3] {
    let set = |index: usize| value(track, device, index, playhead);
    let hz = |hz: f32| if hz >= 1000.0 { format!("{:.1} kHz", hz / 1000.0) } else { format!("{hz:.0} Hz") };
    match part {
        Part::Time => ["now".into(), "a shape back".into(), "two back".into()],
        Part::Drive => [format!("{:.0} dB", set(s::DRIVE)), String::new(), "clean".into()],
        Part::Crush => [format!("{:.0} bit", set(s::CRUSH_BITS)), String::new(), "clean".into()],
        Part::Filter => [hz(set(s::FILTER_HIGH)), hz((set(s::FILTER_LOW) * set(s::FILTER_HIGH)).sqrt()), hz(set(s::FILTER_LOW))],
        Part::Volume => ["full".into(), String::new(), format!("{:.0}%", 100.0 - set(s::VOLUME))],
        Part::Pan => ["right".into(), "middle".into(), "left".into()],
        Part::Width => ["wide".into(), "as it is".into(), "mono".into()],
    }
}

fn map(table: &mut Table<'_>, track: &mut Track, device: Uid, part: Part, session: &mut Session, time: &SongTime, tempo: f64) {
    let playhead = session.transport.playhead;
    let on = value(track, device, part.on(), playhead) >= 0.5;
    let labels = said(track, device, part, playhead);
    let (painter, graph) = table.graph("Shape", MAP_H, Sense::hover());
    let (ui, whole) = (table.ui(), graph.rect);
    let gutter = Rect::from_min_max(whole.min, pos2(whole.left() + GUTTER, whole.bottom()));
    let rect = Rect::from_min_max(pos2(gutter.right(), whole.top()), whole.max);
    let Some(shape) = shape_of(track, device, part) else { return };
    let length = shape.length;
    let span = Span::new(rect, length, length / 8.0, session.grid, Some(&time.swing));
    let y = |value: f32| span.at(0.0, value).y;
    painter.rect_filled(rect, 0.0, theme::lane());
    super::axis::draw_grid(&painter, rect, &span.axis, &time.bars, span.snap);
    for k in 1..8 {
        painter.hline(rect.x_range(), y(k as f32 / 8.0).round() + 0.5, Stroke::new(1.0_f32, if k == 4 { theme::grid_beat() } else { theme::grid_sub() }));
    }
    let rate = session.tap_rate as f64;
    if let Some(tap) = session.taps.get_mut(&device) {
        tap.round.show(length, crate::model::beats_to_seconds(length, tempo), rate);
        if let Some([input, output]) = tap.round.sides() {
            // Both as large as fits.
            let level = 0.96 / input.peak().max(output.peak()).max(QUIET);
            let wave = |trace: &Trace, color: Color32| {
                waveform::trace(&painter, rect, Tint::Flat(color), |across| {
                    let share = |x: f32| span.axis.written(x) / length;
                    (0..across.count).map(|k| Column::of(trace.columns([share(across.x(k)), share(across.x(k + 1))], 1)[0].map(|v| v * level))).collect()
                });
            };
            wave(input, theme::text_dim().gamma_multiply(0.35));
            wave(output, theme::solo().gamma_multiply(0.45));
        }
    }
    let rests_at = part.rests_at();
    painter.add(Shape::dashed_line(&[span.at(0.0, rests_at), span.at(length, rests_at)], Stroke::new(1.0_f32, theme::text_dim().gamma_multiply(0.7)), 5.0, 4.0));
    painter.rect_filled(gutter, 0.0, theme::panel());
    for (value, label, anchor) in [(1.0, &labels[0], Align2::LEFT_TOP), (0.5, &labels[1], Align2::LEFT_CENTER), (0.0, &labels[2], Align2::LEFT_BOTTOM)] {
        painter.text(pos2(gutter.left() + 6.0, y(value)), anchor, label, FontId::proportional(10.0), theme::text_dim());
    }
    let ink = if on { color(part) } else { theme::text_dim() };
    let param = Param::new(part.label(), 0.0, 100.0, 100.0, "%");
    if span.edit(ui, &painter, Id::new(("shaper_map", device, part as usize)), &mut shape.points, &param, ink, None, Some(1.0 / 16.0)).changed() {
        session.action_label = Some("Edit Shape".into());
    }
    let phase = time.swing.written(playhead).rem_euclid(length);
    let value = automation_value(&shape.points, phase).unwrap_or(rests_at);
    span.mark(&painter.with_clip_rect(rect.intersect(painter.clip_rect())), phase, value);
    if session.hearing(device) {
        ui.ctx().request_repaint();
    }
}
