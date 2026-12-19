//! Editors for the built-in audio effects: EQ, Compressor, Multiband, Distortion, Chorus, Delay and Reverb. Each
//! shows what the effect does (a response or transfer curve, copies, echoes, a room) with handles for its main
//! settings, plus a live view of its input and output while the song plays: levels, and for the EQ
//! and Multiband the spectrum before and after.

use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::spectrum::{self, log_x, x_hz};
use super::synth_editor::{knob, value};
use super::widgets::{block, block_in_row, cell_grid, heading_row};
use super::theme;
use crate::audio::dsp::{EqBand, compressor_curve, eq_curve};
use crate::media_cache::MediaCache;
use crate::model::{ParamTarget, Track, Uid, compressor as c, eq, limiter, lookahead, multiband as mb, reverb as r, transient};
use crate::session::{FileDrag, Session};

const WIDTH: f32 = 640.0;
const PLOT_H: f32 = 180.0;
/// The narrow block beside a wider one: the compressor's curve, the distortion's.
const SIDE_W: f32 = 220.0;
const HIT: f32 = 9.0;

fn set(track: &mut Track, device: Uid, index: usize, real: f32) {
    if let Some(p) = track.param_mut(ParamTarget::Device { device, param: index }) {
        p.value = p.normalize(real);
    }
}

fn title(ui: &mut Ui, text: &str, note: &str) {
    heading_row(ui, text, |ui| {
        super::widgets::caption(ui, note);
    });
}

fn knobs(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, list: &[(usize, &str)], color: Color32) {
    cell_grid(ui, list.len(), |ui, k| knob(ui, track, device, list[k].0, list[k].1, color, session));
}

fn live_scope(ui: &mut Ui, device: Uid, session: &Session, width: f32, gain_line: bool) {
    let seen = session.probes_seen.get(&device).copied().unwrap_or(0);
    super::duck_editor::scope(ui, device, session.probes.get(&device), seen, session.hearing(device), vec2(width, 120.0), false, gain_line);
}

/// The most recent probe while playing.
fn latest(session: &Session, device: Uid) -> Option<crate::audio::Probe> {
    session.probes.get(&device).and_then(|h| h.back().copied()).filter(|_| session.hearing(device))
}

/// A draggable handle: returns where the pointer is while it's being dragged.
fn handle(ui: &mut Ui, id: egui::Id, at: Pos2, color: Color32, painter: &egui::Painter) -> Option<Pos2> {
    let response = ui.interact(Rect::from_center_size(at, vec2(HIT * 2.0, HIT * 2.0)), id, Sense::drag());
    let hot = response.hovered() || response.dragged();
    painter.circle_filled(at, if hot { 6.0 } else { 4.5 }, color);
    painter.circle_stroke(at, if hot { 6.0 } else { 4.5 }, Stroke::new(1.0_f32, theme::bg()));
    if hot {
        ui.ctx().set_cursor_icon(if response.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
    }
    response.dragged().then(|| response.interact_pointer_pos()).flatten()
}

fn frequency_grid(painter: &egui::Painter, rect: Rect) {
    for hz in [50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0] {
        let x = log_x(rect, hz);
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0_f32, theme::grid_sub()));
        let label = if hz >= 1000.0 { format!("{}k", hz / 1000.0) } else { format!("{hz}") };
        painter.text(pos2(x + 3.0, rect.bottom() - 3.0), Align2::LEFT_BOTTOM, label, FontId::proportional(9.0), theme::text_dim().gamma_multiply(0.7));
    }
}

/// The colour of an EQ band slot.
fn band_color(i: usize) -> Color32 {
    [theme::accent(), theme::clip_loop(), theme::solo(), theme::violet(), theme::arm(), theme::live(), theme::wave_high(), theme::wave_low()][i % eq::BANDS]
}

/// How far up or down the EQ plot reaches, in dB.
const EQ_RANGE: f32 = 24.0;

