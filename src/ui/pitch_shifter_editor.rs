//! The Pitch Shifter's editor: a voice's partials and formants where they come in and where they go,
//! the echoes with how far each is moved, and the spectrum before and after.

use eframe::egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};

use super::echoes::{self, Echoes, echoes};
use super::fx_editor::{SIDE_W, before_after, latest, set};
use super::piano_roll::note_name;
use super::spectrum::{frequency_grid, log_x, x_hz};
use super::synth_editor::{choice, knobs, value};
use super::theme;
use super::widgets::{self, Handle, Table, handles};
use crate::model::pitch_shifter as p;
use crate::model::{Track, Uid};
use crate::session::Session;

const NAME: &str = "Pitch Shifter";
/// How tall the pictures on top are.
const PICTURE_H: f32 = 150.0;
/// The voice drawn: its note in Hz, how many of its partials, and its formants, each with how many dB
/// down it is.
const NOTE: f32 = 110.0;
const PARTIALS: usize = 28;
const FORMANTS: [(f32, f32); 3] = [(700.0, 0.0), (1220.0, 5.0), (2600.0, 12.0)];
/// The steps offered to pick, in semitones.
const STEPS: [(&str, f32); 11] = [("−24", -24.0), ("−12", -12.0), ("−7", -7.0), ("−5", -5.0), ("0", 0.0), ("+3", 3.0), ("+4", 4.0), ("+5", 5.0), ("+7", 7.0), ("+12", 12.0), ("+24", 24.0)];

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, tempo: f64) {
    let playhead = session.transport.playhead;
    let (color, right) = (theme::accent(), theme::violet());
    let values: Vec<f32> = (0..=p::MIX).map(|i| value(track, device, i, playhead)).collect();
    let mode = values[p::MODE].round() as usize;
    let synced = values[p::SYNC] >= 0.5;
    let wide = table.width() - SIDE_W;
    table.blocks(2, |row| {
        row.block_of(wide, |table| {
            table.title("Shift", "drag the note, or the formants over it");
            voice(table, track, device, session, &values, [color, right]);
        });
        row.block(|table| {
            table.heading("Echoes");
            table.explain(format!("Each is moved as far again. {} A double-click on a handle puts it back.", echoes::TIME_TOLD));
            let first = crate::model::delay::lasts(p::TIMING.beats(&values), values[p::TIME] as f64, tempo) as f32 * 1000.0;
            // They come no closer than the sound is late.
            let least = track.devices.iter().find(|d| d.id == device).map_or(0.0, |d| d.builtin_latency(48000.0) as f32 / 48.0);
            let step = values[p::SEMITONES] + values[p::CENTS] / 100.0;
            let shape = Echoes { label: NAME, timing: p::TIMING, feedback: p::FEEDBACK, first, every: first.max(least), level: values[p::FEEDBACK] / 100.0, mix: values[p::MIX] / 100.0, own: 0..0 };
            echoes(table, track, device, session, tempo, PICTURE_H, &shape, |k| (color, Some(moved(step * k as f32))));
        });
    });
    before_after(table, device, session, color);
    table.heading_with("Mode", |ui| {
        if choice(ui, track, device, p::MODE, &p::MODES, color) {
            session.action_label = Some(NAME.into());
        }
        widgets::explain_cell(ui, match mode {
            p::TONAL => "for chords and mixes: each partial moved by itself",
            p::VOICE => "for one line: moved pulse by pulse",
            _ => "read faster or slower in grains, as the first harmonizers did",
        });
    });
    table.heading_with("Step", |ui| {
        let at = STEPS.iter().position(|(_, st)| (st - values[p::SEMITONES]).abs() < 0.005).unwrap_or(usize::MAX);
        if let Some(i) = widgets::choices(ui, &STEPS.map(|(name, _)| name), at, color) {
            set(track, device, p::SEMITONES, STEPS[i].1);
            session.action_label = Some(NAME.into());
        }
    });
    let mut list = vec![(p::SEMITONES, "Semitones"), (p::CENTS, "Cents"), (p::DETUNE, "Detune")];
    list.extend(if mode == p::GRAINS { vec![(p::GRAIN, "Grain")] } else { vec![(p::FORMANTS, "Formants"), (p::KEEP, "Keep")] });
    list.push((p::MIX, "Mix"));
    knobs(table, track, device, session, color, &list);
    table.title("Feedback", "what comes out goes in again after the Delay, to be moved once more");
    table.heading_with("Sync", |ui| {
        if choice(ui, track, device, p::SYNC, &["Off", "On"], color) {
            session.action_label = Some(NAME.into());
        }
        widgets::explain_cell(ui, "the Delay as a note value of the tempo");
    });
    let mut list = if synced { vec![(p::DIVISION, "Division"), (p::FEEL, "Feel")] } else { vec![(p::TIME, "Delay")] };
    list.extend([(p::FEEDBACK, "Feedback"), (p::LOW_CUT, "Low Cut"), (p::HIGH_CUT, "High Cut")]);
    knobs(table, track, device, session, color, &list);
}

/// So many semitones up or down, as it is written.
fn moved(st: f32) -> String {
    let digits = if (st - st.round()).abs() < 0.005 { 0 } else { 2 };
    format!("{st:+.digits$}").replace('-', "−")
}

