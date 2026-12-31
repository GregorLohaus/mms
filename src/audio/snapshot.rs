use std::collections::HashSet;

use std::sync::Arc;

use super::convolve::{Impulse, Prompt, Response};
use super::dsp::{self, Block, NoteBuffer, NoteOn, Processor};
use super::ears::{Ear, Listens, Projector};
use super::tap::{self, At, Tap};
use super::stretch::{self, Stretcher};
use crate::audio_data::AudioBuffer;
use crate::media_cache::MediaCache;
use crate::plugin::Plugins;
use crate::model::{comp, AudioSource, AutomationLane, ClipContent, Flow, Modulator, Turn, Param, ParamTarget, Project, StretchMode, Track, TrackInput, Uid, WarpMarker};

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
        let ear = |device: Uid, id: u32| track.ears().position(|(d, m, _)| d.id == device && m.is_some_and(|m| m.id == id));
        let followers = track.followers(target).filter_map(|(device, id, amount)| Some((ear(device, id)?, amount))).collect();
        Some(Self { param, lane, mods, expressions, followers })
    }

    /// Whether anything moves it.
    fn moves(&self) -> bool {
        self.lane.is_some() || !self.mods.is_empty() || !self.expressions.is_empty() || !self.followers.is_empty()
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

/// What on a track listens to a sound for something other than its own, in the order of the model's
/// `Track::ears`. Where one is picked for it is found with the graph's edges (see `build`).
fn ears(track: &Track, slots: &[DeviceSlot], sample_rate: f32) -> Vec<Ear> {
    let placed = |(d, m, from): (&crate::model::Device, Option<&Modulator>, Option<AudioSource>)| {
        let mut ear = m.map_or_else(|| Ear::showing(d.id), |m| Ear::following(d.id, m.id, &m.follow, sample_rate));
        if from.is_none() {
            // An effect's own track is what goes into it; an instrument has nothing before it, and a
            // picture's effect goes with the whole of the track's sound.
            ear.listens = slots.iter().position(|s| s.id == d.id && s.effect).map_or(Listens::After, Listens::Before);
        }
        ear
    };
    track.ears().map(placed).collect()
}

pub struct DeviceSlot {
    pub id: Uid,
    pub enabled: bool,
    /// Whether it has a processor, here or in the snapshot before: a plugin that isn't installed has
    /// none, nor does one restarting, which must let go of the one it had.
    pub plays: bool,
    pub instrument: bool,
    /// Whether sound goes into it, rather than notes.
    pub effect: bool,
    /// What keys it.
    pub sidechain: Option<tap::From>,
    pub key: Block,
    /// Holds the sidechain back so it lines up with the signal reaching this device.
    pub key_delay: DelayLine,
    /// And holds what reaches it back, in a parallel chain, to line up with a sidechain from beside it
    /// that comes later.
    pub meets: DelayLine,
    /// How many samples late what reaches this device is: by the devices before it.
    pub late: u32,
    /// And how many it makes it later itself.
    pub latency: u32,
    /// For an instrument, which plays its notes as they come: holds its sound back by `late`, each
    /// of its outputs, to line up with what it plays beside; none where that comes on time.
    pub own: Vec<DelayLine>,
    /// And holds back what it plays beside by its own latency.
    pub beside: DelayLine,
    /// An instrument that has to be played apart from what is beside it, for these or for a tap.
    pub apart: bool,
    pub samples: Vec<Option<std::sync::Arc<crate::audio_data::AudioBuffer>>>,
    pub cycle: Option<crate::model::Cycle>,
    pub shapes: Vec<crate::model::Cycle>,
    /// Its tuning from a scale file, for a Polysynth.
    pub tuning: Option<std::sync::Arc<Vec<f64>>>,
    pub pattern: Option<crate::model::Pattern>,
    pub kit: Option<Box<super::drum_machine::Compiled>>,
    /// For an instrument that plays films as samples.
    pub projector: Option<Projector>,
    /// What a Sampler plays.
    pub zones: Option<std::sync::Arc<super::sampler::Set>>,
    /// For an effect in a parallel chain: the slot of the device whose output it takes, and which.
    pub branch: Option<(usize, usize)>,
    /// For a Scope device: its sound being gathered for the Scope panel.
    pub gather: Option<super::scope::Gather>,
    /// For a device with parallel chains on its outputs: a block for each output, rendered apart.
    pub outputs: Vec<Block>,
    /// In which order those chains' devices, by slot, and the outputs are played.
    pub turns: Vec<Turn>,
    /// Holds each of those outputs back to line up with the slowest of their chains.
    pub output_delays: Vec<DelayLine>,
    /// Where the device has what they are mixed at, and which of them are heard, as gains.
    pub mix: Option<crate::model::OutputMix>,
    pub switches: super::outputs::Gains,
    /// Samples left in which the device still reports what it hears (probes, taps) with the song
    /// stopped: sound in or out starts them again.
    pub hearing: u32,
    /// How long it has had nothing to do.
    pub rest: super::rest::Rest,
    pub params: Vec<ParamSource>,
    /// Which of them something moves. The others are where they are for as long as the snapshot is played: a
    /// plugin may have a thousand, too many to go through in every slice.
    pub moving: Vec<usize>,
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
    /// What it is playing; once it has played, what goes on to where it plays.
    pub block: Block,
    pub out: Block,
    pub ahead: Option<super::render::Given>,
    /// The ends of notes a note effect made of keys still held, when it was taken away.
    pub let_go: NoteBuffer,
}

/// A take of a comped clip as it plays: its id, its buffer and reversed buffer, and how much later
/// in it than in the clip's own file.
type TakeBuffers = (u32, Arc<AudioBuffer>, Option<Arc<AudioBuffer>>, f64);

/// How many samples a region takes to go into its file with other notes.
pub const CHANGED: usize = 480;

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
    /// What it read before, where that changed while it played, and for how many samples it has gone
    /// from that into this (up to `CHANGED`; it is kept after, not to be freed on the audio thread).
    pub was: Option<(Arc<AudioBuffer>, usize)>,
    pub stretcher: Option<Box<dyn Stretcher>>,
    pub fades: Vec<(f64, f64, bool)>,
    /// For a clip on the grid when the song swings: the swing, and where the region starts as
    /// written. `start` and `end` are where it is heard.
    pub swing: Option<(crate::model::Swing, f64)>,
}

