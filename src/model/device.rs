use std::path::PathBuf;
use std::sync::Arc;

use super::{AudioSource, ParamTarget, Uid, arp, filter, fm, mask};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum DeviceKind {
    Instrument,
    NoteFx,
    AudioFx,
    VideoFx,
}

impl DeviceKind {
    pub const ALL: [DeviceKind; 4] = [
        DeviceKind::NoteFx,
        DeviceKind::Instrument,
        DeviceKind::AudioFx,
        DeviceKind::VideoFx,
    ];

    pub fn key(self) -> &'static str {
        match self {
            DeviceKind::Instrument => "instrument",
            DeviceKind::NoteFx => "note-fx",
            DeviceKind::AudioFx => "audio-fx",
            DeviceKind::VideoFx => "video-fx",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            DeviceKind::Instrument => "Instruments",
            DeviceKind::NoteFx => "Note FX",
            DeviceKind::AudioFx => "Audio FX",
            DeviceKind::VideoFx => "Video FX",
        }
    }
}

/// The note values a note effect steps on, a whole note to a 32nd, picked by index with a Feel
/// choice beside it.
fn note_values() -> Vec<super::division::Value> {
    super::division::notes(LONGEST, SHORTEST)
}

const LONGEST: u32 = 1;
/// The shortest of them: one 32nd of a whole note.
const SHORTEST: u32 = 32;

pub(super) fn note_value_names() -> Vec<String> {
    note_values().into_iter().map(|v| v.name).collect()
}

pub(super) fn feel_names() -> Vec<&'static str> {
    super::division::Feel::ALL.iter().map(|f| f.label()).collect()
}

/// How long a beat lasts at `tempo` (beats a minute), in seconds. Every conversion between beats
/// and seconds goes through it.
pub fn seconds_per_beat(tempo: f64) -> f64 {
    60.0 / tempo
}

/// The tempo whose beats last `seconds_per_beat`.
pub fn tempo_from_beat(seconds_per_beat: f64) -> f64 {
    60.0 / seconds_per_beat
}

/// `beats` at `tempo`, in seconds.
pub fn beats_to_seconds(beats: f64, tempo: f64) -> f64 {
    beats * seconds_per_beat(tempo)
}

/// `seconds` at `tempo`, in beats.
pub fn seconds_to_beats(seconds: f64, tempo: f64) -> f64 {
    seconds / seconds_per_beat(tempo)
}

/// The beats of a note value chosen by its index among the note values (each half the one before,
/// from a whole note's four beats) and its feel's.
pub fn note_value(index: f32, feel: f32) -> f64 {
    super::division::beats(LONGEST, SHORTEST, index.round().max(0.0) as usize, feel.round().max(0.0) as usize)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Curve {
    Linear,
    Square,
    Log,
    Steps,
    /// Finest at zero and by ever larger steps away from it, to either side where the range goes both
    /// ways: near zero hundredths of a unit, further out about as a logarithm.
    Fine,
}

/// How much of a `Curve::Fine` is fine: the size of its steps grows as cosh over this far.
const FINE: f32 = 9.0;

/// How a parameter's value runs over its knob, from 0 to 1: what it takes to move it by a share of
/// its range where no `Param` can go (the audio thread).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ParamScale {
    pub min: f32,
    pub max: f32,
    pub curve: Curve,
}

impl ParamScale {
    pub fn normalize(&self, value: f32) -> f32 {
        if self.max <= self.min || !value.is_finite() {
            return 0.0;
        }
        let linear = ((value - self.min) / (self.max - self.min)).clamp(0.0, 1.0);
        match self.curve {
            Curve::Linear | Curve::Steps => linear,
            Curve::Square => linear.sqrt(),
            Curve::Log => ((value / self.min).ln() / (self.max / self.min).ln()).clamp(0.0, 1.0),
            Curve::Fine => {
                let (least, most) = (self.fine(self.min), self.fine(self.max));
                ((self.fine(value) - least) / (most - least)).clamp(0.0, 1.0)
            }
        }
    }

    /// How far from zero along a `Curve::Fine` `value` is, 1 at the end farther from it.
    fn fine(&self, value: f32) -> f32 {
        (value / self.min.abs().max(self.max.abs()) * FINE.sinh()).asinh() / FINE
    }