/// How loud a voice is at `hz` in dB, its formants moved to `ratio` times where they are.
fn level(hz: f32, ratio: f32) -> f32 {
    let hz = hz / ratio;
    let bumps = FORMANTS.iter().map(|(at, down)| -down - 26.0 * (1.0 - (-((hz / at).log2() / 0.33).powi(2)).exp()));
    bumps.fold(f32::MIN, f32::max) - 3.0 * (hz / FORMANTS[0].0).log2().abs()
}

/// A voice's partials under its formants, as they come in and, in colour, where they go on each side;
/// its note to drag for the Semitones, its first formant for the Formants.
fn voice(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, values: &[f32], colors: [Color32; 2]) {
    let (painter, response) = table.graph("Shift", PICTURE_H, Sense::drag());
    let rect = response.rect;
    frequency_grid(&painter, rect);
    let plot = Rect::from_min_max(rect.min + vec2(0.0, 24.0), rect.max - vec2(0.0, 14.0));
    let to_y = |db: f32| plot.bottom() - ((db + 48.0) / 48.0).clamp(0.0, 1.0) * plot.height();
    let ratio = |st: f64| 2f32.powf(st as f32 / 12.0);
    let grain = values[p::MODE].round() as usize == p::GRAINS;
    let pitch = values[p::SEMITONES] + values[p::CENTS] / 100.0;
    let (keep, formants) = if grain { (0.0, 0.0) } else { (values[p::KEEP] as f64, values[p::FORMANTS] as f64) };
    let sides = p::shifts(pitch as f64, values[p::DETUNE] as f64, keep, formants);
    let envelope = |by: f32| -> Vec<Pos2> { (0..=160).map(|i| rect.left() + i as f32 / 160.0 * rect.width()).map(|x| pos2(x, to_y(level(x_hz(rect, x), by)))).collect() };
    let draw = |[pitch, formant]: [f64; 2], shade: Color32, width: f32| {
        for hz in (1..=PARTIALS).map(|k| k as f32 * NOTE * ratio(pitch)).filter(|hz| (20.0..20000.0).contains(hz)) {
            let x = log_x(rect, hz);
            painter.line_segment([pos2(x, plot.bottom()), pos2(x, to_y(level(hz, ratio(formant))))], Stroke::new(width, shade));
        }
        painter.add(Shape::line(envelope(ratio(formant)), Stroke::new(width, shade.gamma_multiply(0.6))));
    };
    draw([0.0; 2], theme::text_dim().gamma_multiply(0.5), 1.0);
    if sides[0] != sides[1] {
        draw(sides[1], colors[1].gamma_multiply(0.8), 1.5);
    }
    draw(sides[0], colors[0], 1.5);
    let [note, first] = [NOTE * ratio(pitch as f64), FORMANTS[0].0 * ratio((sides[0][1] + sides[1][1]) * 0.5)];
    let mut list = vec![Handle::new(p::SEMITONES, "Semitones", pos2(log_x(rect, note), to_y(level(note, first / FORMANTS[0].0))), theme::text())];
    if !grain {
        list.push(Handle::new(p::FORMANTS, "Formants", pos2(log_x(rect, first), to_y(0.0)), theme::text()));
    }
    if let Some((index, pos)) = handles(&painter, &response, &list).dragged() {
        let hz = x_hz(rect, pos.x);
        if index == p::SEMITONES {
            // By whole semitones; the Cents and the knob are for between them.
            set(track, device, index, (12.0 * (hz / NOTE).log2()).round().clamp(-p::FURTHEST, p::FURTHEST));
        } else {
            let along = first / ratio(formants);
            set(track, device, index, (12.0 * (hz / along).log2()).clamp(-12.0, 12.0));
        }
        session.action_label = Some(NAME.into());
    }
    let corner = |align: Align2, text: String| painter.text(align.pos_in_rect(&rect.shrink2(vec2(6.0, 4.0))), align, text, FontId::monospace(10.0), theme::text_dim());
    let note = |st: f32| {
        let nearest = st.round().clamp(0.0, 127.0);
        // Never minus nothing.
        let cents = ((st - nearest) * 100.0).round() + 0.0;
        format!("{} {cents:+.0} ct", note_name(nearest as u8)).replace('-', "−")
    };
    match latest(session, device).map(|probe| probe.pitch).filter(|pitch| pitch[0] > 0.0) {
        // The note heard, and what each side makes of it.
        Some([heard, left, right]) => {
            for (st, shade) in [(heard, theme::text_dim()), (right, colors[1]), (left, colors[0])] {
                let x = log_x(rect, 440.0 * 2f32.powf((st - 69.0) / 12.0));
                painter.line_segment([pos2(x, plot.top()), pos2(x, plot.bottom())], Stroke::new(1.0_f32, shade.gamma_multiply(0.7)));
            }
            corner(Align2::LEFT_TOP, format!("{} → {}", note(heard), note((left + right) * 0.5)));
        }
        None => {
            corner(Align2::LEFT_TOP, format!("{} st", moved(pitch)));
        }
    }
    let far = ((sides[0][1] + sides[1][1]) * 0.5) as f32;
    corner(Align2::RIGHT_TOP, if far.abs() < 0.005 { "formants kept".into() } else { format!("formants {} st", moved((far * 10.0).round() / 10.0)) });
}
