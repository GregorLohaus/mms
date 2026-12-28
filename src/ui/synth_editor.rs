use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::devices::param_knob_labeled;
use super::filter_plot::{Drawn, RANGE, dropped};
use super::fx_editor::set;
use super::response::Response;
use super::theme;
use super::widgets::{self, Blocks, Handle, Table, handles};
use crate::audio::voices::EnvShape;
use crate::media_cache::MediaCache;
use crate::model::{ClipKind, MediaRef, ModSource, Modulator, ParamTarget, Project, Track, Uid, poly};
use crate::multiplayer::On;
use crate::session::Session;

/// The Polysynth's, four blocks to a row.
const WIDTH: f32 = 1197.0;
/// The block that adds an oscillator, beside those there are.
const ADD_W: f32 = 120.0;
const PREVIEW_H: f32 = 70.0;
/// How tall an oscillator's picture is, whatever it plays: a wavetable or drawn partials need the room.
const WAVE_H: f32 = 104.0;
/// How tall the modulation slots get before they scroll: two and a part of the next.
const SLOTS_H: f32 = 205.0;
fn osc_color(osc: usize) -> Color32 {
    [theme::accent(), theme::clip_loop(), theme::violet(), theme::solo()][osc % 4]
}

pub(super) fn value(track: &Track, device: Uid, index: usize, playhead: f64) -> f32 {
    track.device_value(device, index, playhead)
}

pub(super) fn knob(ui: &mut Ui, track: &mut Track, device: Uid, index: usize, label: &str, color: Color32, session: &mut Session) {
    param_knob_labeled(ui, track, ParamTarget::Device { device, param: index }, color, session, label);
}

/// `knobs` of `device` in cells across `table`: each a parameter, and what it goes by there.
pub(super) fn knobs<N: AsRef<str>>(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, color: Color32, knobs: &[(usize, N)]) {
    table.grid(knobs.len(), |ui, k| knob(ui, track, device, knobs[k].0, knobs[k].1.as_ref(), color, session));
}

pub(super) fn choice(ui: &mut Ui, track: &mut Track, device: Uid, index: usize, labels: &[&str], color: Color32) -> bool {
    let Some(param) = track.param_mut(ParamTarget::Device { device, param: index }) else { return false };
    let picked = widgets::choices(ui, labels, param.denormalize(param.value).round() as usize, color);
    if let Some(i) = picked {
        param.value = param.normalize(i as f32);
    }
    picked.is_some()
}

pub(super) fn toggle(ui: &mut Ui, track: &mut Track, device: Uid, index: usize, label: &str, color: Color32) {
    let Some(param) = track.param_mut(ParamTarget::Device { device, param: index }) else { return };
    let on = param.value >= 0.5;
    if widgets::segment_in(ui, on, label, color).clicked() {
        param.value = if on { 0.0 } else { 1.0 };
    }
}

fn line(painter: &egui::Painter, rect: Rect, values: &[f32], stroke: Stroke) {
    let n = values.len().max(2);
    let points: Vec<Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, v)| pos2(rect.left() + i as f32 / (n - 1) as f32 * rect.width(), rect.center().y - v.clamp(-1.0, 1.0) * rect.height() * 0.42))
        .collect();
    painter.add(Shape::line(points, stroke));
}

/// An oscillator's cycle as its warp makes it; Sync's spans its source's cycle, which it says.
fn wave_preview(painter: &egui::Painter, rect: Rect, picture: &crate::audio::synth::Picture, osc: usize, position: f32, color: Color32) {
    painter.line_segment([rect.left_center(), rect.right_center()], Stroke::new(1.0_f32, theme::grid_beat()));
    line(painter, rect.shrink2(vec2(10.0, 6.0)), &picture.cycle(osc, position as f64, 400), Stroke::new(1.8_f32, color));
    if let Some(source) = picture.synced_to(osc) {
        painter.text(rect.right_top() + vec2(-4.0, 2.0), Align2::RIGHT_TOP, format!("a cycle of Osc {}", source + 1), FontId::proportional(9.5), theme::text_dim());
    }
}

/// What an oscillator's or a pad's sample area says to do while it has none.
pub(super) const NO_SAMPLE: &str = "Drop a sample here or load one";

/// A sample's waveform across `rect`, a pixel column at a time; or, without one, `empty`: how to
/// give it one.
pub(super) fn waveform(painter: &egui::Painter, rect: Rect, buffer: Option<&crate::audio_data::AudioBuffer>, color: Color32, empty: &str) -> bool {
    let Some(b) = buffer else {
        widgets::placeholder(painter, rect, empty);
        return false;
    };
    let len = b.len() as f64;
    let mid = rect.center().y;
    for x in 0..rect.width() as usize {
        let a = x as f64 / rect.width() as f64 * len;
        let e = (x + 1) as f64 / rect.width() as f64 * len;
        if let Some([lo, hi]) = b.range(a, e) {
            let px = rect.left() + x as f32 + 0.5;
            painter.line_segment([pos2(px, mid - hi * rect.height() * 0.45), pos2(px, mid - lo * rect.height() * 0.45)], Stroke::new(1.0_f32, color));
        }
    }
    true
}

fn sample_preview(painter: &egui::Painter, rect: Rect, buffer: Option<&crate::audio_data::AudioBuffer>, start: f32, color: Color32) {
    if !waveform(painter, rect, buffer, color.gamma_multiply(0.8), NO_SAMPLE) {
        return;
    }
    let x = rect.left() + start * rect.width();
    painter.rect_filled(Rect::from_min_max(rect.min, pos2(x, rect.bottom())), 0.0, Color32::from_black_alpha(120));
    painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.5_f32, theme::select()));
}

/// Where grains are taken from, in fractions of the sound they are taken from: about where, how far to
/// either side, how long one is as it was heard there; and how many sound at once.
pub(super) struct GrainPlace {
    pub position: f32,
    pub spray: f32,
    pub length: f32,
    pub overlap: f32,
    /// Whether what is past one end of the sound is at the other: a sample goes round, what was heard
    /// doesn't.
    pub wraps: bool,
}

/// What the grains of `device`'s oscillator `osc` were last doing, while they sound.
pub(super) fn grains_of(session: &Session, device: Uid, osc: usize) -> Option<crate::audio::grains::GrainView> {
    session.grains.get(&(device, osc)).filter(|(_, when)| when.elapsed().as_secs_f32() < 0.25).map(|(view, _)| *view)
}

