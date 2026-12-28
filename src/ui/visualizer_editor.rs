//! The Visualizer's editor: the picture it makes of its sound as it plays, as it is drawn, with
//! handles to place and size it; beside it what is of the form it draws alone, below it the rest.

use eframe::egui::{self, Color32, Rect, Stroke, Ui, pos2, vec2};

use super::effect_picture::{self, GRAPH_W, Shown, WIDTH};
use super::fx_editor::set;
use super::synth_editor::{choice, knobs, value};
use super::theme;
use super::widgets::{self, Handle, Table};
use super::{preview, sources};
use crate::compositor::{Image, Layer, Pixels, look};
use crate::media_cache::MediaCache;
use crate::model::{Device, Outlet, Project, Track, Uid, visualizer as v};
use crate::session::Session;

/// The choices of the form drawn, by what they are called there.
const CHOICES: [(usize, &str, &[&str]); 5] = [(v::LAYOUT, "Layout", &v::LAYOUTS), (v::STYLE, "Style", &v::STYLES), (v::FIGURE, "Figure", &v::FIGURES), (v::BAND, "Listens to", &v::BANDS), (v::MIRROR, "Mirror", &v::MIRRORS)];

/// The knobs beside the picture: how the form drawn looks and moves.
const FORM: [(usize, &str); 14] = [
    (v::BARS, "Bars"),
    (v::THICKNESS, "Thickness"),
    (v::CORNER, "Corner"),
    (v::INNER, "Inner"),
    (v::FILL, "Fill"),
    (v::TIME, "Time"),
    (v::HISTORY, "History"),
    (v::PEAKS, "Peaks"),
    (v::TRAIL, "Trail"),
    (v::DRIFT, "Drift"),
    (v::DEPTH, "Depth"),
    (v::RINGS, "Rings"),
    (v::DENSITY, "Density"),
    (v::GRAVITY, "Gravity"),
];

/// Those below it: what is heard of the sound, and where it is drawn and how it shines.
const SOUND: [(usize, &str); 5] = [(v::GAIN, "Gain"), (v::RANGE, "Range"), (v::SMOOTH, "Smooth"), (v::LOW, "Low"), (v::HIGH, "High")];
const PLACE: [(usize, &str); 8] = [(v::X, "X"), (v::Y, "Y"), (v::WIDTH, "Width"), (v::HEIGHT, "Height"), (v::ROTATION, "Rotation"), (v::GLOW, "Glow"), (v::GLOW_SIZE, "Glow Size"), (v::OPACITY, "Opacity")];

#[derive(Clone, Copy, PartialEq)]
enum Sets {
    Place,
    Size,
}

/// Picks the sound a Visualizer draws from `sounds` (see `Project::ear_sources`).
pub(super) fn source(ui: &mut Ui, device: &mut Device, sounds: &[Outlet]) {
    let hint = "The sound it draws: what its track plays, or another, muted or not, or what comes out of any one device";
    sources::picker(ui, ("sidechain", device.id), &mut device.sidechain, "Own track", hint, sounds);
}

/// Draws the picture of `track` with what the Visualizer `device` draws over it.
pub fn shown(ui: &Ui, project: &Project, track: &Track, device: Uid, session: &Session, media: &mut MediaCache) -> Shown {
    let beat = session.transport.playhead;
    effect_picture::shown(ui, project, track, device, beat, media, |taken, media| {
        let (mut effects, own) = look::alone(track, device, beat, &media.heard);
        effects.extend(own);
        preview::give_mattes(ui, project, &mut effects, track.id, beat, media, taken.size);
        // With no picture it is one of its own.
        let nothing = || Layer { image: Image { slot: u64::MAX, pixels: Pixels::Drawn(preview::no_strokes()), size: taken.size }, blend: None, aspect: taken.aspect, effects: Vec::new(), opacity: 1.0 };
        vec![Layer { effects, opacity: 1.0, ..taken.picture.clone().unwrap_or_else(nothing) }]
    })
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, sounds: &[Outlet], shown: &Shown) {
    let color = theme::violet();
    let beat = session.transport.playhead;
    table.set_width(WIDTH);
    let Some(at) = track.devices.iter().position(|d| d.id == device) else { return };
    table.heading_with("Sound", |ui| source(ui, &mut track.devices[at], sounds));
    table.line(|ui| pick(ui, track, device, session, v::MODE, &v::MODES));
    let mode = track.devices[at].choice(v::MODE);
    table.blocks(2, |row| {
        row.block_of(GRAPH_W, |table| {
            let (painter, graph, canvas) = effect_picture::graph(table, "Visualizer", shown);
            if let Some(label) = handles(&painter, &graph, canvas, track, device, beat) {
                session.action_label = Some(label.into());
            }
        });
        row.block(|table| {
            table.heading(v::MODES[mode.min(v::PULSE)]);
            for (param, name, labels) in CHOICES {
                if used(track, at, param) {
                    table.row(name, |ui| pick(ui, track, device, session, param, labels));
                }
            }
            let own: Vec<(usize, &str)> = FORM.into_iter().filter(|(param, _)| used(track, at, *param)).collect();
            for three in own.chunks(3) {
                knobs(table, track, device, session, color, three);
            }
            table.explain(about(&track.devices[at]));
        });
    });
    table.heading_with("Colors", |ui| {
        for (index, name) in v::COLORS.into_iter().zip(["first", "second", "third"]) {
            let [r, g, b] = track.devices[at].color(index);
            let mut picked = Color32::from_rgb(r, g, b);
            if widgets::color_cell(ui, &mut picked, egui::color_picker::Alpha::Opaque).on_hover_text(format!("The {name} of the colours it goes through")).changed() {
                track.devices[at].set_color(index, [picked.r(), picked.g(), picked.b()]);
                session.action_label = Some("Visualizer Color".into());
            }
        }
        widgets::caption_cell(ui, "by");
        pick(ui, track, device, session, v::COLOR_BY, &v::COLORED_BY);
        widgets::at_end(ui, |ui| {
            pick(ui, track, device, session, v::PICTURE, &v::PICTURES);
            widgets::caption_cell(ui, "Picture under it");
        });
    });
    let sound: Vec<(usize, &str)> = SOUND.into_iter().filter(|(param, _)| used(track, at, *param)).collect();
    knobs(table, track, device, session, color, &sound);
    let place: Vec<(usize, &str)> = PLACE.into_iter().filter(|(param, _)| used(track, at, *param)).collect();
    knobs(table, track, device, session, color, &place);
}

