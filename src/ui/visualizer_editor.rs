//! The Visualizer's editor: the sound it draws, the picture it makes of it as it plays, with handles
//! to place and size it, and its settings.

use eframe::egui::{Color32, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};

use super::devices::sound_picker;
use super::synth_editor::{choice, knobs};
use super::theme;
use super::widgets::{self, Table};
use crate::audio::heard::Heard;
use crate::compositor;
use crate::model::{FRAME_ASPECT, ParamTarget, Sidechain, Track, Uid, visualizer as v};
use crate::session::Session;

/// Wide enough for a spectrum's knobs in one row.
const WIDTH: f32 = 770.0;
const PICTURE_H: f32 = 240.0;

/// What its knobs go by, in their order.
const KNOBS: [(usize, &str); 13] = [
    (v::GAIN, "Gain"),
    (v::SMOOTH, "Smooth"),
    (v::BARS, "Bars"),
    (v::LOW, "Low"),
    (v::HIGH, "High"),
    (v::TIME, "Time"),
    (v::THICKNESS, "Thickness"),
    (v::X, "X"),
    (v::Y, "Y"),
    (v::WIDTH, "Width"),
    (v::HEIGHT, "Height"),
    (v::ROTATION, "Rotation"),
    (v::OPACITY, "Opacity"),
];

#[derive(Clone, Copy, PartialEq)]
enum Sets {
    Place,
    Size,
}

/// Picks the sound a Visualizer draws.
pub(super) fn source(ui: &mut eframe::egui::Ui, device: &mut crate::model::Device, sources: &[(Sidechain, String)]) {
    sound_picker(ui, ("sidechain", device.id), &mut device.sidechain, "Own track", sources)
        .on_hover_text("The sound it draws: what its track's devices play, another track's before its fader, muted or not, or what comes out of a parallel chain on a device's output");
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, sources: &[(Sidechain, String)], heard: &Heard) {
    table.set_width(WIDTH);
    let color = theme::violet();
    let Some(at) = track.devices.iter().position(|d| d.id == device) else { return };
    table.heading_with("Sound", |ui| source(ui, &mut track.devices[at], sources));
    let (painter, graph) = table.graph("Picture", PICTURE_H, Sense::click_and_drag());
    let shown = compositor::visual(track, &track.devices[at], session.transport.playhead, heard);
    // The frame, as big as fits.
    let room = graph.rect.shrink(8.0);
    let height = room.height().min(room.width() / FRAME_ASPECT);
    let frame = Rect::from_center_size(room.center(), vec2(height * FRAME_ASPECT, height));
    painter.rect_filled(frame, 0.0, Color32::BLACK);
    let ends = sketch(&painter.with_clip_rect(frame), frame, &shown);
    widgets::outline(&painter, frame);
    let handles = [widgets::Handle::new(Sets::Place, "Place", ends[0], theme::select()), widgets::Handle::new(Sets::Size, "Size", ends[1], theme::select()).bends()];
    if let Some((sets, to)) = widgets::handles(&painter, &graph, &handles).dragged() {
        let from = to - ends[0];
        let (sin, cos) = shown.rotation.sin_cos();
        let values = match sets {
            Sets::Place => [(v::X, (to.x - frame.center().x) / frame.width() * 200.0), (v::Y, (frame.center().y - to.y) / frame.height() * 200.0)],
            // Its corner as it was before it was turned.
            Sets::Size => [(v::WIDTH, (from.x * cos + from.y * sin).abs() / frame.width() * 200.0), (v::HEIGHT, (from.y * cos - from.x * sin).abs() / frame.height() * 200.0)],
        };
        for (param, value) in values {
            if let Some(p) = track.param_mut(ParamTarget::Device { device, param }) {
                p.value = p.normalize(value);
            }
        }
        session.action_label = Some(if sets == Sets::Place { "Move Visualizer" } else { "Size Visualizer" }.into());
    }
    let mode = track.devices[at].choice(v::MODE);
    table.heading_with("Drawn as", |ui| {
        widgets::at_end(ui, |ui| {
            for (index, tip) in [(v::COLOR_LOUD, "Its colour where the sound is loud"), (v::COLOR, "Its colour where the sound is quiet")] {
                let [r, g, b] = track.devices[at].color(index);
                let mut picked = Color32::from_rgb(r, g, b);
                if widgets::color_cell(ui, &mut picked, eframe::egui::color_picker::Alpha::Opaque).on_hover_text(tip).changed() {
                    track.devices[at].set_color(index, [picked.r(), picked.g(), picked.b()]);
                    session.action_label = Some("Visualizer Color".into());
                }
            }
            widgets::caption_cell(ui, "Colors");
        });
        choice(ui, track, device, v::MODE, &v::MODES, color);
    });
    table.heading_with("Picture under it", |ui| {
        choice(ui, track, device, v::PICTURE, &v::PICTURES, color);
    });
    if v::used(mode, v::MIRROR) {
        table.heading_with("Mirror", |ui| {
            choice(ui, track, device, v::MIRROR, &["Off", "On"], color);
            widgets::note_cell(ui, if mode == v::CIRCLE { "up both sides from the foot" } else { "both ways from the middle" });
        });
    }
    let used: Vec<(usize, &str)> = KNOBS.into_iter().filter(|(param, _)| v::used(mode, *param)).collect();
    knobs(table, track, device, session, color, &used);
    table.note("Drag the dot to move it, the ring to size it. On a track without a picture it makes one of its own");
}

