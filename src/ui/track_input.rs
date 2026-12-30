//! A track's input and when it is heard, as cells of a table its header in the arranger and its strip in the
//! mixer show: the same choices in both.

use eframe::egui::{Rect, Ui};

use super::{sources, widgets::{self, Table}};
use crate::audio::Inputs;
use crate::model::{Monitor, Project, TrackInput};

/// The two beside one another along `rect`, a track's header in the arranger.
pub fn row(ui: &mut Ui, rect: Rect, project: &mut Project, index: usize, inputs: Option<&Inputs>) {
    widgets::table_in(ui, ("track_input", project.tracks[index].id), rect, |table| beside(table, project, index, inputs));
}

/// The two beside one another as a row of `table`, a lying strip in the mixer.
pub fn beside(table: &mut Table<'_>, project: &mut Project, index: usize, inputs: Option<&Inputs>) {
    table.line(|ui| {
        widgets::columns(ui, 2, |ui, k| match k {
            0 => input(ui, project, index, inputs),
            _ => monitor(ui, project, index),
        });
    });
}

/// One over the other at `rect`'s top, a narrow strip in the mixer.
pub fn rows(ui: &mut Ui, rect: Rect, project: &mut Project, index: usize, inputs: Option<&Inputs>) {
    widgets::table_in(ui, ("track_input", project.tracks[index].id), rect, |table| {
        table.line(|ui| input(ui, project, index, inputs));
        table.line(|ui| monitor(ui, project, index));
    });
}

/// The cell picking the input of the track at `index`.
fn input(ui: &mut Ui, project: &mut Project, index: usize, inputs: Option<&Inputs>) {
    let (channels, system) = inputs.map_or((0, false), |i| (if i.device.is_some() { i.channels } else { 0 }, i.system.is_ok()));
    let mut choices = TrackInput::choices(channels, system, inputs.map_or(&[][..], |i| &i.programs));
    let video = inputs.map(|i| &i.video);
    let mut films = video.map_or_else(Vec::new, |v| TrackInput::video_choices(v.screens, &v.windows));
    let (id, current) = (project.tracks[index].id, project.tracks[index].input);
    let source = if let TrackInput::Source(source) = current { Some(source) } else { None };
    let names = source.map(|s| project.source_names(s));
    // One this computer hasn't (the project came from another): kept, to be put back.
    if source.is_none() && !choices.contains(&current) && !films.contains(&current) {
        if current.is_video() { films.push(current) } else { choices.push(current) }
    }
    let mut picked = current;
    let label = names.as_ref().map_or_else(|| current.label(), |names| sources::short(names));
    let response = widgets::Dropdown::new(("track_input", id)).picks_on_enter().show_small(ui, &label, |ui| {
        let mut choices = choices.into_iter();
        if let Some(choice) = choices.next() {
            widgets::menu_value(ui, &mut picked, choice, choice.label());
        }
        widgets::menu_heading(ui, "Audio");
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
        widgets::menu_heading(ui, "Video");
        if let Some(why) = video.and_then(|v| v.why_not.as_deref()).filter(|_| films.is_empty()) {
            ui.weak(why);
        }
        for choice in films {
            widgets::menu_value(ui, &mut picked, choice, choice.label());
        }
    });
    if picked != current {
        // What is offered can be had.
        let _ = project.set_input(index, picked);
    }
    let why = inputs.and_then(|i| match (&i.error, &i.system, &i.program_error) {
        _ if current.is_video() => i.video.error(current).map(str::to_owned).or_else(|| i.video.why_not.clone()).or_else(|| i.program_error.clone()),
        (Some(e), ..) => Some(e.clone()),
        (None, _, Some(e)) if matches!(current, TrackInput::Program(_)) => Some(e.clone()),
        (None, Err(e), _) if !system => Some(format!("System Audio: {e}")),
        _ => None,
    });
    let what = match current {
        TrackInput::Screen(_) | TrackInput::Screens => "What the track records and shows: the screen, with what every program but mms plays",
        TrackInput::Window(_) => "What the track records and shows: the window, with what its program plays",
        _ => "What the track records and monitors",
    };
    let from = names.map(|names| format!("From {}", names.join(" › ")));
    let says: Vec<String> = std::iter::once(what.to_string()).chain(from).chain(why).collect();
    response.on_hover_text(says.join("\n"));
}

/// The one picking when it is heard.
fn monitor(ui: &mut Ui, project: &mut Project, index: usize) {
    let track = &mut project.tracks[index];
    let (id, current) = (track.id, &mut track.monitor);
    widgets::Dropdown::new(("track_monitor", id))
        .show_small(ui, &format!("Monitor {}", current.label()), |ui| {
            for m in Monitor::ALL {
                widgets::menu_value(ui, current, m, m.label());
            }
        })
        .on_hover_text("When the input is heard through the track: Auto while armed, unless the song plays without recording; In always; Off never");
}
