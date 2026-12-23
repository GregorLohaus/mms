//! Pitch Correct's editor: the pitch it finds scrolling by against the notes of the scale it pulls
//! to, what it makes of it and the note it pulls it to, and how far it moves it now.

use eframe::egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::duck_editor::Clock;
use super::synth_editor::{knobs, value};
use super::theme;
use super::widgets::{self, Table};
use crate::model::{NOTE_NAMES, ParamTarget, Track, Uid, pattern::note_name, pitch_correct as pc, scale};
use crate::session::Session;

const WIDTH: f32 = 720.0;
const PLOT_H: f32 = 240.0;
const GUTTER: f32 = 44.0;
/// How many semitones the plot spans, top to bottom.
const SPAN: f32 = 14.0;

/// What the lines are, at the end of the heading's row.
fn legend(ui: &mut Ui) {
    for (color, label) in [(theme::accent(), "Corrected"), (theme::text_dim(), "Sung")] {
        widgets::caption_cell_of(ui, color, label);
    }
}

fn target_color() -> Color32 {
    theme::accent().gamma_multiply(0.45)
}

/// A drop-down for the choice parameter `index` among `labels`; picking one is a step of the history.
fn pick(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, index: usize, labels: &[&str], action: &str) {
    let Some(param) = track.param_mut(ParamTarget::Device { device, param: index }) else { return };
    let mut current = param.denormalize(param.value).round() as usize;
    if widgets::Dropdown::new(("pitch_correct", device, index)).show_value(ui, &mut current, labels.iter().enumerate().map(|(i, l)| (i, *l))).changed() {
        param.value = param.normalize(current as f32);
        session.action_label = Some(action.into());
    }
}

/// `song` is the scale's notes at the playhead (a bit for each of the twelve), 0 for none.
pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, song: u16) {
    table.set_width(WIDTH);
    let playhead = session.transport.playhead;
    let (scale, root) = (value(track, device, pc::SCALE, playhead).round().max(0.0) as usize, value(track, device, pc::ROOT, playhead).round().max(0.0) as usize);
    table.row("Scale", |ui| pick(ui, track, device, session, pc::SCALE, &scale::choices(), "Pitch Correct Scale"));
    if scale >= 2 {
        table.row("Root", |ui| pick(ui, track, device, session, pc::ROOT, &NOTE_NAMES, "Pitch Correct Root"));
    }
    table.heading_with("Pitch", |ui| widgets::at_end(ui, legend));
    plot(table, device, session, scale::mask(scale, root, song));
    knobs(table, track, device, session, theme::accent(), &[(pc::SPEED, "Speed"), (pc::HUMANIZE, "Humanize"), (pc::TOLERANCE, "Tolerance"), (pc::AMOUNT, "Amount"), (pc::MIX, "Mix")]);
    table.note(
        "The band under the lines is the note each pitch is pulled to. A held note is pulled onto the nearest note of the scale over the Speed, once it has stayed within the Tolerance for a third of the Humanize time, or on average for all of it (one with a vibrato); vibrato and slides faster than that are kept around it. Song follows the song's scale where it is set (all twelve notes where it isn't). Speed and Humanize at 0 snap every pitch to its note",
    );
}

/// A column of the plot: the pitch sung, what it was made, and the note it was pulled to, as MIDI
/// note numbers (none where nothing in it had a pitch).
#[derive(Clone, Copy)]
struct Column {
    sung: f32,
    out: f32,
    target: f32,
}