/// What grains do, over a picture of the sound: where they are taken from (Spray either side of the
/// Position, or of where they have got to while they play), and, while they play, each one sounding
/// as the stretch it reads, shaped by its window and as bright as its window is loud, with where it
/// has got to. Silent, one grain's length shows at the Position, and how many overlap.
pub(super) fn grain_picture(painter: &egui::Painter, rect: Rect, place: &GrainPlace, view: Option<&crate::audio::grains::GrainView>, color: Color32) {
    let x = |f: f32| rect.left() + f * rect.width();
    let centre = view.map_or(place.position, |v| v.scan);
    let (from, to) = (centre - place.spray, centre + place.spray);
    let band = |a: f32, b: f32| painter.rect_filled(Rect::from_min_max(pos2(x(a.max(0.0)), rect.top()), pos2(x(b.min(1.0)), rect.bottom())), 0.0, color.gamma_multiply(0.12));
    band(from, to);
    if from < 0.0 && place.wraps {
        band(from + 1.0, 1.0);
    }
    if to > 1.0 && place.wraps {
        band(0.0, to - 1.0);
    }
    painter.line_segment([pos2(x(place.position), rect.top()), pos2(x(place.position), rect.bottom())], Stroke::new(1.5_f32, theme::select()));
    // A grain: its window over the stretch it reads, standing on the bottom.
    let hump = |a: f32, b: f32, height: f32, fill: Color32, stroke: Stroke| {
        let points: Vec<_> = (0..=24)
            .map(|k| {
                let t = k as f32 / 24.0;
                let w = 0.5 - 0.5 * (std::f32::consts::TAU * t).cos();
                pos2(x(a + (b - a) * t).clamp(rect.left(), rect.right()), rect.bottom() - w * height)
            })
            .collect();
        painter.add(Shape::convex_polygon(points.clone(), fill, Stroke::NONE));
        painter.add(Shape::line(points, stroke));
    };
    let tall = rect.height() * 0.8;
    match view {
        Some(view) => {
            for g in &view.grains[..view.count] {
                hump(g.from, g.to, tall * (0.35 + 0.65 * g.level), color.gamma_multiply(0.05 + 0.25 * g.level), Stroke::new(1.0_f32, color.gamma_multiply(0.3 + 0.7 * g.level)));
                let head = x(g.at);
                if (rect.left()..=rect.right()).contains(&head) {
                    painter.line_segment([pos2(head, rect.bottom()), pos2(head, rect.bottom() - tall * g.level)], Stroke::new(1.5_f32, color));
                }
            }
            let scan = x(view.scan);
            painter.line_segment([pos2(scan, rect.top()), pos2(scan, rect.bottom())], Stroke::new(1.0_f32, color.gamma_multiply(0.8)));
            painter.text(rect.left_top() + vec2(4.0, 3.0), Align2::LEFT_TOP, format!("{} sounding", view.count), FontId::proportional(10.0), theme::text_dim());
        }
        None => {
            hump(place.position, place.position + place.length, tall * 0.6, color.gamma_multiply(0.15), Stroke::new(1.0_f32, color.gamma_multiply(0.7)));
            painter.text(rect.left_top() + vec2(4.0, 3.0), Align2::LEFT_TOP, format!("{:.0} at once", place.overlap), FontId::proportional(10.0), theme::text_dim());
        }
    }
}

/// An envelope's picture, its stages to drag: each has as much of the width for its time as its knob has
/// of its turn, so that short ones are seen beside long ones. `fields` are its attack, hold, decay,
/// sustain, release and curve.
fn envelope(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, fields: [usize; 6], color: Color32) {
    /// How much of the width a stage has at its longest, and the top of one that isn't held.
    const STAGE: f32 = 0.22;
    const TOP: f32 = 10.0;
    let [a, h, d, s, r, c] = fields;
    let (painter, graph) = table.graph("Envelope", PREVIEW_H, Sense::drag());
    let rect = graph.rect.shrink(8.0);
    let playhead = session.transport.playhead;
    let turn = |track: &mut Track, index: usize| {
        let real = value(track, device, index, playhead);
        track.param_mut(ParamTarget::Device { device, param: index }).map_or(0.0, |p| p.normalize(real))
    };
    let [ta, th, td, ts, tr] = [a, h, d, s, r].map(|index| turn(track, index));
    let long = rect.width() * STAGE;
    let shape = EnvShape::new(1.0, 0.0, 1.0, ts as f64, 1.0, (value(track, device, c, playhead) / 100.0).clamp(-1.0, 1.0) as f64, false);
    let y = |level: f32| rect.bottom() - level * rect.height();
    let peak = rect.left() + ta * long;
    let held = peak + TOP + th * long;
    let down = held + td * long;
    let off = down + rect.width() * (1.0 - 4.0 * STAGE) - TOP;
    let over = off + tr * long;
    let bent = |from: f32, to: f32, level: &dyn Fn(f64) -> f64| (0..=24).map(|i| i as f32 / 24.0).map(|x| pos2(from + (to - from) * x, y(level(x as f64) as f32))).collect::<Vec<_>>();
    let mut points = bent(rect.left(), peak, &|x| shape.rise(x));
    points.extend(bent(held, down, &|x| ts as f64 + (1.0 - ts as f64) * shape.fall(x)));
    points.extend(bent(off, over, &|x| ts as f64 * shape.fall(x)));
    for pair in points.windows(2) {
        painter.add(Shape::convex_polygon(vec![pair[0], pair[1], pos2(pair[1].x, rect.bottom()), pos2(pair[0].x, rect.bottom())], color.gamma_multiply(0.12), Stroke::NONE));
    }
    points.push(rect.right_bottom());
    painter.add(Shape::line(points, Stroke::new(1.6_f32, color)));
    let grips = [
        Handle::new(a, "Attack", pos2(peak, y(1.0)), color),
        Handle::new(d, "Decay and Sustain", pos2(down, y(ts)), color),
        Handle::new(h, "Hold", pos2(held, y(1.0)), color),
        Handle::new(r, "Release", pos2(over, y(0.0)), color),
    ];
    if let Some((stage, to)) = handles(&painter, &graph, &grips).dragged() {
        let from = if stage == a { rect.left() } else if stage == h { peak + TOP } else if stage == d { held } else { off };
        let mut turn_to = |index: usize, to: f32| {
            if let Some(p) = track.param_mut(ParamTarget::Device { device, param: index }) {
                p.value = to.clamp(0.0, 1.0);
            }
        };
        turn_to(stage, (to.x - from) / long);
        if stage == d {
            turn_to(s, (rect.bottom() - to.y) / rect.height());
        }
        session.action_label = Some("Envelope".into());
    }
}

/// A row that loads an audio file into a device: a button that picks one, asking for it as `title`
/// (`hint` says what for), and the name of the one it has. Gives the one picked.
pub(super) fn load_row(table: &mut Table<'_>, title: &str, hint: &str, loaded: Option<&MediaRef>) -> Option<PathBuf> {
    picked_row(table, hint, loaded, || super::media::pick(ClipKind::Audio, title))
}

