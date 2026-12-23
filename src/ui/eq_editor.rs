//! The editors of the EQ and the Dynamic EQ: one picture of their bands for both, with a dot to drag
//! for each, over the spectrum before and after; and, for the Dynamic EQ, how far each band's gain
//! moves and has moved, and how loud what moves it is.

use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::devices::sidechain_picker;
use super::fx_editor::{PLOT_H, SIDE_W, WIDTH, latest, set};
use super::spectrum::{self, frequency_grid, log_x, x_hz};
use super::synth_editor::{choice, knob, value};
use super::theme;
use super::widgets::{self, Handle, Table, handles, name_area};
use crate::audio::dynamic_eq::Moving;
use crate::audio::eq::{EqBand, eq_curves};
use crate::model::{ParamTarget, Sidechain, Track, Uid, dynamic_eq as d, eq};
use crate::session::Session;

/// How far from its middle a band's dot takes the pointer.
const HIT: f32 = 9.0;
/// How far up or down the plot reaches, in dB.
const RANGE: f32 = 24.0;
/// How tall the Dynamic EQ's levels are, a lane for each band.
const LEVELS_H: f32 = 132.0;
/// The quietest its levels show, in dB: as low as a threshold goes.
const QUIET: f32 = -80.0;

/// A device whose bands are the EQ's: how its editor speaks of them and where their parameters are.
struct Bands {
    title: &'static str,
    hint: &'static str,
    count: usize,
    /// The first of a band's parameters, where the EQ's own seven start, and how many it has.
    first: fn(usize) -> usize,
    params: usize,
    types: &'static [&'static str],
}

const EQ: Bands = Bands {
    title: "EQ",
    hint: "double-click to add or remove a band, drag it, scroll on it for its width, right-click for its type, slope and place",
    count: eq::BANDS,
    first: |i| eq::band(i, 0),
    params: eq::BAND_PARAMS,
    types: &eq::TYPES,
};

const DYNAMIC: Bands = Bands {
    title: "Dynamic EQ",
    hint: "drag a band's dot for its gain, its ring for how far that moves; double-click to add or remove one, scroll on it for its width",
    count: d::BANDS,
    first: |i| d::band(i, 0),
    params: d::BAND_PARAMS,
    types: &d::TYPES,
};

/// How far a band's gain moves, and has moved now while it plays, in dB.
#[derive(Clone, Copy)]
struct Reach {
    range: f32,
    now: Option<f32>,
}

/// The colour of a band slot.
fn band_color(i: usize) -> Color32 {
    [theme::accent(), theme::clip_loop(), theme::solo(), theme::violet(), theme::arm(), theme::live(), theme::wave_high(), theme::wave_low()][i % eq::BANDS]
}

/// The bands' plot: where its frequencies and gains are.
struct Plot {
    rect: Rect,
    xs: Vec<f32>,
    freqs: Vec<f32>,
    /// The rate the engine runs at, as the bands are played there.
    rate: f32,
}

impl Plot {
    fn new(rect: Rect, rate: f32) -> Self {
        let xs: Vec<f32> = (0..=rect.width() as usize).map(|i| rect.left() + i as f32).collect();
        let freqs = xs.iter().map(|x| x_hz(rect, *x)).collect();
        Self { rect, xs, freqs, rate }
    }

    fn y(&self, db: f32) -> f32 {
        self.rect.center().y - db / RANGE * self.rect.height() * 0.5
    }

    fn db(&self, y: f32) -> f32 {
        ((self.rect.center().y - y) / (self.rect.height() * 0.5) * RANGE).clamp(-RANGE, RANGE)
    }

    fn line(&self, values: &[f32]) -> Vec<Pos2> {
        self.xs.iter().zip(values).map(|(x, db)| pos2(*x, self.y(db.clamp(-RANGE * 1.2, RANGE * 1.2)))).collect()
    }

    fn band(&self, band: &EqBand) -> Vec<Pos2> {
        self.line(&band.curve(&self.freqs, self.rate))
    }

