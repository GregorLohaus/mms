//! Editors for the built-in audio effects: EQ, Compressor, Multiband, Limiter, De-esser, Gate, Distortion, Saturator, Chorus, Delay and Reverb (the
//! Auto Filter's, the Phaser's and the Rotary's have files of their own). Each
//! shows what the effect does (a response or transfer curve, copies, echoes, a room) with handles for its main
//! settings, plus a live view of its input and output while the song plays: levels, and for the EQ,
//! Multiband and De-esser the spectrum before and after.

use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::spectrum::{self, frequency_grid, log_x, x_hz};
use super::devices::sidechain_row;
use super::duck_editor::{Lane, detector, heard_db, legend, scope, scope_over};
use super::response::Response;
use super::synth_editor::{choice, knob, knobs, load_row, value};
use super::theme;
use super::widgets::{self, Handle, Table, handles, name_area};
use crate::audio::bands::span_db;
use crate::audio::dynamics::compressor_curve;
use crate::audio::eq::{EqBand, eq_curves};
use crate::audio::gate::gate_curve;
use crate::media_cache::MediaCache;
use crate::model::{ParamTarget, Sidechain, Track, Uid, compressor as c, de_esser as de, eq, gate as g, limiter, lookahead, makeup, multiband as mb, reverb as r, transient};
use crate::session::Session;

pub(super) const WIDTH: f32 = 640.0;
pub(super) const PLOT_H: f32 = 180.0;
/// How tall the levels going in and out are.
pub(super) const SCOPE_H: f32 = 120.0;
/// How tall the Saturator's response and pitch are.
const MOTION_H: f32 = 84.0;
/// The narrow block beside a wider one: the compressor's curve, the distortion's.
pub(super) const SIDE_W: f32 = 220.0;
/// How far from its middle an EQ band's dot takes the pointer.
const HIT: f32 = 9.0;

pub(super) fn set(track: &mut Track, device: Uid, index: usize, real: f32) {
    if let Some(p) = track.param_mut(ParamTarget::Device { device, param: index }) {
        p.value = p.normalize(real);
    }
}

/// The most recent probe while playing.
pub(super) fn latest(session: &Session, device: Uid) -> Option<crate::audio::Probe> {
    session.probes.get(&device).and_then(|h| h.back().copied()).filter(|_| session.hearing(device))
}

/// The colour of an EQ band slot.
fn band_color(i: usize) -> Color32 {
    [theme::accent(), theme::clip_loop(), theme::solo(), theme::violet(), theme::arm(), theme::live(), theme::wave_high(), theme::wave_low()][i % eq::BANDS]
}

/// How far up or down the EQ plot reaches, in dB.
const EQ_RANGE: f32 = 24.0;

fn eq(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    let playhead = session.transport.playhead;
    let params: Vec<f32> = (0..=eq::OUTPUT).map(|i| value(track, device, i, playhead)).collect();
    let bands = EqBand::read(&params);
    let selected_key = egui::Id::new(("eq_selected", device));
    let mut selected: Option<usize> = table.ui().data(|d| d.get_temp::<Option<usize>>(selected_key)).flatten().filter(|i| bands[*i].is_some());
    table.title("EQ", "double-click to add or remove a band, drag it, scroll on it for its width, right-click for its type, slope and place");
    let (painter, plot) = table.graph("Curve", PLOT_H, Sense::click());
    let (ui, rect) = (table.ui(), plot.rect);
    let drawn = Response::new(&painter, rect, [-EQ_RANGE, EQ_RANGE]);
    let db_y = |db: f32| drawn.db_y(db);
    let y_db = |y: f32| drawn.y_db(y);
    spectrum::paint(ui, &painter, rect, device, session, [theme::accent(); 3], [rect.right(); 2]);
    let freqs = drawn.freqs();
    let line = |values: &[f32]| drawn.line(&freqs, values);
    let on: Vec<(usize, EqBand)> = bands.iter().enumerate().filter_map(|(i, b)| b.map(|b| (i, b))).collect();
    // Drawn at the rate the engine runs at, as the bands are played there.
    let rate = session.tap_rate;
    for (i, band) in &on {
        let faint = if selected == Some(*i) { 0.8 } else { 0.35 };
        painter.add(Shape::line(line(&band.curve(&freqs, rate)), Stroke::new(1.0_f32, band_color(*i).gamma_multiply(faint))));
    }
    // One curve while every band works on both sides; else the middle's (solid) and the sides'
    // (dashed), the left's and the right's (dimmer), each named at its right end.
    let all: Vec<EqBand> = on.iter().map(|(_, b)| *b).collect();
    let curves = eq_curves(&all, &freqs, rate);
    let mut named: Vec<f32> = Vec::new();
    for (k, (place, curve)) in curves.iter().enumerate() {
        let points = line(curve);
        let stroke = Stroke::new(2.0_f32, if k < 2 { theme::text() } else { theme::text_dim() });
        if k % 2 == 1 {
            painter.extend(Shape::dashed_line(&points, stroke, 6.0, 4.0));
        } else {
            painter.add(Shape::line(points.clone(), stroke));
        }
        if curves.len() > 1
            && let Some(end) = points.last()
        {
            let mut y = end.y - 3.0;
            while named.iter().any(|n| (n - y).abs() < 11.0) {
                y += 11.0;
            }
            named.push(y);
            painter.text(pos2(rect.right() - 4.0, y), Align2::RIGHT_BOTTOM, eq::PLACES[*place], FontId::proportional(9.0), stroke.color);
        }
    }

    let field = |i: usize, f: usize| eq::band(i, f);
    for (i, band) in &on {
        let (i, band) = (*i, *band);
        let color = band_color(i);
        let at = pos2(log_x(rect, band.freq), db_y(if eq::has_gain(band.kind) { band.gain } else { 0.0 }));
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
            set(track, device, field(i, eq::FREQ), x_hz(rect, pos.x).clamp(20.0, 20000.0));
            if eq::has_gain(band.kind) {
                set(track, device, field(i, eq::GAIN), y_db(pos.y));
            }
            session.action_label = Some("EQ Band".into());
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
            for (k, name) in eq::TYPES.iter().enumerate() {
                if widgets::menu_choice(ui, band.kind == k, *name).clicked() {
                    set(track, device, field(i, eq::TYPE), k as f32);
                    session.action_label = Some("EQ Band Type".into());
                    ui.close();
                }
            }
            ui.separator();
            for (k, name) in eq::SLOPES.iter().enumerate() {
                if widgets::menu_choice(ui, band.slope == eq::SLOPE_DB[k], format!("{name} an octave")).clicked() {
                    set(track, device, field(i, eq::SLOPE), k as f32);
                    session.action_label = Some("EQ Band Slope".into());
                    ui.close();
                }
            }
            ui.separator();
            for (k, name) in eq::PLACES.iter().enumerate() {
                if widgets::menu_choice(ui, band.place == k, *name).clicked() {
                    set(track, device, field(i, eq::PLACE), k as f32);
                    session.action_label = Some("EQ Band Place".into());
                    ui.close();
                }
            }
            ui.separator();
            if widgets::menu_item(ui, "Delete Band").clicked() {
                set(track, device, field(i, eq::ON), 0.0);
                session.action_label = Some("Delete EQ Band".into());
                ui.close();
            }
        });
    }
    if plot.clicked() {
        selected = None;
    }
    if plot.double_clicked()
        && let Some(pos) = plot.interact_pointer_pos()
    {
        match bands.iter().position(Option::is_none) {
            Some(free) => {
                for (f, v) in [(eq::ON, 1.0), (eq::TYPE, eq::BELL as f32), (eq::FREQ, x_hz(rect, pos.x)), (eq::GAIN, y_db(pos.y)), (eq::Q, 0.7)] {
                    set(track, device, field(free, f), v);
                }
                selected = Some(free);
                session.action_label = Some("Add EQ Band".into());
            }
            None => session.status = Some((format!("All {} EQ bands are in use", eq::BANDS), std::time::Instant::now())),
        }
    }
    if let Some(p) = latest(session, device) {
        let db = |v: f32| 20.0 * v.max(1e-5).log10();
        painter.text(rect.right_top() + vec2(-8.0, 6.0), Align2::RIGHT_TOP, format!("in {:.1} dB  out {:.1} dB", db(p.input), db(p.output)), FontId::monospace(10.0), theme::text_dim());
    }
    match selected {
        Some(i) => {
            let place = bands[i].map_or(eq::STEREO, |b| b.place);
            let heading = if place == eq::STEREO { format!("Band {}", i + 1) } else { format!("Band {} · {}", i + 1, eq::PLACES[place]) };
            table.heading_with(&heading, |ui| {
                if choice(ui, track, device, field(i, eq::TYPE), &eq::TYPES, band_color(i)) {
                    session.action_label = Some("EQ Band Type".into());
                }
            });
            // How steep its sides are: what that means for its type, as the hover says.
            let about = match bands[i].map_or(eq::BELL, |b| b.kind) {
                eq::LOW_CUT | eq::HIGH_CUT => "How steeply it cuts past its frequency",
                eq::LOW_SHELF | eq::HIGH_SHELF => "How steep its step is",
                eq::BAND_PASS => "How steeply each side falls",
                eq::NOTCH => "How deep and square the notch is",
                _ => "A bell at 12, with sides half as steep at 6; steeper, its band lifted or cut flat across with sides that steep",
            };
            table.heading_with("Slope", |ui| {
                if choice(ui, track, device, field(i, eq::SLOPE), &eq::SLOPES, band_color(i)) {
                    session.action_label = Some("EQ Band Slope".into());
                }
                widgets::note_cell(ui, "an octave").on_hover_text(about);
            });
            table.heading_with("Place", |ui| {
                if choice(ui, track, device, field(i, eq::PLACE), &eq::PLACES, band_color(i)) {
                    session.action_label = Some("EQ Band Place".into());
                }
            });
        }
        None => {
            table.title("Bands", "click one to edit it");
        },
    }
    // The chosen band's knobs, then the output's.
    let mut list: Vec<(usize, &str, Color32)> = Vec::new();
    if let Some(i) = selected {
        list.push((field(i, eq::FREQ), "Freq", band_color(i)));
        if bands[i].is_some_and(|b| eq::has_gain(b.kind)) {
            list.push((field(i, eq::GAIN), "Gain", band_color(i)));
        }
        list.push((field(i, eq::Q), "Q", band_color(i)));
    }
    list.push((eq::OUTPUT, "Output", theme::text_dim()));
    table.grid(list.len(), |ui, k| knob(ui, track, device, list[k].0, list[k].1, list[k].2, session));
    table.ui().data_mut(|d| d.insert_temp(selected_key, selected));
}

