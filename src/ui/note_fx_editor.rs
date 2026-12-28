//! Editors for the note effects. Each has its parameters and, moving on as they play, the notes that
//! lately went into it and came out; one with more to show or set has a body of its own in `body`, as
//! the Arpeggiator, which shows what it makes of the keys held over the steps it plays them by.

use eframe::egui::{self, Align2, FontId, Rect, Sense, pos2, vec2};

use super::axis::SongTime;
use super::step_row::{self, Graph, Lane, Shows, Timing, pattern, set_pattern};
use super::synth_editor::{choice, combo, knobs, value};
use super::widgets::Table;
use super::{theme, widgets};
use crate::audio::arp::{Key, Line, Settings};
use crate::audio::note_fx::Flow;
use crate::model::pattern::{Play, note_name};
use crate::model::{Groove, ParamTarget, Pattern, Step, Track, Uid, arp};
use crate::session::Session;

const WIDTH: f32 = 712.0;
const FLOW_H: f32 = 120.0;
const NOTES_H: f32 = 120.0;

/// `scale` is the song's notes at the playhead (a bit for each of the twelve), 0 for none.
#[allow(clippy::too_many_arguments)]
pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, name: &str, time: &SongTime, tempo: f64, scale: u16, media: &mut crate::media_cache::MediaCache) {
    match name {
        "Arpeggiator" => arpeggiator(table, track, device, session, time),
        "Chord" => super::chord_editor::body(table, track, device, session, scale),
        "Humanize" => super::humanize_editor::body(table, track, device, session, tempo),
        "Strum" => super::strum_editor::body(table, track, device, session, tempo),
        "Note Echo" => super::note_echo_editor::body(table, track, device, session, tempo, scale),
        "Script" => super::script_editor::body(table, track, device, session, &Default::default(), media),
        "Velocity" => super::velocity_editor::body(table, track, device, session),
        name => {
            table.set_width(WIDTH);
            params(table, track, device, session, name);
            flow(table, session.flows.get(&device));
        }
    }
}

/// Its parameters as they are: a choice from a few in a row of its own, the rest as knobs.
fn params(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, name: &str) {
    let Some(d) = track.devices.iter().find(|d| d.id == device) else { return };
    let named: Vec<(usize, String, usize)> = d.params.iter().enumerate().map(|(i, p)| (i, p.name.clone(), p.labels.len())).collect();
    table.heading(name);
    for (i, name, _) in named.iter().filter(|(.., labels)| *labels > 0) {
        table.row(name, |ui| combo(ui, track, device, *i));
    }
    let turned: Vec<(usize, &str)> = named.iter().filter(|(.., labels)| *labels == 0).map(|(i, name, _)| (*i, name.as_str())).collect();
    if !turned.is_empty() {
        knobs(table, track, device, session, theme::accent(), &turned);
    }
}

/// The notes that lately went into the device and, brighter, what came out of it, up to now at the
/// right.
pub(super) fn flow(table: &mut Table<'_>, flow: Option<&Flow>) {
    table.title("Notes", "what goes in, outlined, and what comes out, filled");
    let (painter, response) = table.graph("Notes", FLOW_H, Sense::hover());
    let rect = response.rect;
    let Some(flow) = flow.filter(|f| f.live() && !f.notes.is_empty()) else {
        widgets::placeholder(&painter, rect, "Play the track, or keys into it, to see its notes");
        return;
    };
    let (low, high) = flow.notes.iter().fold((127, 0), |(low, high), (_, n)| (n.pitch.min(low), n.pitch.max(high)));
    let y = rows(rect, low, high);
    let x = |beat: f64| egui::remap(beat, flow.now - Flow::BEATS..=flow.now, rect.left() as f64..=rect.right() as f64) as f32;
    for (out, note) in &flow.notes {
        let bar = Rect::from_x_y_ranges(x(note.beat)..=x(note.end.min(flow.now)).max(x(note.beat) + 2.0), y(note.pitch));
        if *out {
            painter.rect_filled(bar, 1.0, theme::accent().gamma_multiply(0.35 + 0.65 * note.velocity.min(1.0)));
        } else {
            painter.rect_stroke(bar, 1.0, egui::Stroke::new(1.0_f32, theme::text_dim()), egui::StrokeKind::Inside);
        }
    }
}

/// Where each pitch from `low` to `high` is down `rect`, an octave at least across it.
fn rows(rect: Rect, low: u8, high: u8) -> impl Fn(u8) -> egui::Rangef {
    let spare = 12i32.saturating_sub((high - low) as i32).max(0);
    let low = low as i32 - spare / 2 - 1;
    let count = high as i32 + spare - spare / 2 + 1 - low + 1;
    let height = rect.height() / count as f32;
    move |pitch| {
        let bottom = rect.bottom() - (pitch as i32 - low) as f32 * height;
        egui::Rangef::new(bottom - height.max(3.0) + 0.5, bottom - 0.5)
    }
}