/// The same for a sample that may be a film, whose picture its track shows as it is played.
pub(super) fn film_row(table: &mut Table<'_>, title: &str, hint: &str, loaded: Option<&MediaRef>) -> Option<PathBuf> {
    picked_row(table, hint, loaded, || super::media::pick_sample(title))
}

fn picked_row(table: &mut Table<'_>, hint: &str, loaded: Option<&MediaRef>, pick: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    table.line(|ui| {
        let picked = widgets::segment(ui, false, "Load…").on_hover_text(hint).clicked().then(pick).flatten();
        let name = loaded.and_then(|m| m.path.as_deref()).and_then(|p| p.file_name()).map_or("Nothing loaded".into(), |n| n.to_string_lossy());
        widgets::note_cell(ui, name);
        picked
    })
}

fn load_sample(track: &mut Track, device: Uid, osc: usize, path: PathBuf, session: &mut Session) {
    if let Some(d) = track.devices.iter_mut().find(|d| d.id == device) {
        d.load_oscillator_sample(osc, path);
        session.action_label = Some("Load Sample".into());
    }
}

/// A choice shown as a drop-down, for the long lists, filling the rest of its row.
pub(super) fn combo(ui: &mut Ui, track: &mut Track, device: Uid, index: usize) -> bool {
    let Some(param) = track.param_mut(ParamTarget::Device { device, param: index }) else { return false };
    let current = (param.denormalize(param.value).round().max(0.0) as usize).min(param.labels.len().saturating_sub(1));
    let mut chosen = current;
    widgets::Dropdown::new(("poly_combo", device, index)).show_value(ui, &mut chosen, param.labels.iter().cloned().enumerate());
    if chosen != current {
        param.value = param.normalize(chosen as f32);
        return true;
    }
    false
}

/// The row a device picks its scale in: one of `scale::choices` by the parameter `scale`, and for one of
/// its own the root by `root`. True where another was picked.
pub(super) fn scale_row(table: &mut Table<'_>, track: &mut Track, device: Uid, [scale, root]: [usize; 2], playhead: f64) -> bool {
    table.row("Scale", |ui| {
        if value(track, device, scale, playhead).round() < 2.0 {
            return combo(ui, track, device, scale);
        }
        let mut changed = false;
        widgets::columns(ui, 2, |ui, k| changed |= combo(ui, track, device, if k == 0 { scale } else { root }));
        changed
    })
}

/// Switches the first free slot (of `count` from `base`, `params` apart, the `on` field) on.
fn add_slot(track: &mut Track, device: Uid, base: usize, count: usize, params: usize, on: usize) -> bool {
    for k in 0..count {
        if let Some(p) = track.param_mut(ParamTarget::Device { device, param: base + k * params + on }) && p.value < 0.5 {
            p.value = 1.0;
            return true;
        }
    }
    false
}

/// The Additive oscillators' drawn table: a level for each partial, drawn as automation is.
fn partials_editor(ui: &mut Ui, track: &mut Track, device: Uid, rect: Rect, color: Color32) -> bool {
    use super::automation::{Lane, edit_points};
    use super::axis::TimeAxis;
    let painter = ui.painter_at(rect);
    let columns = poly::PARTIALS;
    for k in 0..=columns {
        let x = rect.left() + k as f32 / columns as f32 * rect.width();
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0_f32, if k % 4 == 0 { theme::grid_beat() } else { theme::grid_sub() }));
    }
    let Some(d) = track.devices.iter_mut().find(|d| d.id == device) else { return false };
    let Some(cycle) = d.cycle.as_mut() else { return false };
    let mut axis = TimeAxis::new(rect.width() / cycle.length.max(1.0) as f32);
    axis.left = rect.left();
    let lane = Lane { span: (0.0, 1.0), bars: None, step: None, beats: (0.0, cycle.length), fill: true, adds: true };
    let level = crate::model::Param::new("Level", 0.0, 100.0, 0.0, "%");
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    edit_points(&mut child, rect, ui.id().with(("partials", device)), &mut cycle.points, &level, &axis, crate::session::Snap::Off, color, &lane, true).changed()
}

