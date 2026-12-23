//! The Phaser's editor: what it does to each frequency on each side as its notches move, the sweep
//! that moves them, and what goes in and comes out.

use eframe::egui::{Align2, FontId, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};

use super::duck_editor::scope;
use super::fx_editor::{PLOT_H, SCOPE_H, SIDE_W, latest, wave_phase};
use super::response::Response;
use super::spectrum::{self, log_x, x_hz};
use super::synth_editor::{choice, knobs, set, value};
use super::theme;
use super::widgets::{self, Handle, Table, handles};
use crate::audio::phaser::Still;
use crate::model::{Track, Uid, phaser as p};
use crate::session::Session;

/// From how far down a notch to how far up a peak its curve shows, in dB.
const RANGE: [f32; 2] = [-36.0, 18.0];

/// How far each side is swept from the Centre, in octaves, with the wave at `phase` (in turns).
fn swept(params: &[f32], phase: f64) -> [f64; 2] {
    let picked = |index: usize| params[index].round() as usize;
    let character = picked(p::CHARACTER);
    let wave = p::WAVES[picked(p::WAVE).min(p::WAVES.len() - 1)];
    [0.0, params[p::SPREAD] as f64 / 200.0].map(|offset| {
        let at = phase + offset;
        let at = at + p::ahead(character, at);
        // What is random in it is some turn or other's.
        let held = [at.floor(), at.floor() + 1.0].map(|turn| crate::audio::dsp::scrambled(turn as i64 as u64) as f64 / u32::MAX as f64 * 2.0 - 1.0);
        p::sweep(character, params[p::DEPTH] as f64, wave.at(at.rem_euclid(1.0), held))
    })
}

