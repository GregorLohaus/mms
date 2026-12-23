//! The Auto Filter's editor: what the filter passes on each side as its cutoff moves, how far the LFO
//! and the envelope move it, and each of those two with its settings.

use eframe::egui::{Align2, FontId, Pos2, Sense, Stroke, pos2, vec2};

use super::devices::sidechain_row;
use super::duck_editor::{Lane, scope_over};
use super::filter_plot::{Drawn, RANGE, dropped, ticks};
use super::fx_editor::{PLOT_H, SCOPE_H, latest, set, wave_phase};
use super::lfo_editor::waves;
use super::response::Response;
use super::spectrum::{self, log_x, x_hz};
use super::synth_editor::{choice, knobs, value};
use super::theme;
use super::widgets::{Handle, Table, handles};
use crate::audio::lfo::wave_at;
use crate::model::{Sidechain, Track, Uid, auto_filter as a};
use crate::session::Session;

/// How loud what it follows is, below what comes in and goes out: how far it moves the cutoff of all
/// it could.
const HEARD: Lane<'static> = Lane { name: "ENVELOPE", height: 34.0, floor: -24.0, marks: &[] };

/// How wide the LFO's block is: its waves' names in a row.
const LFO_W: f32 = 385.0;

/// `filter::KINDS` as they fit in a row.
const KINDS: [&str; 9] = ["Low 12", "Band 12", "High 12", "Low 24", "Band 24", "High 24", "Ladder", "Comb", "Formant"];

