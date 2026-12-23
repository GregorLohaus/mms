//! The Rotary's editor, and what the Organ's shares of it: the cabinet from above with its horn and
//! drum turning as they are heard and the microphones to drag round it, and its knobs.

use eframe::egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2, pos2, vec2};

use super::duck_editor::scope;
use super::fx_editor::{SCOPE_H, SIDE_W, WIDTH, set, turning};
use super::synth_editor::{choice, knobs, value};
use super::theme;
use super::widgets::{Handle, Table, handles};
use crate::model::{Track, Uid, rotary as r};
use crate::session::Session;

/// How tall the picture of it is.
pub const PICTURE_H: f32 = 200.0;
/// How far the microphones can stand, in cm, and half their widest spread, in degrees.
const NEAR: f32 = 5.0;
const FAR: f32 = 300.0;
const WIDEST: f32 = 90.0;

/// How far along the way from the cabinet to the picture's foot `cm` is.
fn along(cm: f32) -> f32 {
    ((cm / NEAR).ln() / (FAR / NEAR).ln()).clamp(0.0, 1.0)
}

/// The cabinet from above, the microphones before it at the foot, for the parameters at `base` in a
/// device's list. Dragging a microphone sets how far off they are and how far apart.
pub fn picture(table: &mut Table<'_>, track: &mut Track, device: Uid, base: usize, session: &Session, [horn, drum]: [Color32; 2]) {
    let playhead = session.transport.playhead;
    let get = |track: &Track, i: usize| value(track, device, base + i, playhead);
    let turns = turning(table.ui(), session, device, |p| p.turns);
    let speed = get(track, r::SPEED).round() as usize;
    let rates = r::rates(speed, get(track, r::SLOW) as f64, get(track, r::FAST) as f64);
    let (painter, graph) = table.graph("Speaker", PICTURE_H, Sense::drag());
    let rect = graph.rect;
    let size = rect.height() * 0.44;
    let cabinet = Rect::from_center_size(pos2(rect.center().x, rect.top() + size * 0.5 + 22.0), Vec2::splat(size));
    let centre = cabinet.center();
    painter.rect_filled(cabinet, 4.0, theme::panel());
    painter.rect_stroke(cabinet, 4.0, Stroke::new(1.5_f32, theme::grid_bar()), StrokeKind::Inside);
    // Turned from facing the foot; the drum the other way round.
    let toward = |turn: f32| {
        let (sin, cos) = (std::f32::consts::TAU * turn).sin_cos();
        vec2(sin, cos)
    };
    // The drum, open on one side, under the horn.
    let radius = size * 0.42;
    let at = |k: usize, back: f32| if k == 0 { turns[0] - back } else { -(turns[1] - back) };
    painter.circle_filled(centre, radius, theme::panel_dark());
    painter.circle_stroke(centre, radius, Stroke::new(1.5_f32, drum.gamma_multiply(0.45)));
    let scoop: Vec<Pos2> = (-8..=8).map(|i| centre + toward(at(1, 0.0) + i as f32 / 8.0 * 0.13) * radius).collect();
    painter.add(Shape::line(scoop.clone(), Stroke::new(4.0_f32, drum)));
    painter.add(Shape::convex_polygon(std::iter::once(centre).chain(scoop).collect(), drum.gamma_multiply(0.18), Stroke::NONE));
    // Where the horn's mouth has been over the last thirtieth of a second.
    let reach = radius * 0.86;
    let trail: Vec<Pos2> = (0..=12).map(|i| centre + toward(at(0, rates[0] as f32 / 30.0 * i as f32 / 12.0)) * reach).collect();
    if rates[0] > 0.0 {
        painter.add(Shape::line(trail, Stroke::new(3.0_f32, horn.gamma_multiply(0.3))));
    }
    // The horn sounds from one end; the other is there to balance it.
    let ahead = toward(at(0, 0.0));
    let across = vec2(-ahead.y, ahead.x);
    for (way, color) in [(1.0, horn), (-1.0, horn.gamma_multiply(0.3))] {
        let bell = [(0.12, 0.05), (0.6, 0.09), (0.86, 0.24)].map(|(out, wide)| (centre + ahead * (radius * out * way), across * (radius * wide)));
        painter.add(Shape::convex_polygon(bell.iter().map(|(at, side)| *at + *side).chain(bell.iter().rev().map(|(at, side)| *at - *side)).collect(), color, Stroke::NONE));
    }
    painter.circle_filled(centre, 3.5, theme::text_dim());

    // The microphones, further off the further down, each side of the middle by half their spread.
    let (distance, spread) = (get(track, r::DISTANCE), get(track, r::SPREAD));
    let nearest = size * 0.5 * std::f32::consts::SQRT_2 + 4.0;
    let furthest = rect.bottom() - 16.0 - centre.y;
    let from = |cm: f32, side: f32| {
        let angle = side * spread.to_radians() * 0.5;
        // Round a shape as wide as the picture lets it be.
        let far = nearest + along(cm) * (furthest - nearest);
        centre + vec2(angle.sin() * far * 1.25, angle.cos() * far)
    };
    let mics = [from(distance, -1.0), from(distance, 1.0)];
    for (mic, name) in mics.iter().zip(["L", "R"]) {
        painter.line_segment([*mic, *mic + (centre - *mic).normalized() * 12.0], Stroke::new(2.0_f32, theme::text_dim()));
        painter.text(*mic + vec2(0.0, 13.0), Align2::CENTER_CENTER, name, FontId::proportional(9.5), theme::text_dim());
    }
    let held = handles(&painter, &graph, &[Handle::new(-1.0f32, "the left microphone", mics[0], theme::text()), Handle::new(1.0, "the right microphone", mics[1], theme::text())]);
    if let Some((side, to)) = held.dragged() {
        let off = vec2((to.x - centre.x) / 1.25 * side, to.y - centre.y);
        let angle = off.x.atan2(off.y.max(0.0)).to_degrees().clamp(0.0, WIDEST);
        let far = ((off.length() - nearest) / (furthest - nearest)).clamp(0.0, 1.0);
        set(track, device, base + r::SPREAD, angle * 2.0);
        set(track, device, base + r::DISTANCE, NEAR * (FAR / NEAR).powf(far));
    }
    let say = |k: usize| if rates[k] > 0.0 { format!("{:.2} Hz", rates[k]) } else { "still".to_string() };
    painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, format!("Horn {}", say(0)), FontId::monospace(10.0), horn);
    painter.text(rect.right_top() + vec2(-6.0, 4.0), Align2::RIGHT_TOP, format!("Drum {}", say(1)), FontId::monospace(10.0), drum);
    painter.text(rect.left_bottom() + vec2(6.0, -4.0), Align2::LEFT_BOTTOM, format!("{distance:.0} cm"), FontId::proportional(9.5), theme::text_dim());
    painter.text(rect.right_bottom() + vec2(-6.0, -4.0), Align2::RIGHT_BOTTOM, format!("{spread:.0}° apart"), FontId::proportional(9.5), theme::text_dim());
}

