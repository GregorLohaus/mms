//! A track's input and when it is heard, as cells its header in the arranger and its strip in the
//! mixer show: the same choices in both.

use eframe::egui::{Rect, Ui};

use super::{sources, widgets};
use crate::audio::Inputs;
use crate::model::{Monitor, Project, TrackInput};

/// The cell picking the input of the track at `index` at `input`, and the one picking when it is heard
/// at `monitor`.
pub fn cells(ui: &mut Ui, input: Rect, monitor: Rect, project: &mut Project, index: usize, inputs: Option<&Inputs>) {
    let (channels, system) = inputs.map_or((0, false), |i| (if i.device.is_some() { i.channels } else { 0 }, i.system.is_ok()));
    let mut choices = TrackInput::choices(channels, system);
    let (id, current) = (project.tracks[index].id, project.tracks[index].input);
    let source = if let TrackInput::Source(source) = current { Some(source) } else { None };
    let names = source.map(|s| project.source_names(s));
    // One this computer hasn't (the project came from another): kept, to be put back.
    if source.is_none() && !choices.contains(&current) {
        choices.push(current);
    }
    let mut picked = current;
    let label = names.as_ref().map_or_else(|| current.label(), |names| sources::short(names));
    let response = widgets::Dropdown::new(("track_input", id)).picks_on_enter().show_in(ui, input, &label, |ui| {
        for choice in choices {
            widgets::menu_value(ui, &mut picked, choice, choice.label());
        }
        let tracks = project.input_sources(index);
        if !tracks.is_empty() {
            widgets::menu_heading(ui, "From a Track");
            if let Some(source) = sources::rows(ui, &tracks, source) {
                picked = TrackInput::Source(source);
            }
        }
    });
    if picked != current {
        // What is offered can be had.
        let _ = project.set_input(index, picked);
    }
    let why = inputs.and_then(|i| match (&i.error, &i.system) {
        (Some(e), _) => Some(e.clone()),
        (None, Err(e)) if !system => Some(format!("System Audio: {e}")),
        _ => None,
    });
    let from = names.map(|names| format!("From {}", names.join(" › ")));
    let says: Vec<String> = std::iter::once("What the track records and monitors".to_string()).chain(from).chain(why).collect();
    response.on_hover_text(says.join("\n"));
    let current = &mut project.tracks[index].monitor;
    widgets::Dropdown::new(("track_monitor", id))
        .show_in(ui, monitor, &format!("Monitor {}", current.label()), |ui| {
            for m in Monitor::ALL {
                widgets::menu_value(ui, current, m, m.label());
            }
        })
        .on_hover_text("When the input is heard through the track: Auto while armed, unless the song plays without recording; In always; Off never");
}