/// A square graph of the level coming in, across, against the level going out, up, both from `floor`
/// dB to 0, with what passes as it came for a line from corner to corner.
struct Transfer {
    painter: egui::Painter,
    response: egui::Response,
    rect: Rect,
    floor: f32,
}

impl Transfer {
    fn new(table: &mut Table<'_>, floor: f32) -> Self {
        let (painter, response) = table.graph("Curve", table.width(), Sense::drag());
        let graph = Self { painter, rect: response.rect, response, floor };
        for db in (1..).map(|k| -12.0 * k as f32).take_while(|db| *db > floor) {
            let stroke = Stroke::new(1.0_f32, theme::grid_sub());
            graph.painter.line_segment([graph.at(db, 0.0), graph.at(db, floor)], stroke);
            graph.painter.line_segment([graph.at(floor, db), graph.at(0.0, db)], stroke);
        }
        graph.painter.line_segment([graph.rect.left_bottom(), graph.rect.right_top()], Stroke::new(1.0_f32, theme::grid_beat()));
        graph
    }

    fn at(&self, input: f32, output: f32) -> Pos2 {
        let share = |db: f32| 1.0 - db / self.floor;
        pos2(self.rect.left() + share(input) * self.rect.width(), self.rect.bottom() - share(output) * self.rect.height())
    }

    /// The levels at `pos`: coming in, and going out.
    fn levels(&self, pos: Pos2) -> (f32, f32) {
        let db = |share: f32| (1.0 - share) * self.floor;
        (db((pos.x - self.rect.left()) / self.rect.width()), db((self.rect.bottom() - pos.y) / self.rect.height()))
    }

    /// What each level coming in goes out at.
    fn curve(&self, stroke: Stroke, out: impl Fn(f32) -> f32) {
        let steps = self.rect.width() as usize;
        let points = (0..=steps).map(|i| self.floor * (1.0 - i as f32 / steps as f32)).map(|db| self.at(db, out(db).max(self.floor * 2.0)));
        self.painter.add(Shape::line(points.collect(), stroke));
    }

    /// Where the level is now.
    fn now(&self, input: f32, output: f32) {
        self.painter.circle_filled(self.at(input.clamp(self.floor, 0.0), output.clamp(self.floor, 0.0)), 3.5, theme::text());
    }

    /// The `line`th line of what it says at its top.
    fn reading(&self, line: usize, text: String) {
        self.painter.text(self.rect.left_top() + vec2(6.0, 4.0 + 14.0 * line as f32), Align2::LEFT_TOP, text, FontId::monospace(10.0), theme::text_dim());
    }
}

/// `level` in dB, down to -100.
fn in_db(level: f32) -> f32 {
    20.0 * level.max(1e-5).log10()
}

fn compressor(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, keys: &[(Sidechain, String)]) {
    let playhead = session.transport.playhead;
    let color = theme::clip_loop();
    table.blocks(2, |row| {
        row.block_of(SIDE_W, |table| {
            table.title("Curve", "input to output level");
            let graph = Transfer::new(table, -60.0);
            let (threshold, ratio, knee_db) = (value(track, device, c::THRESHOLD, playhead), value(track, device, c::RATIO, playhead), value(track, device, c::KNEE, playhead));
            // In Auto, the curve and dot are lifted by the makeup it has found, the knob on top.
            let auto = latest(session, device).and_then(|p| p.makeup);
            let makeup = value(track, device, c::MAKEUP, playhead) + auto.unwrap_or(0.0);
            graph.curve(Stroke::new(2.0_f32, color), |db| compressor_curve(db, threshold, ratio, makeup, knee_db));
            let knee = graph.at(threshold, threshold + makeup);
            let top = graph.at(0.0, compressor_curve(0.0, threshold, ratio, makeup, knee_db));
            let held = handles(&graph.painter, &graph.response, &[Handle::new(c::THRESHOLD, "Threshold", knee, color), Handle::new(c::RATIO, "Ratio", top, color)]);
            if let Some((index, pos)) = held.dragged() {
                let (input, output) = graph.levels(pos);
                let real = if index == c::THRESHOLD { input.clamp(-60.0, 0.0) } else { (-threshold / (output - makeup - threshold).max(0.05)).clamp(1.0, 20.0) };
                set(track, device, index, real);
                session.action_label = Some("Compressor".into());
            }
            // Where the level is now: across at what comes in, up at what it is turned down to, so
            // the dot leaves the curve while the attack and release catch up with it.
            let reduction = latest(session, device).map(|p| {
                let (level, reduction) = (in_db(p.input).clamp(-60.0, 0.0), in_db(p.gain));
                graph.now(level, level + reduction + makeup);
                reduction
            });
            let reading = reduction.map_or(String::new(), |r| format!("  {r:.1} dB"));
            graph.reading(0, format!("{threshold:.1} dB  {ratio:.1}:1{reading}"));
            if let Some(m) = auto {
                graph.reading(1, format!("auto makeup {m:+.1} dB"));
            }
        });
        row.block(|table| {
            table.title("Levels", "input, output and gain reduction");
            scope(table, device, session, SCOPE_H, false, true);
            knobs(table, track, device, session, color, &[(c::THRESHOLD, "Threshold"), (c::RATIO, "Ratio"), (c::KNEE, "Knee"), (c::ATTACK, "Attack"), (c::RELEASE, "Release"), (c::MAKEUP, "Makeup"), (c::KEY_CUT, "Key Cut"), (c::LINK, "Link"), (c::MIX, "Mix")]);
            table.heading_with("Detect", |ui| {
                if choice(ui, track, device, c::DETECT, &c::DETECTS, color) {
                    session.action_label = Some("Compressor".into());
                }
                widgets::note_cell(ui, "peaks, or the RMS over 10 ms; a sidechained key is what it listens to, above the Key Cut");
            });
            table.heading_with("Auto Release", |ui| {
                if choice(ui, track, device, c::AUTO_RELEASE, &["Off", "On"], color) {
                    session.action_label = Some("Compressor".into());
                }
                widgets::note_cell(ui, "the release slows the longer it keeps compressing, up to ten times");
            });
            makeup_row(table, track, device, c::MAKEUP_MODE, "Makeup", session, color);
            lookahead_row(table, track, device, c::LOOKAHEAD, session, color);
            sidechain_row(table, track, device, keys, |_| {});
        });
    });
}

/// A device's makeup: by hand, or matching the loudness going out to what comes in, `knob` then
/// a trim on top.
fn makeup_row(table: &mut Table<'_>, track: &mut Track, device: Uid, index: usize, knob: &str, session: &mut Session, color: Color32) {
    table.heading_with("Makeup Mode", |ui| {
        if choice(ui, track, device, index, &makeup::MODES, color) {
            session.action_label = Some("Makeup Mode".into());
        }
        widgets::note_cell(ui, format!("Auto brings it back to the loudness it came in at, over the last seconds, adding no latency; {knob} trims it"));
    });
}

/// A compressor's or a gate's lookahead, which makes the device as late.
fn lookahead_row(table: &mut Table<'_>, track: &mut Track, device: Uid, index: usize, session: &mut Session, color: Color32) {
    table.heading_with("Lookahead", |ui| {
        if choice(ui, track, device, index, &lookahead::CHOICES, color) {
            session.action_label = Some("Set Lookahead".into());
        }
    });
}

/// The Limiter: its curve (the input raised by the gain, flat at the ceiling) with the knee to drag
/// beside its levels.
fn limiter(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    let playhead = session.transport.playhead;
    let color = theme::clip_loop();
    table.blocks(2, |row| {
        row.block_of(SIDE_W, |table| {
            table.title("Curve", "drag the knee for gain and ceiling");
            let graph = Transfer::new(table, -60.0);
            let (gain, ceiling) = (value(track, device, limiter::GAIN, playhead), value(track, device, limiter::CEILING, playhead));
            let out = |db: f32| (db + gain).min(ceiling);
            graph.curve(Stroke::new(2.0_f32, color), out);
            graph.painter.line_segment([graph.at(-60.0, ceiling), graph.at(0.0, ceiling)], Stroke::new(1.0_f32, color.gamma_multiply(0.4)));
            let knee = graph.at(ceiling - gain, ceiling);
            if let Some((_, pos)) = handles(&graph.painter, &graph.response, &[Handle::new((), "Ceiling and Gain", knee, color)]).dragged() {
                let (knee, output) = graph.levels(pos);
                let ceiling = output.clamp(-24.0, 0.0);
                set(track, device, limiter::CEILING, ceiling);
                set(track, device, limiter::GAIN, (ceiling - knee).clamp(0.0, 24.0));
                session.action_label = Some("Limiter".into());
            }
            // The level coming in, before the gain, where the curve takes it.
            if let Some(p) = latest(session, device) {
                let level = (in_db(p.input) - gain).clamp(-60.0, 0.0);
                graph.now(level, out(level));
            }
            graph.reading(0, format!("+{gain:.1} dB  ceiling {ceiling:.1} dB"));
        });
        row.block(|table| {
            table.title("Levels", "input, output and gain reduction");
            scope(table, device, session, SCOPE_H, false, true);
            knobs(table, track, device, session, color, &[(limiter::GAIN, "Gain"), (limiter::CEILING, "Ceiling"), (limiter::RELEASE, "Release"), (limiter::LINK, "Link")]);
            lookahead_row(table, track, device, limiter::LOOKAHEAD, session, color);
        });
    });
}