/// What a track sends to a return.
pub struct SendSlot {
    pub to: Uid,
    /// Where the return is in the snapshot.
    pub dest: Option<usize>,
    pub amount: ParamSource,
    /// Taken before the fader.
    pub pre: bool,
    pub heard: bool,
    /// Holds it back so it lines up with what else is sent there.
    pub delay: DelayLine,
    pub gains: [f32; 2],
    /// How many samples of what was sent are still in `delay`.
    pub held: usize,
    /// What it sends of the slice, when there is anything.
    pub block: Block,
    pub sent: bool,
}

/// Something played into a track: another's sound, or what that sends it by the send given.
#[derive(Clone, Copy)]
pub struct Feed {
    pub track: usize,
    pub send: Option<usize>,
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
    /// It plays what others play into its bus, as a group and a return do.
    pub fed: bool,
    pub dest: Option<usize>,
    /// What plays into its bus, in the order it is added up in.
    pub feeds: Vec<Feed>,
    pub sends: Vec<SendSlot>,
    pub state: TrackState,
    /// Plugin delay compensation: holds the track back so it lines up with slower tracks where it's summed.
    pub delay: DelayLine,
    /// The latency of its own plugins, in samples.
    pub latency: u32,
    /// The input it monitors, when, and whether it is armed.
    pub input: TrackInput,
    pub monitor: crate::model::Monitor,
    pub armed: bool,
    /// What others take of it.
    pub taps: Vec<Tap>,
    /// What it takes of another track for its input, and how late that is.
    pub takes: Option<(tap::From, u32)>,
    /// Armed, that kept until it sounds, to be recorded.
    pub kept: Option<tap::Kept>,
    /// Holds its clips back to line up with it.
    pub clips: DelayLine,
}

impl TrackSnapshot {
    /// The tap of `source`, which is `at` a place on it: the one there is, or a new one.
    fn listen(&mut self, source: AudioSource, at: At) -> usize {
        if let At::Device(slot) = at {
            self.devices[slot].apart |= self.devices[slot].instrument;
        }
        self.taps.iter().position(|t| t.source == source).unwrap_or_else(|| {
            self.taps.push(Tap::new(source, at));
            self.taps.len() - 1
        })
    }
}

/// How a delay goes from what it was to another without a click or a gap: it plays on as it was
/// until what the new one plays has come in, then fades over. All that change together by as much
/// go over together, so what is in step stays so.
#[derive(Clone, Copy, Default)]
pub(super) struct Crossing {
    /// Samples until it is over.
    left: usize,
}

impl Crossing {
    /// How long it fades, in samples: about 10 ms.
    const FADE: usize = 480;

    /// To a delay of `delay` samples.
    pub(super) fn to(delay: usize) -> Self {
        Self { left: delay + Self::FADE }
    }

    /// How far over it is at the next sample, 0 to 1; none once it is all the way.
    pub(super) fn next(&mut self) -> Option<f64> {
        self.left = self.left.checked_sub(1)?;
        Some(0.5 + 0.5 * (std::f64::consts::PI * (self.left as f64 / Self::FADE as f64).min(1.0)).cos())
    }

    /// Whether it hasn't started to fade.
    pub(super) fn waits(&self) -> bool {
        self.left > Self::FADE
    }
}

#[derive(Default)]
struct Ring {
    buffer: Vec<[f32; 2]>,
    at: usize,
}