fn eq(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    let playhead = session.transport.playhead;
    let params: Vec<f32> = (0..=eq::OUTPUT).map(|i| value(track, device, i, playhead)).collect();
    let bands = EqBand::read(&params);
    let selected_key = ui.id().with(("eq_selected", device));
    let mut selected: Option<usize> = ui.data(|d| d.get_temp::<Option<usize>>(selected_key)).flatten().filter(|i| bands[*i].is_some());
    block(ui, WIDTH, |form| {
        let ui = form.ui();
        title(ui, "EQ", "double-click to add or remove a band, drag it, scroll on it for its width, right-click for its type and slope");
        let (rect, plot) = ui.allocate_exact_size(vec2(ui.available_width(), PLOT_H), Sense::click());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::bg());
        frequency_grid(&painter, rect);
        let db_y = |db: f32| rect.center().y - db / EQ_RANGE * rect.height() * 0.5;
        let y_db = |y: f32| ((rect.center().y - y) / (rect.height() * 0.5) * EQ_RANGE).clamp(-EQ_RANGE, EQ_RANGE);
        for db in [-12.0, 0.0, 12.0] {
            painter.line_segment([pos2(rect.left(), db_y(db)), pos2(rect.right(), db_y(db))], Stroke::new(1.0_f32, if db == 0.0 { theme::grid_bar() } else { theme::grid_sub() }));
        }
        spectrum::paint(ui, &painter, rect, device, session, [theme::accent(); 3], [rect.right(); 2]);
        let xs: Vec<f32> = (0..=rect.width() as usize).map(|i| rect.left() + i as f32).collect();
        let freqs: Vec<f32> = xs.iter().map(|x| x_hz(rect, *x)).collect();
        let line = |values: &[f32]| -> Vec<Pos2> { xs.iter().zip(values).map(|(x, db)| pos2(*x, db_y(db.clamp(-EQ_RANGE * 1.2, EQ_RANGE * 1.2)))).collect() };
        let on: Vec<(usize, EqBand)> = bands.iter().enumerate().filter_map(|(i, b)| b.map(|b| (i, b))).collect();
        for (i, band) in &on {
            let faint = if selected == Some(*i) { 0.8 } else { 0.35 };
            painter.add(Shape::line(line(&band.curve(&freqs, 48000.0)), Stroke::new(1.0_f32, band_color(*i).gamma_multiply(faint))));
        }
        let all: Vec<EqBand> = on.iter().map(|(_, b)| *b).collect();
        painter.add(Shape::line(line(&eq_curve(&all, &freqs, 48000.0)), Stroke::new(2.0_f32, theme::text())));

        let field = |i: usize, f: usize| eq::band(i, f);
        for (i, band) in &on {
            let (i, band) = (*i, *band);
            let color = band_color(i);
            let at = pos2(log_x(rect, band.freq), db_y(if eq::has_gain(band.kind) { band.gain } else { 0.0 }));
            let response = ui.interact(Rect::from_center_size(at, vec2(HIT * 2.0, HIT * 2.0)), ui.id().with(("eq_point", device, i)), Sense::click_and_drag());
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
            let gain = if eq::has_gain(band.kind) { format!(" · {:+.1} dB", band.gain) } else { String::new() };
            let response = response.on_hover_text(format!("{} · {:.0} Hz{gain} · Q {:.2} · {:.0} dB/oct", eq::TYPES[band.kind.min(eq::TYPES.len() - 1)], band.freq, band.q, band.slope));
            response.context_menu(|ui| {
                for (k, name) in eq::TYPES.iter().enumerate() {
                    if crate::ui::widgets::menu_choice(ui, band.kind == k, *name).clicked() {
                        set(track, device, field(i, eq::TYPE), k as f32);
                        session.action_label = Some("EQ Band Type".into());
                        ui.close();
                    }
                }
                ui.separator();
                for (k, name) in eq::SLOPES.iter().enumerate() {
                    if crate::ui::widgets::menu_choice(ui, band.slope == eq::SLOPE_DB[k], format!("{name} an octave")).clicked() {
                        set(track, device, field(i, eq::SLOPE), k as f32);
                        session.action_label = Some("EQ Band Slope".into());
                        ui.close();
                    }
                }
                ui.separator();
                if crate::ui::widgets::menu_item(ui, "Delete Band").clicked() {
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
                heading_row(ui, &format!("Band {}", i + 1), |ui| {
                    if super::synth_editor::choice(ui, track, device, field(i, eq::TYPE), &eq::TYPES, band_color(i)) {
                        session.action_label = Some("EQ Band Type".into());
                    }
                });
                // How steep its sides are: what that means for its type, as the hover says.
                let about = match bands[i].map_or(eq::BELL, |b| b.kind) {
                    eq::LOW_CUT | eq::HIGH_CUT => "How steeply it cuts past its frequency",
                    eq::LOW_SHELF | eq::HIGH_SHELF => "How steep its step is",
                    eq::BAND_PASS => "How steeply each side falls",
                    eq::NOTCH => "How deep and square the notch is",
                    _ => "A bell at 12; steeper or gentler, its band lifted or cut flat across with sides that steep",
                };
                heading_row(ui, "Slope", |ui| {
                    if super::synth_editor::choice(ui, track, device, field(i, eq::SLOPE), &eq::SLOPES, band_color(i)) {
                        session.action_label = Some("EQ Band Slope".into());
                    }
                    super::widgets::caption(ui, "an octave").on_hover_text(about);
                });
                heading_row(ui, "Place", |ui| {
                    if super::synth_editor::choice(ui, track, device, field(i, eq::PLACE), &eq::PLACES, band_color(i)) {
                        session.action_label = Some("EQ Band".into());
                    }
                });
            }
            None => heading_row(ui, "Bands", |ui| {
                super::widgets::caption(ui, "click one to edit it");
            }),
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
        cell_grid(ui, list.len(), |ui, k| knob(ui, track, device, list[k].0, list[k].1, list[k].2, session));
    });
    ui.data_mut(|d| d.insert_temp(selected_key, selected));
}

fn compressor(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    let playhead = session.transport.playhead;
    let color = theme::clip_loop();
    ui.horizontal_top(|ui| {
        block(ui, SIDE_W, |form| {
            let ui = form.ui();
            title(ui, "CURVE", "input to output level");
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ui.available_width()), Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, theme::bg());
            let to_x = |db: f32| rect.left() + (db + 60.0) / 60.0 * rect.width();
            let to_y = |db: f32| rect.bottom() - (db + 60.0) / 60.0 * rect.height();
            for db in [-48.0, -36.0, -24.0, -12.0] {
                painter.line_segment([pos2(to_x(db), rect.top()), pos2(to_x(db), rect.bottom())], Stroke::new(1.0_f32, theme::grid_sub()));
                painter.line_segment([pos2(rect.left(), to_y(db)), pos2(rect.right(), to_y(db))], Stroke::new(1.0_f32, theme::grid_sub()));
            }
            painter.line_segment([rect.left_bottom(), rect.right_top()], Stroke::new(1.0_f32, theme::grid_beat()));
            let (threshold, ratio, makeup, knee_db) = (value(track, device, c::THRESHOLD, playhead), value(track, device, c::RATIO, playhead), value(track, device, c::MAKEUP, playhead), value(track, device, c::KNEE, playhead));
            let curve: Vec<Pos2> = (0..=60).map(|i| -60.0 + i as f32).map(|db| pos2(to_x(db), to_y(compressor_curve(db, threshold, ratio, makeup, knee_db)))).collect();
            painter.add(Shape::line(curve, Stroke::new(2.0_f32, color)));
            let knee = pos2(to_x(threshold), to_y(threshold + makeup));
            if let Some(pos) = handle(ui, ui.id().with(("comp_threshold", device)), knee, color, &painter) {
                set(track, device, c::THRESHOLD, ((pos.x - rect.left()) / rect.width() * 60.0 - 60.0).clamp(-60.0, 0.0));
                session.action_label = Some("Compressor".into());
            }
            let top = pos2(to_x(0.0), to_y(compressor_curve(0.0, threshold, ratio, makeup, knee_db)));
            if let Some(pos) = handle(ui, ui.id().with(("comp_ratio", device)), top, color, &painter) {
                let out = (rect.bottom() - pos.y) / rect.height() * 60.0 - 60.0 - makeup;
                let rise = (out - threshold).max(0.05);
                set(track, device, c::RATIO, (-threshold / rise).clamp(1.0, 20.0));
                session.action_label = Some("Compressor".into());
            }
            if let Some(p) = latest(session, device) {
                let level = (20.0 * p.input.max(1e-5).log10()).clamp(-60.0, 0.0);
                painter.circle_filled(pos2(to_x(level), to_y(compressor_curve(level, threshold, ratio, makeup, knee_db).min(0.0))), 3.5, theme::text());
            }
            painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, format!("{threshold:.1} dB  {ratio:.1}:1"), FontId::monospace(10.0), theme::text_dim());
        });
        block(ui, WIDTH - SIDE_W + 1.0, |form| {
            let ui = form.ui();
            title(ui, "LEVELS", "input, output and gain reduction");
            live_scope(ui, device, session, ui.available_width(), true);
            knobs(ui, track, device, session, &[(c::THRESHOLD, "Threshold"), (c::RATIO, "Ratio"), (c::KNEE, "Knee"), (c::ATTACK, "Attack"), (c::RELEASE, "Release"), (c::MAKEUP, "Makeup"), (c::KEY_CUT, "Key Cut"), (c::MIX, "Mix")], color);
            heading_row(ui, "Detect", |ui| {
                if super::synth_editor::choice(ui, track, device, c::DETECT, &c::DETECTS, color) {
                    session.action_label = Some("Compressor".into());
                }
                ui.add_space(8.0);
                super::widgets::caption(ui, "peaks, or the RMS over 10 ms; a sidechained key is what it listens to, above the Key Cut");
            });
            lookahead_row(ui, track, device, c::LOOKAHEAD, session, color);
        });
    });
}