/// The cabinet's knobs, for the parameters at `base` in a device's list, and what else a device has
/// beside them.
pub fn cabinet_knobs(table: &mut Table<'_>, track: &mut Track, device: Uid, base: usize, session: &mut Session, color: Color32, besides: &[(usize, &str)]) {
    let own = [(r::SLOW, "Slow"), (r::FAST, "Fast"), (r::RUN_UP, "Run-up"), (r::BALANCE, "Drum/Horn"), (r::CROSSOVER, "Crossover"), (r::TONE, "Horn Tone"), (r::DISTANCE, "Distance"), (r::SPREAD, "Spread")];
    let all: Vec<(usize, &str)> = own.iter().map(|(i, name)| (base + i, *name)).chain(besides.iter().copied()).collect();
    knobs(table, track, device, session, color, &all);
}

/// The colours of the horn and the drum.
pub fn colors() -> [Color32; 2] {
    [theme::accent(), theme::clip_loop()]
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    table.set_width(WIDTH);
    let color = theme::accent();
    table.blocks(2, |row| {
        row.block_of(SIDE_W, |table| {
            table.title("Speaker", "from above; drag a mic");
            picture(table, track, device, r::BASE, session, colors());
        });
        row.block(|table| {
            table.title("Levels", "input and output");
            scope(table, device, session, SCOPE_H, false, false);
            table.heading_with("Speed", |ui| choice(ui, track, device, r::BASE + r::SPEED, &r::SPEEDS, color));
            table.note("The horn is up to speed in about a second, the drum, heavier, in five; Run-up makes both quicker or slower. The horn bends the pitch of what is above the Crossover, the drum mostly swells what is below it");
        });
    });
    cabinet_knobs(table, track, device, r::BASE, session, color, &[(r::DRIVE, "Drive"), (r::MIX, "Mix"), (r::OUTPUT, "Output")]);
}
