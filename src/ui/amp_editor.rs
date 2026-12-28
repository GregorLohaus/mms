//! The Amp's editor: its knobs in a row as on the amplifier, what the amplifier and the cabinet do to
//! each frequency, and the microphone in front of the loudspeaker, to be moved about.

use eframe::egui::{Align2, FontId, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};

use super::duck_editor::{Lane, legend, scope_over};
use super::fx_editor::{PLOT_H, SCOPE_H, SIDE_W, latest, load_impulse, makeup_row, set};
use super::response::Response;
use super::spectrum;
use super::synth_editor::{choice, knobs, load_row, sample_picture, value};
use super::theme;
use super::widgets::{self, Handle, Table, handles};
use crate::audio::convolve::{Prompt, Response as _};
use crate::media_cache::MediaCache;
use crate::model::{Track, Uid, amp as a};
use crate::session::Session;

/// How far the response reaches, in dB.
const RANGE: [f32; 2] = [-30.0, 18.0];
/// How hard the tubes are driven, below what comes in and goes out: over the line they bend it.
const DRIVE: Lane<'static> = Lane { name: "DRIVE", height: 30.0, range: [-2.0 * crate::audio::amp::DRIVEN_DB, 0.0], marks: &[] };

/// Where on the picture the microphone is, and back: from the cone's middle up to its edge, and further
/// off to the right, the first centimetres the widest.
struct Bench {
    /// The cone's middle, and how far up its edge is.
    middle: Pos2,
    cone: f32,
    /// How wide the picture is from the cone to as far as the microphone gets.
    reach: f32,
}

/// How long the microphone is drawn, to where it is turned by.
const BODY: f32 = 40.0;

impl Bench {
    fn new(rect: Rect) -> Self {
        Self { middle: pos2(rect.left() + 62.0, rect.bottom() - 34.0), cone: rect.height() - 72.0, reach: rect.width() - 62.0 - 58.0 }
    }

    fn head(&self, position: f32, distance: f32) -> Pos2 {
        self.middle + vec2(6.0 + (distance / a::MOST_DISTANCE as f32).sqrt() * self.reach, -position / 100.0 * self.cone)
    }

    fn tail(&self, head: Pos2, angle: f32) -> Pos2 {
        let (sin, cos) = angle.to_radians().sin_cos();
        head + vec2(cos, sin) * BODY
    }

    /// The Position and the Distance of a head at `pos`.
    fn dropped(&self, pos: Pos2) -> [f32; 2] {
        let across = ((pos.x - self.middle.x - 6.0) / self.reach).clamp(0.0, 1.0);
        [((self.middle.y - pos.y) / self.cone).clamp(0.0, 1.0) * 100.0, across * across * a::MOST_DISTANCE as f32]
    }
}

