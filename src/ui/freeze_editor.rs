//! The Freeze's editor: the spectrum of what is held over that of what comes in, with the cuts and
//! the tilt it goes through, or the grains over the seconds they are taken from; when the moment is
//! caught and how it comes in; and what goes in and comes out.

use eframe::egui::{Align2, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};

use super::devices::sidechain_row;
use super::duck_editor::{Lane, scope, scope_over};
use super::fx_editor::{PLOT_H, SCOPE_H, SIDE_W, latest, set};
use super::response::Response;
use super::spectrum::{self, log_x, x_hz};
use super::synth_editor::{GrainPlace, choice, grain_picture, knobs, value};
use super::theme;
use super::widgets::{self, Handle, Table, handles};
use crate::audio::freeze::{ready, tone};
use crate::model::{Outlet, Track, Uid, freeze as f};
use crate::session::Session;

/// From how far down to how far up the tone what is held goes through shows, in dB.
const RANGE: [f32; 2] = [-36.0, 18.0];
/// The time round the switch, hit or note value the picture of the moment shows, in ms.
const SHOWN: [f32; 2] = [-600.0, 1200.0];

pub(super) fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, sources: &[Outlet]) {
    let playhead = session.transport.playhead;
    let color = theme::accent();
    let params: Vec<f32> = (0..=f::MIX).map(|i| value(track, device, i, playhead)).collect();
    let picked = |index: usize| params[index].round() as usize;
    let (spectral, when) = (picked(f::MODE) == f::SPECTRAL, picked(f::WHEN));
    let held = latest(session, device).map_or(0.0, |p| p.held);
    let state = if held > 0.0 { "holding" } else if picked(f::FREEZE) == 0 { "passing the sound" } else { "waiting for its moment" };

    if spectral {
        table.title("Held", "over what comes in; drag the cuts and the tilt it goes through");
        let (painter, response) = table.graph("Held", PLOT_H, Sense::drag());
        let rect = response.rect;
        let plot = Response::new(&painter, rect, RANGE);
        spectrum::paint(table.ui(), &painter, rect, device, session, [color; 3], [rect.right(); 2]);
        // Up to half the rate, past which there is no sound.
        let rate = session.tap_rate;
        let freqs: Vec<f32> = plot.freqs().into_iter().take_while(|hz| *hz < rate * 0.48).collect();
        let gains = tone(&params, &freqs, rate);
        plot.paint(&painter, &freqs, &gains, Stroke::new(1.5_f32, theme::text()));
        let at = |hz: f32| pos2(log_x(rect, hz).clamp(rect.left() + 6.0, rect.right() - 6.0), plot.db_y(tone(&params, &[hz.min(rate * 0.48)], rate)[0]).clamp(rect.top() + 6.0, rect.bottom() - 6.0));
        // The tilt is taken by the highs, two octaves over where it turns.
        let turned = f::TILTS_AT as f32 * 4.0;
        let dots = [
            Handle::new(f::LOW_CUT, "Low Cut", at(params[f::LOW_CUT]), theme::text()),
            Handle::new(f::HIGH_CUT, "High Cut", at(params[f::HIGH_CUT]), theme::text()),
            Handle::new(f::TILT, "Tilt", at(turned), color).bends(),
        ];
        if let Some((index, pos)) = handles(&painter, &response, &dots).dragged() {
            let real = match index {
                f::LOW_CUT => x_hz(rect, pos.x).clamp(20.0, 2000.0),
                f::HIGH_CUT => x_hz(rect, pos.x).clamp(500.0, 20000.0),
                _ => plot.y_db(pos.y).clamp(-12.0, 12.0),
            };
            set(track, device, index, real);
            session.action_label = Some("Freeze".into());
        }
        named(&painter, rect, state);
    } else {
        table.title("Grains", "over the last seconds; drag the Position and the Spray");
        let (painter, response) = table.graph("Grains", PLOT_H, Sense::drag());
        let rect = response.rect;
        let reach = f::REACH as f32 * 1000.0;
        let place = GrainPlace {
            position: 1.0 - params[f::POSITION] / reach,
            spray: params[f::SPRAY] / reach,
            // It ends where it is taken from: none reads past the moment.
            length: params[f::SIZE] / reach,
            overlap: params[f::DENSITY] * params[f::SIZE] / 1000.0,
            wraps: false,
        };
        let view = session.grains.get(&(device, 0)).filter(|(_, when)| when.elapsed().as_secs_f32() < 0.25).map(|(view, _)| *view);
        match view.as_ref().and_then(|v| v.wave) {
            Some(wave) => stretches(&painter, rect, &wave, color.gamma_multiply(if held > 0.0 { 0.35 } else { 0.6 })),
            None => widgets::placeholder(&painter, rect, "Play the song or a note to see what the grains are taken from"),
        }
        grain_picture(&painter, rect, &place, view.as_ref().filter(|v| v.count > 0), color);
        let x = |share: f32| (rect.left() + share * rect.width()).clamp(rect.left() + 6.0, rect.right() - 6.0);
        let y = rect.bottom() - 12.0;
        let dots = [Handle::new(f::POSITION, "Position", pos2(x(place.position), y), theme::select()), Handle::new(f::SPRAY, "Spray", pos2(x(place.position - place.spray), y - 16.0), color)];
        if let Some((index, pos)) = handles(&painter, &response, &dots).dragged() {
            let back = (rect.right() - pos.x) / rect.width() * reach;
            set(track, device, index, if index == f::POSITION { back.clamp(0.0, 3000.0) } else { (back - params[f::POSITION]).clamp(0.0, 1000.0) });
            session.action_label = Some("Freeze".into());
        }
        for back in 1..f::REACH as i32 {
            let at = rect.right() - back as f32 * 1000.0 / reach * rect.width();
            painter.text(pos2(at, rect.top() + 4.0), Align2::CENTER_TOP, format!("−{back} s"), FontId::proportional(9.0), theme::text_dim().gamma_multiply(0.7));
        }
        named(&painter, rect, state);
    }

    let from = ["the switch", "each hit", "each note value"][when.min(2)];
    table.blocks(2, |row| {
        row.block_of(SIDE_W, |table| {
            table.title("Moment", &format!("from {from}"));
            let (painter, graph) = table.graph("Moment", SCOPE_H, Sense::drag());
            let rect = graph.rect;
            let to_x = |ms: f32| rect.left() + (ms - SHOWN[0]) / (SHOWN[1] - SHOWN[0]) * rect.width();
            let (foot, tall) = (rect.bottom() - 14.0, rect.height() - 30.0);
            for ms in [-500.0, 500.0, 1000.0] {
                painter.line_segment([pos2(to_x(ms), rect.top()), pos2(to_x(ms), rect.bottom())], Stroke::new(1.0_f32, theme::grid_sub()));
                painter.text(pos2(to_x(ms) + 3.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, format!("{ms:.0}").replace('-', "−"), FontId::proportional(9.0), theme::text_dim().gamma_multiply(0.7));
            }
            painter.line_segment([pos2(to_x(0.0), rect.top()), pos2(to_x(0.0), rect.bottom())], Stroke::new(1.5_f32, theme::select()));
            // What of the sound it is made of, as much as it takes of each part of it.
            let catch = params[f::CATCH];
            let hears = |ms: f32| if spectral { heard_of(ms - catch, params[f::SPAN], session.tap_rate) } else { ((ms <= catch) as usize as f32) * 0.5 };
            let hill: Vec<Pos2> = (0..=rect.width() as usize).map(|i| rect.left() + i as f32).map(|x| pos2(x, foot - tall * 0.8 * hears(SHOWN[0] + (x - rect.left()) / rect.width() * (SHOWN[1] - SHOWN[0])))).collect();
            for pair in hill.windows(2).filter(|p| p[0].y < foot || p[1].y < foot) {
                painter.add(Shape::convex_polygon(vec![pair[0], pair[1], pos2(pair[1].x, foot), pos2(pair[0].x, foot)], theme::text_dim().gamma_multiply(0.25), Stroke::NONE));
            }
            painter.add(Shape::line(hill, Stroke::new(1.0_f32, theme::text_dim())));
            // What is held, coming in.
            let (there, fade) = (ready(&params, session.tap_rate), params[if when == f::ONCE { f::FADE_IN } else { f::CROSSFADE }].max(5.0));
            let rise: Vec<Pos2> = (0..=rect.width() as usize).map(|i| {
                let ms = SHOWN[0] + i as f32 / rect.width() * (SHOWN[1] - SHOWN[0]);
                let t = ((ms - there) / fade).clamp(0.0, 1.0);
                pos2(rect.left() + i as f32, foot - tall * (std::f32::consts::FRAC_PI_2 * t * t * (3.0 - 2.0 * t)).sin())
            }).collect();
            painter.add(Shape::line(rise, Stroke::new(1.8_f32, color)));
            painter.text(rect.right_top() + vec2(-6.0, 3.0), Align2::RIGHT_TOP, format!("held from {there:.0} ms").replace('-', "−"), FontId::proportional(9.5), color);
            if let Some((index, pos)) = handles(&painter, &graph, &[Handle::new(f::CATCH, "Catch", pos2(to_x(catch), foot - tall * 0.4), theme::text())]).dragged() {
                set(track, device, index, (SHOWN[0] + (pos.x - rect.left()) / rect.width() * (SHOWN[1] - SHOWN[0])).clamp(-500.0, 500.0));
                session.action_label = Some("Freeze".into());
            }
        });
        row.block(|table| {
            table.title("Levels", "input and output");
            if when == f::HITS {
                let marks = [(params[f::THRESHOLD], color)];
                let heard = Lane { name: "HEARD", height: 40.0, range: [-60.0, 0.0], marks: &marks };
                scope_over(table, device, session, SCOPE_H, Some(heard), false, "Play the song or a note to see the hits it hears");
            } else {
                scope(table, device, session, SCOPE_H, false, false);
            }
        });
    });

    let mut changed = false;
    table.heading_with("Freeze", |ui| {
        changed |= choice(ui, track, device, f::FREEZE, &["Off", "On"], color);
        widgets::note_cell(ui, "automate it, or map a key or pedal to it");
    });
    table.heading_with("When", |ui| {
        changed |= choice(ui, track, device, f::WHEN, &f::WHENS, color);
        let about = match when {
            f::HITS => "a new moment at each hit over the Threshold, of the sidechain if there is one",
            f::TIME => "a new moment at each note value, in place with the song",
            _ => "one moment, as it is switched on; in silence, as the next sound starts",
        };
        widgets::note_cell(ui, about);
    });
    table.heading_with("Mode", |ui| {
        changed |= choice(ui, track, device, f::MODE, &f::MODES, color);
        widgets::note_cell(ui, if spectral { "the moment's spectrum: a chord hangs as it was" } else { "a cloud of pieces of the last seconds" });
    });
    table.heading_with("Input", |ui| {
        changed |= choice(ui, track, device, f::INPUT, &f::INPUTS, color);
        widgets::note_cell(ui, "whether what comes in is heard while a moment is held");
    });
    if when == f::HITS {
        sidechain_row(table, track, device, sources, |_| {});
    }
    if changed {
        session.action_label = Some("Freeze".into());
    }
    let when: &[(usize, &str)] = match when {
        f::HITS => &[(f::THRESHOLD, "Threshold")],
        f::TIME => &[(f::DIVISION, "Division"), (f::FEEL, "Feel")],
        _ => &[],
    };
    let list: Vec<(usize, &str)> = when.iter().copied().chain([(f::CATCH, "Catch"), (f::FADE_IN, "Fade In"), (f::FADE_OUT, "Fade Out"), (f::CROSSFADE, "Crossfade"), (f::BLUR, "Blur")]).collect();
    knobs(table, track, device, session, color, &list);
    let made: &[(usize, &str)] = if spectral { &[(f::SPAN, "Span"), (f::DRIFT, "Drift"), (f::SPREAD, "Spread")] } else { &[(f::POSITION, "Position"), (f::SIZE, "Size"), (f::DENSITY, "Density"), (f::SPRAY, "Spray"), (f::REVERSE, "Reverse"), (f::DRIFT, "Drift"), (f::SPREAD, "Spread")] };
    table.heading(f::MODES[!spectral as usize]);
    knobs(table, track, device, session, color, made);
    table.heading("Sound");
    knobs(table, track, device, session, color, &[(f::PITCH, "Pitch"), (f::LOW_CUT, "Low Cut"), (f::HIGH_CUT, "High Cut"), (f::TILT, "Tilt"), (f::WIDTH, "Width"), (f::LEVEL, "Level"), (f::MIX, "Mix")]);
}

/// What it is doing, in the corner of its picture.
fn named(painter: &Painter, rect: Rect, state: &str) {
    painter.text(rect.right_top() + vec2(-8.0, 4.0), Align2::RIGHT_TOP, state, FontId::proportional(10.0), theme::text_dim());
}

/// How much of the sound `ms` from the middle of a moment is in what is held of it, from 0 to 1: the
/// windows of the frames over its `span`.
fn heard_of(ms: f32, span: f32, rate: f32) -> f32 {
    let half = crate::audio::stft::frame(rate as f64) as f32 / rate * 500.0;
    let past = (ms.abs() - span / 2.0).max(0.0);
    if past < half { 0.5 + 0.5 * (std::f32::consts::PI * past / half).cos() } else { 0.0 }
}

/// A sound as how loud each stretch of it is, about the middle of `rect`.
fn stretches(painter: &Painter, rect: Rect, wave: &[f32], color: eframe::egui::Color32) {
    let wide = rect.width() / wave.len() as f32;
    let most = wave.iter().copied().fold(0.25, f32::max);
    for (k, level) in wave.iter().enumerate() {
        let (x, half) = (rect.left() + k as f32 * wide, (level / most * rect.height() * 0.42).max(0.5));
        painter.rect_filled(Rect::from_min_max(pos2(x, rect.center().y - half), pos2(x + (wide - 1.0).max(1.0), rect.center().y + half)), 0.0, color);
    }
}