    pub fn denormalize(&self, value: f32) -> f32 {
        match self.curve {
            Curve::Linear => self.min + value * (self.max - self.min),
            Curve::Steps => (self.min + value * (self.max - self.min)).round(),
            Curve::Square => self.min + value * value * (self.max - self.min),
            Curve::Log => self.min * (self.max / self.min).powf(value),
            Curve::Fine => {
                let (least, most) = (self.fine(self.min), self.fine(self.max));
                let far = least + value * (most - least);
                (self.min.abs().max(self.max.abs()) * (far * FINE).sinh() / FINE.sinh()).clamp(self.min, self.max)
            }
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Param {
    pub id: u32,
    pub name: String,
    pub value: f32,
    pub default: f32,
    pub min: f32,
    pub max: f32,
    pub unit: &'static str,
    pub curve: Curve,
    pub labels: Arc<[String]>,
    /// How loud something is, down to not at all: its least reads as off.
    pub level: bool,
}

impl Param {
    /// The dB a `level` is off at.
    pub const OFF: f32 = -60.0;

    /// How far up or down, in dB, a sample itself can be turned wherever one is played: far enough that
    /// a quiet one is as loud as the rest.
    pub const SAMPLE_GAIN: f32 = 48.0;

    /// The gain of a sample itself, before all that is done with it.
    pub fn sample_gain(name: &str) -> Self {
        Self::new(name, -Self::SAMPLE_GAIN, Self::SAMPLE_GAIN, 0.0, "dB")
    }

    /// How loud a track is or what it sends, from off to +6 dB.
    pub fn level(name: &str, default: f32) -> Self {
        Self { level: true, ..Self::new(name, Self::OFF, 6.0, default, "dB") }
    }

    pub fn new(name: &str, min: f32, max: f32, default: f32, unit: &'static str) -> Self {
        Self::with_curve(name, min, max, default, unit, Curve::Linear)
    }

    /// One that goes in whole numbers.
    pub fn whole(name: &str, min: f32, max: f32, default: f32, unit: &'static str) -> Self {
        Self::with_curve(name, min, max, default, unit, Curve::Steps)
    }

    pub fn with_curve(
        name: &str,
        min: f32,
        max: f32,
        default: f32,
        unit: &'static str,
        curve: Curve,
    ) -> Self {
        let mut param = Self {
            id: 0,
            name: name.into(),
            value: 0.0,
            default: 0.0,
            min,
            max,
            unit,
            curve,
            labels: Arc::from(Vec::new()),
            level: false,
        };
        param.default = param.normalize(default);
        param.value = param.default;
        param
    }

    pub fn choice<S: AsRef<str>>(name: &str, labels: &[S], default: usize) -> Self {
        let mut param = Self::new(name, 0.0, labels.len().saturating_sub(1) as f32, default as f32, "");
        param.labels = labels.iter().map(|l| l.as_ref().to_string()).collect();
        param
    }

    pub fn scale(&self) -> ParamScale {
        ParamScale { min: self.min, max: self.max, curve: self.curve }
    }

    pub fn normalize(&self, value: f32) -> f32 {
        self.scale().normalize(value)
    }

    pub fn denormalize(&self, value: f32) -> f32 {
        self.scale().denormalize(value)
    }

    /// Its value for a file: a choice by its label, a number in its own units with no more digits
    /// than `read` needs to come back to it.
    pub fn written(&self) -> String {
        let v = self.denormalize(self.value);
        if let Some(label) = self.labels.get(v.round().max(0.0) as usize) {
            return label.clone();
        }
        (0..8).map(|digits| format!("{v:.digits$}")).find(|text| self.read(text) == Some(self.value)).unwrap_or_else(|| v.to_string())
    }

    /// The value `text` stands for, as `written` has it; none for a choice there isn't or what is
    /// no number.
    pub fn read(&self, text: &str) -> Option<f32> {
        if self.labels.is_empty() {
            return text.parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| self.normalize(v));
        }
        self.labels.iter().position(|l| l == text).map(|i| self.normalize(i as f32))
    }

    /// Whether it goes from one value to the next with nothing between: a choice, or a count.
    pub fn stepped(&self) -> bool {
        !self.labels.is_empty() || self.curve == Curve::Steps
    }

    /// Whether `a` and `b` are the same setting: the same step, or a number as near as one comes
    /// back from being written.
    pub fn same(&self, a: f32, b: f32) -> bool {
        if self.stepped() {
            return self.denormalize(a).round() == self.denormalize(b).round();
        }
        (a - b).abs() < 1e-5
    }

    pub fn format(&self, value: f32) -> String {
        let v = self.denormalize(value);
        if self.level && v < Self::OFF + 0.05 {
            return "Off".into();
        }
        if !self.labels.is_empty() {
            return self.labels[(v.round().max(0.0) as usize).min(self.labels.len() - 1)].clone();
        }
        let range = self.max - self.min;
        if self.curve == Curve::Steps {
            let sign = if self.min < 0.0 && v > 0.0 { "+" } else { "" };
            return format!("{sign}{v:.0} {}", self.unit).trim_end().to_string();
        }
        if self.curve == Curve::Fine {
            let sign = if self.min < 0.0 && v > 0.0 { "+" } else { "" };
            let digits = if v.abs() < 9.995 { 2 } else if v.abs() < 99.95 { 1 } else { 0 };
            return format!("{sign}{v:.digits$} {}", self.unit);
        }
        if range >= 1000.0 {
            format!("{v:.0} {}", self.unit)
        } else if range >= 20.0 {
            format!("{v:.1} {}", self.unit)
        } else {
            format!("{v:.2} {}", self.unit)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, serde::Serialize, serde::Deserialize)]
pub enum PluginFormat {
    Clap,
    Vst3,
    /// Audio Units, which only macOS has.
    Au,
    Ofx,
}

impl PluginFormat {
    pub fn label(self) -> &'static str {
        match self {
            PluginFormat::Clap => "CLAP",
            PluginFormat::Vst3 => "VST3",
            PluginFormat::Au => "AU",
            PluginFormat::Ofx => "OFX",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            PluginFormat::Clap => "clap",
            PluginFormat::Vst3 => "vst3",
            PluginFormat::Au => "au",
            PluginFormat::Ofx => "ofx",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "clap" => Some(PluginFormat::Clap),
            "vst3" => Some(PluginFormat::Vst3),
            "au" => Some(PluginFormat::Au),
            "ofx" => Some(PluginFormat::Ofx),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct PluginRef {
    pub format: PluginFormat,
    pub id: String,
    /// Empty for an Audio Unit, which the system finds by its id.
    pub path: PathBuf,
    pub state: Option<Arc<[u8]>>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Device {
    pub id: Uid,
    pub name: String,
    pub kind: DeviceKind,
    pub enabled: bool,
    pub params: Vec<Param>,
    pub plugin: Option<PluginRef>,
    pub samples: Vec<Option<super::MediaRef>>,
    /// What its key input takes, on another track.
    pub sidechain: Option<super::AudioSource>,
    pub inputs: Vec<VideoInput>,
    pub extras: Vec<Extra>,
    pub modulators: Vec<super::Modulator>,
    /// A built-in device's own shape over a cycle repeating with the song: the Time device's map
    /// from the cycle to the moment of its input it plays.
    pub cycle: Option<Cycle>,
    pub shapes: Vec<Cycle>,
    /// A tuning loaded from a file, for a Polysynth tuned to one.
    pub tuning: Option<Tuning>,
    /// A built-in device's step sequence: the Acid Synth's bass line, the Arpeggiator's steps.
    pub pattern: Option<super::Pattern>,
    /// The Drum Machine's pads and patterns.
    pub kit: Option<super::drum_machine::Kit>,
    /// The Sampler's zones, and the loop it slices.
    pub sampler: Option<super::sampler::Sampler>,
    /// What a Script plays, whose knobs are its parameters.
    pub script: Option<super::Script>,
    /// Set for an effect in a parallel chain: the device output it takes, ahead of the chain the
    /// track's other effects make on the outputs mixed.
    pub branch: Option<Branch>,
    /// The plugin it stands in for, right before it in its chain: it plays only on computers that
    /// plugin isn't installed on (see `Project::spare_stand_ins`).
    pub stands_in_for: Option<Uid>,
    pub spare: Spare,
    /// The preset it was last set from (loaded or saved as), by name; none for one never set from
    /// one.
    pub preset: Option<String>,
    /// Folded to its name in the device panel, its outputs and their chains with it.
    pub folded: bool,
    /// Its modulators folded to a strip beside it in the device panel.
    pub modulators_folded: bool,
}

/// Whether a stand-in isn't needed, as what it stands in for plays here. It says nothing about the
/// project, which is the same one wherever it is open.
#[derive(Clone, Copy, Debug, Default)]
pub struct Spare(bool);

impl PartialEq for Spare {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// Whether a device of `kind` keeps a chain of `kinds` in order (note effects, instruments, audio
/// effects, video effects) at `slot`, leaving out the one at `skip` (being moved), in a chain
/// that takes it.
pub fn fits(kinds: &[DeviceKind], chain: ChainKind, slot: usize, kind: DeviceKind, skip: Option<usize>) -> bool {
    if !chain.takes(kind) {
        return false;
    }
    let rank = |k: DeviceKind| DeviceKind::ALL.iter().position(|x| *x == k).unwrap_or(0);
    let r = rank(kind);
    let slot = slot.min(kinds.len());
    let before = kinds[..slot].iter().enumerate().rev().find(|(i, _)| Some(*i) != skip).map(|(_, k)| rank(*k));
    let after = kinds[slot..].iter().enumerate().find(|(i, _)| Some(slot + *i) != skip).map(|(_, k)| rank(*k));
    before.is_none_or(|b| b <= r) && after.is_none_or(|a| r <= a)
}

/// What a chain takes: the track's own, every kind in order; a parallel chain on most devices'
/// outputs, audio effects; one on an Instrument Layer's, an instrument and then audio effects.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChainKind {
    Track,
    Effects,
    Instruments,
}

impl ChainKind {
    pub fn takes(self, kind: DeviceKind) -> bool {
        match self {
            ChainKind::Track => true,
            ChainKind::Effects => kind == DeviceKind::AudioFx,
            ChainKind::Instruments => matches!(kind, DeviceKind::Instrument | DeviceKind::AudioFx),
        }
    }
}

/// An output of a device with several (a drum machine's pads), which a parallel chain of effects
/// processes before it is mixed with the others.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, PartialOrd, Ord)]
pub struct Branch {
    pub source: super::Uid,
    pub output: usize,
}

/// A shape drawn with automation's points over a cycle of `length` beats, repeating from the
/// song's start. A Ducker's is played once from each hit, stretched to its Length whatever `length`
/// is (see `duck::curve`). For the Time device each point's value is how far back the input played then is
/// (see `time::delay_at`).
#[derive(Clone, PartialEq, Debug)]
pub struct Cycle {
    pub length: f64,
    pub points: Vec<super::AutomationPoint>,
}

impl Cycle {
    /// Plays the input as it comes, over `length` beats.
    pub fn straight(length: f64) -> Self {
        Self { length, points: time::straight(length) }
    }

    /// Makes the cycle `length` beats long, the shape stretched along with it.
    pub fn set_length(&mut self, length: f64) {
        if length <= 0.0 || !length.is_finite() {
            return;
        }
        let k = length / self.length.max(1e-9);
        for p in &mut self.points {
            p.beat = (p.beat * k).min(length);
        }
        self.length = length;
    }
}

/// The Time device: its parameters, and the shapes it offers to start from.
pub mod time {
    use super::super::{AutomationPoint, automation};

    pub const SMOOTH: usize = 0;
    pub const MIX: usize = 1;
    /// How many cycles back the bottom of the map is: along its top the input plays as it comes.
    pub const REACH: f64 = 2.0;

    /// How far back, in beats, the input a cycle of `length` beats shaped by `points` plays from
    /// `beat` of the song on is: none along the top of the map, REACH cycles at its bottom. So a
    /// line along the top plays the input as it comes, one sloping down slows it (a cycle down over
    /// a cycle holds it still, two plays it backwards), and one rising catches up.
    pub fn delay_at(length: f64, points: &[AutomationPoint], beat: f64) -> f64 {
        let length = length.max(1e-6);
        let value = automation::value_from(points, beat.rem_euclid(length)).unwrap_or(1.0);
        ((1.0 - value) * REACH * length).max(0.0)
    }

    /// Where the map jumps next after `beat` of the song rather than moving, on past the end of the
    /// cycle too; None when it never does.
    pub fn jump_after(length: f64, points: &[AutomationPoint], beat: f64) -> Option<f64> {
        let length = length.max(1e-6);
        let start = (beat / length).floor() * length;
        if let Some(at) = automation::jump_after(points, beat - start).filter(|at| *at < length) {
            return Some(start + at);
        }
        // Where the cycle starts over, unless it ends where it begins.
        let (end, again) = (automation::value_from(points, length - 1e-9)?, automation::value_from(points, 0.0)?);
        if (end - again).abs() > 1e-6 {
            return Some(start + length);
        }
        automation::jump_after(points, 0.0).map(|at| start + length + at)
    }

    /// The input played as it comes: a line along the top of the map.
    pub fn straight(length: f64) -> Vec<AutomationPoint> {
        vec![AutomationPoint::new(0.0, 1.0), AutomationPoint::new(length, 1.0)]
    }
}

#[derive(Clone, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Extra {
    pub name: String,
    pub label: String,
    pub mode: String,
    pub text: String,
    pub curves: Vec<ExtraCurve>,
    pub range: (f64, f64),
}

#[derive(Clone, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct ExtraCurve {
    pub label: String,
    pub colour: [u8; 3],
    pub points: Vec<(f64, f64)>,
}

impl Extra {
    pub fn is_curves(&self) -> bool {
        self.mode == "curves"
    }
}

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct VideoInput {
    pub clip: String,
    pub label: String,
    pub mask: bool,
    pub optional: bool,
    pub main: bool,
    pub source: Option<super::Uid>,
}

impl VideoInput {
    /// The track whose picture a built-in effect takes in, chosen as a plugin's inputs are; `mask`
    /// is whether it masks by it.
    fn of_track(clip: &str, label: &str, mask: bool) -> Vec<Self> {
        vec![Self { clip: clip.into(), label: label.into(), mask, optional: true, main: false, source: None }]
    }
}

impl Device {
    /// Every file it plays, each in its slot: its samples', or a Sampler's zones' in their order and
    /// then its loop's.
    pub fn media(&self) -> Vec<Option<&super::MediaRef>> {
        match &self.sampler {
            Some(s) => s.zones.iter().map(|z| z.media.as_ref()).chain([s.slicing.media.as_ref()]).collect(),
            None => self.samples.iter().map(Option::as_ref).collect(),
        }
    }

    pub fn media_mut(&mut self) -> Vec<&mut Option<super::MediaRef>> {
        match &mut self.sampler {
            Some(s) => s.zones.iter_mut().map(|z| &mut z.media).chain([&mut s.slicing.media]).collect(),
            None => self.samples.iter_mut().collect(),
        }
    }

    /// Whether it plays: it is on, and it isn't standing in for a plugin that plays itself.
    pub fn on(&self) -> bool {
        self.enabled && !self.spare.0
    }

    /// Says whether that changed anything.
    pub(super) fn set_spare(&mut self, spare: bool) -> bool {
        std::mem::replace(&mut self.spare.0, spare) != spare
    }

    pub fn generator(&self) -> bool {
        self.plugin.is_some() && !self.inputs.is_empty() && self.inputs.iter().find(|i| i.main).is_none_or(|i| i.optional)
    }

    pub fn main_input(&self) -> Option<&str> {
        if self.inputs.is_empty() {
            return Some("Source");
        }
        self.inputs.iter().find(|i| i.main).map(|i| i.clip.as_str())
    }

    /// Whether it plays each note's MPE expressions into its own parameters, note by note.
    pub fn takes_expression(&self) -> bool {
        self.plugin.is_none() && matches!(self.name.as_str(), "Polysynth" | "FM Synth" | "String Synth" | "Wind Synth" | "Organ" | "Sampler" | "Instrument Script")
    }

    /// Whether it plays in a tuning, and so in a scale file's (`tuning`).
    pub fn takes_tuning(&self) -> bool {
        self.plugin.is_none() && matches!(self.name.as_str(), "Polysynth" | "FM Synth")
    }

    /// Whether a note's expression can move its parameter `param` for that note alone: any of its
    /// own but a choice and what goes over all its notes together (a Polysynth's chorus; a String
    /// Synth's body, mics and volume; a Wind Synth's volume; all of an Organ's but its drawbars).
    pub fn moves_per_note(&self, param: usize) -> bool {
        let together: &[usize] = match self.name.as_str() {
            "Organ" => return param < super::organ::BARS && self.takes_expression(),
            "Polysynth" => &[poly::CHORUS, poly::CHORUS_RATE, poly::DELAY_FEEDBACK, poly::DELAY_MIX, poly::REVERB_SIZE, poly::REVERB_DECAY, poly::REVERB_DAMPING, poly::REVERB_MIX, poly::ARP_GATE, poly::ARP_OCTAVES, poly::MACRO_BASE, poly::MACRO_BASE + 1, poly::MACRO_BASE + 2, poly::MACRO_BASE + 3],
            "FM Synth" => &[fm::UNISON, fm::TUNING_ROOT],
            "String Synth" => &[strings::BODY_AMOUNT, strings::MIC_POSITION, strings::MIC_WIDTH, strings::MIC_MIX, strings::VOLUME, strings::SYMPATHY, strings::GLIDE, strings::STRUM],
            // Grains are taken from there for as long as a note sounds; without them it starts there.
            "Sampler" if self.params.get(super::sampler::GRAINS).is_some_and(|p| p.value >= 0.5) => &[],
            "Sampler" => &[super::sampler::START],
            "Instrument Script" => &[],
            _ => &[winds::VOLUME, winds::GLIDE],
        };
        self.takes_expression() && self.params.get(param).is_some_and(|p| p.labels.is_empty()) && !together.contains(&param)
    }
}

/// The Ducker: in Envelope each hit of its key plays its curve (the device's `Cycle`) over the Length, in
/// milliseconds or with Sync on a note value at the song's tempo; in Ring Mod the sound makes room for
/// the key's own waveform, sample by sample.
pub mod duck {
    use super::super::{AutomationPoint, AutomationShape, automation::Handles};

    pub const MODE: usize = 0;
    pub const AMOUNT: usize = 1;
    pub const LENGTH: usize = 2;
    pub const SYNC: usize = 3;
    pub const DIVISION: usize = 4;
    pub const FEEL: usize = 5;
    pub const THRESHOLD: usize = 6;
    /// What of the key it listens to: between a low and a high cut.
    pub const KEY_LOW: usize = 7;
    pub const KEY_HIGH: usize = 8;
    /// Only what is below this is ducked; at its top, everything.
    pub const BELOW: usize = 9;
    pub const LOOKAHEAD: usize = 10;
    pub const MODES: [&str; 2] = ["Envelope", "Ring Mod"];
    pub const ENVELOPE: usize = 0;
    pub const RING: usize = 1;

    pub const TIMING: super::super::division::Timing = super::super::division::Timing { time: LENGTH, sync: SYNC, division: DIVISION, feel: FEEL };

    /// Whether `param` does anything in `mode`, with Sync on or off.
    pub fn in_use(mode: usize, synced: bool, param: usize) -> bool {
        match param {
            LENGTH => mode == ENVELOPE && !synced,
            DIVISION | FEEL => mode == ENVELOPE && synced,
            SYNC | THRESHOLD => mode == ENVELOPE,
            LOOKAHEAD => mode == RING,
            _ => true,
        }
    }

    /// How it comes back up as it starts: most of the way soon, the last of it slowly.
    pub const SETTLES: Handles = [[0.23, 0.5], [0.49, 0.0]];

    /// The curve of one that is down as the hit lands and comes back up over all of its length, bent by
    /// `handles`: 1 is as the sound comes, 0 down by the Amount.
    pub fn curve(handles: Handles) -> super::Cycle {
        super::Cycle { length: 1.0, points: vec![AutomationPoint::new(0.0, 0.0), AutomationPoint { shape: AutomationShape::Bezier, handles, ..AutomationPoint::new(1.0, 1.0) }] }
    }
}

pub mod kick {
    pub const CLICK_TYPE: usize = 0;
    pub const CLICK_LEVEL: usize = 1;
    pub const CLICK_DECAY: usize = 2;
    pub const CLICK_TONE: usize = 3;
    pub const SUB_LEVEL: usize = 4;
    pub const PITCH: usize = 5;
    pub const KEY_TRACK: usize = 6;
    pub const SWEEP: usize = 7;
    pub const SWEEP_TIME: usize = 8;
    pub const SWEEP_CURVE: usize = 9;
    pub const SHAPE: usize = 10;
    pub const ATTACK: usize = 11;
    pub const HOLD: usize = 12;
    pub const DECAY: usize = 13;
    pub const CURVE: usize = 14;
    pub const DRIVE_MODE: usize = 15;
    pub const DRIVE: usize = 16;
    pub const CRUSH: usize = 17;
    pub const TONE: usize = 18;
    pub const VELOCITY: usize = 19;
    pub const OUTPUT: usize = 20;
    /// A second pitch stage under the sweep; the knock, a second oscillator at a ratio of the
    /// body with its own decay, bending the body's wave too.
    pub const BEND: usize = 21;
    pub const BEND_TIME: usize = 22;
    pub const KNOCK_LEVEL: usize = 23;
    pub const KNOCK_RATIO: usize = 24;
    pub const KNOCK_DECAY: usize = 25;
    pub const KNOCK_FM: usize = 26;
    /// What velocity moves besides the level, and how far every hit wanders from the last.
    pub const VEL_SWEEP: usize = 27;
    pub const VEL_CLICK: usize = 28;
    pub const VEL_DRIVE: usize = 29;
    pub const VEL_DECAY: usize = 30;
    pub const VARIATION: usize = 31;
    pub const GATE: usize = 32;
    pub const RELEASE: usize = 33;
    pub const GLIDE: usize = 34;
    pub const RUMBLE_LEVEL: usize = 35;
    pub const RUMBLE_DECAY: usize = 36;
    pub const RUMBLE_TONE: usize = 37;
    pub const PUNCH: usize = 38;
    pub const LOW_CUT: usize = 39;
    pub const WIDTH: usize = 40;
    pub const CLICKS: [&str; 5] = ["Noise", "Impulse", "Tok", "Zap", "Sample"];
    /// The click type that plays the loaded sample (sample slot 0).
    pub const SAMPLE_CLICK: usize = 4;
    pub const DRIVES: [&str; 3] = ["Soft", "Hard", "Fold"];
    pub const FOLD: usize = 2;
}

/// The Acid Synth's parameters. Its sequencer is off (notes play it, a note held over the next
/// sliding into it), runs with the song (held notes transpose it), or runs while a note is held,
/// from its first step, transposed by the note. Either way C3 plays the pattern as written.
pub mod acid {
    pub const WAVE: usize = 0;
    pub const TUNE: usize = 1;
    pub const CUTOFF: usize = 2;
    pub const RESONANCE: usize = 3;
    pub const ENV_MOD: usize = 4;
    pub const DECAY: usize = 5;
    pub const ACCENT: usize = 6;
    pub const SLIDE: usize = 7;
    pub const DRIVE: usize = 8;
    pub const VOLUME: usize = 9;
    pub const SEQUENCER: usize = 10;
    pub const RATE: usize = 11;
    pub const FEEL: usize = 12;
    pub const GATE: usize = 13;
    /// With it on, every note it plays is moved to the nearest of the project's scale where it
    /// plays: the pattern's, transposed by keys or not, and notes played on it.
    pub const SNAP: usize = 14;
    pub const WAVES: [&str; 2] = ["Saw", "Square"];
    pub const SEQUENCERS: [&str; 3] = ["Off", "Song", "Keys"];
    pub const OFF: usize = 0;
    pub const SONG: usize = 1;
    pub const KEYS: usize = 2;
    /// The key that plays the pattern as written; others transpose it.
    pub const ROOT: u8 = 60;
}

/// The Delay: its time in milliseconds, or with Sync on a note value at the song's tempo. Stereo
/// echoes each side on itself; Ping-Pong sends the input to the left and bounces each echo to the
/// other side. Width is how far apart the echoes are, from both in the middle to fully apart.
pub mod delay {
    pub const TIME: usize = 0;
    pub const FEEDBACK: usize = 1;
    pub const MIX: usize = 2;
    pub const SYNC: usize = 3;
    pub const DIVISION: usize = 4;
    pub const FEEL: usize = 5;
    pub const MODE: usize = 6;
    pub const WIDTH: usize = 7;
    /// On each echo, and again each time it goes round: a low and a high cut, how far and fast the
    /// time wobbles, how far the echoes duck under the dry, how much later the right side's echo is,
    /// and saturation.
    pub const LOW_CUT: usize = 8;
    pub const HIGH_CUT: usize = 9;
    pub const MOD_DEPTH: usize = 10;
    pub const MOD_RATE: usize = 11;
    pub const DUCK: usize = 12;
    pub const OFFSET: usize = 13;
    pub const SATURATION: usize = 14;
    /// How loud each of the first echoes is by itself, -1 to 1 in percent (see `heard`).
    pub const ECHO: usize = 15;
    pub const ECHOES: usize = 8;
    pub const MODES: [&str; 2] = ["Stereo", "Ping-Pong"];
    pub const PING_PONG: usize = 1;
    /// The longest echo it keeps room for.
    pub const MAX_SECONDS: f32 = 6.0;

    /// The most of a sound that goes round again, and how loud an echo is at the top of its level, over
    /// the sound it is of: 12 dB.
    pub const MOST_FEEDBACK: f64 = 0.98;
    pub const LOUDEST: f64 = 4.0;

    pub const TIMING: super::super::division::Timing = super::super::division::Timing { time: TIME, sync: SYNC, division: DIVISION, feel: FEEL };

    /// How loud an echo is that the feedback leaves at `given`, with its own level at `level`: as it is
    /// given at 0, silent at -1 and `LOUDEST` at 1, whatever is given, so there is something to turn up
    /// with no feedback too.
    pub fn heard(level: f64, given: f64) -> f64 {
        if level < 0.0 { given * (1.0 + level) } else { given + (LOUDEST - given) * level * level }
    }

    /// The level that has an echo given at `given` as loud as `heard`.
    pub fn level_for(heard: f64, given: f64) -> f64 {
        let level = if heard >= given { ((heard - given) / (LOUDEST - given)).sqrt() } else { heard / given - 1.0 };
        level.clamp(-1.0, 1.0)
    }

    /// The last of the echoes with a level that is moved off what the feedback gives it, counted from
    /// one, or 0 with none.
    pub fn last_moved(params: &[f32]) -> usize {
        params.iter().skip(ECHO).take(ECHOES).rposition(|v| *v != 0.0).map_or(0, |k| k + 1)
    }

    /// How long an echo of `beats` takes at `tempo`, in seconds, or one of `ms` with no beats.
    pub fn lasts(beats: Option<f64>, ms: f64, tempo: f64) -> f64 {
        beats.map_or(ms / 1000.0, |b| super::super::beats_to_seconds(b, tempo.max(1.0))).min(MAX_SECONDS as f64)
    }

    /// How long an echo takes, in seconds, from the real values of its parameters.
    pub fn seconds(params: &[f32], tempo: f64) -> f32 {
        lasts(TIMING.beats(params), params.get(TIME).copied().unwrap_or(375.0) as f64, tempo) as f32
    }
}

/// The Utility: how loud a sound is, where it is panned and how wide, and what of its two sides is
/// heard. In the order it does them: the offset taken off, a side turned over, what is heard of the
/// sides, how far apart, the lows in the middle, then the gain and the pan.
pub mod utility {
    use super::{Curve, Param};

    /// At its lowest silent, as a track's volume is.
    pub const GAIN: usize = 0;
    pub const PAN: usize = 1;
    pub const WIDTH: usize = 2;
    /// What is below it plays in the middle; at `ALL_WIDE` nothing does.
    pub const MONO_BELOW: usize = 3;
    pub const CHANNELS: usize = 4;
    /// Each side turned over.
    pub const INVERT_LEFT: usize = 5;
    pub const INVERT_RIGHT: usize = 6;
    pub const DC_FILTER: usize = 7;
    pub const ALL_WIDE: f32 = 20.0;
    pub const MODES: [&str; 7] = ["Stereo", "Left", "Right", "Swap", "Mono", "Mid", "Side"];
    pub const LEFT: usize = 1;
    pub const RIGHT: usize = 2;
    pub const SWAP: usize = 3;
    pub const MONO: usize = 4;
    pub const MID: usize = 5;
    pub const SIDE: usize = 6;

    pub(super) fn params() -> Vec<Param> {
        vec![
            Param::new("Gain", -60.0, 24.0, 0.0, "dB"),
            Param::new("Pan", -100.0, 100.0, 0.0, "%"),
            Param::new("Width", 0.0, 200.0, 100.0, "%"),
            Param::with_curve("Mono Below", ALL_WIDE, 500.0, ALL_WIDE, "Hz", Curve::Log),
            Param::choice("Channels", &MODES, 0),
            Param::choice("Invert Left", &["Off", "On"], 0),
            Param::choice("Invert Right", &["Off", "On"], 0),
            Param::choice("DC Filter", &["Off", "On"], 0),
        ]
    }
}

/// The Distortion: how it shapes, how hard it is driven into that, an offset that makes it lopsided,
/// a low cut before and a tone after.
pub mod distortion {
    pub const MODE: usize = 0;
    pub const DRIVE: usize = 1;
    pub const BIAS: usize = 2;
    pub const TONE: usize = 3;
    pub const LOW_CUT: usize = 4;
    pub const MIX: usize = 5;
    pub const OUTPUT: usize = 6;
    /// Under this the signal passes the shaper untouched (20 Hz is off).
    pub const CLEAN_LOWS: usize = 7;
    pub const MODES: [&str; 6] = ["Soft", "Hard", "Tube", "Fold", "Rectify", "Crush"];
}

/// The Saturator: the colour of tape, a console or a tube, how hard it is driven into that, and what
/// comes with it: a tape's speed, head bump, wow and flutter, a console's crosstalk, and noise.
pub mod saturator {
    pub const MODE: usize = 0;
    pub const DRIVE: usize = 1;
    /// How much bias tape is recorded with: with less its loop is wider and quiet sounds sink into
    /// it, with more it is cleaner and duller. How lopsided a console or a tube is.
    pub const BIAS: usize = 2;
    /// A tilt round 1 kHz: darker or brighter.
    pub const TONE: usize = 3;
    /// Tape's.
    pub const SPEED: usize = 4;
    pub const HEAD_BUMP: usize = 5;
    /// A console's: how loud each side is in the other at 1 kHz (at its least, not at all).
    pub const CROSSTALK: usize = 6;
    /// How far the pitch wanders at most, in cents, and how often: slowly, and quickly.
    pub const WOW: usize = 7;
    pub const WOW_RATE: usize = 8;
    pub const FLUTTER: usize = 9;
    pub const FLUTTER_RATE: usize = 10;
    /// How loud the hiss is (at its least, there is none).
    pub const NOISE: usize = 11;
    pub const MAKEUP_MODE: usize = 12;
    pub const OUTPUT: usize = 13;
    pub const MIX: usize = 14;
    pub const MODES: [&str; 3] = ["Tape", "Console", "Tube"];
    pub const TAPE: usize = 0;
    pub const CONSOLE: usize = 1;
    pub const TUBE: usize = 2;
    pub const SPEEDS: [&str; 3] = ["7.5 ips", "15 ips", "30 ips"];
    pub const NO_CROSSTALK: f64 = -80.0;
    pub const NO_NOISE: f64 = -100.0;
    /// The most and the slowest it wanders: they set how much of the sound it keeps.
    pub const MOST_WOW: f64 = 50.0;
    pub const SLOWEST_WOW: f64 = 0.3;
    pub const MOST_FLUTTER: f64 = 25.0;
    pub const SLOWEST_FLUTTER: f64 = 4.0;
}

/// The Chorus: copies of the sound sung with it, each a little late, a slow wave moving how late.
/// Voice `k` of the copies is a `k`th of the way round the wave from the first; each side has its
/// own, the right's moved round from the left's by the Spread, at its whole halfway between them.
pub mod chorus {
    use super::super::lfo::{Wave, labels};

    pub const VOICES: usize = 0;
    pub const SHAPE: usize = 1;
    pub const RATE: usize = 2;
    pub const DEPTH: usize = 3;
    pub const DELAY: usize = 4;
    pub const FEEDBACK: usize = 5;
    pub const SPREAD: usize = 6;
    pub const LOW_CUT: usize = 7;
    pub const HIGH_CUT: usize = 8;
    pub const MIX: usize = 9;
    /// The rate as a note value of the song's tempo instead.
    pub const SYNC: usize = 10;
    pub const DIVISION: usize = 11;
    pub const FEEL: usize = 12;
    pub const COUNTS: [&str; 4] = ["1", "2", "3", "4"];
    pub const MOST: usize = 4;
    pub const WAVES: [Wave; 3] = [Wave::Sine, Wave::Ensemble, Wave::Triangle];
    pub const SHAPES: [&str; 3] = labels(WAVES);
    pub const ENSEMBLE: usize = 1;
    pub const TRIANGLE: usize = 2;
    /// The least a copy is late, in milliseconds, however deep the wave swings below the Delay.
    pub const SOONEST_MS: f64 = 0.5;
    /// The latest a copy can be, in milliseconds: the longest Delay, the copy furthest after it
    /// and the deepest swing.
    pub const LATEST_MS: f64 = 58.0;
    /// How much later than the Delay each copy is in the middle of its swing, as a share of it.
    /// Equally late, copies would sound as one louder one wherever the wave brings them together,
    /// and all along with little Depth. No two are as far apart as another two, so they don't
    /// ring together at one pitch either.
    pub const APART: [f64; MOST] = [0.0, -0.2, 2.0 / 15.0, -4.0 / 15.0];

    /// Where voice `voice` of `voices` on `side` (0 left, 1 right) is round the wave, from 0 to 1,
    /// with the wave's own at `phase`. `voices` can be between two counts, as the chorus goes from
    /// one to the other: the copies slide round to their new places.
    pub fn phase(phase: f64, voice: usize, voices: f64, side: usize, spread: f64) -> f64 {
        let voices = voices.max(1.0);
        let at = phase + voice as f64 / voices + side as f64 * spread * 0.5 / voices;
        at - at.floor()
    }

    /// How much of voice `voice` is heard with `voices` of them: between two counts, the one
    /// joining or leaving partly.
    pub fn heard(voice: usize, voices: f64) -> f64 {
        (voices - voice as f64).clamp(0.0, 1.0)
    }

    /// The wave at `phase` (0 to 1), from -1 to 1. The triangle bends the pitch up and down evenly.
    pub fn wave(phase: f64, shape: usize) -> f64 {
        WAVES[shape.min(WAVES.len() - 1)].at(phase, [0.0; 2])
    }

    /// How late copy `voice` is, in milliseconds, at a `delay` and `depth` (both in milliseconds)
    /// with the wave at `wave`. Where the depth would bring it nearer than the soonest, its whole
    /// swing sits later: held there instead, it would stand still for part of every turn.
    pub fn late(delay: f64, depth: f64, voice: usize, wave: f64) -> f64 {
        ((delay * (1.0 + APART[voice])).max(SOONEST_MS + depth) + depth * wave).clamp(SOONEST_MS, LATEST_MS)
    }
}

/// The Drum Synth's parameters. Every note plays the one drum, moved from its pitch by `KEY_TRACK`
/// of how far the note is from `ROOT`. Each part (tone, noise, metal, click) falls over its own
/// decay, all of them scaled by `LENGTH`; with `GATE` on, a hit also ends `RELEASE` after its note.
pub mod drum {
    pub const TUNE: usize = 0;
    pub const KEY_TRACK: usize = 1;
    pub const LENGTH: usize = 2;
    pub const TONE_LEVEL: usize = 3;
    pub const PITCH: usize = 4;
    pub const WAVE: usize = 5;
    pub const OVERTONE: usize = 6;
    pub const OVERTONE_LEVEL: usize = 7;
    pub const SWEEP: usize = 8;
    pub const SWEEP_TIME: usize = 9;
    pub const TONE_DECAY: usize = 10;
    pub const NOISE_LEVEL: usize = 11;
    pub const NOISE_TYPE: usize = 12;
    pub const NOISE_FILTER: usize = 13;
    pub const NOISE_CUTOFF: usize = 14;
    pub const NOISE_RESO: usize = 15;
    pub const NOISE_DECAY: usize = 16;
    pub const BURSTS: usize = 17;
    pub const BURST_GAP: usize = 18;
    pub const METAL_LEVEL: usize = 19;
    pub const METAL_TYPE: usize = 20;
    pub const METAL_PITCH: usize = 21;
    pub const METAL_TONE: usize = 22;
    pub const METAL_DECAY: usize = 23;
    pub const MODEL_LEVEL: usize = 24;
    pub const MODEL_TYPE: usize = 25;
    pub const MODEL_PITCH: usize = 26;
    pub const MODEL_DECAY: usize = 27;
    pub const MODEL_DAMPING: usize = 28;
    pub const MODEL_POSITION: usize = 29;
    pub const MODEL_HARDNESS: usize = 30;
    pub const MODEL_TENSION: usize = 31;
    pub const MODEL_SNARES: usize = 32;
    pub const CLICK_LEVEL: usize = 33;
    pub const CLICK_TONE: usize = 34;
    pub const DRIVE: usize = 35;
    pub const CHOKE: usize = 36;
    pub const GATE: usize = 37;
    pub const RELEASE: usize = 38;
    pub const VELOCITY: usize = 39;
    pub const OUTPUT: usize = 40;
    /// How far apart the noise, the metal and the model's snares are on the two sides; the tone,
    /// the model and the click stay in the middle.
    pub const WIDTH: usize = 41;
    /// What velocity moves besides the level: the sweep, the noise, its cutoff and the drive;
    /// and how far every hit wanders from the last in pitch, level and cutoff.
    pub const VEL_SWEEP: usize = 42;
    pub const VEL_NOISE: usize = 43;
    pub const VEL_CUTOFF: usize = 44;
    pub const VEL_DRIVE: usize = 45;
    pub const VARIATION: usize = 46;
    /// A one-shot sample layered over the rest: the device's sample.
    pub const SAMPLE_LEVEL: usize = 47;
    pub const SAMPLE_PITCH: usize = 48;
    pub const SAMPLE_START: usize = 49;
    pub const SAMPLE_DECAY: usize = 50;
    /// The noise's cutoff envelope (in octaves, falling over its time) and its slope.
    pub const NOISE_ENV: usize = 51;
    pub const NOISE_ENV_TIME: usize = 52;
    pub const NOISE_POLES: usize = 53;
    pub const ATTACK: usize = 54;
    /// The overtone modulating the tone's phase; and a second pitch stage under the sweep.
    pub const FM: usize = 55;
    pub const BEND: usize = 56;
    pub const BEND_TIME: usize = 57;
    /// A grace hit before the hit: how loud, how long before.
    pub const FLAM: usize = 58;
    pub const FLAM_TIME: usize = 59;
    pub const METAL_SWEEP: usize = 60;
    pub const METAL_SWEEP_TIME: usize = 61;
    /// Noise driving the model's modes, for a cymbal's wash.
    pub const WASH: usize = 62;
    pub const DRIVE_TYPE: usize = 63;
    pub const TONE: usize = 64;
    pub const WAVES: [&str; 2] = ["Sine", "Triangle"];
    pub const NOISES: [&str; 3] = ["White", "Pink", "Crackle"];
    pub const FILTERS: [&str; 3] = ["Low-pass", "Band-pass", "High-pass"];
    pub const METALS: [&str; 3] = ["808", "Ring", "Cowbell"];
    pub const MODELS: [&str; 6] = ["Membrane", "Plate", "Bar", "Shell", "Bell", "Bowl"];
    pub const POLES: [&str; 2] = ["12 dB", "24 dB"];
    pub const DRIVES: [&str; 4] = ["Soft", "Hard", "Fold", "Crush"];
    /// The note that plays the drum at its own pitch.
    pub const ROOT: u8 = 60;
}

/// The String Synth: a string, plucked, struck or bowed at a place along it, through a body.
pub mod strings {
    pub const EXCITER: usize = 0;
    /// Where along the string it is played, from the bridge.
    pub const POSITION: usize = 1;
    /// How sharp a pluck or a strike is.
    pub const HARDNESS: usize = 2;
    /// How hard the bow presses, and how quickly it comes up to speed.
    pub const PRESSURE: usize = 3;
    pub const BOW_ATTACK: usize = 4;
    /// How long the lowest harmonic rings, and how much sooner the higher ones die.
    pub const DECAY: usize = 5;
    pub const DAMPING: usize = 6;
    /// How quickly a let-go note is damped (a bowed one's bow lifts as quickly).
    pub const RELEASE: usize = 7;
    pub const BODY: usize = 8;
    pub const BODY_AMOUNT: usize = 9;
    /// Two microphones on the string: where (from the bridge), how far apart (each side its own),
    /// and how much of the sound is theirs rather than the body's.
    pub const MIC_POSITION: usize = 10;
    pub const MIC_WIDTH: usize = 11;
    pub const MIC_MIX: usize = 12;
    pub const TUNE: usize = 13;
    pub const VELOCITY: usize = 14;
    pub const VOLUME: usize = 15;
    /// How stiff the string is (its upper partials stretched sharp); how many strings a note
    /// has, how far apart they are tuned, and how much the sounding strings set each other ringing.
    pub const STIFFNESS: usize = 16;
    pub const STRINGS: usize = 17;
    pub const DETUNE: usize = 18;
    pub const SYMPATHY: usize = 19;
    pub const VIBRATO: usize = 20;
    pub const VIBRATO_RATE: usize = 21;
    pub const VOICES: usize = 22;
    pub const GLIDE: usize = 23;
    /// How far a hard pluck starts sharp; the pick's scrape and the bow's hair; a light touch
    /// at a node for a natural harmonic; the finger damping the nut end; and how far apart a
    /// chord's notes are strummed.
    pub const TENSION: usize = 24;
    pub const NOISE: usize = 25;
    pub const TOUCH: usize = 26;
    pub const FINGER: usize = 27;
    pub const STRUM: usize = 28;
    pub const EXCITERS: [&str; 3] = ["Pluck", "Strike", "Bow"];
    pub const PLUCK: usize = 0;
    pub const STRIKE: usize = 1;
    pub const BOW: usize = 2;
    pub const BODIES: [&str; 11] = ["None", "Guitar", "Violin", "Cello", "Piano", "Harp", "Banjo", "Koto", "Bass", "Pickup", "Sample"];
    pub const SAMPLE_BODY: usize = 10;
    pub const TOUCHES: [&str; 4] = ["Open", "Half", "Third", "Quarter"];
    pub const VOICE_MODES: [&str; 3] = ["Poly", "Mono", "Legato"];
    pub const POLY: usize = 0;
    pub const MONO: usize = 1;
    pub const LEGATO: usize = 2;
}

/// The Wind Synth: a bore blown through a reed, across a jet, or between the lips.
pub mod winds {
    pub const INSTRUMENT: usize = 0;
    /// How hard it is blown, and how: the reed's stiffness, the jet's length, the lips' tension.
    pub const BREATH: usize = 1;
    pub const EMBOUCHURE: usize = 2;
    /// How much of the highs the bore's open end keeps, and how much air hisses through.
    pub const TONE: usize = 3;
    pub const NOISE: usize = 4;
    pub const ATTACK: usize = 5;
    pub const RELEASE: usize = 6;
    pub const VIBRATO: usize = 7;
    pub const VIBRATO_RATE: usize = 8;
    pub const TUNE: usize = 9;
    pub const VELOCITY: usize = 10;
    pub const VOLUME: usize = 11;
    /// Which register a note sounds in: as the instrument would at that pitch, or its lower or
    /// upper one whatever the note.
    pub const REGISTER: usize = 12;
    /// How the note is articulated: the tongue's push at its start, flutter tongue, and a growl
    /// sung into the bore.
    pub const TONGUE: usize = 13;
    pub const FLUTTER: usize = 14;
    pub const GROWL: usize = 15;
    pub const MUTE: usize = 16;
    pub const VOICES: usize = 17;
    pub const GLIDE: usize = 18;
    pub const INSTRUMENTS: [&str; 7] = ["Clarinet", "Saxophone", "Double Reed", "Flute", "Whistle", "Trumpet", "Horn"];
    pub const CLARINET: usize = 0;
    pub const SAX: usize = 1;
    pub const DOUBLE_REED: usize = 2;
    pub const FLUTE: usize = 3;
    pub const WHISTLE: usize = 4;
    pub const TRUMPET: usize = 5;
    pub const HORN: usize = 6;
    pub const REGISTERS: [&str; 3] = ["Auto", "Low", "High"];
    pub const AUTO: usize = 0;
    pub const LOW: usize = 1;
    pub const HIGH: usize = 2;
    pub const MUTES: [&str; 4] = ["Open", "Straight", "Cup", "Harmon"];
    pub const OPEN: usize = 0;
    pub const STRAIGHT: usize = 1;
    pub const CUP: usize = 2;
    pub const HARMON: usize = 3;
    pub const VOICE_MODES: [&str; 3] = ["Poly", "Mono", "Legato"];
    pub const POLY: usize = 0;
    pub const MONO: usize = 1;
    pub const LEGATO: usize = 2;
}

/// The Reverb: a hall (`HALL`) or a convolution with an impulse response (`CONVOLUTION`, the
/// device's one sample), through a pre-delay and a low cut, out through a high cut and a width.
pub mod reverb {
    pub const SIZE: usize = 0;
    pub const DECAY: usize = 1;
    pub const DAMPING: usize = 2;
    pub const MIX: usize = 3;
    pub const MODE: usize = 4;
    pub const PRE_DELAY: usize = 5;
    pub const LOW_CUT: usize = 6;
    pub const HIGH_CUT: usize = 7;
    pub const WIDTH: usize = 8;
    /// How far the hall's delay lines sway, so it doesn't ring on one note; how much of the early
    /// reflections; and how much of the impulse response plays.
    pub const MODULATION: usize = 9;
    pub const EARLY: usize = 10;
    pub const LENGTH: usize = 11;
    /// How much the allpasses before the hall scatter; and holding the hall as it is, nothing more going in.
    pub const DIFFUSION: usize = 12;
    pub const FREEZE: usize = 13;
    pub const MODES: [&str; 2] = ["Hall", "Convolution"];
    pub const HALL: usize = 0;
    pub const CONVOLUTION: usize = 1;
}

/// The EQ: `BANDS` band slots, each switched on or off, then the output level. Adding a band in
/// the editor switches on a free slot.
pub mod eq {
    pub const BANDS: usize = 8;
    pub const ON: usize = 0;
    pub const TYPE: usize = 1;
    pub const FREQ: usize = 2;
    pub const GAIN: usize = 3;
    pub const Q: usize = 4;
    /// How steep a band's sides are (`SLOPES`, in dB an octave): a cut's or a band-pass's fall, a
    /// shelf's step, a notch's depth; a bell is the bell it is at 12, one with sides half as steep
    /// at 6, and a band lifted or cut flat across with sides that steep past 12.
    pub const SLOPE: usize = 5;
    /// Where the band works: both sides, the middle, the sides, or one side.
    pub const PLACE: usize = 6;
    pub const BAND_PARAMS: usize = 7;
    pub const PLACES: [&str; 5] = ["Stereo", "Mid", "Side", "Left", "Right"];
    pub const STEREO: usize = 0;
    pub const MID: usize = 1;
    pub const SIDE: usize = 2;
    pub const LEFT: usize = 3;
    pub const RIGHT: usize = 4;
    pub const OUTPUT: usize = BANDS * BAND_PARAMS;
    pub const TYPES: [&str; 7] = ["Bell", "Low Shelf", "High Shelf", "Low Cut", "High Cut", "Band-pass", "Notch"];
    pub const BELL: usize = 0;
    pub const LOW_SHELF: usize = 1;
    pub const HIGH_SHELF: usize = 2;
    pub const LOW_CUT: usize = 3;
    pub const HIGH_CUT: usize = 4;
    pub const BAND_PASS: usize = 5;
    pub const NOTCH: usize = 6;
    pub const SLOPES: [&str; 6] = ["6 dB", "12 dB", "18 dB", "24 dB", "36 dB", "48 dB"];
    /// Each slope in dB an octave, and the one a band starts with.
    pub const SLOPE_DB: [f32; 6] = [6.0, 12.0, 18.0, 24.0, 36.0, 48.0];
    pub const SLOPE_12: usize = 1;

    pub fn band(index: usize, field: usize) -> usize {
        index * BAND_PARAMS + field
    }

    /// Whether a type of band has a gain: cuts and notches don't.
    pub fn has_gain(kind: usize) -> bool {
        matches!(kind, BELL | LOW_SHELF | HIGH_SHELF)
    }
}

/// The Dynamic EQ: bands set as the EQ's are, each with how far its gain moves by how loud its own part
/// of the sound, or of a key, is (see `audio::dynamic_eq`).
pub mod dynamic_eq {
    use super::eq;
    pub use super::eq::{FREQ, GAIN, ON, Q};

    pub const BANDS: usize = 6;
    /// The EQ's types that have a gain to move: its first.
    pub const TYPES: [&str; 3] = [eq::TYPES[eq::BELL], eq::TYPES[eq::LOW_SHELF], eq::TYPES[eq::HIGH_SHELF]];
    /// After a band's parameters that are the EQ's: how far its gain moves at most, up or down.
    pub const RANGE: usize = eq::BAND_PARAMS;
    pub const THRESHOLD: usize = RANGE + 1;
    /// Whether it moves where it hears more than the threshold, or less.
    pub const WHEN: usize = RANGE + 2;
    pub const WHENS: [&str; 2] = ["Above", "Below"];
    pub const BELOW: usize = 1;
    /// How long its gain takes to move, and to come back.
    pub const ATTACK: usize = RANGE + 3;
    pub const RELEASE: usize = RANGE + 4;
    /// What it hears its part of: the key, if one is sidechained, or the sound itself all the same.
    pub const HEARS: usize = RANGE + 5;
    pub const HEARD: [&str; 2] = ["Key", "Itself"];
    pub const KEY: usize = 0;
    pub const BAND_PARAMS: usize = eq::BAND_PARAMS + 6;
    pub const OUTPUT: usize = BANDS * BAND_PARAMS;
    /// The band whose part, as it hears it, is all that is let out: off, or one of them.
    pub const LISTEN: usize = OUTPUT + 1;

    pub fn band(index: usize, field: usize) -> usize {
        index * BAND_PARAMS + field
    }
}

/// The Chroma Key: the screen's colour, how its matte is pulled and refined, how its spill is
/// taken out of what stays, a crop for what lies outside the screen, and what is shown.
pub mod key {
    pub const RED: usize = 0;
    pub const GREEN: usize = 1;
    pub const BLUE: usize = 2;
    pub const STRENGTH: usize = 3;
    pub const BALANCE: usize = 4;
    pub const CLIP_BLACK: usize = 5;
    pub const CLIP_WHITE: usize = 6;
    pub const SHRINK: usize = 7;
    pub const SOFTEN: usize = 8;
    pub const DESPILL: usize = 9;
    pub const CROP_LEFT: usize = 10;
    pub const CROP_RIGHT: usize = 11;
    pub const CROP_TOP: usize = 12;
    pub const CROP_BOTTOM: usize = 13;
    pub const VIEW: usize = 14;
    pub const VIEWS: [&str; 2] = ["Result", "Matte"];
    /// A green screen's green.
    pub const GREEN_SCREEN: [f32; 3] = [0.0, 177.0, 64.0];
}

/// The Glow: what of the picture glows, how far and which way it reaches, its colour, and how it is
/// laid over the picture.
pub mod glow {
    pub const THRESHOLD: usize = 0;
    pub const KNEE: usize = 1;
    pub const RADIUS: usize = 2;
    pub const INTENSITY: usize = 3;
    pub const SATURATION: usize = 4;
    pub const TINT: usize = 5;
    pub const TINT_HUE: usize = 6;
    pub const STRETCH: usize = 7;
    pub const ANGLE: usize = 8;
    pub const BLEND: usize = 9;
    pub const BLENDS: [&str; 4] = ["Add", "Screen", "Lighten", "Behind"];
    pub const VIEW: usize = 10;
    pub const VIEWS: [&str; 2] = ["Result", "Glow"];
}

/// The Audio Layer and the Instrument Layer: up to `MOST` layers, each an output with a parallel
/// chain, mixed back as its `MIX` says. The Audio Layer gives every layer its input;
/// the Instrument Layer gives every layer's chain the track's notes, for the instrument it starts with.
pub mod layer {
    use super::Param;
    use crate::model::OutputMix;

    pub const LAYERS: usize = 0;
    /// The choices of how many layers, from 2.
    pub const COUNTS: [&str; 5] = ["2", "3", "4", "5", "6"];
    pub const MOST: usize = 6;
    pub const MIX: OutputMix = OutputMix::new(LAYERS + 1, MOST, Some(LAYERS));

    pub(super) fn params() -> Vec<Param> {
        let mut params = vec![Param::choice("Layers", &COUNTS, 0)];
        params.extend(MIX.params("Layer", |level, _| (Param::new(level, -60.0, 6.0, 0.0, "dB"), 0.0)));
        params
    }
}

/// The Band Split: how many bands, how steeply they part, the frequencies between them, and what
/// they are mixed at.
pub mod split {
    use super::{Curve, Param};
    use crate::model::OutputMix;

    pub const BANDS: usize = 0;
    pub const SLOPE: usize = 1;
    /// The choices of how many bands, from 2.
    pub const COUNTS: [&str; 4] = ["2", "3", "4", "5"];
    /// How steeply the bands part at each crossover: Linkwitz-Riley crossovers of the 2nd, 4th and
    /// 8th order.
    pub const SLOPES: [&str; 3] = ["12 dB", "24 dB", "48 dB"];
    /// The most bands there can be.
    pub const MOST: usize = 5;
    pub const DEFAULTS: [f32; MOST - 1] = [200.0, 2500.0, 6000.0, 12000.0];
    pub const MIX: OutputMix = OutputMix::new(crossover(MOST - 1), MOST, Some(BANDS));

    /// The parameter of the crossover above band `k`.
    pub const fn crossover(k: usize) -> usize {
        2 + k
    }

    pub(super) fn params() -> Vec<Param> {
        let mut params = vec![Param::choice("Bands", &COUNTS, 1), Param::choice("Slope", &SLOPES, 1)];
        params.extend(DEFAULTS.iter().enumerate().map(|(k, f)| Param::with_curve(&format!("Crossover {}", k + 1), 30.0, 18000.0, *f, "Hz", Curve::Log)));
        params.extend(MIX.params("Band", |level, _| (Param::new(level, -60.0, 6.0, 0.0, "dB"), 0.0)));
        params
    }

    /// The bands' names, low to high, when there are `bands`.
    pub fn names(bands: usize) -> &'static [&'static str] {
        match bands {
            0..=2 => &["Low", "High"],
            3 => &["Low", "Mid", "High"],
            4 => &["Low", "Low Mid", "High Mid", "High"],
            _ => &["Sub", "Low", "Mid", "High Mid", "High"],
        }
    }
}

pub mod compressor {
    pub const THRESHOLD: usize = 0;
    pub const RATIO: usize = 1;
    pub const ATTACK: usize = 2;
    pub const RELEASE: usize = 3;
    pub const MAKEUP: usize = 4;
    /// Whether the makeup is the Makeup knob's (`makeup::MANUAL`) or brings the loudness back
    /// to the input's, the knob a trim on top (`makeup::AUTO`).
    pub const MAKEUP_MODE: usize = 5;
    pub const LOOKAHEAD: usize = 6;
    /// How soft the knee is; whether it follows peaks or RMS; a high-pass on what it listens to
    /// (the key, if one is sidechained); and how much of the compressed signal is mixed with the dry.
    pub const KNEE: usize = 7;
    pub const DETECT: usize = 8;
    pub const KEY_CUT: usize = 9;
    pub const MIX: usize = 10;
    /// How far the two sides are turned down together (at full, both by the louder); and whether
    /// the release lengthens the longer it has been compressing.
    pub const LINK: usize = 11;
    pub const AUTO_RELEASE: usize = 12;
    pub const DETECTS: [&str; 2] = ["Peak", "RMS"];
    pub const RMS: usize = 1;
}

/// The De-esser: finds what hisses in a voice and turns it down (see `audio::de_esser`).
pub mod de_esser {
    /// The band esses are heard and turned down in.
    pub const LOW: usize = 0;
    pub const HIGH: usize = 1;
    /// What an ess is told by: the band over what is under it by more than the Sensitivity says
    /// (`over`), or its level over the Threshold.
    pub const DETECT: usize = 2;
    pub const SENSITIVITY: usize = 3;
    pub const THRESHOLD: usize = 4;
    /// How far an ess is turned down, at most.
    pub const AMOUNT: usize = 5;
    /// Whether the band alone is turned down or the whole sound.
    pub const MODE: usize = 6;
    pub const ATTACK: usize = 7;
    pub const RELEASE: usize = 8;
    pub const LOOKAHEAD: usize = 9;
    pub const LINK: usize = 10;
    /// What comes out: the sound, what is taken out of it, or the band as it is heard.
    pub const LISTEN: usize = 11;
    pub const DETECTS: [&str; 2] = ["Relative", "Level"];
    pub const LEVEL: usize = 1;
    pub const MODES: [&str; 2] = ["Split", "Whole"];
    pub const WHOLE: usize = 1;
    pub const LISTENS: [&str; 3] = ["Off", "Taken Out", "Band"];
    pub const TAKEN: usize = 1;
    pub const BAND: usize = 2;
    /// The narrowest its band gets: its top this many times its bottom.
    pub const NARROWEST: f64 = 1.25;
    /// How far over what is under it, in dB, the band is an ess at a Sensitivity of none and of all.
    pub const OVER: [f64; 2] = [12.0, -28.0];

    /// How far over what is under it, in dB, the band is an ess at `sensitivity` (0 to 100).
    pub fn over(sensitivity: f64) -> f64 {
        OVER[0] + (OVER[1] - OVER[0]) * sensitivity / 100.0
    }

    /// The sensitivity at which the band is an ess `over` dB over what is under it.
    pub fn sensitivity(over: f64) -> f64 {
        (over - OVER[0]) / (OVER[1] - OVER[0]) * 100.0
    }
}

/// The Gate: what is under a threshold turned down, by degrees or shut out (see `audio::gate`).
pub mod gate {
    pub const THRESHOLD: usize = 0;
    /// How far under the threshold the level has to fall before it closes again.
    pub const HYSTERESIS: usize = 1;
    pub const RATIO: usize = 2;
    /// How far down it goes at most; at its top, `SHUT`, to silence.
    pub const RANGE: usize = 3;
    pub const KNEE: usize = 4;
    pub const ATTACK: usize = 5;
    pub const HOLD: usize = 6;
    pub const RELEASE: usize = 7;
    /// What of the key, or of its input, it listens to: between a low and a high cut.
    pub const KEY_LOW: usize = 8;
    pub const KEY_HIGH: usize = 9;
    pub const LOOKAHEAD: usize = 10;
    /// Whether it lets out what it listens to instead, for setting the cuts by ear.
    pub const LISTEN: usize = 11;
    pub const SHUT: f32 = 80.0;
}

pub mod transient {
    pub const ATTACK: usize = 0;
    pub const SUSTAIN: usize = 1;
    pub const OUTPUT: usize = 2;
    pub const MIX: usize = 3;
}

/// Pitch Correct: a sung line pulled to the notes of a scale (see `audio::pitch_correct`).
pub mod pitch_correct {
    /// What it pulls to, one of `scale::choices`, and the root of one of its own.
    pub const SCALE: usize = 0;
    pub const ROOT: usize = 1;
    pub const SPEED: usize = 2;
    pub const HUMANIZE: usize = 3;
    pub const TOLERANCE: usize = 4;
    pub const AMOUNT: usize = 5;
    pub const MIX: usize = 6;
}

/// The Pitch Shifter: the sound moved up or down (see `audio::pitch_shifter`).
pub mod pitch_shifter {
    pub const MODE: usize = 0;
    pub const SEMITONES: usize = 1;
    pub const CENTS: usize = 2;
    /// How far the formants are moved, and how much of the pitch's way they are kept from going too.
    pub const FORMANTS: usize = 3;
    pub const KEEP: usize = 4;
    /// How long the Grain mode's grains are.
    pub const GRAIN: usize = 5;
    /// How far apart the sides are, the left down and the right up by half of it.
    pub const DETUNE: usize = 6;
    /// How late what is moved is heard, in ms or as a note value, and how much of it goes in again.
    pub const TIME: usize = 7;
    pub const SYNC: usize = 8;
    pub const DIVISION: usize = 9;
    pub const FEEL: usize = 10;
    pub const FEEDBACK: usize = 11;
    pub const LOW_CUT: usize = 12;
    pub const HIGH_CUT: usize = 13;
    pub const MIX: usize = 14;
    pub const MODES: [&str; 3] = ["Tonal", "Voice", "Grain"];
    pub const TONAL: usize = 0;
    pub const VOICE: usize = 1;
    pub const GRAINS: usize = 2;
    /// The furthest it moves, in semitones.
    pub const FURTHEST: f32 = 24.0;

    pub const TIMING: super::super::division::Timing = super::super::division::Timing { time: TIME, sync: SYNC, division: DIVISION, feel: FEEL };

    /// How far each side's pitch and its formants are moved, in semitones, `pitch` semitones up with
    /// the sides `detune` cents apart, `keep` percent of the formants kept where they are and those
    /// moved `formants` semitones on top.
    pub fn shifts(pitch: f64, detune: f64, keep: f64, formants: f64) -> [[f64; 2]; 2] {
        [-0.5, 0.5].map(|side| {
            let pitch = pitch + detune * side / 100.0;
            [pitch, pitch * (1.0 - keep / 100.0) + formants]
        })
    }
}

/// The Vocoder: the shape a voice's spectrum has, given to another sound (see `audio::vocoder`).
pub mod vocoder {
    use super::super::pattern::note_name;

    /// What is given the voice's shape (`CARRIERS`), the other of the two being the voice.
    pub const CARRIER: usize = 0;
    /// The built-in carrier's: its wave, what sets its pitch (`PITCHES`), the note and the chord on it
    /// (one of `chord::choices`), how far it is tuned from there, how wide a pulse is, how far apart in pitch
    /// its two sides are, and how long it takes to another pitch.
    pub const WAVE: usize = 1;
    pub const PITCH: usize = 2;
    pub const NOTE: usize = 3;
    pub const CHORD: usize = 4;
    pub const TUNE: usize = 5;
    pub const PULSE_WIDTH: usize = 6;
    pub const DETUNE: usize = 7;
    pub const GLIDE: usize = 8;
    /// How many bands there are, from where to where, and how wide each is against meeting the next.
    pub const BANDS: usize = 9;
    pub const LOW: usize = 10;
    pub const HIGH: usize = 11;
    pub const BANDWIDTH: usize = 12;
    /// How fast the bands follow the voice.
    pub const ATTACK: usize = 13;
    pub const RELEASE: usize = 14;
    /// How far up or down the carrier's bands the voice's are given.
    pub const FORMANT: usize = 15;
    /// How far the carrier's own tone is evened out first.
    pub const FLATTEN: usize = 16;
    /// How much of what the voice hisses is noise rather than the carrier.
    pub const SIBILANCE: usize = 17;
    pub const DEPTH: usize = 18;
    pub const FREEZE: usize = 19;
    pub const OUTPUT: usize = 20;
    pub const MIX: usize = 21;

    pub const CARRIERS: [&str; 3] = ["Built-in", "Sidechain", "Input"];
    pub const BUILT_IN: usize = 0;
    pub const SIDECHAIN: usize = 1;
    pub const INPUT: usize = 2;
    pub const WAVES: [&str; 3] = ["Saw", "Pulse", "Noise"];
    pub const SAW: usize = 0;
    pub const PULSE: usize = 1;
    pub const NOISE: usize = 2;
    /// The Note, the pitch of the voice, or the note of the song's scale nearest it.
    pub const PITCHES: [&str; 3] = ["Note", "Voice", "Scale"];
    pub const NOTE_SET: usize = 0;
    pub const FOLLOW: usize = 1;
    pub const IN_SCALE: usize = 2;

    pub const LEAST_BANDS: usize = 8;
    pub const MOST_BANDS: usize = 40;

    /// The lowest note the Note goes to, C0, and how many there are from it.
    pub const LOWEST_NOTE: u8 = 24;
    const NOTES: u8 = 49;

    pub fn notes() -> Vec<String> {
        (LOWEST_NOTE..LOWEST_NOTE + NOTES).map(note_name).collect()
    }
}

pub mod limiter {
    pub const GAIN: usize = 0;
    pub const CEILING: usize = 1;
    pub const RELEASE: usize = 2;
    pub const LOOKAHEAD: usize = 3;
    /// How far the two sides are held down together: by the louder, at full.
    pub const LINK: usize = 4;
}

/// A compressor's makeup: the Makeup (or Output) knob's alone, or the loudness coming out matched to
/// the loudness going in, the knob a trim on top.
pub mod makeup {
    pub const MODES: [&str; 2] = ["Manual", "Auto"];
    pub const MANUAL: usize = 0;
    pub const AUTO: usize = 1;
}

/// A compressor's or a gate's lookahead: how far ahead of the sound it turns down it hears it, which
/// makes the device that much late.
pub mod lookahead {
    pub const CHOICES: [&str; 4] = ["Off", "1 ms", "5 ms", "10 ms"];
    const MS: [f32; 4] = [0.0, 1.0, 5.0, 10.0];
    /// The longest, in seconds.
    pub const MOST: f32 = 0.010;

    /// Choice `choice` in samples at `sample_rate`.
    pub fn samples(choice: f32, sample_rate: f32) -> usize {
        (MS[(choice.round().max(0.0) as usize).min(MS.len() - 1)] / 1000.0 * sample_rate).round() as usize
    }
}

pub mod multiband {
    pub const LOW_CROSS: usize = 0;
    pub const HIGH_CROSS: usize = 1;
    pub const BAND_BASE: usize = 2;
    /// Each band's own, from `band`.
    pub const THRESHOLD: usize = 0;
    pub const RATIO: usize = 1;
    pub const ATTACK: usize = 2;
    pub const RELEASE: usize = 3;
    pub const GAIN: usize = 4;
    pub const BAND_PARAMS: usize = 5;
    pub const OUTPUT: usize = 17;
    /// As the Compressor's: in Auto, Output is a trim on the loudness matched.
    pub const MAKEUP_MODE: usize = 18;
    pub const LOOKAHEAD: usize = 19;
    pub const KNEE: usize = 20;
    pub const MIX: usize = 21;
    pub const BANDS: [&str; 3] = ["Low", "Mid", "High"];
    /// Each band's attack and release to start, in ms: slower the lower it is, as a low band's
    /// cycles are longer.
    pub const ATTACKS: [f32; 3] = [20.0, 10.0, 5.0];
    pub const RELEASES: [f32; 3] = [200.0, 120.0, 80.0];

    pub fn band(index: usize, field: usize) -> usize {
        BAND_BASE + index * BAND_PARAMS + field
    }
}

pub mod poly {
    use super::super::lfo::{Wave, labels};

    pub const VOLUME: usize = 0;
    pub const CUTOFF: usize = 1;
    pub const RESONANCE: usize = 2;
    pub const ATTACK: usize = 3;
    pub const RELEASE: usize = 4;
    pub const DECAY: usize = 5;
    pub const SUSTAIN: usize = 6;
    pub const FILTER: usize = 7;
    pub const FILTER_ENV: usize = 8;
    pub const F_ATTACK: usize = 9;
    pub const F_DECAY: usize = 10;
    pub const F_SUSTAIN: usize = 11;
    pub const F_RELEASE: usize = 12;
    pub const KEY_TRACK: usize = 13;
    pub const VELOCITY: usize = 14;
    pub const GLIDE: usize = 15;
    /// The chorus over the voices: how much, and how fast it sweeps.
    pub const CHORUS: usize = 16;
    pub const CHORUS_RATE: usize = 17;
    /// How hard the voice is pushed into saturation before the first filter.
    pub const DRIVE: usize = 18;
    /// How notes share the voices (`VOICE_MODES`): each its own; one at a time, each starting afresh;
    /// or one at a time, a note sliding into the next while a key is held.
    pub const VOICES: usize = 19;
    /// How much a note's velocity scales the filter envelope's amount, and how far the filter
    /// envelope moves the pitch.
    pub const FILTER_VEL: usize = 20;
    pub const ENV_PITCH: usize = 21;
    /// The envelopes' shapes: a hold between attack and decay, a curve (bent toward a fast start
    /// below zero, a slow one above) and whether the attack and decay repeat while the note is held.
    /// The amp envelope's, the filter envelope's, and the mod envelope's with its own times.
    pub const HOLD: usize = 22;
    pub const CURVE: usize = 23;
    pub const LOOP: usize = 24;
    pub const F_HOLD: usize = 25;
    pub const F_CURVE: usize = 26;
    pub const F_LOOP: usize = 27;
    pub const M_ATTACK: usize = 28;
    pub const M_HOLD: usize = 29;
    pub const M_DECAY: usize = 30;
    pub const M_SUSTAIN: usize = 31;
    pub const M_RELEASE: usize = 32;
    pub const M_CURVE: usize = 33;
    pub const M_LOOP: usize = 34;
    /// The second filter, and how the two are joined (`ROUTINGS`): the first into the second, or
    /// side by side.
    pub const FILTER2: usize = 35;
    pub const CUTOFF2: usize = 36;
    pub const RESONANCE2: usize = 37;
    pub const KEY_TRACK2: usize = 38;
    pub const FILTER_ENV2: usize = 39;
    pub const ROUTING: usize = 40;
    /// Noise of its own, with its own decay (to its sustain, under the amp envelope), coloured
    /// dark to bright, sent to a filter as the oscillators are.
    pub const NOISE_TYPE: usize = 41;
    pub const NOISE_LEVEL: usize = 42;
    pub const NOISE_COLOR: usize = 43;
    pub const NOISE_DECAY: usize = 44;
    pub const NOISE_SUSTAIN: usize = 45;
    pub const NOISE_TO: usize = 46;
    /// A sub oscillator under the note, an octave or two down, into the first filter.
    pub const SUB_WAVE: usize = 47;
    pub const SUB_OCTAVE: usize = 48;
    pub const SUB_LEVEL: usize = 49;
    /// The arpeggiator and the chord each note plays (one of `chord::choices`).
    pub const ARP: usize = 50;
    pub const ARP_MODE: usize = 51;
    pub const ARP_RATE: usize = 52;
    pub const ARP_OCTAVES: usize = 53;
    pub const ARP_GATE: usize = 54;
    pub const CHORD: usize = 55;
    /// A delay and a reverb after the chorus, so a preset carries its space.
    pub const DELAY_DIVISION: usize = 56;
    pub const DELAY_FEEDBACK: usize = 57;
    pub const DELAY_MIX: usize = 58;
    pub const DELAY_MODE: usize = 59;
    pub const REVERB_SIZE: usize = 60;
    pub const REVERB_DECAY: usize = 61;
    pub const REVERB_DAMPING: usize = 62;
    pub const REVERB_MIX: usize = 63;
    /// How far each note's pitch wanders from true, and the tuning (`TUNINGS`) from a root.
    pub const DRIFT: usize = 64;
    pub const TUNING: usize = 65;
    pub const TUNING_ROOT: usize = 66;
    /// Four macros: knobs that move whatever the modulation slots map them to.
    pub const MACRO_BASE: usize = 67;
    pub const MACRO_COUNT: usize = 4;
    /// `MOD_COUNT` modulation slots: a source (`MOD_SOURCES`) moving a target (`mod_target_names`)
    /// by an amount, a share of the target's range.
    pub const MOD_BASE: usize = 71;
    pub const MOD_COUNT: usize = 8;
    pub const MOD_SOURCE: usize = 0;
    pub const MOD_TARGET: usize = 1;
    pub const MOD_AMOUNT: usize = 2;
    pub const MOD_PARAMS: usize = 3;
    /// `LFO_COUNT` LFOs, each note's own: on, its shape, rate (or a note value to sync to), how
    /// long it takes to come in, how its rate follows the keys, and how far it moves the pitch
    /// (cents), the first cutoff, every oscillator's position and the level.
    pub const LFO_BASE: usize = 95;
    pub const LFO_COUNT: usize = 3;
    pub const LFO_ON: usize = 0;
    pub const LFO_SHAPE: usize = 1;
    pub const LFO_RATE: usize = 2;
    pub const LFO_SYNC: usize = 3;
    pub const LFO_DELAY: usize = 4;
    pub const LFO_TRACK: usize = 5;
    pub const LFO_PITCH: usize = 6;
    pub const LFO_CUTOFF: usize = 7;
    pub const LFO_POSITION: usize = 8;
    pub const LFO_LEVEL: usize = 9;
    pub const LFO_PARAMS: usize = 10;
    pub const OSC_BASE: usize = 125;
    pub const OSC_COUNT: usize = 4;
    pub const ON: usize = 0;
    pub const MODE: usize = 1;
    pub const WAVE: usize = 2;
    pub const TABLE: usize = 3;
    pub const POSITION: usize = 4;
    pub const OCTAVE: usize = 5;
    pub const SEMI: usize = 6;
    pub const FINE: usize = 7;
    pub const LEVEL: usize = 8;
    pub const PAN: usize = 9;
    pub const UNISON: usize = 10;
    pub const DETUNE: usize = 11;
    pub const ROOT: usize = 12;
    pub const LOOP_SAMPLE: usize = 13;
    /// How a Classic or Wavetable oscillator's wave is transformed (`WARPS`), how much, and which
    /// oscillator drives FM, Sync and Ring.
    pub const WARP: usize = 14;
    pub const WARP_AMOUNT: usize = 15;
    pub const WARP_SOURCE: usize = 16;
    /// The grains of a Granular oscillator: their length, how many start each second, how far
    /// their start strays from the position, how fast the position moves, and their pitch's
    /// random spread.
    pub const GRAIN_SIZE: usize = 17;
    pub const GRAIN_DENSITY: usize = 18;
    pub const GRAIN_SPRAY: usize = 19;
    pub const GRAIN_SCAN: usize = 20;
    pub const GRAIN_JITTER: usize = 21;
    /// Its unison voices' spread across the sides, how loud the detuned ones are against the one
    /// in the middle (two of an even number), and whether every voice starts its cycle at the same
    /// place (`PHASES`).
    pub const WIDTH: usize = 22;
    pub const BLEND: usize = 23;
    pub const PHASE: usize = 24;
    /// Its own saturation, and which filter it goes to (`DESTINATIONS`).
    pub const OSC_DRIVE: usize = 25;
    pub const TO: usize = 26;
    /// A second table a Wavetable oscillator morphs toward, and a formant shift that keeps the
    /// note.
    pub const TABLE_B: usize = 27;
    pub const MORPH: usize = 28;
    pub const FORMANT: usize = 29;
    /// An Additive oscillator's partials: how many of the drawn table's, a tilt in dB an octave,
    /// odd against even, and how far they are stretched apart (a stiff string's).
    pub const HARMONICS: usize = 30;
    pub const TILT: usize = 31;
    pub const ODD_EVEN: usize = 32;
    pub const STRETCH: usize = 33;
    /// How loud a Sample or Granular oscillator's sample itself is, before its saturation.
    pub const SAMPLE_GAIN: usize = 34;
    pub const OSC_PARAMS: usize = 35;
    pub const MODES: [&str; 5] = ["Classic", "Wavetable", "Sample", "Granular", "Additive"];
    pub const SAMPLE: usize = 2;
    pub const GRANULAR: usize = 3;
    pub const ADDITIVE: usize = 4;
    pub const WARPS: [&str; 7] = ["Off", "FM", "Sync", "Fold", "Bend", "Crush", "Ring"];
    pub const RING: usize = 6;
    pub const SOURCES: [&str; 4] = ["Osc 1", "Osc 2", "Osc 3", "Osc 4"];
    pub const WAVES: [&str; 6] = ["Sine", "Triangle", "Saw", "Square", "Pulse", "Noise"];
    pub const TABLES: [&str; 7] = ["Basic", "Pulse", "Harmonic", "Formant", "Sync", "FM", "Sample"];
    /// The wavetable built from the oscillator's sample; the ones before it are built in.
    pub const SAMPLE_TABLE: usize = 6;
    pub const ROUTINGS: [&str; 2] = ["Series", "Parallel"];
    pub const SERIES: usize = 0;
    pub const DESTINATIONS: [&str; 4] = ["Filter 1", "Filter 2", "Both", "Direct"];
    pub const TO_FILTER1: usize = 0;
    pub const TO_FILTER2: usize = 1;
    pub const TO_BOTH: usize = 2;
    pub const TO_DIRECT: usize = 3;
    pub const VOICE_MODES: [&str; 3] = ["Poly", "Mono", "Legato"];
    pub const POLY: usize = 0;
    pub const MONO: usize = 1;
    pub const LEGATO: usize = 2;
    pub const LFO_WAVES: [Wave; 5] = [Wave::Sine, Wave::Triangle, Wave::Square, Wave::Saw, Wave::Random];
    pub const LFO_SHAPES: [&str; 5] = labels(LFO_WAVES);
    pub const PHASES: [&str; 2] = ["Random", "Reset"];
    pub const NOISES: [&str; 2] = ["White", "Pink"];
    pub const SUB_WAVES: [&str; 3] = ["Sine", "Triangle", "Square"];
    pub const SUB_OCTAVES: [&str; 2] = ["-1", "-2"];
    pub const TUNINGS: [&str; 9] = ["12-TET", "Just", "Pythagorean", "Meantone", "Werckmeister III", "Kirnberger III", "19-TET", "24-TET", "Scale File"];
    pub const SCALE_FILE: usize = 8;
    pub const MOD_SOURCES: [&str; 16] = ["Off", "LFO 1", "LFO 2", "LFO 3", "Filter Env", "Amp Env", "Mod Env", "Velocity", "Key", "Pressure", "Timbre", "Random", "Macro 1", "Macro 2", "Macro 3", "Macro 4"];
    /// The modulation targets that aren't one of the oscillators': first the pitch, then the
    /// parameter each names.
    pub const MOD_GLOBAL_TARGETS: [(&str, usize); 16] = [("Pitch", usize::MAX), ("Cutoff 1", CUTOFF), ("Resonance 1", RESONANCE), ("Cutoff 2", CUTOFF2), ("Resonance 2", RESONANCE2), ("Drive", DRIVE), ("Volume", VOLUME), ("Noise Level", NOISE_LEVEL), ("Sub Level", SUB_LEVEL), ("LFO 1 Rate", LFO_BASE + LFO_RATE), ("LFO 2 Rate", LFO_BASE + LFO_PARAMS + LFO_RATE), ("LFO 3 Rate", LFO_BASE + 2 * LFO_PARAMS + LFO_RATE), ("Chorus", CHORUS), ("Delay Mix", DELAY_MIX), ("Reverb Mix", REVERB_MIX), ("Filter Env Amount", FILTER_ENV)];
    /// Each oscillator's modulation targets: its pitch (semitones), then the field each names.
    pub const MOD_OSC_TARGETS: [(&str, usize); 9] = [("Pitch", usize::MAX), ("Level", LEVEL), ("Pan", PAN), ("Position", POSITION), ("Warp Amount", WARP_AMOUNT), ("Morph", MORPH), ("Formant", FORMANT), ("Detune", DETUNE), ("Tilt", TILT)];
    /// How many partials an Additive oscillator's drawn table has.
    pub const PARTIALS: usize = 32;
    /// The most unison voices an oscillator has.
    pub const MOST_UNISON: usize = 8;

    pub fn osc(index: usize, field: usize) -> usize {
        OSC_BASE + index * OSC_PARAMS + field
    }

    pub fn lfo(index: usize, field: usize) -> usize {
        LFO_BASE + index * LFO_PARAMS + field
    }

    pub fn slot(index: usize, field: usize) -> usize {
        MOD_BASE + index * MOD_PARAMS + field
    }

    /// Every modulation target's name, in the order their indices go.
    pub fn mod_target_names() -> Vec<String> {
        let mut names: Vec<String> = MOD_GLOBAL_TARGETS.iter().map(|(n, _)| n.to_string()).collect();
        for o in 0..OSC_COUNT {
            names.extend(MOD_OSC_TARGETS.iter().map(|(n, _)| format!("Osc {} {n}", o + 1)));
        }
        names
    }

    /// What a modulation target is: a parameter to move, the note's pitch, or an oscillator's.
    pub enum Target {
        Param(usize),
        Pitch,
        OscPitch(usize),
    }

    pub fn mod_target(index: usize) -> Target {
        if index < MOD_GLOBAL_TARGETS.len() {
            return match MOD_GLOBAL_TARGETS[index].1 {
                usize::MAX => Target::Pitch,
                p => Target::Param(p),
            };
        }
        let rest = index - MOD_GLOBAL_TARGETS.len();
        let (o, field) = (rest / MOD_OSC_TARGETS.len(), rest % MOD_OSC_TARGETS.len());
        match MOD_OSC_TARGETS[field].1 {
            usize::MAX => Target::OscPitch(o.min(OSC_COUNT - 1)),
            f => Target::Param(osc(o.min(OSC_COUNT - 1), f)),
        }
    }

    /// The LFOs' Sync choices: off, or a note value.
    pub fn lfo_sync_names() -> Vec<String> {
        let mut names = vec!["Off".to_string()];
        names.extend(super::note_value_names());
        names
    }

    /// Each built-in tuning's degrees from its root, in cents: twelve for the twelve-note ones.
    pub fn tuning_cents(tuning: usize) -> &'static [f64] {
        const JUST: [f64; 12] = [0.0, 111.73, 203.91, 315.64, 386.31, 498.04, 590.22, 701.96, 813.69, 884.36, 1017.60, 1088.27];
        const PYTHAGOREAN: [f64; 12] = [0.0, 113.69, 203.91, 294.13, 407.82, 498.04, 611.73, 701.96, 815.64, 905.87, 996.09, 1109.78];
        const MEANTONE: [f64; 12] = [0.0, 76.05, 193.16, 310.26, 386.31, 503.42, 579.47, 696.58, 772.63, 889.74, 1006.84, 1082.89];
        const WERCKMEISTER: [f64; 12] = [0.0, 90.225, 192.18, 294.135, 390.225, 498.045, 588.27, 696.09, 792.18, 888.27, 996.09, 1092.18];
        const KIRNBERGER: [f64; 12] = [0.0, 90.225, 193.157, 294.135, 386.314, 498.045, 590.22, 696.578, 792.18, 889.735, 996.09, 1088.269];
        const EQUAL: [f64; 12] = [0.0, 100.0, 200.0, 300.0, 400.0, 500.0, 600.0, 700.0, 800.0, 900.0, 1000.0, 1100.0];
        match tuning {
            1 => &JUST,
            2 => &PYTHAGOREAN,
            3 => &MEANTONE,
            4 => &WERCKMEISTER,
            5 => &KIRNBERGER,
            _ => &EQUAL,
        }
    }

    /// A key `note` as semitones of twelve-tone equal temperament, in `tuning` from `root`: a
    /// twelve-note tuning's degrees from the root, an N-tone one's steps of an octave over N, a
    /// scale file's degrees (its last the period).
    pub fn tuned(note: f64, tuning: usize, root: f64, scale: Option<&[f64]>) -> f64 {
        let step = note - root;
        let from = step.floor();
        let frac = step - from;
        let degree = |k: f64| -> f64 {
            let k = k as i64;
            match tuning {
                6 => k as f64 * 1200.0 / 19.0,
                7 => k as f64 * 50.0,
                // A scale file's degrees over the root, its last the period: as many steps a
                // period as it has degrees.
                8 => match scale {
                    Some(cents) if !cents.is_empty() => {
                        let n = cents.len() as i64;
                        let (period, d) = (k.div_euclid(n), k.rem_euclid(n) as usize);
                        period as f64 * cents[cents.len() - 1] + if d == 0 { 0.0 } else { cents[d - 1] }
                    }
                    _ => k as f64 * 100.0,
                },
                t => {
                    let cents = tuning_cents(t);
                    let (octave, d) = (k.div_euclid(12), k.rem_euclid(12) as usize);
                    octave as f64 * 1200.0 + cents[d]
                }
            }
        };
        root + (degree(from) + (degree(from + 1.0) - degree(from)) * frac) / 100.0
    }
}

/// A tuning from a Scala file: its degrees over the root in cents, the last the period.
#[derive(Clone, PartialEq, Debug)]
pub struct Tuning {
    pub name: String,
    pub cents: Vec<f64>,
}

impl Tuning {
    /// Reads a Scala `.scl` file: comments (`!`), a description, the count, then each degree as
    /// cents (with a point) or a ratio.
    pub fn parse_scl(name: &str, text: &str) -> Option<Self> {
        let mut lines = text.lines().map(str::trim).filter(|l| !l.starts_with('!'));
        let description = lines.next()?.to_string();
        let count: usize = lines.next()?.split_whitespace().next()?.parse().ok()?;
        let mut cents = Vec::with_capacity(count);
        for line in lines.take(count) {
            let word = line.split_whitespace().next()?;
            let value = if word.contains('.') {
                word.parse::<f64>().ok()?
            } else if let Some((n, d)) = word.split_once('/') {
                1200.0 * (n.parse::<f64>().ok()? / d.parse::<f64>().ok()?).log2()
            } else {
                1200.0 * word.parse::<f64>().ok()?.log2()
            };
            cents.push(value);
        }
        (cents.len() == count && count >= 1).then(|| Self { name: if description.is_empty() { name.to_string() } else { description }, cents })
    }
}

impl Device {
    /// Gives a Polysynth oscillator a sample and turns it on. It plays the sample as a sample,
    /// unless it builds a wavetable from it or plays it as grains already.
    pub fn load_oscillator_sample(&mut self, osc: usize, path: std::path::PathBuf) {
        if self.samples.len() < poly::OSC_COUNT {
            self.samples.resize(poly::OSC_COUNT, None);
        }
        let mut media = super::MediaRef::default();
        media.set_path(path);
        self.samples[osc] = Some(media);
        let read = |d: &Device, field: usize| d.params.get(poly::osc(osc, field)).map_or(0, |p| p.denormalize(p.value).round() as usize);
        let (mode, table) = (read(self, poly::MODE), read(self, poly::TABLE));
        let keeps = (mode == 1 && table == poly::SAMPLE_TABLE) || mode == poly::GRANULAR;
        for (field, value) in [(poly::MODE, if keeps { mode } else { poly::SAMPLE }), (poly::ON, 1)] {
            if let Some(p) = self.params.get_mut(poly::osc(osc, field)) {
                p.value = p.normalize(value as f32);
            }
        }
    }

    /// The notes the device plays something of its own on, and what: a drum machine's pads and
    /// patterns. A Sampler's slices are known once its loop is heard (`audio::sampler::slice_notes`).
    /// Other devices play whatever they are given.
    pub fn played_notes(&self) -> Option<Vec<(u8, String)>> {
        self.kit.as_ref().map(|k| k.played_notes())
    }

    /// For a Key Filter that plays, the mode it puts notes in the scale with (see
    /// `audio::note_fx::snap_to_scale`); None for any other device.
    pub fn key_filter(&self) -> Option<usize> {
        (self.name == "Key Filter" && self.plugin.is_none() && self.on()).then(|| self.params.first().map_or(0.0, |p| p.denormalize(p.value)).round().max(0.0) as usize)
    }

    /// The device's outputs by name, when it has more than one for parallel chains to take: a drum
    /// machine's pads. None for one with a single output.
    pub fn outputs(&self) -> Vec<String> {
        if let Some(kit) = &self.kit {
            return kit.pads.iter().map(|p| p.name.clone()).collect();
        }
        if self.is_split() {
            return split::names(self.bands()).iter().map(|n| n.to_string()).collect();
        }
        if self.is_layer() {
            return (1..=self.layers()).map(|k| format!("Layer {k}")).collect();
        }
        Vec::new()
    }

    /// What its output `output` is called among them; one it has no more, by its number.
    pub fn output_name(&self, output: usize) -> String {
        self.outputs().into_iter().nth(output).unwrap_or_else(|| format!("{} {}", self.output_word(), output + 1))
    }

    /// Where among its parameters what its outputs are mixed at is, for a device that has several.
    pub fn output_mix(&self) -> Option<super::OutputMix> {
        if self.kit.is_some() {
            Some(super::drum_machine::MIX)
        } else if self.is_split() {
            Some(split::MIX)
        } else {
            self.is_layer().then_some(layer::MIX)
        }
    }

    /// Whether it listens to a key, so a sidechain can be picked for it: an audio plugin may (what
    /// it does with one is its own affair), of the built-in devices those here do.
    pub fn takes_key(&self) -> bool {
        match self.plugin {
            Some(_) => matches!(self.kind, DeviceKind::AudioFx | DeviceKind::Instrument),
            None => matches!(self.name.as_str(), "Compressor" | "De-esser" | "Ducker" | "Frequency Shifter" | "Gate" | "Dynamic EQ" | "Vocoder" | "Auto Filter" | "Freeze" | "Audio Script"),
        }
    }

    /// The parameter that sets how late it makes its sound, which neither automation nor a
    /// modulator moves: a compressor's lookahead.
    pub fn latency_params(&self) -> &'static [usize] {
        match self.name.as_str() {
            _ if self.plugin.is_some() => &[],
            "Compressor" => &[compressor::LOOKAHEAD],
            "Multiband" => &[multiband::LOOKAHEAD],
            "Limiter" => &[limiter::LOOKAHEAD],
            "De-esser" => &[de_esser::LOOKAHEAD],
            "Gate" => &[gate::LOOKAHEAD],
            "Ducker" => &[duck::MODE, duck::LOOKAHEAD],
            "Reverb" => &[reverb::MODE],
            "Harmonizer" => &[super::harmonizer::MODE],
            "Pitch Shifter" => &[pitch_shifter::MODE],
            "String Synth" => &[strings::BODY],
            _ => &[],
        }
    }

    /// Its parameter that has it play through an impulse response, and what that is at then: a Reverb's
    /// Mode, an Amp's Speaker.
    fn impulse_param(&self) -> Option<(usize, usize)> {
        match self.name.as_str() {
            _ if self.plugin.is_some() => None,
            "Reverb" => Some((reverb::MODE, reverb::CONVOLUTION)),
            "Amp" => Some((super::amp::SPEAKER, super::amp::LOADED)),
            _ => None,
        }
    }

    pub fn plays_impulse(&self) -> bool {
        self.impulse_param().is_some()
    }

    /// Gives one that plays an impulse response the file at `path` for it, and has it play that.
    pub fn load_impulse(&mut self, path: std::path::PathBuf) {
        let Some((param, value)) = self.impulse_param() else { return };
        let mut media = super::MediaRef::default();
        media.set_path(path);
        self.samples.resize(1, None);
        self.samples[0] = Some(media);
        if let Some(p) = self.params.get_mut(param) {
            p.value = p.normalize(value as f32);
        }
    }

    /// Whether what it plays through waits for its key where that is later: in Ring Mod a Ducker turns down
    /// with the key's own wave, a few samples off it would turn down beside its peaks.
    pub fn meets_key(&self) -> bool {
        self.on() && self.plugin.is_none() && self.name == "Ducker" && self.choice(duck::MODE) == duck::RING
    }

    /// How late a built-in device makes its sound, in samples at `sample_rate`: a compressor's
    /// lookahead, the Polysynth's coming down from the rate its voices run at.
    pub fn builtin_latency(&self, sample_rate: f32) -> u32 {
        if self.plugin.is_none() {
            match self.name.as_str() {
                "Polysynth" | "FM Synth" | "Sampler" => return crate::audio::oversample::DELAY as u32,
                "Distortion" => return crate::audio::distortion::LATENCY as u32,
                "Frequency Shifter" => return crate::audio::frequency_shifter::LATENCY as u32,
                "Saturator" => return crate::audio::saturator::LATENCY as u32,
                "Amp" => return crate::audio::amp::LATENCY as u32,
                "Auto Filter" => return crate::audio::auto_filter::LATENCY as u32,
                // It hears two of the lowest periods it finds before it knows the pitch.
                "Pitch Correct" => return crate::audio::pitch_correct::latency(sample_rate as f64) as u32,
                // As late as what moves its voices, which is another thing for a chord.
                "Harmonizer" => return crate::audio::harmonizer::latency(self.params.get(super::harmonizer::MODE).map_or(0, |p| p.denormalize(p.value).round() as usize), sample_rate as f64) as u32,
                // Each mode has to hear a different stretch of the sound to move it.
                "Pitch Shifter" => return crate::audio::pitch_shifter::latency(self.params.get(pitch_shifter::MODE).map_or(0, |p| p.denormalize(p.value).round() as usize), sample_rate as f64) as u32,
                "Acid Synth" => return crate::audio::oversample::DELAY as u32,
                // It shapes a frame at a time.
                "Transient Shaper" => return crate::audio::transient::latency(sample_rate) as u32,
                // As late as the slowest way through what its script makes.
                "Audio Script" | "Instrument Script" => return self.script.as_ref().map_or(0, |s| s.said().as_ref().as_ref().map_or(0, |said| said.latency(sample_rate))),
                "Time" => return crate::audio::time::LATENCY as u32,
                "Rotary" => return crate::audio::rotary::EFFECT_LATENCY as u32,
                "Organ" => return crate::audio::organ::LATENCY as u32,
                "Shaper" => return crate::audio::shaper::LATENCY as u32,
                "Beat Repeat" => return crate::audio::beat_repeat::LATENCY as u32,
                // Only Ring Mod looks ahead.
                "Ducker" if self.choice(duck::MODE) != duck::RING => return 0,
                // Convolving, it is a partition late; a hall isn't.
                "Reverb" => return if self.params.get(reverb::MODE).is_some_and(|p| p.denormalize(p.value).round() as usize == reverb::CONVOLUTION) { crate::audio::convolve::PARTITION as u32 } else { 0 },
                // A sampled body is a partition late too.
                "String Synth" => return if self.params.get(strings::BODY).is_some_and(|p| p.denormalize(p.value).round() as usize == strings::SAMPLE_BODY) { crate::audio::convolve::PARTITION as u32 } else { 0 },
                _ => {}
            }
        }
        let lookahead = self.latency_params().last().and_then(|i| self.params.get(*i)).map_or(0, |p| lookahead::samples(p.denormalize(p.value), sample_rate) as u32);
        // The Limiter finds its peaks between samples on a copy at a higher rate, which takes this long.
        let between = if self.name == "Limiter" && self.plugin.is_none() { crate::audio::oversample::DELAY as u32 } else { 0 };
        lookahead + between
    }

    /// The same in milliseconds, for one to read: it hardly depends on the rate.
    pub fn late(&self) -> f64 {
        const RATE: f32 = 48000.0;
        (self.builtin_latency(RATE) as f64 * 1000.0 / RATE as f64 * 10.0).round() / 10.0
    }

    /// What its outputs are called: a layer device's layers, others' outputs.
    pub fn output_word(&self) -> &'static str {
        if self.is_layer() { "Layer" } else { "Output" }
    }