impl Ring {
    fn pass(&mut self, frame: [f32; 2]) -> [f32; 2] {
        if self.buffer.is_empty() {
            return frame;
        }
        let out = std::mem::replace(&mut self.buffer[self.at], frame);
        self.at = (self.at + 1) % self.buffer.len();
        out
    }
}

#[derive(Default)]
pub struct DelayLine {
    ring: Ring,
    /// What it goes on from, where that held back by another time, until it has gone over.
    was: Ring,
    crossing: Crossing,
    /// How many samples at least have gone in since the last that weren't silent; none before the first.
    silent: Option<usize>,
}

impl DelayLine {
    pub fn new(samples: usize) -> Self {
        Self { ring: Ring { buffer: vec![[0.0; 2]; samples], at: 0 }, ..Self::default() }
    }

    pub fn len(&self) -> usize {
        self.ring.buffer.len()
    }

    /// Takes over from the line that was in its place, what that still holds with it.
    pub fn go_on(&mut self, old: &mut DelayLine) {
        if self.len() == old.len() {
            std::mem::swap(self, old);
            return;
        }
        // With nothing in it that is heard there is nothing to go on from: what comes is late at once.
        if old.silent.is_none_or(|silent| silent > old.len().max(old.crossing.left)) {
            return;
        }
        self.silent = old.silent;
        // What is heard of it: one that hasn't gone over yet is still the one before.
        std::mem::swap(&mut self.was, if old.crossing.waits() { &mut old.was } else { &mut old.ring });
        self.crossing = Crossing::to(self.len());
    }

    pub fn process(&mut self, block: &mut Block, len: usize) {
        let sounds = block.l[..len].iter().chain(&block.r[..len]).any(|x| *x != 0.0);
        self.silent = if sounds { Some(0) } else { self.silent.map(|silent| silent.saturating_add(len)) };
        if self.len() == 0 && self.crossing.left == 0 {
            return;
        }
        for i in 0..len {
            let frame = [block.l[i], block.r[i]];
            let mut out = self.ring.pass(frame);
            if let Some(over) = self.crossing.next() {
                let was = self.was.pass(frame);
                out = std::array::from_fn(|side| was[side] + (out[side] - was[side]) * over as f32);
            }
            (block.l[i], block.r[i]) = (out[0], out[1]);
        }
    }
}

pub struct Snapshot {
    /// How late the mix is, in samples: the master's plugins and the slowest path to it.
    pub latency: u32,
    /// Holds the metronome back by `latency`, so it clicks with what it plays along to.
    pub click: DelayLine,
    pub tempo: f64,
    pub bars: crate::model::Bars,
    pub metronome: bool,
    /// The song's scale from each section's start on.
    pub scales: Vec<(f64, Option<crate::model::Scale>)>,
    /// The song's swing: automation and modulators are read where the playhead is written.
    pub swing: crate::model::Swing,
    /// The order the tracks are played in, and which wait for which.
    pub plan: super::crew::Plan,
    /// The tracks that play straight into the master, in that order.
    pub mixed: Vec<usize>,
    pub loop_range: (f64, f64),
    pub looping: bool,
    pub tracks: Vec<TrackSnapshot>,
    pub master: TrackSnapshot,
}

impl Snapshot {
    /// How many there are in it that tell of what is heard: Audio modulators, Visualizers, and
    /// instruments that play films.
    pub fn telling(&self) -> usize {
        let tracks = self.tracks.iter().chain(std::iter::once(&self.master));
        tracks.map(|t| t.ears.len() + t.devices.iter().filter(|d| d.projector.is_some()).count()).sum()
    }

