//! Editors for the note effects. Each has its parameters and, moving on as they play, the notes that
//! lately went into it and came out; one with more to show or set has a body of its own in `body`.

use eframe::egui::{self, Rect, Sense};

use super::synth_editor::{combo, knobs};
use super::widgets::Table;
use super::{theme, widgets};
use crate::audio::note_fx::Flow;
use crate::model::{Track, Uid};
use crate::session::Session;

const WIDTH: f32 = 640.0;
const FLOW_H: f32 = 120.0;

/// `scale` is the song's notes at the playhead (a bit for each of the twelve), 0 for none.
pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, name: &str, scale: u16) {
    match name {
        "Chord" => super::chord_editor::body(table, track, device, session, scale),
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
    fn notes_lie_on_rows_of_their_own_inside_the_picture() {
        let rect = Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(300.0, 120.0));
        for (low, high) in [(60, 60), (60, 67), (24, 100)] {
            let y = rows(rect, low, high);
            assert!(y(low).max <= rect.bottom() && y(high).min >= rect.top() - 2.0, "{low} to {high}: {:?} {:?}", y(low), y(high));
            assert!(low == high || y(low).min > y(high).max - 2.5, "the higher above the lower");
        }
    }
}