fn pick(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, param: usize, labels: &[&str]) {
    if choice(ui, track, device, param, labels, theme::violet()) {
        session.action_label = Some("Visualizer".into());
    }
}

fn used(track: &Track, at: usize, param: usize) -> bool {
    v::used(|index| track.devices[at].choice(index), param)
}

/// What the form drawn is, in a line.
fn about(device: &Device) -> &'static str {
    match device.choice(v::MODE) {
        v::WAVEFORM => "The wave of the last of the sound. A Trail is the waves before it, larger or smaller by the Drift",
        v::SPECTRUM => "How loud each pitch is, from Low to High",
        v::SCOPE if device.choice(v::FIGURE) == v::LOOPS => "The sound against itself a moment before: tones are loops",
        v::SCOPE => "The left side against the right: upright where they are the same",
        v::TERRAIN => "The spectrum now in front, and behind it as it was over the History",
        v::SPECTROGRAM => "The spectrum at every moment of the History, the latest at the right, or in the middle",
        v::SPARKS => "Thrown as the sound is loud, many at once by a hit; lows large, highs fine",
        _ => "As large as the sound is loud, with a ripple for each rise of it",
    }
}

/// Draws the frame it is drawn in and its handles over the picture on `canvas`, and sets what is
/// dragged. Gives what was done, by the name the history has for it.
fn handles(painter: &egui::Painter, graph: &egui::Response, canvas: Rect, track: &mut Track, device: Uid, beat: f64) -> Option<&'static str> {
    let of = |param: usize| value(track, device, param, beat);
    let middle = canvas.center() + vec2(of(v::X), -of(v::Y)) / 200.0 * canvas.size();
    let half = vec2(of(v::WIDTH), of(v::HEIGHT)) / 200.0 * canvas.size();
    let turn = egui::emath::Rot2::from_angle(of(v::ROTATION).to_radians());
    let corner = |x: f32, y: f32| middle + turn * vec2(x * half.x, y * half.y);
    if graph.hovered() || graph.dragged() {
        let corners = [corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0), corner(-1.0, -1.0)];
        painter.extend(egui::Shape::dashed_line(&corners, Stroke::new(1.0_f32, theme::select().gamma_multiply(0.6)), 4.0, 4.0));
    }
    // One larger than the picture is held where it is still in the graph.
    let held = graph.rect.shrink(6.0).clamp(corner(1.0, -1.0));
    let all = [Handle::new(Sets::Place, "Place", middle, theme::select()), Handle::new(Sets::Size, "Size", pos2(held.x, held.y), theme::select()).bends()];
    let (sets, to) = widgets::handles(painter, graph, &all).dragged()?;
    let (values, done) = match sets {
        Sets::Place => {
            let share = (to - canvas.center()) / canvas.size() * 200.0;
            ([(v::X, share.x), (v::Y, -share.y)], "Move Visualizer")
        }
        Sets::Size => {
            // Its corner as it was before it was turned.
            let share = turn.inverse() * (to - middle) / canvas.size() * 200.0;
            ([(v::WIDTH, share.x.abs()), (v::HEIGHT, share.y.abs())], "Size Visualizer")
        }
    };
    values.into_iter().for_each(|(param, value)| set(track, device, param, value));
    Some(done)
}
