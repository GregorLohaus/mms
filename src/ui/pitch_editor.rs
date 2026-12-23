//! Pitch Correct's editor: the pitch it finds scrolling by against the notes of the scale it pulls
//! to, what it makes of it and the note it pulls it to, and how far it moves it now. The plot of
//! pitches and the rows a scale is picked in are the Harmonizer's too.

use eframe::egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::duck_editor::Clock;
use super::synth_editor::{knobs, value};
use super::theme;
use super::widgets::{self, Table};
use crate::audio::Probe;
use crate::model::{ParamTarget, Track, Uid, pattern::note_name, pitch_correct as pc};
use crate::session::Session;

const WIDTH: f32 = 720.0;
const PLOT_H: f32 = 240.0;
const GUTTER: f32 = 44.0;
/// How many semitones the plot reaches under and over what is sung.
const SPAN: [f32; 2] = [-7.0, 7.0];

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
    if widgets::Dropdown::new(("pitch", device, index)).show_value(ui, &mut current, labels.iter().enumerate().map(|(i, l)| (i, *l))).changed() {
        param.value = param.normalize(current as f32);
        session.action_label = Some(action.into());
    }
}

/// The rows a device picks its scale in, by the parameters `scale` and `root`, `called` what the
/// history says it is. Gives the scale's notes, `song` those of the song's at the playhead (a bit for
/// each of the twelve, 0 for none).
pub(super) fn scale_rows(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, [scale, root]: [usize; 2], called: &str, song: u16) -> u16 {
    let playhead = session.transport.playhead;
    let picked = |track: &Track, index: usize| value(track, device, index, playhead).round().max(0.0) as usize;
    let (in_scale, on) = (picked(track, scale), picked(track, root));
    table.row("Scale", |ui| pick(ui, track, device, session, scale, &pc::scales(), &format!("{called} Scale")));
    if in_scale >= 2 {
        table.row("Root", |ui| pick(ui, track, device, session, root, &pc::roots(), &format!("{called} Root")));
    }
    pc::mask(in_scale, on, song)
}

/// `song` is the scale's notes at the playhead (a bit for each of the twelve), 0 for none.
pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, song: u16) {
    table.set_width(WIDTH);
    let mask = scale_rows(table, track, device, session, [pc::SCALE, pc::ROOT], "Pitch Correct", song);
    table.heading_with("Pitch", |ui| widgets::at_end(ui, legend));
    // The note each pitch is pulled to lies under the pitch sung and what it is made.
    let lines = [
        Line { color: target_color(), width: 7.0, held: true, pitch: &|p| p.pitch[2] },
        Line { color: theme::text_dim(), width: 1.2, held: false, pitch: &|p| p.pitch[0] },
        Line { color: theme::accent(), width: 1.8, held: false, pitch: &|p| p.pitch[1] },
    ];
    // How far it moves the pitch now, and onto what.
    let says = |now: Option<&Probe>| {
        vec![match now.map(|p| p.pitch) {
            Some([sung, out, target]) => (format!("{:+.0} ct  {}", (out - sung) * 100.0, note_name(target.round().clamp(0.0, 127.0) as u8)), theme::text()),
            None => ("no pitch".to_string(), theme::text_dim()),
        }]
    };
    plot(table, device, session, &lines, &Plot { height: PLOT_H, mask, span: SPAN, says: &says, until: &[], waits: "Play the song or sing into it to see the pitch it finds and where it puts it" });
    knobs(table, track, device, session, theme::accent(), &[(pc::SPEED, "Speed"), (pc::HUMANIZE, "Humanize"), (pc::TOLERANCE, "Tolerance"), (pc::AMOUNT, "Amount"), (pc::MIX, "Mix")]);
    table.note(
        "The band under the lines is the note each pitch is pulled to. A held note is pulled onto the nearest note of the scale over the Speed, once it has stayed within the Tolerance for a third of the Humanize time, or on average for all of it (one with a vibrato); vibrato and slides faster than that are kept around it. Song follows the song's scale where it is set (all twelve notes where it isn't). Speed and Humanize at 0 snap every pitch to its note",
    );
}

/// A line of the plot: what pitch of a probe's it goes by, as a MIDI note number between notes (0 for
/// none), and how it is drawn.
pub(super) struct Line<'a> {
    pub color: Color32,
    pub width: f32,
    /// Whether it is a note held, which jumps to the next, and not a pitch that moves there.
    pub held: bool,
    pub pitch: &'a dyn Fn(&Probe) -> f32,
}

/// What the plot shows besides its lines.
pub(super) struct Plot<'a> {
    pub height: f32,
    /// The scale's notes, a bit for each of the twelve.
    pub mask: u16,
    /// How many semitones under and over what is sung it reaches.
    pub span: [f32; 2],
    /// Said in the corner of what is heard now (none for nothing), each in its colour.
    pub says: &'a dyn Fn(Option<&Probe>) -> Vec<(String, Color32)>,
    /// What each line is for a few notes, one after the other, drawn until something is sung, the
    /// notes themselves last; or, empty, what is said there.
    pub until: &'a [Vec<f32>],
    pub waits: &'a str,
}

/// How far apart the names of two notes are at least.
const NAMES_APART: f32 = 11.0;

