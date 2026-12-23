use std::collections::HashSet;

use std::sync::Arc;

use super::dsp::{self, Block, NoteBuffer, NoteOn, Processor};
use super::ears::{Ear, Listens};
use super::stretch::{self, Stretcher};
use crate::audio_data::AudioBuffer;
use crate::media_cache::MediaCache;
use crate::plugin::PluginHost;
use crate::model::{comp, AutomationLane, ClipContent, Modulator, Param, ParamTarget, Project, Sidechain, StretchMode, Track, Uid, WarpMarker};

pub struct ParamSource {
    param: Param,
    lane: Option<AutomationLane>,
    /// The modulators moving the parameter (their own targets left behind), with their amounts.
    mods: Vec<(Modulator, f32)>,
    /// The notes' expressions moving it, with their amounts, where its device doesn't play notes
    /// apart: by the track's latest note's (see `TrackState::expression`).
    expressions: Vec<(crate::model::ModSource, f32)>,
    /// The Audio modulators moving it, with their amounts, by their places in the track's `ears`.
    followers: Vec<(usize, f32)>,
}

impl ParamSource {
    fn new(track: &Track, target: ParamTarget) -> Option<Self> {
        let param = track.param(target)?.clone();
        if !track.automatable(target) {
            return Some(Self { param, lane: None, mods: Vec::new(), expressions: Vec::new(), followers: Vec::new() });
        }
        let lane = track
            .automation
            .iter()
            .find(|l| l.target == target && !l.points.is_empty())
            .cloned();
        let mods = track.modulations(target).filter(|(m, _)| m.source == crate::model::ModSource::Cycle).map(|(m, amount)| (Modulator { targets: Vec::new(), ..m.clone() }, amount)).collect();
        // Notes' expressions on their own instrument's parameters it moves note by note are its
        // to apply (see `DeviceSlot::routes`); any other goes by the latest note's.
        let expressions = track
            .devices
            .iter()
            .enumerate()
            .filter(|(d, _)| !track.moved_per_note(*d, target))
            .flat_map(|(_, d)| &d.modulators)
            .filter(|m| m.source.per_note())
            .filter_map(|m| Some((m.source, m.amount(target)?)))
            .collect();
        let ears: Vec<(Uid, u32)> = following(track).map(|(device, m)| (device, m.id)).collect();
        let followers = track.followers(target).filter_map(|(device, id, amount)| Some((ears.iter().position(|e| *e == (device, id))?, amount))).collect();
        Some(Self { param, lane, mods, expressions, followers })
    }

    /// Whether a sound moves it.
    pub fn follows(&self) -> bool {
        !self.followers.is_empty()
    }

    /// Where it is at `beat`, the track's latest note's `expression` (pitch bend in semitones,
    /// pressure, and timbre around its middle) moving it as the modulators it follows have it, and
    /// what the track's `ears` hear.
    pub fn at(&self, beat: f64, expression: [f32; 3], ears: &[Ear]) -> f32 {
        let mut value = self
            .lane
            .as_ref()
            .and_then(|l| l.value_at(beat))
            .unwrap_or(self.param.value);
        if !self.mods.is_empty() || !self.expressions.is_empty() || !self.followers.is_empty() {
            let by = |source: crate::model::ModSource| match source {
                crate::model::ModSource::Pitch => (expression[0] / 12.0).clamp(-1.0, 1.0),
                crate::model::ModSource::Pressure => expression[1].clamp(0.0, 1.0),
                crate::model::ModSource::Timbre => expression[2].clamp(-1.0, 1.0),
                crate::model::ModSource::Cycle | crate::model::ModSource::Audio => 0.0,
            };
            let cycles: f32 = self.mods.iter().map(|(m, amount)| amount * m.value_at(beat)).sum();
            let notes: f32 = self.expressions.iter().map(|(source, amount)| amount * by(*source)).sum();
            let sounds: f32 = self.followers.iter().map(|(ear, amount)| amount * ears.get(*ear).map_or(0.0, Ear::value)).sum();
            value = (value + cycles + notes + sounds).clamp(0.0, 1.0);
        }
        self.param.denormalize(value)
    }
}

/// A track's Audio modulators, each with its device, in the order of its `TrackSnapshot::ears`.
fn following(track: &Track) -> impl Iterator<Item = (Uid, &Modulator)> {
    track.devices.iter().flat_map(|d| d.modulators.iter().map(|m| (d.id, m))).filter(|(_, m)| m.source == crate::model::ModSource::Audio)
}

/// What on a track listens to a sound for something other than its own: its Audio modulators, then
/// its Visualizers. Each comes with what it was set to listen to, None being the track itself.
fn ears(track: &Track, sample_rate: f32) -> Vec<(Ear, Option<Sidechain>)> {
    let modulators = following(track).map(|(device, m)| (Ear::following(device, m.id, &m.follow, sample_rate), m.follow.from));
    let visualizers = track.devices.iter().filter(|d| d.on() && d.draws_sound()).map(|d| (Ear::showing(d.id), d.sidechain));
    modulators.chain(visualizers).collect()
}

/// Where a slot's key comes from, by position in the snapshot: a track's audio before its fader,
/// or the output of a parallel chain on a device of a track.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum KeySource {
    Track(usize),
    Chain { track: usize, device: usize, output: usize },
}