    /// The film it plays as the sample `sample`, as the audio thread tells them apart: a Drum
    /// Machine's pad, a Sampler's zone by its id (its slices are all of one file), or what an Instrument
    /// Script reads.
    pub fn film(&self, sample: u32) -> Option<&super::MediaRef> {
        if let Some(script) = &self.script {
            let slot = script.said().as_ref().as_ref().ok()?.instrument()?.reads.get(sample as usize)?.slot;
            return self.samples.get(slot)?.as_ref().filter(|m| m.is_film());
        }
        let media = match (&self.kit, &self.sampler) {
            (Some(kit), _) => {
                let pad = sample as usize;
                kit.pads.get(pad).filter(|p| p.source == super::drum_machine::Source::Sample).and_then(|_| self.samples.get(pad)?.as_ref())
            }
            (_, Some(sampler)) if sampler.slices => sampler.slicing.media.as_ref(),
            (_, Some(sampler)) => sampler.zone(sample)?.media.as_ref(),
            _ => None,
        };
        media.filter(|m| m.is_film())
    }

    /// All the films it plays.
    pub fn films(&self) -> impl Iterator<Item = &super::MediaRef> {
        let read = self.script.as_ref().map(|s| s.said());
        let read = read.as_ref().and_then(|said| said.as_ref().as_ref().ok()?.instrument());
        if let Some(plan) = read {
            return (0..plan.reads.len() as u32).filter_map(|read| self.film(read)).collect::<Vec<_>>().into_iter();
        }
        let samples: Vec<u32> = match (&self.kit, &self.sampler) {
            (Some(kit), _) => (0..kit.pads.len() as u32).collect(),
            (_, Some(sampler)) if sampler.slices => vec![0],
            (_, Some(sampler)) => sampler.zones.iter().map(|z| z.id).collect(),
            _ => Vec::new(),
        };
        samples.into_iter().filter_map(|sample| self.film(sample)).collect::<Vec<_>>().into_iter()
    }

