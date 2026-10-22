use std::collections::HashSet;

use std::sync::Arc;

use super::dsp::{self, Block, NoteOn, Processor};
use super::stretch::{self, Stretcher};
use crate::audio_data::AudioBuffer;
use crate::media_cache::MediaCache;
use crate::plugin::PluginHost;
use crate::model::{AutomationLane, ClipContent, Param, ParamTarget, Project, Segment, StretchMode, Track, Uid, WarpMarker, warp_beat};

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
    pub fades: Vec<(f64, f64, bool)>,
}

pub struct TrackSnapshot {
    pub id: Uid,
    pub regions: Vec<Region>,
    pub notes: Vec<(f64, NoteOn)>,
    pub slides: Vec<SlideSnapshot>,
    pub devices: Vec<DeviceSlot>,
    pub volume: ParamSource,
    pub pan: ParamSource,
    pub audible: bool,
    pub group: bool,
    pub dest: Option<usize>,
    pub state: TrackState,
    /// Plugin delay compensation: holds the track back so it lines up with slower tracks where it's summed.
    pub delay: DelayLine,
}

#[derive(Default)]
pub struct DelayLine {
    buffer: Vec<[f32; 2]>,
    at: usize,
}

impl DelayLine {
    pub fn new(samples: usize) -> Self {
        Self { buffer: vec![[0.0; 2]; samples], at: 0 }
    }

    pub fn len(&self) -> usize {
        self.buffer.len()
    }

    pub fn process(&mut self, block: &mut Block, len: usize) {
        if self.buffer.is_empty() {
            return;
        }
        for i in 0..len {
            let out = self.buffer[self.at];
            self.buffer[self.at] = [block.l[i], block.r[i]];
            (block.l[i], block.r[i]) = (out[0], out[1]);
            self.at = (self.at + 1) % self.buffer.len();
        }
    }
}