    /// Where a band's dot is, its gain at `gain`.
    fn dot(&self, band: &EqBand, gain: f32) -> Pos2 {
        pos2(log_x(self.rect, band.freq), self.y(if eq::has_gain(band.kind) { gain.clamp(-RANGE, RANGE) } else { 0.0 }))
    }

    /// Everything the bands do together: one curve while every band works on both sides; else the
    /// middle's (solid) and the sides' (dashed), the left's and the right's (dimmer), each named at
    /// its right end. `under` them, thinner and dimmer and with no names, where the bands are only set.
    fn total(&self, painter: &Painter, bands: &[EqBand], under: bool) {
        let (width, shade) = if under { (1.2_f32, 0.45) } else { (2.0, 1.0) };
        let curves = eq_curves(bands, &self.freqs, self.rate);
        let mut named: Vec<f32> = Vec::new();
        for (k, (place, curve)) in curves.iter().enumerate() {
            let points = self.line(curve);
            let stroke = Stroke::new(width, if k < 2 { theme::text() } else { theme::text_dim() }.gamma_multiply(shade));
            if k % 2 == 1 {
                painter.extend(Shape::dashed_line(&points, stroke, 6.0, 4.0));
            } else {
                painter.add(Shape::line(points.clone(), stroke));
            }
            if curves.len() > 1
                && !under
                && let Some(end) = points.last()
            {
                let mut y = end.y - 3.0;
                while named.iter().any(|n| (n - y).abs() < 11.0) {
                    y += 11.0;
                }
                named.push(y);
                painter.text(pos2(self.rect.right() - 4.0, y), Align2::RIGHT_BOTTOM, eq::PLACES[*place], FontId::proportional(9.0), stroke.color);
            }
        }
    }
}