/// One oscillator's block: what it plays, drawn, with how it is tuned, spread, shaped and sent on.
fn oscillator(row: &mut Blocks<'_>, track: &mut Track, device: Uid, osc: usize, session: &mut Session, media: &mut MediaCache) {
    let color = osc_color(osc);
    let playhead = session.transport.playhead;
    let v = |track: &Track, field: usize| value(track, device, poly::osc(osc, field), playhead);
    let mut loaded = None;
    let block = row.block(|table| {
        let of_osc = |knobs: &[(usize, &'static str)]| knobs.iter().map(|(field, name)| (poly::osc(osc, *field), *name)).collect::<Vec<_>>();
        table.heading_with(&format!("Osc {}", osc + 1), |ui| {
            if widgets::segment(ui, false, "×").on_hover_text("Remove this oscillator (switch it off)").clicked()
                && let Some(p) = track.param_mut(ParamTarget::Device { device, param: poly::osc(osc, poly::ON) })
            {
                p.value = 0.0;
                session.action_label = Some("Remove Oscillator".into());
            }
        });
        table.line(|ui| choice(ui, track, device, poly::osc(osc, poly::MODE), &poly::MODES, color));
        let mode = v(track, poly::MODE).round() as usize;
        let sample = track.devices.iter().find(|d| d.id == device).and_then(|d| d.samples.get(osc).cloned().flatten());
        let buffer = sample.as_ref().and_then(|m| m.path.as_deref()).and_then(|p| media.audio(p));
        let table_a = v(track, poly::TABLE).round() as usize;
        let from_sample = table_a == poly::SAMPLE_TABLE || v(track, poly::TABLE_B).round() as usize == poly::SAMPLE_TABLE;
        // Every oscillator as the picture reads it, since a warp draws another's wave into this one.
        let count = track.devices.iter().find(|d| d.id == device).map_or(0, |d| d.params.len());
        let params: Vec<f32> = (0..count).map(|i| value(track, device, i, playhead)).collect();
        let sampled: Vec<Option<Arc<crate::audio::synth::Table>>> = (0..poly::OSC_COUNT)
            .map(|o| {
                let field = |f: usize| params.get(poly::osc(o, f)).map_or(0, |v| v.round() as usize);
                if field(poly::MODE) != 1 || (field(poly::TABLE) != poly::SAMPLE_TABLE && field(poly::TABLE_B) != poly::SAMPLE_TABLE) {
                    return None;
                }
                let media_file = track.devices.iter().find(|d| d.id == device).and_then(|d| d.samples.get(o).cloned().flatten());
                media_file.and_then(|m| m.path.as_deref().and_then(|p| media.audio(p))).map(|b| crate::audio::synth::ensure_sample_table(&b))
            })
            .collect();
        let cycle = track.devices.iter().find(|d| d.id == device).and_then(|d| d.cycle.clone());
        let picture = crate::audio::synth::Picture::new(&params, std::array::from_fn(|o| sampled[o].as_deref()), cycle.as_ref());
        let (painter, graph) = table.graph("Wave", WAVE_H, Sense::hover());
        let rect = graph.rect;
        match mode {
            poly::SAMPLE => sample_preview(&painter, rect.shrink(4.0), buffer.as_deref(), v(track, poly::POSITION) / 100.0, color),
            poly::GRANULAR => {
                let view = grains_of(session, device, osc);
                graph.on_hover_text("Grains are taken from the shaded stretch: Spray either side of the Position (the bright line), moving with Scan while it plays. Each grain sounding is drawn over the stretch of the sample it reads, as bright as it is loud, with a line where it has got to.");
                let rect = rect.shrink(4.0);
                if waveform(&painter, rect, buffer.as_deref(), color.gamma_multiply(if view.is_some() { 0.35 } else { 0.6 }), NO_SAMPLE) {
                    let (size, frames) = (v(track, poly::GRAIN_SIZE) / 1000.0, buffer.as_ref().map_or(1, |b| b.len().max(1)) as f32);
                    let place = GrainPlace {
                        position: v(track, poly::POSITION) / 100.0,
                        spray: v(track, poly::GRAIN_SPRAY) / 100.0,
                        length: size * buffer.as_ref().map_or(0, |b| b.rate) as f32 / frames,
                        overlap: (v(track, poly::GRAIN_DENSITY) * size).clamp(1.0, crate::audio::grains::GRAINS as f32),
                        wraps: true,
                    };
                    grain_picture(&painter, rect, &place, view.as_ref(), color);
                }
            }
            poly::ADDITIVE => {
                // The partials drawn in the top, the wave they make under them.
                let (top, bottom) = (Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + rect.height() * 0.62)), Rect::from_min_max(pos2(rect.left(), rect.top() + rect.height() * 0.62), rect.max));
                wave_preview(&painter, bottom, &picture, osc, v(track, poly::POSITION) / 100.0, color.gamma_multiply(0.7));
                if partials_editor(table.ui(), track, device, top.shrink2(vec2(2.0, 2.0)), color) {
                    session.action_label = Some("Draw Partials".into());
                }
                painter.text(top.left_top() + vec2(4.0, 2.0), Align2::LEFT_TOP, "partials 1 to 32: draw their levels", FontId::proportional(9.0), theme::text_dim());
            }
            1 => {
                let frames = match (&sampled[osc], from_sample) {
                    (Some(t), _) => picture.frames(osc, t.frames(), 128),
                    (None, true) => Vec::new(),
                    (None, false) => picture.frames(osc, 16, 128),
                };
                if frames.is_empty() {
                    widgets::placeholder(&painter, rect, "Drop a sample here or load one to build a wavetable");
                } else {
                    super::wavetable::paint(&painter, rect.shrink(2.0), frames, v(track, poly::POSITION) / 100.0, color);
                }
            }
            _ => wave_preview(&painter, rect, &picture, osc, v(track, poly::POSITION) / 100.0, color),
        }
        match mode {
            0 => {
                table.line(|ui| choice(ui, track, device, poly::osc(osc, poly::WAVE), &poly::WAVES, color));
            }
            1 => {
                table.row("Table", |ui| combo(ui, track, device, poly::osc(osc, poly::TABLE)));
                table.row("Morph to", |ui| combo(ui, track, device, poly::osc(osc, poly::TABLE_B)));
                if from_sample {
                    loaded = load_row(table, "Load sample for the wavetable", "An audio file to make the wavetable of, or drop one on the oscillator", sample.as_ref());
                }
            }
            poly::ADDITIVE => {}
            _ => loaded = load_row(table, "Load sample", "An audio file to play, or drop one on the oscillator", sample.as_ref()),
        }
        let wave = v(track, poly::WAVE).round() as usize;
        let position = match mode {
            0 if wave == 4 => Some("Width"),
            0 | poly::ADDITIVE => None,
            poly::SAMPLE => Some("Start"),
            _ => Some("Position"),
        };
        let mut shown: Vec<(usize, &'static str)> = position.map(|label| (poly::POSITION, label)).into_iter().collect();
        if mode == 1 {
            shown.extend([(poly::MORPH, "Morph"), (poly::FORMANT, "Formant")]);
        }
        if mode == poly::ADDITIVE {
            shown.extend([(poly::HARMONICS, "Partials"), (poly::TILT, "Tilt"), (poly::ODD_EVEN, "Odd/Even"), (poly::STRETCH, "Stretch")]);
        }
        shown.extend([(poly::OCTAVE, "Octave"), (poly::SEMI, "Semi"), (poly::FINE, "Fine"), (poly::LEVEL, "Level"), (poly::PAN, "Pan"), (poly::OSC_DRIVE, "Drive")]);
        if mode == poly::SAMPLE || mode == poly::GRANULAR {
            shown.push((poly::ROOT, "Root"));
        }
        knobs(table, track, device, session, color, &of_osc(&shown));
        table.heading_with("Unison", |ui| choice(ui, track, device, poly::osc(osc, poly::PHASE), &poly::PHASES, color));
        knobs(table, track, device, session, color, &of_osc(&[(poly::UNISON, "Voices"), (poly::DETUNE, "Detune"), (poly::WIDTH, "Width"), (poly::BLEND, "Blend")]));
        if mode == poly::GRANULAR {
            table.heading("Grains");
            knobs(table, track, device, session, color, &of_osc(&[(poly::GRAIN_SIZE, "Size"), (poly::GRAIN_DENSITY, "Density"), (poly::GRAIN_SPRAY, "Spray"), (poly::GRAIN_SCAN, "Scan"), (poly::GRAIN_JITTER, "Jitter")]));
        }
        if mode < poly::SAMPLE {
            // Warps reshape a Classic or Wavetable wave; FM, Sync and Ring take another oscillator.
            table.heading("Warp");
            table.line(|ui| choice(ui, track, device, poly::osc(osc, poly::WARP), &poly::WARPS, color));
            let warp = v(track, poly::WARP).round() as usize;
            if warp > 0 {
                knobs(table, track, device, session, color, &of_osc(&[(poly::WARP_AMOUNT, "Amount")]));
                if matches!(warp, 1 | 2 | poly::RING) {
                    table.row(match warp { 1 => "Modulated by", 2 => "Synced to", _ => "Rung by" }, |ui| choice(ui, track, device, poly::osc(osc, poly::WARP_SOURCE), &poly::SOURCES, color));
                }
            }
        }
        if mode == poly::SAMPLE {
            table.row("Loop", |ui| toggle(ui, track, device, poly::osc(osc, poly::LOOP_SAMPLE), "⟲", color));
        }
        table.heading_with("To", |ui| choice(ui, track, device, poly::osc(osc, poly::TO), &poly::DESTINATIONS, color));
    });
    if let Some(path) = loaded.or(widgets::file_drop(&block, color)) {
        load_sample(track, device, osc, path, session);
    }
}

/// An envelope's block: its picture and its times, with its hold and curve, and whether it repeats
/// where it can (`repeats`).
#[allow(clippy::too_many_arguments)]
pub(super) fn envelope_block(row: &mut Blocks<'_>, track: &mut Track, device: Uid, session: &mut Session, name: &str, fields: [usize; 6], repeats: Option<usize>, color: Color32, note: &str) {
    let [a, h, d, s, r, c] = fields;
    row.block(|table| {
        table.heading_with(name, |ui| {
            if let Some(l) = repeats {
                toggle(ui, track, device, l, "Loop", color);
            }
        });
        envelope(table, track, device, session, fields, color);
        knobs(table, track, device, session, color, &[(a, "Attack"), (h, "Hold"), (d, "Decay"), (s, "Sustain"), (r, "Release"), (c, "Curve")]);
        table.explain(note);
    });
}

/// What a filter is, and what it does to each frequency, with a dot for its cutoff and resonance:
/// `fields` are its kind and those two, `mix` how much of it is heard.
pub(super) fn filter_graph(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, fields: [usize; 3], mix: f32, color: Color32) {
    let [kind, cutoff, reso] = fields;
    table.line(|ui| combo(ui, track, device, kind));
    let playhead = session.transport.playhead;
    let v = |index: usize| value(track, device, index, playhead);
    let drawn = Drawn { kind: v(kind).round() as usize, cutoff: v(cutoff), resonance: v(reso) / 100.0, mix, rate: session.tap_rate };
    let (painter, response) = table.graph("Response", PREVIEW_H, Sense::drag());
    drawn.paint(&painter, &Response::new(&painter, response.rect, RANGE), Stroke::new(1.6_f32, color));
    if let Some((_, pos)) = handles(&painter, &response, &[Handle::new(cutoff, "Cutoff and Resonance", drawn.dot(response.rect), color)]).dragged() {
        let (hz, resonance) = dropped(response.rect, pos);
        set(track, device, cutoff, hz);
        set(track, device, reso, resonance * 100.0);
        session.action_label = Some("Filter".into());
    }
}

fn filter_block(row: &mut Blocks<'_>, track: &mut Track, device: Uid, session: &mut Session, second: bool) {
    let color = theme::accent();
    let (kind, cutoff, reso, track_i, env) = if second { (poly::FILTER2, poly::CUTOFF2, poly::RESONANCE2, poly::KEY_TRACK2, poly::FILTER_ENV2) } else { (poly::FILTER, poly::CUTOFF, poly::RESONANCE, poly::KEY_TRACK, poly::FILTER_ENV) };
    row.block(|table| {
        table.heading_with(if second { "Filter 2" } else { "Filter 1" }, |ui| {
            if second {
                choice(ui, track, device, poly::ROUTING, &poly::ROUTINGS, color);
            }
        });
        filter_graph(table, track, device, session, [kind, cutoff, reso], 1.0, color);
        let mut shown = vec![(cutoff, "Cutoff"), (reso, "Reso"), (track_i, "Key Track"), (env, "Env Amt")];
        if !second {
            shown.extend([(poly::DRIVE, "Drive"), (poly::FILTER_VEL, "Env Vel"), (poly::ENV_PITCH, "Env Pitch")]);
        }
        knobs(table, track, device, session, color, &shown);
        let note = if second { "Series runs the first filter into this one; Parallel adds them. Each oscillator's To picks its filter" } else { "Env Amt is the filter envelope's reach, Env Vel how much velocity scales it, Env Pitch how far it moves the pitch" };
        table.explain(note);
    });
}

fn lfo_block(row: &mut Blocks<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    let color = theme::violet();
    let playhead = session.transport.playhead;
    let on: Vec<usize> = (0..poly::LFO_COUNT).filter(|&l| value(track, device, poly::lfo(l, poly::LFO_ON), playhead) >= 0.5).collect();
    row.block(|table| {
        let tab = egui::Id::new(("poly_lfo_tab", device));
        let chosen = table.ui().data(|d| d.get_temp::<usize>(tab)).filter(|l| on.contains(l)).or(on.first().copied());
        table.heading_with("LFOs", |ui| {
            if on.len() < poly::LFO_COUNT && widgets::segment_in(ui, false, "+ LFO", color).on_hover_text("Add an LFO: each note's own, starting with it").clicked() {
                for l in 0..poly::LFO_COUNT {
                    if let Some(p) = track.param_mut(ParamTarget::Device { device, param: poly::lfo(l, poly::LFO_ON) })
                        && p.value < 0.5
                    {
                        p.value = 1.0;
                        ui.data_mut(|d| d.insert_temp(tab, l));
                        session.action_label = Some("Add LFO".into());
                        break;
                    }
                }
            }
        });
        let Some(l) = chosen else {
            table.note("No LFOs: add one to move the pitch, the cutoff, a pulse's width or the level, or to map in the modulation slots");
            return;
        };
        // A tab for each, the chosen one's settings under them, and a cross that removes it.
        table.line(|ui| {
            if widgets::at_end(ui, |ui| widgets::segment(ui, false, "×").on_hover_text(format!("Remove LFO {}", l + 1))).clicked()
                && let Some(p) = track.param_mut(ParamTarget::Device { device, param: poly::lfo(l, poly::LFO_ON) })
            {
                p.value = 0.0;
                session.action_label = Some("Remove LFO".into());
            }
            for &k in &on {
                if widgets::segment_in(ui, k == l, format!("LFO {}", k + 1), color).clicked() {
                    ui.data_mut(|d| d.insert_temp(tab, k));
                }
            }
        });
        table.line(|ui| choice(ui, track, device, poly::lfo(l, poly::LFO_SHAPE), &poly::LFO_SHAPES, color));
        table.row("Sync", |ui| combo(ui, track, device, poly::lfo(l, poly::LFO_SYNC)));
        let of_lfo = [(poly::LFO_RATE, "Rate"), (poly::LFO_DELAY, "Delay"), (poly::LFO_TRACK, "Key Track"), (poly::LFO_PITCH, "Pitch"), (poly::LFO_CUTOFF, "Cutoff"), (poly::LFO_POSITION, "Position"), (poly::LFO_LEVEL, "Level")];
        knobs(table, track, device, session, color, &of_lfo.map(|(field, name)| (poly::lfo(l, field), name)));
        table.explain("Each starts with its note and comes in over its Delay; Sync sets its rate as a note value. The modulation slots can map it anywhere");
    });
}

fn modulation_block(row: &mut Blocks<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    let color = theme::violet();
    let playhead = session.transport.playhead;
    row.block(|table| {
        table.heading_with("Modulation", |ui| {
            if widgets::segment_in(ui, false, "+ Slot", color).on_hover_text("Map a source to a target: the first free slot takes LFO 1").clicked() {
                // A slot is free while its source is Off (the first of the choices).
                for m in 0..poly::MOD_COUNT {
                    if let Some(p) = track.param_mut(ParamTarget::Device { device, param: poly::slot(m, poly::MOD_SOURCE) })
                        && p.denormalize(p.value).round() == 0.0
                    {
                        p.value = p.normalize(1.0);
                        session.action_label = Some("Add Modulation".into());
                        break;
                    }
                }
            }
        });
        let mut any = false;
        table.scrolling("slots", SLOTS_H, |table| for m in 0..poly::MOD_COUNT {
            if value(track, device, poly::slot(m, poly::MOD_SOURCE), playhead) < 0.5 {
                continue;
            }
            any = true;
            table.line(|ui| {
                widgets::columns(ui, 2, |ui, k| {
                    if k == 1 {
                        widgets::arrow_cell(ui);
                    }
                    combo(ui, track, device, poly::slot(m, if k == 0 { poly::MOD_SOURCE } else { poly::MOD_TARGET }));
                });
            });
            knobs(table, track, device, session, color, &[(poly::slot(m, poly::MOD_AMOUNT), "Amount")]);
        });
        let note = if any { "Each moves its target by its Amount of the target's range (two octaves for a pitch), for its own note" } else { "No slots mapped: LFOs, envelopes, velocity, key, pressure, timbre, a random value or a macro can move most knobs, per note" };
        table.explain(note);
    });
}

fn polysynth_body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, media: &mut MediaCache) {
    table.set_width(WIDTH);
    let playhead = session.transport.playhead;
    table.blocks(poly::OSC_COUNT, |row| {
        let on: Vec<usize> = (0..poly::OSC_COUNT).filter(|&osc| value(track, device, poly::osc(osc, poly::ON), playhead) >= 0.5).collect();
        for &osc in &on {
            oscillator(row, track, device, osc, session, media);
        }
        if on.len() < poly::OSC_COUNT {
            let mut add = false;
            row.block_of(ADD_W, |table| add = table.button("+ Oscillator", true).on_hover_text("Add an oscillator: the first free one switched on").clicked());
            if add && add_slot(track, device, poly::OSC_BASE, poly::OSC_COUNT, poly::OSC_PARAMS, poly::ON) {
                session.action_label = Some("Add Oscillator".into());
            }
        }
    });
    table.blocks(4, |row| {
        filter_block(row, track, device, session, false);
        filter_block(row, track, device, session, true);
        let amp = theme::solo();
        envelope_block(row, track, device, session, "Amp envelope", [poly::ATTACK, poly::HOLD, poly::DECAY, poly::SUSTAIN, poly::RELEASE, poly::CURVE], Some(poly::LOOP), amp, "Curve bends the stages: toward a fast start below zero, a slow one above; Loop repeats the attack and decay while the note is held");
        envelope_block(row, track, device, session, "Filter envelope", [poly::F_ATTACK, poly::F_HOLD, poly::F_DECAY, poly::F_SUSTAIN, poly::F_RELEASE, poly::F_CURVE], Some(poly::F_LOOP), theme::accent(), "Moves both filters by their Env Amt, and the pitch by Env Pitch");
    });
    table.blocks(4, |row| {
        envelope_block(row, track, device, session, "Mod envelope", [poly::M_ATTACK, poly::M_HOLD, poly::M_DECAY, poly::M_SUSTAIN, poly::M_RELEASE, poly::M_CURVE], Some(poly::M_LOOP), theme::violet(), "A third envelope for the modulation slots: an FM push that fades, a pitch blip, a warp that opens");
        lfo_block(row, track, device, session);
        modulation_block(row, track, device, session);
        let extra = theme::clip_loop();
        row.block(|table| {
            table.heading_with("Noise", |ui| choice(ui, track, device, poly::NOISE_TYPE, &poly::NOISES, extra));
            knobs(table, track, device, session, extra, &[(poly::NOISE_LEVEL, "Level"), (poly::NOISE_COLOR, "Color"), (poly::NOISE_DECAY, "Decay"), (poly::NOISE_SUSTAIN, "Sustain")]);
            table.heading_with("To", |ui| choice(ui, track, device, poly::NOISE_TO, &poly::DESTINATIONS, extra));
            table.heading_with("Sub", |ui| choice(ui, track, device, poly::SUB_WAVE, &poly::SUB_WAVES, extra));
            table.row("Octave", |ui| choice(ui, track, device, poly::SUB_OCTAVE, &poly::SUB_OCTAVES, extra));
            knobs(table, track, device, session, extra, &[(poly::SUB_LEVEL, "Level")]);
            table.explain("Noise has its own decay to its sustain under the amp envelope, Color from dark to bright; the sub sits under the note, into Filter 1");
        });
    });
    table.blocks(4, |row| {
        let play = theme::clip_loop();
        row.block(|table| {
            table.heading_with("Arpeggiator", |ui| toggle(ui, track, device, poly::ARP, "On", play));
            table.row("Mode", |ui| combo(ui, track, device, poly::ARP_MODE));
            table.row("Rate", |ui| combo(ui, track, device, poly::ARP_RATE));
            knobs(table, track, device, session, play, &[(poly::ARP_OCTAVES, "Octaves"), (poly::ARP_GATE, "Gate")]);
            table.heading("Chord");
            table.line(|ui| combo(ui, track, device, poly::CHORD));
            table.explain("The arpeggiator steps through the held keys on the song's beat, or from the first one while the song is stopped, as the Arpeggiator does; a chord plays its notes with every key (the arpeggiator steps through them too)");
        });
        let fx = theme::text_dim();
        row.block(|table| {
            table.heading_with("Delay", |ui| choice(ui, track, device, poly::DELAY_MODE, &crate::model::delay::MODES, fx));
            table.row("Time", |ui| combo(ui, track, device, poly::DELAY_DIVISION));
            knobs(table, track, device, session, fx, &[(poly::DELAY_FEEDBACK, "Feedback"), (poly::DELAY_MIX, "Mix")]);
            table.heading("Reverb");
            knobs(table, track, device, session, fx, &[(poly::REVERB_SIZE, "Size"), (poly::REVERB_DECAY, "Decay"), (poly::REVERB_DAMPING, "Damping"), (poly::REVERB_MIX, "Mix")]);
            table.heading("Chorus");
            knobs(table, track, device, session, fx, &[(poly::CHORUS, "Amount"), (poly::CHORUS_RATE, "Rate")]);
            table.explain("After the voices, so a preset carries its space: the Delay and Reverb devices' sound, at these settings");
        });
        let pitch = theme::violet();
        row.block(|table| {
            table.heading("Pitch");
            tuning(table, track, device, session, poly::TUNING);
            knobs(table, track, device, session, pitch, &[(poly::TUNING_ROOT, "Root"), (poly::DRIFT, "Drift")]);
            table.heading("Macros");
            let macros: Vec<(usize, String)> = (0..poly::MACRO_COUNT).map(|m| (poly::MACRO_BASE + m, format!("Macro {}", m + 1))).collect();
            knobs(table, track, device, session, pitch, &macros);
            table.explain("Drift wanders each note from true by its own random amount. Macros move whatever the modulation slots map them to; automate them or map MPE to them");
        });
        let out = theme::text_dim();
        row.block(|table| {
            table.heading_with("Output", |ui| choice(ui, track, device, poly::VOICES, &poly::VOICE_MODES, out));
            knobs(table, track, device, session, out, &[(poly::VOLUME, "Volume"), (poly::VELOCITY, "Velocity"), (poly::GLIDE, "Glide")]);
            table.explain("Mono plays one note at a time, each starting afresh; Legato slides a held note into the next (Glide sets how fast) without starting over");
            mpe(table, track, device, session);
            table.explain("Right-click a knob to automate it. Drop audio files from the browser onto an oscillator to sample them.");
        });
    });
}

