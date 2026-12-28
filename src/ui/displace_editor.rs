//! The Displace's editor: the track's picture as it moves it, with a grid moved the same way over
//! it and handles for how far, where and how large; beside it what moves the picture, below it the
//! rest.

use std::sync::Arc;

use eframe::egui::{self, Color32, FontId, Pos2, Stroke, Ui, Vec2, vec2};

use super::effect_picture::{self, GRAPH_W, Shown, WIDTH};
use super::synth_editor::{choice, knob, knobs, value};
use super::theme;
use super::widgets::{self, Handle, Table};
use crate::compositor::{Displace, Effect, Image, Layer, look};
use crate::media_cache::MediaCache;
use crate::model::{ParamTarget, Project, Track, Uid, displace as d};
use crate::session::Session;

/// The lines of the picture the Displace's lengths are in.
const LINES: f32 = 1080.0;
/// How far apart the grid's lines are, and how wide they are drawn, in those.
const APART: f32 = 90.0;
const WIDE: f32 = 5.0;
/// How strong the grid is over a picture.
const OVER: f32 = 0.35;
/// How much of the way to the Reach the Twist's handle is.
const TURNED_AT: f32 = 0.55;
/// How far above the centre of round waves the handle for how far they move starts at most.
const ABOVE: f32 = 240.0;

fn grid_id(device: Uid) -> egui::Id {
    egui::Id::new(("displace_grid", device))
}

fn grid_shown(ctx: &egui::Context, device: Uid) -> bool {
    ctx.data(|d| d.get_temp(grid_id(device))).unwrap_or(true)
}

/// White lines across and down a clear picture of `size`, one through its middle each way.
fn grid(ui: &Ui, size: [u32; 2]) -> Image {
    let pixels = ui.data_mut(|d| {
        let lines = || {
            let line = LINES / size[1] as f32;
            let lit = |i: u32, n: u32| {
                let off = (i as f32 + 0.5 - n as f32 / 2.0) * line;
                let off = (off - (off / APART).round() * APART).abs() / line;
                (WIDE / line * 0.5 + 0.5 - off).clamp(0.0, 1.0)
            };
            Arc::new((0..size[0] * size[1]).flat_map(|i| [255, 255, 255, (lit(i % size[0], size[0]).max(lit(i / size[0], size[1])) * 255.0) as u8]).collect::<Vec<u8>>())
        };
        d.get_temp_mut_or_insert_with(egui::Id::new(("displace_grid", size)), lines).clone()
    });
    // No track's.
    Image::raw(u64::MAX, pixels, size)
}

/// Draws the picture of `track` moved by the Displace `device`.
pub fn shown(ui: &Ui, project: &Project, track: &Track, device: Uid, session: &Session, media: &mut MediaCache) -> Shown {
    let beat = session.transport.playhead;
    effect_picture::shown(ui, project, track, device, beat, media, |taken, media| {
        let (mut effects, own) = look::alone(track, device, beat, &media.heard);
        let moves = own.is_some();
        effects.extend(own);
        super::preview::give_mattes(ui, project, &mut effects, track.id, beat, media, taken.size);
        let mut layers: Vec<Layer> = taken.picture.iter().map(|picture| Layer { effects: effects.clone(), opacity: 1.0, ..picture.clone() }).collect();
        if layers.is_empty() || grid_shown(ui.ctx(), device) {
            // Moved as the picture is, and clear where that comes from past its edges.
            let moved = effects.pop().filter(|_| moves).map(|own| match own {
                Effect::Displace(own) => Effect::Displace(Displace { fringe: 0.0, edges: d::TRANSPARENT, ..own }),
                other => other,
            });
            let opacity = if layers.is_empty() { 1.0 } else { OVER };
            layers.push(Layer { image: grid(ui, taken.size), blend: None, aspect: taken.aspect, effects: moved.into_iter().collect(), opacity });
        }
        layers
    })
}