/// A compressor's lookahead, which makes the device as late.
fn lookahead_row(ui: &mut Ui, track: &mut Track, device: Uid, index: usize, session: &mut Session, color: Color32) {
    heading_row(ui, "Lookahead", |ui| {
        if super::synth_editor::choice(ui, track, device, index, &lookahead::CHOICES, color) {
            session.action_label = Some("Set Lookahead".into());
        }
    });
}

/// The Limiter: its curve (the input raised by the gain, flat at the ceiling) with the knee to drag
/// beside its levels.
fn limiter(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    let playhead = session.transport.playhead;
    let color = theme::clip_loop();
    ui.horizontal_top(|ui| {
        block(ui, SIDE_W, |form| {
            let ui = form.ui();
            title(ui, "CURVE", "drag the knee for gain and ceiling");
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ui.available_width()), Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, theme::bg());
            let to_x = |db: f32| rect.left() + (db + 60.0) / 60.0 * rect.width();
            let to_y = |db: f32| rect.bottom() - (db + 60.0) / 60.0 * rect.height();
            for db in [-48.0, -36.0, -24.0, -12.0] {
                painter.line_segment([pos2(to_x(db), rect.top()), pos2(to_x(db), rect.bottom())], Stroke::new(1.0_f32, theme::grid_sub()));
                painter.line_segment([pos2(rect.left(), to_y(db)), pos2(rect.right(), to_y(db))], Stroke::new(1.0_f32, theme::grid_sub()));
            }
            painter.line_segment([rect.left_bottom(), rect.right_top()], Stroke::new(1.0_f32, theme::grid_beat()));
            let (gain, ceiling) = (value(track, device, limiter::GAIN, playhead), value(track, device, limiter::CEILING, playhead));
            let out = |db: f32| (db + gain).min(ceiling);
            let curve: Vec<Pos2> = (0..=60).map(|i| -60.0 + i as f32).map(|db| pos2(to_x(db), to_y(out(db)))).collect();
            painter.add(Shape::line(curve, Stroke::new(2.0_f32, color)));
            painter.line_segment([pos2(rect.left(), to_y(ceiling)), pos2(rect.right(), to_y(ceiling))], Stroke::new(1.0_f32, color.gamma_multiply(0.4)));
            let knee = pos2(to_x(ceiling - gain), to_y(ceiling));
            if let Some(pos) = handle(ui, ui.id().with(("limiter_knee", device)), knee, color, &painter) {
                let ceiling = ((rect.bottom() - pos.y) / rect.height() * 60.0 - 60.0).clamp(-24.0, 0.0);
                let knee = (pos.x - rect.left()) / rect.width() * 60.0 - 60.0;
                set(track, device, limiter::CEILING, ceiling);
                set(track, device, limiter::GAIN, (ceiling - knee).clamp(0.0, 24.0));
                session.action_label = Some("Limiter".into());
            }
            // The level coming in, before the gain, where the curve takes it.
            if let Some(p) = latest(session, device) {
                let level = (20.0 * p.input.max(1e-5).log10() - gain).clamp(-60.0, 0.0);
                painter.circle_filled(pos2(to_x(level), to_y(out(level))), 3.5, theme::text());
            }
            painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, format!("+{gain:.1} dB  ceiling {ceiling:.1} dB"), FontId::monospace(10.0), theme::text_dim());
        });
        block(ui, WIDTH - SIDE_W + 1.0, |form| {
            let ui = form.ui();
            title(ui, "LEVELS", "input, output and gain reduction");
            live_scope(ui, device, session, ui.available_width(), true);
            knobs(ui, track, device, session, &[(limiter::GAIN, "Gain"), (limiter::CEILING, "Ceiling"), (limiter::RELEASE, "Release"), (limiter::LINK, "Link")], color);
            lookahead_row(ui, track, device, limiter::LOOKAHEAD, session, color);
        });
    });
}