const LANES: [Lane; 5] = [
    Lane { name: "On", shows: Shows::Dot },
    Lane { name: "Tie", shows: Shows::Dot },
    Lane { name: "Velocity", shows: Shows::Bar { low: 0, high: Step::HARDEST as i32, from: 0, rest: 100, every: 5, text: |v| format!("{v}") } },
    Lane { name: "Ratchet", shows: Shows::Bar { low: 0, high: Step::MOST_RATCHET as i32, from: 0, rest: 1, every: 1, text: |v| format!("×{v}") } },
    Lane { name: "Transpose", shows: Shows::Bar { low: -Step::FURTHEST, high: Step::FURTHEST, from: 0, rest: 0, every: 1, text: |v| format!("{v:+}") } },
];

fn arpeggiator(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, time: &SongTime) {
    table.set_width(WIDTH);
    let Some(mut p) = pattern(track, device) else { return };
    let (color, seq) = (theme::accent(), theme::clip_loop());
    let playhead = session.transport.playhead;
    let at = |track: &Track, i: usize| value(track, device, i, playhead).round().max(0.0) as usize;
    let way = at(track, arp::PATTERN).min(arp::PATTERNS.len() - 1);
    table.title("Pattern", arp::ABOUT[way]);
    // Those that climb, and the others.
    let (climbing, others) = arp::PATTERNS.split_at(arp::CONVERGE);
    for (first, names) in [(0, climbing), (climbing.len(), others)] {
        if let Some(i) = table.choices(names, way.checked_sub(first))
            && let Some(param) = track.param_mut(ParamTarget::Device { device, param: arp::PATTERN })
        {
            param.value = param.normalize((first + i) as f32);
        }
    }
    table.row("Octaves", |ui| {
        choice(ui, track, device, arp::ORDER, &arp::ORDERS, color);
        widgets::explain_cell(ui, arp::ORDERS_ABOUT[at(track, arp::ORDER).min(arp::ORDERS_ABOUT.len() - 1)]);
    });
    table.row("Restart", |ui| {
        choice(ui, track, device, arp::RESTART, &arp::RESTARTS, color);
        widgets::explain_cell(ui, arp::RESTARTS_ABOUT[at(track, arp::RESTART).min(arp::RESTARTS_ABOUT.len() - 1)]);
    });
    table.row("Hold", |ui| {
        choice(ui, track, device, arp::HOLD, &["Off", "On"], color);
        widgets::explain_cell(ui, if at(track, arp::HOLD) > 0 { "Keys play on once let go, until the next ones are pressed" } else { "Keys play while they are held" });
    });
    knobs(table, track, device, session, color, &[(arp::RATE, "Rate"), (arp::FEEL, "Feel"), (arp::SWING, "Swing"), (arp::GATE, "Gate"), (arp::OCTAVES, "Octaves"), (arp::REPEATS, "Repeats")]);
    table.heading_with("Steps", |ui| {
        step_row::tools(ui, &mut p, seq, session);
        if widgets::segment(ui, false, "Random").on_hover_text("New steps: some rests, ties, ratchets and jumps, each as hard as it falls").clicked() {
            p.vary(crate::model::pattern::fresh_seed());
        }
        if widgets::segment(ui, false, "Clear").on_hover_text("Every step the same again: on, as hard as its key, once and as high").clicked() {
            p = Pattern { length: p.length, ..Pattern::even() };
        }
    });
    let params: Vec<f32> = (0..=arp::RESTART).map(|i| value(track, device, i, playhead)).collect();
    let settings = Settings::read(&params);
    let own = Groove { origin: 0.0, unit: settings.step, amount: settings.swing };
    let graph = Graph::new(table, NOTES_H, &LANES, &Timing { song: time, at: playhead, count: p.length, beats: settings.step, own });
    // The keys held now; with none, a chord to show what it would do.
    let view = session.flows.get(&device).filter(|f| f.live()).and_then(|f| f.arpeggio);
    let keys: Vec<Key> = match &view {
        Some(v) => v.keys().collect(),
        None => [60, 64, 67].map(|pitch| Key::shown(pitch, 0.8)).into(),
    };
    let place = view.map_or(0.0, |v| v.place.max(0.0));
    let steps = p.length as i64;
    let pass = (place as i64).div_euclid(steps) * steps;
    graph.lines(view.map(|_| (place as i64 - pass) as usize));
    let score = Line::new(&settings, &p, &keys, view.map_or(1, |v| v.seed));
    score_picture(&graph, &score, pass, steps, view.is_some());
    for edit in graph.lanes(|lane, i| {
        let s = &p.steps[i];
        match lane {
            0 => (s.play == Play::Note) as i32,
            1 => (s.play == Play::Tie) as i32,
            2 => s.velocity as i32,
            3 => s.ratchet as i32,
            _ => s.semitones(),
        }
    }) {
        let step = &mut p.steps[edit.step];
        match edit.lane {
            0 => step.play = if edit.value != 0 { Play::Note } else { Play::Rest },
            1 => step.play = if edit.value != 0 { Play::Tie } else { Play::Note },
            2 => step.velocity = edit.value.clamp(1, Step::HARDEST as i32) as u8,
            3 => step.ratchet = edit.value.clamp(1, Step::MOST_RATCHET as i32) as u8,
            _ => step.set_semitones(edit.value),
        }
    }
    set_pattern(track, device, session, p);
    table.explain("Drag across a lane to draw its steps, double-click a bar to put it back. A rest leaves no note of the pattern out; a tie holds the note before on; a ratchet strikes it again within its step.");
}