impl KeySource {
    /// The track it comes from, rendered first.
    pub fn track(self) -> usize {
        match self {
            KeySource::Track(t) | KeySource::Chain { track: t, .. } => t,
        }
    }
}

pub struct DeviceSlot {
    pub id: Uid,
    pub enabled: bool,
    pub instrument: bool,
    /// Whether sound goes into it, rather than notes.
    pub effect: bool,
    pub sidechain: Option<KeySource>,
    pub key: Block,
    /// Holds the sidechain back so it lines up with the signal reaching this device.
    pub key_delay: DelayLine,
    /// How many samples late what reaches this device is: by the devices before it.
    pub late: u32,
    pub samples: Vec<Option<std::sync::Arc<crate::audio_data::AudioBuffer>>>,
    pub cycle: Option<crate::model::Cycle>,
    /// Its tuning from a scale file, for a Polysynth.
    pub tuning: Option<std::sync::Arc<Vec<f64>>>,
    pub pattern: Option<crate::model::Pattern>,
    pub kit: Option<Box<super::drum_machine::Compiled>>,
    /// For an effect in a parallel chain: the slot of the device whose output it takes, and which.
    pub branch: Option<(usize, usize)>,
    /// For a Scope device: its sound being gathered for the Scope panel.
    pub gather: Option<super::scope::Gather>,
    /// For a device with parallel chains on its outputs: a block for each output, rendered apart.
    pub outputs: Vec<Block>,
    /// Holds each of those outputs back to line up with the slowest of their chains.
    pub output_delays: Vec<DelayLine>,
    /// Samples left in which the device still reports what it hears (probes, taps) with the song
    /// stopped: sound in or out starts them again.
    pub hearing: u32,
    pub params: Vec<ParamSource>,
    pub values: Vec<f32>,
    /// The parameters each note's expressions move, for an instrument that plays them note by note.
    pub routes: Vec<dsp::Route>,
    pub processor: Option<Processor>,
}

#[derive(Default)]
pub struct TrackState {
    pub gains: [f32; 2],
    pub peak: [f32; 2],
    /// The latest note's expression on the track: pitch bend in semitones, pressure, and timbre
    /// from −1 to 1 around its middle; what moves a device's parameters by it where the device
    /// doesn't play notes apart.
    pub expression: [f32; 3],
    pub block: Block,
    pub bus: Block,
    pub out: Block,
    pub ahead: Option<super::render::Given>,
    /// The ends of notes a note effect made of keys still held, when it was taken away.
    pub let_go: NoteBuffer,
}

/// A take of a comped clip as it plays: its id, its buffer and reversed buffer, and how much later
/// in it than in the clip's own file.
type TakeBuffers = (u32, Arc<AudioBuffer>, Option<Arc<AudioBuffer>>, f64);

pub struct Region {
    pub id: Uid,
    pub piece: usize,
    pub mode: StretchMode,
    pub start: f64,
    pub end: f64,
    pub offset: f64,
    /// How much later in its file it plays than the clip's file would, in seconds: a take's.
    pub shift: f64,
    pub gain: f32,
    pub markers: Vec<WarpMarker>,
    pub slices: Vec<(f64, f64, f64)>,
    pub buffer: Arc<AudioBuffer>,
    pub stretcher: Option<Box<dyn Stretcher>>,
    pub fades: Vec<(f64, f64, bool)>,
    /// For a clip on the grid when the song swings: the swing, and where the region starts as
    /// written. `start` and `end` are where it is heard.
    pub swing: Option<(crate::model::Swing, f64)>,
}

pub struct TrackSnapshot {
    pub id: Uid,
    pub regions: Vec<Region>,
    pub notes: Vec<(f64, NoteOn)>,
    pub expressions: Vec<ExpressionSnapshot>,
    pub devices: Vec<DeviceSlot>,
    /// Its Audio modulators and Visualizers, listening.
    pub ears: Vec<Ear>,
    pub volume: ParamSource,
    pub pan: ParamSource,
    pub audible: bool,
    /// Its output inverted, after the fader.
    pub invert: bool,
    pub group: bool,
    pub dest: Option<usize>,
    pub state: TrackState,
    /// Plugin delay compensation: holds the track back so it lines up with slower tracks where it's summed.
    pub delay: DelayLine,
    /// The latency of its own plugins, in samples.
    pub latency: u32,
    /// The input it monitors, when, and whether it is armed.
    pub input: crate::model::TrackInput,
    pub monitor: crate::model::Monitor,
    pub armed: bool,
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

/// Plugin delay compensation for a set of tracks, in samples.
pub struct Compensation {
    /// How long each track's output is late, before it is held back: its own plugins' latency,
    /// and for a group, that of the slowest track inside it as well.
    pub reach: Vec<u32>,
    /// How much each track is held back so every path lines up where it is summed (a group's
    /// input or the master).
    pub wait: Vec<u32>,
    /// How late everything reaching the master is.
    pub total: u32,
}

pub fn compensation(own: &[u32], dest: &[Option<usize>], depth: &[usize]) -> Compensation {
    let mut reach = own.to_vec();
    let mut groups: Vec<usize> = (0..own.len()).filter(|g| dest.contains(&Some(*g))).collect();
    groups.sort_by_key(|g| std::cmp::Reverse(depth[*g]));
    for g in groups {
        let inner = (0..own.len()).filter(|c| dest[*c] == Some(g)).map(|c| reach[c]).max().unwrap_or(0);
        reach[g] = own[g] + inner;
    }
    let slowest = |at: Option<usize>| (0..own.len()).filter(|j| dest[*j] == at).map(|j| reach[j]).max().unwrap_or(0);
    let wait = (0..own.len()).map(|i| slowest(dest[i]) - reach[i]).collect();
    Compensation { total: slowest(None), reach, wait }
}

pub struct Snapshot {
    /// How late the mix is, in samples: the master's plugins and the slowest path to it.
    pub latency: u32,
    /// Holds the metronome back by `latency`, so it clicks with what it plays along to.
    pub click: DelayLine,
    pub tempo: f64,
    pub bars: crate::model::Bars,
    pub metronome: bool,
    pub meters: Vec<(f64, u16)>,
    /// The song's swing: automation and modulators are read where the playhead is written.
    pub swing: crate::model::Swing,
    pub order: Vec<usize>,
    pub loop_range: (f64, f64),
    pub looping: bool,
    pub tracks: Vec<TrackSnapshot>,
    pub master: TrackSnapshot,
}

impl Snapshot {
    /// How many Audio modulators and Visualizers listen in it.
    pub fn ears(&self) -> usize {
        self.tracks.iter().map(|t| t.ears.len()).sum::<usize>() + self.master.ears.len()
    }

