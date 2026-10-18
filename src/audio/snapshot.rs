use std::collections::HashSet;

use std::sync::Arc;

use super::dsp::{self, Block, NoteOn, Processor};
use super::stretch::{self, Stretcher};
use crate::audio_data::AudioBuffer;
use crate::media_cache::MediaCache;
use crate::plugin::PluginHost;
use crate::model::{AutomationLane, ClipContent, Param, ParamTarget, Project, StretchMode, Track, Uid, WarpMarker, warp_beat};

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

pub struct Region {
    pub id: Uid,
    pub mode: StretchMode,
    pub start: f64,
    pub end: f64,
    pub offset: f64,
    pub gain: f32,
    pub markers: Vec<WarpMarker>,
    pub slices: Vec<(f64, f64, f64)>,
    pub buffer: Arc<AudioBuffer>,
    pub stretcher: Option<Box<dyn Stretcher>>,
}

pub struct TrackSnapshot {
    pub id: Uid,
    pub regions: Vec<Region>,
    pub notes: Vec<(f64, NoteOn)>,
    pub devices: Vec<DeviceSlot>,
    pub volume: ParamSource,
    pub pan: ParamSource,
    pub audible: bool,
    pub state: TrackState,
}

pub struct Snapshot {
    pub tempo: f64,
    pub beats_per_bar: u32,
    pub metronome: bool,
    pub loop_range: (f64, f64),
    pub looping: bool,
    pub tracks: Vec<TrackSnapshot>,
    pub master: TrackSnapshot,
}

impl Snapshot {
    pub fn empty() -> Box<Self> {
        let project = Project::empty();
        let mut known = HashSet::new();
        build(&project, false, None, 48000.0, &mut known, None, None, &mut HashSet::new())
    }
}

fn notes(track: &Track, silent: Option<Uid>) -> Vec<(f64, NoteOn)> {
    let mut events = Vec::new();
    for clip in track.clips.iter().filter(|c| !c.muted && Some(c.id) != silent) {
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

pub type RegionKey = (Uid, StretchMode);

struct Builder<'a> {
    sample_rate: f32,
    tempo: f64,
    previous: HashSet<Uid>,
    known: &'a mut HashSet<Uid>,
    plugins: Option<&'a mut PluginHost>,
    media: Option<&'a mut MediaCache>,
    previous_regions: HashSet<RegionKey>,
    regions: &'a mut HashSet<RegionKey>,
    silent: Option<Uid>,
}

fn regions(track: &Track, b: &mut Builder) -> Vec<Region> {
    let Some(media) = b.media.as_deref_mut() else { return Vec::new() };
    let spb = 60.0 / b.tempo;
    let samples_per_beat = b.sample_rate as f64 * spb;
    let mut out = Vec::new();
    for clip in track.clips.iter().filter(|c| !c.muted) {
        let m = match &clip.content {
            ClipContent::Audio(m) | ClipContent::Video(m) => m,
            ClipContent::Midi(_) => continue,
        };
        let Some(path) = m.path.as_deref() else { continue };
        let Some(buffer) = media.audio(path) else { continue };
        let mode = m.stretch;
        let warped = m.warped();
        let markers = if warped { m.markers.clone() } else { Vec::new() };
        let rate = buffer.rate as f64;
        let beat_of = |source: f64| if warped { warp_beat(&markers, source, spb) } else { source / spb };
        let slices = if mode == StretchMode::Beats {
            let mut cuts: Vec<f64> = match media.transients(path) {
                Some(t) if !t.is_empty() => t.as_ref().clone(),
                _ => markers.iter().map(|w| w.source).collect(),
            };
            cuts.push(0.0);
            cuts.retain(|t| *t >= 0.0 && *t < buffer.duration());
            cuts.sort_by(f64::total_cmp);
            cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
            cuts.iter()
                .enumerate()
                .map(|(i, &t)| {
                    let end = cuts.get(i + 1).copied().unwrap_or(buffer.duration());
                    ((beat_of(t) - clip.offset) * samples_per_beat, t * rate, end * rate)
                })
                .collect()
        } else {
            Vec::new()
        };
        let key = (clip.id, mode);
        let stretcher = if b.previous_regions.contains(&key) { None } else { Some(stretch::create(mode)) };
        b.regions.insert(key);
        out.push(Region {
            id: clip.id,
            mode,
            start: clip.start,
            end: clip.end(),
            offset: clip.offset,
            gain: m.gain,
            markers,
            slices,
            buffer,
            stretcher,
        });
    }
    out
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
        regions: if with_notes { regions(track, b) } else { Vec::new() },
        notes: if with_notes { notes(track, b.silent) } else { Vec::new() },
        devices,
        volume: ParamSource::new(track, ParamTarget::Volume).unwrap(),
        pan: ParamSource::new(track, ParamTarget::Pan).unwrap(),
        audible,
        state: TrackState::default(),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build(
    project: &Project,
    looping: bool,
    silent: Option<Uid>,
    sample_rate: f32,
    known: &mut HashSet<Uid>,
    plugins: Option<&mut PluginHost>,
    media: Option<&mut MediaCache>,
    regions: &mut HashSet<RegionKey>,
) -> Box<Snapshot> {
    let mut b = Builder {
        sample_rate,
        tempo: project.tempo,
        previous: std::mem::take(known),
        known,
        plugins,
        media,
        previous_regions: std::mem::take(regions),
        regions,
        silent,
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
        beats_per_bar: project.beats_per_bar,
        metronome: project.settings.metronome,
        loop_range: project.loop_range,
        looping,
        tracks,
        master,
    })
}
