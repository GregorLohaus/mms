//! The FM Synth's editor: its algorithm as a graph to join the operators in, their envelopes over one
//! another, and a note as it comes out; the operators side by side; everything there is to the one
//! picked, with the whole matrix; and what goes over them all.

use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::devices::param_cell;
use super::fx_editor::set;
use super::synth_editor::{choice, combo, knobs, mpe, toggle, tuning, value};
use super::theme;
use super::widgets::{self, Handle, Table};
use crate::audio::fm::{NOTE, preview};
use crate::audio::voices::points_between;
use crate::model::dx7;
use crate::model::fm::{self, OPS};
use crate::model::{ParamTarget, Track, Uid, poly};
use crate::session::Session;

/// Six operators across.
const WIDTH: f32 = 1106.0;
const GRAPH_H: f32 = 196.0;
/// The rate a note is drawn from.
const RATE: f32 = 48000.0;
/// When it is looked at, in seconds: as it starts, and once it has settled.
const MOMENTS: [f32; 2] = [0.02, 0.6];
/// An operator in the graph.
const BOX: egui::Vec2 = vec2(28.0, 20.0);

fn op_color(op: usize) -> Color32 {
    [theme::accent(), theme::clip_loop(), theme::violet(), theme::solo(), theme::live(), theme::arm()][op % OPS]
}

fn real(track: &Track, device: Uid, index: usize) -> f32 {
    track.param(ParamTarget::Device { device, param: index }).map_or(0.0, |p| p.denormalize(p.value))
}

/// How the operators are joined: which move which others, and which are heard.
#[derive(Clone, Copy)]
struct Joined {
    into: [[bool; OPS]; OPS],
    heard: [bool; OPS],
}

impl Joined {
    fn of(amount: impl Fn(usize) -> f32) -> Self {
        Self { into: std::array::from_fn(|from| std::array::from_fn(|to| amount(fm::amount(from, to)) > 0.0)), heard: std::array::from_fn(|o| amount(fm::OUT_BASE + o) > 0.0) }
    }

    /// Whether what `from` does to `to` goes back up: to itself, or, where they go round in a circle, to
    /// one with a higher number.
    fn back(&self) -> [[bool; OPS]; OPS] {
        let mut reaches = self.into;
        for via in 0..OPS {
            for from in 0..OPS {
                for to in 0..OPS {
                    reaches[from][to] |= reaches[from][via] && reaches[via][to];
                }
            }
        }
        std::array::from_fn(|from| std::array::from_fn(|to| self.into[from][to] && (from == to || from < to && reaches[to][from])))
    }

    /// Where each operator stands: its place along its row, and its row, those that only sound (or do
    /// nothing) at the bottom, 0, and every other over all it moves.
    fn places(&self) -> [(f32, usize); OPS] {
        let back = self.back();
        let down = |from: usize| (0..OPS).filter(move |to| self.into[from][*to] && !back[from][*to]);
        let mut rows = [0usize; OPS];
        for _ in 0..OPS {
            for from in 0..OPS {
                rows[from] = down(from).map(|to| rows[to] + 1).max().unwrap_or(0);
            }
        }
        let idle = |o: usize| !self.heard[o] && down(o).next().is_none();
        // From the left as they are numbered, those that do nothing last; then each over the middle of
        // what it moves and under that of what moves it, a place apart from its neighbours.
        let mut across: [f32; OPS] = std::array::from_fn(|o| if idle(o) { (OPS + o) as f32 } else { o as f32 });
        let mean = |across: &[f32; OPS], of: &mut dyn Iterator<Item = usize>| {
            let (sum, count) = of.fold((0.0, 0), |(s, n), o| (s + across[o], n + 1));
            (count > 0).then(|| sum / count as f32)
        };
        for pass in 0..8 {
            let last = pass % 2 == 1;
            for k in 0..OPS {
                let row = if last { OPS - 1 - k } else { k };
                let mut here: Vec<(f32, usize)> = (0..OPS)
                    .filter(|o| rows[*o] == row)
                    .map(|o| {
                        let near = if last { mean(&across, &mut (0..OPS).filter(|from| down(*from).any(|to| to == o))) } else { mean(&across, &mut down(o)) };
                        (near.unwrap_or(across[o]), o)
                    })
                    .collect();
                here.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                let mut at = f32::NEG_INFINITY;
                let mut over = 0.0;
                for (want, o) in &here {
                    at = want.max(at + 1.0);
                    across[*o] = at;
                    over += at - want;
                }
                here.iter().for_each(|(_, o)| across[*o] -= over / here.len() as f32);
            }
        }
        std::array::from_fn(|o| (across[o], rows[o]))
    }
}