    pub fn empty() -> Box<Self> {
        let project = Project::empty();
        let mut known = HashSet::new();
        build(&project, false, None, 48000.0, &mut known, None, None, &mut HashSet::new())
    }
}

pub type Silent = Option<(Uid, std::sync::Arc<HashSet<u32>>)>;

/// A sliding note's pitch curve in song time, which the renderer plays as per-note bend on the
/// note's own channel.
pub struct ExpressionSnapshot {
    pub start: f64,
    pub end: f64,
    pub channel: u8,
    pub kind: crate::model::ExpressionKind,
    pub points: crate::model::Curve,
}

impl ExpressionSnapshot {
    pub fn value(&self, beat: f64) -> f32 {
        let at = ((beat - self.start) / (self.end - self.start).max(1e-9)) as f32;
        crate::model::curve_at(&self.points, at, self.kind)
    }
}

/// The notes a track plays, in song time as the swing hears it, as its clips play them (layers and
/// all), plus the expression curves among them. Expressive notes take member channels 1 to 15 in turn so each one changes on its own.
fn notes(track: &Track, silent: &Silent, swing: &crate::model::Swing) -> (Vec<(f64, NoteOn)>, Vec<ExpressionSnapshot>) {
    let mut laid = clip_notes(track, silent);
    // Notes are on the grid, so they play swung: each starts and ends where the swing hears it.
    if !swing.straight() {
        for n in &mut laid {
            let (start, end) = (swing.heard(n.start), swing.heard(n.end()));
            n.start = start;
            n.length = end - start;
        }
    }
    let mut expressions = Vec::new();
    let mut channel = 0;
    let events = laid
        .into_iter()
        .map(|mut n| {
            let ch = if n.expressive() {
                channel = channel % 15 + 1;
                for kind in crate::model::ExpressionKind::ALL {
                    let points = std::mem::take(n.curve_mut(kind));
                    if !points.is_empty() {
                        expressions.push(ExpressionSnapshot { start: n.start, end: n.end(), channel, kind, points });
                    }
                }
                // Pan holds through the note, a curve of one point.
                if n.pan.abs() > 1e-4 {
                    let pan = crate::model::ExpressionKind::Pan;
                    expressions.push(ExpressionSnapshot { start: n.start, end: n.end(), channel, kind: pan, points: pan.curve(&[(0.0, n.pan)]) });
                }
                channel
            } else {
                0
            };
            (n.start, NoteOn { pitch: n.pitch, velocity: n.velocity, beat: n.start, end: n.end(), channel: ch })
        })
        .collect();
    (events, expressions)
}

fn clip_notes(track: &Track, silent: &Silent) -> Vec<crate::model::Note> {
    track.laid_notes(&|clip, id| match silent {
        Some((clip_id, kept)) if *clip_id == clip => kept.contains(&id),
        _ => true,
    })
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
    swing: crate::model::Swing,
}

impl Builder<'_> {
    /// How late a device makes its sound: a plugin's latency, a built-in device's lookahead; none
    /// while it is off.
    fn latency(&self, d: &crate::model::Device) -> u32 {
        match (d.on(), &d.plugin) {
            (false, _) => 0,
            (true, Some(_)) => self.plugins.as_ref().map_or(0, |p| p.latency(d.id)),
            (true, None) => d.builtin_latency(self.sample_rate),
        }
    }
}