/// The tuning a device plays in, its parameter `index`, and a scale file to read one from.
pub(super) fn tuning(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, index: usize) {
    table.row("Tuning", |ui| combo(ui, track, device, index));
    table.line(|ui| {
        if widgets::segment(ui, false, "Load scale…").on_hover_text("A Scala .scl file: its degrees from the root").clicked()
            && let Some(path) = crate::platform::file_dialog().add_filter("Scala scale", &["scl"]).set_title("Load scale").pick_file()
            && let Ok(text) = std::fs::read_to_string(&path)
            && let Some(tuning) = crate::model::Tuning::parse_scl(&path.file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned()), &text)
            && let Some(d) = track.devices.iter_mut().find(|d| d.id == device)
        {
            d.tuning = Some(tuning);
            if let Some(p) = d.params.get_mut(index) {
                p.value = p.normalize(poly::SCALE_FILE as f32);
            }
            session.action_label = Some("Load Scale".into());
        }
        let name = track.devices.iter().find(|d| d.id == device).and_then(|d| d.tuning.as_ref()).map_or("No scale file".to_string(), |t| format!("{} ({} notes)", t.name, t.cents.len()));
        widgets::note_cell(ui, name);
    });
}

/// What each note's pressure, timbre (CC 74) and pitch bend move, from an MPE controller or the
/// curves drawn over the notes in the note editor: a modulator of each, mapped as any, its button
/// starting it mapping (adding it the first time).
pub(super) fn mpe(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    table.heading("MPE");
    table.line(|ui| {
        widgets::segments(ui, |ui| {
            for source in [ModSource::Pressure, ModSource::Timbre, ModSource::Pitch] {
                let Some(d) = track.devices.iter().position(|d| d.id == device) else { return };
                let found = track.devices[d].modulators.iter().position(|m| m.source == source);
                let m = found.unwrap_or(track.devices[d].modulators.len());
                let mapping = session.mapping == Some((device, m));
                let count = found.map_or(0, |m| track.devices[d].modulators[m].targets.len());
                let label = if count > 0 { format!("{} · {count}", source.label()) } else { source.label().to_string() };
                let hover = format!("Map what each note's {} moves: click knobs to map or unmap them, Alt-drag one to set how far", source.label().to_lowercase());
                if widgets::segment_in(ui, mapping, label, super::modulators::color(m)).on_hover_text(hover).clicked() {
                    if found.is_none() {
                        track.devices[d].add_modulator(Modulator::expression(source, Vec::new()));
                        session.action_label = Some("Add Modulator".into());
                    }
                    session.mapping = if mapping { None } else { Some((device, m)) };
                    session.modulator = Some((device, m));
                }
            }
        });
    });
    table.explain("Each moves what it maps for its own note alone; they show among the modulators");
}