/// The Transient Shaper: a hit as it comes in (dim) and as it goes out, beside its levels.
fn transient_shaper(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    let playhead = session.transport.playhead;
    let color = theme::clip_loop();
    ui.horizontal_top(|ui| {
        block(ui, SIDE_W, |form| {
            let ui = form.ui();
            title(ui, "HIT", "as it comes in and goes out");
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ui.available_width()), Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, theme::bg());
            let params: Vec<f32> = (0..=transient::OUTPUT).map(|i| value(track, device, i, playhead)).collect();
            let (before, after) = crate::audio::dsp::transient_preview(&params, 0.4, rect.width() as usize);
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
            painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, format!("attack {:+.0}%  sustain {:+.0}%", params[transient::ATTACK], params[transient::SUSTAIN]), FontId::monospace(10.0), theme::text_dim());
        });
        block(ui, WIDTH - SIDE_W + 1.0, |form| {
            let ui = form.ui();
            title(ui, "LEVELS", "input, output and gain");
            live_scope(ui, device, session, ui.available_width(), true);
            knobs(ui, track, device, session, &[(transient::ATTACK, "Attack"), (transient::SUSTAIN, "Sustain"), (transient::OUTPUT, "Output"), (transient::MIX, "Mix")], color);
        });
    });
}

fn multiband(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    let playhead = session.transport.playhead;
    let colors = [theme::wave_low(), theme::wave_mid(), theme::wave_high()];
    block(ui, WIDTH, |form| {
        let ui = form.ui();
        title(ui, "BANDS", "drag the crossovers; each band compresses on its own");
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), PLOT_H * 0.75), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::bg());
        let cross = [value(track, device, mb::LOW_CROSS, playhead), value(track, device, mb::HIGH_CROSS, playhead)];
        let edges = [rect.left(), log_x(rect, cross[0]), log_x(rect, cross[1]), rect.right()];
        let band = |b: usize| Rect::from_x_y_ranges(edges[b]..=edges[b + 1], rect.y_range());
        for (b, color) in colors.iter().enumerate() {
            painter.rect_filled(band(b), 0.0, color.gamma_multiply(0.12));
        }
        frequency_grid(&painter, rect);
        spectrum::paint(ui, &painter, rect, device, session, colors, [edges[1], edges[2]]);
        let reduction = latest(session, device).map(|p| p.bands);
        for b in 0..3 {
            let band = band(b);
            if let Some(r) = reduction {
                let db = -20.0 * r[b].max(1e-4).log10();
                let bar = Rect::from_x_y_ranges(band.x_range(), rect.top()..=rect.top() + (db / 24.0).clamp(0.0, 1.0) * rect.height());
                painter.rect_filled(bar, 0.0, colors[b].gamma_multiply(0.55));
            }
            painter.text(pos2(band.center().x, rect.bottom() - 14.0), Align2::CENTER_CENTER, mb::BANDS[b], FontId::proportional(10.0), colors[b]);
        }
        for (k, (field, limits)) in [(mb::LOW_CROSS, (40.0, 1000.0)), (mb::HIGH_CROSS, (500.0, 12000.0))].into_iter().enumerate() {
            let x = edges[k + 1];
            painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.5_f32, theme::text()));
            if let Some(pos) = handle(ui, ui.id().with(("mb_cross", device, k)), pos2(x, rect.center().y - 6.0), theme::text(), &painter) {
                set(track, device, field, x_hz(rect, pos.x).clamp(limits.0, limits.1));
                session.action_label = Some("Crossover".into());
            }
            painter.text(pos2(x + 4.0, rect.top() + 4.0), Align2::LEFT_TOP, format!("{:.0} Hz", cross[k]), FontId::monospace(9.5), theme::text_dim());
        }
    });
    ui.horizontal_top(|ui| {
        for (b, color) in colors.into_iter().enumerate() {
            block(ui, (WIDTH + 2.0) / 3.0, |form| {
                let ui = form.ui();
                heading_row(ui, mb::BANDS[b], |_| {});
                knobs(ui, track, device, session, &[(mb::band(b, mb::THRESHOLD), "Threshold"), (mb::band(b, mb::RATIO), "Ratio"), (mb::band(b, mb::GAIN), "Gain")], color);
            });
        }
    });
    block(ui, WIDTH, |form| {
        let ui = form.ui();
        knobs(ui, track, device, session, &[(mb::ATTACK, "Attack"), (mb::RELEASE, "Release"), (mb::KNEE, "Knee"), (mb::MIX, "Mix"), (mb::OUTPUT, "Output")], theme::text_dim());
        lookahead_row(ui, track, device, mb::LOOKAHEAD, session, theme::text_dim());
    });
}

