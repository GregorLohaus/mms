//! The picture in a video effect's editor: the track's, drawn as the editor has it, for handles to
//! lie over. The Mask's, the Displace's and the Visualizer's share it, and how wide their editors are.

use std::sync::{Arc, OnceLock};

use eframe::egui::{self, Color32, Rect, Response, Sense, Ui, pos2, vec2};

use super::widgets::{self, Table};
use crate::compositor::{Camera, Image, Layer, Scene, look};
use crate::media_cache::MediaCache;
use crate::model::{Project, Track, Uid};

/// A knob's cell, less the line it shares with the next: eight of them across, five under the
/// picture and three beside it.
const KNOB: f32 = 104.0;
pub const WIDTH: f32 = KNOB * 8.0 + 1.0;
pub const GRAPH_W: f32 = KNOB * 5.0 + 1.0;
const GRAPH_H: f32 = 330.0;
/// How far the picture is from the graph's edges at least, for what of an effect is past its own.
const AROUND: f32 = 44.0;

/// What an editor shows, made before its track is there to be changed.
pub struct Shown {
    texture: Option<egui::TextureId>,
    /// Of the picture as it reaches the effect.
    pub aspect: f32,
    /// The tracks whose picture it can take in.
    pub sources: Vec<(Uid, String)>,
}

/// What there is to draw one from.
pub struct Taken {
    /// What the track shows now, before the effects the compositor runs; none where it shows nothing.
    pub picture: Option<Layer>,
    pub aspect: f32,
    /// How many pixels are drawn.
    pub size: [u32; 2],
}

impl Taken {
    /// What the track shows, or else white.
    pub fn or_white(&self) -> Layer {
        static WHITE: OnceLock<Arc<Vec<u8>>> = OnceLock::new();
        self.picture.clone().unwrap_or_else(|| Layer { image: Image::raw(0, WHITE.get_or_init(|| Arc::new(vec![255; 4])).clone(), [1, 1]), blend: None, aspect: self.aspect, effects: Vec::new(), opacity: 1.0 })
    }
}

/// The picture's place in a graph of the editor's size.
fn canvas(graph: Rect, aspect: f32) -> Rect {
    let room = graph.shrink(AROUND);
    let size = if aspect >= room.aspect_ratio() { vec2(room.width(), room.width() / aspect) } else { vec2(room.height() * aspect, room.height()) };
    Rect::from_center_size(room.center(), size)
}

/// Draws the picture in the editor of `device` on `track`, of the layers `drawn` makes of what the
/// track shows at `beat`.
pub fn shown(ui: &Ui, project: &Project, track: &Track, device: Uid, beat: f64, media: &mut MediaCache, drawn: impl FnOnce(&Taken, &mut MediaCache) -> Vec<Layer>) -> Shown {
    let picture = super::preview::track_picture(ui, project, track, beat, media);
    let aspect = picture.as_ref().map_or(crate::model::FRAME_ASPECT, |p| p.aspect);
    let aspect = look::placing(track, device, beat, aspect, [1920, 1080]).map_or(aspect, |p| p.aspect);
    let place = canvas(Rect::from_min_size(pos2(0.0, 0.0), vec2(GRAPH_W, GRAPH_H)), aspect);
    let size = [place.width(), place.height()].map(|s| ((s * ui.ctx().pixels_per_point()).round() as u32).max(1));
    let layers = drawn(&Taken { picture, aspect, size }, media);
    let texture = media.screen.as_mut().map(|screen| screen.editor(device, &Scene { size, camera: Camera::default(), layers, finish: None }));
    Shown { texture, aspect, sources: super::devices::video_sources(project, track.id) }
}

/// The graph called `name` with the picture in it, and where that is.
pub fn graph(table: &mut Table<'_>, name: &str, shown: &Shown) -> (egui::Painter, Response, Rect) {
    let (painter, graph) = table.graph(name, GRAPH_H, Sense::click_and_drag());
    let canvas = canvas(graph.rect, shown.aspect);
    painter.rect_filled(canvas, 0.0, Color32::BLACK);
    if let Some(texture) = shown.texture {
        painter.image(texture, canvas, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }
    widgets::outline(&painter, canvas);
    (painter, graph, canvas)
}