/// What the graph's handles set.
#[derive(Clone, Copy, PartialEq)]
enum Grip {
    /// Joins an operator to what it is dragged to.
    Plug(usize),
    /// How far one moves another.
    Link(usize, usize),
}

/// The algorithm: each operator over those it moves, the heard ones on the line at the bottom, a link
/// as thick as it is strong. An operator's plug dragged to another joins the two, or parts them, to the
/// bottom, has it heard or not; a link's ring dragged up and down is how strong it is.
fn graph(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, picked: &mut usize) {
    let (painter, graph) = table.graph("Algorithm", GRAPH_H, Sense::click_and_drag());
    let rect = graph.rect;
    let joined = Joined::of(|i| real(track, device, i));
    let (places, back) = (joined.places(), joined.back());
    let plot = rect.shrink2(vec2(34.0, 12.0));
    let floor = plot.bottom() - 4.0;
    let (left, right) = places.iter().fold((f32::MAX, f32::MIN), |(l, r), p| (l.min(p.0), r.max(p.0)));
    let rows = places.iter().map(|p| p.1).max().unwrap_or(0) + 1;
    let apart = vec2((plot.width() / (right - left).max(1.0)).min(66.0), ((floor - 10.0 - plot.top()) / rows as f32).min(58.0));
    let middle = (left + right) / 2.0;
    let at = |o: usize| pos2(plot.center().x + (places[o].0 - middle) * apart.x, floor - 14.0 - BOX.y / 2.0 - places[o].1 as f32 * apart.y);
    let boxes: [Rect; OPS] = std::array::from_fn(|o| Rect::from_center_size(at(o), BOX));
    let on: [bool; OPS] = std::array::from_fn(|o| real(track, device, fm::op(o, fm::ON)) >= 0.5);
    let tint = |o: usize| op_color(o).gamma_multiply(if on[o] { 1.0 } else { 0.35 });
    let thick = |points: f32| 1.0 + points / 100.0 * 2.5;

    painter.line_segment([pos2(plot.left() - 20.0, floor), pos2(plot.right() + 20.0, floor)], Stroke::new(2.0_f32, theme::text_dim()));
    painter.text(pos2(plot.right() + 20.0, floor - 3.0), Align2::RIGHT_BOTTOM, "Out", FontId::proportional(9.5), theme::text_dim());
    let mut grips = Vec::new();
    for from in 0..OPS {
        let plug = boxes[from].center_bottom();
        if joined.heard[from] {
            painter.line_segment([plug, pos2(plug.x, floor)], Stroke::new(thick(real(track, device, fm::OUT_BASE + from)), tint(from)));
        }
        for to in (0..OPS).filter(|to| joined.into[from][*to]) {
            let stroke = Stroke::new(thick(real(track, device, fm::amount(from, to))), tint(from));
            let name = if from == to { "how far it moves itself" } else { "how far one moves the other" };
            let ring = if back[from][to] {
                // Round the side, up to where it goes back in.
                let (a, b) = (boxes[from].right_center(), boxes[to].right_center());
                let (out, top) = (a.x.max(b.x) + 12.0, if from == to { boxes[to].top() - 6.0 } else { b.y });
                let mut round = vec![a, pos2(out, a.y), pos2(out, top)];
                round.extend(if from == to { vec![pos2(b.x - 6.0, top), pos2(b.x - 6.0, boxes[to].top())] } else { vec![b] });
                painter.add(Shape::line(round, stroke));
                pos2(out, (a.y + top) / 2.0)
            } else {
                let end = boxes[to].center_top();
                painter.line_segment([plug, end], stroke);
                plug + (end - plug) * 0.55
            };
            grips.push(Handle::new(Grip::Link(from, to), name, ring, tint(from)).bends());
        }
        grips.push(Handle::new(Grip::Plug(from), "what it is joined to", plug, tint(from)));
    }
    for (o, area) in boxes.iter().enumerate() {
        let lit = *picked == o;
        painter.rect_filled(*area, 0.0, if lit { tint(o) } else { theme::panel() });
        painter.rect_stroke(*area, 0.0, Stroke::new(1.5_f32, tint(o)), egui::StrokeKind::Inside);
        painter.text(area.center(), Align2::CENTER_CENTER, (o + 1).to_string(), FontId::proportional(12.0), if lit { theme::contrast_text(op_color(o)) } else { theme::text() });
    }
    // Which operator is at `p`, or the output (`OPS`).
    let under = |p: Pos2| boxes.iter().position(|b| b.expand(5.0).contains(p)).or_else(|| (p.y > floor - 8.0).then_some(OPS));
    let held = widgets::handles(&painter, &graph, &grips);
    let mut says = String::new();
    match held.on.map(|h| h.sets) {
        Some(Grip::Plug(from)) => {
            if let Some((_, to)) = held.dragged() {
                painter.line_segment([boxes[from].center_bottom(), to], Stroke::new(2.0_f32, op_color(from)));
                let what = match under(to) {
                    Some(OPS) if joined.heard[from] => format!("{} not heard", from + 1),
                    Some(OPS) => format!("{} heard", from + 1),
                    Some(to) if joined.into[from][to] => format!("Part {} from {}", from + 1, to + 1),
                    Some(to) if to == from => format!("{} into itself", from + 1),
                    Some(to) => format!("{} into {}", from + 1, to + 1),
                    None => "Drag to an operator, or to Out".into(),
                };
                says = what;
            } else if graph.drag_stopped()
                && let Some(to) = graph.interact_pointer_pos().and_then(under)
            {
                let index = if to == OPS { fm::OUT_BASE + from } else { fm::amount(from, to) };
                let parts = real(track, device, index) > 0.0;
                let points = if parts { 0.0 } else if to == from { 60.0 } else { 100.0 };
                set(track, device, index, points);
                if !parts {
                    set(track, device, fm::op(from, fm::ON), 1.0);
                }
                *picked = from;
                session.action_label = Some(if parts { "Part Operators".into() } else { "Join Operators".into() });
            } else {
                says = format!("Drag from {} to what it moves, or to Out", from + 1);
            }
        }
        Some(Grip::Link(from, to)) => {
            let target = ParamTarget::Device { device, param: fm::amount(from, to) };
            if held.dragged().is_some()
                && let Some(p) = track.param_mut(target)
            {
                // Never quite to nothing: the link would go from under the pointer.
                p.value = (p.value - graph.drag_delta().y / 160.0).clamp(0.01, 1.0);
            }
            says = format!("{} · {:.0}", track.param(target).map_or("", |p| &p.name), real(track, device, fm::amount(from, to)));
        }
        None => {
            if graph.clicked()
                && let Some(o) = graph.interact_pointer_pos().and_then(under).filter(|o| *o < OPS)
            {
                *picked = o;
            }
        }
    }
    painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, says, FontId::proportional(10.0), theme::text_dim());
}

