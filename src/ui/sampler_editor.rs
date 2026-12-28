//! The Sampler's editor: its zones over the keys and how hard they are played, and what the one
//! picked plays of its sample; or a loop, and where it is cut; and the voice that plays them.

use std::path::{Path, PathBuf};

use eframe::egui::{self, Align2, Color32, CursorIcon, DragValue, FontId, Mesh, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::piano::{self, Piano};
use super::piano_roll::note_name;
use super::synth_editor::{GrainPlace, grain_picture, grains_of, NO_SAMPLE, choice, combo, envelope_block, film_row, filter_graph, knobs, mpe, toggle, value};
use super::theme;
use super::widgets::{self, Dropdown, Handle, List, ListRow, Table};
use crate::audio::grains::GrainView;
use crate::audio::sampler::{self as sounding, Head};
use crate::audio_data::AudioBuffer;
use crate::keymap::{self, Action};
use crate::media_cache::MediaCache;
use crate::model::sampler::{self, Cuts, GROUPS, LoopMode, MOST_SLICES, Play, Sampler, Slicing, Zone};
use crate::model::{Param, Track, Uid};
use crate::sampling::Asked;
use crate::session::{ClipDrag, Session};

/// The Polysynth's.
const WIDTH: f32 = 1197.0;
/// The map's, three of the four blocks its rows are of.
const MAP_W: f32 = 898.0;
const MAP_H: f32 = 210.0;
/// The keyboard under it.
const KEYS_H: f32 = 26.0;
const WAVE_H: f32 = 130.0;
const TOUCH_H: f32 = 70.0;
/// How near a zone's edge or a cut the pointer takes hold of it.
const REACH: f32 = 4.0;

/// What is open in a Sampler's editor, from frame to frame.
#[derive(Clone, Default)]
struct View {
    /// The zones picked, the last one last: it is the one shown, and what is changed of it is
    /// changed of all of them.
    picked: Vec<u32>,
    /// Whether none is on purpose; or else one is shown to start with.
    none: bool,
    /// How much of the sample shown is in sight, as shares of it, and which sample that is.
    sight: (PathBuf, [f64; 2]),
    /// What a drag on the map moves.
    moving: Option<Moving>,
    /// The cut a drag moves.
    cut: Option<usize>,
    /// The key clips were let go of over, which their files go on when they are there.
    dropped: Option<u8>,
}

#[derive(Clone)]
struct Moving {
    grip: Grip,
    from: Pos2,
    /// The zones it moves as they were.
    zones: Vec<Zone>,
}

/// What of a zone is taken hold of; nothing of any, and the drag picks those it goes round.
#[derive(Clone, Copy, PartialEq)]
enum Grip {
    Body,
    Key(usize),
    Velocity(usize),
    Around,
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, media: &mut MediaCache) {
    table.set_width(WIDTH);
    let place = |track: &Track| track.devices.iter().position(|d| d.id == device);
    let Some(mut of) = place(track).and_then(|d| track.devices[d].sampler.take()) else { return };
    let key = egui::Id::new(("sampler_view", device));
    let mut view = table.ui().data(|d| d.get_temp::<View>(key)).unwrap_or_default();
    view.picked.retain(|id| of.zone(*id).is_some());
    view.none &= view.picked.is_empty();
    if view.picked.is_empty() && !view.none {
        view.picked.extend(of.zones.first().map(|z| z.id));
    }
    let heads = sounding::heads(device);
    let playhead = session.transport.playhead;
    let get = |index| value(track, device, index, playhead);
    let cloud = (get(sampler::GRAINS) >= 0.5).then(|| Cloud {
        position: get(sampler::START) / 100.0,
        spray: get(sampler::GRAIN_SPRAY) / 100.0,
        size: get(sampler::GRAIN_SIZE) / 1000.0,
        density: get(sampler::GRAIN_DENSITY),
        view: grains_of(session, device, 0),
    });
    let mut pressed = None;
    source(table, device, &mut of, session, media);
    if of.slices {
        slices(table, device, &mut of, &mut view, &heads, cloud.as_ref(), &mut pressed, session, media);
    } else {
        zones(table, device, &mut of, &mut view, &heads, cloud.as_ref(), &mut pressed, session, media);
    }
    if !heads.is_empty() || pressed.is_some() {
        table.ui().ctx().request_repaint();
    }
    piano::sound(table, device, session, pressed);
    table.ui().data_mut(|d| d.insert_temp(key, view));
    if let Some(d) = place(track) {
        track.devices[d].sampler = Some(of);
    }
    voice(table, track, device, session);
}

/// What it plays, where that comes from, and what of it is still on its way.
fn source(table: &mut Table<'_>, device: Uid, of: &mut Sampler, session: &mut Session, media: &mut MediaCache) {
    let color = theme::accent();
    table.line(|ui| {
        if let Some(k) = widgets::choices(ui, &["Zones", "Slices"], of.slices as usize, color) {
            of.slices = k == 1;
        }
        let mut ask = |paths: Vec<PathBuf>| {
            if !paths.is_empty() {
                session.sampler_asked.push(Asked { device, paths, key: None });
            }
        };
        if of.slices {
            if widgets::segment(ui, false, "Load Loop…").on_hover_text("An audio or video file to cut into slices, or drop one below").clicked()
                && let Some(path) = super::media::pick_sample("Load a loop to slice")
            {
                of.slice(path);
            }
        } else {
            if widgets::segment(ui, false, "Add Samples…").on_hover_text("Audio or video files, laid over the keys by the notes in their names, or an SFZ instrument; or drop them on the map").clicked() {
                ask(super::media::pick_samples());
            }
            if widgets::segment(ui, false, "Add Folder…").on_hover_text("Every sample in a folder, or the SFZ instrument in it").clicked() {
                ask(super::media::pick_folder("Add a folder of samples").into_iter().collect());
            }
        }
        let going_through = session.sampler_loading.iter().any(|asked| asked.device == device);
        let waiting = sounding::waiting(of, media);
        let said = match (going_through, waiting) {
            (true, _) => "Going through the files…".to_string(),
            (_, 0) if of.slices => String::new(),
            (_, 0) => format!("{} zone{}", of.zones.len(), if of.zones.len() == 1 { "" } else { "s" }),
            (_, n) => format!("Loading {n} sample{}…", if n == 1 { "" } else { "s" }),
        };
        widgets::note_cell(ui, said);
    });
}

/// The zones' map and list, and the settings of the one picked.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn zones(table: &mut Table<'_>, device: Uid, of: &mut Sampler, view: &mut View, heads: &[Head], cloud: Option<&Cloud>, pressed: &mut Option<(u8, f32)>, session: &mut Session, media: &mut MediaCache) {
    let color = theme::accent();
    table.blocks(2, |row| {
        let mut over = None;
        let block = row.block_of(MAP_W, |table| over = map(table, of, view, heads, pressed));
        if block.dnd_hover_payload::<ClipDrag>().is_some() && block.ctx.input(|i| i.pointer.any_released()) {
            view.dropped = over;
        }
        let paths: Vec<PathBuf> = widgets::files_drop(&block, color).into_iter().filter(|path| crate::sampling::takes(path)).collect();
        if !paths.is_empty() {
            // The first one goes over all the keys, wherever on them it is dropped.
            let first = of.zones.is_empty() && matches!(&paths[..], [one] if !one.is_dir());
            session.sampler_asked.push(Asked { device, paths, key: view.dropped.take().or(over).filter(|_| !first) });
        }
        row.block(|table| {
            let count = if view.picked.len() > 1 { format!("{} of {} picked", view.picked.len(), of.zones.len()) } else { of.zones.len().to_string() };
            table.title_with("Zones", &count, |ui| {
                if view.picked.is_empty() {
                    return;
                }
                if widgets::segment(ui, false, "×").on_hover_text("Take the zones picked out").clicked() {
                    of.zones.retain(|z| !view.picked.contains(&z.id));
                    view.picked.clear();
                }
                if widgets::segment(ui, false, "Duplicate").on_hover_text("The same zones again, to give other keys, velocities or takes").clicked() {
                    let copies: Vec<Zone> = of.zones.iter().filter(|z| view.picked.contains(&z.id)).cloned().collect();
                    view.picked = of.add(copies);
                }
            });
            List::new(("sampler_zones", device)).up_to(MAP_H - theme::ROW_H).rows(table, of.zones.len(), |table, i| {
                let zone = &of.zones[i];
                let failed = zone.media.as_ref().and_then(|m| m.path.as_deref()).is_none_or(|path| media.sample_error(path).is_some());
                let keys = if zone.keys[0] == zone.keys[1] { note_name(zone.keys[0]) } else { format!("{}–{}", note_name(zone.keys[0]), note_name(zone.keys[1])) };
                let detail = match zone.velocities {
                    _ if failed => "missing".to_string(),
                    [1, 127] => keys,
                    [low, high] => format!("{keys} · {low}–{high}"),
                };
                let row = ListRow::new(&zone.name()).selected(view.picked.contains(&zone.id)).detail(detail).accent(color).show(table);
                if row.clicked() {
                    pick(&mut view.picked, zone.id, keymap::active(table.ui(), Action::AddToSelection));
                }
            });
        });
    });
    let Some(shown) = view.picked.last().and_then(|id| of.zone(*id)).cloned() else {
        table.note(if of.zones.is_empty() { "Drop samples or a folder of them on the map: each goes where the note in its name says, those without one a key each from where they are dropped, and a first one on its own over all of them, at the pitch it is heard to have" } else { "Pick a zone on the map or in the list to see what it plays; drag it or its edges to give it other keys and velocities" });
        return;
    };
    let mut zone = shown.clone();
    zone_wave(table, &mut zone, view, heads, cloud, media);
    zone_settings(table, &mut zone, session);
    if zone != shown {
        for picked in &view.picked {
            if let Some(other) = of.zone_mut(*picked) {
                other.follow(&shown, &zone);
                other.tidy();
            }
        }
    }
}