fn regions(track: &Track, b: &mut Builder) -> Vec<Region> {
    let Some(media) = b.media.as_deref_mut() else { return Vec::new() };
    let spb = crate::model::seconds_per_beat(b.tempo);
    let samples_per_beat = b.sample_rate as f64 * spb;
    let mut out = Vec::new();
    for clip in track.clips.iter().filter(|c| !c.muted) {
        let m = match &clip.content {
            ClipContent::Audio(m) | ClipContent::Video(m) => m,
            ClipContent::Midi(_) | ClipContent::Animation(_) => continue,
        };
        let Some(path) = m.path.as_deref() else { continue };
        let Some(buffer) = media.audio(path) else { continue };
        // A clip neither warped nor stretched plays the file as it is, whatever its mode; one that
        // is, is on the grid and plays swung.
        let mode = m.playback();
        let warped = m.warped();
        let swing = if clip.on_grid() { b.swing.clone() } else { crate::model::Swing::default() };
        let pace = m.pace(spb);
        let duration = buffer.duration();
        let markers = if warped {
            m.markers.clone()
        } else if m.stretched() {
            // The stretch as a warp: the file's beat to every beat of the song.
            vec![WarpMarker { id: 1, beat: 0.0, source: 0.0 }, WarpMarker { id: 2, beat: 1.0, source: pace }]
        } else {
            Vec::new()
        };
        let reversed_markers: Vec<WarpMarker> = if warped {
            m.markers.iter().rev().map(|w| WarpMarker { id: w.id, beat: -w.beat, source: duration - w.source }).collect()
        } else {
            vec![WarpMarker { id: 1, beat: -duration / pace, source: 0.0 }, WarpMarker { id: 2, beat: 0.0, source: duration }]
        };
        let rate = buffer.rate as f64;
        let beat_of = |source: f64| m.beat_at(source, spb);
        // Beats plays the file in slices from its onsets; Stretch and Tonal read it at its own pace
        // around them, so they keep their attack (see `stretch::Locked`).
        let onsets: Vec<f64> = match mode {
            StretchMode::Beats => match media.transients(path) {
                Some(t) if !t.is_empty() => t.as_ref().clone(),
                _ => markers.iter().map(|w| w.source).collect(),
            },
            StretchMode::Stretch | StretchMode::Tonal => media.transients(path).map_or_else(Vec::new, |t| t.as_ref().clone()),
            StretchMode::Off | StretchMode::Repitch => Vec::new(),
        };
        let cuts_for = |flip: bool| -> Vec<(f64, f64, f64)> {
            if onsets.is_empty() {
                return Vec::new();
            }
            let mut cuts: Vec<f64> = onsets.iter().map(|t| if flip { duration - t } else { *t }).collect();
            if mode == StretchMode::Beats {
                cuts.push(0.0);
            }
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
        // A comped clip plays each take where the comp picks it, crossfading where it switches.
        let half = m.comp_half(spb);
        let takes: Vec<TakeBuffers> = if m.takes.is_empty() {
            Vec::new()
        } else {
            m.takes
                .iter()
                .filter_map(|t| {
                    let path = t.path.as_deref()?;
                    let buffer = media.audio(path)?;
                    let reversed = if any_reversed { media.audio_reversed(path) } else { None };
                    Some((t.id, buffer, reversed, t.shift))
                })
                .collect()
        };
        let mut index = 0;
        for piece in clip.pieces() {
            // Each slice plays on its own, past its edges where it crossfades, fading in and out.
            for (stretch, _) in m.slices.stretches(piece.content, piece.content + (piece.end - piece.start)) {
                let g = stretch.segment;
                let length = g.end - g.start;
                // The material the slice plays, and which take plays where in it, as content.
                let (from, to) = if g.reversed { (g.base - length, g.base) } else { (g.base, g.base + length) };
                let parts: Vec<(f64, f64, u32)> = if takes.is_empty() {
                    vec![(g.start, g.end, 0)]
                } else {
                    comp::over(&m.comp, from, to)
                        .into_iter()
                        .map(|c| if g.reversed { (g.end - c.end, g.end - c.start, c.take) } else { (g.start + c.start, g.start + c.end, c.take) })
                        .collect()
                };
                for &(a, z, take) in &parts {
                    let (buffer, shift) = if take == 0 {
                        match (g.reversed, &reversed_buffer) {
                            (true, Some(rb)) => (rb.clone(), 0.0),
                            _ => (buffer.clone(), 0.0),
                        }
                    } else {
                        let Some((_, tb, rb, shift)) = takes.iter().find(|t| t.0 == take) else { continue };
                        match (g.reversed, rb) {
                            // Backwards, the take's end lines up with the file's where it is `shift` later.
                            (true, Some(rb)) => (rb.clone(), tb.duration() - duration - shift),
                            (true, None) if reversed_buffer.is_some() => continue,
                            _ => (tb.clone(), *shift),
                        }
                    };
                    let (markers, cuts, offset) = match (g.reversed, &reversed_buffer) {
                        (true, Some(_)) => (reversed_markers.clone(), &reversed_cuts, -g.base),
                        _ => (markers.clone(), &cuts, g.base),
                    };
                    // Past a switch between takes by half the crossfade, fading over it.
                    let (inner_a, inner_z) = (a > g.start + 1e-9, z < g.end - 1e-9);
                    let (a, z) = (if inner_a { a - half } else { a }, if inner_z { z + half } else { z });
                    let offset = offset + (a - g.start);
                    let (written, written_end) = (piece.start + (a - piece.content), piece.start + (z - piece.content));
                    let (start, end) = (swing.heard(written), swing.heard(written_end));
                    // A fade keeps its length, from where its edge is heard.
                    let mut fades = vec![(swing.heard(clip.start), fin, true), (swing.heard(clip.end()), fout, false)];
                    fades.push((swing.heard(piece.start + (g.start - piece.content)), stretch.fade_in, true));
                    fades.push((swing.heard(piece.start + (g.end - piece.content)), stretch.fade_out, false));
                    if inner_a {
                        fades.push((start, 2.0 * half, true));
                    }
                    if inner_z {
                        fades.push((end, 2.0 * half, false));
                    }
                    fades.retain(|f| f.1 > 1e-9);
                    let key_index = index * 2 + g.reversed as usize;
                    index += 1;
                    let key = (clip.id, key_index, mode);
                    let stretcher = if b.previous_regions.contains(&key) { None } else { Some(stretch::create(mode)) };
                    b.regions.insert(key);
                    let moved = shift * rate;
                    out.push(Region {
                        id: clip.id,
                        piece: key_index,
                        mode,
                        start,
                        end,
                        offset,
                        shift,
                        gain: m.gain,
                        markers,
                        slices: cuts
                            .iter()
                            .map(|&(beat, from, to)| ((swing.heard(written + beat - offset) - start) * samples_per_beat, from + moved, to + moved))
                            .collect(),
                        buffer,
                        stretcher,
                        fades,
                        swing: (!swing.straight()).then(|| (swing.clone(), written)),
                    });
                }
            }
        }
    }
    out
}

fn track(track: &Track, audible: bool, with_notes: bool, b: &mut Builder) -> TrackSnapshot {
    let (notes, expressions) = if with_notes { notes(track, &b.silent, &b.swing) } else { (Vec::new(), Vec::new()) };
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
                enabled: d.on(),
                instrument: d.kind == crate::model::DeviceKind::Instrument,
                effect: d.kind == crate::model::DeviceKind::AudioFx,
                // Found once every track is in (see `build`).
                sidechain: None,
                key: Block::default(),
                key_delay: DelayLine::default(),
                late: 0,
                samples: {
                    let samples: Vec<_> = d.samples.iter().map(|m| m.as_ref().and_then(|m| m.path.as_deref()).and_then(|p| b.media.as_mut()?.audio(p))).collect();
                    if matches!(d.name.as_str(), "Reverb" | "String Synth") && d.plugin.is_none() {
                        // Its impulse response is built here, before the audio thread needs it.
                        for buffer in samples.iter().flatten() {
                            crate::audio::reverb::ensure_impulse(buffer, b.sample_rate as u32);
                        }
                    }
                    if d.name == "Polysynth" && d.plugin.is_none() {
                        // Wavetables made from samples are built here, before the audio thread needs them.
                        for (o, buffer) in samples.iter().enumerate() {
                            let real = |field: usize| d.params.get(crate::model::poly::osc(o, field)).map_or(0.0, |p| p.denormalize(p.value).round());
                            if let Some(buffer) = buffer
                                && real(crate::model::poly::MODE) == 1.0
                                && real(crate::model::poly::TABLE) == crate::model::poly::SAMPLE_TABLE as f32
                            {
                                crate::audio::synth::ensure_sample_table(buffer);
                            }
                            // Sample and Granular play from its halvings, made here for the same reason.
                            if let Some(buffer) = buffer
                                && real(crate::model::poly::MODE) >= crate::model::poly::SAMPLE as f32
                            {
                                crate::audio::synth::ensure_sample_mips(buffer);
                            }
                        }
                    }
                    samples
                },
                values: vec![0.0; params.len()],
                routes: d
                    .modulators
                    .iter()
                    .filter(|m| m.source.per_note())
                    .flat_map(|m| m.targets.iter().map(move |t| (m.source, t)))
                    .filter_map(|(source, t)| match t.target {
                        ParamTarget::Device { device, param } if device == d.id && d.moves_per_note(param) => Some(dsp::Route { param, source, amount: t.amount, scale: d.params[param].scale() }),
                        _ => None,
                    })
                    .collect(),
                cycle: d.cycle.clone(),
                tuning: d.tuning.as_ref().map(|t| std::sync::Arc::new(t.cents.clone())),
                pattern: d.pattern,
                kit: d.kit.as_ref().map(super::drum_machine::Compiled::new),
                branch: None,
                gather: (d.name == "Scope" && d.plugin.is_none()).then(super::scope::Gather::default),
                outputs: Vec::new(),
                output_delays: Vec::new(),
                hearing: 0,
                params,
                processor,
            })
        })
        .collect();
    let mut devices: Vec<DeviceSlot> = devices;
    // A parallel chain's effects take their output from the device they follow, which renders each
    // output apart; one whose device is gone plays nothing.
    for j in 0..devices.len() {
        let Some(branch) = track.devices.iter().find(|d| d.id == devices[j].id).and_then(|d| d.branch) else { continue };
        let source = devices.iter().position(|s| s.id == branch.source);
        devices[j].branch = Some((source.unwrap_or(usize::MAX), branch.output));
        let Some(src) = source.filter(|s| devices[*s].outputs.is_empty()) else { continue };
        let count = track.devices.iter().find(|d| d.id == branch.source).map_or(0, |d| d.output_capacity());
        devices[src].outputs = vec![Block::default(); count];
        devices[src].output_delays = (0..count).map(|_| DelayLine::default()).collect();
    }
    TrackSnapshot {
        id: track.id,
        regions: if with_notes { regions(track, b) } else { Vec::new() },
        notes,
        expressions,
        devices,
        ears: Vec::new(),
        volume: ParamSource::new(track, ParamTarget::Volume).unwrap(),
        pan: ParamSource::new(track, ParamTarget::Pan).unwrap(),
        audible,
        invert: track.invert,
        group: track.group,
        dest: None,
        state: TrackState::default(),
        delay: DelayLine::default(),
        latency: 0,
        input: if track.group { crate::model::TrackInput::None } else { track.input },
        monitor: track.monitor,
        armed: track.arm,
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
        swing: project.swing(),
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
    // Keys, from other tracks.
    for (i, t) in project.tracks.iter().enumerate() {
        for d in &t.devices {
            let key = d.sidechain.and_then(|from| key_source(&tracks, from)).filter(|key| key.track() != i);
            if let Some(slot) = tracks[i].devices.iter_mut().find(|s| s.id == d.id) {
                slot.sidechain = key;
            }
        }
    }
    let latency_of = |d: &crate::model::Device| b.latency(d);
    let own: Vec<u32> = project.tracks.iter().map(|t| own_latency(t, &latency_of)).collect();
    // Each output with a parallel chain waits for the slowest chain beside it before they are mixed.
    for (i, t) in project.tracks.iter().enumerate() {
        for slot in tracks[i].devices.iter_mut().filter(|s| !s.outputs.is_empty()) {
            let late = branch_latencies(t, slot.id, slot.outputs.len(), &latency_of);
            let most = late.iter().copied().max().unwrap_or(0);
            slot.output_delays = late.iter().map(|l| if most > *l { DelayLine::new((most - l) as usize) } else { DelayLine::default() }).collect();
        }
    }
    let dest: Vec<Option<usize>> = tracks.iter().map(|t| t.dest).collect();
    let depth: Vec<usize> = (0..tracks.len()).map(|i| project.depth(i)).collect();
    let plan = compensation(&own, &dest, &depth);
    for (i, track) in tracks.iter_mut().enumerate() {
        track.latency = own[i];
        if plan.wait[i] > 0 {
            track.delay = DelayLine::new(plan.wait[i] as usize);
        }
    }
    // A sidechain is held back to line up with the signal at the device it keys: what reaches that
    // device is as late as the track's input (for a group, its slowest member) and the plugins
    // before it, in its parallel chain too. A source later than that can't be lined up without
    // holding the track back.
    for (i, t) in project.tracks.iter().enumerate() {
        for (id, late) in lateness(t, plan.reach[i] - own[i], &latency_of) {
            let Some(slot) = tracks[i].devices.iter_mut().find(|s| s.id == id) else { continue };
            slot.late = late;
            let Some(src) = slot.sidechain else { continue };
            let lag = late.saturating_sub(plan.reach.get(src.track()).copied().unwrap_or(0));
            if lag > 0 {
                slot.key_delay = DelayLine::new(lag as usize);
            }
        }
    }
    let mut master = track(&project.master, true, false, &mut b);
    let latency_of = |d: &crate::model::Device| b.latency(d);
    master.latency = own_latency(&project.master, &latency_of);
    let master_late = lateness(&project.master, plan.total, &latency_of);
    for (id, late) in &master_late {
        if let Some(slot) = master.devices.iter_mut().find(|s| s.id == *id) {
            slot.late = *late;
        }
    }
    let latency = plan.total + master.latency;
    // What the Audio modulators and Visualizers listen to, held back as a sidechain is.
    for (i, t) in project.tracks.iter().enumerate() {
        let late = lateness(t, plan.reach[i] - own[i], &latency_of);
        tracks[i].ears = ears(t, sample_rate).into_iter().map(|(ear, from)| placed(ear, from, Some(i), &tracks[i], &tracks, &late, plan.reach[i], &plan.reach, latency)).collect();
    }
    master.ears = ears(&project.master, sample_rate).into_iter().map(|(ear, from)| placed(ear, from, None, &master, &tracks, &master_late, latency, &plan.reach, latency)).collect();
    let mut order: Vec<usize> = (0..tracks.len()).filter(|i| !tracks[*i].group).collect();
    let keys = tracks.iter().flat_map(|t| t.devices.iter().filter_map(|d| d.sidechain));
    let heard = tracks.iter().flat_map(|t| &t.ears).filter_map(|e| if let Listens::To(key) = e.listens { Some(key) } else { None });
    let sources: HashSet<usize> = keys.chain(heard).map(KeySource::track).collect();
    order.sort_by_key(|i| !sources.contains(i));
    let mut groups: Vec<usize> = (0..tracks.len()).filter(|i| tracks[*i].group).collect();
    groups.sort_by_key(|i| std::cmp::Reverse(project.depth(*i)));
    order.extend(groups);
    Box::new(Snapshot {
        latency,
        click: if latency > 0 { DelayLine::new(latency as usize) } else { DelayLine::default() },
        tempo: project.tempo,
        bars: project.bars(),
        metronome: project.settings.metronome,
        meters: project.meters().iter().map(|m| (m.start, m.scale.map_or(0, |s| s.mask()))).collect(),
        swing: b.swing.clone(),
        loop_range: project.loop_range,
        looping,
        tracks,
        order,
        master,
    })
}