/// What a handle sets.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Amount,
    Middle,
    Reach,
    Twist,
    Size,
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, shown: &Shown) {
    let color = theme::accent();
    let beat = session.transport.playhead;
    table.set_width(WIDTH);
    table.line(|ui| {
        if choice(ui, track, device, d::SOURCE, &d::SOURCES, color) {
            session.action_label = Some("Displace Source".into());
        }
    });
    let setting = |track: &Track, param: usize| value(track, device, param, beat).round().max(0.0) as usize;
    let source = setting(track, d::SOURCE);
    table.blocks(2, |row| {
        row.block_of(GRAPH_W, |table| {
            let (painter, graph, canvas) = effect_picture::graph(table, "Displace", shown);
            if let Some(label) = handles(&painter, &graph, canvas, track, device, session) {
                session.action_label = Some(label.into());
            }
        });
        row.block(|table| {
            table.heading_with("Past the edges", |ui| {
                let ctx = ui.ctx().clone();
                let mut on = grid_shown(&ctx, device);
                if widgets::at_end(ui, |ui| widgets::segment(ui, on, "Grid").on_hover_text("Show a grid moved as the picture is, over it").clicked()) {
                    on = !on;
                    ctx.data_mut(|data| data.insert_temp(grid_id(device), on));
                }
            });
            table.line(|ui| choice(ui, track, device, d::EDGES, &d::EDGE, color));
            table.heading(d::SOURCES[source.min(d::TRACK)]);
            match source {
                d::WAVES => {
                    table.row("Form", |ui| choice(ui, track, device, d::FORM, &d::FORMS, color));
                    if setting(track, d::FORM) == d::ROUND {
                        knobs(table, track, device, session, color, &[(d::CENTRE_X, "Centre X"), (d::CENTRE_Y, "Centre Y"), (d::REACH, "Reach")]);
                    }
                    table.explain("The Amounts are how far the waves move the picture across and up; round ones move it outward");
                }
                d::TWISTED => {
                    knobs(table, track, device, session, color, &[(d::TWIST, "Twist"), (d::BULGE, "Bulge"), (d::REACH, "Reach")]);
                    knobs(table, track, device, session, color, &[(d::CENTRE_X, "Centre X"), (d::CENTRE_Y, "Centre Y")]);
                    table.explain("Turned and swollen round its centre, less and less toward the Reach; a Bulge below nothing pinches");
                }
                d::BLOCKS => {
                    table.row("Cut", |ui| choice(ui, track, device, d::CUT, &d::CUTS, color));
                    knobs(table, track, device, session, color, &[(d::DIVISION, "Division"), (d::FEEL, "Feel"), (d::HOLD, "Hold")]);
                    knobs(table, track, device, session, color, &[(d::CHANCE, "Chance"), (d::PATTERN, "Pattern")]);
                    table.explain("At every step of the Division others jump, as many as the Chance; each is back after its Hold");
                }
                d::TRACK => {
                    if let Some(d) = track.devices.iter_mut().find(|d| d.id == device) {
                        super::devices::input_pickers(table, d, &shown.sources);
                    }
                    table.line(|ui| choice(ui, track, device, d::MAP, &d::MAPS, color));
                    knobs(table, track, device, session, color, &[(d::SOFTEN, "Soften")]);
                    let chosen = track.devices.iter().any(|d| d.id == device && d.inputs.iter().any(|i| i.source.is_some()));
                    table.note(match setting(track, d::MAP) {
                        _ if !chosen => "No track chosen: the picture stays as it is",
                        0 => "What is bright there moves the picture right and up, what is dark the other way, and grey not at all",
                        1 => "Its red moves the picture across, its green up: more than half one way, less the other",
                        _ => "Its slopes from dark to bright bend the picture as glass does",
                    });
                }
                _ => {
                    knobs(table, track, device, session, color, &[(d::DETAIL, "Detail"), (d::DRIFT, "Drift"), (d::PATTERN, "Pattern")]);
                    table.explain("Speed is how fast the swirls change; Drift takes them along the Angle as they do");
                }
            }
        });
    });
    let form = setting(track, d::FORM);
    let below = [(d::AMOUNT_X, "Amount X"), (d::AMOUNT_Y, "Amount Y"), (d::FRINGE, "Fringe"), (d::SIZE, "Size"), (d::SPEED, "Speed"), (d::ANGLE, "Angle")];
    table.grid(below.len(), |ui, k| {
        let (param, name) = below[k];
        ui.add_enabled_ui(d::in_use(source, form, param), |ui| knob(ui, track, device, param, name, color, session));
    });
}