/// Every operator's envelope, the picked one's in front with handles: up to its Peak, on to its Break
/// and its Sustain, held, and let go to its End. Each stage is as wide as its time is long by how many
/// times over it is, so a millisecond and a minute both show.
fn envelopes(table: &mut Table<'_>, track: &mut Track, device: Uid, picked: usize) {
    let (painter, graph) = table.graph("Envelopes", GRAPH_H, Sense::click_and_drag());
    let rect = graph.rect;
    let plot = Rect::from_min_max(rect.min + vec2(12.0, 24.0), rect.max - vec2(12.0, 18.0));
    let held_w = plot.width() * 0.1;
    let stage_w = (plot.width() - held_w) / 4.0;
    let y = |level: f32| plot.bottom() - level / 100.0 * plot.height();
    for k in 0..=4 {
        let level = k as f32 * 25.0;
        painter.line_segment([pos2(plot.left(), y(level)), pos2(plot.right(), y(level))], Stroke::new(1.0_f32, theme::grid_sub()));
    }
    let knob = |track: &Track, index: usize| track.param(ParamTarget::Device { device, param: index }).map_or(0.0, |p| p.value);
    // Where each stage of `o`'s ends, and the points of the line through them.
    let shape = |track: &Track, o: usize| {
        let levels: [f32; 4] = std::array::from_fn(|k| real(track, device, fm::op(o, fm::LEVELS + k)));
        let mut x = plot.left();
        let mut from = levels[3];
        let mut line = vec![pos2(x, y(from))];
        let ends: [Pos2; 4] = std::array::from_fn(|k| {
            if k == 3 {
                x += held_w;
                line.push(pos2(x, y(from)));
            }
            let start = x;
            x += knob(track, fm::op(o, fm::TIMES + k)) * stage_w;
            for i in 1..=16 {
                let part = i as f32 / 16.0;
                line.push(pos2(start + (x - start) * part, y(points_between(from as f64 / 100.0, levels[k] as f64 / 100.0, part as f64) as f32 * 100.0)));
            }
            from = levels[k];
            pos2(x, y(from))
        });
        (ends, line)
    };
    for o in (0..OPS).filter(|o| *o != picked && real(track, device, fm::op(*o, fm::ON)) >= 0.5) {
        painter.add(Shape::line(shape(track, o).1, Stroke::new(1.0_f32, op_color(o).gamma_multiply(0.45))));
    }
    let color = op_color(picked);
    let (ends, line) = shape(track, picked);
    for (k, name) in fm::TIME_NAMES.iter().enumerate() {
        let from = if k == 3 { ends[2].x + held_w } else if k == 0 { plot.left() } else { ends[k - 1].x };
        painter.line_segment([pos2(ends[k].x, plot.top()), pos2(ends[k].x, plot.bottom())], Stroke::new(1.0_f32, theme::grid_beat()));
        if ends[k].x - from > 30.0 {
            painter.text(pos2((from + ends[k].x) / 2.0, rect.bottom() - 3.0), Align2::CENTER_BOTTOM, name, FontId::proportional(9.0), theme::text_dim());
        }
    }
    painter.add(Shape::line(line, Stroke::new(2.0_f32, color)));
    let grips: [Handle<'_, usize>; 4] = std::array::from_fn(|k| Handle::new(k, fm::LEVEL_NAMES[k], ends[k], color));
    let held = widgets::handles(&painter, &graph, &grips);
    if let Some((k, to)) = held.dragged() {
        let from = if k == 3 { ends[2].x + held_w } else if k == 0 { plot.left() } else { ends[k - 1].x };
        if let Some(p) = track.param_mut(ParamTarget::Device { device, param: fm::op(picked, fm::TIMES + k) }) {
            p.value = ((to.x - from) / stage_w).clamp(0.0, 1.0);
        }
        set(track, device, fm::op(picked, fm::LEVELS + k), (plot.bottom() - to.y) / plot.height() * 100.0);
    }
    let says = match held.on.map(|h| h.sets) {
        Some(k) => {
            let text = |field: usize| track.param(ParamTarget::Device { device, param: fm::op(picked, field) }).map_or(String::new(), |p| format!("{} {}", p.name, p.format(p.value)));
            format!("{} · {}", text(fm::TIMES + k), text(fm::LEVELS + k))
        }
        None => format!("Operator {}", picked + 1),
    };
    painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, says, FontId::proportional(10.0), theme::text_dim());
}

