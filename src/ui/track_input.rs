//! A track's input and when it is heard, as cells its header in the arranger and its strip in the
//! mixer show: the same choices in both.

use eframe::egui::{Rect, Ui};

use super::widgets;
use crate::audio::Inputs;
use crate::model::{Monitor, Track, TrackInput};

/// The cell picking `track`'s input at `input`, and the one picking when it is heard at `monitor`.
pub fn cells(ui: &mut Ui, input: Rect, monitor: Rect, track: &mut Track, inputs: Option<&Inputs>) {
    let (channels, system) = inputs.map_or((0, false), |i| (if i.device.is_some() { i.channels } else { 0 }, i.system.is_ok()));
    let mut choices = TrackInput::choices(channels, system);
    // One this computer hasn't (the project came from another): kept, to be put back.
    if !choices.contains(&track.input) {
        choices.push(track.input);
    }
    let id = track.id;
    let current = &mut track.input;
    let response = widgets::Dropdown::new(("track_input", id)).picks_on_enter().show_in(ui, input, &current.label(), |ui| {
        for choice in choices {
            widgets::menu_value(ui, current, choice, choice.label());
        }
    });
    let why = inputs.and_then(|i| match (&i.error, &i.system) {
        (Some(e), _) => Some(e.clone()),
        (None, Err(e)) if !system => Some(format!("System Audio: {e}")),
        _ => None,
    });
    response.on_hover_text(match why {
        Some(why) => format!("What the track records and monitors\n{why}"),
        None => "What the track records and monitors".into(),
    });
    let current = &mut track.monitor;
    widgets::Dropdown::new(("track_monitor", id))
        .show_in(ui, monitor, &format!("Monitor {}", current.label()), |ui| {
            for m in Monitor::ALL {
                widgets::menu_value(ui, current, m, m.label());
            }
        })
        .on_hover_text("When the input is heard through the track: Auto while armed, unless the song plays without recording; In always; Off never");
}