fn delay(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, tempo: f64) {
    use crate::model::delay as d;
    let playhead = session.transport.playhead;
    let color = theme::solo();
    let right = theme::accent();
    let label = |track: &Track, i: usize| track.param(ParamTarget::Device { device, param: i }).map_or(String::new(), |p| p.format(p.value));
    block(ui, WIDTH, |form| {
        let ui = form.ui();
        title(ui, "ECHOES", "drag the first echo for the time, the second for the feedback");
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 120.0), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::bg());
        let values: Vec<f32> = (0..=d::WIDTH).map(|i| value(track, device, i, playhead)).collect();
        let time = d::seconds(&values, tempo) * 1000.0;
        let (feedback, mix) = (values[d::FEEDBACK] / 100.0, values[d::MIX] / 100.0);
        let synced = values[d::SYNC] >= 0.5;
        let ping_pong = values[d::MODE].round() as usize == d::PING_PONG;
        // The scale holds still while an echo is dragged: it follows the time, which the drag changes.
        let (time_id, feedback_id) = (ui.id().with(("delay_time", device)), ui.id().with(("delay_feedback", device)));
        let span_key = ui.id().with(("delay_span", device));
        let natural = (time * 8.0).clamp(500.0, 8000.0).max(time * 2.2);
        let dragging = ui.ctx().is_being_dragged(time_id) || ui.ctx().is_being_dragged(feedback_id);
        let span = if dragging { ui.data(|d| d.get_temp::<f32>(span_key)).unwrap_or(natural) } else { natural };
        ui.data_mut(|d| d.insert_temp(span_key, span));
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
        let mut level = mix;
        let mut k = 1;
        while to_x(time * k as f32) < rect.right() && level > 0.005 && k < 64 {
            let x = to_x(time * k as f32);
            // Ping-pong echoes start on the left and take turns.
            let (shade, side) = match (ping_pong, k % 2 == 1) {
                (false, _) => (color, None),
                (true, true) => (color, Some("L")),
                (true, false) => (right, Some("R")),
            };
            painter.line_segment([pos2(x, to_y(0.0)), pos2(x, to_y(level))], Stroke::new(4.0_f32, shade.gamma_multiply(0.4 + 0.6 * level / mix.max(1e-3))));
            if let Some(side) = side {
                // Clear of the handles on the first two.
                let above = if k <= 2 { 9.0 } else { 3.0 };
                painter.text(pos2(x, to_y(level) - above), Align2::CENTER_BOTTOM, side, FontId::proportional(9.0), shade);
            }
            level *= feedback;
            k += 1;
        }
        if let Some(pos) = handle(ui, time_id, pos2(to_x(time), to_y(mix)), color, &painter) {
            let ms = ((pos.x - rect.left() - 12.0) / (rect.width() - 24.0) * span).max(1.0);
            if synced {
                // The note value nearest where it is dropped, straight, dotted or triplet.
                let values = track.param(ParamTarget::Device { device, param: d::DIVISION }).map_or(1, |p| p.labels.len());
                let beats = crate::model::seconds_to_beats(ms as f64 / 1000.0, tempo);
                let nearest = (0..values)
                    .flat_map(|i| (0..3).map(move |f| (i, f)))
                    .min_by(|a, b| {
                        let off = |(i, f): (usize, usize)| (crate::model::note_value(i as f32, f as f32) / beats).ln().abs();
                        off(*a).total_cmp(&off(*b))
                    });
                if let Some((i, f)) = nearest {
                    set(track, device, d::DIVISION, i as f32);
                    set(track, device, d::FEEL, f as f32);
                }
            } else {
                set(track, device, d::TIME, ms.clamp(1.0, 2000.0));
            }
            session.action_label = Some("Delay".into());
        }
        if mix > 0.0
            && let Some(pos) = handle(ui, feedback_id, pos2(to_x(time * 2.0), to_y(mix * feedback)), right, &painter)
        {
            let level = (rect.bottom() - 16.0 - pos.y) / (rect.height() - 28.0);
            set(track, device, d::FEEDBACK, (level / mix * 100.0).clamp(0.0, 100.0));
            session.action_label = Some("Delay".into());
        }
        let length = if synced {
            let feel = label(track, d::FEEL);
            let feel = if feel == "Straight" { String::new() } else { format!(" {}", feel.to_lowercase()) };
            format!("{}{feel} · {time:.0} ms", label(track, d::DIVISION))
        } else {
            format!("{time:.0} ms")
        };
        painter.text(rect.right_top() + vec2(-8.0, 6.0), Align2::RIGHT_TOP, format!("{length} · {:.0}% feedback", feedback * 100.0), FontId::monospace(10.0), theme::text_dim());
        title(ui, "SIGNAL", "the dry input and what comes out with the echoes");
        live_scope(ui, device, session, ui.available_width(), false);
        heading_row(ui, "Sync", |ui| {
            super::synth_editor::choice(ui, track, device, d::SYNC, &["Off", "On"], color);
        });
        heading_row(ui, "Mode", |ui| {
            super::synth_editor::choice(ui, track, device, d::MODE, &d::MODES, color);
            ui.add_space(8.0);
            super::widgets::caption(ui, if ping_pong { "echoes bounce left and right" } else { "each side echoes itself" });
        });
        let timing: &[(usize, &str)] = if synced { &[(d::DIVISION, "Division"), (d::FEEL, "Feel")] } else { &[(d::TIME, "Time")] };
        let list: Vec<(usize, &str)> = timing.iter().copied().chain([(d::FEEDBACK, "Feedback"), (d::MIX, "Mix"), (d::WIDTH, "Width"), (d::OFFSET, "Offset"), (d::LOW_CUT, "Low Cut"), (d::HIGH_CUT, "High Cut"), (d::SATURATION, "Saturation"), (d::MOD_DEPTH, "Mod Depth"), (d::MOD_RATE, "Mod Rate"), (d::DUCK, "Duck")]).collect();
        knobs(ui, track, device, session, &list, color);
    });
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