/// The Gate: its curve, the way up (where it opens) and the way down (where it closes), each to be
/// dragged, beside its levels and what it hears against both.
fn gate(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, keys: &[(Sidechain, String)]) {
    const FLOOR: f32 = -80.0;
    let playhead = session.transport.playhead;
    let color = theme::clip_loop();
    let [threshold, hysteresis, ratio, range, knee] = [g::THRESHOLD, g::HYSTERESIS, g::RATIO, g::RANGE, g::KNEE].map(|i| value(track, device, i, playhead));
    let closes = threshold - hysteresis;
    // Where it opens is in the editor's colour, where it closes in a dimmer one, in both pictures.
    let closing = color.gamma_multiply(0.55);
    let marks = [(closes, closing), (threshold, color)];
    let live = latest(session, device);
    table.blocks(2, |row| {
        row.block_of(SIDE_W, |table| {
            table.title("Curve", "as it opens and as it closes");
            let graph = Transfer::new(table, FLOOR);
            for (level, color) in marks {
                graph.painter.line_segment([graph.at(level, FLOOR), graph.at(level, 0.0)], Stroke::new(1.0_f32, color.gamma_multiply(0.4)));
            }
            let out = |input: f32, hysteresis: f32| gate_curve(input, threshold, hysteresis, ratio, knee, range).unwrap_or(f32::NEG_INFINITY);
            graph.curve(Stroke::new(2.0_f32, closing), |db| out(db, hysteresis));
            graph.curve(Stroke::new(2.0_f32, color), |db| out(db, 0.0));
            // The ratio is held where the way down is turned down some dB, the range at the right edge,
            // that far under what passes as it came.
            let down = (range / 2.0).clamp(1.0, 15.0);
            let under = (down / (ratio - 1.0).max(1e-3)).min(20.0);
            let steep = graph.at(closes - under, closes - under - under * (ratio - 1.0));
            let list = [
                Handle::new(g::THRESHOLD, "Threshold", graph.at(threshold, threshold), color),
                Handle::new(g::HYSTERESIS, "Hysteresis", graph.at(closes, closes), closing),
                Handle::new(g::RATIO, "Ratio", steep, closing).bends(),
                Handle::new(g::RANGE, "Range", graph.response.rect.shrink(6.0).clamp(graph.at(0.0, -range)), theme::text_dim()),
            ];
            graph.painter.extend(Shape::dashed_line(&[graph.at(FLOOR + range, FLOOR), graph.at(0.0, -range)], Stroke::new(1.0_f32, theme::text_dim().gamma_multiply(0.5)), 4.0, 4.0));
            if let Some((index, pos)) = handles(&graph.painter, &graph.response, &list).dragged() {
                let (input, output) = graph.levels(pos);
                let real = match index {
                    g::THRESHOLD => input.clamp(FLOOR, 0.0),
                    g::HYSTERESIS => (threshold - input).clamp(0.0, 24.0),
                    g::RATIO => (1.0 + (input - output).max(0.0) / (closes - input).max(0.05)).clamp(1.0, 100.0),
                    _ => (-output).clamp(0.0, g::SHUT),
                };
                set(track, device, index, real);
                session.action_label = Some("Gate".into());
            }
            // The level it hears, turned down as far as it is now: on its way between the two curves, and
            // off them while the attack and release catch up.
            if let Some(p) = live {
                let level = in_db(p.key).clamp(FLOOR, 0.0);
                graph.now(level, level + in_db(p.gain));
            }
            graph.reading(0, format!("opens {threshold:.1} dB"));
            graph.reading(1, format!("closes {closes:.1} dB"));
        });
        row.block(|table| {
            table.title_with("Levels", "", |ui| legend(ui, "Heard"));
            let heard = Lane { name: "HEARD", height: 64.0, range: [FLOOR, 0.0], marks: &marks };
            scope_over(table, device, session, SCOPE_H + 64.0, Some(heard), true, "Play the song or a note to see what it hears and when it opens");
            knobs(table, track, device, session, color, &[(g::THRESHOLD, "Threshold"), (g::HYSTERESIS, "Hysteresis"), (g::RATIO, "Ratio"), (g::RANGE, "Range"), (g::KNEE, "Knee"), (g::ATTACK, "Attack"), (g::HOLD, "Hold"), (g::RELEASE, "Release"), (g::KEY_LOW, "Key Low"), (g::KEY_HIGH, "Key High")]);
            lookahead_row(table, track, device, g::LOOKAHEAD, session, color);
            table.heading_with("Listen", |ui| {
                if choice(ui, track, device, g::LISTEN, &["Off", "On"], color) {
                    session.action_label = Some("Gate".into());
                }
                widgets::note_cell(ui, "hear what it goes by, between Key Low and Key High");
            });
            sidechain_row(table, track, device, keys, |_| {});
        });
    });
}

/// The Transient Shaper: a hit as it comes in (dim) and as it goes out, beside its levels.
fn transient_shaper(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    let playhead = session.transport.playhead;
    let color = theme::clip_loop();
    table.blocks(2, |row| {
        row.block_of(SIDE_W, |table| {
            table.title("Hit", "as it comes in and goes out");
            let (painter, graph) = table.graph("Hit", table.width(), Sense::hover());
            let rect = graph.rect;
            let params: Vec<f32> = (0..=transient::OUTPUT).map(|i| value(track, device, i, playhead)).collect();
            let (before, after) = crate::audio::transient::preview(&params, 0.4, rect.width() as usize);
            let most = after.iter().chain(&before).fold(1f32, |m, x| m.max(*x)) * 1.05;
            let (mid, half) = (rect.center().y, rect.height() / 2.0);
            for (i, b) in before.iter().enumerate() {
                let x = rect.left() + i as f32 + 0.5;
                painter.line_segment([pos2(x, mid - b / most * half), pos2(x, mid + b / most * half)], Stroke::new(1.0_f32, theme::text_dim().gamma_multiply(0.35)));
            }
            for side in [-1.0, 1.0] {
                let edge: Vec<Pos2> = after.iter().enumerate().map(|(i, a)| pos2(rect.left() + i as f32 + 0.5, mid + side * a / most * half)).collect();
                painter.add(Shape::line(edge, Stroke::new(1.5_f32, color)));
            }
            painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, format!("attack {:+.1} dB  sustain {:+.1} dB", params[transient::ATTACK], params[transient::SUSTAIN]), FontId::monospace(10.0), theme::text_dim());
        });
        row.block(|table| {
            table.title("Levels", "input, output and gain");
            scope(table, device, session, SCOPE_H, false, true);
            knobs(table, track, device, session, color, &[(transient::ATTACK, "Attack"), (transient::SUSTAIN, "Sustain"), (transient::OUTPUT, "Output"), (transient::MIX, "Mix")]);
        });
    });
}

/// How far down a plot of bands reaches, in dB: its top is a band as it was.
const TURNED: f32 = 24.0;