/// The track, or the slot on it and the output, a sidechain comes from.
fn key_source(tracks: &[TrackSnapshot], from: Sidechain) -> Option<KeySource> {
    match from {
        Sidechain::Track(id) => tracks.iter().position(|t| t.id == id).map(KeySource::Track),
        Sidechain::Chain(branch) => tracks.iter().enumerate().find_map(|(track, t)| {
            let device = t.devices.iter().position(|s| s.id == branch.source)?;
            Some(KeySource::Chain { track, device, output: branch.output })
        }),
    }
}

/// An ear of `track` (at `index`, or the master) where it listens to `from`, by what `late` has
/// reach each of the track's devices, what `reach` has each track's output, the track's own being
/// `out`, and `latency` the mix.
#[allow(clippy::too_many_arguments)]
fn placed(mut ear: Ear, from: Option<Sidechain>, index: Option<usize>, track: &TrackSnapshot, tracks: &[TrackSnapshot], late: &[(Uid, u32)], out: u32, reach: &[u32], latency: u32) -> Ear {
    let here = late.iter().find(|(id, _)| *id == ear.device).map_or(out, |(_, late)| *late);
    let own = from.is_none_or(|from| from == Sidechain::Track(track.id));
    let heard = if own {
        // An effect's own track is what goes into it; an instrument has nothing before it, and a
        // picture's effect goes with the whole of the track's sound.
        match track.devices.iter().position(|s| s.id == ear.device && s.effect) {
            Some(slot) => {
                ear.listens = Listens::Before(slot);
                here
            }
            None => {
                ear.listens = Listens::After;
                out
            }
        }
    } else if let Some(key) = from.and_then(|from| key_source(tracks, from)).filter(|key| Some(key.track()) != index) {
        ear.listens = Listens::To(key);
        let reach = reach.get(key.track()).copied().unwrap_or(0);
        ear.delay = DelayLine::new(here.saturating_sub(reach) as usize);
        here.max(reach)
    } else {
        ear.listens = Listens::Nothing;
        here
    };
    ear.ahead = latency.saturating_sub(heard);
    ear
}