pub(super) fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, keys: &[(Sidechain, String)]) {
    let playhead = session.transport.playhead;
    let (color, lfo, envelope) = (theme::accent(), theme::clip_loop(), theme::arm());
    let params: Vec<f32> = (0..=a::OUTPUT).map(|i| value(track, device, i, playhead)).collect();
    let (cutoff, depth, amount) = (params[a::CUTOFF], params[a::LFO_DEPTH], params[a::ENV_AMOUNT]);
    // A colour for each side while the LFO moves them apart.
    let sides = |one| if params[a::LFO_STEREO] > 0.0 && depth > 0.0 { [color, theme::violet()] } else { [one; 2] };
    let turns = wave_phase(table.ui(), session, device);

    table.title("Filter", "what it passes, on each side as it moves; drag the Cutoff and the Resonance, and how far the LFO and the envelope go");
    let (painter, response) = table.graph("Response", PLOT_H, Sense::drag());
    let rect = response.rect;
    let plot = Response::new(&painter, rect, RANGE);
    spectrum::paint(table.ui(), &painter, rect, device, session, [color; 3], [rect.right(); 2]);
    let still = Drawn { kind: params[a::FILTER].round() as usize, cutoff, resonance: params[a::RESONANCE] / 100.0, mix: params[a::MIX] / 100.0, rate: session.tap_rate };
    match latest(session, device) {
        Some(probe) => {
            still.paint(&painter, &plot, Stroke::new(1.0_f32, theme::text_dim().gamma_multiply(0.6)));
            let sides = sides(theme::text());
            // The right's under the left's, wider, so where they are the same both show.
            for (side, stroke) in [(1, Stroke::new(3.2_f32, sides[1].gamma_multiply(0.55))), (0, Stroke::new(1.8_f32, sides[0]))] {
                Drawn { cutoff: probe.swept[side], ..still }.paint(&painter, &plot, stroke);
            }
            ticks(&painter, rect, probe.swept, sides);
        }
        None => still.paint(&painter, &plot, Stroke::new(1.8_f32, color)),
    }
    // From the cutoff as far as each of the two moves it, a bar for each along the top.
    let at = |octaves: f32, row: f32| -> Pos2 { pos2(log_x(rect, a::moved(cutoff as f64, octaves as f64) as f32).clamp(rect.left() + 6.0, rect.right() - 6.0), rect.top() + row) };
    let (sweep, reach) = (at(depth, 13.0), at(amount, 25.0));
    painter.line_segment([at(-depth, 13.0), sweep], Stroke::new(2.0_f32, lfo));
    painter.line_segment([at(0.0, 25.0), reach], Stroke::new(2.0_f32, envelope));
    let held = handles(&painter, &response, &[Handle::new(a::CUTOFF, "Cutoff and Resonance", still.dot(rect), color), Handle::new(a::LFO_DEPTH, "LFO Depth", sweep, lfo), Handle::new(a::ENV_AMOUNT, "Env Amount", reach, envelope)]);
    if let Some((index, pos)) = held.dragged() {
        let octaves = (x_hz(rect, pos.x) / cutoff).log2();
        match index {
            a::LFO_DEPTH => set(track, device, index, octaves.max(0.0)),
            a::ENV_AMOUNT => set(track, device, index, octaves),
            _ => {
                let (hz, resonance) = dropped(rect, pos);
                set(track, device, a::CUTOFF, hz);
                set(track, device, a::RESONANCE, resonance * 100.0);
            }
        }
        session.action_label = Some("Auto Filter".into());
    }
    painter.text(rect.right_top() + vec2(-8.0, 32.0), Align2::RIGHT_TOP, format!("{cutoff:.0} Hz"), FontId::monospace(10.0), theme::text_dim());

    let mut changed = false;
    table.line(|ui| changed |= choice(ui, track, device, a::FILTER, &KINDS, color));
    knobs(table, track, device, session, color, &[(a::CUTOFF, "Cutoff"), (a::RESONANCE, "Resonance"), (a::DRIVE, "Drive"), (a::MIX, "Mix"), (a::OUTPUT, "Output")]);
    table.blocks(2, |row| {
        row.block_of(LFO_W, |table| {
            table.title("LFO", "how far it moves the cutoff over two turns, a line an octave");
            let wave = a::wave(params[a::LFO_WAVE] as f64);
            let offsets = [0.0, params[a::LFO_STEREO]].map(|stereo| ((params[a::LFO_PHASE] + stereo) / 360.0) as f64);
            // Large enough to see, a few octaves across or all there are.
            let most = if depth <= 2.0 { 2.0 } else { 5.0 };
            waves(table, SCOPE_H, most, |turns| offsets.map(|offset| wave_at(wave, turns + offset) * depth as f64), turns, sides(lfo));
            table.line(|ui| changed |= choice(ui, track, device, a::LFO_WAVE, &a::WAVE_NAMES, lfo));
            table.heading_with("Sync", |ui| changed |= choice(ui, track, device, a::LFO_SYNC, &["Off", "On"], lfo));
            let rate: &[(usize, &str)] = if params[a::LFO_SYNC] >= 0.5 { &[(a::LFO_DIVISION, "Division"), (a::LFO_FEEL, "Feel")] } else { &[(a::LFO_RATE, "Rate")] };
            let list: Vec<(usize, &str)> = [(a::LFO_DEPTH, "Depth")].into_iter().chain(rate.iter().copied()).chain([(a::LFO_PHASE, "Phase"), (a::LFO_STEREO, "Stereo")]).collect();
            knobs(table, track, device, session, lfo, &list);
        });
        row.block(|table| {
            table.title("Envelope", "how loud what it hears is");
            // As tall as the LFO's with the row it has more.
            scope_over(table, device, session, SCOPE_H + theme::ROW_H - 1.0, Some(HEARD), false, "Play something to see what it follows");
            sidechain_row(table, track, device, keys, |_, _| {});
            knobs(table, track, device, session, envelope, &[(a::ENV_AMOUNT, "Amount"), (a::ENV_SENSITIVITY, "Sensitivity"), (a::ENV_ATTACK, "Attack"), (a::ENV_RELEASE, "Release")]);
        });
    });
    if changed {
        session.action_label = Some("Auto Filter".into());
    }
}