/// Three bands of a sound side by side, for `bands`: what each is called and its colour, and the
/// parameter and name of each edge between them.
struct Bands<'a> {
    names: [&'a str; 3],
    colors: [Color32; 3],
    edges: [(usize, &'a str); 2],
}

/// Its bands over the spectrum of what goes through `device`, what each is turned down by hanging
/// from its top, and their edges to drag. `more` draws what else there is, and may give another
/// handle: what that sets is given back while it is dragged, and to how many dB down.
fn bands(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, look: &Bands, more: impl FnOnce(&egui::Painter, Rect, &Response) -> Option<Handle<'static, usize>>) -> Option<(usize, f32)> {
    let playhead = session.transport.playhead;
    let (painter, response) = table.graph("Bands", PLOT_H * 0.75, Sense::drag());
    let rect = response.rect;
    let cross = look.edges.map(|(field, _)| value(track, device, field, playhead));
    let edges = [rect.left(), log_x(rect, cross[0]), log_x(rect, cross[1]), rect.right()];
    let band = |b: usize| Rect::from_x_y_ranges(edges[b]..=edges[b + 1], rect.y_range());
    for (b, color) in look.colors.iter().enumerate() {
        painter.rect_filled(band(b), 0.0, color.gamma_multiply(0.12));
    }
    let plot = Response::new(&painter, rect, [-TURNED, 0.0]);
    spectrum::paint(table.ui(), &painter, rect, device, session, look.colors, [edges[1], edges[2]]);
    let latest = latest(session, device);
    if let Some(m) = latest.and_then(|p| p.makeup) {
        painter.text(rect.right_top() + vec2(-6.0, 4.0), Align2::RIGHT_TOP, format!("auto makeup {m:+.1} dB"), FontId::monospace(10.0), theme::text_dim());
    }
    for (b, color) in look.colors.iter().enumerate() {
        let band = band(b);
        if let Some(p) = latest {
            let bar = Rect::from_x_y_ranges(band.x_range(), rect.top()..=plot.db_y((20.0 * p.bands[b].max(1e-4).log10()).clamp(-TURNED, 0.0)));
            painter.rect_filled(bar, 0.0, color.gamma_multiply(0.55));
        }
        painter.text(pos2(band.center().x, rect.bottom() - 14.0), Align2::CENTER_CENTER, look.names[b], FontId::proportional(10.0), *color);
    }
    for (x, hz) in edges[1..].iter().zip(cross) {
        painter.line_segment([pos2(*x, rect.top()), pos2(*x, rect.bottom())], Stroke::new(1.5_f32, theme::text()));
        // Beside its line, on the side it fits.
        let (at, align) = if x + 60.0 < rect.right() { (4.0, Align2::LEFT_TOP) } else { (-4.0, Align2::RIGHT_TOP) };
        painter.text(pos2(x + at, rect.top() + 4.0), align, format!("{hz:.0} Hz"), FontId::monospace(9.5), theme::text());
    }
    let edge = |k: usize| Handle::new(look.edges[k].0, look.edges[k].1, pos2(edges[k + 1], rect.center().y - 6.0), theme::text());
    let mut all = vec![edge(0), edge(1)];
    all.extend(more(&painter, rect, &plot));
    let (field, pos) = handles(&painter, &response, &all).dragged()?;
    if let Some((_, name)) = look.edges.iter().find(|(edge, _)| *edge == field) {
        set(track, device, field, x_hz(rect, pos.x));
        session.action_label = Some((*name).into());
        return None;
    }
    Some((field, -plot.y_db(pos.y)))
}

fn multiband(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    let colors = [theme::wave_low(), theme::wave_mid(), theme::wave_high()];
    table.title("Bands", "drag the crossovers; each band compresses on its own");
    bands(table, track, device, session, &Bands { names: mb::BANDS, colors, edges: [(mb::LOW_CROSS, "Low Crossover"), (mb::HIGH_CROSS, "High Crossover")] }, |_, _, _| None);
    table.blocks(3, |row| {
        for (b, color) in colors.into_iter().enumerate() {
            row.block(|table| {
                table.heading(mb::BANDS[b]);
                knobs(table, track, device, session, color, &[(mb::band(b, mb::THRESHOLD), "Threshold"), (mb::band(b, mb::RATIO), "Ratio"), (mb::band(b, mb::ATTACK), "Attack"), (mb::band(b, mb::RELEASE), "Release"), (mb::band(b, mb::GAIN), "Gain")]);
            });
        }
    });
    knobs(table, track, device, session, theme::text_dim(), &[(mb::KNEE, "Knee"), (mb::MIX, "Mix"), (mb::OUTPUT, "Output")]);
    makeup_row(table, track, device, mb::MAKEUP_MODE, "Output", session, theme::text_dim());
    lookahead_row(table, track, device, mb::LOOKAHEAD, session, theme::text_dim());
}

/// The De-esser: its band over the spectrum, how far it is turned down now and at most, what an ess
/// is told by against where one starts, and its levels.
fn de_esser(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, keys: &[(Sidechain, String)]) {
    let playhead = session.transport.playhead;
    let (color, rest) = (theme::clip_loop(), theme::text_dim());
    let chosen = |track: &Track, index: usize| value(track, device, index, playhead).round() as usize;
    let (amount, whole) = (value(track, device, de::AMOUNT, playhead), chosen(track, de::MODE) == de::WHOLE);
    let [low, high] = crate::audio::de_esser::edges(value(track, device, de::LOW, playhead) as f64, value(track, device, de::HIGH, playhead) as f64);
    let now = latest(session, device).map(|p| -20.0 * p.gain.max(1e-5).log10());
    let rate = session.tap_rate as f64;
    table.title("Band", "where esses are; drag its edges, and how far they go down at most");
    let curves = |painter: &egui::Painter, rect: Rect, plot: &Response| {
        let freqs = plot.freqs();
        let turned = |down: f32| -> Vec<f32> { freqs.iter().map(|hz| if whole { -down } else { span_db(*hz as f64, [low, high], -down as f64, rate) as f32 }).collect() };
        painter.extend(Shape::dashed_line(&plot.line(&freqs, &turned(amount)), Stroke::new(1.4_f32, color), 6.0, 4.0));
        if let Some(now) = now {
            plot.paint(painter, &freqs, &turned(now), Stroke::new(2.0_f32, theme::text()));
        }
        // On the curve, which on a slow output (a headset's) ends before the band does.
        let middle = log_x(rect, (low * high.min(rate * 0.45)).sqrt() as f32);
        Some(Handle::new(de::AMOUNT, "Amount", pos2(middle, plot.db_y(-amount)), color))
    };
    if let Some((index, down)) = bands(table, track, device, session, &Bands { names: ["", "Esses", ""], colors: [rest, color, rest], edges: [(de::LOW, "Low Edge"), (de::HIGH, "High Edge")] }, curves) {
        set(track, device, index, down);
        session.action_label = Some("De-esser".into());
    }
    let level = chosen(track, de::DETECT) == de::LEVEL;
    table.blocks(2, |row| {
        row.block(|table| {
            table.title("Detector", if level { "the band's level; drag where an ess starts" } else { "the band over the rest; drag where an ess starts" });
            let (index, range) = if level { (de::THRESHOLD, [-72.0, 0.0]) } else { (de::SENSITIVITY, [-36.0, 36.0]) };
            let set_to = value(track, device, index, playhead);
            let threshold = if level { set_to } else { de::over(set_to as f64) as f32 };
            let lane = Lane { name: "Detector", height: SCOPE_H, range, marks: &[(threshold, color)] };
            let graph = detector(table, device, session, &lane, "Play the song or a note to see what it goes by");
            let rect = graph.response.rect;
            let handle = Handle::new(index, if level { "Threshold" } else { "Sensitivity" }, pos2(rect.right() - 12.0, graph.y(threshold)), color);
            if let Some((_, pos)) = handles(&graph.painter, &graph.response, &[handle]).dragged() {
                let db = graph.db(pos.y);
                set(track, device, index, if level { db } else { de::sensitivity(db as f64) as f32 });
                session.action_label = Some("De-esser".into());
            }
            let reading = latest(session, device).map(|p| heard_db(&p)).filter(|db| *db > range[0]).map_or(String::new(), |db| format!("  now {db:+.1} dB"));
            graph.painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, format!("an ess over {threshold:+.1} dB{reading}"), FontId::monospace(10.0), theme::text_dim());
        });
        row.block(|table| {
            table.title("Levels", "input, output and gain reduction");
            scope(table, device, session, SCOPE_H, false, true);
        });
    });
    let mut pick = |table: &mut Table<'_>, name: &str, index: usize, labels: &[&str], about: &str| {
        table.heading_with(name, |ui| {
            if choice(ui, track, device, index, labels, color) {
                session.action_label = Some("De-esser".into());
            }
            widgets::note_cell(ui, about);
        });
    };
    pick(table, "Detect", de::DETECT, &de::DETECTS, if level { "an ess is where the band is loud" } else { "an ess is where the band stands out, however loud the voice" });
    pick(table, "Mode", de::MODE, &de::MODES, if whole { "an ess is turned down in the whole sound" } else { "only the band is turned down" });
    pick(table, "Listen", de::LISTEN, &de::LISTENS, "to what it takes out, or to the band it hears");
    lookahead_row(table, track, device, de::LOOKAHEAD, session, color);
    sidechain_row(table, track, device, keys, |_| {});
    let start = if level { (de::THRESHOLD, "Threshold") } else { (de::SENSITIVITY, "Sensitivity") };
    knobs(table, track, device, session, color, &[(de::LOW, "Low Edge"), (de::HIGH, "High Edge"), start, (de::AMOUNT, "Amount"), (de::ATTACK, "Attack"), (de::RELEASE, "Release"), (de::LINK, "Link")]);
}

/// Echoes as `echoes` draws them: which parameters set them (the Time, its Division and Feel, the
/// Feedback), and where they are now, in ms and as shares of full.
pub(super) struct Echoes<'a> {
    /// What dragging one is called in the history.
    pub label: &'a str,
    pub time: usize,
    pub division: usize,
    pub feel: usize,
    pub feedback: usize,
    /// Whether the time is a note value.
    pub synced: bool,
    /// How late the first is, and each after the last.
    pub first: f32,
    pub every: f32,
    pub level: f32,
    pub mix: f32,
}

