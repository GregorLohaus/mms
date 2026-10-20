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
    pub instrument: bool,
    pub sidechain: Option<usize>,
    pub key: Block,
    pub samples: Vec<Option<std::sync::Arc<crate::audio_data::AudioBuffer>>>,
    pub params: Vec<ParamSource>,
    pub values: Vec<f32>,
    pub processor: Option<Processor>,
}

#[derive(Default)]
pub struct TrackState {
    pub gains: [f32; 2],
    pub peak: [f32; 2],
    pub block: Block,
    pub bus: Block,
    pub out: Block,
    pub ahead: Option<f64>,
}

pub struct Region {
    pub id: Uid,
    pub piece: usize,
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
    pub group: bool,
    pub dest: Option<usize>,
    pub state: TrackState,
}

pub struct Snapshot {
    pub tempo: f64,
    pub bars: crate::model::Bars,
    pub metronome: bool,
    pub meters: Vec<(f64, u16, f64)>,
    pub order: Vec<usize>,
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

pub type Silent = Option<(Uid, std::sync::Arc<HashSet<u32>>)>;

fn notes(track: &Track, silent: &Silent) -> Vec<(f64, NoteOn)> {
    let mut events = Vec::new();
    for clip in track.clips.iter().filter(|c| !c.muted) {
        let ClipContent::Midi(midi) = &clip.content else { continue };
        let keep = |id: u32| match silent {
            Some((clip_id, kept)) if *clip_id == clip.id => kept.contains(&id),
            _ => true,
        };
        for piece in clip.pieces() {
            let span = piece.end - piece.start;
            for note in midi.notes.iter().filter(|n| keep(n.id)) {
                let rel = note.start - piece.content;
                if rel < 0.0 || rel >= span {
                    continue;
                }
                events.push((
                    piece.start + rel,
                    NoteOn {
                        pitch: note.pitch,
                        velocity: note.velocity,
                        beat: piece.start + rel,
                        end: (piece.start + rel + note.length).min(piece.end),
                    },
                ));
            }
        }
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    events
}

pub type RegionKey = (Uid, usize, StretchMode);

struct Builder<'a> {
    sample_rate: f32,
    tempo: f64,
    previous: HashSet<Uid>,
    known: &'a mut HashSet<Uid>,
    plugins: Option<&'a mut PluginHost>,
    media: Option<&'a mut MediaCache>,
    previous_regions: HashSet<RegionKey>,
    regions: &'a mut HashSet<RegionKey>,
    silent: Silent,
    positions: std::collections::HashMap<Uid, usize>,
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
        let cuts: Vec<(f64, f64, f64)> = if mode == StretchMode::Beats {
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
                .map(|(i, &t)| (beat_of(t), t * rate, cuts.get(i + 1).copied().unwrap_or(buffer.duration()) * rate))
                .collect()
        } else {
            Vec::new()
        };
        for (index, piece) in clip.pieces().into_iter().enumerate() {
            let key = (clip.id, index, mode);
            let stretcher = if b.previous_regions.contains(&key) { None } else { Some(stretch::create(mode)) };
            b.regions.insert(key);
            out.push(Region {
                id: clip.id,
                piece: index,
                mode,
                start: piece.start,
                end: piece.end,
                offset: piece.content,
                gain: m.gain,
                markers: markers.clone(),
                slices: cuts.iter().map(|&(beat, from, to)| ((beat - piece.content) * samples_per_beat, from, to)).collect(),
                buffer: buffer.clone(),
                stretcher,
            });
        }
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
            } else if d.plugin.as_ref().is_some_and(|p| p.format != crate::model::PluginFormat::Ofx) {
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
                instrument: d.kind == crate::model::DeviceKind::Instrument,
                sidechain: d.sidechain.filter(|s| *s != track.id).and_then(|s| b.positions.get(&s).copied()),
                key: Block::default(),
                samples: d.samples.iter().map(|m| m.as_ref().and_then(|m| m.path.as_deref()).and_then(|p| b.media.as_mut()?.audio(p))).collect(),
                values: vec![0.0; params.len()],
                params,
                processor,
            })
        })
        .collect();
    TrackSnapshot {
        id: track.id,
        regions: if with_notes { regions(track, b) } else { Vec::new() },
        notes: if with_notes { notes(track, &b.silent) } else { Vec::new() },
        devices,
        volume: ParamSource::new(track, ParamTarget::Volume).unwrap(),
        pan: ParamSource::new(track, ParamTarget::Pan).unwrap(),
        audible,
        group: track.group,
        dest: None,
        state: TrackState::default(),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build(
    project: &Project,
    looping: bool,
    silent: Silent,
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
        positions: project.tracks.iter().enumerate().map(|(i, t)| (t.id, i)).collect(),
    };
    let audible = project.audible();
    let mut tracks: Vec<TrackSnapshot> = project
        .tracks
        .iter()
        .zip(&audible)
        .map(|(t, audible)| track(t, *audible, !t.group, &mut b))
        .collect();
    for (i, t) in project.tracks.iter().enumerate() {
        tracks[i].dest = t.parent.and_then(|p| project.tracks.iter().position(|x| x.id == p && x.group));
    }
    let mut order: Vec<usize> = (0..tracks.len()).filter(|i| !tracks[*i].group).collect();
    let sources: HashSet<usize> = tracks.iter().flat_map(|t| t.devices.iter().filter_map(|d| d.sidechain)).collect();
    order.sort_by_key(|i| !sources.contains(i));
    let mut groups: Vec<usize> = (0..tracks.len()).filter(|i| tracks[*i].group).collect();
    groups.sort_by_key(|i| std::cmp::Reverse(project.depth(*i)));
    order.extend(groups);
    let master = track(&project.master, true, false, &mut b);
    Box::new(Snapshot {
        tempo: project.tempo,
        bars: project.bars(),
        metronome: project.settings.metronome,
        meters: project.meters().iter().map(|m| (m.start, m.scale.map_or(0, |s| s.mask()), m.swing)).collect(),
        loop_range: project.loop_range,
        looping,
        tracks,
        order,
        master,
    })
}
