//! The Mask's editor: the track's picture as it reaches the mask, dim where that takes it away, with
//! the mask's handles over it; beside it how it joins the masks before it, its edge, and a path's
//! points or the track it is made of.

use std::sync::{Arc, OnceLock};

use eframe::egui::{self, Color32, FontId, Rect, Sense, Ui, pos2, vec2};

use super::placing::{self, Over};
use super::synth_editor::{choice, knobs, value};
use super::theme;
use super::widgets::{self, Table};
use crate::compositor::look::{self, Placing};
use crate::compositor::{Camera, Effect, Image, Layer, Scene, Transform};
use crate::media_cache::MediaCache;
use crate::model::{Project, Track, Uid, mask};
use crate::session::Session;

/// A knob's cell, less the line it shares with the next: eight of them across, five under the
/// picture and three beside it.
const KNOB: f32 = 104.0;
const WIDTH: f32 = KNOB * 8.0 + 1.0;
const GRAPH_W: f32 = KNOB * 5.0 + 1.0;
const GRAPH_H: f32 = 330.0;
/// How far the picture is from the graph's edges at least, for what of a mask is past its own.
const AROUND: f32 = 44.0;
/// How bright what the mask takes away stays.
const DIM: f32 = 0.22;

/// What the editor shows, made before its track is there to be changed.
pub struct Shown {
    texture: Option<egui::TextureId>,
    aspect: f32,
    sources: Vec<(Uid, String)>,
}

/// The picture's place in a graph of the editor's size.
fn canvas(graph: Rect, aspect: f32) -> Rect {
    let room = graph.shrink(AROUND);
    let size = if aspect >= room.aspect_ratio() { vec2(room.width(), room.width() / aspect) } else { vec2(room.height() * aspect, room.height()) };
    Rect::from_center_size(room.center(), size)
}