/// A note as it comes out at each of `MOMENTS`: two of its cycles, and its spectrum.
struct Sound {
    waves: [Vec<f32>; 2],
    samples: [std::collections::VecDeque<f32>; 2],
}

/// The note, kept until a parameter changes.
fn sound(ui: &Ui, device: Uid, params: &[f32]) -> Arc<Sound> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    params.iter().for_each(|v| v.to_bits().hash(&mut h));
    let hash = h.finish();
    let id = egui::Id::new(("fm_sound", device));
    if let Some((k, sound)) = ui.ctx().data(|d| d.get_temp::<(u64, Arc<Sound>)>(id))
        && k == hash
    {
        return sound;
    }
    let size = super::spectrum::SIZE;
    let note = preview(params, MOMENTS[1] + size as f32 / RATE + 0.01, RATE);
    let cycle = RATE as f64 / crate::audio::dsp::midi_hz(NOTE as f64);
    let from = MOMENTS.map(|t| (t * RATE) as usize);
    // From a whole number of cycles in, so that both start at the same place of one.
    let wave = |from: usize| {
        let start = ((from as f64 / cycle).round() * cycle).round() as usize;
        note[start..start + (2.0 * cycle) as usize].to_vec()
    };
    let sound = Arc::new(Sound { waves: from.map(wave), samples: from.map(|f| note[f..f + size].iter().copied().collect()) });
    ui.ctx().data_mut(|d| d.insert_temp(id, (hash, sound.clone())));
    sound
}