pub(super) fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    let playhead = session.transport.playhead;
    let sides = [theme::accent(), theme::violet()];
    let color = sides[0];
    let params: Vec<f32> = (0..=p::FEEL).map(|i| value(track, device, i, playhead)).collect();
    let (centre, depth) = (params[p::CENTRE], params[p::DEPTH]);
    let phase = wave_phase(table.ui(), session, device);
    // Where it was heard last; else where the wave stands.
    let now = latest(session, device).map(|probe| probe.swept).unwrap_or_else(|| swept(&params, phase).map(|octaves| centre * 2f32.powf(octaves as f32)));

    table.title("Response", "each side as its notches move; drag the Centre and the Depth");
    let (painter, response) = table.graph("Response", PLOT_H, Sense::drag());
    let rect = response.rect;
    let plot = Response::new(&painter, rect, RANGE);
    spectrum::paint(table.ui(), &painter, rect, device, session, [color; 3], [rect.right(); 2]);
    let still = Still::read(&params);
    let freqs = plot.freqs();
    // The right's under the left's, wider, so where they are the same both show.
    for side in [1, 0] {
        // At the notches themselves too: between two points one would come and go as it moves.
        let mut freqs: Vec<f32> = freqs.iter().copied().chain(still.notches(now[side]).filter(|hz| (20.0..20000.0).contains(hz))).collect();
        freqs.sort_by(f32::total_cmp);
        let stroke = if side == 0 { Stroke::new(1.8_f32, sides[0]) } else { Stroke::new(3.2_f32, sides[1].gamma_multiply(0.55)) };
        plot.paint(&painter, &freqs, &still.curve(now[side], &freqs, session.tap_rate), stroke);
    }
    // The sweep along the top: from where to where, each side where it is now.
    let y = rect.top() + 14.0;
    let to_x = |octaves: f32| log_x(rect, centre * 2f32.powf(octaves)).clamp(rect.left() + 6.0, rect.right() - 6.0);
    painter.line_segment([pos2(to_x(-depth), y), pos2(to_x(depth), y)], Stroke::new(2.0_f32, theme::text_dim()));
    for side in [1, 0] {
        let x = log_x(rect, now[side]).clamp(rect.left() + 6.0, rect.right() - 6.0);
        painter.line_segment([pos2(x, y - 5.0), pos2(x, y + 5.0)], Stroke::new(3.0_f32, sides[side]));
    }
    let held = handles(&painter, &response, &[Handle::new(p::DEPTH, "Depth", pos2(to_x(depth), y), color), Handle::new(p::CENTRE, "Centre", pos2(to_x(0.0), y), theme::text())]);
    if let Some((index, pos)) = held.dragged() {
        let hz = x_hz(rect, pos.x);
        set(track, device, index, if index == p::CENTRE { hz.clamp(50.0, 10000.0) } else { (hz / centre).log2().clamp(0.0, 4.0) });
        session.action_label = Some("Phaser".into());
    }

    table.blocks(2, |row| {
        row.block_of(SIDE_W, |table| {
            table.title("Sweep", "over two turns");
            let (painter, graph) = table.graph("Sweep", SCOPE_H, Sense::hover());
            let rect = graph.rect;
            let plot = Rect::from_min_max(rect.min + vec2(0.0, 8.0), rect.max - vec2(0.0, 8.0));
            let most = p::params()[p::DEPTH].max as f64;
            let at = |turns: f64, octaves: f64| pos2(plot.left() + (turns / 2.0) as f32 * plot.width(), plot.center().y - (octaves / most) as f32 * plot.height() * 0.5);
            for octaves in [-2.0, 0.0, 2.0] {
                painter.line_segment([at(0.0, octaves), at(2.0, octaves)], Stroke::new(1.0_f32, if octaves == 0.0 { theme::grid_beat() } else { theme::grid_sub() }));
            }
            painter.line_segment([at(1.0, -most), at(1.0, most)], Stroke::new(1.0_f32, theme::grid_beat()));
            let lines: Vec<[f64; 2]> = (0..=240).map(|i| swept(&params, i as f64 / 120.0)).collect();
            for (side, stroke) in [(1, Stroke::new(3.2_f32, sides[1].gamma_multiply(0.55))), (0, Stroke::new(1.5_f32, sides[0]))] {
                let line: Vec<Pos2> = lines.iter().enumerate().map(|(i, octaves)| at(i as f64 / 120.0, octaves[side])).collect();
                painter.add(Shape::line(line, stroke));
            }
            painter.line_segment([at(phase, -most), at(phase, most)], Stroke::new(1.0_f32, theme::text().gamma_multiply(0.3)));
            for side in [1, 0] {
                painter.circle_filled(at(phase, (now[side] / centre).log2() as f64), 3.0, sides[side]);
            }
            for (k, name) in ["left", "right"].into_iter().enumerate() {
                painter.text(rect.left_bottom() + vec2(6.0 + 26.0 * k as f32, -3.0), Align2::LEFT_BOTTOM, name, FontId::proportional(9.5), sides[k]);
            }
        });
        row.block(|table| {
            table.title("Levels", "input and output");
            scope(table, device, session, SCOPE_H, false, false);
        });
    });

    let mut changed = false;
    table.heading_with("Stages", |ui| {
        changed |= choice(ui, track, device, p::STAGES, &p::COUNTS, color);
        widgets::note_cell(ui, "a notch for every two");
    });
    table.heading_with("Character", |ui| {
        changed |= choice(ui, track, device, p::CHARACTER, &p::CHARACTERS, color);
        let about = match params[p::CHARACTER].round() as usize {
            p::PEDAL => "transistors: it lingers high and dips, and bites a little",
            p::LAMP => "a lamp and its photocells: it throbs, its notches wide apart",
            _ => "sweeps evenly in pitch and adds nothing",
        };
        widgets::note_cell(ui, about);
    });
    table.heading_with("Wave", |ui| changed |= choice(ui, track, device, p::WAVE, &p::SHAPES, color));
    table.heading_with("Sync", |ui| {
        changed |= choice(ui, track, device, p::SYNC, &["Off", "On"], color);
        widgets::note_cell(ui, "the rate as a note value of the tempo, in place with the song");
    });
    if changed {
        session.action_label = Some("Phaser".into());
    }
    let synced = params[p::SYNC] >= 0.5;
    let timing: &[(usize, &str)] = if synced { &[(p::DIVISION, "Division"), (p::FEEL, "Feel")] } else { &[(p::RATE, "Rate")] };
    let list: Vec<(usize, &str)> = timing.iter().copied().chain([(p::CENTRE, "Centre"), (p::DEPTH, "Depth"), (p::FEEDBACK, "Feedback"), (p::SPREAD, "Spread"), (p::STAGE_SPREAD, "Stage Spread"), (p::MIX, "Mix")]).collect();
    knobs(table, track, device, session, color, &list);
}