    /// Whether its samples are made ready for it alone, at their own rate (see `audio::sampler::Set`).
    pub fn reads_samples(&self) -> bool {
        self.sampler.is_some() || self.script.is_some()
    }

    /// Whether any of what it plays is a film, so that its track shows a picture as it plays.
    pub fn plays_films(&self) -> bool {
        self.films().next().is_some()
    }

    /// Whether it draws a sound, its own track's or the one its sidechain is from.
    pub fn draws_sound(&self) -> bool {
        self.name == "Visualizer" && self.plugin.is_none()
    }

    pub fn is_layer(&self) -> bool {
        matches!(self.name.as_str(), "Audio Layer" | "Instrument Layer") && self.plugin.is_none()
    }

    /// How many layers an Audio or Instrument Layer has.
    pub fn layers(&self) -> usize {
        self.params.get(layer::LAYERS).map_or(2, |p| p.denormalize(p.value).round() as usize + 2)
    }

    /// What the parallel chains on its outputs take.
    pub fn chain_kind(&self) -> ChainKind {
        if self.name == "Instrument Layer" && self.plugin.is_none() { ChainKind::Instruments } else { ChainKind::Effects }
    }

    /// How many outputs it can have, and so parallel chains: a Band Split's as many as it can have
    /// bands, so a chain on a band it has no more is kept for when it has it again.
    pub fn output_capacity(&self) -> usize {
        if self.is_split() {
            split::MOST
        } else if self.is_layer() {
            layer::MOST
        } else {
            self.outputs().len()
        }
    }