/// Gives the reverb an impulse response to convolve with.
fn load_impulse(track: &mut Track, device: Uid, path: std::path::PathBuf) {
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

fn reverb(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, media: &mut MediaCache) {
    let playhead = session.transport.playhead;
    let color = theme::violet();
    let (size, decay, damping) = (value(track, device, r::SIZE, playhead), value(track, device, r::DECAY, playhead), value(track, device, r::DAMPING, playhead));
    let mode = value(track, device, r::MODE, playhead).round() as usize;
    let response = block(ui, WIDTH, |form| {
        form.heading_with("Reverb", |ui| {
            super::synth_editor::choice(ui, track, device, r::MODE, &r::MODES, color);
        });
        let ui = form.ui();
        if mode == r::CONVOLUTION {
            title(ui, "IMPULSE RESPONSE", "a space as recorded, played for every sound that goes in");
            let sample = track.devices.iter().find(|d| d.id == device).and_then(|d| d.samples.first().cloned().flatten());
            let buffer = sample.as_ref().and_then(|m| m.path.as_deref()).and_then(|p| media.audio(p));
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 120.0), Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, theme::bg());
            if !super::synth_editor::waveform(&painter, rect.shrink(4.0), buffer.as_deref(), color) {
                super::widgets::placeholder(&painter, rect, "Load an impulse response, or drop an audio file here");
            } else if let Some(b) = &buffer {
                // How much of it plays.
                let length = value(track, device, r::LENGTH, playhead) / 100.0;
                let at = rect.left() + 4.0 + (rect.width() - 8.0) * length;
                painter.rect_filled(Rect::from_min_max(pos2(at, rect.top()), rect.right_bottom()), 0.0, theme::bg().gamma_multiply(0.6));
                painter.line_segment([pos2(at, rect.top()), pos2(at, rect.bottom())], Stroke::new(1.0_f32, color));
                painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, format!("{:.2} s", b.len() as f32 / b.rate as f32), FontId::proportional(10.0), theme::text_dim());
            }
            ui.horizontal(|ui| {
                if super::widgets::segment(ui, false, "Load…").clicked()
                    && let Some(path) = rfd::FileDialog::new().add_filter("Audio", &["wav", "flac", "mp3", "ogg", "aif", "aiff", "m4a"]).set_title("Load impulse response").pick_file()
                {
                    load_impulse(track, device, path);
                    session.action_label = Some("Load Impulse Response".into());
                }
                let name = sample.as_ref().and_then(|m| m.path.as_deref()).and_then(|p| p.file_name()).map_or("No impulse response".to_string(), |n| n.to_string_lossy().into_owned());
                ui.add_space(8.0);
                super::widgets::caption(ui, name);
            });
            knobs(ui, track, device, session, &[(r::LENGTH, "Length")], color);
        } else {
            title(ui, "ROOM", "size, how long it rings and how much the walls soak up the highs");
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 200.0), Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, theme::bg());
            let pulse = latest(session, device).map_or(0.0, |p| p.input.clamp(0.0, 1.0).sqrt());
            if session.hearing(device) {
                ui.ctx().request_repaint();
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
            knobs(ui, track, device, session, &[(r::SIZE, "Size"), (r::DECAY, "Decay"), (r::DAMPING, "Damping"), (r::DIFFUSION, "Diffusion"), (r::EARLY, "Early"), (r::MODULATION, "Modulation")], color);
            heading_row(ui, "Freeze", |ui| {
                if super::synth_editor::choice(ui, track, device, r::FREEZE, &["Off", "On"], color) {
                    session.action_label = Some("Freeze".into());
                }
                ui.add_space(8.0);
                super::widgets::caption(ui, "holds the hall as it is, nothing more going in");
            });
        }
        title(ui, "SPACE", "how long before it, what of it is heard, how wide, and how much");
        knobs(ui, track, device, session, &[(r::PRE_DELAY, "Pre-delay"), (r::LOW_CUT, "Low Cut"), (r::HIGH_CUT, "High Cut"), (r::WIDTH, "Width"), (r::MIX, "Mix")], color);
        title(ui, "SIGNAL", "dry input and the reverb that comes out");
        live_scope(ui, device, session, ui.available_width(), false);
    });
    if response.dnd_hover_payload::<FileDrag>().is_some() {
        ui.painter().rect_stroke(response.rect, 0.0, Stroke::new(2.0_f32, color), egui::StrokeKind::Inside);
    }
    if let Some(file) = response.dnd_release_payload::<FileDrag>() {
        load_impulse(track, device, file.0.clone());
        session.action_label = Some("Load Impulse Response".into());
    }
}