/// The loudspeaker cut through its middle, and the microphone where it is: dragged by its head it is
/// moved, by its foot turned.
fn microphone(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, params: &[f32]) {
    let color = theme::violet();
    let (painter, graph) = table.graph("Microphone", PLOT_H, Sense::drag());
    let rect = graph.rect;
    let bench = Bench::new(rect);
    let heard = if params[a::CABINET] >= 0.5 { 1.0 } else { 0.35 };
    let loud = latest(session, device).map_or(0.0, |p| p.output.clamp(0.0, 1.0).sqrt());
    // The cone comes forward as it plays.
    let (middle, edge) = (bench.middle + vec2(loud * 5.0, 0.0), bench.middle - vec2(0.0, bench.cone));
    let line = Stroke::new(1.6_f32, theme::text_dim().gamma_multiply(heard));
    let front = pos2(edge.x + 4.0, edge.y);
    let sunk = middle - vec2(26.0, 0.0);
    painter.add(Shape::line(vec![front, sunk - vec2(0.0, 16.0)], Stroke::new(2.2_f32, theme::text().gamma_multiply(heard * 0.8))));
    // The cap over its middle, and what drives it.
    let cap = (0..=12).map(|i| i as f32 / 12.0).map(|t| sunk + vec2(10.0 * (1.0 - t * t).sqrt(), -16.0 * t)).collect();
    painter.add(Shape::line(cap, line));
    let magnet = Rect::from_min_max(pos2(rect.left() + 8.0, sunk.y - 22.0), pos2(sunk.x - 4.0, bench.middle.y));
    painter.rect_filled(magnet, 0.0, theme::text_dim().gamma_multiply(0.25 * heard));
    painter.line_segment([pos2(rect.left() + 8.0, edge.y - 8.0), pos2(front.x, edge.y - 8.0)], line);
    painter.line_segment([pos2(front.x, edge.y - 8.0), front], line);
    painter.add(Shape::dashed_line(&[bench.middle, pos2(rect.right() - 8.0, bench.middle.y)], Stroke::new(1.0_f32, theme::grid_beat()), 4.0, 3.0));
    for cm in [5.0, 20.0, 50.0, 100.0] {
        let x = bench.head(0.0, cm).x;
        painter.line_segment([pos2(x, bench.middle.y - 3.0), pos2(x, bench.middle.y + 3.0)], Stroke::new(1.0_f32, theme::grid_bar()));
        painter.text(pos2(x, bench.middle.y + 5.0), Align2::CENTER_TOP, format!("{cm:.0}"), FontId::proportional(9.0), theme::text_dim().gamma_multiply(0.7));
    }
    let (position, distance, angle) = (params[a::POSITION], params[a::DISTANCE], params[a::ANGLE]);
    let head = bench.head(position, distance);
    let tail = bench.tail(head, angle);
    let along = (tail - head).normalized();
    painter.line_segment([head + along * 10.0, tail], Stroke::new(6.0_f32, color.gamma_multiply(0.45 * heard)));
    painter.line_segment([head, head + along * 12.0], Stroke::new(12.0_f32, color.gamma_multiply(0.75 * heard)));
    let held = handles(&painter, &graph, &[Handle::new(a::POSITION, "Position and Distance", head, color), Handle::new(a::ANGLE, "Angle", tail, theme::text()).bends()]);
    if let Some((index, pos)) = held.dragged() {
        if index == a::ANGLE {
            let turned = pos - head;
            set(track, device, a::ANGLE, turned.y.atan2(turned.x.max(1e-3)).to_degrees().clamp(0.0, a::MOST_ANGLE as f32));
        } else {
            let [position, distance] = bench.dropped(pos);
            set(track, device, a::POSITION, position);
            set(track, device, a::DISTANCE, distance);
        }
        session.action_label = Some("Move Microphone".into());
    }
    painter.text(rect.right_top() + vec2(-8.0, 6.0), Align2::RIGHT_TOP, format!("{position:.0} % out · {distance:.0} cm · {angle:.0}°"), FontId::monospace(10.0), theme::text_dim());
}

