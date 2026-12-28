//! The Phaser's editor: what it does to each frequency on each side as its notches move, the sweep
//! that moves them, and what goes in and comes out.

use eframe::egui::{Sense, Stroke, pos2};

use super::duck_editor::scope;
use super::fx_editor::{PLOT_H, SCOPE_H, SIDE_W, latest, set, wave_phase};
use super::lfo_editor::waves;
use super::response::Response;
use super::spectrum::{self, log_x, x_hz};
use super::synth_editor::{choice, knobs, value};
use super::theme;
use super::widgets::{self, Handle, Table, handles};
use crate::audio::lfo::wave_at;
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
        p::sweep(character, params[p::DEPTH] as f64, wave_at(wave, at))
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
            waves(table, SCOPE_H, p::params()[p::DEPTH].max as f64, |turns| swept(&params, turns), phase, sides);
        });
        row.block(|table| {
            table.title("Levels", "input and output");
            scope(table, device, session, SCOPE_H, false, false);
        });
    });

    let mut changed = false;
    table.heading_with("Stages", |ui| {
        changed |= choice(ui, track, device, p::STAGES, &p::COUNTS, color);
        widgets::explain_cell(ui, "a notch for every two");
    });
    table.heading_with("Character", |ui| {
        changed |= choice(ui, track, device, p::CHARACTER, &p::CHARACTERS, color);
        let about = match params[p::CHARACTER].round() as usize {
            p::PEDAL => "transistors: it lingers high and dips, and bites a little",
            p::LAMP => "a lamp and its photocells: it throbs, its notches wide apart",
            _ => "sweeps evenly in pitch and adds nothing",
        };
        widgets::explain_cell(ui, about);
    });
    table.heading_with("Wave", |ui| changed |= choice(ui, track, device, p::WAVE, &p::SHAPES, color));
    table.heading_with("Sync", |ui| {
        changed |= choice(ui, track, device, p::SYNC, &["Off", "On"], color);
        widgets::explain_cell(ui, "the rate as a note value of the tempo, in place with the song");
    });
    if changed {
        session.action_label = Some("Phaser".into());
    }
    let synced = params[p::SYNC] >= 0.5;
    let timing: &[(usize, &str)] = if synced { &[(p::DIVISION, "Division"), (p::FEEL, "Feel")] } else { &[(p::RATE, "Rate")] };
    let list: Vec<(usize, &str)> = timing.iter().copied().chain([(p::CENTRE, "Centre"), (p::DEPTH, "Depth"), (p::FEEDBACK, "Feedback"), (p::SPREAD, "Spread"), (p::STAGE_SPREAD, "Stage Spread"), (p::MIX, "Mix")]).collect();
    knobs(table, track, device, session, color, &list);
}