fn distortion(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    use crate::audio::distortion::{crush_steps, shape};
    use crate::model::distortion as d;
    let playhead = session.transport.playhead;
    let color = theme::arm();
    ui.horizontal_top(|ui| {
        block(ui, SIDE_W, |form| {
            let ui = form.ui();
            title(ui, "SHAPE", "input to output, driven");
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ui.available_width()), Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, theme::bg());
            let plot = rect.shrink(6.0);
            painter.line_segment([pos2(plot.center().x, plot.top()), pos2(plot.center().x, plot.bottom())], Stroke::new(1.0_f32, theme::grid_sub()));
            painter.line_segment([pos2(plot.left(), plot.center().y), pos2(plot.right(), plot.center().y)], Stroke::new(1.0_f32, theme::grid_sub()));
            painter.line_segment([plot.left_bottom(), plot.right_top()], Stroke::new(1.0_f32, theme::grid_beat()));
            let mode = value(track, device, d::MODE, playhead).round() as usize;
            let drive_db = value(track, device, d::DRIVE, playhead);
            let (drive, bias, mix) = (10f32.powf(drive_db / 20.0), value(track, device, d::BIAS, playhead) / 100.0, value(track, device, d::MIX, playhead) / 100.0);
            let steps = crush_steps(drive_db as f64);
            let to = |x: f32, y: f32| pos2(plot.center().x + x * plot.width() * 0.5, plot.center().y - (y * 0.5 * plot.height()).clamp(-plot.height(), plot.height()));
            let curve: Vec<Pos2> = (0..=200).map(|i| -1.0 + i as f32 / 100.0).map(|x| to(x, x + (shape((x * drive) as f64, mode, bias as f64, steps) as f32 - x) * mix)).collect();
            painter.add(Shape::line(curve, Stroke::new(2.0_f32, color)));
            if let Some(p) = latest(session, device) {
                let level = p.input.min(1.0);
                painter.line_segment([to(-level, -1.0), to(-level, 1.0)], Stroke::new(1.0_f32, theme::text().gamma_multiply(0.4)));
                painter.line_segment([to(level, -1.0), to(level, 1.0)], Stroke::new(1.0_f32, theme::text().gamma_multiply(0.4)));
            }
            painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, format!("{} +{drive_db:.0} dB", d::MODES[mode.min(d::MODES.len() - 1)]), FontId::monospace(10.0), theme::text_dim());
        });
        block(ui, WIDTH - SIDE_W + 1.0, |form| {
            let ui = form.ui();
            title(ui, "LEVELS", "input and output");
            live_scope(ui, device, session, ui.available_width(), false);
            heading_row(ui, "Mode", |ui| {
                super::synth_editor::choice(ui, track, device, d::MODE, &d::MODES, color);
            });
            knobs(ui, track, device, session, &[(d::DRIVE, "Drive"), (d::BIAS, "Bias"), (d::TONE, "Tone"), (d::LOW_CUT, "Low Cut"), (d::CLEAN_LOWS, "Clean Lows"), (d::MIX, "Mix"), (d::OUTPUT, "Output")], color);
        });
    });
}