/// The pitch sung and made scrolling by over the scale's notes, the note each is pulled to under it,
/// and how far it moves the pitch now in the corner.
fn plot(table: &mut Table<'_>, device: Uid, session: &Session, mask: u16) {
    let (history, playing) = (session.probes.get(&device), session.hearing(device));
    let seen = session.probes_seen.get(&device).copied().unwrap_or(0);
    let (painter, graph) = table.graph("Pitch", PLOT_H, Sense::hover());
    let (ui, whole) = (table.ui(), graph.rect);
    let gutter = Rect::from_min_max(whole.min, pos2(whole.left() + GUTTER, whole.bottom()));
    let rect = Rect::from_min_max(pos2(gutter.right(), whole.top()), whole.max).shrink2(vec2(0.0, 6.0));
    let id = ui.id().with(("pitch_plot", device));
    let (mut clock, mut centre): (Clock, Option<f32>) = ui.data(|d| d.get_temp(id)).unwrap_or_default();

    // Columns hold a fixed number of probes counted from the very first one, so a column's contents
    // never change as the picture scrolls (as the scope's do).
    let px = 1.0 / ui.ctx().pixels_per_point();
    let columns = super::waveform::columns_for(&painter, rect);
    let per = (crate::audio::PROBE_HISTORY / columns).max(1) as u64;
    let mut found: Vec<Option<Column>> = Vec::with_capacity(columns + 1);
    let mut shift = 0.0;
    if let Some(history) = history.filter(|h| !h.is_empty()) {
        let position = clock.advance(seen, ui.input(|i| i.time), playing);
        let oldest = seen.saturating_sub(history.len() as u64);
        let end = position / per as f64;
        shift = end.fract() as f32 * px;
        let last = end.floor() as i64;
        for c in 0..=columns as i64 {
            let b = last - columns as i64 + c;
            let (a, z) = ((b.max(0) as u64 * per).max(oldest), ((b + 1).max(0) as u64 * per).min(seen).min(position.ceil() as u64));
            if b < 0 || z <= a {
                found.push(None);
                continue;
            }
            let voiced: Vec<[f32; 3]> = history.range((a - oldest) as usize..(z - oldest) as usize).map(|p| p.pitch).filter(|p| p[0] > 0.0).collect();
            let n = voiced.len() as f32;
            found.push((n * 2.0 >= (z - a) as f32 && n > 0.0).then(|| Column {
                sung: voiced.iter().map(|p| p[0]).sum::<f32>() / n,
                out: voiced.iter().map(|p| p[1]).sum::<f32>() / n,
                target: voiced.last().map_or(0.0, |p| p[2]),
            }));
        }
        // The plot follows the voice: centred on what was sung in view, moving there smoothly.
        let sung: Vec<f32> = found.iter().flatten().map(|c| c.sung).collect();
        if !sung.is_empty() {
            let mean = sung.iter().sum::<f32>() / sung.len() as f32;
            let k = (ui.input(|i| i.stable_dt) * 4.0).min(1.0);
            centre = Some(centre.map_or(mean, |c| c + (mean - c) * k));
        }
    }
    ui.data_mut(|d| d.insert_temp(id, (clock, centre)));
    // Middle C's octave until something was sung.
    let centre_now = centre.unwrap_or(60.0);
    let (low, high) = (centre_now - SPAN * 0.5, centre_now + SPAN * 0.5);
    let y = |note: f32| rect.bottom() - (note - low) / (high - low) * rect.height();

    // A row for each note: the scale's drawn and named, the others faint.
    painter.rect_filled(whole, 0.0, theme::lane());
    painter.rect_filled(gutter, 0.0, theme::panel());
    for note in low.ceil() as i32..=high.floor() as i32 {
        let at = y(note as f32).round() + 0.5;
        let named = mask & 1 << note.rem_euclid(12) != 0;
        let color = if named { theme::grid_beat() } else { theme::grid_sub() };
        painter.hline(rect.x_range(), at, Stroke::new(1.0_f32, color));
        if named && (0..128).contains(&note) {
            painter.text(pos2(gutter.right() - 6.0, at), Align2::RIGHT_CENTER, note_name(note as u8), FontId::monospace(10.0), theme::text_dim());
        }
    }
    if found.iter().all(Option::is_none) {
        widgets::placeholder(&painter, rect, "Play the song or sing into it to see the pitch it finds and where it puts it");
        return;
    }

    let clipped = painter.with_clip_rect(rect);
    let x = |c: usize| rect.left() - shift + (c as f32 + 0.5) * px;
    // Runs of columns with a pitch, each drawn as a line of its own.
    let runs = |f: &dyn Fn(&Column) -> f32| {
        let mut runs: Vec<Vec<Pos2>> = vec![Vec::new()];
        for (c, column) in found.iter().enumerate() {
            match column {
                Some(column) => runs.last_mut().unwrap().push(pos2(x(c), y(f(column)))),
                None if !runs.last().unwrap().is_empty() => runs.push(Vec::new()),
                None => {}
            }
        }
        runs.into_iter().filter(|r| r.len() > 1)
    };
    for run in runs(&|c| c.target) {
        clipped.add(Shape::line(run, Stroke::new(7.0_f32, target_color())));
    }
    for run in runs(&|c| c.sung) {
        clipped.add(Shape::line(run, Stroke::new(1.2_f32, theme::text_dim())));
    }
    for run in runs(&|c| c.out) {
        clipped.add(Shape::line(run, Stroke::new(1.8_f32, theme::accent())));
    }
    painter.vline(rect.right(), rect.y_range(), Stroke::new(1.0_f32, theme::playhead().gamma_multiply(0.5)));
    if playing {
        ui.ctx().request_repaint();
    }

    // How far it moves the pitch now, and onto what.
    let now = history.and_then(|h| h.back()).map(|p| p.pitch).filter(|p| p[0] > 0.0 && playing);
    let (text, color) = match now {
        Some([sung, out, target]) => (format!("{:+.0} ct  {}", (out - sung) * 100.0, note_name(target.round().clamp(0.0, 127.0) as u8)), theme::text()),
        None => ("no pitch".to_string(), theme::text_dim()),
    };
    painter.text(whole.right_top() + vec2(-10.0, 8.0), Align2::RIGHT_TOP, text, FontId::monospace(11.0), color);
}
