//! The editor of a Script, an Audio Script and an Instrument Script: what one is written in, the knobs it has, and for notes
//! those that come of it.

use eframe::egui::{self, Sense, Stroke, pos2};

use super::devices::sidechain_row;
use super::synth_editor::{NO_SAMPLE, combo, film_row, knobs, sample_picture};
use super::widgets::Table;
use super::{code_field, theme, widgets};
use crate::model::{KeySources, Track, Uid};
use crate::script::Language;
use crate::script::sound::Node;
use crate::media_cache::MediaCache;
use crate::script::instrument::Slot;
use crate::session::Session;

const WIDTH: f32 = 760.0;
const WAVE_H: f32 = 64.0;

/// `keys` are the sounds an Audio Script can listen to.
pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, keys: &KeySources, media: &mut MediaCache) {
    table.set_width(WIDTH);
    let Some(script) = track.devices.iter().find(|d| d.id == device).and_then(|d| d.script.clone()) else { return };
    let mut to_clip = false;
    let notes = script.language == Language::Notes;
    table.title_with(script.language.device(), "Ctrl Space tells what goes here", |ui| {
        to_clip = notes && widgets::segment(ui, false, "Notes to Clip").on_hover_text("Write what it plays over the time selected, the loop or the next four bars into a clip on its track, and turn it off").clicked();
    });
    if to_clip {
        session.notes_to_clip = Some(device);
    }
    let made = script.language.make(&script.text);
    let problems = made.as_ref().as_ref().err().map_or(&[][..], Vec::as_slice);
    let mut text = script.text.to_string();
    if code_field::show(table, egui::Id::new(("script", device)), script.language, &mut text, problems) {
        track.write_script(device, &text);
        session.action_label = Some("Edit Script".into());
        session.script_written = Some(std::time::Instant::now());
    }
    match problems {
        [] => {
            // The mixer makes up for it; to know why playing through it live lags.
            let late = track.devices.iter().find(|d| d.id == device).map_or(0.0, |d| d.late());
            table.note(if late > 0.0 { format!("Nothing is wrong: this is what plays, {late:.1} ms late, which the other tracks wait for") } else { "Nothing is wrong: this is what plays".into() })
        }
        [first, rest @ ..] => {
            let more = if rest.is_empty() { String::new() } else { format!(" (and {} more)", rest.len()) };
            table.warning(format!("Line {}: {}{more}. What was right before it plays on", first.line, first.text.trim_end_matches('.')))
        }
    };
    let names: Vec<String> = track.devices.iter().find(|d| d.id == device).map_or(Vec::new(), |d| d.params.iter().map(|p| p.name.clone()).collect());
    let said = track.devices.iter().find(|d| d.id == device).and_then(|d| d.script.as_ref()).map(|s| s.said());
    let slots = said.as_ref().and_then(|said| said.as_ref().as_ref().ok()?.instrument()).map_or(&[][..], |plan| &plan.samples);
    samples(table, track, device, slots, session, media);
    // The key a sample was recorded at is beside it.
    let named: Vec<(usize, &str)> = names.iter().map(String::as_str).enumerate().filter(|(i, _)| slots.iter().all(|s| s.root != Some(*i))).collect();
    if !named.is_empty() {
        table.heading("Knobs");
        knobs(table, track, device, session, theme::accent(), &named);
    }
    if notes {
        super::note_fx_editor::flow(table, session.flows.get(&device));
    } else if script.said().as_ref().as_ref().ok().and_then(|said| said.sound()).is_some_and(|plan| plan.parts().any(|(_, n)| *n == Node::Sidechain)) {
        sidechain_row(table, track, device, keys, |_| {});
    }
}

/// The samples an Instrument Script has slots for, two side by side: each with where it sounds, what is
/// in it, and the key that was recorded at.
fn samples(table: &mut Table<'_>, track: &mut Track, device: Uid, slots: &[Slot], session: &mut Session, media: &mut MediaCache) {
    if slots.is_empty() {
        return;
    }
    let color = theme::accent();
    let heads = crate::audio::sampler::heads(device);
    let said = track.devices.iter().find(|d| d.id == device).and_then(|d| d.script.as_ref()).map(|s| s.said());
    // Which slot each part that sounds reads.
    let reads = said.as_ref().and_then(|said| said.as_ref().as_ref().ok()?.instrument()).map_or(&[][..], |plan| &plan.reads);
    let mut loaded = None;
    for (row, pair) in slots.chunks(2).enumerate() {
        table.blocks(pair.len(), |blocks| {
            for (k, of) in pair.iter().enumerate() {
                let slot = row * 2 + k;
                let held = track.devices.iter().find(|d| d.id == device).and_then(|d| d.samples.get(slot).cloned().flatten());
                let path = held.as_ref().and_then(|m| m.path.as_deref());
                let sample = path.and_then(|path| media.sample(path));
                let mut picked = None;
                let block = blocks.block(|table| {
                    table.heading(&of.name);
                    let (painter, graph) = table.graph(&of.name, WAVE_H, Sense::hover());
                    let rect = graph.rect.shrink(2.0);
                    let why = path.map_or(NO_SAMPLE.to_string(), |path| media.sample_error(path).unwrap_or("Loading…".into()));
                    if sample_picture(&painter, rect, sample.as_ref().map(|s| &**s.buffer()), 0.0, color.gamma_multiply(0.8), &why) {
                        let long = sample.as_ref().map_or(1.0, |s| s.buffer().duration()).max(1e-3);
                        for head in heads.iter().filter(|h| reads.get(h.zone as usize).is_some_and(|r| r.slot == slot)) {
                            let x = rect.left() + (head.at as f64 / long) as f32 * rect.width();
                            painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0_f32, theme::text()));
                        }
                    }
                    picked = film_row(table, "Load sample", "A recording or a video to play here, or drop one on it", held.as_ref());
                    if let Some(root) = of.root {
                        table.row("Recorded at", |ui| combo(ui, track, device, root));
                    }
                });
                if let Some(path) = picked.or(widgets::file_drop(&block, color)) {
                    loaded = Some((slot, path));
                }
            }
        });
    }
    if let Some((slot, path)) = loaded
        && let Some(d) = track.devices.iter_mut().find(|d| d.id == device)
        && d.load_script_sample(slot, path)
    {
        session.action_label = Some("Load Sample".into());
    }
    if !heads.is_empty() {
        table.ui().ctx().request_repaint();
    }
}
