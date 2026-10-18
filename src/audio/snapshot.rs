use std::collections::HashSet;

use super::dsp::{self, Block, NoteOn, Processor};
use crate::plugin::PluginHost;
use crate::model::{AutomationLane, ClipContent, Param, ParamTarget, Project, Track, Uid};

pub struct ParamSource {
    param: Param,
    lane: Option<AutomationLane>,
}

impl ParamSource {
    fn new(track: &Track, target: ParamTarget) -> Option<Self> {
        let param = track.param(target)?.clone();
        let lane = track
            .automation
            .iter()
            .find(|l| l.target == target && !l.points.is_empty())
            .cloned();
        Some(Self { param, lane })
    }

    pub fn at(&self, beat: f64) -> f32 {
        let value = self
            .lane
            .as_ref()
            .and_then(|l| l.value_at(beat))
            .unwrap_or(self.param.value);
        self.param.denormalize(value)
    }
}

pub struct DeviceSlot {
    pub id: Uid,
    pub enabled: bool,
    pub params: Vec<ParamSource>,
    pub values: Vec<f32>,
    pub processor: Option<Processor>,
}

#[derive(Default)]
pub struct TrackState {
    pub gains: [f32; 2],
    pub peak: [f32; 2],
    pub block: Block,
}

pub struct TrackSnapshot {
    pub id: Uid,
    pub notes: Vec<(f64, NoteOn)>,
    pub devices: Vec<DeviceSlot>,
    pub volume: ParamSource,
    pub pan: ParamSource,
    pub audible: bool,
    pub state: TrackState,
}

pub struct Snapshot {
    pub tempo: f64,
    pub loop_range: (f64, f64),
    pub looping: bool,
    pub tracks: Vec<TrackSnapshot>,
    pub master: TrackSnapshot,
}

impl Snapshot {
    pub fn empty() -> Box<Self> {
        let project = Project::empty();
        let mut known = HashSet::new();
        build(&project, false, 48000.0, &mut known, None)
    }
}

fn notes(track: &Track) -> Vec<(f64, NoteOn)> {
    let mut events = Vec::new();
    for clip in track.clips.iter().filter(|c| !c.muted) {
        let ClipContent::Midi(midi) = &clip.content else { continue };
        for note in &midi.notes {
            let rel = note.start - clip.offset;
            if rel < 0.0 || rel >= clip.length {
                continue;
            }
            let end = (rel + note.length).min(clip.length);
            events.push((
                clip.start + rel,
                NoteOn {
                    pitch: note.pitch,
                    velocity: note.velocity,
                    end: clip.start + end,
                },
            ));
        }
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    events
}

struct Builder<'a> {
    sample_rate: f32,
    previous: HashSet<Uid>,
    known: &'a mut HashSet<Uid>,
    plugins: Option<&'a mut PluginHost>,
}

fn track(track: &Track, audible: bool, with_notes: bool, b: &mut Builder) -> TrackSnapshot {
    let devices = track
        .devices
        .iter()
        .filter_map(|d| {
            let processor = if b.previous.contains(&d.id) {
                None
            } else if d.plugin.is_some() {
                Some(Processor::Plugin(b.plugins.as_mut()?.processor(d, b.sample_rate)?))
            } else {
                Some(dsp::create(&d.name, b.sample_rate)?)
            };
            b.known.insert(d.id);
            let params: Vec<ParamSource> = (0..d.params.len())
                .filter_map(|param| ParamSource::new(track, ParamTarget::Device { device: d.id, param }))
                .collect();
            Some(DeviceSlot {
                id: d.id,
                enabled: d.enabled,
                values: vec![0.0; params.len()],
                params,
                processor,
            })
        })
        .collect();
    TrackSnapshot {
        id: track.id,
        notes: if with_notes { notes(track) } else { Vec::new() },
        devices,
        volume: ParamSource::new(track, ParamTarget::Volume).unwrap(),
        pan: ParamSource::new(track, ParamTarget::Pan).unwrap(),
        audible,
        state: TrackState::default(),
    }
}

pub fn build(
    project: &Project,
    looping: bool,
    sample_rate: f32,
    known: &mut HashSet<Uid>,
    plugins: Option<&mut PluginHost>,
) -> Box<Snapshot> {
    let mut b = Builder {
        sample_rate,
        previous: std::mem::take(known),
        known,
        plugins,
    };
    let any_solo = project.tracks.iter().any(|t| t.solo);
    let tracks = project
        .tracks
        .iter()
        .map(|t| {
            let audible = !t.mute && (!any_solo || t.solo);
            track(t, audible, true, &mut b)
        })
        .collect();
    let master = track(&project.master, true, false, &mut b);
    Box::new(Snapshot {
        tempo: project.tempo,
        loop_range: project.loop_range,
        looping,
        tracks,
        master,
    })
}
