//! The Script's editor: what it is written in, the knobs it has, and the notes that come of it.

use eframe::egui;

use super::synth_editor::knobs;
use super::widgets::Table;
use super::{code_field, theme, widgets};
use crate::model::{Track, Uid};
use crate::script;
use crate::session::Session;

const WIDTH: f32 = 760.0;

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    table.set_width(WIDTH);
    let Some(script) = track.devices.iter().find(|d| d.id == device).and_then(|d| d.script.clone()) else { return };
    let mut to_clip = false;
    table.title_with("Script", "Ctrl Space tells what goes here", |ui| {
        to_clip = widgets::segment(ui, false, "Notes to Clip").on_hover_text("Write what it plays over the time selected, the loop or the next four bars into a clip on its track, and turn it off").clicked();
    });
    if to_clip {
        session.notes_to_clip = Some(device);
    }
    let made = script::make(&script.text);
    let problems = made.as_ref().as_ref().err().map_or(&[][..], Vec::as_slice);
    let mut text = script.text.to_string();
    if code_field::show(table, egui::Id::new(("script", device)), &mut text, problems) {
        track.write_script(device, &text);
        session.action_label = Some("Edit Script".into());
        session.script_written = Some(std::time::Instant::now());
    }
    match problems {
        [] => table.note("Nothing is wrong: this is what plays"),
        [first, rest @ ..] => {
            let more = if rest.is_empty() { String::new() } else { format!(" (and {} more)", rest.len()) };
            table.warning(format!("Line {}: {}{more}. What was right before it plays on", first.line, first.text.trim_end_matches('.')))
        }
    };
    let names: Vec<String> = track.devices.iter().find(|d| d.id == device).map_or(Vec::new(), |d| d.params.iter().map(|p| p.name.clone()).collect());
    if !names.is_empty() {
        table.heading("Knobs");
        let named: Vec<(usize, &str)> = names.iter().map(String::as_str).enumerate().collect();
        knobs(table, track, device, session, theme::accent(), &named);
    }
    super::note_fx_editor::flow(table, session.flows.get(&device));
}