/// The dry sound and its echoes over time, each as tall as it is loud, in the colour and with the name
/// `mark` gives the `k`th: the first to drag for the time, the second for the feedback.
#[allow(clippy::too_many_arguments)]
pub(super) fn echoes(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, tempo: f64, height: f32, shape: &Echoes<'_>, mark: impl Fn(usize) -> (Color32, Option<String>)) {
    let label = |track: &Track, i: usize| track.param(ParamTarget::Device { device, param: i }).map_or(String::new(), |p| p.format(p.value));
    let (painter, response) = table.graph("Echoes", height, Sense::drag());
    let rect = response.rect;
    let &Echoes { first, every, level: feedback, mix, synced, .. } = shape;
    // The scale holds still while an echo is dragged: it follows the time, which the drag changes.
    let span_key = egui::Id::new(("echoes_span", device));
    let natural = (every * 8.0).clamp(500.0, 8000.0).max((first + every) * 1.1);
    let span = if response.dragged() { table.ui().data(|d| d.get_temp::<f32>(span_key)).unwrap_or(natural) } else { natural };
    table.ui().data_mut(|d| d.insert_temp(span_key, span));
    let to_x = |ms: f32| rect.left() + 12.0 + ms / span * (rect.width() - 24.0);
    let to_y = |level: f32| rect.bottom() - 16.0 - level.clamp(0.0, 1.0) * (rect.height() - 28.0);
    let mut labelled = f32::NEG_INFINITY;
    for ms in [100.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 6000.0].into_iter().filter(|ms| *ms < span) {
        let x = to_x(ms);
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom() - 12.0)], Stroke::new(1.0_f32, theme::grid_sub()));
        // Only where there is room beside the last label.
        if x - labelled > 44.0 {
            painter.text(pos2(x + 3.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, if ms >= 1000.0 { format!("{}s", ms / 1000.0) } else { format!("{ms}ms") }, FontId::proportional(9.0), theme::text_dim().gamma_multiply(0.7));
            labelled = x;
        }
    }
    painter.line_segment([pos2(to_x(0.0), to_y(0.0)), pos2(to_x(0.0), to_y(1.0 - mix))], Stroke::new(4.0_f32, theme::text_dim()));
    let at = |k: usize| first + every * (k - 1) as f32;
    let mut level = mix;
    let mut k = 1;
    let mut named = f32::NEG_INFINITY;
    while to_x(at(k)) < rect.right() && level > 0.005 && k < 64 {
        let x = to_x(at(k));
        let (shade, name) = mark(k);
        painter.line_segment([pos2(x, to_y(0.0)), pos2(x, to_y(level))], Stroke::new(4.0_f32, shade.gamma_multiply(0.4 + 0.6 * level / mix.max(1e-3))));
        if let Some(name) = name.filter(|name| x - named > 6.0 * name.chars().count() as f32) {
            // Clear of the handles on the first two.
            let above = if k <= 2 { 9.0 } else { 3.0 };
            painter.text(pos2(x, to_y(level) - above), Align2::CENTER_BOTTOM, name, FontId::proportional(9.0), shade);
            named = x;
        }
        level *= feedback;
        k += 1;
    }
    let ends = [Handle::new(shape.time, "Time", pos2(to_x(first), to_y(mix)), mark(1).0), Handle::new(shape.feedback, "Feedback", pos2(to_x(at(2)), to_y(mix * feedback)), theme::accent())];
    // With none mixed in there is no second one to set the feedback by.
    let held = handles(&painter, &response, if mix > 0.0 { &ends } else { &ends[..1] });
    if let Some((index, pos)) = held.dragged() {
        let ms = (pos.x - rect.left() - 12.0) / (rect.width() - 24.0) * span;
        if index == shape.feedback {
            let level = (rect.bottom() - 16.0 - pos.y) / (rect.height() - 28.0);
            set(track, device, index, (level / mix * 100.0).clamp(0.0, 100.0));
        } else if synced {
            // The note value nearest where it is dropped, straight, dotted or triplet.
            let values = track.param(ParamTarget::Device { device, param: shape.division }).map_or(1, |p| p.labels.len());
            let beats = crate::model::seconds_to_beats(ms.max(1.0) as f64 / 1000.0, tempo);
            let nearest = (0..values)
                .flat_map(|i| (0..3).map(move |f| (i, f)))
                .min_by(|a, b| {
                    let off = |(i, f): (usize, usize)| (crate::model::note_value(i as f32, f as f32) / beats).ln().abs();
                    off(*a).total_cmp(&off(*b))
                });
            if let Some((i, f)) = nearest {
                set(track, device, shape.division, i as f32);
                set(track, device, shape.feel, f as f32);
            }
        } else if let Some((least, most)) = track.param(ParamTarget::Device { device, param: index }).map(|p| (p.min, p.max)) {
            set(track, device, index, ms.clamp(least, most));
        }
        session.action_label = Some(shape.label.into());
    }
    let length = if synced {
        let feel = label(track, shape.feel);
        let feel = if feel == "Straight" { String::new() } else { format!(" {}", feel.to_lowercase()) };
        format!("{}{feel} · {first:.0} ms", label(track, shape.division))
    } else {
        format!("{first:.0} ms")
    };
    painter.text(rect.right_top() + vec2(-8.0, 6.0), Align2::RIGHT_TOP, format!("{length} · {:.0}% feedback", feedback * 100.0), FontId::monospace(10.0), theme::text_dim());
}

fn delay(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, tempo: f64) {
    use crate::model::delay as d;
    let playhead = session.transport.playhead;
    let color = theme::solo();
    let right = theme::accent();
    table.title("Echoes", "drag the first echo for the time, the second for the feedback");
    let values: Vec<f32> = (0..=d::WIDTH).map(|i| value(track, device, i, playhead)).collect();
    let time = d::seconds(&values, tempo) * 1000.0;
    let synced = values[d::SYNC] >= 0.5;
    let ping_pong = values[d::MODE].round() as usize == d::PING_PONG;
    let shape = Echoes { label: "Delay", time: d::TIME, division: d::DIVISION, feel: d::FEEL, feedback: d::FEEDBACK, synced, first: time, every: time, level: values[d::FEEDBACK] / 100.0, mix: values[d::MIX] / 100.0 };
    // Ping-pong echoes start on the left and take turns.
    echoes(table, track, device, session, tempo, 120.0, &shape, |k| match (ping_pong, k % 2 == 1) {
        (false, _) => (color, None),
        (true, true) => (color, Some("L".into())),
        (true, false) => (right, Some("R".into())),
    });
    table.title("Signal", "the dry input and what comes out with the echoes");
    scope(table, device, session, SCOPE_H, false, false);
    table.heading_with("Sync", |ui| choice(ui, track, device, d::SYNC, &["Off", "On"], color));
    table.heading_with("Mode", |ui| {
        choice(ui, track, device, d::MODE, &d::MODES, color);
        widgets::note_cell(ui, if ping_pong { "echoes bounce left and right" } else { "each side echoes itself" });
    });
    let timing: &[(usize, &str)] = if synced { &[(d::DIVISION, "Division"), (d::FEEL, "Feel")] } else { &[(d::TIME, "Time")] };
    let list: Vec<(usize, &str)> = timing.iter().copied().chain([(d::FEEDBACK, "Feedback"), (d::MIX, "Mix"), (d::WIDTH, "Width"), (d::OFFSET, "Offset"), (d::LOW_CUT, "Low Cut"), (d::HIGH_CUT, "High Cut"), (d::SATURATION, "Saturation"), (d::MOD_DEPTH, "Mod Depth"), (d::MOD_RATE, "Mod Rate"), (d::DUCK, "Duck")]).collect();
    knobs(table, track, device, session, color, &list);
}

/// The room a reverb suggests: a box sized by Size, its walls darker the more they damp, and sound
/// paths from a source to the listener that flash with the input.
fn room(painter: &egui::Painter, rect: Rect, size: f32, decay: f32, damping: f32, pulse: f32, color: Color32) {
    let scale = 0.5 + size / 100.0;
    let (w, d, h) = (1.6 * scale, 2.2 * scale, 0.9 + 0.3 * scale);
    let project = |p: [f32; 3]| -> Pos2 {
        let (yaw, pitch) = (0.55f32, 0.32f32);
        let (x, z) = (p[0] * yaw.cos() - p[2] * yaw.sin(), p[0] * yaw.sin() + p[2] * yaw.cos());
        let (y, z) = (p[1] * pitch.cos() - z * pitch.sin(), p[1] * pitch.sin() + z * pitch.cos());
        let depth = 5.5 + z;
        let f = rect.height() * 1.9;
        pos2(rect.center().x + x * f / depth, rect.center().y + 10.0 - y * f / depth)
    };
    let corner = |i: usize| [if i & 1 == 0 { -w / 2.0 } else { w / 2.0 }, if i & 2 == 0 { -h / 2.0 } else { h / 2.0 }, if i & 4 == 0 { -d / 2.0 } else { d / 2.0 }];
    let wall = Color32::from_rgb(color.r() / 3, color.g() / 3, color.b() / 3).gamma_multiply(0.25 + 0.5 * damping / 100.0);
    for face in [[0usize, 1, 5, 4], [0, 2, 6, 4], [4, 5, 7, 6]] {
        painter.add(Shape::convex_polygon(face.iter().map(|i| project(corner(*i))).collect(), wall, Stroke::NONE));
    }
    for (a, b) in [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)] {
        painter.line_segment([project(corner(a)), project(corner(b))], Stroke::new(1.2_f32, color.gamma_multiply(0.7)));
    }
    let source = [-w * 0.25, -h * 0.2, -d * 0.25];
    let listener = [w * 0.2, -h * 0.25, d * 0.25];
    let rays = (4.0 + decay * 3.0).round().clamp(4.0, 28.0) as usize;
    for k in 0..rays {
        let a = k as f32 / rays as f32 * std::f32::consts::TAU;
        let bounce = [(a.cos() * 0.5) * w, (a.sin() * 0.45) * h, if k % 2 == 0 { d / 2.0 } else { -d / 2.0 }];
        let fade = (1.0 - k as f32 / rays as f32 * 0.6) * (0.25 + 0.75 * pulse);
        let stroke = Stroke::new(1.0_f32, color.gamma_multiply(0.15 + 0.55 * fade));
        painter.line_segment([project(source), project(bounce)], stroke);
        painter.line_segment([project(bounce), project(listener)], stroke);
    }
    painter.circle_filled(project(source), 5.0, theme::accent());
    painter.circle_filled(project(listener), 5.0, theme::text());
}

/// Gives the reverb an impulse response to convolve with, switching it to Convolution.
pub fn load_impulse(track: &mut Track, device: Uid, path: std::path::PathBuf) {
    if let Some(d) = track.devices.iter_mut().find(|d| d.id == device) {
        if d.samples.is_empty() {
            d.samples.push(None);
        }
        let mut media = crate::model::MediaRef::default();
        media.set_path(path);
        d.samples[0] = Some(media);
        if let Some(p) = d.params.get_mut(r::MODE) {
            p.value = p.normalize(r::CONVOLUTION as f32);
        }
    }
}