/// Draws what the compositor will, near enough, into `frame`. Gives where its middle and its corner are.
fn sketch(painter: &eframe::egui::Painter, frame: Rect, visual: &compositor::Visual) -> [Pos2; 2] {
    use compositor::Shape as Drawn;
    let center = frame.center() + vec2(visual.center[0] * frame.width(), -visual.center[1] * frame.height()) / 2.0;
    let half = vec2(visual.size[0] * frame.width(), visual.size[1] * frame.height()) / 2.0;
    let (sin, cos) = visual.rotation.sin_cos();
    // From its middle, +y up, before it is turned.
    let at = |x: f32, y: f32| center + vec2(x * cos + y * sin, x * sin - y * cos);
    let mix = |t: f32| {
        let part = |k: usize| ((visual.colors[0][k] + (visual.colors[1][k] - visual.colors[0][k]) * t.clamp(0.0, 1.0)) * 255.0) as u8;
        Color32::from_rgb(part(0), part(1), part(2)).gamma_multiply(visual.opacity.clamp(0.0, 1.0))
    };
    let bar = |corners: [Pos2; 4], loud: f32| painter.add(Shape::convex_polygon(corners.to_vec(), mix(loud), Stroke::NONE));
    let line = (visual.line(frame.height())).max(1.0);
    let n = visual.values.len().max(1) as f32;
    let round = half.x.min(half.y);
    match visual.shape {
        Drawn::Wave => {
            for side in if visual.mirror { &[1.0, -1.0][..] } else { &[1.0] } {
                let points: Vec<Pos2> = visual.values.iter().enumerate().map(|(i, y)| at((i as f32 / (n - 1.0).max(1.0) * 2.0 - 1.0) * half.x, y * side * half.y)).collect();
                painter.add(Shape::line(points, Stroke::new(line, mix(0.3))));
            }
        }
        Drawn::Bars => {
            let place = 2.0 * half.x / n;
            let wide = place * visual.thickness / 2.0;
            for (i, tall) in visual.values.iter().enumerate() {
                let x = (i as f32 + 0.5) * place - half.x;
                let (low, high) = if visual.mirror { (-tall * half.y - 1.0, tall * half.y + 1.0) } else { (-half.y, -half.y + tall * 2.0 * half.y + 1.0) };
                bar([at(x - wide, low), at(x + wide, low), at(x + wide, high), at(x - wide, high)], *tall);
            }
        }
        Drawn::Circle => {
            let (inner, sides) = (round / 2.0, if visual.mirror { &[1.0, -1.0][..] } else { &[1.0] });
            let turn = std::f32::consts::TAU / sides.len() as f32 / n;
            let wide = inner * turn * visual.thickness / 2.0;
            for side in sides {
                for (i, tall) in visual.values.iter().enumerate() {
                    let angle = (i as f32 + 0.5) * turn;
                    // From the top on clockwise, or mirrored from the foot up either side.
                    let (s, c) = if visual.mirror { (angle.sin() * side, -angle.cos()) } else { (angle.sin(), angle.cos()) };
                    let out = |across: f32, r: f32| at(s * r + c * across, c * r - s * across);
                    let far = inner + tall * (round - inner) + 1.0;
                    bar([out(-wide, inner), out(wide, inner), out(wide, far), out(-wide, far)], *tall);
                }
            }
        }
        Drawn::Pulse => {
            let level = visual.values.first().copied().unwrap_or(0.0);
            let radius = round * (1.0 + 2.0 * level) / 3.0;
            painter.circle(center, radius, mix(level).gamma_multiply(0.15 + 0.35 * level), Stroke::new(line, mix(level)));
        }
    }
    [pos2(center.x, center.y), at(half.x, half.y)]
}