/// How late what reaches each of a track's devices is, its input being `input` late: by the devices
/// before it, in its parallel chain too.
fn lateness(track: &Track, input: u32, latency_of: &dyn Fn(&crate::model::Device) -> u32) -> Vec<(Uid, u32)> {
    let mut out = Vec::new();
    let mut before = input;
    for d in track.devices.iter().filter(|d| d.branch.is_none()) {
        out.push((d.id, before));
        before += latency_of(d);
        let mut slowest = 0;
        for output in 0..d.output_capacity() {
            let mut at = before;
            for j in track.chain(Some(crate::model::Branch { source: d.id, output })) {
                out.push((track.devices[j].id, at));
                at += latency_of(&track.devices[j]);
            }
            slowest = slowest.max(at - before);
        }
        before += slowest;
    }
    out
}

/// How late each of a device's outputs comes out of the parallel chain on it.
fn branch_latencies(track: &Track, source: Uid, outputs: usize, latency_of: &dyn Fn(&crate::model::Device) -> u32) -> Vec<u32> {
    (0..outputs).map(|output| track.chain(Some(crate::model::Branch { source, output })).iter().map(|j| latency_of(&track.devices[*j])).sum()).collect()
}

/// A track's own latency: its chain's plugins', with the slowest parallel chain on each device's
/// outputs.
fn own_latency(track: &Track, latency_of: &dyn Fn(&crate::model::Device) -> u32) -> u32 {
    track
        .devices
        .iter()
        .filter(|d| d.branch.is_none())
        .map(|d| latency_of(d) + branch_latencies(track, d.id, d.output_capacity(), latency_of).into_iter().max().unwrap_or(0))
        .sum()
}