/// Draws the handles over the picture on `canvas`, and sets what is dragged. Gives what was done, by
/// the name the history has for it.
fn handles(painter: &egui::Painter, graph: &egui::Response, canvas: egui::Rect, track: &mut Track, device: Uid, session: &Session) -> Option<&'static str> {
    let beat = session.transport.playhead;
    let of = |param: usize| value(track, device, param, beat);
    let (source, form) = (of(d::SOURCE).round() as usize, of(d::FORM).round() as usize);
    let uses = |param: usize| d::in_use(source, form, param);
    let scale = canvas.height() / LINES;
    let (color, second) = (theme::accent(), theme::select());
    let round = uses(d::CENTRE_X);
    let middle = if round { canvas.center() + vec2(of(d::CENTRE_X), -of(d::CENTRE_Y)) / 200.0 * canvas.size() } else { canvas.center() };
    let line = |points: Vec<Pos2>, color: Color32| {
        painter.add(egui::Shape::line(points.clone(), Stroke::new(3.0_f32, Color32::from_black_alpha(110))));
        painter.add(egui::Shape::line(points, Stroke::new(1.5_f32, color)));
    };
    let away = |far: f32, degrees: f32| middle + Vec2::angled(degrees.to_radians()) * far * scale;
    let arc = |far: f32, from: f32, to: f32| (0..=96).map(|k| away(far, from + (to - from) * k as f32 / 96.0)).collect::<Vec<_>>();
    let mut all: Vec<Handle<'_, Part>> = Vec::new();
    let mut add = |sets: Part, name: &'static str, at: Pos2, color: Color32| {
        // What is past the graph has its knob.
        if graph.rect.shrink(4.0).contains(at) {
            all.push(Handle::new(sets, name, at, color));
        }
    };
    let (reach, twist) = (of(d::REACH), of(d::TWIST));
    // How far it moves is shown from the middle, or above it where that has a handle of its own.
    let from = if round { away((reach * 0.5).min(ABOVE), -90.0) } else { middle };
    if uses(d::AMOUNT_X) {
        let to = from + vec2(of(d::AMOUNT_X), -of(d::AMOUNT_Y)) * scale;
        line(vec![from, to], second);
        add(Part::Amount, "Amount", to, second);
    }
    if round {
        line(arc(reach, 0.0, 360.0), color.gamma_multiply(0.7));
        add(Part::Reach, "Reach", away(reach, 0.0), color);
    }
    if uses(d::TWIST) {
        // From straight up, as far round as it is turned in the middle.
        line(arc(reach * TURNED_AT, -90.0, twist - 90.0), color);
        add(Part::Twist, "Twist", away(reach * TURNED_AT, twist - 90.0), color);
    }
    if uses(d::ANGLE) {
        let to = away(of(d::SIZE), of(d::ANGLE));
        line(vec![middle, to], color);
        add(Part::Size, "Size and Angle", to, color);
    }
    if round {
        add(Part::Middle, "Centre", middle, color);
    }
    let held = widgets::handles(painter, graph, &all);
    let hint = held.on.map_or("", |h| h.name);
    painter.text(graph.rect.left_bottom() + vec2(8.0, -7.0), egui::Align2::LEFT_BOTTOM, hint, FontId::proportional(10.0), theme::text_dim());
    let (part, to) = held.dragged()?;
    let off = (to - if part == Part::Amount { from } else { middle }) / scale;
    let share = (to - canvas.center()) / canvas.size() * 200.0;
    let (set, done): (Vec<(usize, f32)>, _) = match part {
        Part::Amount => (vec![(d::AMOUNT_X, off.x), (d::AMOUNT_Y, -off.y)], "Displace Amount"),
        Part::Middle => (vec![(d::CENTRE_X, share.x), (d::CENTRE_Y, -share.y)], "Move Displace"),
        Part::Reach => (vec![(d::REACH, off.length())], "Displace Reach"),
        Part::Twist => {
            // As many times round as it was.
            let to = off.angle().to_degrees() + 90.0;
            (vec![(d::TWIST, to + ((twist - to) / 360.0).round() * 360.0)], "Displace Twist")
        }
        Part::Size => (vec![(d::SIZE, off.length()), (d::ANGLE, off.angle().to_degrees())], "Displace Size"),
    };
    for (param, value) in set {
        let target = ParamTarget::Device { device, param };
        // While the song plays, what is automated goes by its automation.
        if !(session.transport.playing && track.automated_value(target, beat).is_some()) {
            track.place(target, value, beat);
        }
    }
    Some(done)
}