/// Fills what is between two lines across a plot.
fn fill_between(painter: &Painter, one: &[Pos2], other: &[Pos2], color: Color32) {
    let mut mesh = egui::Mesh::default();
    for (a, b) in one.iter().zip(other) {
        let k = mesh.vertices.len() as u32;
        mesh.colored_vertex(*a, color);
        mesh.colored_vertex(*b, color);
        if k > 0 {
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// The bands' picture: their curves over the spectrum and a dot for each to drag, and for those that
/// move (`reach`, empty for the EQ's) how far they do. Gives which is chosen; none, to begin with,
/// for the EQ.
fn canvas(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, kind: &Bands, bands: &[Option<EqBand>], reach: &[Reach]) -> Option<usize> {
    let selected_key = egui::Id::new(("eq_selected", device));
    let kept = table.ui().data(|d| d.get_temp::<Option<usize>>(selected_key));
    let mut selected = kept.unwrap_or(if reach.is_empty() { None } else { bands.iter().position(Option::is_some) }).filter(|i| bands[*i].is_some());
    table.title(kind.title, kind.hint);
    let (painter, graph) = table.graph("Curve", PLOT_H, Sense::click());
    let (ui, rect) = (table.ui(), graph.rect);
    let plot = Plot::new(rect, session.tap_rate);
    frequency_grid(&painter, rect);
    for db in [-12.0, 0.0, 12.0] {
        painter.line_segment([pos2(rect.left(), plot.y(db)), pos2(rect.right(), plot.y(db))], Stroke::new(1.0_f32, if db == 0.0 { theme::grid_bar() } else { theme::grid_sub() }));
    }
    spectrum::paint(ui, &painter, rect, device, session, [theme::accent(); 3], [rect.right(); 2]);
    let on: Vec<(usize, EqBand)> = bands.iter().enumerate().filter_map(|(i, b)| b.map(|b| (i, b))).collect();
    for (i, band) in &on {
        let (color, chosen) = (band_color(*i), selected == Some(*i));
        let line = plot.band(band);
        if let Some(r) = reach.get(*i) {
            fill_between(&painter, &line, &plot.band(&band.moved(r.range)), color.gamma_multiply(if chosen { 0.3 } else { 0.14 }));
        }
        painter.add(Shape::line(line, Stroke::new(1.0_f32, color.gamma_multiply(if chosen { 0.8 } else { 0.35 }))));
    }
    // As they are set; while they play and move, dimmer under how they are now.
    let moving = on.iter().any(|(i, _)| reach.get(*i).is_some_and(|r| r.now.is_some()));
    let set_to: Vec<EqBand> = on.iter().map(|(_, b)| *b).collect();
    if moving {
        let now: Vec<EqBand> = on.iter().map(|(i, b)| b.moved(reach[*i].now.unwrap_or(0.0))).collect();
        plot.total(&painter, &set_to, true);
        plot.total(&painter, &now, false);
        ui.ctx().request_repaint();
    } else {
        plot.total(&painter, &set_to, false);
    }

    let field = |i: usize, f: usize| (kind.first)(i) + f;
    // The rings under every dot, so a dot is taken hold of where one is on it.
    for (i, band) in &on {
        let (Some(r), color) = (reach.get(*i), band_color(*i)) else { continue };
        let (from, to) = (plot.dot(band, band.gain), plot.dot(band, band.gain + r.range));
        let response = ui.interact(Rect::from_center_size(to, vec2(HIT * 2.0, HIT * 2.0)), ui.id().with(("eq_reach", device, *i)), Sense::click_and_drag());
        name_area(&response, &format!("Range of Band {}", i + 1));
        if response.clicked() || response.drag_started() {
            selected = Some(*i);
        }
        if response.dragged()
            && let Some(pos) = response.interact_pointer_pos()
        {
            set(track, device, field(*i, d::RANGE), plot.db(pos.y) - band.gain);
            session.action_label = Some("EQ Band Range".into());
        }
        let hot = response.hovered() || response.dragged();
        if hot {
            ui.ctx().set_cursor_icon(if response.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
        }
        painter.line_segment([from, to], Stroke::new(1.5_f32, color.gamma_multiply(0.7)));
        painter.circle(to, if hot { 6.0 } else { 4.5 }, theme::bg(), Stroke::new(2.0_f32, color));
        if let Some(now) = r.now {
            painter.line_segment([from, plot.dot(band, band.gain + now)], Stroke::new(4.0_f32, color));
        }
        response.on_hover_text(format!("Moves {:+.1} dB, to {:+.1} dB", r.range, band.gain + r.range));
    }
    for (i, band) in &on {
        let (i, band) = (*i, *band);
        let color = band_color(i);
        let at = plot.dot(&band, band.gain);
        let response = ui.interact(Rect::from_center_size(at, vec2(HIT * 2.0, HIT * 2.0)), ui.id().with(("eq_point", device, i)), Sense::click_and_drag());
        name_area(&response, &format!("Band {}", i + 1));
        if response.double_clicked() {
            set(track, device, field(i, eq::ON), 0.0);
            session.action_label = Some("Delete EQ Band".into());
            selected = None;
            continue;
        }
        if response.clicked() || response.drag_started() || response.secondary_clicked() {
            selected = Some(i);
        }
        if response.dragged()
            && let Some(pos) = response.interact_pointer_pos()
        {
            if !reach.is_empty() && ui.input(|i| i.modifiers.alt) {
                set(track, device, field(i, d::RANGE), plot.db(pos.y) - band.gain);
                session.action_label = Some("EQ Band Range".into());
            } else {
                set(track, device, field(i, eq::FREQ), x_hz(rect, pos.x).clamp(20.0, 20000.0));
                if eq::has_gain(band.kind) {
                    set(track, device, field(i, eq::GAIN), plot.db(pos.y));
                }
                session.action_label = Some("EQ Band".into());
            }
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                ui.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
                set(track, device, field(i, eq::Q), (band.q * (scroll * 0.01).exp()).clamp(0.1, 18.0));
                session.action_label = Some("EQ Band Width".into());
            }
            ui.ctx().set_cursor_icon(if response.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
        }
        let hot = response.hovered() || response.dragged() || selected == Some(i);
        let radius = if hot { 7.0 } else { 5.5 };
        painter.circle_filled(at, radius, color);
        if selected == Some(i) {
            painter.circle_stroke(at, radius + 2.0, Stroke::new(1.5_f32, theme::select()));
        }
        painter.text(at, Align2::CENTER_CENTER, (i + 1).to_string(), FontId::proportional(8.5), theme::contrast_text(color));
        // Where it works, by its first letter beside it, when that isn't both sides.
        if band.place != eq::STEREO {
            painter.text(at + vec2(radius + 1.0, -radius), Align2::LEFT_BOTTOM, &eq::PLACES[band.place][..1], FontId::proportional(9.0), color);
        }
        let gain = if eq::has_gain(band.kind) { format!(" · {:+.1} dB", band.gain) } else { String::new() };
        let response = response.on_hover_text(format!("{} · {:.0} Hz{gain} · Q {:.2} · {:.0} dB/oct · {}", eq::TYPES[band.kind.min(eq::TYPES.len() - 1)], band.freq, band.q, band.slope, eq::PLACES[band.place]));
        response.context_menu(|ui| {
            let mut pick = |ui: &mut Ui, picked: bool, name: String, f: usize, to: usize, label: &str| {
                if widgets::menu_choice(ui, picked, name).clicked() {
                    set(track, device, field(i, f), to as f32);
                    session.action_label = Some(label.into());
                    ui.close();
                }
            };
            for (k, name) in kind.types.iter().enumerate() {
                pick(ui, band.kind == k, name.to_string(), eq::TYPE, k, "EQ Band Type");
            }
            ui.separator();
            for (k, name) in eq::SLOPES.iter().enumerate() {
                pick(ui, band.slope == eq::SLOPE_DB[k], format!("{name} an octave"), eq::SLOPE, k, "EQ Band Slope");
            }
            ui.separator();
            for (k, name) in eq::PLACES.iter().enumerate() {
                pick(ui, band.place == k, name.to_string(), eq::PLACE, k, "EQ Band Place");
            }
            ui.separator();
            if widgets::menu_item(ui, "Delete Band").clicked() {
                set(track, device, field(i, eq::ON), 0.0);
                session.action_label = Some("Delete EQ Band".into());
                ui.close();
            }
        });
    }
    if graph.clicked() {
        selected = None;
    }
    if graph.double_clicked()
        && let Some(pos) = graph.interact_pointer_pos()
    {
        match bands.iter().position(Option::is_none) {
            Some(free) => {
                for (f, v) in [(eq::ON, 1.0), (eq::TYPE, eq::BELL as f32), (eq::FREQ, x_hz(rect, pos.x)), (eq::GAIN, plot.db(pos.y)), (eq::Q, 0.7)] {
                    set(track, device, field(free, f), v);
                }
                // How it moves is not that of the band that was in its slot before.
                for f in eq::BAND_PARAMS..kind.params {
                    if let Some(p) = track.param_mut(ParamTarget::Device { device, param: field(free, f) }) {
                        p.value = p.default;
                    }
                }
                selected = Some(free);
                session.action_label = Some("Add EQ Band".into());
            }
            None => session.status = Some((format!("All {} EQ bands are in use", kind.count), std::time::Instant::now())),
        }
    }
    if let Some(p) = latest(session, device) {
        let db = |v: f32| 20.0 * v.max(1e-5).log10();
        painter.text(rect.right_top() + vec2(-8.0, 6.0), Align2::RIGHT_TOP, format!("in {:.1} dB  out {:.1} dB", db(p.input), db(p.output)), FontId::monospace(10.0), theme::text_dim());
    }
    ui.data_mut(|d| d.insert_temp(selected_key, selected));
    selected
}

/// The chosen band's Type, Slope and Place, a row for each.
fn shape_rows(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, kind: &Bands, i: usize, band: &EqBand) {
    let first = (kind.first)(i);
    let heading = if band.place == eq::STEREO { format!("Band {}", i + 1) } else { format!("Band {} · {}", i + 1, eq::PLACES[band.place]) };
    table.heading_with(&heading, |ui| {
        if choice(ui, track, device, first + eq::TYPE, kind.types, band_color(i)) {
            session.action_label = Some("EQ Band Type".into());
        }
    });
    // How steep its sides are: what that means for its type, as the hover says.
    let about = match band.kind {
        eq::LOW_CUT | eq::HIGH_CUT => "How steeply it cuts past its frequency",
        eq::LOW_SHELF | eq::HIGH_SHELF => "How steep its step is",
        eq::BAND_PASS => "How steeply each side falls",
        eq::NOTCH => "How deep and square the notch is",
        _ => "A bell at 12, with sides half as steep at 6; steeper, its band lifted or cut flat across with sides that steep",
    };
    table.heading_with("Slope", |ui| {
        if choice(ui, track, device, first + eq::SLOPE, &eq::SLOPES, band_color(i)) {
            session.action_label = Some("EQ Band Slope".into());
        }
        widgets::note_cell(ui, "an octave").on_hover_text(about);
    });
    table.heading_with("Place", |ui| {
        if choice(ui, track, device, first + eq::PLACE, &eq::PLACES, band_color(i)) {
            session.action_label = Some("EQ Band Place".into());
        }
    });
}

pub(super) fn eq(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    let playhead = session.transport.playhead;
    let params: Vec<f32> = (0..=eq::OUTPUT).map(|i| value(track, device, i, playhead)).collect();
    let bands = EqBand::read(&params);
    let selected = canvas(table, track, device, session, &EQ, &bands, &[]);
    let chosen = selected.and_then(|i| bands[i].map(|b| (i, b)));
    match &chosen {
        Some((i, band)) => shape_rows(table, track, device, session, &EQ, *i, band),
        None => {
            table.title("Bands", "click one to edit it");
        }
    }
    // The chosen band's knobs, then the output's.
    let mut list: Vec<(usize, &str, Color32)> = Vec::new();
    if let Some((i, band)) = chosen {
        list.push((eq::band(i, eq::FREQ), "Freq", band_color(i)));
        if eq::has_gain(band.kind) {
            list.push((eq::band(i, eq::GAIN), "Gain", band_color(i)));
        }
        list.push((eq::band(i, eq::Q), "Q", band_color(i)));
    }
    list.push((eq::OUTPUT, "Output", theme::text_dim()));
    table.grid(list.len(), |ui, k| knob(ui, track, device, list[k].0, list[k].1, list[k].2, session));
}

/// Where a level in dB is across `rect`, and the level at an x.
fn level_x(rect: Rect, db: f32) -> f32 {
    rect.left() + (1.0 - db.clamp(QUIET, 0.0) / QUIET) * rect.width()
}

fn x_level(rect: Rect, x: f32) -> f32 {
    (QUIET * (1.0 - (x - rect.left()) / rect.width())).clamp(QUIET, 0.0)
}

fn level_grid(painter: &Painter, rect: Rect, across: Rect) {
    for db in [-60.0, -40.0, -20.0] {
        let x = level_x(across, db);
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0_f32, theme::grid_sub()));
        painter.text(pos2(x + 3.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, format!("{db:.0}"), FontId::proportional(9.0), theme::text_dim().gamma_multiply(0.7));
    }
}

/// How far the chosen band moves for how loud it hears its part, and where it is now.
fn move_curve(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, i: usize, set_to: &Moving, now: Option<[f32; 2]>) {
    let color = band_color(i);
    let (painter, response) = table.graph("Move", LEVELS_H, Sense::drag());
    let rect = response.rect;
    level_grid(&painter, rect, rect);
    // From none to a little past its range, on the side it moves to; 6 dB at the least.
    let most = set_to.range.abs().max(6.0) * 1.25;
    let up = set_to.range > 0.0;
    let rest = if up { rect.bottom() - 18.0 } else { rect.top() + 18.0 };
    let y = |by: f32| rest - by / most * (rect.height() - 26.0);
    painter.line_segment([pos2(rect.left(), rest), pos2(rect.right(), rest)], Stroke::new(1.0_f32, theme::grid_bar()));
    let line: Vec<Pos2> = (0..=160).map(|k| QUIET * (1.0 - k as f32 / 160.0)).map(|db| pos2(level_x(rect, db), y(set_to.moves(db as f64) as f32))).collect();
    let flat: Vec<Pos2> = line.iter().map(|p| pos2(p.x, rest)).collect();
    fill_between(&painter, &line, &flat, color.gamma_multiply(0.18));
    painter.add(Shape::line(line, Stroke::new(2.0_f32, color)));
    let threshold = Handle::new(d::band(i, d::THRESHOLD), "Threshold", pos2(level_x(rect, set_to.threshold), rest), color);
    if let Some((index, pos)) = handles(&painter, &response, &[threshold]).dragged() {
        set(track, device, index, x_level(rect, pos.x));
        session.action_label = Some("EQ Band Threshold".into());
    }
    // It leaves the curve while the attack and release catch up with the level.
    if let Some([by, level]) = now {
        painter.circle_filled(pos2(level_x(rect, level), y(by)), 3.5, theme::text());
    }
    let corner = if up { (rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP) } else { (rect.left_bottom() + vec2(6.0, -14.0), Align2::LEFT_BOTTOM) };
    painter.text(corner.0, corner.1, format!("{:+.1} dB {} {:.0} dB", set_to.range, if set_to.below { "below" } else { "above" }, set_to.threshold), FontId::monospace(10.0), theme::text_dim());
}

/// How loud each band hears its part, a lane for each with its threshold to drag. A click on one
/// chooses it.
fn levels(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, sets: &[Option<Moving>; d::BANDS], selected: Option<usize>, live: Option<[[f32; 2]; d::BANDS]>) {
    let (painter, response) = table.graph("Levels", LEVELS_H, Sense::click_and_drag());
    let rect = response.rect;
    let across = Rect::from_min_max(rect.min + vec2(22.0, 0.0), rect.max - vec2(58.0, 0.0));
    let lanes = Rect::from_min_max(rect.min + vec2(0.0, 4.0), rect.max - vec2(0.0, 14.0));
    let lane = |i: usize| Rect::from_min_size(lanes.min + vec2(0.0, i as f32 * lanes.height() / d::BANDS as f32), vec2(lanes.width(), lanes.height() / d::BANDS as f32));
    level_grid(&painter, rect, across);
    let mut thresholds = Vec::new();
    for (i, set_to) in sets.iter().enumerate() {
        let (color, row) = (band_color(i), lane(i));
        let y = row.center().y;
        painter.text(pos2(rect.left() + 11.0, y), Align2::CENTER_CENTER, (i + 1).to_string(), FontId::proportional(10.0), if set_to.is_some() { color } else { theme::text_dim().gamma_multiply(0.4) });
        let Some(set_to) = set_to else { continue };
        if selected == Some(i) {
            painter.rect_filled(row, 0.0, color.gamma_multiply(0.1));
        }
        let bar = Rect::from_x_y_ranges(across.x_range(), y - 4.0..=y + 4.0);
        painter.rect_filled(bar, 0.0, theme::grid_sub());
        let x = level_x(across, set_to.threshold);
        // The side it moves on.
        let moves = if set_to.below { across.left()..=x } else { x..=across.right() };
        painter.rect_filled(Rect::from_x_y_ranges(moves, bar.y_range()), 0.0, color.gamma_multiply(0.22));
        if let Some([by, level]) = live.map(|l| l[i]) {
            painter.rect_filled(Rect::from_x_y_ranges(across.left()..=level_x(across, level), y - 2.0..=y + 2.0), 0.0, color);
            let (moved, color) = if by.abs() < 0.05 { ("0.0 dB".into(), theme::text_dim()) } else { (format!("{by:+.1} dB"), theme::text()) };
            painter.text(pos2(rect.right() - 6.0, y), Align2::RIGHT_CENTER, moved, FontId::monospace(10.0), color);
        }
        thresholds.push(Handle::new(i, THRESHOLDS[i], pos2(x, y), color));
    }
    let held = handles(&painter, &response, &thresholds);
    if let Some((i, pos)) = held.dragged() {
        set(track, device, d::band(i, d::THRESHOLD), x_level(across, pos.x));
        session.action_label = Some("EQ Band Threshold".into());
    }
    let taken = held.on.filter(|_| response.drag_started() || response.clicked()).map(|h| h.sets);
    let clicked = response.interact_pointer_pos().filter(|_| response.clicked()).and_then(|p| (0..d::BANDS).find(|i| lane(*i).contains(p)));
    if let Some(i) = taken.or(clicked).filter(|i| sets[*i].is_some()) {
        table.ui().data_mut(|d| d.insert_temp(egui::Id::new(("eq_selected", device)), Some(i)));
    }
}

const THRESHOLDS: [&str; d::BANDS] = ["Threshold of Band 1", "Threshold of Band 2", "Threshold of Band 3", "Threshold of Band 4", "Threshold of Band 5", "Threshold of Band 6"];

pub(super) fn dynamic_eq(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, keys: &[(Sidechain, String)]) {
    table.set_width(WIDTH);
    let playhead = session.transport.playhead;
    let params: Vec<f32> = (0..=d::LISTEN).map(|i| value(track, device, i, playhead)).collect();
    let sets = Moving::read(&params);
    let live = latest(session, device).map(|p| p.moving);
    let reach: Vec<Reach> = sets.iter().enumerate().map(|(i, s)| Reach { range: s.map_or(0.0, |s| s.range), now: live.map(|l| l[i][0]) }).collect();
    let selected = canvas(table, track, device, session, &DYNAMIC, &sets.map(|s| s.map(|s| s.band)), &reach);
    let chosen = selected.and_then(|i| sets[i].map(|s| (i, s)));
    table.blocks(2, |row| {
        row.block_of(SIDE_W, |table| match &chosen {
            Some((i, set_to)) => {
                let listening = params[d::LISTEN].round() as usize == i + 1;
                table.title_with("Move", "by how loud its part is", |ui| {
                    if widgets::segment_in(ui, listening, "Listen", band_color(*i)).on_hover_text("Hear only what this band hears").clicked() {
                        set(track, device, d::LISTEN, if listening { 0.0 } else { (i + 1) as f32 });
                        session.action_label = Some("Listen to EQ Band".into());
                    }
                });
                move_curve(table, track, device, session, *i, set_to, live.map(|l| l[*i]));
            }
            None => {
                table.title("Move", "of the band chosen");
                let (painter, graph) = table.graph("Move", LEVELS_H, Sense::hover());
                widgets::placeholder(&painter, graph.rect, "Click a band to see how it moves and to set it");
            }
        });
        row.block(|table| {
            table.title("Levels", "what each band hears; drag its threshold");
            levels(table, track, device, session, &sets, selected, live);
        });
    });
    let mut list: Vec<(usize, &str, Color32)> = Vec::new();
    if let Some((i, set_to)) = &chosen {
        let (i, color) = (*i, band_color(*i));
        shape_rows(table, track, device, session, &DYNAMIC, i, &set_to.band);
        table.heading_with("When", |ui| {
            if choice(ui, track, device, d::band(i, d::WHEN), &d::WHENS, color) {
                session.action_label = Some("EQ Band When".into());
            }
            widgets::note_cell(ui, if set_to.below { "it moves while its part is quieter than the threshold" } else { "it moves while its part is louder than the threshold" });
        });
        table.heading_with("Hears", |ui| {
            if choice(ui, track, device, d::band(i, d::HEARS), &d::HEARD, color) {
                session.action_label = Some("EQ Band Hears".into());
            }
            widgets::note_cell(ui, if set_to.keyed { "its part of the sidechain, or of the sound where none is picked" } else { "its part of the sound itself, whatever the sidechain" });
        });
        list.extend([(d::FREQ, "Freq"), (d::GAIN, "Gain"), (d::Q, "Q"), (d::RANGE, "Range"), (d::THRESHOLD, "Threshold"), (d::ATTACK, "Attack"), (d::RELEASE, "Release")].map(|(f, name)| (d::band(i, f), name, color)));
    }
    list.push((d::OUTPUT, "Output", theme::text_dim()));
    table.heading_with("Sidechain", |ui| {
        if let Some(d) = track.devices.iter_mut().find(|d| d.id == device) {
            sidechain_picker(ui, d, keys);
        }
    });
    table.grid(list.len(), |ui, k| knob(ui, track, device, list[k].0, list[k].1, list[k].2, session));
}