/// How much each track has to wait so every path lines up where it is summed (a group's input or the
/// master). A group's own latency adds to that of the slowest track inside it.
pub fn compensation(own: &[u32], dest: &[Option<usize>], depth: &[usize]) -> Vec<u32> {
    let mut subtree = own.to_vec();
    let mut groups: Vec<usize> = (0..own.len()).filter(|g| dest.contains(&Some(*g))).collect();
    groups.sort_by_key(|g| std::cmp::Reverse(depth[*g]));
    for g in groups {
        let inner = (0..own.len()).filter(|c| dest[*c] == Some(g)).map(|c| subtree[c]).max().unwrap_or(0);
        subtree[g] = own[g] + inner;
    }
    (0..own.len())
        .map(|i| {
            let slowest = (0..own.len()).filter(|j| dest[*j] == dest[i]).map(|j| subtree[j]).max().unwrap_or(0);
            slowest - subtree[i]
        })
        .collect()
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

/// A sliding note's pitch curve in song time, which the renderer plays as per-note bend on the
/// note's own channel.
pub struct SlideSnapshot {
    pub start: f64,
    pub end: f64,
    pub channel: u8,
    pub points: Vec<(f32, f32)>,
}

impl SlideSnapshot {
    pub fn bend(&self, beat: f64) -> f32 {
        let at = ((beat - self.start) / (self.end - self.start).max(1e-9)) as f32;
        crate::model::bend_at(&self.points, at)
    }
}

/// The notes a track plays, in song time, with its note layers applied, plus the slides among them.
/// Sliding notes take member channels 1 to 15 in turn so each one bends on its own.
fn notes(track: &Track, silent: &Silent) -> (Vec<(f64, NoteOn)>, Vec<SlideSnapshot>) {
    let mut laid = clip_notes(track, silent);
    if !track.note_layers.is_empty() {
        for (i, n) in laid.iter_mut().enumerate() {
            n.id = i as u32 + 1;
        }
        laid = crate::model::note_ops::apply_layers(&track.note_layers, laid);
        laid.sort_by(|a, b| a.start.total_cmp(&b.start));
    }
    let mut slides = Vec::new();
    let mut channel = 0;
    let events = laid
        .into_iter()
        .map(|mut n| {
            let ch = if n.slide.is_empty() {
                0
            } else {
                channel = channel % 15 + 1;
                slides.push(SlideSnapshot { start: n.start, end: n.end(), channel, points: std::mem::take(&mut n.slide) });
                channel
            };
            (n.start, NoteOn { pitch: n.pitch, velocity: n.velocity, beat: n.start, end: n.end(), channel: ch })
        })
        .collect();
    (events, slides)
}

fn clip_notes(track: &Track, silent: &Silent) -> Vec<crate::model::Note> {
    let mut laid = Vec::new();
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
                let start = piece.start + rel;
                laid.push(crate::model::Note { start, length: (start + note.length).min(piece.end) - start, ..note.clone() });
            }
        }
    }
    laid.sort_by(|a, b| a.start.total_cmp(&b.start));
    laid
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
        let duration = buffer.duration();
        let markers = if warped { m.markers.clone() } else { Vec::new() };
        let reversed_markers: Vec<WarpMarker> = if warped {
            m.markers.iter().rev().map(|w| WarpMarker { id: w.id, beat: -w.beat, source: duration - w.source }).collect()
        } else {
            vec![WarpMarker { id: 1, beat: -duration / spb, source: 0.0 }, WarpMarker { id: 2, beat: 0.0, source: duration }]
        };
        let rate = buffer.rate as f64;
        let beat_of = |source: f64| if warped { warp_beat(&markers, source, spb) } else { source / spb };
        let onsets: Vec<f64> = if mode == StretchMode::Beats {
            match media.transients(path) {
                Some(t) if !t.is_empty() => t.as_ref().clone(),
                _ => markers.iter().map(|w| w.source).collect(),
            }
        } else {
            Vec::new()
        };
        let cuts_for = |flip: bool| -> Vec<(f64, f64, f64)> {
            if mode != StretchMode::Beats {
                return Vec::new();
            }
            let mut cuts: Vec<f64> = onsets.iter().map(|t| if flip { duration - t } else { *t }).collect();
            cuts.push(0.0);
            cuts.retain(|t| *t >= 0.0 && *t < duration);
            cuts.sort_by(f64::total_cmp);
            cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
            cuts.iter()
                .enumerate()
                .map(|(i, &t)| {
                    let beat = if flip { -beat_of(duration - t) } else { beat_of(t) };
                    (beat, t * rate, cuts.get(i + 1).copied().unwrap_or(duration) * rate)
                })
                .collect()
        };
        let any_reversed = m.slices.iter().any(|s| s.reversed);
        let (cuts, reversed_cuts) = (cuts_for(false), if any_reversed { cuts_for(true) } else { Vec::new() });
        let reversed_buffer = if any_reversed { media.audio_reversed(path) } else { None };
        let (fin, fout) = clip.fades();
        let mut index = 0;
        for piece in clip.pieces() {
            let mut parts: Vec<Segment> = Vec::new();
            for g in m.segments(piece.content, piece.content + (piece.end - piece.start)) {
                let faded = m.slice_index(g.start).is_some_and(|i| m.slices[i].faded());
                match parts.last_mut() {
                    Some(last) if !faded && last.reversed == g.reversed && (if g.reversed { last.base - (last.end - last.start) } else { last.base + (last.end - last.start) } - g.base).abs() < 1e-6 => last.end = g.end,
                    _ => parts.push(g),
                }
            }
            for g in parts {
                let (buffer, markers, cuts, offset) = match (g.reversed, &reversed_buffer) {
                    (true, Some(rb)) => (rb.clone(), reversed_markers.clone(), &reversed_cuts, -g.base),
                    _ => (buffer.clone(), markers.clone(), &cuts, g.base),
                };
                let (start, end) = (piece.start + (g.start - piece.content), piece.start + (g.end - piece.content));
                let mut fades = vec![(clip.start, fin, true), (clip.end(), fout, false)];
                if let Some(i) = m.slice_index(g.start) {
                    fades.push((start, m.slices[i].fade_in, true));
                }
                if let Some(i) = m.slice_index(g.end) {
                    fades.push((end, m.slices[i].fade_out, false));
                }
                fades.retain(|f| f.1 > 1e-9);
                let key_index = index * 2 + g.reversed as usize;
                index += 1;
                let key = (clip.id, key_index, mode);
                let stretcher = if b.previous_regions.contains(&key) { None } else { Some(stretch::create(mode)) };
                b.regions.insert(key);
                out.push(Region {
                    id: clip.id,
                    piece: key_index,
                    mode,
                    start,
                    end,
                    offset,
                    gain: m.gain,
                    markers,
                    slices: cuts.iter().map(|&(beat, from, to)| ((beat - offset) * samples_per_beat, from, to)).collect(),
                    buffer,
                    stretcher,
                    fades,
                });
            }
        }
    }
    out
}