    fn is_split(&self) -> bool {
        self.name == "Band Split" && self.plugin.is_none()
    }

    /// How many bands a Band Split has.
    pub fn bands(&self) -> usize {
        self.params.get(split::BANDS).map_or(3, |p| p.denormalize(p.value).round() as usize + 2)
    }

    /// Gives a Chroma Key its screen's colour.
    pub fn set_key_color(&mut self, color: [u8; 3]) {
        self.set_color(key::RED, color);
    }

    /// A Chroma Key's screen colour.
    pub fn key_color(&self) -> [u8; 3] {
        self.color(key::RED)
    }

    /// The colour whose red, green and blue are the parameters from `at` on.
    pub fn color(&self, at: usize) -> [u8; 3] {
        [0, 1, 2].map(|k| self.params.get(at + k).map_or(0, |p| p.denormalize(p.value).round() as u8))
    }

    pub fn set_color(&mut self, at: usize, color: [u8; 3]) {
        for (k, v) in color.into_iter().enumerate() {
            if let Some(p) = self.params.get_mut(at + k) {
                p.value = p.normalize(v as f32);
            }
        }
    }

    pub fn is_mask(&self) -> bool {
        self.name == "Mask" && self.plugin.is_none()
    }

    /// Whether it is an effect of the app's own that is set to take in another track's picture.
    pub fn takes_track(&self) -> bool {
        self.is_mask() && self.choice(mask::SHAPE) == mask::TRACK || self.name == "Displace" && self.plugin.is_none() && self.choice(super::displace::SOURCE) == super::displace::TRACK
    }

    /// Whether it puts something somewhere in the picture, which handles in the preview move.
    pub fn is_placed(&self) -> bool {
        self.is_mask() || self.name == "Transform" && self.plugin.is_none()
    }

    /// The setting of one of its choices, as it is in itself.
    pub fn choice(&self, param: usize) -> usize {
        self.params.get(param).map_or(0, |p| p.denormalize(p.value).round().max(0.0) as usize)
    }