/// Picks zone `id`, beside those picked already or to take it from them if it `adds`.
fn pick(picked: &mut Vec<u32>, id: u32, adds: bool) {
    let was = picked.contains(&id);
    if !adds {
        picked.clear();
    }
    picked.retain(|p| *p != id);
    if !(adds && was) {
        picked.push(id);
    }
}

/// Where keys and velocities are on the map: a column to each key, a line to each velocity.
struct Field {
    /// The zones' part of it, over the keyboard.
    plot: Rect,
    keyboard: Rect,
}

impl Field {
    fn new(rect: Rect) -> Self {
        let y = rect.bottom() - KEYS_H;
        Self { plot: Rect::from_min_max(rect.min, pos2(rect.right(), y)), keyboard: Rect::from_min_max(pos2(rect.left(), y), rect.max) }
    }

    fn key_w(&self) -> f32 {
        self.plot.width() / 128.0
    }

    fn x(&self, key: f32) -> f32 {
        self.plot.left() + key * self.key_w()
    }

    fn y(&self, velocity: f32) -> f32 {
        self.plot.bottom() - velocity / 127.0 * self.plot.height()
    }

    fn key(&self, x: f32) -> u8 {
        ((x - self.plot.left()) / self.key_w()).floor().clamp(0.0, 127.0) as u8
    }

    fn zone(&self, zone: &Zone) -> Rect {
        Rect::from_min_max(pos2(self.x(zone.keys[0] as f32), self.y(zone.velocities[1] as f32)), pos2(self.x(zone.keys[1] as f32 + 1.0), self.y(zone.velocities[0] as f32 - 1.0)))
    }

    /// What of `zone` is at `pos`: its edges take no more than a quarter of it each.
    fn grip(&self, zone: &Zone, pos: Pos2) -> Option<Grip> {
        let rect = self.zone(zone);
        let near = |edge: f32, at: f32, size: f32| (at - edge).abs() <= REACH.min(size / 4.0).max(1.5);
        if !rect.expand(1.5).contains(pos) {
            return None;
        }
        Some(match () {
            _ if near(rect.left(), pos.x, rect.width()) => Grip::Key(0),
            _ if near(rect.right(), pos.x, rect.width()) => Grip::Key(1),
            _ if near(rect.bottom(), pos.y, rect.height()) => Grip::Velocity(0),
            _ if near(rect.top(), pos.y, rect.height()) => Grip::Velocity(1),
            _ => Grip::Body,
        })
    }
}