fn sound_picture(table: &mut Table<'_>, track: &Track, device: Uid) {
    let params: Vec<f32> = track.devices.iter().find(|d| d.id == device).map_or_else(Vec::new, |d| d.params.iter().map(|p| p.denormalize(p.value)).collect());
    let sound = sound(table.ui(), device, &params);
    let (painter, graph) = table.graph("Sound", GRAPH_H, Sense::hover());
    let rect = graph.rect;
    let (top, below) = rect.split_top_bottom_at_fraction(0.42);
    let plot = Rect::from_min_max(top.min + vec2(10.0, 16.0), top.max - vec2(10.0, 4.0));
    painter.line_segment([pos2(plot.left(), plot.center().y), pos2(plot.right(), plot.center().y)], Stroke::new(1.0_f32, theme::grid_beat()));
    let peak = sound.waves.iter().flatten().fold(1e-4f32, |m, v| m.max(v.abs()));
    let colors = [theme::accent(), theme::text_dim()];
    for (wave, color) in sound.waves.iter().zip(colors).rev() {
        let x = |i: usize| plot.left() + i as f32 / (wave.len() - 1) as f32 * plot.width();
        painter.add(Shape::line(wave.iter().enumerate().map(|(i, v)| pos2(x(i), plot.center().y - v / peak * plot.height() / 2.0)).collect(), Stroke::new(1.5_f32, color)));
    }
    let below = below.shrink2(vec2(1.0, 1.0));
    super::spectrum::frequency_grid(&painter, below);
    let freqs = super::spectrum::frequencies(below);
    let heights = |k: usize| super::spectrum::levels(&sound.samples[k], RATE, &freqs).unwrap_or_default().into_iter().map(super::spectrum::height).collect::<Vec<f32>>();
    super::spectrum::draw(&painter, below, [heights(1), heights(0)], colors[1], [colors[0]; 3], [0.0, 1.0]);
    let mut left = rect.left_top() + vec2(6.0, 4.0);
    for (text, color) in [("C3 as it starts", colors[0]), ("and after half a second", colors[1])] {
        left.x += painter.text(left, Align2::LEFT_TOP, text, FontId::proportional(10.0), color).width() + 6.0;
    }
}

