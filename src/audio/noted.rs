//! The notes a track's note effects make, listened to in place of its instrument: what a Script's
//! notes are written into a clip from.

use std::sync::{Arc, Mutex, PoisonError};

use super::dsp::{Block, Context, NoteOn, PluginProcessor, Processor};
use super::offline::Offline;
use super::snapshot;
use crate::model::{Device, DeviceKind, Note, Project, Uid};

const RATE: f32 = 48000.0;
/// The most notes written down: a clip of more is nothing to edit.
pub const MOST: usize = 20_000;

/// Writes down what it is given to play.
struct Listener(Arc<Mutex<Vec<NoteOn>>>);

impl PluginProcessor for Listener {
    fn process(&mut self, ctx: &Context, notes: &[NoteOn], _params: &[f32], _buf: &mut Block, _key: Option<&Block>) {
        let mut heard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        heard.extend(notes.iter().map(|n| NoteOn { beat: n.beat.max(ctx.beat), ..*n }));
    }

    fn release_all(&mut self) {}

    fn stop(&mut self) {}
}

/// What comes out of the note effect `device` as the song plays from `start` to `end`, as it is
/// written: each note from `start` on.
pub fn notes(project: &Project, device: Uid, start: f64, end: f64) -> Vec<Note> {
    let mut p = project.clone();
    let Some(on) = p.track_of_device(device).map(|t| t.id) else { return Vec::new() };
    p.tracks.retain(|t| t.id == on);
    p.master.devices.clear();
    let ear = p.new_id();
    let Some(track) = p.tracks.first_mut() else { return Vec::new() };
    (track.parent, track.mute, track.solo) = (None, false, false);
    track.sends.clear();
    let at = track.devices.iter().position(|d| d.id == device).unwrap_or(0);
    track.devices.truncate(at + 1);
    track.devices.retain(|d| d.kind == DeviceKind::NoteFx);
    track.devices.extend(Device::create("Organ", ear));
    let mut snapshot = snapshot::build(&p, false, None, RATE, &mut Default::default(), None, None, &mut Default::default());
    let heard: Arc<Mutex<Vec<NoteOn>>> = Default::default();
    if let Some(slot) = snapshot.tracks.iter_mut().flat_map(|t| &mut t.devices).find(|s| s.id == ear) {
        slot.processor = Some(Processor::Plugin(Box::new(Listener(heard.clone()))));
    }
    let mut left = (p.beats_to_seconds(end - start) * RATE as f64).ceil() as usize;
    let mut engine = Offline::aside(snapshot, RATE, start);
    let mut out = vec![0f32; 1024 * 2];
    while left > 0 && heard.lock().unwrap_or_else(PoisonError::into_inner).len() < 2 * MOST {
        let n = left.min(1024);
        engine.render(&mut out[..n * 2]);
        left -= n;
    }
    let swing = crate::model::Swing::new(&project.sections);
    let mut notes: Vec<NoteOn> = Vec::new();
    for n in heard.lock().unwrap_or_else(PoisonError::into_inner).iter() {
        if n.is_off() {
            notes.iter_mut().filter(|o| o.pitch == n.pitch && o.end > n.beat && n.ends(o.end)).for_each(|o| o.end = n.beat);
        } else if n.beat < end - 1e-6 {
            notes.push(*n);
        }
    }
    let written = |beat: f64| swing.written(beat.min(end)) - start;
    notes.iter().take(MOST).map(|n| Note::new(n.pitch, written(n.beat).max(0.0), (written(n.end) - written(n.beat)).max(1.0 / 64.0), n.velocity)).collect()
}