fn reverb(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, media: &mut MediaCache) {
    let playhead = session.transport.playhead;
    let color = theme::violet();
    let (size, decay, damping) = (value(track, device, r::SIZE, playhead), value(track, device, r::DECAY, playhead), value(track, device, r::DAMPING, playhead));
    let mode = value(track, device, r::MODE, playhead).round() as usize;
    let mut loaded = None;
    let whole = table.part(|table| {
        table.heading_with("Reverb", |ui| choice(ui, track, device, r::MODE, &r::MODES, color));
        if mode == r::CONVOLUTION {
            table.title("Impulse response", "a space as recorded, played for every sound that goes in");
            let sample = track.devices.iter().find(|d| d.id == device).and_then(|d| d.samples.first().cloned().flatten());
            let buffer = sample.as_ref().and_then(|m| m.path.as_deref()).and_then(|p| media.audio(p));
            let (painter, graph) = table.graph("Impulse response", 120.0, Sense::hover());
            let rect = graph.rect;
            if super::synth_editor::waveform(&painter, rect.shrink(4.0), buffer.as_deref(), color, "Load an impulse response, or drop an audio file here")
                && let Some(b) = &buffer
            {
                // How much of it plays.
                let length = value(track, device, r::LENGTH, playhead) / 100.0;
                let at = rect.left() + 4.0 + (rect.width() - 8.0) * length;
                painter.rect_filled(Rect::from_min_max(pos2(at, rect.top()), rect.right_bottom()), 0.0, theme::bg().gamma_multiply(0.6));
                painter.line_segment([pos2(at, rect.top()), pos2(at, rect.bottom())], Stroke::new(1.0_f32, color));
                painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, format!("{:.2} s", b.len() as f32 / b.rate as f32), FontId::proportional(10.0), theme::text_dim());
            }
            loaded = load_row(table, "Load impulse response", "A recording of a space's answer to a click, or drop one here", sample.as_ref());
            knobs(table, track, device, session, color, &[(r::LENGTH, "Length")]);
        } else {
            table.title("Room", "size, how long it rings and how much the walls soak up the highs");
            let (painter, graph) = table.graph("Room", 200.0, Sense::hover());
            let rect = graph.rect;
            let pulse = latest(session, device).map_or(0.0, |p| p.input.clamp(0.0, 1.0).sqrt());
            if session.hearing(device) {
                table.ui().ctx().request_repaint();
            }
            room(&painter, Rect::from_min_max(rect.min, pos2(rect.left() + rect.width() * 0.6, rect.bottom())), size, decay, damping, pulse, color);
            let tail = Rect::from_min_max(pos2(rect.left() + rect.width() * 0.62, rect.top() + 16.0), rect.max - vec2(8.0, 16.0));
            painter.text(tail.left_top() + vec2(0.0, -12.0), Align2::LEFT_TOP, format!("Decay {decay:.1} s"), FontId::monospace(10.0), theme::text_dim());
            let span = (decay * 1.3).max(0.5);
            let curve = |cutoff: f32| -> Vec<Pos2> {
                (0..=60).map(|i| {
                    let t = i as f32 / 60.0 * span;
                    let level = 10f32.powf(-3.0 * t / (decay * cutoff).max(0.05));
                    pos2(tail.left() + i as f32 / 60.0 * tail.width(), tail.bottom() - level * tail.height())
                }).collect()
            };
            painter.add(Shape::line(curve(1.0), Stroke::new(2.0_f32, color)));
            painter.add(Shape::line(curve(1.0 - damping / 100.0 * 0.6), Stroke::new(1.2_f32, color.gamma_multiply(0.5))));
            painter.text(tail.right_bottom() + vec2(0.0, 2.0), Align2::RIGHT_TOP, "lows · highs", FontId::proportional(9.0), theme::text_dim().gamma_multiply(0.7));
            knobs(table, track, device, session, color, &[(r::SIZE, "Size"), (r::DECAY, "Decay"), (r::DAMPING, "Damping"), (r::DIFFUSION, "Diffusion"), (r::EARLY, "Early"), (r::MODULATION, "Modulation")]);
            table.heading_with("Freeze", |ui| {
                if choice(ui, track, device, r::FREEZE, &["Off", "On"], color) {
                    session.action_label = Some("Freeze".into());
                }
                widgets::note_cell(ui, "holds the hall as it is, nothing more going in");
            });
        }
        table.title("Space", "how long before it, what of it is heard, how wide, and how much");
        knobs(table, track, device, session, color, &[(r::PRE_DELAY, "Pre-delay"), (r::LOW_CUT, "Low Cut"), (r::HIGH_CUT, "High Cut"), (r::WIDTH, "Width"), (r::MIX, "Mix")]);
        table.title("Signal", "dry input and the reverb that comes out");
        scope(table, device, session, SCOPE_H, false, false);
    });
    if let Some(path) = loaded.or(widgets::file_drop(&whole.response, color)) {
        load_impulse(track, device, path);
        session.action_label = Some("Load Impulse Response".into());
    }
}

/// A shape across `table`: what goes in across it, what comes out (`gain` times as loud, `mix` of it
/// with the dry) up it, against the line of a sound left as it is. A shape that loops shows both ways
/// round. While it plays, `level` is how loud what goes in is: the part of the shape it goes round
/// lights up, a loop as far as it goes.
fn shape_graph(table: &mut Table<'_>, shape: &crate::audio::shaping::Shape, gain: f32, mix: f32, level: Option<f32>, color: Color32, reading: &str) {
    let (painter, graph) = table.graph("Shape", table.width(), Sense::hover());
    let rect = graph.rect;
    let plot = rect.shrink(6.0);
    painter.line_segment([pos2(plot.center().x, plot.top()), pos2(plot.center().x, plot.bottom())], Stroke::new(1.0_f32, theme::grid_sub()));
    painter.line_segment([pos2(plot.left(), plot.center().y), pos2(plot.right(), plot.center().y)], Stroke::new(1.0_f32, theme::grid_sub()));
    painter.line_segment([plot.left_bottom(), plot.right_top()], Stroke::new(1.0_f32, theme::grid_beat()));
    let to = |x: f32, y: f32| pos2(plot.center().x + x * plot.width() * 0.5, plot.center().y - (y * 0.5 * plot.height()).clamp(-plot.height(), plot.height()));
    let round = |level: f32| {
        let mut round: Vec<Pos2> = shape.cycle::<256>(level as f64).iter().map(|[x, y]| {
            let x = *x as f32;
            to(x, x + (*y as f32 * gain - x) * mix)
        }).collect();
        round.push(round[0]);
        round
    };
    // As it bends a sound that swings all the way, and one as loud as what plays.
    let level = level.map(|l| l.min(1.0)).filter(|l| *l > 1e-3);
    painter.add(Shape::line(round(1.0), Stroke::new(2.0_f32, if level.is_some() { color.gamma_multiply(0.4) } else { color })));
    if let Some(level) = level {
        for x in [-level, level] {
            painter.line_segment([to(x, -1.0), to(x, 1.0)], Stroke::new(1.0_f32, theme::text().gamma_multiply(0.4)));
        }
        painter.add(Shape::line(round(level), Stroke::new(2.4_f32, color)));
    }
    painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, reading, FontId::monospace(10.0), theme::text_dim());
}

fn distortion(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    use crate::model::distortion as d;
    let playhead = session.transport.playhead;
    let color = theme::arm();
    table.blocks(2, |row| {
        row.block_of(SIDE_W, |table| {
            table.title("Shape", "input to output, driven");
            let mode = value(track, device, d::MODE, playhead).round() as usize;
            let drive_db = value(track, device, d::DRIVE, playhead);
            let mix = value(track, device, d::MIX, playhead) / 100.0;
            let shape = crate::audio::distortion::shape(mode, drive_db as f64, value(track, device, d::BIAS, playhead) as f64 / 100.0);
            let reading = format!("{} +{drive_db:.0} dB", d::MODES[mode.min(d::MODES.len() - 1)]);
            shape_graph(table, &shape, 1.0, mix, latest(session, device).map(|p| p.input), color, &reading);
        });
        row.block(|table| {
            table.title("Levels", "input and output");
            scope(table, device, session, SCOPE_H, false, false);
            table.heading_with("Mode", |ui| choice(ui, track, device, d::MODE, &d::MODES, color));
            knobs(table, track, device, session, color, &[(d::DRIVE, "Drive"), (d::BIAS, "Bias"), (d::TONE, "Tone"), (d::LOW_CUT, "Low Cut"), (d::CLEAN_LOWS, "Clean Lows"), (d::MIX, "Mix"), (d::OUTPUT, "Output")]);
        });
    });
}