    pub fn catalog(kind: DeviceKind) -> &'static [&'static str] {
        match kind {
            DeviceKind::Instrument => &["Polysynth", "FM Synth", "Kick Synth", "Drum Synth", "String Synth", "Wind Synth", "Organ", "Sampler", "Drum Machine", "Acid Synth", "Instrument Script", "Instrument Layer"],
            DeviceKind::NoteFx => &["Arpeggiator", "Chord", "Humanize", "Key Filter", "Note Echo", "Quantize", "Script", "Strum", "Transpose", "Velocity"],
            DeviceKind::AudioFx => &["Utility", "EQ", "Dynamic EQ", "Compressor", "Multiband", "Limiter", "De-esser", "Gate", "Transient Shaper", "Scope", "Band Split", "Audio Layer", "Ducker", "Distortion", "Saturator", "Amp", "Auto Filter", "Chorus", "Rotary", "Phaser", "Frequency Shifter", "Delay", "Reverb", "Freeze", "Time", "Beat Repeat", "Shaper", "Pitch Correct", "Harmonizer", "Pitch Shifter", "Vocoder", "Audio Script"],
            DeviceKind::VideoFx => &["Transform", "Color", "Blur", "Glow", "Chroma Key", "Mask", "Displace", "Visualizer"],
        }
    }

    /// Adds a modulator, and gives its index.
    pub fn add_modulator(&mut self, modulator: super::Modulator) -> usize {
        let id = super::ids::past(self.modulators.iter().map(|m| m.id));
        self.modulators.push(super::Modulator { id, ..modulator });
        self.modulators.len() - 1
    }

    /// The sound its Audio modulator `m` follows, None being its own track's: with none picked, on a
    /// Visualizer the one that draws, so what it draws moves with it.
    pub fn followed(&self, m: &super::Modulator) -> Option<AudioSource> {
        m.follow.from.or(self.sidechain.filter(|_| self.draws_sound()))
    }

    /// What is picked on it to listen to: its sidechain, and what each of its Audio modulators follows.
    pub fn listens_to(&self) -> impl Iterator<Item = AudioSource> {
        self.sidechain.into_iter().chain(self.modulators.iter().filter_map(|m| m.follow.from))
    }

    pub fn listens_to_mut(&mut self) -> impl Iterator<Item = &mut Option<AudioSource>> {
        std::iter::once(&mut self.sidechain).chain(self.modulators.iter_mut().map(|m| &mut m.follow.from))
    }

    pub fn create(name: &str, id: Uid) -> Option<Self> {
        let (kind, params) = match name {
            "Polysynth" => (DeviceKind::Instrument, polysynth_params()),
            "FM Synth" => (DeviceKind::Instrument, fm::params()),
            "Kick Synth" => (DeviceKind::Instrument, kick_params()),
            "Drum Synth" => (DeviceKind::Instrument, drum_params()),
            "Acid Synth" => (DeviceKind::Instrument, acid_params()),
            "String Synth" => (DeviceKind::Instrument, string_params()),
            "Wind Synth" => (DeviceKind::Instrument, wind_params()),
            "Organ" => (DeviceKind::Instrument, super::organ::params()),
            "Drum Machine" => (DeviceKind::Instrument, super::drum_machine::params()),
            "Sampler" => (DeviceKind::Instrument, super::sampler::params()),
            "Distortion" => (
                DeviceKind::AudioFx,
                vec![
                    Param::choice("Mode", &distortion::MODES, 0),
                    Param::new("Drive", 0.0, 48.0, 12.0, "dB"),
                    Param::new("Bias", -100.0, 100.0, 0.0, "%"),
                    Param::with_curve("Tone", 500.0, 20000.0, 12000.0, "Hz", Curve::Log),
                    Param::with_curve("Low Cut", 20.0, 1000.0, 20.0, "Hz", Curve::Log),
                    Param::new("Mix", 0.0, 100.0, 100.0, "%"),
                    Param::new("Output", -24.0, 6.0, 0.0, "dB"),
                    Param::with_curve("Clean Lows", 20.0, 500.0, 20.0, "Hz", Curve::Log),
                ],
            ),
            "Saturator" => (DeviceKind::AudioFx, saturator_params()),
            "Amp" => (DeviceKind::AudioFx, super::amp::params()),
            "Auto Filter" => (DeviceKind::AudioFx, super::auto_filter::params()),
            "Chorus" => (
                DeviceKind::AudioFx,
                vec![
                    Param::choice("Voices", &chorus::COUNTS, 1),
                    Param::choice("Shape", &chorus::SHAPES, 0),
                    Param::with_curve("Rate", 0.05, 8.0, 0.6, "Hz", Curve::Log),
                    Param::with_curve("Depth", 0.0, 12.0, 2.5, "ms", Curve::Square),
                    Param::with_curve("Delay", 1.0, 40.0, 9.0, "ms", Curve::Log),
                    Param::new("Feedback", 0.0, 90.0, 0.0, "%"),
                    Param::new("Spread", 0.0, 100.0, 100.0, "%"),
                    Param::with_curve("Low Cut", 20.0, 1000.0, 150.0, "Hz", Curve::Log),
                    Param::with_curve("High Cut", 1000.0, 20000.0, 12000.0, "Hz", Curve::Log),
                    Param::new("Mix", 0.0, 100.0, 50.0, "%"),
                    Param::choice("Sync", &["Off", "On"], 0),
                    Param::choice("Division", &note_value_names(), 5),
                    Param::choice("Feel", &feel_names(), 0),
                ],
            ),
            "Rotary" => (DeviceKind::AudioFx, super::rotary::params()),
            "Phaser" => (DeviceKind::AudioFx, super::phaser::params()),
            "Frequency Shifter" => (DeviceKind::AudioFx, super::frequency_shifter::params()),
            "Harmonizer" => (DeviceKind::AudioFx, super::harmonizer::params()),
            "Freeze" => (DeviceKind::AudioFx, super::freeze::params()),
            "Arpeggiator" => (DeviceKind::NoteFx, arp::params()),
            "Note Echo" => (DeviceKind::NoteFx, super::note_echo::params()),
            "Chord" => (DeviceKind::NoteFx, super::chord::params()),
            "Humanize" => (DeviceKind::NoteFx, super::humanize::params()),
            "Script" => (DeviceKind::NoteFx, Vec::new()),
            "Audio Script" => (DeviceKind::AudioFx, Vec::new()),
            "Instrument Script" => (DeviceKind::Instrument, Vec::new()),
            "Quantize" => (
                DeviceKind::NoteFx,
                vec![
                    Param::choice("Grid", &note_value_names(), 4),
                    Param::new("Amount", 0.0, 100.0, 100.0, "%"),
                    Param::new("Length", 0.0, 100.0, 0.0, "%"),
                    Param::choice("Feel", &feel_names(), 0),
                    Param::new("Forgiveness", 0.0, 50.0, 10.0, "%"),
                ],
            ),
            "Key Filter" => (
                DeviceKind::NoteFx,
                vec![Param::choice("Mode", &["Nearest", "Up", "Down", "Remove"], 0)],
            ),
            "Strum" => (DeviceKind::NoteFx, super::strum::params()),
            "Transpose" => (
                DeviceKind::NoteFx,
                vec![Param::new("Semitones", -24.0, 24.0, 0.0, "st")],
            ),
            "Velocity" => (DeviceKind::NoteFx, super::velocity::params()),
            "EQ" => (DeviceKind::AudioFx, eq_params()),
            "Dynamic EQ" => (DeviceKind::AudioFx, dynamic_eq_params()),
            "Compressor" => (
                DeviceKind::AudioFx,
                vec![
                    Param::new("Threshold", -60.0, 0.0, -12.0, "dB"),
                    Param::new("Ratio", 1.0, 20.0, 4.0, ":1"),
                    Param::with_curve("Attack", 0.1, 100.0, 10.0, "ms", Curve::Log),
                    Param::with_curve("Release", 10.0, 1000.0, 100.0, "ms", Curve::Log),
                    Param::new("Makeup", 0.0, 24.0, 0.0, "dB"),
                    Param::choice("Makeup Mode", &makeup::MODES, makeup::MANUAL),
                    Param::choice("Lookahead", &lookahead::CHOICES, 0),
                    Param::new("Knee", 0.0, 24.0, 0.0, "dB"),
                    Param::choice("Detect", &compressor::DETECTS, 0),
                    Param::with_curve("Key Cut", 20.0, 1000.0, 20.0, "Hz", Curve::Log),
                    Param::new("Mix", 0.0, 100.0, 100.0, "%"),
                    Param::new("Link", 0.0, 100.0, 100.0, "%"),
                    Param::choice("Auto Release", &["Off", "On"], 0),
                ],
            ),
            "Ducker" => (
                DeviceKind::AudioFx,
                vec![
                    Param::choice("Mode", &duck::MODES, duck::ENVELOPE),
                    Param::new("Amount", 0.0, 100.0, 80.0, "%"),
                    Param::with_curve("Length", 20.0, 2000.0, 220.0, "ms", Curve::Square),
                    Param::choice("Sync", &["Off", "On"], 0),
                    Param::choice("Division", &note_value_names(), 2),
                    Param::choice("Feel", &feel_names(), 0),
                    Param::new("Threshold", -60.0, 0.0, -30.0, "dB"),
                    Param::with_curve("Key Low Cut", 20.0, 2000.0, 20.0, "Hz", Curve::Log),
                    Param::with_curve("Key High Cut", 200.0, 20000.0, 20000.0, "Hz", Curve::Log),
                    Param::with_curve("Duck Below", 50.0, 20000.0, 20000.0, "Hz", Curve::Log),
                    Param::choice("Lookahead", &lookahead::CHOICES, 0),
                ],
            ),
            "Multiband" => (DeviceKind::AudioFx, multiband_params()),
            "Scope" => (DeviceKind::AudioFx, Vec::new()),
            "De-esser" => (
                DeviceKind::AudioFx,
                vec![
                    Param::with_curve("Low Edge", 1000.0, 12000.0, 4000.0, "Hz", Curve::Log),
                    Param::with_curve("High Edge", 2000.0, 20000.0, 14000.0, "Hz", Curve::Log),
                    Param::choice("Detect", &de_esser::DETECTS, 0),
                    Param::new("Sensitivity", 0.0, 100.0, 50.0, "%"),
                    Param::new("Threshold", -60.0, 0.0, -30.0, "dB"),
                    Param::new("Amount", 0.0, 24.0, 8.0, "dB"),
                    Param::choice("Mode", &de_esser::MODES, 0),
                    Param::with_curve("Attack", 0.1, 50.0, 1.0, "ms", Curve::Log),
                    Param::with_curve("Release", 5.0, 500.0, 25.0, "ms", Curve::Log),
                    Param::choice("Lookahead", &lookahead::CHOICES, 2),
                    Param::new("Link", 0.0, 100.0, 100.0, "%"),
                    Param::choice("Listen", &de_esser::LISTENS, 0),
                ],
            ),
            "Utility" => (DeviceKind::AudioFx, utility::params()),
            "Transient Shaper" => (
                DeviceKind::AudioFx,
                vec![
                    Param::new("Attack", -24.0, 24.0, 0.0, "dB"),
                    Param::new("Sustain", -24.0, 24.0, 0.0, "dB"),
                    Param::new("Output", -24.0, 24.0, 0.0, "dB"),
                    Param::new("Mix", 0.0, 100.0, 100.0, "%"),
                ],
            ),
            "Limiter" => (
                DeviceKind::AudioFx,
                vec![
                    Param::new("Gain", 0.0, 24.0, 0.0, "dB"),
                    Param::new("Ceiling", -24.0, 0.0, -0.3, "dB"),
                    Param::with_curve("Release", 1.0, 1000.0, 100.0, "ms", Curve::Log),
                    Param::choice("Lookahead", &lookahead::CHOICES, 1),
                    Param::new("Link", 0.0, 100.0, 100.0, "%"),
                ],
            ),
            "Gate" => (
                DeviceKind::AudioFx,
                vec![
                    Param::new("Threshold", -80.0, 0.0, -40.0, "dB"),
                    Param::new("Hysteresis", 0.0, 24.0, 6.0, "dB"),
                    Param::with_curve("Ratio", 1.0, 100.0, 10.0, ":1", Curve::Log),
                    Param::new("Range", 0.0, gate::SHUT, 40.0, "dB"),
                    Param::new("Knee", 0.0, 24.0, 6.0, "dB"),
                    Param::with_curve("Attack", 0.05, 100.0, 0.2, "ms", Curve::Log),
                    Param::with_curve("Hold", 0.0, 1000.0, 50.0, "ms", Curve::Square),
                    Param::with_curve("Release", 5.0, 2000.0, 150.0, "ms", Curve::Log),
                    Param::with_curve("Key Low Cut", 20.0, 2000.0, 20.0, "Hz", Curve::Log),
                    Param::with_curve("Key High Cut", 50.0, 20000.0, 20000.0, "Hz", Curve::Log),
                    Param::choice("Lookahead", &lookahead::CHOICES, 0),
                    Param::choice("Listen", &["Off", "On"], 0),
                ],
            ),
            "Audio Layer" => (DeviceKind::AudioFx, layer::params()),
            "Instrument Layer" => (DeviceKind::Instrument, layer::params()),
            "Band Split" => (DeviceKind::AudioFx, split::params()),
            "Delay" => (DeviceKind::AudioFx, {
                let mut params = vec![
                    Param::with_curve("Time", 1.0, 2000.0, 375.0, "ms", Curve::Log),
                    Param::new("Feedback", 0.0, 100.0, 35.0, "%"),
                    Param::new("Mix", 0.0, 100.0, 25.0, "%"),
                    Param::choice("Sync", &["Off", "On"], 1),
                    Param::choice("Division", &note_value_names(), 3),
                    Param::choice("Feel", &feel_names(), 0),
                    Param::choice("Mode", &delay::MODES, 0),
                    Param::new("Width", 0.0, 100.0, 100.0, "%"),
                    Param::with_curve("Low Cut", 20.0, 2000.0, 20.0, "Hz", Curve::Log),
                    Param::with_curve("High Cut", 1000.0, 20000.0, 20000.0, "Hz", Curve::Log),
                    Param::with_curve("Mod Depth", 0.0, 10.0, 0.0, "ms", Curve::Square),
                    Param::with_curve("Mod Rate", 0.05, 8.0, 0.5, "Hz", Curve::Log),
                    Param::new("Duck", 0.0, 100.0, 0.0, "%"),
                    Param::new("Offset", -50.0, 50.0, 0.0, "%"),
                    Param::new("Saturation", 0.0, 100.0, 0.0, "%"),
                ];
                params.extend((1..=delay::ECHOES).map(|k| Param::new(&format!("Echo {k}"), -100.0, 100.0, 0.0, "%")));
                params
            }),
            "Time" => (
                DeviceKind::AudioFx,
                vec![
                    Param::with_curve("Smooth", 0.0, 50.0, 6.0, "ms", Curve::Square),
                    Param::new("Mix", 0.0, 100.0, 100.0, "%"),
                ],
            ),
            "Pitch Shifter" => (DeviceKind::AudioFx, pitch_shifter_params()),
            "Shaper" => (DeviceKind::AudioFx, super::shaper::params()),
            "Beat Repeat" => (DeviceKind::AudioFx, super::beat_repeat::params()),
            "Pitch Correct" => (
                DeviceKind::AudioFx,
                vec![
                    Param::choice("Scale", &super::scale::choices(), 0),
                    Param::choice("Root", &super::NOTE_NAMES, 0),
                    Param::with_curve("Speed", 0.0, 500.0, 60.0, "ms", Curve::Square),
                    Param::with_curve("Humanize", 0.0, 1000.0, 300.0, "ms", Curve::Square),
                    Param::new("Tolerance", 1.0, 50.0, 15.0, "ct"),
                    Param::new("Amount", 0.0, 100.0, 100.0, "%"),
                    Param::new("Mix", 0.0, 100.0, 100.0, "%"),
                ],
            ),
            "Vocoder" => (DeviceKind::AudioFx, vocoder_params()),
            "Reverb" => (
                DeviceKind::AudioFx,
                vec![
                    Param::new("Size", 0.0, 100.0, 50.0, "%"),
                    Param::with_curve("Decay", 0.1, 20.0, 2.5, "s", Curve::Log),
                    Param::new("Damping", 0.0, 100.0, 40.0, "%"),
                    Param::new("Mix", 0.0, 100.0, 20.0, "%"),
                    Param::choice("Mode", &reverb::MODES, reverb::HALL),
                    Param::with_curve("Pre-delay", 0.0, 250.0, 0.0, "ms", Curve::Square),
                    Param::with_curve("Low Cut", 20.0, 2000.0, 60.0, "Hz", Curve::Log),
                    Param::with_curve("High Cut", 1000.0, 20000.0, 12000.0, "Hz", Curve::Log),
                    Param::new("Width", 0.0, 100.0, 100.0, "%"),
                    Param::new("Modulation", 0.0, 100.0, 30.0, "%"),
                    Param::new("Early", 0.0, 100.0, 30.0, "%"),
                    Param::new("Length", 1.0, 100.0, 100.0, "%"),
                    Param::new("Diffusion", 0.0, 100.0, 60.0, "%"),
                    Param::choice("Freeze", &["Off", "On"], 0),
                ],
            ),
            "Transform" => (
                DeviceKind::VideoFx,
                vec![
                    Param::new("X", -100.0, 100.0, 0.0, "%"),
                    Param::new("Y", -100.0, 100.0, 0.0, "%"),
                    Param::new("Scale", 0.0, 400.0, 100.0, "%"),
                    Param::new("Rotation", -180.0, 180.0, 0.0, "°"),
                    Param::new("Opacity", 0.0, 100.0, 100.0, "%"),
                    // Appended so saved projects and automation keep their parameter indices.
                    Param::new("Z", -500.0, 100.0, 0.0, "%"),
                    Param::new("Rotation X", -180.0, 180.0, 0.0, "°"),
                    Param::new("Rotation Y", -180.0, 180.0, 0.0, "°"),
                ],
            ),
            "Color" => (
                DeviceKind::VideoFx,
                vec![
                    Param::new("Brightness", -100.0, 100.0, 0.0, "%"),
                    Param::new("Contrast", -100.0, 100.0, 0.0, "%"),
                    Param::new("Saturation", 0.0, 200.0, 100.0, "%"),
                    Param::new("Hue", -180.0, 180.0, 0.0, "°"),
                ],
            ),
            "Blur" => (
                DeviceKind::VideoFx,
                vec![Param::new("Radius", 0.0, 100.0, 0.0, "px")],
            ),
            "Glow" => (DeviceKind::VideoFx, glow_params()),
            "Chroma Key" => (DeviceKind::VideoFx, key_params()),
            "Visualizer" => (DeviceKind::VideoFx, super::visualizer::params()),
            "Mask" => (DeviceKind::VideoFx, mask::params()),
            "Displace" => (DeviceKind::VideoFx, super::displace::params()),
            _ => return None,
        };
        Some(Self {
            id,
            name: name.into(),
            kind,
            enabled: true,
            samples: match name {
                "Polysynth" => vec![None; poly::OSC_COUNT],
                "Kick Synth" | "Drum Synth" => vec![None; 1],
                "Drum Machine" => vec![None; super::drum_machine::PADS],
                "Reverb" | "String Synth" | "Amp" => vec![None; 1],
                _ => Vec::new(),
            },
            sidechain: None,
            inputs: match name {
                "Mask" => VideoInput::of_track("Matte", "Mask from", true),
                "Displace" => VideoInput::of_track("Map", "Moved by", false),
                _ => Vec::new(),
            },
            extras: Vec::new(),
            // What each note's pressure and timbre do, as an MPE controller is played.
            modulators: {
                let expression = |source, targets: &[(usize, f32)]| super::Modulator::expression(source, targets.iter().map(|&(param, amount)| super::Modulation { target: ParamTarget::Device { device: id, param }, amount }).collect());
                use super::ModSource::{Pressure, Timbre};
                match name {
                    "Polysynth" => vec![expression(Pressure, &[(poly::CUTOFF, 0.2)]), expression(Timbre, &[(poly::CUTOFF, 0.2)])],
                    // An electric piano: pressing makes it tremble, sliding brightens it.
                    "FM Synth" => vec![expression(Pressure, &[(fm::LFO_PITCH, 0.15), (fm::BRIGHTNESS, 0.1)]), expression(Timbre, &[(fm::BRIGHTNESS, 0.25)])],
                    // A plucked string: pressing brightens it, sliding moves where it is plucked.
                    "String Synth" => vec![expression(Pressure, &[(strings::DAMPING, -0.3)]), expression(Timbre, &[(strings::POSITION, 0.3)])],
                    // A clarinet: pressing blows harder with vibrato, sliding brightens it.
                    "Wind Synth" => vec![expression(Pressure, &[(winds::BREATH, 0.25), (winds::VIBRATO, 0.3)]), expression(Timbre, &[(winds::TONE, 0.3)])],
                    // Pressing swells it; sliding opens its filter, once that is on.
                    "Sampler" => vec![expression(Pressure, &[(super::sampler::VOLUME, 0.12)]), expression(Timbre, &[(super::sampler::CUTOFF, 0.2)])],
                    _ => Vec::new(),
                }
            },
            cycle: match name {
                "Time" => Some(Cycle::straight(4.0)),
                "Ducker" => Some(duck::curve(duck::SETTLES)),
                // The additive oscillators' drawn table: each partial as loud as a saw's.
                "Polysynth" => Some(Cycle { length: poly::PARTIALS as f64, points: (1..=poly::PARTIALS).map(|k| super::AutomationPoint::new(k as f64 - 0.5, 1.0 / k as f32)).collect() }),
                _ => None,
            },
            shapes: if name == "Shaper" { super::shaper::starters() } else { Vec::new() },
            tuning: None,
            pattern: match name {
                "Acid Synth" => Some(super::Pattern::starter()),
                "Arpeggiator" => Some(super::Pattern::even()),
                _ => None,
            },
            kit: (name == "Drum Machine").then(super::drum_machine::Kit::starter),
            sampler: (name == "Sampler").then(super::sampler::Sampler::default),
            script: crate::script::Language::of(name).map(super::Script::new),
            branch: None,
            stands_in_for: None,
            spare: Spare::default(),
            preset: None,
            folded: false,
            modulators_folded: false,
            params,
            plugin: None,
        })
    }
}

