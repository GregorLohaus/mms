//! The Utility's editor: the stereo picture of what comes in and what goes out, with the Pan and the
//! Width to drag in it, and how wide it leaves each frequency over the spectra of what the sides
//! share and what sets them apart.

use eframe::egui::{Align2, FontId, Pos2, Sense, Shape, Stroke, pos2, vec2};

use super::duck_editor::scope;
use super::fx_editor::set;
use super::spectrum::{self, frequency_grid, log_x, x_hz};
use super::synth_editor::{choice, knobs, value};
use super::theme;
use super::widgets::{self, Handle, Table, handles};
use crate::audio::meter::GONIOMETER;
use crate::audio::{stereo, utility};
use crate::model::{Track, Uid, utility as u};
use crate::session::Session;

const WIDTH: f32 = 640.0;
/// The stereo picture's block.
const PICTURE_W: f32 = 260.0;
const LEVELS_H: f32 = 118.0;
const SPREAD_H: f32 = 110.0;
/// How far out in the picture the Pan's and the Width's handles are, its edge at 1.
const PAN_AT: f64 = 0.86;
const WIDTH_AT: f64 = 0.7;
/// How loud the quieter side has to be for the Width to be dragged in the picture. Panned further (past
/// some 54 %) every width is drawn on nearly the same line: at 99 % a step upwards went from 200 % to 0.
const TELLS_WIDTH: f64 = 0.5;

/// Where in the picture the line a sound at `frame` (its level on each side) makes is `out` of the way
/// from its middle to its edge; none for silence.
fn along(frame: [f64; 2], out: f64) -> Option<[f32; 2]> {
    let size = frame[0].hypot(frame[1]);
    // Turned upside down it makes the same line: its upper half is drawn.
    let sign = if frame[0] + frame[1] < -1e-9 { -1.0 } else { 1.0 };
    (size > 1e-6).then(|| frame.map(|x| (x / size * sign * out) as f32))
}

/// The Width, as a factor, that has a sound on the right alone come out `side` across and `mid` up from
/// the middle, with `gains` for the pan; none where the picture can't tell one from another.
fn width_at(side: f64, mid: f64, gains: [f64; 2]) -> Option<f64> {
    let (left, right) = ((mid - side) / gains[0], (mid + side) / gains[1]);
    let width = if left + right > 1e-6 { (right - left) / (right + left) } else { 2.0 };
    tells_width(gains).then_some(width.clamp(0.0, 2.0))
}

fn tells_width(gains: [f64; 2]) -> bool {
    gains.iter().all(|gain| *gain >= TELLS_WIDTH)
}

/// The goniometer, with a line where the middle comes out and one where each side alone does.
fn picture(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, params: &[f32]) {
    table.title("Stereo Picture", "drag for Pan and Width");
    let (painter, graph) = table.graph("Stereo Picture", table.width() + 14.0, Sense::drag());
    let tap = session.taps.get(&device).filter(|_| session.hearing(device));
    let latest = |side: fn(&crate::audio::Tap) -> &std::collections::VecDeque<[f32; 2]>| tap.map(side).into_iter().flat_map(|s| s.iter().rev().take(GONIOMETER));
    let (before, after) = (latest(|t| &t.input), latest(|t| &t.output));
    let field = widgets::stereo_scope(table.ui(), graph.rect.shrink(1.0), before.clone(), after.clone());
    let placed = utility::placed(params);
    let mode = params[u::CHANNELS].round() as usize;
    let gains = stereo::pan(params[u::PAN] as f64 / 100.0);
    for side in placed {
        if let Some(end) = along(side, 1.0) {
            painter.line_segment([field.centre, field.at(end)], Stroke::new(1.0_f32, theme::clip_loop().gamma_multiply(0.7)));
        }
    }
    let Some(middle) = along(gains, 1.0) else { return };
    painter.line_segment([field.centre, field.at(middle)], Stroke::new(1.0_f32, theme::text().gamma_multiply(0.7)));
    let mut held: Vec<Handle<'_, usize>> = along(gains, PAN_AT).map(|at| Handle::new(u::PAN, "Pan", field.at(at), theme::text())).into_iter().collect();
    // Only what keeps both sides has a width: the line of what comes out on the right shows it.
    let right = match mode {
        _ if !tells_width(gains) => None,
        0 => Some(placed[1]),
        u::SWAP => Some(placed[0]),
        _ => None,
    };
    if let Some(at) = right.and_then(|side| along(side, WIDTH_AT)) {
        held.push(Handle::new(u::WIDTH, "Width", field.at(at), theme::clip_loop()));
    }
    if let Some((index, pos)) = handles(&painter, &graph, &held).dragged() {
        // How far across and up from the middle.
        let (side, mid) = ((pos.x - field.centre.x) as f64, (field.centre.y - pos.y) as f64);
        if index == u::PAN {
            let pan = side.atan2(mid.max(0.0)) / std::f64::consts::FRAC_PI_4;
            // Close to the middle it is in the middle.
            set(track, device, u::PAN, if pan.abs() < 0.03 { 0.0 } else { pan.clamp(-1.0, 1.0) as f32 * 100.0 });
        } else if let Some(width) = width_at(side, mid, gains) {
            set(track, device, u::WIDTH, if (width - 1.0).abs() < 0.03 { 100.0 } else { width as f32 * 100.0 });
        }
        session.action_label = Some("Utility".into());
    }
    let alike = |k: Option<f32>| k.map_or("—".to_string(), |k| format!("{k:+.2}"));
    // In figures over the bar's ends: how alike the sides came in and how alike they go out.
    let font = FontId::monospace(10.0);
    painter.text(graph.rect.left_bottom() + vec2(6.0, -14.0), Align2::LEFT_BOTTOM, format!("in {}", alike(widgets::correlation(before))), font.clone(), theme::text_dim());
    painter.text(graph.rect.right_bottom() + vec2(-6.0, -14.0), Align2::RIGHT_BOTTOM, format!("out {}", alike(widgets::correlation(after))), font, theme::text());
}