/// The Saturator: the loop or curve of its mode, how that and the Tone leave the spectrum, and how
/// the pitch wanders over four seconds.
fn saturator(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    use crate::audio::wow::{Motion, bends};
    use crate::model::saturator as s;
    let playhead = session.transport.playhead;
    let color = theme::arm();
    let params: Vec<f32> = (0..=s::MIX).map(|i| value(track, device, i, playhead)).collect();
    let mode = (params[s::MODE].round() as usize).min(s::MODES.len() - 1);
    let about = match mode {
        s::CONSOLE => "a transformer's loop, as 50 Hz goes round",
        s::TUBE => "a tube's: rounded one way, cut the other",
        _ => "a tape's loop: another way up than down",
    };
    table.blocks(2, |row| {
        row.block_of(SIDE_W, |table| {
            table.title("Shape", "input to output, driven").on_hover_text(about);
            // Its lows at 50 Hz, 256 points of a cycle.
            let shape = crate::audio::saturator::shape(mode, params[s::DRIVE] as f64, params[s::BIAS] as f64 / 100.0, 50.0 * 256.0);
            let gain = crate::audio::saturator::matched(&shape) as f32;
            let live = latest(session, device);
            let makeup = live.and_then(|p| p.makeup).map_or(String::new(), |m| format!("\nauto {m:+.1} dB"));
            let reading = format!("{} {:+.0} dB{makeup}", s::MODES[mode], params[s::DRIVE]);
            shape_graph(table, &shape, gain, params[s::MIX] / 100.0, live.map(|p| p.input), color, &reading);
        });
        row.block(|table| {
            table.title("Levels", "input and output");
            scope(table, device, session, SCOPE_H, false, false);
            table.heading_with("Mode", |ui| {
                choice(ui, track, device, s::MODE, &s::MODES, color);
                widgets::note_cell(ui, about);
            });
            knobs(table, track, device, session, color, &[(s::DRIVE, "Drive"), (s::BIAS, "Bias"), (s::TONE, "Tone"), (s::OUTPUT, "Output"), (s::MIX, "Mix")]);
        });
    });
    table.blocks(2, |row| {
        row.block(|table| {
            table.title("Response", "what it does to a quiet sound");
            let (painter, graph) = table.graph("Response", MOTION_H, Sense::hover());
            let plot = Response::new(&painter, graph.rect, [-12.0, 12.0]);
            let freqs = plot.freqs();
            plot.paint(&painter, &freqs, &crate::audio::saturator::response(&params, &freqs, session.tap_rate as f64), Stroke::new(2.0_f32, color));
            match mode {
                s::TAPE => {
                    table.heading_with("Speed", |ui| choice(ui, track, device, s::SPEED, &s::SPEEDS, color));
                    knobs(table, track, device, session, color, &[(s::HEAD_BUMP, "Head Bump"), (s::NOISE, "Noise")]);
                }
                s::CONSOLE => knobs(table, track, device, session, color, &[(s::CROSSTALK, "Crosstalk"), (s::NOISE, "Noise")]),
                _ => knobs(table, track, device, session, color, &[(s::NOISE, "Noise")]),
            }
        });
        row.block(|table| {
            table.title("Wow and Flutter", "the pitch over four seconds");
            // As tall as what is beside it, a tape's speeds with it, so the knobs under them are in line.
            let beside = if mode == s::TAPE { theme::ROW_H - 1.0 } else { 0.0 };
            let (painter, graph) = table.graph("Wow and Flutter", MOTION_H + beside, Sense::hover());
            let rect = graph.rect;
            let motions = [(s::WOW, s::WOW_RATE), (s::FLUTTER, s::FLUTTER_RATE)].map(|(depth, rate)| Motion { cents: params[depth] as f64, hz: params[rate] as f64 });
            // As many cents either way as they go together, on a scale that doesn't make much of little.
            let most = motions.iter().map(|m| m.cents).sum::<f64>().max(5.0) as f32;
            for second in 1..4 {
                let x = rect.left() + rect.width() * second as f32 / 4.0;
                painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0_f32, theme::grid_sub()));
            }
            painter.line_segment([rect.left_center(), rect.right_center()], Stroke::new(1.0_f32, theme::grid_beat()));
            let count = rect.width() as usize + 1;
            let pitch = bends(motions, 4.0 / rect.width().max(1.0) as f64, count);
            let line = pitch.iter().enumerate().map(|(i, cents)| pos2(rect.left() + i as f32, rect.center().y - *cents as f32 / most * rect.height() * 0.42)).collect();
            painter.add(Shape::line(line, Stroke::new(1.6_f32, theme::violet())));
            painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, format!("± {most:.0} cents"), FontId::monospace(10.0), theme::text_dim());
            knobs(table, track, device, session, theme::violet(), &[(s::WOW, "Wow"), (s::WOW_RATE, "Wow Rate"), (s::FLUTTER, "Flutter"), (s::FLUTTER_RATE, "Flutter Rate")]);
        });
    });
    makeup_row(table, track, device, s::MAKEUP_MODE, "Output", session, color);
}

/// Where what turns in a device is as it plays (a wave, a speaker's rotors), as `read` finds it in its
/// probe; held where it was while it doesn't.
pub(super) fn turning<T: Clone + Default + Send + Sync + 'static>(ui: &Ui, session: &Session, device: Uid, read: impl FnOnce(&crate::audio::Probe) -> T) -> T {
    let id = egui::Id::new(("turning", device));
    match latest(session, device) {
        Some(p) => {
            ui.ctx().request_repaint();
            let at = read(&p);
            ui.data_mut(|d| d.insert_temp(id, at.clone()));
            at
        }
        None => ui.data(|d| d.get_temp::<T>(id)).unwrap_or_default(),
    }
}

/// Where an effect's wave is as it plays, in turns of it.
pub(super) fn wave_phase(ui: &Ui, session: &Session, device: Uid) -> f64 {
    turning(ui, session, device, |p| p.turn as f64 + p.phase as f64)
}

/// The Chorus's wave as a loop, further out where it makes a copy later, with each copy where it is
/// round it: the left's filled, the right's ringed, so with no Spread each sits in the other.
#[allow(clippy::too_many_arguments)]
fn chorus_loop(painter: &egui::Painter, rect: Rect, shape: usize, depth: f64, voices: usize, spread: f64, phase: f64, sides: [Color32; 2]) {
    use crate::model::chorus as ch;
    let centre = rect.center();
    let base = rect.width().min(rect.height()) * 0.33;
    let swing = (depth / 12.0).sqrt().clamp(0.0, 1.0) as f32 * 0.38;
    // Clockwise from the top.
    let at = |p: f64| {
        let r = base * (1.0 + swing * ch::wave(p, shape) as f32);
        let a = (std::f64::consts::TAU * p) as f32 - std::f32::consts::FRAC_PI_2;
        centre + vec2(a.cos(), a.sin()) * r
    };
    painter.circle_stroke(centre, base, Stroke::new(1.0_f32, theme::grid_beat()));
    let ring: Vec<Pos2> = (0..=144).map(|i| at(i as f64 / 144.0)).collect();
    painter.add(Shape::line(ring, Stroke::new(1.6_f32, theme::text_dim())));
    painter.line_segment([centre, at(phase)], Stroke::new(1.0_f32, theme::text_dim().gamma_multiply(0.5)));
    for voice in 0..voices {
        painter.circle_filled(at(ch::phase(phase, voice, voices as f64, 0, spread)), 5.0, sides[0]);
        painter.circle_stroke(at(ch::phase(phase, voice, voices as f64, 1, spread)), 7.0, Stroke::new(1.8_f32, sides[1]));
    }
    painter.circle_filled(rect.left_bottom() + vec2(10.0, -10.0), 4.0, sides[0]);
    painter.text(rect.left_bottom() + vec2(18.0, -10.0), Align2::LEFT_CENTER, "left", FontId::proportional(9.5), theme::text_dim());
    painter.circle_stroke(rect.right_bottom() + vec2(-34.0, -10.0), 5.0, Stroke::new(1.5_f32, sides[1]));
    painter.text(rect.right_bottom() + vec2(-26.0, -10.0), Align2::LEFT_CENTER, "right", FontId::proportional(9.5), theme::text_dim());
}