pub fn has_editor(device: &crate::model::Device) -> bool {
    device.plugin.is_none() && (device.kind == crate::model::DeviceKind::NoteFx || matches!(device.name.as_str(), "Polysynth" | "FM Synth" | "Sampler" | "Kick Synth" | "Drum Synth" | "String Synth" | "Wind Synth" | "Organ" | "Drum Machine" | "Acid Synth" | "Instrument Script" | "Ducker" | "Time" | "Beat Repeat" | "Pitch Correct" | "Harmonizer" | "Utility" | "Glow" | "Vocoder" | "Mask" | "Displace" | "Visualizer") || super::fx_editor::EFFECTS.contains(&device.name.as_str()))
}

pub fn show(ctx: &egui::Context, project: &mut Project, session: &mut Session, media: &mut MediaCache) {
    let open: Vec<Uid> = session.synth_editors.iter().copied().collect();
    for device in open {
        let found = project.track_of_device(device).and_then(|t| t.devices.iter().find(|d| d.id == device && has_editor(d)).map(|d| (t.id, t.name.clone(), d.name.clone(), d.kind)));
        let Some((on, track_name, name, kind)) = found else {
            session.synth_editors.remove(&device);
            continue;
        };
        let mut keep = true;
        let title = format!("{name} · {track_name}");
        let (keys, sounds) = (project.key_sources(on), project.ear_sources(on));
        let midi = session.midi_device == Some(device);
        let id = egui::Id::new(("synth_editor", device));
        let mut standing = session.standing.get(&(device, None)).copied().unwrap_or_default();
        super::window::fitted(ctx, id, &title, standing)
            .default_pos(ctx.content_rect().center() - vec2(470.0, 260.0))
            .show(ctx, |ui| widgets::table(ui, |table| {
                let close = super::window::header(table, &title, Some(&mut standing), |ui| {
                    let tip = if midi { "Live MIDI plays this device" } else { "Click to play this device from MIDI, as clicking the window does" };
                    // The master takes no notes.
                    if on != project.master.id && widgets::segment_in(ui, midi, "MIDI", theme::accent()).on_hover_text(tip).clicked() {
                        session.editor_focus = Some(device);
                    }
                    if let Some(track) = project.track_mut(on) {
                        super::presets::cycler(ui, track, device, session);
                    }
                });
                if close {
                    keep = false;
                }
                let ui = table.ui();
                if ui.rect_contains_pointer(ui.max_rect()) && ui.input(|i| i.pointer.any_pressed()) {
                    session.editor_focus = Some(device);
                }
                if standing.collapsed {
                    return;
                }
                let note_effect = kind == crate::model::DeviceKind::NoteFx;
                let (time, beats_per_bar, tempo) = (super::axis::SongTime::of(project), project.beats_per_bar, project.tempo);
                let scale = project.meter_at(session.transport.playhead).scale;
                let pictured = project.track(on).and_then(|track| match name.as_str() {
                    "Mask" => Some(super::mask_editor::shown(table.ui(), project, track, device, session, media)),
                    "Displace" => Some(super::displace_editor::shown(table.ui(), project, track, device, session, media)),
                    "Visualizer" => Some(super::visualizer_editor::shown(table.ui(), project, track, device, session, media)),
                    _ => None,
                });
                let Some(track) = project.track_mut(on) else { return };
                super::window::fitted_body(table, id, |table| {
                    let ui = table.ui();
                    let (top_left, shown) = (ui.cursor().min, ui.clip_rect());
                    session.people.enter(ui, super::layout::View::Devices, shown);
                    session.people.place(ui, On::Window(device), shown, shown, |p| ((p.x - top_left.x) as f64, p.y - top_left.y), |x, y| top_left + vec2(x as f32, y));
                    match name.as_str() {
                        "Time" => super::time_editor::body(table, track, device, session, &time, beats_per_bar),
                        "Beat Repeat" => super::repeat_editor::body(table, track, device, session, &time),
                        "Pitch Correct" => super::pitch_editor::body(table, track, device, session, scale.map_or(0, |s| s.mask())),
                        "Harmonizer" => super::harmonizer_editor::body(table, track, device, session, scale.map_or(0, |s| s.mask())),
                        "FM Synth" => super::fm_editor::body(table, track, device, session),
                        "Kick Synth" => super::kick_editor::body(table, track, device, session, media),
                        "Drum Synth" => super::drum_editor::body(table, track, device, session),
                        "String Synth" => super::string_editor::body(table, track, device, session),
                        "Wind Synth" => super::wind_editor::body(table, track, device, session),
                        "Organ" => super::organ_editor::body(table, track, device, session),
                        "Acid Synth" => super::acid_editor::body(table, track, device, session, &time, scale),
                        "Drum Machine" => super::drum_machine_editor::body(table, track, device, session, media, &time, tempo),
                        "Instrument Script" => super::script_editor::body(table, track, device, session, &[], media),
                        "Mask" => super::mask_editor::body(table, track, device, session, pictured.as_ref().expect("made for it")),
                        "Displace" => super::displace_editor::body(table, track, device, session, pictured.as_ref().expect("made for it")),
                        "Ducker" => super::duck_editor::body(table, track, device, session, &time, tempo, &keys),
                        "Visualizer" => super::visualizer_editor::body(table, track, device, session, &sounds, pictured.as_ref().expect("made for it")),
                        "Glow" => super::glow_editor::body(table, track, device, session),
                        "Utility" => super::utility_editor::body(table, track, device, session),
                        "Sampler" => super::sampler_editor::body(table, track, device, session, media),
                        "Vocoder" => super::vocoder_editor::body(table, track, device, session, &keys),
                        "Polysynth" => polysynth_body(table, track, device, session, media),
                        name if note_effect => super::note_fx_editor::body(table, track, device, session, name, &time, tempo, scale.map_or(0, |s| s.mask()), media),
                        name if super::fx_editor::EFFECTS.contains(&name) => super::fx_editor::body(table, track, device, session, name, tempo, media, &keys),
                        _ => {}
                    }
                });
            }));
        session.stand_editor(device, None, standing);
        if !keep {
            session.close_editor(device, None);
        }
    }
    if let Some(screen) = media.screen.as_mut() {
        screen.close_editors(|device| session.synth_editors.contains(&device));
    }
    pad_editors(ctx, project, session, media);
}