/// What the steps from `pass` on play: each note where it is struck and as long as it sounds.
fn score_picture(graph: &Graph<'_>, score: &Line<'_>, pass: i64, steps: i64, live: bool) {
    let area = graph.above.shrink2(vec2(0.0, 4.0));
    let mut notes: Vec<(f64, f64, u8, f32)> = Vec::new();
    for k in (pass..pass + steps).filter(|k| score.head(*k) == Some(*k)) {
        let hits = score.hits(k);
        for hit in 0..hits {
            let (start, end) = score.hit(k, hit, if hit + 1 == hits { score.tied(k) } else { 0 });
            score.notes(k, |pitch, velocity, _| notes.push((start - pass as f64, end - pass as f64, pitch, velocity)));
        }
    }
    let (Some(low), Some(high)) = (notes.iter().map(|n| n.2).min(), notes.iter().map(|n| n.2).max()) else {
        widgets::placeholder(&graph.painter, graph.above, "Every step rests");
        return;
    };
    let y = rows(area, low, high);
    let color = if live { theme::accent() } else { theme::accent().gamma_multiply(0.7) };
    for (start, end, pitch, velocity) in notes {
        // What rings on past the row's end comes round to its start, where it isn't drawn again.
        let bar = Rect::from_x_y_ranges(graph.steps.within(start) + 0.5..=graph.steps.within(end.min(steps as f64)) - 0.5, y(pitch));
        graph.painter.rect_filled(bar, 1.0, color.gamma_multiply(0.35 + 0.65 * velocity));
    }
    let beside = graph.beside();
    for pitch in [low, high] {
        graph.painter.text(pos2(beside.right() - 4.0, y(pitch).center()), Align2::RIGHT_CENTER, note_name(pitch), FontId::proportional(9.0), theme::text_dim());
    }
    let what = if live { "Playing" } else { "On a C major" };
    graph.painter.text(beside.left_center() + vec2(4.0, 0.0), Align2::LEFT_CENTER, what, FontId::proportional(9.5), theme::text_dim());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Device, DeviceKind};

    #[test]
    fn every_note_effect_has_an_editor() {
        for name in Device::catalog(DeviceKind::NoteFx) {
            assert!(crate::ui::synth_editor::has_editor(&Device::create(name, Uid(1)).unwrap()), "{name}");
        }
    }

    #[test]
    fn the_notes_that_went_through_are_drawn_up_to_now() {
        use crate::audio::dsp::NoteOn;
        use crate::audio::note_fx::Seen;
        let mut seen = Flow::default();
        for (beat, pitch) in [(8.0, 60), (9.0, 64), (9.5, 67)] {
            seen.take(Seen::In(NoteOn { beat, ..NoteOn::held(pitch, 0.8) }));
            seen.take(Seen::Out(NoteOn { beat, ..NoteOn::held(pitch + 12, 0.8) }));
            seen.take(Seen::Now(beat, None));
        }
        seen.take(Seen::Now(10.0, None));
        let mut bars = Vec::new();
        for _ in 0..2 {
            let output = egui::Context::default().run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    widgets::table(ui, |table| flow(table, Some(&seen)));
                });
            });
            bars = output.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == theme::accent().gamma_multiply(0.35 + 0.65 * 0.8) => Some(r.rect),
                _ => None,
            }).collect();
        }
        assert_eq!(bars.len(), 3, "{bars:?}");
        assert!(bars.windows(2).all(|w| w[0].left() < w[1].left() && w[0].top() > w[1].top() && w[0].right() == w[1].right()), "{bars:?}");
    }

    #[test]
    fn notes_lie_on_rows_of_their_own_inside_the_picture() {
        let rect = Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(300.0, 120.0));
        for (low, high) in [(60, 60), (60, 67), (24, 100)] {
            let y = rows(rect, low, high);
            assert!(y(low).max <= rect.bottom() && y(high).min >= rect.top() - 2.0, "{low} to {high}: {:?} {:?}", y(low), y(high));
            assert!(low == high || y(low).min > y(high).max - 2.5, "the higher above the lower");
        }
    }
}