pub(super) fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, media: &mut MediaCache) {
    let playhead = session.transport.playhead;
    let (color, tone, cabinet) = (theme::arm(), theme::clip_loop(), theme::violet());
    let params: Vec<f32> = (0..=a::MIX).map(|i| value(track, device, i, playhead)).collect();
    let loaded = params[a::SPEAKER].round() as usize == a::LOADED;
    let sample = track.devices.iter().find(|d| d.id == device).and_then(|d| d.samples.first().cloned().flatten());
    let buffer = sample.as_ref().filter(|_| loaded).and_then(|m| m.path.as_deref()).and_then(|p| media.audio(p));
    let (mut changed, mut given) = (false, None);
    let whole = table.part(|table| {
        table.title("Amplifier", "each its own tubes, tone stack and power amp");
        table.line(|ui| changed |= choice(ui, track, device, a::AMP, &a::AMPS, color));
        knobs(table, track, device, session, color, &[(a::GAIN, "Gain"), (a::BRIGHT, "Bright"), (a::BASS, "Bass"), (a::MIDDLE, "Middle"), (a::TREBLE, "Treble"), (a::PRESENCE, "Presence"), (a::DEPTH, "Depth"), (a::MASTER, "Master"), (a::SAG, "Sag")]);
        table.blocks(3, |row| {
            for (index, name) in [(a::PREAMP, "Preamp"), (a::POWER, "Power Amp"), (a::CABINET, "Cabinet")] {
                row.block(|table| table.heading_with(name, |ui| changed |= choice(ui, track, device, index, &["Off", "On"], if index == a::CABINET { cabinet } else { color })));
            }
        });
        let wide = table.width() - SIDE_W;
        table.blocks(2, |row| {
            row.block_of(wide, |table| {
                table.title_with("Response", "to a quiet sound", |ui| {
                    for (color, name) in [(theme::text(), "Both"), (cabinet, "Cabinet"), (tone, "Amplifier")] {
                        widgets::caption_cell_of(ui, color, name);
                    }
                });
                let (painter, graph) = table.graph("Response", PLOT_H, Sense::hover());
                let rect = graph.rect;
                let plot = Response::new(&painter, rect, RANGE);
                spectrum::paint(table.ui(), &painter, rect, device, session, [color; 3], [rect.right(); 2]);
                let freqs = plot.freqs();
                let response = buffer.as_ref().map(|b| Prompt::ensure(b, session.tap_rate as u32));
                let passes = crate::audio::amp::response(&params, &freqs, session.tap_rate as f64, response.as_deref());
                let both: Vec<f32> = passes.amp.iter().zip(&passes.cabinet).map(|(amp, cabinet)| amp + cabinet).collect();
                plot.paint(&painter, &freqs, &passes.amp, Stroke::new(1.4_f32, tone.gamma_multiply(0.8)));
                plot.paint(&painter, &freqs, &passes.cabinet, Stroke::new(1.4_f32, cabinet.gamma_multiply(0.8)));
                plot.paint(&painter, &freqs, &both, Stroke::new(2.0_f32, theme::text()));
            });
            row.block(|table| {
                if loaded {
                    table.title("Impulse response", "a cabinet as recorded");
                    let (painter, graph) = table.graph("Impulse response", PLOT_H, Sense::hover());
                    sample_picture(&painter, graph.rect.shrink(4.0), buffer.as_deref(), 0.0, cabinet, "Load one, or drop an audio file here");
                } else {
                    table.title("Microphone", "drag it, and its foot to turn it");
                    microphone(table, track, device, session, &params);
                }
            });
        });
        table.line(|ui| changed |= choice(ui, track, device, a::SPEAKER, &a::SPEAKERS, cabinet));
        if loaded {
            given = load_row(table, "Load cabinet impulse response", "A recording of a cabinet's answer to a click, or drop one here", sample.as_ref());
        } else {
            table.heading_with("Microphone", |ui| changed |= choice(ui, track, device, a::MICROPHONE, &a::MICROPHONES, cabinet));
            knobs(table, track, device, session, cabinet, &[(a::POSITION, "Position"), (a::DISTANCE, "Distance"), (a::ANGLE, "Angle")]);
        }
        table.title_with("Levels", "how far the supply gives, and how hard the tubes are driven", |ui| legend(ui, "Drive"));
        scope_over(table, device, session, SCOPE_H, Some(Lane { marks: &[(-crate::audio::amp::DRIVEN_DB, theme::text_dim())], ..DRIVE }), true, "Play something to see how hard it is driven");
        table.heading_with("Input", |ui| changed |= choice(ui, track, device, a::INPUT, &a::INPUTS, color));
        knobs(table, track, device, session, color, &[(a::GATE, "Gate"), (a::OUTPUT, "Output"), (a::MIX, "Mix")]);
        makeup_row(table, track, device, a::MAKEUP_MODE, "Output", session, color);
    });
    if changed {
        session.action_label = Some("Amp".into());
    }
    if let Some(path) = given.or(widgets::file_drop(&whole.response, cabinet)) {
        load_impulse(track, device, path);
        session.action_label = Some("Load Impulse Response".into());
    }
}