    pub fn empty() -> Box<Self> {
        let project = Project::empty();
        let mut known = Known::default();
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
    // What any of the notes moves. The notes take turns on the channels, so one that leaves some of
    // it at rest says so, or it would go on with what the last on its channel left there.
    let moved: Vec<_> = crate::model::ExpressionKind::ALL.into_iter().filter(|kind| laid.iter().any(|n| !n.curve(*kind).is_empty())).collect();
    let panned = laid.iter().any(|n| n.pan.abs() > 1e-4);
    let mut expressions = Vec::new();
    let mut channel = 0;
    let events = laid
        .into_iter()
        .map(|mut n| {
            let ch = if n.expressive() {
                channel = channel % 15 + 1;
                for &kind in &moved {
                    let mut points = std::mem::take(n.curve_mut(kind));
                    if points.is_empty() {
                        points = kind.curve(&[(0.0, kind.rest())]);
                    }
                    expressions.push(ExpressionSnapshot { start: n.start, end: n.end(), channel, kind, points });
                }
                // Pan holds through the note, a curve of one point.
                if panned {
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
    previous: Known,
    known: &'a mut Known,
    plugins: Option<&'a mut Plugins>,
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
        // What is heard is the file with the notes the clip changes.
        let heard = media.retuned(path, &m.pitch).unwrap_or_else(|| buffer.clone());
        let reversed_buffer = if any_reversed { media.retuned_reversed(path, &m.pitch) } else { None };
        let (fin, fout) = clip.fades();
        // At a looped clip's ends it fades too, over all its passes.
        let ends = clip.active_loop().map(|_| clip.end_fades()).unwrap_or_default();
        // A comped clip plays each take where the comp picks it, crossfading where it switches.
        let half = m.comp_half(spb);
        let takes: Vec<TakeBuffers> = if m.takes.is_empty() {
            Vec::new()
        } else {
            m.takes
                .iter()
                .filter_map(|t| {
                    let path = t.path.as_deref()?;
                    let buffer = media.retuned(path, &t.pitch)?;
                    let reversed = if any_reversed { media.retuned_reversed(path, &t.pitch) } else { None };
                    Some((t.id, buffer, reversed, t.shift))
                })
                .collect()
        };
        let mut index = 0;
        for piece in clip.pieces() {
            let pass = clip.pass(&piece);
            // Each slice plays on its own, past its edges where it crossfades, fading in and out.
            for (stretch, _) in m.slices.stretches(piece.content, piece.content + (piece.end - piece.start), clip.visible_content()) {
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
                            _ => (heard.clone(), 0.0),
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
                    let mut fades = vec![(swing.heard(pass.0), fin, true), (swing.heard(pass.1), fout, false)];
                    fades.push((swing.heard(piece.start + (stretch.from - piece.content)), stretch.fade_in, true));
                    fades.push((swing.heard(piece.start + (stretch.to - piece.content)), stretch.fade_out, false));
                    fades.extend([(swing.heard(clip.start), ends.0, true), (swing.heard(clip.end()), ends.1, false)]);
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
                        gain: m.gain * stretch.gain,
                        markers,
                        slices: cuts
                            .iter()
                            .map(|&(beat, from, to)| ((swing.heard(written + beat - offset) - start) * samples_per_beat, from + moved, to + moved))
                            .collect(),
                        buffer,
                        was: None,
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

/// The devices whose processors the renderer has, and what each was made of, for those made of more
/// than their name: a script.
pub type Known = std::collections::HashMap<Uid, u64>;

fn track(track: &Track, with_notes: bool, b: &mut Builder) -> TrackSnapshot {
    let (notes, expressions) = if with_notes { notes(track, &b.silent, &b.swing) } else { (Vec::new(), Vec::new()) };
    let devices = track
        .devices
        .iter()
        .filter_map(|d| {
            // One made anew takes over from the one there was (see `NoteEffect::take_over`).
            let made_of = d.script.as_ref().map_or(0, |s| s.version());
            let there = b.previous.get(&d.id) == Some(&made_of);
            let processor = if there {
                None
            } else if d.plugin.as_ref().is_some_and(|p| p.format != crate::model::PluginFormat::Ofx) {
                b.plugins.as_mut().and_then(|p| p.processor(d, b.sample_rate)).map(Processor::Plugin)
            } else if let Some(script) = &d.script {
                Some(match script.language {
                    crate::script::Language::Notes => super::script::processor(&script.plays),
                    crate::script::Language::Sound => super::audio_script::processor(&script.plays, b.sample_rate),
                    crate::script::Language::Instrument => super::instrument_script::processor(&script.plays, b.sample_rate),
                })
            } else {
                dsp::create(&d.name, b.sample_rate)
            };
            // One that isn't installed here lets through what comes to it, as one that is off does.
            let there = there || processor.is_some();
            if there {
                b.known.insert(d.id, made_of);
            } else if !d.sounds() {
                return None;
            }
            let params: Vec<ParamSource> = (0..d.params.len())
                .filter_map(|param| ParamSource::new(track, ParamTarget::Device { device: d.id, param }))
                .collect();
            Some(DeviceSlot {
                id: d.id,
                enabled: d.on() && there,
                plays: there,
                instrument: d.kind == crate::model::DeviceKind::Instrument,
                effect: d.kind == crate::model::DeviceKind::AudioFx,
                // Found once every track is in (see `build`).
                sidechain: None,
                key: Block::default(),
                key_delay: DelayLine::default(),
                meets: DelayLine::default(),
                late: 0,
                latency: b.latency(d),
                own: Vec::new(),
                beside: DelayLine::default(),
                apart: false,
                samples: {
                    let samples: Vec<_> = d.samples.iter().filter(|_| !d.reads_samples()).map(|m| b.media.as_mut()?.played(m.as_ref()?)).collect();
                    if d.plugin.is_none() {
                        // Its impulse response is built here, before the audio thread needs it.
                        for buffer in samples.iter().flatten() {
                            match d.name.as_str() {
                                "Reverb" | "String Synth" => drop(Impulse::ensure(buffer, b.sample_rate as u32)),
                                "Amp" => drop(Prompt::ensure(buffer, b.sample_rate as u32)),
                                _ => {}
                            }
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
                                crate::audio::sample::ensure_sample_mips(buffer);
                            }
                        }
                    }
                    samples
                },
                moving: params.iter().enumerate().filter(|(_, p)| p.moves()).map(|(i, _)| i).collect(),
                values: params.iter().map(|p| p.param.denormalize(p.param.value)).collect(),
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
                shapes: d.shapes.clone(),
                tuning: d.tuning.as_ref().map(|t| std::sync::Arc::new(t.cents.clone())),
                pattern: d.pattern,
                kit: d.kit.as_ref().map(super::drum_machine::Compiled::new),
                zones: match (&d.sampler, &d.script, b.media.as_mut()) {
                    (Some(s), _, Some(media)) => Some(super::sampler::Set::new(d.id, s, media)),
                    (_, Some(script), Some(media)) => script.said().as_ref().as_ref().ok().and_then(|said| said.instrument()).filter(|plan| !plan.reads.is_empty()).map(|plan| super::sampler::Set::of_script(d.id, plan, &d.samples, media)),
                    _ => None,
                },
                projector: d.plays_films().then(|| Projector { pads: (0..d.samples.len()).map(|pad| d.film(pad as u32).is_some()).collect(), ..Projector::default() }),
                branch: None,
                gather: (d.name == "Scope" && d.plugin.is_none()).then(super::scope::Gather::default),
                outputs: Vec::new(),
                turns: Vec::new(),
                output_delays: Vec::new(),
                mix: d.output_mix(),
                switches: Default::default(),
                hearing: 0,
                rest: Default::default(),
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
        if let Some(source) = source {
            play_outputs(track, &mut devices[source]);
        }
    }
    TrackSnapshot {
        feeds: Vec::new(),
        id: track.id,
        regions: if with_notes { regions(track, b) } else { Vec::new() },
        notes,
        expressions,
        devices,
        ears: Vec::new(),
        volume: ParamSource::new(track, ParamTarget::Volume).unwrap(),
        pan: ParamSource::new(track, ParamTarget::Pan).unwrap(),
        audible: true,
        invert: track.invert,
        fed: !track.takes_clips(),
        dest: None,
        sends: track
            .sends
            .iter()
            .filter_map(|send| {
                let amount = ParamSource::new(track, ParamTarget::Send(send.to))?;
                Some(SendSlot { to: send.to, dest: None, amount, pre: send.pre, heard: false, delay: DelayLine::default(), gains: [0.0; 2], held: 0, block: Block::default(), sent: false })
            })
            .collect(),
        state: TrackState::default(),
        delay: DelayLine::default(),
        latency: 0,
        input: if track.takes_clips() { track.input } else { TrackInput::None },
        monitor: track.monitor,
        armed: track.arm,
        taps: Vec::new(),
        takes: None,
        kept: None,
        clips: DelayLine::default(),
    }
}

/// Has a device of `track` render each of its outputs apart.
fn play_outputs(track: &Track, slot: &mut DeviceSlot) {
    if slot.outputs.is_empty() {
        let count = track.devices.iter().find(|d| d.id == slot.id).map_or(0, |d| d.output_capacity());
        slot.outputs = vec![Block::default(); count];
        slot.output_delays = (0..count).map(|_| DelayLine::default()).collect();
    }
}

/// Has the track in the snapshot at `from` listened in on for `source`, which is on it: which tap
/// that is, and how much later what comes out there is than what comes into the track.
fn listen(project: &Project, tracks: &mut [TrackSnapshot], from: usize, late: &Lateness, source: AudioSource) -> Option<(tap::From, u32)> {
    let (track, snapshot) = (&project.tracks[from], &mut tracks[from]);
    // What stands in for a plugin that isn't installed here is what plays there.
    let slot = |id: Uid| snapshot.devices.iter().position(|s| s.id == track.played(id));
    let at = match source {
        AudioSource::Before(_) => At::Before,
        AudioSource::Track(_) => At::Track,
        AudioSource::Fader(_) => At::Fader,
        AudioSource::Device(id) => At::Device(slot(id)?),
        AudioSource::Output(b) => {
            let slot = slot(b.source)?;
            play_outputs(track, &mut snapshot.devices[slot]);
            At::Output(slot, b.output)
        }
    };
    let late = late.of(track, source)?;
    Some((tap::From { track: from, tap: snapshot.listen(source, at) }, late))
}

#[allow(clippy::too_many_arguments)]
pub fn build(
    project: &Project,
    looping: bool,
    silent: Silent,
    sample_rate: f32,
    known: &mut Known,
    plugins: Option<&mut Plugins>,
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
    let mut tracks: Vec<TrackSnapshot> = project.tracks.iter().map(|t| track(t, t.takes_clips(), &mut b)).collect();
    let mut master = track(&project.master, false, &mut b);
    let latency_of = |d: &crate::model::Device| b.latency(d);
    // The tracks and, after them as in the graph, the master.
    let nodes = || project.tracks.iter().chain(std::iter::once(&project.master));
    let late: Vec<Lateness> = nodes().map(|t| lateness(t, &latency_of)).collect();
    let mut ears: Vec<Vec<Ear>> = nodes().zip(tracks.iter().chain(std::iter::once(&master))).map(|(t, made)| ears(t, &made.devices, sample_rate)).collect();
    // Every way sound goes from one to another: how late what goes along it leaves the one, and is
    // wanted at the other.
    let mut graph = project.graph();
    let heard = project.heard_along(&graph);
    let mut taken = vec![None; graph.edges.len()];
    for (edge, taken) in graph.edges.iter_mut().zip(&mut taken) {
        let to = project.tracks.get(edge.to).unwrap_or(&project.master);
        // What is listened in on, and the device it is for.
        let (source, device) = match edge.flow {
            Flow::Output | Flow::Send(_) => (None, None),
            Flow::Input => (if let TrackInput::Source(source) = to.input { Some(source) } else { None }, None),
            Flow::Key(k) => (to.devices[k].sidechain, Some(to.devices[k].id)),
            Flow::Ear(k) => to.ears().nth(k).map_or((None, None), |(d, _, from)| (from, Some(d.id))),
        };
        edge.late = late[edge.from].track;
        if let Some(source) = source {
            *taken = listen(project, &mut tracks, edge.from, &late[edge.from], source);
            edge.late = taken.map_or(0, |(_, late)| late);
        }
        if let Some(device) = device {
            edge.wanted = late[edge.to].before(device);
        }
    }
    let timing = graph.timing();
    let latency = timing.input[project.tracks.len()] + late[project.tracks.len()].track;
    for (i, (track, late)) in tracks.iter_mut().chain(std::iter::once(&mut master)).zip(&late).enumerate() {
        track.latency = late.track;
        order_outputs(project.tracks.get(i).unwrap_or(&project.master), track);
        line_up(track, late, timing.input[i]);
        // What an instrument plays is held back to come with all else there is then.
        track.devices.iter_mut().filter_map(|d| d.projector.as_mut()).for_each(|p| p.ahead = latency);
        // The Scope draws all of them as they are in the mix, by where in the song that is.
        for slot in &mut track.devices {
            if let Some(gather) = &mut slot.gather {
                gather.line = DelayLine::new(latency.saturating_sub(slot.late) as usize);
            }
        }
        for ear in &mut ears[i] {
            let heard = if ear.listens == Listens::After { late.track } else { late.before(ear.device) };
            ear.ahead = latency.saturating_sub(timing.input[i] + heard);
        }
    }
    for (n, (edge, wait)) in graph.edges.iter().zip(&timing.wait).enumerate() {
        let line = DelayLine::new(*wait as usize);
        match edge.flow {
            Flow::Output => {
                let track = &mut tracks[edge.from];
                (track.dest, track.audible, track.delay) = (Some(edge.to).filter(|to| *to < project.tracks.len()), heard[n], line);
            }
            Flow::Send(k) => {
                let send = &mut tracks[edge.from].sends[k];
                (send.dest, send.heard, send.delay) = (Some(edge.to), heard[n], line);
            }
            Flow::Input | Flow::Key(_) | Flow::Ear(_) => {
                let Some((from, late)) = taken[n] else { continue };
                if let Some(tap) = tracks[from.track].taps.get_mut(from.tap) {
                    tap.open = heard[n];
                }
                match edge.flow {
                    // All a track plays beside its input waits for that, so it is never held back.
                    Flow::Input => tracks[edge.to].takes = Some((from, timing.input[edge.from] + late)),
                    Flow::Key(k) => {
                        let id = project.tracks[edge.to].devices[k].id;
                        let Some(slot) = tracks[edge.to].devices.iter_mut().find(|s| s.id == id) else { continue };
                        slot.sidechain = Some(from);
                        // One that comes later than it is wanted can't be lined up without holding
                        // the track back, which only what has to meet it does. An instrument plays ahead of all that is late.
                        if !slot.instrument {
                            slot.key_delay = line;
                        }
                    }
                    // The same goes for what moves by one: it is heard later than what reaches its
                    // device where it comes later, and at once for one that plays.
                    Flow::Ear(k) => {
                        let ear = &mut ears[edge.to][k];
                        let plays = tracks.get(edge.to).unwrap_or(&master).devices.iter().any(|s| s.id == ear.device && !s.effect);
                        ear.listens = Listens::To(from);
                        ear.delay = if plays { DelayLine::default() } else { line };
                        ear.ahead = latency.saturating_sub(timing.input[edge.from] + late + ear.delay.len() as u32);
                    }
                    Flow::Output | Flow::Send(_) => {}
                }
            }
        }
    }
    for (track, ears) in tracks.iter_mut().chain(std::iter::once(&mut master)).zip(ears) {
        track.ears = ears;
    }
    let order: Vec<usize> = graph.order().into_iter().filter(|n| *n < tracks.len()).collect();
    // What goes into each, from those played before it: what one played later sends comes too late.
    let mut mixed = Vec::new();
    for (p, &from) in order.iter().enumerate() {
        let sends = tracks[from].sends.iter().enumerate().map(|(k, s)| (s.dest, Some(k)));
        let goes: Vec<_> = std::iter::once((tracks[from].dest, None)).chain(sends).collect();
        for (to, send) in goes {
            match to {
                Some(to) if order[p + 1..].contains(&to) => tracks[to].feeds.push(Feed { track: from, send }),
                None if send.is_none() => mixed.push(from),
                _ => {}
            }
        }
    }
    let plan = super::crew::Plan::new(order, graph.edges.iter().map(|e| (e.from, e.to)));
    for track in tracks.iter_mut().filter(|t| t.armed && t.takes.is_some()) {
        track.kept = Some(tap::Kept::new(latency, sample_rate));
    }
    Box::new(Snapshot {
        latency,
        click: if latency > 0 { DelayLine::new(latency as usize) } else { DelayLine::default() },
        tempo: project.tempo,
        bars: project.bars(),
        metronome: project.settings.metronome,
        scales: project.meters().iter().map(|m| (m.start, m.scale)).collect(),
        swing: b.swing.clone(),
        loop_range: project.loop_range,
        looping,
        tracks,
        plan,
        mixed,
        master,
    })
}

/// How late what a device takes and what it gives are, in samples.
struct Late {
    device: Uid,
    before: u32,
    /// How much of that it waits for what keys it, from beside it.
    meets: u32,
    /// What comes out of the chain on each of its outputs, before the others are waited for.
    outputs: Vec<u32>,
    /// What comes out of it, or out of the slowest of those chains.
    after: u32,
}

/// How much later than what comes into a track what each of its devices takes and gives is, by the
/// devices before it, in its parallel chain too, and what the track plays.
struct Lateness {
    devices: Vec<Late>,
    track: u32,
}

impl Lateness {
    /// Of what `device` takes.
    fn before(&self, device: Uid) -> u32 {
        self.devices.iter().find(|l| l.device == device).map_or(0, |l| l.before)
    }

    /// Of what comes out of `source`, which is on `track`; none while that isn't known yet.
    fn of(&self, track: &Track, source: AudioSource) -> Option<u32> {
        let device = |id: Uid| self.devices.iter().find(|l| l.device == track.played(id));
        match source {
            AudioSource::Before(_) => Some(0),
            AudioSource::Track(_) | AudioSource::Fader(_) => Some(self.track),
            AudioSource::Device(id) => Some(device(id)?.after),
            AudioSource::Output(b) => device(b.source)?.outputs.get(b.output).copied(),
        }
    }
}

fn lateness(track: &Track, latency_of: &dyn Fn(&crate::model::Device) -> u32) -> Lateness {
    let mut all = Lateness { devices: Vec::new(), track: 0 };
    for (i, d) in track.devices.iter().enumerate().filter(|(_, d)| d.branch.is_none()) {
        let before = all.track;
        let own = before + latency_of(d);
        let mut outputs = vec![own; d.output_capacity()];
        for turn in track.turns(i) {
            let Turn::Device(j) = turn else { continue };
            let device = &track.devices[j];
            let Some(at) = device.branch.and_then(|b| outputs.get_mut(b.output)).map(|at| *at) else { continue };
            // What keys it from beside it may come later than what reaches it: that waits then, which
            // makes the whole no later unless that chain is the slowest. An instrument plays ahead.
            let key = device.sidechain.filter(|_| d.on() && device.on() && device.kind == crate::model::DeviceKind::AudioFx && device.takes_key());
            let key = key.and_then(|key| match key {
                AudioSource::Output(b) if b.source == d.id => outputs.get(b.output).copied(),
                key if track.has(key) => all.of(track, key),
                _ => None,
            });
            let before = key.map_or(at, |key| key.max(at));
            // Off, it lets through what comes to it, and its chains play nothing.
            let after = if d.on() { before + latency_of(device) } else { before };
            all.devices.push(Late { device: device.id, before, meets: before - at, outputs: Vec::new(), after });
            if let Some(b) = device.branch {
                outputs[b.output] = after;
            }
        }
        all.track = outputs.iter().copied().fold(own, u32::max);
        all.devices.push(Late { device: d.id, before, meets: 0, outputs, after: all.track });
    }
    all
}

/// Has each device that renders its outputs apart play what is on them in the order the model has it.
fn order_outputs(track: &Track, snapshot: &mut TrackSnapshot) {
    let ids: Vec<Uid> = snapshot.devices.iter().map(|s| s.id).collect();
    for slot in snapshot.devices.iter_mut().filter(|s| !s.outputs.is_empty()) {
        let Some(index) = track.devices.iter().position(|d| d.id == slot.id) else { continue };
        let by_slot = |turn| match turn {
            Turn::Device(i) => ids.iter().position(|id| *id == track.devices[i].id).map(Turn::Device),
            output => Some(output),
        };
        slot.turns = track.turns(index).into_iter().filter_map(by_slot).collect();
    }
}

/// Lines up what a track plays, what comes into it being `input` samples late: the outputs of each
/// device with the slowest of the chains on them, its clips with its input, its instruments with
/// what they play beside.
fn line_up(track: &mut TrackSnapshot, late: &Lateness, input: u32) {
    let line = |samples: u32| DelayLine::new(samples as usize);
    let clips = !track.regions.is_empty();
    if clips {
        track.clips = line(input);
    }
    for j in 0..track.devices.len() {
        let Some(late) = late.devices.iter().find(|l| l.device == track.devices[j].id) else { continue };
        let chain = track.devices[j].branch;
        let beside = track.devices[..j].iter().any(|s| s.instrument && s.enabled && s.branch == chain) || (chain.is_none() && (clips || track.input != TrackInput::None));
        let slot = &mut track.devices[j];
        slot.late = input + late.before;
        slot.meets = line(late.meets);
        slot.output_delays = slot.outputs.iter().zip(&late.outputs).map(|(_, l)| line(late.outputs.iter().max().unwrap_or(l) - l)).collect();
        if slot.instrument && slot.enabled {
            if slot.late > 0 {
                slot.own = (0..slot.outputs.len().max(1)).map(|_| line(slot.late)).collect();
            }
            if beside {
                slot.beside = line(late.after - late.before);
            }
            slot.apart |= !slot.own.is_empty() || slot.beside.len() > 0;
        }
    }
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
        let late = lateness(&track, &latency_of);
        let machine = late.devices.iter().find(|l| l.device == Uid(2)).unwrap();
        assert_eq!(machine.outputs[..3], [130, 0, 30]);
        assert_eq!(late.track, 130, "the main chain adds nothing, the kick's chain is the slowest");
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
        let snapshot = build(&project, false, None, 48000.0, &mut Default::default(), None, None, &mut HashSet::new());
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
    fn a_note_leaves_what_it_has_no_curve_for_at_rest_whoever_had_its_channel_before() {
        use crate::model::{Clip, ClipKind, ExpressionKind as Kind, Note, Project};
        let mut project = Project::empty();
        let t = project.add_track("Keys");
        let index = project.track_index(t).unwrap();
        // The first bends and is pressed, the other fifteen only pressed: the last has its channel.
        let bent = (0..16)
            .map(|i| {
                let mut note = Note::new(60, i as f64, 1.0, 0.8);
                *note.curve_mut(Kind::Pressure) = Kind::Pressure.curve(&[(0.0, 0.7)]);
                if i == 0 {
                    *note.curve_mut(Kind::Pitch) = Kind::Pitch.curve(&[(0.0, 5.0)]);
                }
                note
            })
            .collect();
        let id = project.new_id();
        let mut clip = Clip::new(id, "notes".into(), ClipKind::Midi, 0.0, 16.0);
        let ClipContent::Midi(midi) = &mut clip.content else { unreachable!() };
        midi.notes = bent;
        project.tracks[index].clips.push(clip);
        let (events, expressions) = notes(&project.tracks[index], &None, &Default::default());
        assert_eq!(events[0].1.channel, events[15].1.channel, "one channel for both");
        let at = |start: f64, kind: Kind| expressions.iter().find(|e| e.start == start && e.kind == kind).map(|e| e.value(start));
        assert!((at(0.0, Kind::Pitch).unwrap() - 5.0).abs() < 0.01);
        assert_eq!(at(15.0, Kind::Pitch).map(|v| (v * 100.0).round()), Some(0.0), "bends no more");
        assert_eq!(at(15.0, Kind::Timbre), None, "nothing moves it");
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
        let snapshot = build(&project, false, None, 48000.0, &mut Default::default(), None, None, &mut HashSet::new());
        assert_eq!(snapshot.latency, 480, "10 ms late, the mix waits for it");
        let late = snapshot.tracks.iter().find(|t| t.id == a).unwrap();
        assert_eq!((late.latency, late.delay.len()), (480, 0));
        let dry = snapshot.tracks.iter().find(|t| t.id != a).unwrap();
        assert_eq!(dry.delay.len(), 480, "the other track is held back to meet it");
        assert_eq!(late.devices[0].params[c::LOOKAHEAD].at(0.0, [0.0; 3], &[]), 3.0, "its lane does nothing");
        project.tracks[index].devices[0].enabled = false;
        let snapshot = build(&project, false, None, 48000.0, &mut Default::default(), None, None, &mut HashSet::new());
        assert_eq!(snapshot.latency, 0, "off, it is not late");
    }

    #[test]
    fn a_delay_line_holds_back_what_goes_through_it() {
        let mut line = DelayLine::new(3);
        let mut block = Block::default();
        for i in 0..8 {
            block.l[i] = i as f32 + 1.0;
        }
        line.process(&mut block, 8);
        assert_eq!(&block.l[..6], &[0.0, 0.0, 0.0, 1.0, 2.0, 3.0]);
    }
}
