//! The Velocity's editor: how hard each note comes in and goes out, on the curve between them and
//! across the keys, the notes that lately played on both.

use eframe::egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};

use super::fx_editor::set;
use super::synth_editor::{choice, knobs, value};
use super::theme;
use super::transfer::Transfer;
use super::widgets::{self, Handle, Table, handles};
use crate::audio::dsp::NoteOn;
use crate::audio::note_fx::Flow;
use crate::audio::velocity::{COMPAND_AT, DRIVE_AT, Settings};
use crate::model::{Track, Uid, pattern::note_name, velocity as v};
use crate::session::Session;

const CURVE_W: f32 = 300.0;
const KEYS_H: f32 = 112.0;
/// How long a note's dot takes to fade, in beats.
const FADE: f64 = 4.0;
/// How many octaves from the centre key the tilt's handle is.
const TILT_AT: f32 = 2.0;
/// How strong the colour is where notes may fall by chance.
const CHANCE: f32 = 0.18;

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    let playhead = session.transport.playhead;
    let color = theme::accent();
    let params: Vec<f32> = (0..=v::AMOUNT).map(|i| value(track, device, i, playhead)).collect();
    let settings = Settings::read(&params);
    let notes: Vec<Shown> = session.flows.get(&device).filter(|f| f.live()).map_or(Vec::new(), shown);
    let fixed = params[v::MODE].round() as usize == v::FIXED;
    let mut dragged = None;
    table.blocks(2, |row| {
        row.block_of(CURVE_W, |table| {
            table.title("Curve", "how hard it comes in, across, and goes out, up");
            dragged = curve(table, &params, &settings, &notes, color);
        });
        row.block(|table| {
            table.title("Keys", "how hard a note goes out across the keyboard, a middling one on the line");
            dragged = dragged.or(keys(table, &params, &settings, &notes, color));
            table.row("Mode", |ui| {
                choice(ui, track, device, v::MODE, &v::MODES, color);
                widgets::note_cell(ui, if fixed { "every note at the one velocity" } else { "by how hard each comes in" });
            });
            table.row("Outside", |ui| {
                choice(ui, track, device, v::OUTSIDE, &v::OUTSIDES, color);
                widgets::note_cell(ui, if params[v::OUTSIDE].round() as usize == v::DROP { "notes out of the input range don't play" } else { "notes out of the input range play as at its ends" });
            });
            let mut list = vec![(v::IN_LOW, "In Low"), (v::IN_HIGH, "In High")];
            list.extend_from_slice(if fixed { &[(v::VELOCITY, "Velocity")] } else { &[(v::OUT_LOW, "Out Low"), (v::OUT_HIGH, "Out High"), (v::DRIVE, "Drive"), (v::COMPAND, "Compand")] });
            list.extend_from_slice(&[(v::RANDOM, "Random"), (v::KEY_TILT, "Key Tilt"), (v::KEY_CENTER, "Key Center"), (v::AMOUNT, "Amount")]);
            knobs(table, track, device, session, color, &list);
        });
    });
    for (index, real) in dragged.into_iter().flatten().flatten() {
        set(track, device, index, real);
        session.action_label = Some("Velocity".into());
    }
}

/// What a handle sets as it is dragged: a parameter or two.
type Dragged = Option<[Option<(usize, f32)>; 2]>;

/// A note that lately came in, how hard it went out (none where it was dropped), and how much of it
/// is still to be seen, from 1 to 0.
struct Shown {
    pitch: u8,
    came: f32,
    went: Option<f32>,
    left: f32,
}

fn shown(flow: &Flow) -> Vec<Shown> {
    let steps = |n: &NoteOn| (n.velocity * v::HARDEST).clamp(1.0, v::HARDEST);
    let recent = |out: bool| flow.notes.iter().filter(move |(o, n)| *o == out && flow.now - n.beat < FADE).map(|(_, n)| n);
    recent(false)
        .map(|n| {
            let went = recent(true).find(|o| o.pitch == n.pitch && (o.beat - n.beat).abs() < 1e-6).map(steps);
            Shown { pitch: n.pitch, came: steps(n), went, left: (1.0 - ((flow.now - n.beat) / FADE) as f32).clamp(0.0, 1.0) }
        })
        .collect()
}

/// A dot where a note went, or a cross where it was dropped.
fn dot(painter: &Painter, at: Pos2, played: bool, left: f32) {
    if played {
        painter.circle_filled(at, 2.0 + 2.0 * left, theme::text().gamma_multiply(0.15 + 0.85 * left));
        return;
    }
    let stroke = Stroke::new(1.5_f32, theme::arm().gamma_multiply(left));
    for way in [vec2(3.0, 3.0), vec2(3.0, -3.0)] {
        painter.line_segment([at - way, at + way], stroke);
    }
}