/// Draws the picture of `track` with the mask `device` and those it makes one with.
pub fn shown(ui: &Ui, project: &Project, track: &Track, device: Uid, session: &Session, media: &mut MediaCache) -> Shown {
    let beat = session.transport.playhead;
    let picture = super::preview::track_picture(ui, project, track, beat, media);
    let aspect = picture.as_ref().map_or(crate::model::FRAME_ASPECT, |p| p.aspect);
    let aspect = look::placing(track, device, beat, aspect, [1920, 1080]).map_or(aspect, |p| p.aspect);
    let place = canvas(Rect::from_min_size(pos2(0.0, 0.0), vec2(GRAPH_W, GRAPH_H)), aspect);
    let size = [place.width(), place.height()].map(|s| ((s * ui.ctx().pixels_per_point()).round() as u32).max(1));
    let (mut before, mut masks) = look::masks(track, device, beat, &media.heard);
    for effects in [&mut before, &mut masks] {
        super::preview::give_mattes(ui, project, effects, track.id, beat, media, size);
    }
    let picture = picture.unwrap_or_else(|| {
        // Where the track shows nothing now, white, drawn as big as the picture by being moved nowhere.
        static WHITE: OnceLock<Arc<Vec<u8>>> = OnceLock::new();
        before = vec![Effect::Transform(Transform::default())];
        Layer { image: Image::raw(0, WHITE.get_or_init(|| Arc::new(vec![255; 4])).clone(), [1, 1]), blend: None, aspect, effects: Vec::new(), opacity: 1.0 }
    });
    let dim = Layer { effects: before.clone(), opacity: DIM, ..picture.clone() };
    let kept = Layer { effects: [before, masks].concat(), opacity: 1.0, ..picture };
    let scene = Scene { size, camera: Camera::default(), layers: vec![dim, kept] };
    let texture = media.screen.as_mut().map(|screen| screen.editor(device, &scene));
    Shown { texture, aspect, sources: super::devices::video_sources(project, track.id) }
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, shown: &Shown) {
    let color = theme::accent();
    let beat = session.transport.playhead;
    let setting = |track: &Track, param: usize| value(track, device, param, beat).round().max(0.0) as usize;
    table.set_width(WIDTH);
    table.line(|ui| {
        if choice(ui, track, device, mask::SHAPE, &mask::SHAPES, color) {
            session.action_label = Some("Mask Shape".into());
        }
    });
    let shape = setting(track, mask::SHAPE);
    let uses = |param: usize| mask::in_use(shape, mask::MOST, param);
    table.blocks(2, |row| {
        row.block_of(GRAPH_W, |table| {
            let (painter, graph) = table.graph("Mask", GRAPH_H, Sense::click_and_drag());
            let canvas = canvas(graph.rect, shown.aspect);
            painter.rect_filled(canvas, 0.0, Color32::BLACK);
            if let Some(texture) = shown.texture {
                painter.image(texture, canvas, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            widgets::outline(&painter, canvas);
            let over = Over { canvas, placing: Placing::flat(shown.aspect), beat, playing: session.transport.playing };
            if let Some(label) = placing::handles(&painter, &graph, track, device, &over) {
                session.action_label = Some(label);
            }
            let hint = match shape {
                mask::PATH => "Double-click the line for a point, a point to curve it; right-click takes one out",
                mask::LINE => "What is left of the line stays",
                _ => "",
            };
            painter.text(graph.rect.left_bottom() + vec2(8.0, -7.0), egui::Align2::LEFT_BOTTOM, hint, FontId::proportional(10.0), theme::text_dim());
        });
        row.block(|table| {
            table.heading("With the masks before it");
            table.line(|ui| choice(ui, track, device, mask::COMBINE, &mask::COMBINES, color));
            table.row("Invert", |ui| choice(ui, track, device, mask::INVERT, &["Off", "On"], color));
            table.heading("Edge");
            knobs(table, track, device, session, color, &[(mask::FEATHER_IN, "Feather In"), (mask::FEATHER_OUT, "Feather Out"), (mask::EXPAND, "Expand")]);
            match shape {
                mask::PATH => point_rows(table, track, device, session, shown.aspect),
                mask::TRACK => {
                    table.heading("From");
                    if let Some(d) = track.devices.iter_mut().find(|d| d.id == device) {
                        super::devices::input_pickers(table, d, &shown.sources);
                    }
                    table.row("By its", |ui| choice(ui, track, device, mask::MATTE, &mask::MATTES, color));
                    let chosen = track.devices.iter().any(|d| d.id == device && d.inputs.iter().any(|i| i.source.is_some()));
                    table.note(if chosen { "Mute that track to use it only as a mask" } else { "No track chosen: the picture stays whole" });
                }
                _ => {
                    table.note("Masks next to one another make one: each adds to what those before it keep, takes from it, or keeps only what both do");
                }
            }
        });
    });
    let below = [(mask::X, "X"), (mask::Y, "Y"), (mask::WIDTH, "Width"), (mask::HEIGHT, "Height"), (mask::CORNER, "Corner"), (mask::SCALE, "Scale"), (mask::ROTATION, "Rotation"), (mask::OPACITY, "Opacity")];
    table.grid(below.len(), |ui, k| {
        let (param, name) = below[k];
        ui.add_enabled_ui(uses(param), |ui| super::synth_editor::knob(ui, track, device, param, name, color, session));
    });
}

/// The point of the path taken hold of last: which it is, with the ones beside it a click away, and
/// where it is.
fn point_rows(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, aspect: f32) {
    let ctx = table.ui().ctx().clone();
    let beat = session.transport.playhead;
    let count = value(track, device, mask::POINTS, beat).round().max(0.0) as usize + mask::LEAST;
    let k = placing::chosen_point(&ctx, device).min(count - 1);
    let mut to = k;
    table.title_with(&format!("Point {} of {count}", k + 1), "", |ui| {
        if widgets::segment(ui, false, "−").on_hover_text("Take this point out; a path keeps three").clicked() && track.remove_mask_point(device, k) {
            to = k.saturating_sub(1);
            session.action_label = Some("Remove Mask Point".into());
        }
        if widgets::segment(ui, false, "+").on_hover_text("Add a point halfway to the next").clicked()
            && let Some(at) = placing::add_point_after(track, device, k, beat, aspect)
        {
            to = at;
            session.action_label = Some("Add Mask Point".into());
        }
        if widgets::segment(ui, false, "›").on_hover_text("The next point").clicked() {
            to = (k + 1) % count;
        }
        if widgets::segment(ui, false, "‹").on_hover_text("The point before").clicked() {
            to = (k + count - 1) % count;
        }
    });
    if to != k {
        placing::choose_point(&ctx, device, to);
    }
    let of = |field: usize| mask::point(k, field);
    knobs(table, track, device, session, theme::select(), &[(of(mask::POINT_X), "X"), (of(mask::POINT_Y), "Y"), (of(mask::POINT_CURVE), "Curve")]);
}