/// `zone` across `rect` in `color`, as strong in each place as the zone is loud there.
fn zone_fill(painter: &Painter, field: &Field, zone: &Zone, color: Color32) {
    let rect = field.zone(zone);
    let (key, velocity) = (field.key_w(), field.plot.height() / 127.0);
    let xs = [(rect.left(), zone.key_fade[0]), (rect.left() + key * zone.key_fade[0] as f32, 0), (rect.right() - key * zone.key_fade[1] as f32, 0), (rect.right(), zone.key_fade[1])];
    let ys = [(rect.top(), zone.velocity_fade[1]), (rect.top() + velocity * zone.velocity_fade[1] as f32, 0), (rect.bottom() - velocity * zone.velocity_fade[0] as f32, 0), (rect.bottom(), zone.velocity_fade[0])];
    let mut mesh = Mesh::default();
    for (y, down) in ys {
        for (x, across) in xs {
            let level = [down, across].into_iter().map(|fade| 1.0 / (fade as f32 + 1.0)).product::<f32>().sqrt();
            mesh.colored_vertex(pos2(x, y), color.gamma_multiply(level));
        }
    }
    for y in 0..3 {
        for x in 0..3 {
            let at = y * 4 + x;
            mesh.add_triangle(at, at + 1, at + 4);
            mesh.add_triangle(at + 1, at + 4, at + 5);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// The zones over the keyboard. Says which key the pointer is over.
fn map(table: &mut Table<'_>, of: &mut Sampler, view: &mut View, heads: &[Head], pressed: &mut Option<(u8, f32)>) -> Option<u8> {
    let color = theme::accent();
    let (painter, response) = table.graph("Zones", MAP_H, Sense::click_and_drag());
    let field = Field::new(response.rect);
    let ui = table.ui();
    for key in (0..128).step_by(12) {
        let x = field.x(key as f32);
        painter.line_segment([pos2(x, field.plot.top()), pos2(x, field.plot.bottom())], Stroke::new(1.0_f32, theme::grid_beat()));
    }
    for velocity in [32.0, 64.0, 96.0] {
        painter.line_segment([pos2(field.plot.left(), field.y(velocity)), pos2(field.plot.right(), field.y(velocity))], Stroke::new(1.0_f32, theme::grid_sub()));
    }
    if of.zones.is_empty() {
        widgets::placeholder(&painter, field.plot, "Drop samples, a folder of them or an SFZ instrument here");
    }
    // Those picked over the others.
    for picked in [false, true] {
        for zone in of.zones.iter().filter(|z| view.picked.contains(&z.id) == picked) {
            let rect = field.zone(zone);
            let lit = heads.iter().any(|h| h.zone == zone.id);
            zone_fill(&painter, &field, zone, color.gamma_multiply(if lit { 0.6 } else if picked { 0.4 } else { 0.18 }));
            painter.rect_stroke(rect, 0.0, Stroke::new(if picked { 1.5_f32 } else { 1.0 }, if picked { color } else { color.gamma_multiply(0.45) }), egui::StrokeKind::Inside);
            if rect.width() > 34.0 && rect.height() > 13.0 {
                painter.with_clip_rect(rect.shrink(2.0).intersect(painter.clip_rect())).text(rect.left_top() + vec2(5.0, 3.0), Align2::LEFT_TOP, zone.name(), FontId::proportional(10.0), if picked { theme::text() } else { theme::text_dim() });
            }
        }
    }
    let shown = view.picked.last().copied();
    let root = shown.and_then(|id| of.zone(id)).map(|z| z.root);
    // Those sounding lit, and the root marked.
    Piano::under(&painter, &response, field.keyboard).paint(0, |key| {
        let color = if heads.iter().any(|h| h.key == key) { color } else { (root == Some(key)).then(theme::clip_loop)? };
        Some(piano::Mark { color, label: if key % 12 == 0 { note_name(key) } else { String::new() } })
    });
    // Its root is moved by a flag on the map, as pressing the keyboard plays it.
    let flag = root.map(|root| pos2(field.x(root as f32 + 0.5), field.plot.bottom() - 7.0));
    if let Some(flag) = flag {
        painter.line_segment([pos2(flag.x, field.zone(of.zone(shown.unwrap_or(0)).unwrap_or(&Zone::default())).top()), flag], Stroke::new(1.0_f32, theme::clip_loop().gamma_multiply(0.6)));
    }
    let held = widgets::handles(&painter, &response, &flag.map(|at| Handle::new((), "Root", at, theme::clip_loop())).into_iter().collect::<Vec<_>>());
    if let (Some(((), pos)), Some(id)) = (held.dragged(), shown) {
        if let Some(zone) = of.zone_mut(id) {
            zone.root = field.key(pos.x);
        }
        return None;
    }
    let pointer = response.interact_pointer_pos().or(response.hover_pos());
    let began = ui.input(|i| i.pointer.press_origin());
    if response.is_pointer_button_down_on()
        && let (Some(pos), Some(from)) = (pointer, began)
        && field.keyboard.contains(from)
    {
        // Harder the nearer to a key's front it is struck.
        let deep = ((from.y - field.keyboard.top()) / field.keyboard.height()).clamp(0.0, 1.0);
        *pressed = Some((field.key(pos.x), 0.3 + 0.7 * deep));
        view.moving = None;
        return None;
    }
    let adds = keymap::active(ui, Action::AddToSelection);
    // What is at a place: those picked first, those it is in before those it is only beside, and the
    // ones drawn last before those under them.
    let under = |of: &Sampler, view: &View, pos: Pos2| -> Vec<(u32, Grip)> {
        let mut found: Vec<(u32, Grip)> = of.zones.iter().rev().filter_map(|z| Some((z.id, field.grip(z, pos)?))).collect();
        found.sort_by_key(|(id, _)| (!view.picked.contains(id), of.zone(*id).is_none_or(|z| !field.zone(z).contains(pos))));
        found
    };
    if response.drag_started_by(egui::PointerButton::Primary)
        && held.on.is_none()
        && let Some(from) = began.filter(|p| field.plot.contains(*p))
    {
        let grip = match under(of, view, from).first() {
            Some((id, grip)) => {
                if !view.picked.contains(id) {
                    pick(&mut view.picked, *id, adds);
                }
                *grip
            }
            None => Grip::Around,
        };
        // An edge goes with those of the picked zones that lie on it; a body with all of them.
        let edge = |z: &Zone| match grip {
            Grip::Key(side) => z.keys[side],
            Grip::Velocity(side) => z.velocities[side],
            _ => 0,
        };
        let on = under(of, view, from).first().and_then(|(id, _)| of.zone(*id)).map(edge);
        let zones = of.zones.iter().filter(|z| view.picked.contains(&z.id) && on == Some(edge(z))).cloned().collect();
        view.moving = Some(Moving { grip, from, zones });
    }
    if let (Some(moving), Some(pos)) = (view.moving.clone(), pointer) {
        let keys = ((pos.x - moving.from.x) / field.key_w()).round() as i32;
        let velocities = ((moving.from.y - pos.y) / field.plot.height() * 127.0).round() as i32;
        match moving.grip {
            Grip::Around => {
                let round = Rect::from_two_pos(moving.from, pos).intersect(field.plot);
                painter.rect(round, 0.0, theme::select().gamma_multiply(0.1), Stroke::new(1.0_f32, theme::select()), egui::StrokeKind::Inside);
                if !adds {
                    (view.picked, view.none) = (Vec::new(), true);
                }
                for zone in of.zones.iter().filter(|z| field.zone(z).intersects(round)) {
                    if !view.picked.contains(&zone.id) {
                        view.picked.push(zone.id);
                    }
                }
            }
            grip => moved(of, &moving.zones, grip, keys, velocities),
        }
        if response.drag_stopped() || !response.dragged() {
            view.moving = None;
        }
    } else if response.clicked()
        && held.on.is_none()
        && let Some(pos) = pointer.filter(|p| field.plot.contains(*p))
    {
        let found: Vec<u32> = under(of, view, pos).iter().map(|(id, _)| *id).collect();
        // One lying under others is come to by clicking again.
        let mut order: Vec<u32> = of.zones.iter().rev().map(|z| z.id).filter(|id| found.contains(id)).collect();
        if let Some(at) = view.picked.last().and_then(|last| order.iter().position(|id| id == last)) && !adds {
            order.rotate_left(at + 1);
        }
        match order.first() {
            Some(id) => pick(&mut view.picked, *id, adds),
            None => (view.picked, view.none) = (Vec::new(), true),
        }
    }
    let over = response.hover_pos().filter(|p| field.plot.contains(*p));
    if held.on.is_none()
        && let Some((_, grip)) = over.and_then(|p| under(of, view, p).first().copied())
    {
        ui.ctx().set_cursor_icon(match view.moving.as_ref().map_or(grip, |m| m.grip) {
            Grip::Key(_) => CursorIcon::ResizeHorizontal,
            Grip::Velocity(_) => CursorIcon::ResizeVertical,
            _ => CursorIcon::Grab,
        });
    }
    ui.input(|i| i.pointer.latest_pos()).filter(|p| field.plot.contains(*p)).map(|p| field.key(p.x))
}

/// Moves `zones`, as they were when they were taken hold of by `grip`, so many keys and velocities.
fn moved(of: &mut Sampler, zones: &[Zone], grip: Grip, keys: i32, velocities: i32) {
    let least = |get: fn(&Zone) -> u8| zones.iter().map(get).min().unwrap_or(0) as i32;
    let most = |get: fn(&Zone) -> u8| zones.iter().map(get).max().unwrap_or(127) as i32;
    // All of them as far as the first to come to the end goes.
    let keys_on = keys.clamp(-least(|z| z.keys[0]), 127 - most(|z| z.keys[1]));
    let velocities_on = velocities.clamp(1 - least(|z| z.velocities[0]), 127 - most(|z| z.velocities[1]));
    for was in zones {
        let Some(zone) = of.zone_mut(was.id) else { continue };
        *zone = was.clone();
        match grip {
            Grip::Key(0) => zone.keys[0] = (was.keys[0] as i32 + keys).clamp(0, was.keys[1] as i32) as u8,
            Grip::Key(_) => zone.keys[1] = (was.keys[1] as i32 + keys).clamp(was.keys[0] as i32, 127) as u8,
            Grip::Velocity(0) => zone.velocities[0] = (was.velocities[0] as i32 + velocities).clamp(1, was.velocities[1] as i32) as u8,
            Grip::Velocity(_) => zone.velocities[1] = (was.velocities[1] as i32 + velocities).clamp(was.velocities[0] as i32, 127) as u8,
            _ => {
                // Its root goes with it, so each of its keys sounds as the one it was did.
                zone.keys = was.keys.map(|k| (k as i32 + keys_on) as u8);
                zone.root = (was.root as i32 + keys_on).clamp(0, 127) as u8;
                zone.velocities = was.velocities.map(|v| (v as i32 + velocities_on) as u8);
            }
        }
        zone.tidy();
    }
}

/// How the grains are that are played of the samples, sizes in seconds and the rest in shares of what
/// a zone plays; and those sounding.
struct Cloud {
    position: f32,
    spray: f32,
    size: f32,
    density: f32,
    view: Option<GrainView>,
}

/// A sample across a graph, as much of it as is in sight: the wheel goes along it, and closer as on a
/// timeline.
struct Wave {
    painter: Painter,
    response: Response,
    from: f64,
    to: f64,
    duration: f64,
}

impl Wave {
    fn show(table: &mut Table<'_>, name: &str, path: &Path, buffer: &AudioBuffer, view: &mut View, gain: f32, color: Color32) -> Self {
        let (painter, response) = table.graph(name, WAVE_H, Sense::click_and_drag());
        let rect = response.rect;
        if view.sight.0 != path {
            view.sight = (path.to_path_buf(), [0.0, 1.0]);
        }
        let [from, to] = &mut view.sight.1;
        let ui = table.ui();
        if ui.rect_contains_pointer(rect) {
            let (along, closer, pointer) = ui.input(|i| (i.smooth_scroll_delta.x, i.zoom_delta(), i.pointer.hover_pos()));
            let least = (rect.width() as f64 / 16.0 / buffer.len().max(1) as f64).min(1.0);
            let size = ((*to - *from) / closer as f64).clamp(least, 1.0);
            let at = pointer.map_or(0.5, |p| ((p.x - rect.left()) / rect.width()) as f64);
            *from = (*from + (*to - *from - size) * at - along as f64 / rect.width() as f64 * size).clamp(0.0, 1.0 - size);
            *to = *from + size;
        }
        let duration = buffer.duration();
        let wave = Self { painter, response, from: *from * duration, to: *to * duration, duration };
        super::preview::paint_samples(&wave.painter, rect, buffer, &|x| wave.at(x) * buffer.rate as f64, gain, color.gamma_multiply(0.8));
        wave
    }

    fn rect(&self) -> Rect {
        self.response.rect
    }

    fn x(&self, at: f64) -> f32 {
        self.rect().left() + ((at - self.from) / (self.to - self.from)) as f32 * self.rect().width()
    }

    /// When in the sample `x` is, in seconds.
    fn at(&self, x: f32) -> f64 {
        self.from + ((x - self.rect().left()) / self.rect().width()) as f64 * (self.to - self.from)
    }

    fn line(&self, at: f64, stroke: Stroke) {
        let x = self.x(at);
        self.painter.line_segment([pos2(x, self.rect().top()), pos2(x, self.rect().bottom())], stroke);
    }

    fn band(&self, from: f64, to: f64, color: Color32) {
        let rect = self.rect();
        let (a, b) = (self.x(from).max(rect.left()), self.x(to).min(rect.right()));
        if b > a {
            self.painter.rect_filled(Rect::from_min_max(pos2(a, rect.top()), pos2(b, rect.bottom())), 0.0, color);
        }
    }

    /// Where each of `heads` has got to.
    fn heads<'a>(&self, heads: impl Iterator<Item = &'a Head>) {
        for head in heads {
            self.line(head.at as f64, Stroke::new(1.0_f32, theme::text()));
        }
    }

    /// The grains of `cloud` taken from between `within`, in seconds, as they sound or as they would.
    fn grains(&self, cloud: &Cloud, within: [f64; 2], view: Option<&GrainView>) {
        let whole = Rect::from_x_y_ranges(self.x(0.0)..=self.x(self.duration), self.rect().y_range());
        let share = ((within[1] - within[0]) / self.duration) as f32;
        let place = GrainPlace {
            position: (within[0] / self.duration) as f32 + cloud.position * share,
            spray: cloud.spray * share,
            length: cloud.size / self.duration as f32,
            overlap: (cloud.density * cloud.size).clamp(1.0, crate::audio::grains::GRAINS as f32),
            wraps: false,
        };
        grain_picture(&self.painter.with_clip_rect(self.rect()), whole, &place, view, theme::violet());
    }

    /// Its length and how to come closer, in its corner.
    fn corner(&self) {
        let whole = self.to - self.from > self.duration * 0.999;
        let said = if whole { format!("{:.3} s", self.duration) } else { format!("{:.3} to {:.3} s of {:.3}", self.from, self.to, self.duration) };
        self.painter.text(self.rect().right_top() + vec2(-5.0, 3.0), Align2::RIGHT_TOP, said, FontId::proportional(9.5), theme::text_dim());
    }
}

/// What is at `path`, as it is drawn; or, while there is nothing to draw, why.
fn sample(table: &mut Table<'_>, path: Option<&Path>, media: &mut MediaCache) -> Option<std::sync::Arc<crate::audio::sample::SampleMips>> {
    let found = path.and_then(|path| media.sample(path));
    if found.is_none() {
        let (painter, graph) = table.graph("Sample", WAVE_H, Sense::hover());
        let why = path.map_or(NO_SAMPLE.to_string(), |path| media.sample_error(path).map_or("Loading…".into(), |e| format!("{}: {e}", path.display())));
        widgets::placeholder(&painter, graph.rect, &why);
    }
    found
}

#[derive(Clone, Copy, PartialEq)]
enum Mark {
    Start,
    End,
    LoopStart,
    LoopEnd,
    Fade,
}

/// How loud a sample itself is, in dB: a zone's, or the loop cut into slices.
fn sample_gain(table: &mut Table<'_>, gain: &mut f32) {
    table.row("Gain", |ui| widgets::fill(ui, DragValue::new(gain).range(-Param::SAMPLE_GAIN..=Param::SAMPLE_GAIN).speed(0.1).max_decimals(1).suffix(" dB")));
}

/// The picked zone's sample, with what of it plays and goes round to drag.
fn zone_wave(table: &mut Table<'_>, zone: &mut Zone, view: &mut View, heads: &[Head], cloud: Option<&Cloud>, media: &mut MediaCache) {
    let color = theme::accent();
    let path = zone.media.as_ref().and_then(|m| m.path.clone());
    let Some(sample) = sample(table, path.as_deref(), media) else { return };
    let wave = Wave::show(table, "Sample", path.as_deref().unwrap_or(Path::new("")), sample.buffer(), view, zone.gain, color);
    let looped = theme::clip_loop();
    let duration = wave.duration;
    let end = zone.end.unwrap_or(duration).min(duration);
    let loop_end = zone.loop_end.unwrap_or(end).min(end);
    // Grains go round no loop.
    let loops = zone.looping != LoopMode::Off && zone.play == Play::Held && cloud.is_none();
    if loops {
        wave.band(zone.loop_start, loop_end, looped.gamma_multiply(0.1));
        wave.band(loop_end - zone.loop_fade, loop_end, looped.gamma_multiply(0.12));
        wave.line(zone.loop_start, Stroke::new(1.0_f32, looped));
        wave.line(loop_end, Stroke::new(1.0_f32, looped));
    }
    let past = Color32::from_black_alpha(130);
    wave.band(0.0, zone.start, past);
    wave.band(end, duration, past);
    wave.line(zone.start, Stroke::new(1.5_f32, theme::select()));
    wave.line(end, Stroke::new(1.5_f32, theme::select()));
    match cloud {
        Some(cloud) => wave.grains(cloud, [zone.start, end], cloud.view.as_ref().filter(|v| v.of == zone.id)),
        None => wave.heads(heads.iter().filter(|h| h.zone == zone.id)),
    }
    wave.corner();
    let rect = wave.rect();
    let (top, bottom) = (rect.top() + 9.0, rect.bottom() - 9.0);
    let mut marks = vec![(Mark::Start, "Start", zone.start, top, theme::select()), (Mark::End, "End", end, top, theme::select())];
    if loops {
        marks.extend([(Mark::LoopStart, "Loop Start", zone.loop_start, bottom, looped), (Mark::LoopEnd, "Loop End", loop_end, bottom, looped), (Mark::Fade, "Loop Crossfade", loop_end - zone.loop_fade, rect.center().y, looped)]);
    }
    let handles: Vec<Handle<Mark>> = marks
        .into_iter()
        .map(|(mark, name, at, y, color)| (Handle::new(mark, name, pos2(wave.x(at), y), color), mark, wave.x(at)))
        .filter(|(_, _, x)| (rect.left() - 1.0..=rect.right() + 1.0).contains(x))
        .map(|(handle, mark, _)| if mark == Mark::Fade { handle.bends() } else { handle })
        .collect();
    let least = 1.0 / sample.buffer().rate as f64;
    if let Some((mark, pos)) = widgets::handles(&wave.painter, &wave.response, &handles).dragged() {
        let at = wave.at(pos.x).clamp(0.0, duration);
        match mark {
            Mark::Start => zone.start = at.min(end - least).max(0.0),
            // At the sample's own end it is that.
            Mark::End => zone.end = Some(at.max(zone.start + least)).filter(|e| *e < duration),
            Mark::LoopStart => zone.loop_start = at.min(loop_end - least).max(0.0),
            Mark::LoopEnd => zone.loop_end = Some(at.max(zone.loop_start + least)).filter(|e| *e < end),
            Mark::Fade => zone.loop_fade = (loop_end - at).clamp(0.0, (loop_end - zone.loop_start).max(0.0)),
        }
    }
    wave.response.on_hover_text("Drag the dots at the top to where it starts and ends, those at the bottom to where it goes round, and the ring for how long the loop's end is crossfaded. Pinch or scroll to come closer and go along");
}

/// A key among a row's cells, dragged or typed as a note's name.
fn note_number(ui: &mut Ui, key: &mut u8, range: std::ops::RangeInclusive<u8>) -> Response {
    let number = DragValue::new(key).range(range).speed(0.15);
    widgets::fill(ui, number.custom_formatter(|v, _| note_name(v.round() as u8)).custom_parser(|t| crate::model::pattern::parse_note(t).or_else(|| t.trim().parse().ok()).map(f64::from)))
}

/// Two numbers in a row's cells.
fn two(ui: &mut Ui, mut number: impl FnMut(&mut Ui, usize)) {
    widgets::columns(ui, 2, |ui, k| number(ui, k));
}

fn seconds(ui: &mut Ui, at: &mut f64) -> Response {
    widgets::fill(ui, DragValue::new(at).range(0.0..=f64::MAX).speed(0.002).max_decimals(4).min_decimals(3).suffix(" s"))
}

/// Seconds that where they are not given are `end`.
fn seconds_or(ui: &mut Ui, at: &mut Option<f64>, end: &str) -> Response {
    let mut shown = at.unwrap_or(0.0);
    let given = at.is_some();
    let number = DragValue::new(&mut shown).range(0.0..=f64::MAX).speed(0.002);
    let response = widgets::fill(ui, number.custom_formatter(move |v, _| if given { format!("{v:.3} s") } else { end.to_string() }).custom_parser(|t| t.trim_end_matches(['s', ' ']).parse().ok()));
    if response.changed() {
        *at = Some(shown).filter(|s| *s > 0.0);
    }
    response
}

/// A group's number: at 0 it is none.
fn group(ui: &mut Ui, group: &mut u8) -> Response {
    widgets::fill(ui, DragValue::new(group).range(0..=GROUPS).speed(0.05).custom_formatter(|v, _| if v < 0.5 { "None".into() } else { format!("{v:.0}") }))
}

fn zone_settings(table: &mut Table<'_>, zone: &mut Zone, session: &mut Session) {
    let whole = 0..=127;
    table.blocks(4, |row| {
        row.block(|table| {
            table.heading("Keys");
            table.row("From, To", |ui| {
                two(ui, |ui, k| {
                    let range = if k == 0 { 0..=zone.keys[1] } else { zone.keys[0]..=127 };
                    note_number(ui, &mut zone.keys[k], range);
                });
            });
            table.row("Fade", |ui| {
                two(ui, |ui, k| {
                    let most = zone.keys[1] - zone.keys[0];
                    widgets::fill(ui, DragValue::new(&mut zone.key_fade[k]).range(0..=most).speed(0.1).suffix(" keys"));
                });
            });
            table.row("Root", |ui| note_number(ui, &mut zone.root, whole).on_hover_text("The key that plays the sample as it is"));
            table.row("Tune", |ui| widgets::fill(ui, DragValue::new(&mut zone.tune).range(-1200.0..=1200.0).speed(0.5).max_decimals(1).suffix(" cents")));
            table.row("Key Track", |ui| widgets::fill(ui, DragValue::new(&mut zone.track).range(0.0..=200.0).speed(0.5).max_decimals(0).suffix("%")).on_hover_text("How far its pitch follows the keys: at none each of them plays it as it is"));
        });
        row.block(|table| {
            table.heading("Notes");
            table.row("Velocity", |ui| {
                two(ui, |ui, k| {
                    let range = if k == 0 { 1..=zone.velocities[1] } else { zone.velocities[0]..=127 };
                    widgets::fill(ui, DragValue::new(&mut zone.velocities[k]).range(range).speed(0.3));
                });
            });
            table.row("Fade", |ui| {
                two(ui, |ui, k| {
                    let most = zone.velocities[1] - zone.velocities[0];
                    widgets::fill(ui, DragValue::new(&mut zone.velocity_fade[k]).range(0..=most).speed(0.2));
                });
            });
            table.row("Round Robin", |ui| group(ui, &mut zone.robin).on_hover_text("Zones of one group a note falls on take turns, a note each"));
            table.row("Choke", |ui| group(ui, &mut zone.choke).on_hover_text("A note cuts off what sounds of its group, as a closed hat does an open one"));
            table.row("Plays", |ui| Dropdown::new("sampler_play").show_value(ui, &mut zone.play, Play::ALL.map(|p| (p, p.label()))));
        });
        row.block(|table| {
            table.heading("Sample");
            if let Some(path) = film_row(table, "Load a sample for the zone", "Another audio or video file for this zone to play", zone.media.as_ref()) {
                let mut media = crate::model::MediaRef::default();
                media.set_path(path);
                zone.media = Some(media);
                (zone.start, zone.end, zone.loop_start, zone.loop_end) = (0.0, None, 0.0, None);
                session.action_label = Some("Load Sample".into());
            }
            table.row("Start", |ui| seconds(ui, &mut zone.start));
            table.row("End", |ui| seconds_or(ui, &mut zone.end, "Its end"));
            sample_gain(table, &mut zone.gain);
            table.row("Pan", |ui| widgets::fill(ui, DragValue::new(&mut zone.pan).range(-100.0..=100.0).speed(0.5).max_decimals(0)));
        });
        row.block(|table| {
            table.heading("Loop");
            table.row("Goes Round", |ui| Dropdown::new("sampler_loop").show_value(ui, &mut zone.looping, LoopMode::ALL.map(|m| (m, m.label()))));
            table.row("From", |ui| seconds(ui, &mut zone.loop_start));
            table.row("To", |ui| seconds_or(ui, &mut zone.loop_end, "Its end"));
            table.row("Crossfade", |ui| seconds(ui, &mut zone.loop_fade).on_hover_text("Over how long the loop's end goes over into what comes before its start, so that it has no seam"));
            if zone.looping != LoopMode::Off && zone.play != Play::Held {
                table.warning("Only a zone that plays while held goes round");
            }
        });
    });
}

/// The loop and where it is cut.
#[allow(clippy::too_many_arguments)]
fn slices(table: &mut Table<'_>, device: Uid, of: &mut Sampler, view: &mut View, heads: &[Head], cloud: Option<&Cloud>, pressed: &mut Option<(u8, f32)>, session: &mut Session, media: &mut MediaCache) {
    let color = theme::accent();
    let path = of.slicing.media.as_ref().and_then(|m| m.path.clone());
    let mut cuts = Vec::new();
    let block = table.part(|table| {
        let Some(sample) = sample(table, path.as_deref(), media) else { return };
        let wave = Wave::show(table, "Loop", path.as_deref().unwrap_or(Path::new("")), sample.buffer(), view, of.slicing.gain, color);
        cuts = sounding::cuts(&of.slicing, media);
        cut_wave(&wave, &mut of.slicing, &cuts, view, heads, pressed);
        // Of the slice they are taken from, while they are.
        if let Some(cloud) = cloud
            && let Some(grains) = &cloud.view
            && let Some(slice) = cuts.iter().find(|[_, end]| (grains.scan as f64) < end / wave.duration)
        {
            wave.grains(cloud, *slice, Some(grains));
        }
    });
    if let Some(path) = widgets::files_drop(&block.response, color).into_iter().find(|p| crate::model::ClipKind::from_path(p).is_some()) {
        crate::sandbox::keep(&path);
        of.slice(path);
        session.action_label = Some("Load Loop".into());
    }
    let slicing = &mut of.slicing;
    let mut lay_out = false;
    table.blocks(4, |row| {
        row.block(|table| {
            table.heading_with("Cut", |ui| {
                let at = Cuts::ALL.iter().position(|c| *c == slicing.cuts).unwrap_or(0);
                if let Some(k) = widgets::choices(ui, &Cuts::ALL.map(Cuts::label), at, color) {
                    // By hand it goes on from where it is cut now.
                    if Cuts::ALL[k] == Cuts::Hand {
                        slicing.hand = cuts.iter().skip(1).map(|c| c[0]).collect();
                    }
                    slicing.cuts = Cuts::ALL[k];
                }
            });
            match slicing.cuts {
                Cuts::Hits => {
                    table.row("Sensitivity", |ui| widgets::fill_slider(ui, egui::Slider::new(&mut slicing.sensitivity, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).custom_parser(|t| t.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0))));
                }
                Cuts::Equal => {
                    table.row("Parts", |ui| widgets::fill(ui, DragValue::new(&mut slicing.parts).range(1..=MOST_SLICES).speed(0.1)));
                }
                Cuts::Hand => {
                    table.explain("Double-click the wave to cut it there, or a cut to take it away; drag one to move it");
                }
            }
        });
        row.block(|table| {
            table.heading("Sample");
            sample_gain(table, &mut slicing.gain);
        });
        row.block(|table| {
            table.heading("Keys");
            table.row("From", |ui| note_number(ui, &mut slicing.first, 0..=127).on_hover_text("The key that plays the first slice; the others are on those above it"));
            table.text("To", cuts.len().checked_sub(1).map_or(String::new(), |last| note_name(slicing.first + last as u8)));
        });
        row.block(|table| {
            table.heading("Notes");
            table.row("Plays", |ui| {
                let mut plays = if slicing.whole { Play::Whole } else { Play::Held };
                Dropdown::new(("sampler_slice_play", device)).show_value(ui, &mut plays, [Play::Held, Play::Whole].map(|p| (p, p.label())));
                slicing.whole = plays == Play::Whole;
            });
        });
        row.block(|table| {
            table.heading_with("Slices", |ui| widgets::readout_cell(ui, cuts.len().to_string()));
            lay_out = table.button("Make Zones of Them", !cuts.is_empty()).on_hover_text("Each slice a zone beside those there are, to tune, loop or lay out on its own").clicked();
        });
    });
    if lay_out {
        let zones = sounding::slice_zones(&of.slicing, media);
        view.picked = of.add(zones);
        of.slices = false;
        session.action_label = Some("Slices to Zones".into());
    }
}

/// The cuts on the loop's `wave`, to drag, and its slices, which play while they are pressed.
fn cut_wave(wave: &Wave, slicing: &mut Slicing, cuts: &[[f64; 2]], view: &mut View, heads: &[Head], pressed: &mut Option<(u8, f32)>) {
    let color = theme::accent();
    let (rect, painter, response) = (wave.rect(), &wave.painter, &wave.response);
    let key = |k: usize| slicing.first + k as u8;
    for (k, [start, end]) in cuts.iter().enumerate() {
        if heads.iter().any(|h| h.key == key(k)) {
            wave.band(*start, *end, color.gamma_multiply(0.18));
        }
        wave.line(*start, Stroke::new(1.0_f32, theme::select()));
        let (from, to) = (wave.x(*start), wave.x(*end));
        if to - from > 22.0 {
            painter.text(pos2(from + 4.0, rect.bottom() - 3.0), Align2::LEFT_BOTTOM, note_name(key(k)), FontId::proportional(9.5), theme::text_dim());
        }
    }
    wave.heads(heads.iter());
    wave.corner();
    // The first slice starts where the loop does.
    let near = |pos: Pos2| {
        let far = |k: &usize| (wave.x(cuts[*k][0]) - pos.x).abs();
        (1..cuts.len()).filter(|k| far(k) <= REACH).min_by(|a, b| far(a).total_cmp(&far(b)))
    };
    let by_hand = || cuts.iter().skip(1).map(|c| c[0]).collect::<Vec<f64>>();
    let began = response.ctx.input(|i| i.pointer.press_origin());
    if response.drag_started_by(egui::PointerButton::Primary) {
        view.cut = began.and_then(near);
        if view.cut.is_some() {
            (slicing.hand, slicing.cuts) = (by_hand(), Cuts::Hand);
        }
    }
    let pointer = response.interact_pointer_pos();
    if let (Some(cut), Some(pos)) = (view.cut, pointer) {
        if response.dragged() && cut < cuts.len() {
            // Between those either side of it, so they keep their order.
            let least = sampler::SHORTEST_SLICE;
            let at = wave.at(pos.x).min(cuts[cut][1] - least).max(cuts[cut - 1][0] + least);
            if let Some(moved) = slicing.hand.get_mut(cut - 1) {
                *moved = at;
            }
        }
    } else if response.double_clicked()
        && let Some(pos) = pointer
    {
        let mut hand = by_hand();
        match near(pos) {
            Some(cut) => {
                hand.remove(cut - 1);
            }
            None => hand.push(wave.at(pos.x)),
        }
        hand.sort_by(f64::total_cmp);
        (slicing.hand, slicing.cuts) = (hand, Cuts::Hand);
    }
    if !response.dragged() && !response.is_pointer_button_down_on() {
        view.cut = None;
    }
    if response.hover_pos().is_some_and(|p| near(p).is_some()) || view.cut.is_some() {
        response.ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
    } else if response.is_pointer_button_down_on()
        && let Some(pos) = began.filter(|p| rect.contains(*p))
        && let Some(k) = cuts.iter().position(|[start, end]| (*start..*end).contains(&wave.at(pos.x)))
    {
        *pressed = Some((key(k), 0.8));
    }
}

/// The voice every zone and slice goes through.
fn voice(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    let (amp, filter, moves, out) = (theme::solo(), theme::accent(), theme::violet(), theme::clip_loop());
    let playhead = session.transport.playhead;
    table.blocks(4, |row| {
        envelope_block(row, track, device, session, "Amp envelope", [sampler::ATTACK, sampler::HOLD, sampler::DECAY, sampler::SUSTAIN, sampler::RELEASE, sampler::CURVE], None, amp, "What each note does to its samples' level. Curve bends the stages: toward a fast start below zero, a slow one above");
        row.block(|table| {
            table.heading_with("Filter", |ui| toggle(ui, track, device, sampler::FILTER_ON, "On", filter));
            let on = value(track, device, sampler::FILTER_ON, playhead) >= 0.5;
            filter_graph(table, track, device, session, [sampler::FILTER, sampler::CUTOFF, sampler::RESONANCE], on as u8 as f32, if on { filter } else { theme::text_dim() });
            knobs(table, track, device, session, filter, &[(sampler::CUTOFF, "Cutoff"), (sampler::RESONANCE, "Reso"), (sampler::DRIVE, "Drive"), (sampler::KEY_TRACK, "Key Track"), (sampler::FILTER_ENV, "Env Amt"), (sampler::FILTER_VELOCITY, "Velocity")]);
            table.explain("Off, the samples come out as they are. Env Amt is the filter envelope's reach, Velocity how much further open a harder note is");
        });
        envelope_block(row, track, device, session, "Filter envelope", [sampler::F_ATTACK, sampler::F_HOLD, sampler::F_DECAY, sampler::F_SUSTAIN, sampler::F_RELEASE, sampler::F_CURVE], None, filter, "Moves the filter by its Env Amt");
        row.block(|table| {
            table.heading("LFO");
            table.line(|ui| choice(ui, track, device, sampler::LFO_SHAPE, &crate::model::poly::LFO_SHAPES, moves));
            table.row("Sync", |ui| combo(ui, track, device, sampler::LFO_SYNC));
            knobs(table, track, device, session, moves, &[(sampler::LFO_RATE, "Rate"), (sampler::LFO_DELAY, "Delay"), (sampler::LFO_PITCH, "Pitch"), (sampler::LFO_CUTOFF, "Cutoff"), (sampler::LFO_LEVEL, "Level"), (sampler::LFO_PAN, "Pan")]);
            table.explain("Each note's own, starting with it and coming in over its Delay; Sync sets its rate as a note value");
        });
    });
    table.blocks(4, |row| {
        row.block(|table| {
            table.heading_with("Output", |ui| choice(ui, track, device, sampler::VOICES, &crate::model::poly::VOICE_MODES, out));
            knobs(table, track, device, session, out, &[(sampler::VOLUME, "Volume"), (sampler::GLIDE, "Glide")]);
            table.explain("Mono plays one note at a time, each starting afresh; Legato slides a held note into the next (Glide sets how fast) without starting over");
        });
        row.block(|table| {
            table.heading("Velocity");
            let (painter, graph) = table.graph("Velocity", TOUCH_H, Sense::hover());
            let rect = graph.rect.shrink2(vec2(10.0, 8.0));
            let get = |index| value(track, device, index, playhead) as f64;
            let (softer, bends) = (get(sampler::VELOCITY), get(sampler::VELOCITY_CURVE));
            let points = (0..=60).map(|i| i as f32 / 60.0).map(|v| pos2(rect.left() + v * rect.width(), rect.bottom() - sounding::touch(v as f64, softer, bends) as f32 * rect.height())).collect();
            painter.add(Shape::line(points, Stroke::new(1.6_f32, out)));
            knobs(table, track, device, session, out, &[(sampler::VELOCITY, "Amount"), (sampler::VELOCITY_CURVE, "Curve")]);
        });
        row.block(|table| {
            table.heading("Pitch");
            knobs(table, track, device, session, moves, &[(sampler::TRANSPOSE, "Transpose"), (sampler::FINE, "Fine"), (sampler::START, "Start")]);
            table.explain("Start is how far into its sample a note starts: map velocity or a modulator to it");
        });
        row.block(|table| mpe(table, track, device, session));
    });
    table.part(|table| {
        table.heading_with("Grains", |ui| toggle(ui, track, device, sampler::GRAINS, "On", moves));
        knobs(table, track, device, session, moves, &[(sampler::START, "Start"), (sampler::GRAIN_SIZE, "Size"), (sampler::GRAIN_DENSITY, "Density"), (sampler::GRAIN_SPRAY, "Spray"), (sampler::GRAIN_SCAN, "Scan"), (sampler::GRAIN_JITTER, "Jitter"), (sampler::GRAIN_WIDTH, "Width")]);
        table.explain("On, a note plays short pieces of its samples over one another for as long as it is held, at its own pitch wherever they are from: from Start, Spray to either side of it, moving on by Scan (100% is as fast as it was recorded). Loops aren't gone round");
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton};

    /// A hand on what `draw` draws in a table as wide as the map, which leaves it the pointer's doings
    /// a frame at a time.
    struct Hand<D: FnMut(&mut Table<'_>)> {
        ctx: egui::Context,
        draw: D,
        time: f64,
    }

    impl<D: FnMut(&mut Table<'_>)> Hand<D> {
        fn new(draw: D) -> Self {
            let mut hand = Self { ctx: egui::Context::default(), draw, time: 0.0 };
            hand.frame(Vec::new());
            hand.frame(Vec::new());
            hand
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.02;
            let input = egui::RawInput { events, time: Some(self.time), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))), ..Default::default() };
            let draw = &mut self.draw;
            let _ = self.ctx.run(input, |ctx| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                    widgets::table(ui, |table| {
                        table.set_width(MAP_W);
                        draw(table);
                    });
                });
            });
        }

        fn button(&mut self, pos: Pos2, pressed: bool) {
            self.frame(vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }]);
        }

        fn click(&mut self, pos: Pos2) {
            self.frame(vec![Event::PointerMoved(pos)]);
            self.button(pos, true);
            self.button(pos, false);
        }

        fn drag(&mut self, from: Pos2, to: Pos2) {
            // Not the second of a double click.
            self.time += 1.0;
            self.frame(vec![Event::PointerMoved(from)]);
            self.button(from, true);
            for part in [0.4, 0.8, 1.0] {
                self.frame(vec![Event::PointerMoved(from + (to - from) * part)]);
            }
            self.button(to, false);
            self.frame(Vec::new());
        }
    }

    #[test]
    fn zones_are_dragged_by_their_middle_and_their_edges() {
        use std::cell::RefCell;
        let state = RefCell::new((Sampler::default(), View::default(), None, None));
        let zone = |keys: [u8; 2], velocities: [u8; 2], root: u8| Zone { keys, velocities, root, ..Zone::default() };
        state.borrow_mut().0.add([zone([24, 47], [1, 127], 36), zone([48, 71], [1, 64], 60), zone([48, 71], [65, 127], 60)]);
        let mut hand = Hand::new(|table: &mut Table<'_>| {
            let (of, view, pressed, rect) = &mut *state.borrow_mut();
            let at = table.ui().cursor().min;
            *rect = Some(Rect::from_min_size(at, vec2(MAP_W, MAP_H)));
            *pressed = None;
            map(table, of, view, &[], pressed);
        });
        let field = Field::new(state.borrow().3.unwrap());
        let at = |key: f32, velocity: f32| pos2(field.x(key), field.y(velocity));
        let zones = || state.borrow().0.zones.iter().map(|z| (z.keys, z.velocities, z.root)).collect::<Vec<_>>();
        let picked = || state.borrow().1.picked.clone();
        let [low, soft, hard]: [u32; 3] = std::array::from_fn(|k| state.borrow().0.zones[k].id);
        hand.drag(at(36.0, 90.0), at(41.0, 90.0));
        assert_eq!(zones()[0], ([29, 52], [1, 127], 41), "its root goes with it");
        assert_eq!(picked(), [low]);
        hand.drag(at(36.0, 90.0), at(-40.0, 90.0));
        assert_eq!(zones()[0].0, [0, 23], "as far as the keyboard goes");
        hand.drag(at(24.0, 90.0), at(48.0, 90.0));
        assert_eq!(zones()[0], ([0, 47], [1, 127], 12), "an edge leaves the root be");
        // The two over each other, picked together, keep what they share.
        hand.drag(at(80.0, 5.0), at(60.0, 120.0));
        let mut both = picked();
        both.sort();
        assert_eq!(both, [soft, hard]);
        hand.drag(at(72.0, 30.0), at(84.0, 30.0));
        assert_eq!((zones()[1].0, zones()[2].0), ([48, 83], [48, 83]));
        hand.click(at(100.0, 60.0));
        assert!(picked().is_empty(), "nothing is there");
        hand.drag(at(60.0, 64.0) + vec2(0.0, 1.0), at(60.0, 40.0) + vec2(0.0, 1.0));
        assert_eq!((zones()[1].1, zones()[2].1), ([1, 40], [65, 127]));
        // One under another is come to by clicking again.
        state.borrow_mut().0.zones[2].velocities = [1, 127];
        hand.time += 1.0;
        hand.click(at(60.0, 20.0));
        let first = picked();
        hand.time += 1.0;
        hand.click(at(60.0, 20.0));
        assert_ne!(first, picked());
        assert!([soft, hard].contains(&picked()[0]) && picked().len() == 1);
        // The keyboard plays, harder at its front.
        let key = pos2(field.x(64.5), field.keyboard.bottom() - 2.0);
        let before = zones();
        hand.button(key, true);
        let (_, _, pressed, _) = &*state.borrow();
        assert!(pressed.is_some_and(|(key, velocity)| key == 64 && velocity > 0.9), "{pressed:?}");
        assert_eq!(zones(), before);
    }

    #[test]
    fn cuts_are_dragged_made_and_taken_away() {
        use std::cell::RefCell;
        let sound = AudioBuffer::bare(48000, vec![0.1; 48000], vec![0.1; 48000]);
        let state = RefCell::new((Slicing { cuts: Cuts::Equal, parts: 4, ..Slicing::default() }, View::default(), None));
        let mut hand = Hand::new(|table: &mut Table<'_>| {
            let (slicing, view, pressed) = &mut *state.borrow_mut();
            *pressed = None;
            let wave = Wave::show(table, "Loop", Path::new("loop.wav"), &sound, view, 0.0, Color32::RED);
            let cuts = slicing.slices(1.0, &[]);
            cut_wave(&wave, slicing, &cuts, view, &[], pressed);
        });
        let at = |time: f32| pos2(time * MAP_W, 60.0);
        let near = |hand: &[f64], wanted: &[f64]| hand.len() == wanted.len() && hand.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 0.01);
        hand.drag(at(0.5), at(0.6));
        assert!(state.borrow().0.cuts == Cuts::Hand && near(&state.borrow().0.hand, &[0.25, 0.6, 0.75]), "{:?}", state.borrow().0);
        hand.drag(at(0.6), at(0.95));
        assert!(near(&state.borrow().0.hand, &[0.25, 0.745, 0.75]), "a cut stays between those beside it: {:?}", state.borrow().0.hand);
        for (time, wanted) in [(0.4, &[0.25, 0.4, 0.745, 0.75][..]), (0.25, &[0.4, 0.745, 0.75])] {
            hand.time += 1.0;
            hand.click(at(time));
            hand.click(at(time));
            assert!(near(&state.borrow().0.hand, wanted), "{:?}", state.borrow().0.hand);
        }
        hand.time += 1.0;
        hand.button(at(0.5), true);
        assert_eq!(state.borrow().2, Some((37, 0.8)), "the slice from the first cut on");
    }
}