/// The voices of the last DX7 file read into a device, and which of them it was set to.
#[derive(Clone)]
struct Bank {
    voices: Arc<Vec<dx7::Voice>>,
    chosen: usize,
}

fn bank_id(device: Uid) -> egui::Id {
    egui::Id::new(("fm_bank", device))
}

/// Sets `device` to a DX7's voice, as one step to undo.
pub fn load_voice(track: &mut Track, device: Uid, voice: &dx7::Voice, session: &mut Session) {
    if let Some(d) = track.devices.iter_mut().find(|d| d.id == device) {
        voice.set(d);
        d.preset = None;
        session.action_label = Some(format!("Load {}", voice.name));
    }
}

/// Joins the operators of `device` as algorithm `index` has them, as one step to undo.
pub fn load_algorithm(track: &mut Track, device: Uid, index: usize, session: &mut Session) {
    if let Some(d) = track.devices.iter_mut().find(|d| d.id == device) {
        fm::set_algorithm(&mut d.params, index, None);
        session.action_label = Some(format!("Algorithm {}", index + 1));
    }
}

/// The algorithm to pick and the DX7 voices to read, and where a file of several has been read, which.
fn picker(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    let mut read = false;
    table.heading_with("Algorithm", |ui| {
        read = widgets::at_end(ui, |ui| widgets::segment(ui, false, "DX7…").on_hover_text("Read the voices of a DX7 from a .syx file: one, or a bank of 32").clicked());
        let now = track.devices.iter().find(|d| d.id == device).and_then(|d| fm::algorithm_of(&d.params));
        let mut chosen = now;
        let own = now.is_none().then(|| (None, "Own".to_string()));
        widgets::Dropdown::new(("fm_algorithm", device)).show_value(ui, &mut chosen, own.into_iter().chain((0..fm::ALGORITHMS.len()).map(|i| (Some(i), (i + 1).to_string()))));
        if let Some(index) = chosen.filter(|_| chosen != now) {
            load_algorithm(track, device, index, session);
        }
    });
    let id = bank_id(device);
    if read && let Some(path) = crate::platform::file_dialog().add_filter("DX7 voices", &["syx"]).set_title("Read DX7 voices").pick_file() {
        match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|bytes| dx7::read(&bytes)) {
            Ok(voices) => {
                load_voice(track, device, &voices[0], session);
                table.ui().data_mut(|d| d.insert_temp(id, Bank { voices: Arc::new(voices), chosen: 0 }));
            }
            Err(e) => session.status = Some((format!("{}: {e}", path.display()), std::time::Instant::now())),
        }
    }
    if let Some(mut bank) = table.ui().data(|d| d.get_temp::<Bank>(id)).filter(|b| b.voices.len() > 1) {
        let was = bank.chosen;
        table.row("Voice", |ui| widgets::Dropdown::new(("fm_bank", device)).show_value(ui, &mut bank.chosen, bank.voices.iter().enumerate().map(|(i, v)| (i, format!("{} {}", i + 1, v.name)))));
        if bank.chosen != was {
            load_voice(track, device, &bank.voices[bank.chosen], session);
            table.ui().data_mut(|d| d.insert_temp(id, bank));
        }
    }
}