/// How hard notes on the centre key come in and go out. The ends of the curve are dragged about, the
/// rings on it bend it.
fn curve(table: &mut Table<'_>, params: &[f32], settings: &Settings, notes: &[Shown], color: Color32) -> Dragged {
    let graph = Transfer::new(table, [0.0, 128.0], [32.0, 64.0, 96.0]);
    let center = params[v::KEY_CENTER] as f64;
    let heard = |came: f32| Some(came.clamp(1.0, v::HARDEST) as f64).filter(|came| settings.takes(*came));
    if settings.random > 0.0 {
        graph.band(color.gamma_multiply(CHANCE), |came| Some(settings.spread(heard(came)?, center).map(|to| to as f32)));
    }
    let [low, high] = [params[v::IN_LOW], params[v::IN_HIGH]];
    if params[v::OUTSIDE].round() as usize == v::DROP {
        for (from, to) in [(0.0, low.min(high) - 0.5), (low.max(high) + 0.5, 128.0)] {
            graph.painter.rect_filled(Rect::from_two_pos(graph.at(from, 0.0), graph.at(to, 128.0)), 0.0, theme::text_dim().gamma_multiply(0.12));
        }
    }
    let out = |came: f64| settings.out(came, center, 0.0) as f32;
    graph.curve(Stroke::new(2.0_f32, color), |came| heard(came).map(out));
    for n in notes {
        dot(&graph.painter, graph.at(n.came, n.went.unwrap_or(4.0)), n.went.is_some(), n.left);
    }
    let on = |sets, name, came: f32| Handle::new(sets, name, graph.at(came, out(came as f64)), color);
    let list = if params[v::MODE].round() as usize == v::FIXED {
        vec![on(v::VELOCITY, "Velocity", 64.0)]
    } else {
        let (drive, compand) = (settings.along(DRIVE_AT) as f32, settings.along(COMPAND_AT) as f32);
        vec![on(v::OUT_LOW, "Low End", low), on(v::OUT_HIGH, "High End", high), on(v::DRIVE, "Drive", drive).bends(), on(v::COMPAND, "Compand", compand).bends()]
    };
    let reading = match list.len() {
        1 => format!("{:.0}", params[v::VELOCITY]),
        _ => format!("{low:.0}–{high:.0} to {:.0}–{:.0}", params[v::OUT_LOW], params[v::OUT_HIGH]),
    };
    graph.reading(reading);
    let (index, pos) = handles(&graph.painter, &graph.response, &list).dragged()?;
    let (came, to) = graph.levels(pos);
    // The curve is drawn with the amount: at the full one it goes that much further.
    let amount = (params[v::AMOUNT] / 100.0).max(0.05);
    let full = |came: f32| (came + (to - came) / amount).clamp(1.0, v::HARDEST);
    let bent = |at: f64| settings.bent(index, full(settings.along(at) as f32) as f64) as f32;
    let came = came.clamp(1.0, v::HARDEST);
    Some(match index {
        v::OUT_LOW => [Some((v::IN_LOW, came)), Some((index, full(came)))],
        v::OUT_HIGH => [Some((v::IN_HIGH, came)), Some((index, full(came)))],
        v::DRIVE => [Some((index, bent(DRIVE_AT))), None],
        v::COMPAND => [Some((index, bent(COMPAND_AT))), None],
        _ => [Some((index, full(64.0))), None],
    })
}

/// How hard a note from the middle of the input range goes out on each key, and the notes on theirs,
/// each from where it came in. The dot is the centre, the ring tilts the line about it.
fn keys(table: &mut Table<'_>, params: &[f32], settings: &Settings, notes: &[Shown], color: Color32) -> Dragged {
    let (painter, response) = table.graph("Keys", KEYS_H, Sense::drag());
    let rect = response.rect;
    let at = |pitch: f32, velocity: f32| pos2(rect.left() + (pitch + 0.5) / 128.0 * rect.width(), rect.bottom() - velocity / 128.0 * rect.height());
    for c in (0..128).step_by(12) {
        let foot = at(c as f32 - 0.5, 0.0);
        painter.line_segment([foot, pos2(foot.x, rect.top())], Stroke::new(1.0_f32, if c == 60 { theme::grid_beat() } else { theme::grid_sub() }));
        painter.text(foot + vec2(3.0, -2.0), Align2::LEFT_BOTTOM, note_name(c), FontId::proportional(8.5), theme::text_dim());
    }
    let middle = settings.along(0.5);
    let line = |pitch: f32| settings.out(middle, pitch as f64, 0.0) as f32;
    if settings.random > 0.0 {
        for pitch in 0..128 {
            let [low, high] = settings.spread(middle, pitch as f64).map(|to| to as f32);
            painter.rect_filled(Rect::from_two_pos(at(pitch as f32 - 0.5, low), at(pitch as f32 + 0.5, high)), 0.0, color.gamma_multiply(CHANCE));
        }
    }
    painter.add(Shape::line((0..128).map(|p| at(p as f32, line(p as f32))).collect(), Stroke::new(1.5_f32, color)));
    for n in notes {
        let pitch = n.pitch as f32;
        let (from, to) = (at(pitch, n.came), at(pitch, n.went.unwrap_or(n.came)));
        painter.line_segment([from, to], Stroke::new(1.0_f32, theme::text_dim().gamma_multiply(n.left)));
        painter.circle_stroke(from, 2.0, Stroke::new(1.0_f32, theme::text_dim().gamma_multiply(n.left)));
        dot(&painter, to, n.went.is_some(), n.left);
    }
    let center = params[v::KEY_CENTER];
    // On the side there is room on.
    let octaves = if center + TILT_AT * 12.0 > 120.0 { -TILT_AT } else { TILT_AT };
    let on = |sets, name, pitch: f32| Handle::new(sets, name, at(pitch, line(pitch)), color);
    let list = [on(v::KEY_TILT, "Key Tilt", center + octaves * 12.0).bends(), on(v::KEY_CENTER, "Key Center", center)];
    let (index, pos) = handles(&painter, &response, &list).dragged()?;
    let real = if index == v::KEY_CENTER {
        ((pos.x - rect.left()) / rect.width() * 128.0 - 0.5).round().clamp(0.0, 127.0)
    } else {
        let to = (rect.bottom() - pos.y) / rect.height() * 128.0;
        ((to - line(center)) / octaves / (params[v::AMOUNT] / 100.0).max(0.05)).clamp(-24.0, 24.0)
    };
    Some([Some((index, real)), None])
}