/// How far apart it leaves each frequency, up from the middle to twice as far as it came: flat but
/// for the lows Mono Below keeps in the middle.
fn spread(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, params: &[f32]) {
    table.title("Width by Frequency", "over what the sides share (dim) and what sets them apart; drag for Mono Below and Width");
    let (painter, graph) = table.graph("Width by Frequency", SPREAD_H, Sense::drag());
    let rect = graph.rect;
    let color = theme::clip_loop();
    let to_y = |width: f32| rect.bottom() - 14.0 - width / 200.0 * (rect.height() - 22.0);
    frequency_grid(&painter, rect);
    for width in [0.0, 100.0, 200.0] {
        painter.line_segment([pos2(rect.left(), to_y(width)), pos2(rect.right(), to_y(width))], Stroke::new(1.0_f32, if width == 100.0 { theme::grid_bar() } else { theme::grid_sub() }));
        painter.text(pos2(rect.right() - 4.0, to_y(width)), if width == 200.0 { Align2::RIGHT_TOP } else { Align2::RIGHT_BOTTOM }, format!("{width:.0}%"), FontId::proportional(9.0), theme::text_dim().gamma_multiply(0.7));
    }
    if let Some(tap) = session.taps.get(&device).filter(|_| session.hearing(device)) {
        // With the Pan taken off again, which would show as width; not where it silences a side.
        let gains = stereo::pan(params[u::PAN] as f64 / 100.0);
        let back = if gains.iter().all(|g| *g > 0.05) { gains.map(|g| 0.5 / g as f32) } else { [0.5; 2] };
        let of = |sign: f32| tap.output.iter().map(|[l, r]| l * back[0] + r * back[1] * sign).collect();
        spectrum::paint_two(table.ui(), &painter, rect, device, [of(1.0), of(-1.0)], session.tap_rate, [theme::accent(); 3], [rect.right(); 2]);
    }
    let mode = params[u::CHANNELS].round() as usize;
    // What only one side, or only the middle, is heard of has no width.
    let width = if matches!(mode, 0 | u::SWAP | u::SIDE) { params[u::WIDTH] } else { 0.0 };
    let below = params[u::MONO_BELOW];
    let on = below > u::ALL_WIDE * 1.01;
    let at = |hz: f32| if on { width * (hz / below).powi(4) / (1.0 + (hz / below).powi(4)) } else { width };
    let curve: Vec<Pos2> = (0..=rect.width() as usize / 2).map(|i| rect.left() + i as f32 * 2.0).map(|x| pos2(x, to_y(at(x_hz(rect, x))))).collect();
    painter.add(Shape::line(curve, Stroke::new(2.0_f32, color)));
    let low = Handle::new(u::MONO_BELOW, "Mono Below", pos2(log_x(rect, below).max(rect.left() + 6.0), to_y(at(below))), theme::text());
    let high = Handle::new(u::WIDTH, "Width", pos2(log_x(rect, 5000.0), to_y(width)), color);
    let list = if matches!(mode, 0 | u::SWAP | u::SIDE) { vec![low, high] } else { vec![low] };
    if let Some((index, pos)) = handles(&painter, &graph, &list).dragged() {
        let real = if index == u::MONO_BELOW { x_hz(rect, pos.x).clamp(u::ALL_WIDE, 500.0) } else { ((to_y(0.0) - pos.y) / (to_y(0.0) - to_y(200.0)) * 200.0).clamp(0.0, 200.0) };
        set(track, device, index, if index == u::WIDTH && (real - 100.0).abs() < 3.0 { 100.0 } else { real });
        session.action_label = Some("Utility".into());
    }
    let text = if on { format!("in the middle below {below:.0} Hz") } else { "mono below: off".to_string() };
    painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, text, FontId::monospace(10.0), theme::text_dim());
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    table.set_width(WIDTH);
    let color = theme::clip_loop();
    let params: Vec<f32> = (0..=u::DC_FILTER).map(|i| value(track, device, i, session.transport.playhead)).collect();
    table.blocks(2, |row| {
        row.block_of(PICTURE_W, |table| picture(table, track, device, session, &params));
        row.block(|table| {
            table.title("Levels", "input and output");
            scope(table, device, session, LEVELS_H, false, false);
            knobs(table, track, device, session, color, &[(u::GAIN, "Gain"), (u::PAN, "Pan"), (u::WIDTH, "Width"), (u::MONO_BELOW, "Mono Below")]);
            table.title("Channels", "what is heard of the two sides");
            table.line(|ui| {
                if choice(ui, track, device, u::CHANNELS, &u::MODES, color) {
                    session.action_label = Some("Utility".into());
                }
            });
            table.heading_with("Invert", |ui| {
                for (index, name) in [(u::INVERT_LEFT, "Left"), (u::INVERT_RIGHT, "Right")] {
                    let on = value(track, device, index, session.transport.playhead) >= 0.5;
                    if widgets::segment_in(ui, on, name, color).on_hover_text("Turns this side upside down").clicked() {
                        set(track, device, index, if on { 0.0 } else { 1.0 });
                        session.action_label = Some("Utility".into());
                    }
                }
                widgets::explain_cell(ui, "turns a side upside down");
            });
            table.heading_with("DC Filter", |ui| {
                if choice(ui, track, device, u::DC_FILTER, &["Off", "On"], color) {
                    session.action_label = Some("Utility".into());
                }
                widgets::explain_cell(ui, "takes off a constant offset");
            });
        });
    });
    spread(table, track, device, session, &params);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_drag_of_the_width_in_the_picture_stays_a_small_step() {
        let params = |pan: f32, width: f32| {
            let mut params = vec![0.0; u::DC_FILTER + 1];
            (params[u::PAN], params[u::WIDTH]) = (pan, width);
            params
        };
        // The picture's radius, in points.
        let radius = 125.0;
        for pan in (-100..=100).map(|pan| pan as f32) {
            let gains = stereo::pan(pan as f64 / 100.0);
            for width in [0.0, 50.0, 100.0, 150.0, 200.0] {
                // Panned all the way over, one side is silent.
                let Some(out) = along(utility::placed(&params(pan, width))[1], WIDTH_AT * radius) else { continue };
                let [left, right] = out.map(|x| x as f64);
                let (side, mid) = ((right - left) / 2f64.sqrt(), (right + left) / 2f64.sqrt());
                let Some(at) = width_at(side, mid, gains) else {
                    assert!(pan.abs() > 50.0, "Pan {pan}: it can't be dragged");
                    continue;
                };
                // The handle is at the width it stands for, and two points off it is near that.
                assert!((at * 100.0 - width as f64).abs() < 0.1, "Pan {pan}, Width {width}: {at:.3}");
                for (across, up) in [(-2.0, 0.0), (2.0, 0.0), (0.0, -2.0), (0.0, 2.0)] {
                    let near = width_at(side + across, mid + up, gains).unwrap();
                    assert!((near - at).abs() < 0.3, "Pan {pan}, Width {width}: two points off it is {near:.2}");
                }
            }
        }
        // Dragged 6 points left and 17 up at Pan 99 %, a Width of 200 % came out at 0: all in mono.
        assert!(width_at(56.0, 78.0, stereo::pan(0.992)).is_none());
    }
}