/// How far each operator (a row) moves each (a column), and how much of it is heard.
fn matrix(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    table.title("Matrix", "what each row does to each column");
    table.line(|ui| {
        widgets::columns(ui, OPS + 2, |ui, k| {
            let name = if k == 0 { String::new() } else if k > OPS { "Out".into() } else { k.to_string() };
            widgets::column_heading(ui, &name);
        });
    });
    for from in 0..OPS {
        table.line(|ui| {
            widgets::columns(ui, OPS + 2, |ui, k| {
                if k == 0 {
                    widgets::column_heading(ui, &(from + 1).to_string());
                    return;
                }
                let param = if k > OPS { fm::OUT_BASE + from } else { fm::amount(from, k - 1) };
                param_cell(ui, track, ParamTarget::Device { device, param }, "", op_color(from), session);
            });
        });
    }
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    table.set_width(WIDTH);
    let playhead = session.transport.playhead;
    let id = egui::Id::new(("fm_op", device));
    let mut picked = table.ui().data(|d| d.get_temp::<usize>(id)).unwrap_or(0).min(OPS - 1);
    table.blocks(3, |row| {
        row.block(|table| {
            picker(table, track, device, session);
            graph(table, track, device, session, &mut picked);
        });
        row.block(|table| {
            table.title("Envelopes", "level over time");
            envelopes(table, track, device, picked);
        });
        row.block(|table| {
            table.title("Sound", "wave and spectrum");
            sound_picture(table, track, device);
        });
    });
    table.blocks(OPS, |row| {
        for o in 0..OPS {
            let (at, color) = (|field: usize| fm::op(o, field), op_color(o));
            row.block(|table| {
                table.line(|ui| {
                    if widgets::segment_in(ui, picked == o, (o + 1).to_string(), color).on_hover_text("Show all there is to this operator below").clicked() {
                        picked = o;
                    }
                    toggle(ui, track, device, at(fm::ON), "On", color);
                    combo(ui, track, device, at(fm::WAVE));
                });
                let fixed = value(track, device, at(fm::FIXED), playhead) >= 0.5;
                let pitch = if fixed { [(at(fm::FREQ), "Freq"), (at(fm::START), "Start")] } else { [(at(fm::RATIO), "Ratio"), (at(fm::FINE), "Fine")] };
                knobs(table, track, device, session, color, &[pitch[0], pitch[1], (at(fm::LEVEL), "Level"), (fm::OUT_BASE + o, "Out"), (fm::amount(o, o), "Feedback"), (at(fm::VELOCITY), "Velocity")]);
            });
        }
    });
    let (at, color) = (|field: usize| fm::op(picked, field), op_color(picked));
    table.blocks(4, |row| {
        row.block(|table| {
            table.title(&format!("Operator {}", picked + 1), "its envelope");
            let stages: [(usize, &str); 8] = std::array::from_fn(|k| if k < 4 { (at(fm::TIMES + k), fm::TIME_NAMES[k]) } else { (at(fm::LEVELS + k - 4), fm::LEVEL_NAMES[k - 4]) });
            knobs(table, track, device, session, color, &stages);
            table.explain("To the Peak over the Attack, the Break over the Decay, the Sustain over the Fade. The Release is what falling all the way takes: from lower, it is there sooner");
        });
        row.block(|table| {
            table.heading_with(&format!("{} Pitch", picked + 1), |ui| choice(ui, track, device, at(fm::FIXED), &["Ratio", "Fixed"], color));
            knobs(table, track, device, session, color, &[(at(fm::RATIO), "Ratio"), (at(fm::FINE), "Fine"), (at(fm::FREQ), "Freq"), (at(fm::OP_DETUNE), "Detune"), (at(fm::START), "Start"), (at(fm::PAN), "Pan"), (at(fm::FOLLOW), "LFO")]);
            table.explain("A ratio of the note, or a pitch of its own in Hz. Start is where in its cycle a note begins it; LFO is how much its level follows the LFO's");
        });
        row.block(|table| {
            table.heading(&format!("{} Keys", picked + 1));
            knobs(table, track, device, session, color, &[(at(fm::VELOCITY), "Velocity"), (at(fm::KEY_POINT), "Point"), (at(fm::KEY_LEFT), "Left"), (at(fm::KEY_RIGHT), "Right"), (at(fm::KEY_RATE), "Rate")]);
            table.row("Left", |ui| choice(ui, track, device, at(fm::LEFT_CURVE), &fm::CURVES, color));
            table.row("Right", |ui| choice(ui, track, device, at(fm::RIGHT_CURVE), &fm::CURVES, color));
            table.explain("How its level goes down the keys left of the Point and up those right of it; Rate has its envelope go sooner up the keys");
        });
        row.block(|table| matrix(table, track, device, session));
    });
    let (moves, bend, out) = (theme::violet(), theme::clip_loop(), theme::text_dim());
    table.blocks(4, |row| {
        row.block(|table| {
            table.heading_with("LFO", |ui| combo(ui, track, device, fm::LFO_SHAPE));
            table.row("Sync", |ui| combo(ui, track, device, fm::LFO_SYNC));
            knobs(table, track, device, session, moves, &[(fm::LFO_RATE, "Rate"), (fm::LFO_DELAY, "Delay"), (fm::LFO_PITCH, "Pitch"), (fm::LFO_LEVEL, "Level")]);
            table.explain("Each note's own, starting with it. Level turns down the operators that follow it: a modulator's opens and closes the tone, a heard one's trembles");
            table.heading("Tuning");
            tuning(table, track, device, session, fm::TUNING);
            knobs(table, track, device, session, moves, &[(fm::TUNING_ROOT, "Root"), (fm::TUNE, "Tune"), (fm::DRIFT, "Drift")]);
        });
        row.block(|table| {
            table.heading("Pitch envelope");
            let stages: [(usize, &str); 8] = std::array::from_fn(|k| if k < 4 { (fm::PITCH_TIMES + k, fm::TIME_NAMES[k]) } else { (fm::PITCH_LEVELS + k - 4, fm::LEVEL_NAMES[k - 4]) });
            knobs(table, track, device, session, bend, &stages);
            knobs(table, track, device, session, bend, &[(fm::PITCH_ENV, "Depth")]);
            table.explain("Bends the whole note, as far as Depth at a level of 100, from its End to its Peak, Break and Sustain and back to its End once let go");
        });
        row.block(|table| {
            table.heading_with("Unison", |ui| choice(ui, track, device, fm::PHASE, &poly::PHASES, bend));
            knobs(table, track, device, session, bend, &[(fm::UNISON, "Voices"), (fm::DETUNE, "Detune"), (fm::WIDTH, "Width"), (fm::BLEND, "Blend")]);
            table.explain("Every operator as many times over, a little apart. Reset starts each note alike; Random, wherever its operators happen to be, as one left to run");
        });
        row.block(|table| {
            table.heading_with("Output", |ui| choice(ui, track, device, fm::VOICES, &poly::VOICE_MODES, out));
            knobs(table, track, device, session, out, &[(fm::VOLUME, "Volume"), (fm::BRIGHTNESS, "Brightness"), (fm::GLIDE, "Glide")]);
            table.explain("Brightness is how far all of them move one another at once. Mono plays one note at a time, each starting afresh; Legato slides a held note into the next");
            mpe(table, track, device, session);
        });
    });
    table.ui().data_mut(|d| d.insert_temp(id, picked));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Device;

    #[test]
    fn every_algorithm_has_a_picture_with_each_operator_over_what_it_moves() {
        let mut device = Device::create("FM Synth", Uid(1)).unwrap();
        for index in 0..fm::ALGORITHMS.len() {
            fm::set_algorithm(&mut device.params, index, None);
            let joined = Joined::of(|i| device.params[i].value);
            let (places, back) = (joined.places(), joined.back());
            for a in 0..OPS {
                assert!(joined.heard[a] == (places[a].1 == 0), "{}: {places:?}", index + 1);
                for b in 0..OPS {
                    assert!(a == b || places[a].1 != places[b].1 || (places[a].0 - places[b].0).abs() > 0.99, "{}: {} and {} on one another: {places:?}", index + 1, a + 1, b + 1);
                    assert!(!joined.into[a][b] || back[a][b] || places[a].1 > places[b].1, "{}: {} moves {}: {places:?}", index + 1, a + 1, b + 1);
                }
            }
            assert_eq!(back.iter().flatten().filter(|b| **b).count(), 1, "{} has its feedback", index + 1);
        }
    }
}
