//! The Vocoder's editor: its bands as they are, the voice's and the carrier's levels in each and what
//! comes out of it, with the range they lie over to drag; then the carrier, the bands and the voice, a
//! block each.

use eframe::egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::devices::sidechain_picker;
use super::spectrum::{self, frequency_grid, log_x, x_hz};
use super::synth_editor::{choice, combo, knobs, value};
use super::theme;
use super::widgets::{self, Handle, Table, handles};
use crate::audio::filter_bank::{Layout, MOST};
use crate::audio::vocoder::BandView;
use crate::model::{ParamTarget, Sidechain, Track, Uid, vocoder as v};
use crate::session::Session;

const WIDTH: f32 = 720.0;
const PLOT_H: f32 = 200.0;
/// The levels at the bottom of the plot and at its top, in dB.
const FLOOR: f32 = -72.0;
const CEILING: f32 = -6.0;
/// Where the loudest the carrier has been stands in it: its level is against that.
const CARRIER_AT: f32 = -18.0;

fn noise_color() -> Color32 {
    theme::violet()
}

/// What is drawn, at the end of the heading's row.
fn legend(ui: &mut Ui) {
    for (color, label) in [(noise_color(), "Noise"), (theme::accent(), "Out"), (theme::text_dim(), "Carrier"), (theme::text(), "Voice")] {
        widgets::caption_cell_of(ui, color, label);
    }
}

fn set(track: &mut Track, device: Uid, index: usize, real: f32) {
    if let Some(p) = track.param_mut(ParamTarget::Device { device, param: index }) {
        p.value = p.normalize(real);
    }
}

/// How high a root mean square stands in the plot, 0 to 1.
fn height(level: f32) -> f32 {
    ((20.0 * level.max(1e-6).log10() - FLOOR) / (CEILING - FLOOR)).clamp(0.0, 1.0)
}

/// The bands over the range they are in, each as wide as its filter's share of it.
fn plot(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, layout: Layout) {
    let (painter, response) = table.graph("Bands", PLOT_H, Sense::drag());
    let rect = response.rect;
    frequency_grid(&painter, rect);
    let edge = |k: f64| log_x(rect, layout.at(k) as f32);
    let span = |k: usize| edge(k as f64)..=edge(k as f64 + 1.0);
    for k in 0..layout.bands {
        let x = edge(k as f64);
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0_f32, theme::grid_sub()));
    }
    let view: Option<BandView> = session.bands.get(&device).map(|(view, _)| *view).filter(|view| session.hearing(device) && view.bands == layout.bands);
    match view {
        Some(view) => {
            let ui = table.ui();
            let id = ui.id().with(("vocoder_bands", device));
            let n = view.bands.min(MOST);
            let heights = |levels: &[f32], at: f32| -> Vec<f32> { levels[..n].iter().map(|l| height(l * at)).collect() };
            let carrier_at = 10f32.powf(CARRIER_AT / 20.0);
            let kept = |salt: usize, fresh: Vec<f32>| spectrum::smoothed(ui, id.with(salt), fresh);
            let (voice, carrier, out) = (kept(0, heights(&view.voice, 1.0)), kept(1, heights(&view.carrier, carrier_at)), kept(2, heights(&view.out, 1.0)));
            let y = |h: f32| rect.bottom() - h * (rect.height() - 8.0);
            for k in 0..n {
                let bar = Rect::from_x_y_ranges(span(k), y(out[k])..=rect.bottom()).shrink2(vec2(1.0, 0.0));
                painter.rect_filled(bar, 0.0, theme::accent().lerp_to_gamma(noise_color(), view.noise[k]).gamma_multiply(0.75));
            }
            let steps = |heights: &[f32]| -> Vec<Pos2> { heights.iter().enumerate().flat_map(|(k, h)| [pos2(*span(k).start(), y(*h)), pos2(*span(k).end(), y(*h))]).collect() };
            painter.add(Shape::line(steps(&carrier), Stroke::new(1.0_f32, theme::text_dim())));
            painter.add(Shape::line(steps(&voice), Stroke::new(1.5_f32, theme::text())));
            ui.ctx().request_repaint();
        }
        None => widgets::placeholder(&painter, rect, "Play the song to see the voice's bands and what comes out in each"),
    }
    let at = |param: usize, name: &'static str, hz: f64| Handle::new(param, name, pos2(log_x(rect, hz as f32), rect.center().y), theme::text());
    for hz in [layout.low, layout.high] {
        let x = log_x(rect, hz as f32);
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.5_f32, theme::text().gamma_multiply(0.6)));
    }
    if let Some((param, pos)) = handles(&painter, &response, &[at(v::LOW, "Low", layout.low), at(v::HIGH, "High", layout.high)]).dragged() {
        set(track, device, param, x_hz(rect, pos.x));
        session.action_label = Some("Vocoder Range".into());
    }
    painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, format!("{} bands  {:.0} Hz to {:.0} Hz", layout.bands, layout.low, layout.high), FontId::monospace(10.0), theme::text_dim());
}