/// The pitches `lines` go by scrolling by over the scale's notes as the device plays, the last on top.
pub(super) fn plot(table: &mut Table<'_>, device: Uid, session: &Session, lines: &[Line], plot: &Plot) {
    let (history, playing) = (session.probes.get(&device), session.hearing(device));
    let seen = session.probes_seen.get(&device).copied().unwrap_or(0);
    let (painter, graph) = table.graph("Pitch", plot.height, Sense::hover());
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
    let mut found: Vec<Vec<Option<f32>>> = lines.iter().map(|_| Vec::with_capacity(columns + 1)).collect();
    let mut shift = 0.0;
    if let Some(history) = history.filter(|h| !h.is_empty()) {
        let position = clock.advance(seen, ui.input(|i| i.time), playing);
        let oldest = seen.saturating_sub(history.len() as u64);
        let end = position / per as f64;
        shift = end.fract() as f32 * px;
        let last = end.floor() as i64;
        // The plot follows the voice: centred on what was sung in view, moving there smoothly.
        let (mut sung, mut count) = (0.0, 0.0);
        for c in 0..=columns as i64 {
            let b = last - columns as i64 + c;
            let (a, z) = ((b.max(0) as u64 * per).max(oldest), ((b + 1).max(0) as u64 * per).min(seen).min(position.ceil() as u64));
            if b < 0 || z <= a {
                found.iter_mut().for_each(|line| line.push(None));
                continue;
            }
            // What most of a column's probes have a pitch for has one there.
            let read = |held: bool, pitch: &dyn Fn(&Probe) -> f32| {
                let pitches = || history.range((a - oldest) as usize..(z - oldest) as usize).map(pitch).filter(|p| *p > 0.0);
                let n = pitches().count() as f32;
                (n * 2.0 >= (z - a) as f32 && n > 0.0).then(|| if held { pitches().last().unwrap_or(0.0) } else { pitches().sum::<f32>() / n })
            };
            for (line, column) in lines.iter().zip(&mut found) {
                column.push(read(line.held, line.pitch));
            }
            if let Some(pitch) = read(false, &|p| p.pitch[0]) {
                (sung, count) = (sung + pitch, count + 1.0);
            }
        }
        if count > 0.0 {
            let mean = sung / count;
            let k = (ui.input(|i| i.stable_dt) * 4.0).min(1.0);
            centre = Some(centre.map_or(mean, |c| c + (mean - c) * k));
        }
    }
    ui.data_mut(|d| d.insert_temp(id, (clock, centre)));
    let silent = found.iter().flatten().all(Option::is_none);
    // Middle C's octave until something was sung.
    let shown = plot.until.last().filter(|notes| silent && !notes.is_empty()).map(|notes| notes.iter().sum::<f32>() / notes.len() as f32);
    let centre_now = shown.or(centre).unwrap_or(60.0);
    let (low, high) = (centre_now + plot.span[0], centre_now + plot.span[1]);
    let y = |note: f32| rect.bottom() - (note - low) / (high - low) * rect.height();

    // A row for each note: the scale's drawn and named, the others faint.
    painter.rect_filled(whole, 0.0, theme::lane());
    painter.rect_filled(gutter, 0.0, theme::panel());
    let mut named_at = f32::INFINITY;
    for note in low.ceil() as i32..=high.floor() as i32 {
        let at = y(note as f32).round() + 0.5;
        let named = plot.mask & 1 << note.rem_euclid(12) != 0;
        let color = if named { theme::grid_beat() } else { theme::grid_sub() };
        painter.hline(rect.x_range(), at, Stroke::new(1.0_f32, color));
        if named && (0..128).contains(&note) && named_at - at >= NAMES_APART {
            painter.text(pos2(gutter.right() - 6.0, at), Align2::RIGHT_CENTER, note_name(note as u8), FontId::monospace(10.0), theme::text_dim());
            named_at = at;
        }
    }
    let clipped = painter.with_clip_rect(rect);
    if silent {
        for (line, notes) in lines.iter().zip(plot.until) {
            let step = rect.width() / notes.len().max(1) as f32;
            for (k, note) in notes.iter().enumerate().filter(|(_, note)| **note > 0.0) {
                let x = rect.left() + k as f32 * step;
                clipped.hline(x + 5.0..=x + step - 5.0, y(*note), Stroke::new(line.width, line.color.gamma_multiply(0.6)));
            }
        }
        if plot.until.is_empty() {
            widgets::placeholder(&painter, rect, plot.waits);
        } else {
            painter.text(rect.right_bottom() + vec2(-10.0, -4.0), Align2::RIGHT_BOTTOM, plot.waits, FontId::proportional(10.0), theme::text_dim());
        }
        return;
    }

    let x = |c: usize| rect.left() - shift + (c as f32 + 0.5) * px;
    for (line, columns) in lines.iter().zip(&found) {
        // Runs of columns with a pitch, each drawn as a line of its own.
        let mut run: Vec<Pos2> = Vec::new();
        for (c, column) in columns.iter().chain([&None]).enumerate() {
            match column {
                Some(pitch) => run.push(pos2(x(c), y(*pitch))),
                None => {
                    if run.len() > 1 {
                        clipped.add(Shape::line(std::mem::take(&mut run), Stroke::new(line.width, line.color)));
                    }
                    run.clear();
                }
            }
        }
    }
    painter.vline(rect.right(), rect.y_range(), Stroke::new(1.0_f32, theme::playhead().gamma_multiply(0.5)));
    if playing {
        ui.ctx().request_repaint();
    }

    let now = history.and_then(|h| h.back()).filter(|p| p.pitch[0] > 0.0 && playing);
    let mut end = whole.right_top() + vec2(-10.0, 8.0);
    for (text, color) in (plot.says)(now).into_iter().rev() {
        let drawn = painter.text(end, Align2::RIGHT_TOP, text, FontId::monospace(11.0), color);
        end.x = drawn.left() - 10.0;
    }
}