#[cfg(test)]
mod compensation_tests {
    use super::*;

    #[test]
    fn the_slowest_parallel_chain_makes_the_track_late() {
        use crate::model::{Branch, Device, Track, Uid};
        let mut track = Track::new(Uid(1), "Drums", eframe::egui::Color32::WHITE);
        track.devices.push(Device::create("Drum Machine", Uid(2)).unwrap());
        track.devices.push(Device::create("Compressor", Uid(3)).unwrap());
        // Stand-ins for plugins: a Delay 100 samples late, a Reverb 30.
        let latency_of = |d: &Device| match d.name.as_str() {
            "Delay" => 100,
            "Reverb" => 30,
            _ => 0,
        };
        for (id, name, output) in [(4, "Delay", 0), (5, "Reverb", 0), (6, "Reverb", 2)] {
            track.insert_in_chain(Device::create(name, Uid(id)).unwrap(), Some(Branch { source: Uid(2), output }), 9);
        }
        let late = branch_latencies(&track, Uid(2), 16, &latency_of);
        assert_eq!((late[0], late[1], late[2]), (130, 0, 30));
        assert_eq!(own_latency(&track, &latency_of), 130, "the main chain adds nothing, the kick's chain is the slowest");
        assert_eq!(track.chain(Some(Branch { source: Uid(2), output: 0 })).iter().map(|i| track.devices[*i].id.0).collect::<Vec<_>>(), vec![4, 5]);
    }