/// The built-in carrier's own settings.
fn synth(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, color: Color32) {
    let playhead = session.transport.playhead;
    let chosen = |track: &Track, index: usize| value(track, device, index, playhead).round().max(0.0) as usize;
    table.row("Wave", |ui| {
        if choice(ui, track, device, v::WAVE, &v::WAVES, color) {
            session.action_label = Some("Vocoder Wave".into());
        }
    });
    let wave = chosen(track, v::WAVE);
    if wave == v::NOISE {
        return;
    }
    table.row("Pitch", |ui| {
        if choice(ui, track, device, v::PITCH, &v::PITCHES, color) {
            session.action_label = Some("Vocoder Pitch".into());
        }
    });
    let lists: &[(usize, &str)] = if chosen(track, v::PITCH) == v::NOTE_SET { &[(v::NOTE, "Note"), (v::CHORD, "Chord")] } else { &[(v::CHORD, "Chord")] };
    for (param, name) in lists {
        if table.row(name, |ui| combo(ui, track, device, *param)) {
            session.action_label = Some(format!("Vocoder {name}"));
        }
    }
    let mut list = vec![(v::TUNE, "Tune"), (v::DETUNE, "Detune"), (v::GLIDE, "Glide")];
    if wave == v::PULSE {
        list.insert(1, (v::PULSE_WIDTH, "Width"));
    }
    knobs(table, track, device, session, color, &list);
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, sources: &[(Sidechain, String)]) {
    table.set_width(WIDTH);
    let playhead = session.transport.playhead;
    let get = |track: &Track, index: usize| value(track, device, index, playhead);
    let color = theme::accent();
    let layout = Layout { bands: get(track, v::BANDS).round().max(1.0) as usize, low: get(track, v::LOW) as f64, high: get(track, v::HIGH) as f64, width: 1.0 };
    table.heading_with("Bands", |ui| widgets::at_end(ui, legend));
    plot(table, track, device, session, layout);
    let carrier = get(track, v::CARRIER).round() as usize;
    table.heading_with("Carrier", |ui| {
        if choice(ui, track, device, v::CARRIER, &v::CARRIERS, color) {
            session.action_label = Some("Vocoder Carrier".into());
        }
        if carrier != v::BUILT_IN
            && let Some(d) = track.devices.iter_mut().find(|d| d.id == device)
        {
            sidechain_picker(ui, d, sources);
        }
    });
    table.blocks(3, |row| {
        row.block(|table| {
            table.heading("Sound");
            if carrier == v::BUILT_IN {
                synth(table, track, device, session, color);
            } else {
                let keyed = track.devices.iter().any(|d| d.id == device && d.sidechain.is_some());
                table.note(match (carrier, keyed) {
                    (_, false) => "Pick the other sound as the sidechain above: without one, the input is both the voice and the carrier",
                    (v::SIDECHAIN, _) => "The sidechain is heard, saying what the input says",
                    _ => "The input is heard, saying what the sidechain says",
                });
            }
            knobs(table, track, device, session, color, &[(v::FLATTEN, "Flatten")]);
        });
        row.block(|table| {
            table.heading("Filters");
            knobs(table, track, device, session, color, &[(v::BANDS, "Bands"), (v::BANDWIDTH, "Width"), (v::LOW, "Low"), (v::HIGH, "High")]);
        });
        row.block(|table| {
            table.heading("Voice");
            table.row("Freeze", |ui| {
                if choice(ui, track, device, v::FREEZE, &["Off", "On"], color) {
                    session.action_label = Some("Vocoder Freeze".into());
                }
            });
            knobs(table, track, device, session, color, &[(v::ATTACK, "Attack"), (v::RELEASE, "Release"), (v::FORMANT, "Formant"), (v::SIBILANCE, "Sibilance")]);
        });
    });
    knobs(table, track, device, session, theme::text_dim(), &[(v::DEPTH, "Depth"), (v::OUTPUT, "Output"), (v::MIX, "Mix")]);
}