/// Where the Chorus's wave is as it plays, held where it was while it doesn't.
fn chorus_phase(ui: &Ui, session: &Session, device: Uid) -> f64 {
    let id = egui::Id::new(("chorus_phase", device));
    match latest(session, device) {
        Some(p) => {
            ui.ctx().request_repaint();
            ui.data_mut(|d| d.insert_temp(id, p.phase as f64));
            p.phase as f64
        }
        None => ui.data(|d| d.get_temp::<f64>(id)).unwrap_or(0.0),
    }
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
fn chorus(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    use crate::model::chorus as ch;
    let playhead = session.transport.playhead;
    let (color, right) = (theme::accent(), theme::violet());
    let get = |track: &Track, i: usize| value(track, device, i, playhead) as f64;
    let voices = (get(track, ch::VOICES).round() as usize + 1).clamp(1, ch::MOST);
    let shape = get(track, ch::SHAPE).round() as usize;
    let (rate, depth, delay, spread) = (get(track, ch::RATE), get(track, ch::DEPTH), get(track, ch::DELAY), get(track, ch::SPREAD) / 100.0);
    let phase = chorus_phase(ui, session, device);
    let row = egui::Id::new(("chorus_row", device));
    ui.horizontal_top(|ui| {
        block_in_row(ui, SIDE_W, row, |form| {
            let ui = form.ui();
            title(ui, "MOTION", "further out is later");
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ui.available_width()), Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, theme::bg());
            chorus_loop(&painter, rect, shape, depth, voices, spread, phase, [color, right]);
            painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, format!("{} · {rate:.2} Hz", ch::SHAPES[shape.min(1)]), FontId::monospace(10.0), theme::text_dim());
        });
        block_in_row(ui, WIDTH - SIDE_W + 1.0, row, |form| {
            let ui = form.ui();
            title(ui, "COPIES", "how late each is over two turns; drag for the Delay and Depth");
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 156.0), Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, theme::bg());
            let plot = Rect::from_min_max(rect.min + vec2(34.0, 18.0), rect.max - vec2(10.0, 16.0));
            // The scale holds still while a handle is dragged: it follows the delays, which the drag changes.
            let (delay_id, depth_id, top_key) = (ui.id().with(("chorus_delay", device)), ui.id().with(("chorus_depth", device)), ui.id().with(("chorus_top", device)));
            let natural = ((delay + depth) * 1.4).clamp(6.0, ch::LATEST_MS);
            let dragging = ui.ctx().is_being_dragged(delay_id) || ui.ctx().is_being_dragged(depth_id);
            let top = if dragging { ui.data(|d| d.get_temp::<f64>(top_key)).unwrap_or(natural) } else { natural };
            ui.data_mut(|d| d.insert_temp(top_key, top));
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
            let (high, low) = (to_y(ch::late(delay, depth, 1.0)), to_y(ch::late(delay, depth, -1.0)));
            painter.rect_filled(Rect::from_x_y_ranges(plot.x_range(), high..=low), 0.0, color.gamma_multiply(0.08));
            painter.add(Shape::dashed_line(&[pos2(plot.left(), to_y(delay)), pos2(plot.right(), to_y(delay))], Stroke::new(1.0_f32, theme::text_dim()), 4.0, 3.0));
            // The right's under the left's, wider, so where they are the same both show.
            for (side, stroke) in [(1, Stroke::new(3.2_f32, right.gamma_multiply(0.55))), (0, Stroke::new(1.5_f32, color))] {
                for voice in 0..voices {
                    let line: Vec<Pos2> = (0..=240).map(|i| {
                        let turns = i as f64 / 120.0;
                        pos2(to_x(turns), to_y(ch::late(delay, depth, ch::wave(ch::phase(turns, voice, voices as f64, side, spread), shape))))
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
                    let y = to_y(ch::late(delay, depth, ch::wave(ch::phase(phase, voice, voices as f64, side, spread), shape)));
                    painter.circle_filled(pos2(to_x(phase), y), 3.0, if side == 0 { color } else { right });
                }
            }
            if let Some(pos) = handle(ui, delay_id, pos2(to_x(0.5), to_y(delay)), theme::text(), &painter) {
                let ms = (plot.bottom() - pos.y) as f64 / plot.height() as f64 * top;
                set(track, device, ch::DELAY, ms.clamp(1.0, 40.0) as f32);
                session.action_label = Some("Chorus".into());
            }
            if let Some(pos) = handle(ui, depth_id, pos2(to_x(0.25), high), color, &painter) {
                let ms = (plot.bottom() - pos.y) as f64 / plot.height() as f64 * top;
                set(track, device, ch::DEPTH, (ms - delay).clamp(0.0, 12.0) as f32);
                session.action_label = Some("Chorus".into());
            }
            painter.text(rect.right_top() + vec2(-8.0, 4.0), Align2::RIGHT_TOP, format!("{delay:.1} ms ± {depth:.1} ms"), FontId::monospace(10.0), theme::text_dim());
            heading_row(ui, "Voices", |ui| {
                super::synth_editor::choice(ui, track, device, ch::VOICES, &ch::COUNTS, color);
            });
            heading_row(ui, "Shape", |ui| {
                super::synth_editor::choice(ui, track, device, ch::SHAPE, &ch::SHAPES, color);
                ui.add_space(8.0);
                let about = if shape == ch::TRIANGLE { "bends the pitch up and down evenly" } else { "eases in and out of each bend" };
                super::widgets::caption(ui, about);
            });
        });
    });
    block(ui, WIDTH, |form| {
        let ui = form.ui();
        title(ui, "TONE", "the band the copies sing in; below the Low Cut the sound stays as it was");
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 84.0), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::bg());
        frequency_grid(&painter, rect);
        let (low_cut, high_cut, mix) = (get(track, ch::LOW_CUT), get(track, ch::HIGH_CUT), get(track, ch::MIX) / 100.0);
        // From 0 dB near the top down to -30 at the bottom.
        let to_y = |gain: f64| rect.top() + 8.0 + ((-20.0 * gain.max(1e-4).log10()) / 30.0).clamp(0.0, 1.0) as f32 * (rect.height() - 20.0);
        // The crossover's halves (Linkwitz-Riley, fourth order), the High Cut's Butterworth.
        let below = |f: f64| 1.0 / (1.0 + (f / low_cut).powi(4));
        let copies = |f: f64| (1.0 - below(f)) / (1.0 + (f / high_cut).powi(4)).sqrt() * (mix * std::f64::consts::FRAC_PI_2).sin();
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
        painter.add(Shape::line(along(&below), Stroke::new(1.4_f32, theme::text_dim())));
        painter.text(pos2(rect.left() + 6.0, to_y(1.0) + 4.0), Align2::LEFT_TOP, "as it was", FontId::proportional(9.0), theme::text_dim());
        let (low_id, high_id) = (ui.id().with(("chorus_low", device)), ui.id().with(("chorus_high", device)));
        if let Some(pos) = handle(ui, low_id, pos2(log_x(rect, low_cut as f32), to_y(below(low_cut))), theme::text(), &painter) {
            set(track, device, ch::LOW_CUT, x_hz(rect, pos.x).clamp(20.0, 1000.0));
            session.action_label = Some("Chorus".into());
        }
        if let Some(pos) = handle(ui, high_id, pos2(log_x(rect, high_cut as f32), to_y(copies(high_cut).max(1e-4))), color, &painter) {
            set(track, device, ch::HIGH_CUT, x_hz(rect, pos.x).clamp(1000.0, 20000.0));
            session.action_label = Some("Chorus".into());
        }
        title(ui, "SIGNAL", "the dry input and what comes out with the copies");
        live_scope(ui, device, session, ui.available_width(), false);
        heading_row(ui, "Sync", |ui| {
            if super::synth_editor::choice(ui, track, device, ch::SYNC, &["Off", "On"], color) {
                session.action_label = Some("Chorus".into());
            }
            ui.add_space(8.0);
            super::widgets::caption(ui, "the rate as a note value of the tempo");
        });
        let synced = value(track, device, ch::SYNC, session.transport.playhead) >= 0.5;
        let timing: &[(usize, &str)] = if synced { &[(ch::DIVISION, "Division"), (ch::FEEL, "Feel")] } else { &[(ch::RATE, "Rate")] };
        let list: Vec<(usize, &str)> = timing.iter().copied().chain([(ch::DEPTH, "Depth"), (ch::DELAY, "Delay"), (ch::FEEDBACK, "Feedback"), (ch::SPREAD, "Spread"), (ch::LOW_CUT, "Low Cut"), (ch::HIGH_CUT, "High Cut"), (ch::MIX, "Mix")]).collect();
        knobs(ui, track, device, session, &list, color);
    });
}

/// The effects with an editor of theirs here.
pub const EFFECTS: [&str; 9] = ["EQ", "Compressor", "Multiband", "Limiter", "Transient Shaper", "Distortion", "Chorus", "Delay", "Reverb"];

pub fn body(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, name: &str, tempo: f64, media: &mut MediaCache) {
    match name {
        "EQ" => eq(ui, track, device, session),
        "Compressor" => compressor(ui, track, device, session),
        "Multiband" => multiband(ui, track, device, session),
        "Limiter" => limiter(ui, track, device, session),
        "Transient Shaper" => transient_shaper(ui, track, device, session),
        "Delay" => delay(ui, track, device, session, tempo),
        "Reverb" => reverb(ui, track, device, session, media),
        "Distortion" => distortion(ui, track, device, session),
        "Chorus" => chorus(ui, track, device, session),
        _ => {}
    }
}