    #[test]
    fn notes_expressions_move_an_instruments_own_parameters_note_by_note_and_the_rest_by_the_latest() {
        use crate::model::{Device, ModSource, Modulation, Modulator, ParamTarget, Project, eq, poly};
        let mut project = Project::empty();
        let t = project.add_track("Synth");
        let index = project.track_index(t).unwrap();
        let (synth, fx) = (project.new_id(), project.new_id());
        project.tracks[index].devices.push(Device::create("Polysynth", synth).unwrap());
        project.tracks[index].devices.push(Device::create("EQ", fx).unwrap());
        // The Polysynth's pressure also moves the EQ's output, and an EQ's own timbre modulator its first band.
        let output = ParamTarget::Device { device: fx, param: eq::OUTPUT };
        project.tracks[index].devices[0].modulators[0].set_amount(output, 0.5);
        let band = ParamTarget::Device { device: fx, param: eq::band(0, eq::GAIN) };
        project.tracks[index].devices[1].modulators.push(Modulator::expression(ModSource::Timbre, vec![Modulation { target: band, amount: -0.25 }]));
        let snapshot = build(&project, false, None, 48000.0, &mut HashSet::new(), None, None, &mut HashSet::new());
        let track = snapshot.tracks.iter().find(|x| x.id == t).unwrap();
        // The Polysynth's own cutoff goes to it note by note, and moves nothing here.
        assert!(track.devices[0].routes.iter().any(|r| r.param == poly::CUTOFF && r.source == ModSource::Pressure));
        let cutoff = &track.devices[0].params[poly::CUTOFF];
        assert_eq!(cutoff.at(0.0, [0.0, 1.0, 0.0], &[]), cutoff.at(0.0, [0.0; 3], &[]), "not by the latest note's");
        // The EQ's go by the track's latest note's: full pressure half its output's range up (24 dB
        // of 48), full timbre a quarter of its band's gain down (12 dB of 48).
        let (out, gain) = (&track.devices[1].params[eq::OUTPUT], &track.devices[1].params[eq::band(0, eq::GAIN)]);
        assert!((out.at(0.0, [0.0, 1.0, 0.0], &[]) - out.at(0.0, [0.0; 3], &[]) - 24.0).abs() < 1e-3, "{}", out.at(0.0, [0.0, 1.0, 0.0], &[]));
        assert!((gain.at(0.0, [0.0, 0.0, 1.0], &[]) - gain.at(0.0, [0.0; 3], &[]) + 12.0).abs() < 1e-3, "{}", gain.at(0.0, [0.0, 0.0, 1.0], &[]));
        assert!(track.devices[1].routes.is_empty(), "an EQ plays no notes apart");
    }

    #[test]
    fn a_compressor_looking_ahead_makes_its_track_late_and_the_others_wait() {
        use crate::model::{Device, ParamTarget, Project, compressor as c};
        let mut project = Project::empty();
        let (a, _) = (project.add_track("Squashed"), project.add_track("Dry"));
        let index = project.track_index(a).unwrap();
        let id = project.new_id();
        let mut comp = Device::create("Compressor", id).unwrap();
        comp.params[c::LOOKAHEAD].value = comp.params[c::LOOKAHEAD].normalize(3.0);
        project.tracks[index].devices.push(comp);
        let target = ParamTarget::Device { device: id, param: c::LOOKAHEAD };
        assert!(!project.tracks[index].automatable(target), "its lookahead sets its latency, so nothing moves it");
        let lane = project.tracks[index].ensure_lane(target);
        project.tracks[index].automation[lane].points.push(crate::model::AutomationPoint::new(0.0, 0.0));
        let snapshot = build(&project, false, None, 48000.0, &mut HashSet::new(), None, None, &mut HashSet::new());
        assert_eq!(snapshot.latency, 480, "10 ms late, the mix waits for it");
        let late = snapshot.tracks.iter().find(|t| t.id == a).unwrap();
        assert_eq!((late.latency, late.delay.len()), (480, 0));
        let dry = snapshot.tracks.iter().find(|t| t.id != a).unwrap();
        assert_eq!(dry.delay.len(), 480, "the other track is held back to meet it");
        assert_eq!(late.devices[0].params[c::LOOKAHEAD].at(0.0, [0.0; 3], &[]), 3.0, "its lane does nothing");
        project.tracks[index].devices[0].enabled = false;
        let snapshot = build(&project, false, None, 48000.0, &mut HashSet::new(), None, None, &mut HashSet::new());
        assert_eq!(snapshot.latency, 0, "off, it is not late");
    }

    #[test]
    fn every_path_lines_up_where_it_is_summed() {
        // 0: kick (no plugins), 1: group, 2: bass in the group with a 64-sample plugin,
        // 3: pad in the group, 4: vocal with a 256-sample limiter.
        let own = [0, 32, 64, 0, 256];
        let dest = [None, None, Some(1), Some(1), None];
        let depth = [0, 0, 1, 1, 0];
        let plan = compensation(&own, &dest, &depth);
        let wait = &plan.wait;
        assert_eq!(plan.total, 256, "the mix is as late as its slowest path");
        assert_eq!(plan.reach[1], 32 + 64, "a group's output is late by its own plugins and its slowest member");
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