/// The Chorus: its wave round a loop with every copy on it, how late each copy is over two turns
/// of it (the Delay and the Depth to drag), and the band the copies sing in (the cuts to drag).
fn chorus(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    use crate::model::chorus as ch;
    let playhead = session.transport.playhead;
    let (color, right) = (theme::accent(), theme::violet());
    let get = |track: &Track, i: usize| value(track, device, i, playhead) as f64;
    let voices = (get(track, ch::VOICES).round() as usize + 1).clamp(1, ch::MOST);
    let shape = get(track, ch::SHAPE).round() as usize;
    let (rate, depth, delay, spread) = (get(track, ch::RATE), get(track, ch::DEPTH), get(track, ch::DELAY), get(track, ch::SPREAD) / 100.0);
    let phase = wave_phase(table.ui(), session, device);
    table.blocks(2, |row| {
        row.block_of(SIDE_W, |table| {
            table.title("Motion", "further out is later");
            let (painter, graph) = table.graph("Motion", table.width(), Sense::hover());
            let rect = graph.rect;
            chorus_loop(&painter, rect, shape, depth, voices, spread, phase, [color, right]);
            painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, format!("{} · {rate:.2} Hz", ch::SHAPES[shape.min(ch::SHAPES.len() - 1)]), FontId::monospace(10.0), theme::text_dim());
        });
        row.block(|table| {
            table.title("Copies", "how late each is over two turns; drag for the Delay and Depth");
            let (painter, response) = table.graph("Copies", 156.0, Sense::drag());
            let rect = response.rect;
            let plot = Rect::from_min_max(rect.min + vec2(34.0, 18.0), rect.max - vec2(10.0, 16.0));
            // The scale holds still while a handle is dragged: it follows the delays, which the drag changes.
            let top_key = egui::Id::new(("chorus_top", device));
            let natural = ((delay + depth) * 1.4).clamp(6.0, ch::LATEST_MS);
            let top = if response.dragged() { table.ui().data(|d| d.get_temp::<f64>(top_key)).unwrap_or(natural) } else { natural };
            table.ui().data_mut(|d| d.insert_temp(top_key, top));
            let to_y = |ms: f64| plot.bottom() - (ms / top).clamp(0.0, 1.05) as f32 * plot.height();
            let to_x = |turns: f64| plot.left() + (turns / 2.0) as f32 * plot.width();
            let mut labelled = f32::INFINITY;
            for ms in [1.0, 2.0, 5.0, 10.0, 20.0, 50.0].into_iter().filter(|ms| *ms < top) {
                let y = to_y(ms);
                painter.line_segment([pos2(plot.left(), y), pos2(plot.right(), y)], Stroke::new(1.0_f32, theme::grid_sub()));
                // Only where there is room above the last label.
                if labelled - y > 14.0 {
                    painter.text(pos2(plot.left() - 4.0, y), Align2::RIGHT_CENTER, format!("{ms} ms"), FontId::proportional(9.0), theme::text_dim().gamma_multiply(0.7));
                    labelled = y;
                }
            }
            for turn in [0.5, 1.0, 1.5, 2.0] {
                let x = to_x(turn);
                painter.line_segment([pos2(x, plot.top()), pos2(x, plot.bottom())], Stroke::new(1.0_f32, if turn == 1.0 { theme::grid_beat() } else { theme::grid_sub() }));
                let align = if turn == 2.0 { Align2::RIGHT_BOTTOM } else { Align2::CENTER_BOTTOM };
                painter.text(pos2(x, rect.bottom() - 2.0), align, format!("{:.2} s", turn / rate.max(1e-3)), FontId::proportional(9.0), theme::text_dim().gamma_multiply(0.7));
            }
            // From the soonest any of them comes to the latest.
            let high = (0..voices).map(|v| to_y(ch::late(delay, depth, v, 1.0))).fold(f32::INFINITY, f32::min);
            let low = (0..voices).map(|v| to_y(ch::late(delay, depth, v, -1.0))).fold(f32::NEG_INFINITY, f32::max);
            painter.rect_filled(Rect::from_x_y_ranges(plot.x_range(), high..=low), 0.0, color.gamma_multiply(0.08));
            painter.add(Shape::dashed_line(&[pos2(plot.left(), to_y(delay)), pos2(plot.right(), to_y(delay))], Stroke::new(1.0_f32, theme::text_dim()), 4.0, 3.0));
            // The right's under the left's, wider, so where they are the same both show.
            for (side, stroke) in [(1, Stroke::new(3.2_f32, right.gamma_multiply(0.55))), (0, Stroke::new(1.5_f32, color))] {
                for voice in 0..voices {
                    let line: Vec<Pos2> = (0..=240).map(|i| {
                        let turns = i as f64 / 120.0;
                        pos2(to_x(turns), to_y(ch::late(delay, depth, voice, ch::wave(ch::phase(turns, voice, voices as f64, side, spread), shape))))
                    }).collect();
                    painter.add(Shape::line(line, stroke));
                }
            }
            // Where the wave is now, and each copy there.
            for turn in [phase, phase + 1.0] {
                painter.line_segment([pos2(to_x(turn), plot.top()), pos2(to_x(turn), plot.bottom())], Stroke::new(1.0_f32, theme::text().gamma_multiply(0.3)));
            }
            for side in 0..2 {
                for voice in 0..voices {
                    let y = to_y(ch::late(delay, depth, voice, ch::wave(ch::phase(phase, voice, voices as f64, side, spread), shape)));
                    painter.circle_filled(pos2(to_x(phase), y), 3.0, if side == 0 { color } else { right });
                }
            }
            let held = handles(&painter, &response, &[Handle::new(ch::DELAY, "Delay", pos2(to_x(0.5), to_y(delay)), theme::text()), Handle::new(ch::DEPTH, "Depth", pos2(to_x(0.25), to_y(ch::late(delay, depth, 0, 1.0))), color)]);
            if let Some((index, pos)) = held.dragged() {
                let ms = (plot.bottom() - pos.y) as f64 / plot.height() as f64 * top;
                // The Depth's is where the first copy swings to: past the Delay, or twice as far from
                // the soonest where the swing sits later for it.
                let real = if index == ch::DELAY { ms.clamp(1.0, 40.0) } else { (ms - delay).min((ms - ch::SOONEST_MS) / 2.0).clamp(0.0, 12.0) };
                set(track, device, index, real as f32);
                session.action_label = Some("Chorus".into());
            }
            painter.text(rect.right_top() + vec2(-8.0, 4.0), Align2::RIGHT_TOP, format!("{delay:.1} ms ± {depth:.1} ms"), FontId::monospace(10.0), theme::text_dim());
            table.heading_with("Voices", |ui| choice(ui, track, device, ch::VOICES, &ch::COUNTS, color));
            table.heading_with("Shape", |ui| {
                choice(ui, track, device, ch::SHAPE, &ch::SHAPES, color);
                let about = match shape {
                    ch::ENSEMBLE => "a slow sine with a fast one on it, as a string machine's",
                    ch::TRIANGLE => "bends the pitch up and down evenly",
                    _ => "eases in and out of each bend",
                };
                widgets::note_cell(ui, about);
            });
        });
    });
    table.title("Tone", "the band the copies sing in; below the Low Cut the sound stays as it was");
    let (painter, response) = table.graph("Tone", 84.0, Sense::drag());
    let rect = response.rect;
    frequency_grid(&painter, rect);
    let (low_cut, high_cut, mix) = (get(track, ch::LOW_CUT), get(track, ch::HIGH_CUT), get(track, ch::MIX) / 100.0);
    // From 0 dB near the top down to -30 at the bottom.
    let to_y = |gain: f64| rect.top() + 8.0 + ((-20.0 * gain.max(1e-4).log10()) / 30.0).clamp(0.0, 1.0) as f32 * (rect.height() - 20.0);
    // How much of the power at `f` the copies get, above the Low Cut; what they bring is taken off
    // the sound itself. Then the High Cut's Butterworth.
    let above = |f: f64| 1.0 - 1.0 / (1.0 + (f / low_cut).powi(8));
    let (loud, dry) = (mix * std::f64::consts::FRAC_PI_2).sin_cos();
    let itself = |f: f64| (1.0 - above(f) * (1.0 - dry * dry)).sqrt();
    let copies = |f: f64| (above(f) / (1.0 + (f / high_cut).powi(4))).sqrt() * loud;
    let along = |gain: &dyn Fn(f64) -> f64| -> Vec<Pos2> {
        (0..=160).map(|i| {
            let x = rect.left() + i as f32 / 160.0 * rect.width();
            pos2(x, to_y(gain(x_hz(rect, x) as f64)))
        }).collect()
    };
    let band = along(&copies);
    for pair in band.windows(2) {
        painter.add(Shape::convex_polygon(vec![pair[0], pair[1], pos2(pair[1].x, rect.bottom() - 12.0), pos2(pair[0].x, rect.bottom() - 12.0)], color.gamma_multiply(0.18), Stroke::NONE));
    }
    painter.add(Shape::line(band, Stroke::new(2.0_f32, color)));
    painter.add(Shape::line(along(&itself), Stroke::new(1.4_f32, theme::text_dim())));
    painter.text(pos2(rect.left() + 6.0, to_y(1.0) + 4.0), Align2::LEFT_TOP, "as it was", FontId::proportional(9.0), theme::text_dim());
    let low = Handle::new(ch::LOW_CUT, "Low Cut", pos2(log_x(rect, low_cut as f32), to_y(itself(low_cut))), theme::text());
    let high = Handle::new(ch::HIGH_CUT, "High Cut", pos2(log_x(rect, high_cut as f32), to_y(copies(high_cut).max(1e-4))), color);
    if let Some((index, pos)) = handles(&painter, &response, &[low, high]).dragged() {
        let (least, most) = if index == ch::LOW_CUT { (20.0, 1000.0) } else { (1000.0, 20000.0) };
        set(track, device, index, x_hz(rect, pos.x).clamp(least, most));
        session.action_label = Some("Chorus".into());
    }
    table.title("Signal", "the dry input and what comes out with the copies");
    scope(table, device, session, SCOPE_H, false, false);
    table.heading_with("Sync", |ui| {
        if choice(ui, track, device, ch::SYNC, &["Off", "On"], color) {
            session.action_label = Some("Chorus".into());
        }
        widgets::note_cell(ui, "the rate as a note value of the tempo");
    });
    let synced = value(track, device, ch::SYNC, session.transport.playhead) >= 0.5;
    let timing: &[(usize, &str)] = if synced { &[(ch::DIVISION, "Division"), (ch::FEEL, "Feel")] } else { &[(ch::RATE, "Rate")] };
    let list: Vec<(usize, &str)> = timing.iter().copied().chain([(ch::DEPTH, "Depth"), (ch::DELAY, "Delay"), (ch::FEEDBACK, "Feedback"), (ch::SPREAD, "Spread"), (ch::LOW_CUT, "Low Cut"), (ch::HIGH_CUT, "High Cut"), (ch::MIX, "Mix")]).collect();
    knobs(table, track, device, session, color, &list);
}

/// The spectrum of what goes into a device, and in `color` of what comes out, with their levels.
pub(super) fn before_after(table: &mut Table<'_>, device: Uid, session: &Session, color: Color32) {
    table.title("Spectrum", "before, and after in colour");
    let (painter, response) = table.graph("Spectrum", PLOT_H * 0.75, Sense::hover());
    let rect = response.rect;
    frequency_grid(&painter, rect);
    spectrum::paint(table.ui(), &painter, rect, device, session, [color; 3], [rect.right(); 2]);
    if let Some(p) = latest(session, device) {
        let db = |v: f32| 20.0 * v.max(1e-5).log10();
        painter.text(rect.right_top() + vec2(-8.0, 6.0), Align2::RIGHT_TOP, format!("in {:.1} dB  out {:.1} dB", db(p.input), db(p.output)), FontId::monospace(10.0), theme::text_dim());
    }
}

/// The effects with an editor of theirs here.
pub const EFFECTS: [&str; 17] = ["EQ", "Compressor", "Multiband", "Limiter", "De-esser", "Gate", "Transient Shaper", "Distortion", "Saturator", "Auto Filter", "Chorus", "Rotary", "Phaser", "Frequency Shifter", "Delay", "Reverb", "Pitch Shifter"];

#[allow(clippy::too_many_arguments)]
pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, name: &str, tempo: f64, media: &mut MediaCache, keys: &[(Sidechain, String)]) {
    table.set_width(WIDTH);
    match name {
        "EQ" => eq(table, track, device, session),
        "Compressor" => compressor(table, track, device, session, keys),
        "Multiband" => multiband(table, track, device, session),
        "Limiter" => limiter(table, track, device, session),
        "De-esser" => de_esser(table, track, device, session, keys),
        "Gate" => gate(table, track, device, session, keys),
        "Transient Shaper" => transient_shaper(table, track, device, session),
        "Delay" => delay(table, track, device, session, tempo),
        "Reverb" => reverb(table, track, device, session, media),
        "Pitch Shifter" => super::pitch_shifter_editor::body(table, track, device, session, tempo),
        "Distortion" => distortion(table, track, device, session),
        "Saturator" => saturator(table, track, device, session),
        "Auto Filter" => super::auto_filter_editor::body(table, track, device, session, keys),
        "Chorus" => chorus(table, track, device, session),
        "Rotary" => super::rotary_editor::body(table, track, device, session),
        "Phaser" => super::phaser_editor::body(table, track, device, session),
        "Frequency Shifter" => super::shifter_editor::body(table, track, device, session, tempo, keys),
        _ => {}
    }
}