/// The drum machine pads whose sounds are open in their synth's own editor. Each is edited as a
/// device on a stand-in track, and what changes goes back into the pad.
fn pad_editors(ctx: &egui::Context, project: &mut Project, session: &mut Session, media: &mut MediaCache) {
    use crate::model::drum_machine::{STAND_IN, Source, source_device, stand_in_device};
    for (machine, pad) in session.pad_editors.clone() {
        let found = project.tracks.iter().enumerate().find_map(|(t, track)| {
            let d = track.devices.iter().find(|d| d.id == machine)?;
            let p = d.kit.as_ref()?.pads.get(pad)?;
            source_device(p.source)?;
            Some((t, p.clone(), d.samples.get(pad).cloned().flatten()))
        });
        let Some((t, sound, sample)) = found else {
            session.pad_editors.remove(&(machine, pad));
            continue;
        };
        let id = stand_in_device(machine, pad);
        let Some(device) = sound.as_device(id, sample.clone()) else { continue };
        let name = device.name.clone();
        let mut stand_in = crate::model::Track::new(STAND_IN, project.tracks[t].name.clone(), project.tracks[t].color);
        stand_in.devices.push(device);
        let title = format!("{} · {name} · {}", sound.name, project.tracks[t].name);
        let mut keep = true;
        let window = egui::Id::new(("pad_editor", machine, pad));
        let mut standing = session.standing.get(&(machine, Some(pad))).copied().unwrap_or_default();
        super::window::fitted(ctx, window, &title, standing)
            .default_pos(ctx.content_rect().center() - vec2(400.0, 240.0))
            .show(ctx, |ui| widgets::table(ui, |table| {
                if super::window::header(table, &title, Some(&mut standing), |ui| super::presets::cycler(ui, &mut stand_in, id, session)) {
                    keep = false;
                }
                if standing.collapsed {
                    return;
                }
                super::window::fitted_body(table, window, |table| match sound.source {
                    Source::Kick => super::kick_editor::body(table, &mut stand_in, id, session, media),
                    _ => super::drum_editor::body(table, &mut stand_in, id, session),
                });
            }));
        session.stand_editor(machine, Some(pad), standing);
        if !keep {
            session.close_editor(machine, Some(pad));
        }
        // What changed goes back into the pad, and a kick's click sample into the pad's sample.
        let edited = &stand_in.devices[0];
        let Some(d) = project.tracks[t].devices.iter_mut().find(|d| d.id == machine) else { continue };
        let Some(p) = d.kit.as_mut().and_then(|k| k.pads.get_mut(pad)) else { continue };
        let before = p.clone();
        p.take_from(edited);
        let changed = *p != before;
        let click = edited.samples.first().cloned().flatten();
        let sample_changed = matches!(sound.source, Source::Kick | Source::Synth) && click != sample;
        if sample_changed && let Some(slot) = d.samples.get_mut(pad) {
            *slot = click;
        }
        if (changed || sample_changed) && session.action_label.is_none() {
            session.action_label = Some("Edit Pad Sound".into());
        }
    }
}