fn track(track: &Track, audible: bool, with_notes: bool, b: &mut Builder) -> TrackSnapshot {
    let (notes, slides) = if with_notes { notes(track, &b.silent) } else { (Vec::new(), Vec::new()) };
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
                samples: {
                    let samples: Vec<_> = d.samples.iter().map(|m| m.as_ref().and_then(|m| m.path.as_deref()).and_then(|p| b.media.as_mut()?.audio(p))).collect();
                    if d.name == "Polysynth" && d.plugin.is_none() {
                        // Wavetables made from samples are built here, before the audio thread needs them.
                        for (o, buffer) in samples.iter().enumerate() {
                            let on = |field: usize| d.params.get(field).is_some_and(|p| p.denormalize(p.value) >= 0.5);
                            let wavetable = d.params.get(crate::model::poly::osc(o, crate::model::poly::MODE)).is_some_and(|p| p.denormalize(p.value).round() == 1.0);
                            if let Some(buffer) = buffer
                                && wavetable
                                && on(crate::model::poly::table_from_sample(o))
                            {
                                crate::audio::synth::ensure_sample_table(buffer);
                            }
                        }
                    }
                    samples
                },
                values: vec![0.0; params.len()],
                params,
                processor,
            })
        })
        .collect();
    TrackSnapshot {
        id: track.id,
        regions: if with_notes { regions(track, b) } else { Vec::new() },
        notes,
        slides,
        devices,
        volume: ParamSource::new(track, ParamTarget::Volume).unwrap(),
        pan: ParamSource::new(track, ParamTarget::Pan).unwrap(),
        audible,
        group: track.group,
        dest: None,
        state: TrackState::default(),
        delay: DelayLine::default(),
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
    let own: Vec<u32> = project
        .tracks
        .iter()
        .map(|t| t.devices.iter().filter(|d| d.enabled && d.plugin.is_some()).map(|d| b.plugins.as_ref().map_or(0, |p| p.latency(d.id))).sum())
        .collect();
    let dest: Vec<Option<usize>> = tracks.iter().map(|t| t.dest).collect();
    let depth: Vec<usize> = (0..tracks.len()).map(|i| project.depth(i)).collect();
    for (track, wait) in tracks.iter_mut().zip(compensation(&own, &dest, &depth)) {
        if wait > 0 {
            track.delay = DelayLine::new(wait as usize);
        }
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

#[cfg(test)]
mod compensation_tests {
    use super::*;

    #[test]
    fn every_path_lines_up_where_it_is_summed() {
        // 0: kick (no plugins), 1: group, 2: bass in the group with a 64-sample plugin,
        // 3: pad in the group, 4: vocal with a 256-sample limiter.
        let own = [0, 32, 64, 0, 256];
        let dest = [None, None, Some(1), Some(1), None];
        let depth = [0, 0, 1, 1, 0];
        let wait = compensation(&own, &dest, &depth);
        assert_eq!(wait[3], 64, "the pad waits for the bass inside the group");
        assert_eq!(wait[2], 0);
        assert_eq!(wait[1], 256 - (32 + 64), "the group (32 + 64) waits for the vocal at the master");
        assert_eq!((wait[0], wait[4]), (256, 0));
        let mut line = DelayLine::new(3);
        let mut block = Block::default();
        for i in 0..8 {
            block.l[i] = i as f32 + 1.0;
        }
        line.process(&mut block, 8);
        assert_eq!(&block.l[..6], &[0.0, 0.0, 0.0, 1.0, 2.0, 3.0]);
    }
}