/// Moving nothing, all of it heard: as the sound comes until the Semitones are turned.
fn pitch_shifter_params() -> Vec<Param> {
    use pitch_shifter as p;
    vec![
        Param::choice("Mode", &p::MODES, p::TONAL),
        Param::new("Semitones", -p::FURTHEST, p::FURTHEST, 0.0, "st"),
        Param::new("Cents", -100.0, 100.0, 0.0, "ct"),
        Param::new("Formants", -12.0, 12.0, 0.0, "st"),
        Param::new("Keep Formants", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Grain", 10.0, 100.0, 40.0, "ms", Curve::Log),
        Param::new("Detune", 0.0, 100.0, 0.0, "ct"),
        Param::with_curve("Delay", 0.0, 2000.0, 0.0, "ms", Curve::Square),
        Param::choice("Delay Sync", &["Off", "On"], 0),
        Param::choice("Delay Division", &note_value_names(), 3),
        Param::choice("Delay Feel", &feel_names(), 0),
        Param::new("Feedback", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Low Cut", 20.0, 2000.0, 20.0, "Hz", Curve::Log),
        Param::with_curve("High Cut", 1000.0, 20000.0, 20000.0, "Hz", Curve::Log),
        Param::new("Mix", 0.0, 100.0, 100.0, "%"),
    ]
}

/// A 303-style bass line: one saw or square through a resonant filter, played by its own step
/// sequencer or by notes.
fn acid_params() -> Vec<Param> {
    vec![
        Param::choice("Wave", &acid::WAVES, 0),
        Param::new("Tune", -12.0, 12.0, 0.0, "st"),
        Param::with_curve("Cutoff", 40.0, 6000.0, 420.0, "Hz", Curve::Log),
        Param::new("Resonance", 0.0, 100.0, 70.0, "%"),
        Param::new("Env Mod", 0.0, 100.0, 55.0, "%"),
        Param::with_curve("Decay", 150.0, 2500.0, 500.0, "ms", Curve::Square),
        Param::new("Accent", 0.0, 100.0, 60.0, "%"),
        Param::with_curve("Slide", 10.0, 300.0, 60.0, "ms", Curve::Square),
        Param::new("Drive", 0.0, 100.0, 15.0, "%"),
        Param::new("Volume", -24.0, 6.0, -3.0, "dB"),
        Param::choice("Sequencer", &acid::SEQUENCERS, 1),
        Param::choice("Rate", &note_value_names(), 4),
        Param::choice("Feel", &feel_names(), 0),
        Param::new("Gate", 10.0, 100.0, 55.0, "%"),
        Param::choice("Snap", &["Off", "On"], 0),
    ]
}

/// One drum, a snare to start: a tuned tone, filtered noise, metal, a physical model and a click.
fn drum_params() -> Vec<Param> {
    vec![
        Param::new("Tune", -24.0, 24.0, 0.0, "st"),
        Param::new("Key Track", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Length", 10.0, 400.0, 100.0, "%", Curve::Log),
        Param::new("Tone Level", 0.0, 100.0, 65.0, "%"),
        Param::with_curve("Pitch", 30.0, 1500.0, 185.0, "Hz", Curve::Log),
        Param::choice("Wave", &drum::WAVES, 0),
        Param::with_curve("Overtone", 1.0, 4.0, 1.65, "×", Curve::Log),
        Param::new("Overtone Level", 0.0, 100.0, 35.0, "%"),
        Param::new("Sweep", 0.0, 36.0, 5.0, "st"),
        Param::with_curve("Sweep Time", 1.0, 300.0, 25.0, "ms", Curve::Square),
        Param::with_curve("Tone Decay", 5.0, 3000.0, 140.0, "ms", Curve::Square),
        Param::new("Noise Level", 0.0, 100.0, 70.0, "%"),
        Param::choice("Noise Type", &drum::NOISES, 0),
        Param::choice("Noise Filter", &drum::FILTERS, 2),
        Param::with_curve("Noise Cutoff", 100.0, 18000.0, 1800.0, "Hz", Curve::Log),
        Param::new("Noise Reso", 0.0, 100.0, 10.0, "%"),
        Param::with_curve("Noise Decay", 5.0, 3000.0, 200.0, "ms", Curve::Square),
        Param::with_curve("Bursts", 1.0, 5.0, 1.0, "", Curve::Steps),
        Param::new("Burst Gap", 2.0, 40.0, 10.0, "ms"),
        Param::new("Metal Level", 0.0, 100.0, 0.0, "%"),
        Param::choice("Metal Type", &drum::METALS, 0),
        Param::with_curve("Metal Pitch", 100.0, 1500.0, 320.0, "Hz", Curve::Log),
        Param::with_curve("Metal Tone", 500.0, 16000.0, 7500.0, "Hz", Curve::Log),
        Param::with_curve("Metal Decay", 5.0, 5000.0, 300.0, "ms", Curve::Square),
        Param::new("Model Level", 0.0, 100.0, 0.0, "%"),
        Param::choice("Model Type", &drum::MODELS, 0),
        Param::with_curve("Model Pitch", 30.0, 2000.0, 180.0, "Hz", Curve::Log),
        Param::with_curve("Model Decay", 10.0, 10000.0, 600.0, "ms", Curve::Square),
        Param::new("Model Damping", 0.0, 100.0, 40.0, "%"),
        Param::new("Model Position", 0.0, 100.0, 30.0, "%"),
        Param::new("Model Hardness", 0.0, 100.0, 60.0, "%"),
        Param::new("Model Tension", 0.0, 100.0, 0.0, "%"),
        Param::new("Model Snares", 0.0, 100.0, 0.0, "%"),
        Param::new("Click Level", 0.0, 100.0, 35.0, "%"),
        Param::with_curve("Click Tone", 500.0, 16000.0, 6000.0, "Hz", Curve::Log),
        Param::new("Drive", 0.0, 100.0, 20.0, "%"),
        Param::choice("Choke", &["Off", "On"], 0),
        Param::choice("Gate", &["Off", "On"], 0),
        Param::with_curve("Release", 5.0, 1000.0, 40.0, "ms", Curve::Square),
        Param::new("Velocity", 0.0, 100.0, 70.0, "%"),
        Param::new("Output", -24.0, 6.0, 0.0, "dB"),
        Param::new("Width", 0.0, 100.0, 30.0, "%"),
        Param::new("Vel Sweep", 0.0, 100.0, 0.0, "%"),
        Param::new("Vel Noise", 0.0, 100.0, 0.0, "%"),
        Param::new("Vel Cutoff", 0.0, 100.0, 0.0, "%"),
        Param::new("Vel Drive", 0.0, 100.0, 0.0, "%"),
        Param::new("Variation", 0.0, 100.0, 0.0, "%"),
        Param::new("Sample Level", 0.0, 100.0, 0.0, "%"),
        Param::new("Sample Pitch", -24.0, 24.0, 0.0, "st"),
        Param::new("Sample Start", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Sample Decay", 5.0, 3000.0, 300.0, "ms", Curve::Square),
        Param::new("Cutoff Env", -100.0, 100.0, 0.0, "%"),
        Param::with_curve("Env Time", 1.0, 500.0, 60.0, "ms", Curve::Square),
        Param::choice("Poles", &drum::POLES, 0),
        Param::with_curve("Attack", 0.3, 50.0, 0.3, "ms", Curve::Square),
        Param::new("FM", 0.0, 100.0, 0.0, "%"),
        Param::new("Bend", -36.0, 36.0, 0.0, "st"),
        Param::with_curve("Bend Time", 5.0, 1000.0, 150.0, "ms", Curve::Square),
        Param::new("Flam", 0.0, 100.0, 0.0, "%"),
        Param::new("Flam Time", 5.0, 60.0, 25.0, "ms"),
        Param::new("Metal Sweep", 0.0, 36.0, 0.0, "st"),
        Param::with_curve("Metal Sweep Time", 1.0, 300.0, 30.0, "ms", Curve::Square),
        Param::new("Wash", 0.0, 100.0, 0.0, "%"),
        Param::choice("Drive Type", &drum::DRIVES, 0),
        Param::new("Tone", -100.0, 100.0, 0.0, "%"),
    ]
}

/// A plucked string through a guitar's body, to start.
fn string_params() -> Vec<Param> {
    vec![
        Param::choice("Exciter", &strings::EXCITERS, strings::PLUCK),
        Param::new("Position", 2.0, 50.0, 13.0, "%"),
        Param::new("Hardness", 0.0, 100.0, 60.0, "%"),
        Param::new("Pressure", 0.0, 100.0, 50.0, "%"),
        Param::with_curve("Bow Attack", 5.0, 1000.0, 120.0, "ms", Curve::Square),
        Param::with_curve("Decay", 0.1, 30.0, 4.0, "s", Curve::Square),
        Param::new("Damping", 0.0, 100.0, 40.0, "%"),
        Param::with_curve("Release", 10.0, 3000.0, 200.0, "ms", Curve::Square),
        Param::choice("Body", &strings::BODIES, 1),
        Param::new("Body Amount", 0.0, 100.0, 75.0, "%"),
        Param::new("Mic Position", 2.0, 50.0, 30.0, "%"),
        Param::new("Mic Width", 0.0, 100.0, 50.0, "%"),
        Param::new("Mic Mix", 0.0, 100.0, 30.0, "%"),
        Param::new("Tune", -24.0, 24.0, 0.0, "st"),
        Param::new("Velocity", 0.0, 100.0, 70.0, "%"),
        Param::new("Volume", -24.0, 6.0, 0.0, "dB"),
        Param::new("Stiffness", 0.0, 100.0, 0.0, "%"),
        Param::new("Strings", 1.0, 3.0, 1.0, ""),
        Param::new("Detune", 0.0, 100.0, 20.0, "%"),
        Param::new("Sympathy", 0.0, 100.0, 0.0, "%"),
        Param::new("Vibrato", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Vibrato Rate", 1.0, 10.0, 5.5, "Hz", Curve::Log),
        Param::choice("Voices", &strings::VOICE_MODES, strings::POLY),
        Param::with_curve("Glide", 0.0, 500.0, 40.0, "ms", Curve::Square),
        Param::new("Tension", 0.0, 100.0, 0.0, "%"),
        Param::new("Noise", 0.0, 100.0, 15.0, "%"),
        Param::choice("Touch", &strings::TOUCHES, 0),
        Param::new("Finger", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Strum", 0.0, 100.0, 0.0, "ms", Curve::Square),
    ]
}

/// A clarinet, to start.
fn wind_params() -> Vec<Param> {
    vec![
        Param::choice("Instrument", &winds::INSTRUMENTS, winds::CLARINET),
        Param::new("Breath", 0.0, 100.0, 70.0, "%"),
        Param::new("Embouchure", 0.0, 100.0, 50.0, "%"),
        Param::new("Tone", 0.0, 100.0, 50.0, "%"),
        Param::new("Noise", 0.0, 100.0, 15.0, "%"),
        Param::with_curve("Attack", 1.0, 1000.0, 40.0, "ms", Curve::Square),
        Param::with_curve("Release", 10.0, 2000.0, 120.0, "ms", Curve::Square),
        Param::new("Vibrato", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Vibrato Rate", 1.0, 10.0, 5.0, "Hz", Curve::Log),
        Param::new("Tune", -24.0, 24.0, 0.0, "st"),
        Param::new("Velocity", 0.0, 100.0, 70.0, "%"),
        Param::new("Volume", -24.0, 6.0, 0.0, "dB"),
        Param::choice("Register", &winds::REGISTERS, winds::AUTO),
        Param::new("Tongue", 0.0, 100.0, 30.0, "%"),
        Param::new("Flutter", 0.0, 100.0, 0.0, "%"),
        Param::new("Growl", 0.0, 100.0, 0.0, "%"),
        Param::choice("Mute", &winds::MUTES, winds::OPEN),
        Param::choice("Voices", &winds::VOICE_MODES, winds::POLY),
        Param::with_curve("Glide", 0.0, 500.0, 30.0, "ms", Curve::Square),
    ]
}

fn kick_params() -> Vec<Param> {
    vec![
        Param::choice("Click Type", &kick::CLICKS, 1),
        Param::new("Click Level", 0.0, 100.0, 45.0, "%"),
        Param::with_curve("Click Decay", 1.0, 200.0, 12.0, "ms", Curve::Square),
        Param::with_curve("Click Tone", 200.0, 16000.0, 4000.0, "Hz", Curve::Log),
        Param::new("Sub Level", 0.0, 100.0, 90.0, "%"),
        Param::with_curve("Pitch", 25.0, 150.0, 48.0, "Hz", Curve::Log),
        Param::choice("Key Track", &["Off", "On"], 0),
        Param::new("Sweep", 0.0, 48.0, 30.0, "st"),
        Param::with_curve("Sweep Time", 2.0, 400.0, 45.0, "ms", Curve::Square),
        Param::new("Sweep Curve", -100.0, 100.0, 40.0, "%"),
        Param::new("Shape", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Attack", 0.0, 50.0, 0.5, "ms", Curve::Square),
        Param::with_curve("Hold", 0.0, 500.0, 40.0, "ms", Curve::Square),
        Param::with_curve("Decay", 10.0, 3000.0, 380.0, "ms", Curve::Square),
        Param::new("Curve", -100.0, 100.0, 30.0, "%"),
        Param::choice("Drive Mode", &kick::DRIVES, 0),
        Param::new("Drive", 0.0, 100.0, 20.0, "%"),
        Param::new("Crush", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Tone", 200.0, 20000.0, 20000.0, "Hz", Curve::Log),
        Param::new("Velocity", 0.0, 100.0, 60.0, "%"),
        Param::new("Output", -24.0, 6.0, 0.0, "dB"),
        Param::new("Bend", -36.0, 36.0, 0.0, "st"),
        Param::with_curve("Bend Time", 5.0, 1000.0, 150.0, "ms", Curve::Square),
        Param::new("Knock Level", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Knock Ratio", 1.0, 8.0, 2.5, "×", Curve::Log),
        Param::with_curve("Knock Decay", 2.0, 300.0, 30.0, "ms", Curve::Square),
        Param::new("Knock FM", 0.0, 100.0, 0.0, "%"),
        Param::new("Vel Sweep", 0.0, 100.0, 0.0, "%"),
        Param::new("Vel Click", 0.0, 100.0, 0.0, "%"),
        Param::new("Vel Drive", 0.0, 100.0, 0.0, "%"),
        Param::new("Vel Decay", 0.0, 100.0, 0.0, "%"),
        Param::new("Variation", 0.0, 100.0, 0.0, "%"),
        Param::choice("Gate", &["Off", "On"], 0),
        Param::with_curve("Release", 5.0, 1000.0, 60.0, "ms", Curve::Square),
        Param::with_curve("Glide", 0.0, 500.0, 0.0, "ms", Curve::Square),
        Param::new("Rumble Level", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Rumble Decay", 50.0, 2000.0, 800.0, "ms", Curve::Square),
        Param::with_curve("Rumble Tone", 60.0, 2000.0, 250.0, "Hz", Curve::Log),
        Param::new("Punch", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Low Cut", 10.0, 120.0, 10.0, "Hz", Curve::Log),
        Param::new("Width", 0.0, 100.0, 0.0, "%"),
    ]
}

/// Three bands on to start, a low shelf, a bell and a high shelf, and five more off.
fn eq_params() -> Vec<Param> {
    let mut params = Vec::new();
    let starts = [(true, eq::LOW_SHELF, 150.0), (true, eq::BELL, 1000.0), (true, eq::HIGH_SHELF, 6000.0), (false, eq::BELL, 80.0), (false, eq::BELL, 300.0), (false, eq::BELL, 2500.0), (false, eq::BELL, 4000.0), (false, eq::BELL, 12000.0)];
    for (i, (on, kind, freq)) in starts.into_iter().enumerate() {
        params.extend(eq_band_params(i, on, &eq::TYPES, kind, freq));
    }
    params.push(Param::new("Output", -24.0, 24.0, 0.0, "dB"));
    params
}

/// The parameters of band `i` of an EQ, of one of `types`, flat to start.
fn eq_band_params(i: usize, on: bool, types: &[&str], kind: usize, freq: f32) -> [Param; eq::BAND_PARAMS] {
    let n = |s: &str| format!("Band {} {s}", i + 1);
    [
        Param::choice(&n("On"), &["Off", "On"], on as usize),
        Param::choice(&n("Type"), types, kind),
        Param::with_curve(&n("Freq"), 20.0, 20000.0, freq, "Hz", Curve::Log),
        Param::new(&n("Gain"), -24.0, 24.0, 0.0, "dB"),
        Param::with_curve(&n("Q"), 0.1, 18.0, 0.7, "", Curve::Log),
        Param::choice(&n("Slope"), &eq::SLOPES, eq::SLOPE_12),
        Param::choice(&n("Place"), &eq::PLACES, 0),
    ]
}

/// Four bands on to start, across the sound, each giving way a little where its part gets loud, and
/// two bells more off. The higher, the lower its threshold and the quicker it is, as sounds have less
/// up there and what is there is shorter: each is about what its part of a finished mix gets to a
/// quarter of the time.
fn dynamic_eq_params() -> Vec<Param> {
    let mut params = Vec::new();
    let starts = [
        (true, eq::LOW_SHELF, 120.0, -14.0, 20.0, 200.0),
        (true, eq::BELL, 350.0, -22.0, 15.0, 150.0),
        (true, eq::BELL, 3000.0, -26.0, 5.0, 100.0),
        (true, eq::HIGH_SHELF, 8000.0, -28.0, 3.0, 80.0),
        (false, eq::BELL, 1000.0, -24.0, 10.0, 120.0),
        (false, eq::BELL, 5000.0, -26.0, 5.0, 100.0),
    ];
    for (i, (on, kind, freq, threshold, attack, release)) in starts.into_iter().enumerate() {
        let n = |s: &str| format!("Band {} {s}", i + 1);
        params.extend(eq_band_params(i, on, &dynamic_eq::TYPES, kind, freq));
        params.push(Param::new(&n("Range"), -24.0, 24.0, -4.0, "dB"));
        params.push(Param::new(&n("Threshold"), -80.0, 0.0, threshold, "dB"));
        params.push(Param::choice(&n("When"), &dynamic_eq::WHENS, 0));
        params.push(Param::with_curve(&n("Attack"), 0.5, 200.0, attack, "ms", Curve::Log));
        params.push(Param::with_curve(&n("Release"), 10.0, 2000.0, release, "ms", Curve::Log));
        params.push(Param::choice(&n("Hears"), &dynamic_eq::HEARD, dynamic_eq::KEY));
    }
    params.push(Param::new("Output", -24.0, 24.0, 0.0, "dB"));
    let listen: Vec<String> = std::iter::once("Off".into()).chain((1..=dynamic_eq::BANDS).map(|b| format!("Band {b}"))).collect();
    params.push(Param::choice("Listen", &listen.iter().map(String::as_str).collect::<Vec<_>>(), 0));
    params
}

fn glow_params() -> Vec<Param> {
    vec![
        Param::new("Threshold", 0.0, 100.0, 60.0, "%"),
        Param::new("Knee", 0.0, 100.0, 50.0, "%"),
        Param::with_curve("Radius", 4.0, 500.0, 80.0, "px", Curve::Log),
        Param::with_curve("Intensity", 0.0, 1000.0, 100.0, "%", Curve::Square),
        Param::new("Saturation", 0.0, 200.0, 100.0, "%"),
        Param::new("Tint", 0.0, 100.0, 0.0, "%"),
        Param::new("Tint Hue", 0.0, 360.0, 30.0, "°"),
        Param::new("Stretch", 0.0, 100.0, 0.0, "%"),
        Param::new("Angle", -90.0, 90.0, 0.0, "°"),
        Param::choice("Blend", &glow::BLENDS, 1),
        Param::choice("View", &glow::VIEWS, 0),
    ]
}

fn key_params() -> Vec<Param> {
    let [r, g, b] = key::GREEN_SCREEN;
    vec![
        Param::with_curve("Key Red", 0.0, 255.0, r, "", Curve::Steps),
        Param::with_curve("Key Green", 0.0, 255.0, g, "", Curve::Steps),
        Param::with_curve("Key Blue", 0.0, 255.0, b, "", Curve::Steps),
        Param::new("Strength", 0.0, 200.0, 100.0, "%"),
        Param::new("Balance", 0.0, 100.0, 50.0, "%"),
        // A little of each to start, for the noise in real footage.
        Param::new("Clip Black", 0.0, 100.0, 10.0, "%"),
        Param::new("Clip White", 0.0, 100.0, 90.0, "%"),
        Param::new("Shrink", -20.0, 20.0, 0.0, "px"),
        Param::new("Soften", 0.0, 20.0, 0.0, "px"),
        Param::new("Despill", 0.0, 100.0, 100.0, "%"),
        Param::new("Crop Left", 0.0, 50.0, 0.0, "%"),
        Param::new("Crop Right", 0.0, 50.0, 0.0, "%"),
        Param::new("Crop Top", 0.0, 50.0, 0.0, "%"),
        Param::new("Crop Bottom", 0.0, 50.0, 0.0, "%"),
        Param::choice("View", &key::VIEWS, 0),
    ]
}

fn saturator_params() -> Vec<Param> {
    use saturator as s;
    vec![
        Param::choice("Mode", &s::MODES, s::TAPE),
        Param::new("Drive", -12.0, 36.0, 6.0, "dB"),
        Param::new("Bias", -100.0, 100.0, 0.0, "%"),
        Param::new("Tone", -100.0, 100.0, 0.0, "%"),
        Param::choice("Speed", &s::SPEEDS, 1),
        Param::new("Head Bump", 0.0, 6.0, 2.0, "dB"),
        Param::new("Crosstalk", s::NO_CROSSTALK as f32, -20.0, -50.0, "dB"),
        Param::with_curve("Wow", 0.0, s::MOST_WOW as f32, 0.0, "ct", Curve::Square),
        Param::with_curve("Wow Rate", s::SLOWEST_WOW as f32, 4.0, 0.8, "Hz", Curve::Log),
        Param::with_curve("Flutter", 0.0, s::MOST_FLUTTER as f32, 0.0, "ct", Curve::Square),
        Param::with_curve("Flutter Rate", s::SLOWEST_FLUTTER as f32, 40.0, 9.0, "Hz", Curve::Log),
        Param::new("Noise", s::NO_NOISE as f32, -30.0, s::NO_NOISE as f32, "dB"),
        Param::choice("Makeup Mode", &makeup::MODES, makeup::AUTO),
        Param::new("Output", -24.0, 12.0, 0.0, "dB"),
        Param::new("Mix", 0.0, 100.0, 100.0, "%"),
    ]
}

/// The built-in carrier, a saw's minor chord, to start.
fn vocoder_params() -> Vec<Param> {
    vec![
        Param::choice("Carrier", &vocoder::CARRIERS, vocoder::BUILT_IN),
        Param::choice("Wave", &vocoder::WAVES, vocoder::SAW),
        Param::choice("Pitch", &vocoder::PITCHES, vocoder::NOTE_SET),
        Param::choice("Note", &vocoder::notes(), (45 - vocoder::LOWEST_NOTE) as usize),
        Param::choice("Chord", &super::chord::choices("Off"), 13),
        Param::new("Tune", -24.0, 24.0, 0.0, "st"),
        Param::new("Pulse Width", 4.0, 50.0, 25.0, "%"),
        Param::with_curve("Detune", 0.0, 50.0, 8.0, "ct", Curve::Square),
        Param::with_curve("Glide", 0.0, 500.0, 20.0, "ms", Curve::Square),
        Param::with_curve("Bands", vocoder::LEAST_BANDS as f32, vocoder::MOST_BANDS as f32, 20.0, "", Curve::Steps),
        Param::with_curve("Low", 50.0, 1000.0, 100.0, "Hz", Curve::Log),
        Param::with_curve("High", 2000.0, 18000.0, 12000.0, "Hz", Curve::Log),
        Param::with_curve("Bandwidth", 25.0, 200.0, 100.0, "%", Curve::Log),
        Param::with_curve("Attack", 0.5, 200.0, 2.0, "ms", Curve::Log),
        Param::with_curve("Release", 5.0, 2000.0, 15.0, "ms", Curve::Log),
        Param::new("Formant", -12.0, 12.0, 0.0, "st"),
        Param::new("Flatten", 0.0, 100.0, 100.0, "%"),
        Param::new("Sibilance", 0.0, 100.0, 60.0, "%"),
        Param::new("Depth", 0.0, 100.0, 100.0, "%"),
        Param::choice("Freeze", &["Off", "On"], 0),
        Param::new("Output", -24.0, 12.0, 0.0, "dB"),
        Param::new("Mix", 0.0, 100.0, 100.0, "%"),
    ]
}

fn multiband_params() -> Vec<Param> {
    let mut params = vec![
        Param::with_curve("Low Crossover", 40.0, 1000.0, 200.0, "Hz", Curve::Log),
        Param::with_curve("High Crossover", 500.0, 12000.0, 2500.0, "Hz", Curve::Log),
    ];
    for (b, name) in multiband::BANDS.iter().enumerate() {
        params.push(Param::new(&format!("{name} Threshold"), -60.0, 0.0, -18.0, "dB"));
        params.push(Param::new(&format!("{name} Ratio"), 1.0, 20.0, 3.0, ":1"));
        params.push(Param::with_curve(&format!("{name} Attack"), 0.1, 100.0, multiband::ATTACKS[b], "ms", Curve::Log));
        params.push(Param::with_curve(&format!("{name} Release"), 10.0, 1000.0, multiband::RELEASES[b], "ms", Curve::Log));
        params.push(Param::new(&format!("{name} Gain"), -18.0, 18.0, 0.0, "dB"));
    }
    params.push(Param::new("Output", -24.0, 12.0, 0.0, "dB"));
    params.push(Param::choice("Makeup Mode", &makeup::MODES, makeup::MANUAL));
    params.push(Param::choice("Lookahead", &lookahead::CHOICES, 0));
    params.push(Param::new("Knee", 0.0, 24.0, 0.0, "dB"));
    params.push(Param::new("Mix", 0.0, 100.0, 100.0, "%"));
    params
}

fn polysynth_params() -> Vec<Param> {
    let mut params = vec![
        Param::new("Volume", -24.0, 6.0, 0.0, "dB"),
        Param::with_curve("Cutoff", 20.0, 20000.0, 2400.0, "Hz", Curve::Log),
        Param::new("Resonance", 0.0, 100.0, 20.0, "%"),
        Param::with_curve("Attack", 0.0, 2000.0, 5.0, "ms", Curve::Square),
        Param::with_curve("Release", 0.0, 4000.0, 300.0, "ms", Curve::Square),
        Param::with_curve("Decay", 1.0, 4000.0, 400.0, "ms", Curve::Square),
        Param::new("Sustain", 0.0, 100.0, 100.0, "%"),
        Param::choice("Filter", &filter::KINDS, 0),
        Param::new("Filter Env", -100.0, 100.0, 0.0, "%"),
        Param::with_curve("Filter Attack", 0.0, 2000.0, 5.0, "ms", Curve::Square),
        Param::with_curve("Filter Decay", 1.0, 4000.0, 300.0, "ms", Curve::Square),
        Param::new("Filter Sustain", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Filter Release", 0.0, 4000.0, 300.0, "ms", Curve::Square),
        Param::new("Key Track", 0.0, 100.0, 50.0, "%"),
        Param::new("Velocity", 0.0, 100.0, 70.0, "%"),
        Param::with_curve("Glide", 0.0, 1000.0, 0.0, "ms", Curve::Square),
        Param::new("Chorus", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Chorus Rate", 0.1, 5.0, 0.6, "Hz", Curve::Log),
        Param::new("Drive", 0.0, 100.0, 0.0, "%"),
        Param::choice("Voices", &poly::VOICE_MODES, poly::POLY),
        Param::new("Filter Velocity", 0.0, 100.0, 0.0, "%"),
        Param::new("Env Pitch", -48.0, 48.0, 0.0, "st"),
        Param::with_curve("Hold", 0.0, 2000.0, 0.0, "ms", Curve::Square),
        Param::new("Curve", -100.0, 100.0, 0.0, "%"),
        Param::choice("Loop", &["Off", "On"], 0),
        Param::with_curve("Filter Hold", 0.0, 2000.0, 0.0, "ms", Curve::Square),
        Param::new("Filter Curve", -100.0, 100.0, 0.0, "%"),
        Param::choice("Filter Loop", &["Off", "On"], 0),
        Param::with_curve("Mod Attack", 0.0, 2000.0, 5.0, "ms", Curve::Square),
        Param::with_curve("Mod Hold", 0.0, 2000.0, 0.0, "ms", Curve::Square),
        Param::with_curve("Mod Decay", 1.0, 4000.0, 300.0, "ms", Curve::Square),
        Param::new("Mod Sustain", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Mod Release", 0.0, 4000.0, 300.0, "ms", Curve::Square),
        Param::new("Mod Curve", -100.0, 100.0, 0.0, "%"),
        Param::choice("Mod Loop", &["Off", "On"], 0),
        Param::choice("Filter 2", &filter::KINDS, 2),
        Param::with_curve("Cutoff 2", 20.0, 20000.0, 20.0, "Hz", Curve::Log),
        Param::new("Resonance 2", 0.0, 100.0, 0.0, "%"),
        Param::new("Key Track 2", 0.0, 100.0, 0.0, "%"),
        Param::new("Filter Env 2", -100.0, 100.0, 0.0, "%"),
        Param::choice("Routing", &poly::ROUTINGS, poly::SERIES),
        Param::choice("Noise Type", &poly::NOISES, 0),
        Param::new("Noise Level", 0.0, 100.0, 0.0, "%"),
        Param::new("Noise Color", -100.0, 100.0, 0.0, "%"),
        Param::with_curve("Noise Decay", 1.0, 4000.0, 100.0, "ms", Curve::Square),
        Param::new("Noise Sustain", 0.0, 100.0, 0.0, "%"),
        Param::choice("Noise To", &poly::DESTINATIONS, poly::TO_FILTER1),
        Param::choice("Sub Wave", &poly::SUB_WAVES, 0),
        Param::choice("Sub Octave", &poly::SUB_OCTAVES, 0),
        Param::new("Sub Level", 0.0, 100.0, 0.0, "%"),
        Param::choice("Arp", &["Off", "On"], 0),
        Param::choice("Arp Mode", &arp::PATTERNS, 0),
        Param::choice("Arp Rate", &note_value_names(), 4),
        Param::with_curve("Arp Octaves", 1.0, 4.0, 1.0, "", Curve::Steps),
        Param::new("Arp Gate", 5.0, 100.0, 50.0, "%"),
        Param::choice("Chord", &super::chord::choices("Off"), 0),
        Param::choice("Delay Division", &note_value_names(), 3),
        Param::new("Delay Feedback", 0.0, 95.0, 40.0, "%"),
        Param::new("Delay Mix", 0.0, 100.0, 0.0, "%"),
        Param::choice("Delay Mode", &delay::MODES, 0),
        Param::new("Reverb Size", 0.0, 100.0, 50.0, "%"),
        Param::with_curve("Reverb Decay", 0.1, 20.0, 2.5, "s", Curve::Log),
        Param::new("Reverb Damping", 0.0, 100.0, 40.0, "%"),
        Param::new("Reverb Mix", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Drift", 0.0, 100.0, 0.0, "ct", Curve::Square),
        Param::choice("Tuning", &poly::TUNINGS, 0),
        Param::with_curve("Tuning Root", 0.0, 11.0, 0.0, "", Curve::Steps),
    ];
    for m in 0..poly::MACRO_COUNT {
        params.push(Param::new(&format!("Macro {}", m + 1), 0.0, 100.0, 0.0, "%"));
    }
    let targets = poly::mod_target_names();
    for m in 0..poly::MOD_COUNT {
        params.push(Param::choice(&format!("Mod{} Source", m + 1), &poly::MOD_SOURCES, 0));
        params.push(Param::choice(&format!("Mod{} Target", m + 1), &targets, 0));
        params.push(Param::new(&format!("Mod{} Amount", m + 1), -100.0, 100.0, 0.0, "%"));
    }
    let syncs = poly::lfo_sync_names();
    for l in 0..poly::LFO_COUNT {
        let n = |s: &str| format!("LFO{} {s}", l + 1);
        params.push(Param::choice(&n("On"), &["Off", "On"], 0));
        params.push(Param::choice(&n("Shape"), &poly::LFO_SHAPES, 0));
        params.push(Param::with_curve(&n("Rate"), 0.05, 20.0, 5.0, "Hz", Curve::Log));
        params.push(Param::choice(&n("Sync"), &syncs, 0));
        params.push(Param::with_curve(&n("Delay"), 0.0, 2000.0, 0.0, "ms", Curve::Square));
        params.push(Param::new(&n("Key Track"), 0.0, 100.0, 0.0, "%"));
        params.push(Param::with_curve(&n("Pitch"), 0.0, 1200.0, 0.0, "ct", Curve::Square));
        params.push(Param::new(&n("Cutoff"), -100.0, 100.0, 0.0, "%"));
        params.push(Param::new(&n("Position"), -100.0, 100.0, 0.0, "%"));
        params.push(Param::new(&n("Level"), 0.0, 100.0, 0.0, "%"));
    }
    let defaults = [(true, 0, 2, 0.0, 80.0), (false, 0, 3, 0.0, 60.0), (false, 1, 0, -1.0, 50.0), (false, 0, 0, 1.0, 40.0)];
    for (i, (on, mode, wave, octave, level)) in defaults.into_iter().enumerate() {
        let n = |s: &str| format!("Osc{} {s}", i + 1);
        params.push(Param::choice(&n("On"), &["Off", "On"], on as usize));
        params.push(Param::choice(&n("Mode"), &poly::MODES, mode));
        params.push(Param::choice(&n("Wave"), &poly::WAVES, wave));
        params.push(Param::choice(&n("Table"), &poly::TABLES, 0));
        params.push(Param::new(&n("Position"), 0.0, 100.0, 0.0, "%"));
        params.push(Param::with_curve(&n("Octave"), -3.0, 3.0, octave, "", Curve::Steps));
        params.push(Param::with_curve(&n("Semi"), -12.0, 12.0, 0.0, "st", Curve::Steps));
        params.push(Param::new(&n("Fine"), -100.0, 100.0, 0.0, "ct"));
        params.push(Param::new(&n("Level"), 0.0, 100.0, level, "%"));
        params.push(Param::new(&n("Pan"), -100.0, 100.0, 0.0, "%"));
        params.push(Param::with_curve(&n("Unison"), 1.0, poly::MOST_UNISON as f32, 1.0, "", Curve::Steps));
        params.push(Param::new(&n("Detune"), 0.0, 100.0, 15.0, "ct"));
        params.push(Param::with_curve(&n("Root"), 24.0, 96.0, 60.0, "", Curve::Steps));
        params.push(Param::choice(&n("Loop"), &["Off", "On"], 0));
        params.push(Param::choice(&n("Warp"), &poly::WARPS, 0));
        params.push(Param::new(&n("Warp Amount"), 0.0, 100.0, 0.0, "%"));
        params.push(Param::choice(&n("Warp Source"), &poly::SOURCES, (i + 1) % poly::OSC_COUNT));
        params.push(Param::with_curve(&n("Grain Size"), 5.0, 500.0, 80.0, "ms", Curve::Square));
        params.push(Param::with_curve(&n("Density"), 1.0, 200.0, 30.0, "/s", Curve::Square));
        params.push(Param::new(&n("Spray"), 0.0, 100.0, 10.0, "%"));
        params.push(Param::new(&n("Scan"), -200.0, 200.0, 0.0, "%"));
        params.push(Param::new(&n("Jitter"), 0.0, 100.0, 0.0, "ct"));
        params.push(Param::new(&n("Width"), 0.0, 100.0, 70.0, "%"));
        params.push(Param::new(&n("Blend"), 0.0, 100.0, 100.0, "%"));
        params.push(Param::choice(&n("Phase"), &poly::PHASES, 0));
        params.push(Param::new(&n("Drive"), 0.0, 100.0, 0.0, "%"));
        params.push(Param::choice(&n("To"), &poly::DESTINATIONS, poly::TO_FILTER1));
        params.push(Param::choice(&n("Table B"), &poly::TABLES, 0));
        params.push(Param::new(&n("Morph"), 0.0, 100.0, 0.0, "%"));
        params.push(Param::new(&n("Formant"), 0.0, 100.0, 0.0, "%"));
        params.push(Param::with_curve(&n("Harmonics"), 1.0, poly::PARTIALS as f32, 16.0, "", Curve::Steps));
        params.push(Param::new(&n("Tilt"), -24.0, 12.0, 0.0, "dB/oct"));
        params.push(Param::new(&n("Odd/Even"), -100.0, 100.0, 0.0, "%"));
        params.push(Param::new(&n("Stretch"), 0.0, 100.0, 0.0, "%"));
        params.push(Param::sample_gain(&n("Sample Gain")));
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polysynth_layout_matches_its_indices() {
        let d = Device::create("Polysynth", crate::model::Uid(1)).unwrap();
        assert_eq!(d.params.len(), poly::osc(poly::OSC_COUNT, 0), "the oscillator blocks come last");
        assert_eq!(d.params[poly::osc(2, poly::TABLE)].format(poly::SAMPLE_TABLE as f32 / 6.0), "Sample");
        assert_eq!(d.params[poly::CUTOFF].name, "Cutoff");
        assert_eq!(d.params[poly::RELEASE].name, "Release");
        assert_eq!((d.params[poly::CHORUS].name.as_str(), d.params[poly::CHORUS_RATE].name.as_str()), ("Chorus", "Chorus Rate"));
        assert_eq!(d.params[poly::osc(1, poly::LOOP_SAMPLE)].name, "Osc2 Loop");
        assert_eq!((d.params[poly::VOICES].name.as_str(), d.params[poly::lfo(2, poly::LFO_LEVEL)].name.as_str(), d.params[poly::ENV_PITCH].name.as_str()), ("Voices", "LFO3 Level", "Env Pitch"));
        assert_eq!((d.params[poly::MACRO_BASE + 3].name.as_str(), d.params[poly::slot(7, poly::MOD_AMOUNT)].name.as_str(), d.params[poly::osc(3, poly::SAMPLE_GAIN)].name.as_str()), ("Macro 4", "Mod8 Amount", "Osc4 Sample Gain"));
        assert_eq!(d.params[poly::OSC_BASE - 1].name, "LFO3 Level");
        assert_eq!(poly::mod_target_names().len(), d.params[poly::slot(0, poly::MOD_TARGET)].labels.len());
        assert!(matches!(poly::mod_target(0), poly::Target::Pitch));
        assert!(matches!(poly::mod_target(poly::MOD_GLOBAL_TARGETS.len() + poly::MOD_OSC_TARGETS.len() + 1), poly::Target::Param(p) if p == poly::osc(1, poly::LEVEL)));
        assert_eq!(d.cycle.as_ref().map(|c| c.points.len()), Some(poly::PARTIALS));
        assert_eq!(d.params[poly::osc(2, poly::OCTAVE)].format(d.params[poly::osc(2, poly::OCTAVE)].value), "-1");
        assert_eq!(d.samples.len(), poly::OSC_COUNT);
    }

    #[test]
    fn a_fine_knob_is_finest_at_zero_and_reaches_all_of_its_range() {
        for p in [Param::with_curve("Shift", -5000.0, 5000.0, 0.3, "Hz", Curve::Fine), Param::with_curve("Spread", 0.0, 1000.0, 0.0, "Hz", Curve::Fine)] {
            assert_eq!((p.denormalize(0.0), p.denormalize(1.0)), (p.min, p.max));
            for hz in [-4999.0, -120.0, -0.02, 0.0, 0.01, 0.3, 7.0, 440.0, 990.0f32] {
                let hz = hz.max(p.min);
                let back = p.denormalize(p.normalize(hz));
                assert!((back - hz).abs() <= 1e-3 * hz.abs() + 1e-3, "{hz} Hz comes back as {back}");
            }
            // A thousandth of the way: hundredths of a Hz at zero, and more the further out.
            let at = p.normalize(0.0);
            let step = |from: f32| p.denormalize(from + 0.001) - p.denormalize(from);
            assert!(step(at) < 0.03, "{} Hz at zero", step(at));
            let steps: Vec<f32> = (0..9).map(|i| step(at + (1.0 - at) * i as f32 / 9.0)).collect();
            assert!(steps.windows(2).all(|w| w[1] > w[0] * 1.5), "{steps:?}");
        }
        let p = Param::with_curve("Shift", -5000.0, 5000.0, 0.3, "Hz", Curve::Fine);
        let shown = |hz: f32| p.format(p.normalize(hz));
        assert_eq!([0.3, -12.5, 440.0, 0.0].map(shown), ["+0.30 Hz", "-12.5 Hz", "+440 Hz", "0.00 Hz"]);
        assert_eq!(p.denormalize(0.5), 0.0, "no shift in the middle");
    }

    #[test]
    fn a_note_value_is_as_long_as_it_is_called() {
        for (i, value) in note_values().iter().enumerate() {
            for (f, feel) in super::super::division::Feel::ALL.iter().enumerate() {
                assert_eq!(note_value(i as f32, f as f32), value.beats * feel.factor(), "{}", value.name);
            }
        }
    }

    #[test]
    fn single_option_choices_stay_finite() {
        let p = Param::choice("Preset", &["Clean Slate"], 0);
        assert_eq!(p.value, 0.0);
        assert_eq!(p.denormalize(p.value), 0.0);
        assert_eq!(p.format(p.value), "Clean Slate");
    }
}
