//! The Drum Machine's kit: pads, each a note playing a Drum Synth or Kick Synth sound or a sample,
//! and patterns, each started by a note of its own that no pad plays.

use super::device::Curve;
use super::pattern::Row;
use super::{Device, OutputMix, Param, Uid};

pub const PADS: usize = 16;
/// The most patterns a kit has.
pub const PATTERNS: usize = 16;
pub const MAX_STEPS: usize = 64;
/// How loud each level of a pattern's step plays: off, soft, normal, accent.
pub const LEVELS: [f32; 4] = [0.0, 0.3, 0.7, 1.0];
/// Choke groups: 0 is none.
pub const CHOKES: [&str; 5] = ["Off", "1", "2", "3", "4"];

/// The device's parameters: its volume, its patterns' step length, then what each pad is mixed at.
pub const VOLUME: usize = 0;
pub const RATE: usize = 1;
pub const FEEL: usize = 2;

pub const MIX: OutputMix = OutputMix::new(FEEL + 1, PADS, None);

/// The starter kit's mix, which each pad's level and pan start at: the hats, cymbals and percussion
/// under the kick and the snare, and to the sides.
const STARTER: [(f32, f32); PADS] = [
    (75.0, 0.0),
    (85.0, -10.0),
    (59.0, 0.0),
    (63.0, 0.0),
    (52.0, 15.0),
    (43.0, 15.0),
    (35.0, 15.0),
    (68.0, -25.0),
    (64.0, 0.0),
    (60.0, 25.0),
    (58.0, -25.0),
    (43.0, 30.0),
    (55.0, -20.0),
    (33.0, -30.0),
    (73.0, 20.0),
    (80.0, 0.0),
];

pub fn params() -> Vec<Param> {
    let mut params = vec![
        Param::new("Volume", -24.0, 6.0, 0.0, "dB"),
        Param::choice("Rate", &super::device::note_value_names(), 4),
        Param::choice("Feel", &super::device::feel_names(), 0),
    ];
    params.extend(MIX.params("Pad", |level, pad| (Param::new(level, 0.0, 100.0, STARTER[pad].0, "%"), STARTER[pad].1)));
    params
}

/// What a pad plays.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Synth,
    Kick,
    Sample,
}

impl Source {
    pub const ALL: [Source; 3] = [Source::Synth, Source::Kick, Source::Sample];

    pub fn label(self) -> &'static str {
        match self {
            Source::Synth => "Drum Synth",
            Source::Kick => "Kick Synth",
            Source::Sample => "Sample",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Source::Synth => "synth",
            Source::Kick => "kick",
            Source::Sample => "sample",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key || s.label() == key)
    }

    /// The note a pad plays its synth at: the one that plays it as set.
    pub fn root(self) -> u8 {
        match self {
            Source::Kick => 36,
            _ => super::drum::ROOT,
        }
    }
}

/// A sample pad's settings.
pub mod sample {
    pub const TUNE: usize = 0;
    pub const START: usize = 1;
    pub const DECAY: usize = 2;
    pub const VELOCITY: usize = 3;
    pub const GAIN: usize = 4;
    /// The longest decay, at which the sample plays as it is.
    pub const WHOLE: f32 = 5000.0;
}

/// The parameters of a pad playing `source`, at their defaults.
pub fn template(source: Source) -> Vec<Param> {
    match source {
        Source::Synth => Device::create("Drum Synth", Uid(0)).map(|d| d.params).unwrap_or_default(),
        Source::Kick => Device::create("Kick Synth", Uid(0)).map(|d| d.params).unwrap_or_default(),
        Source::Sample => vec![
            Param::new("Tune", -24.0, 24.0, 0.0, "st"),
            Param::new("Start", 0.0, 100.0, 0.0, "%"),
            Param::with_curve("Decay", 10.0, sample::WHOLE, sample::WHOLE, "ms", Curve::Square),
            Param::new("Velocity", 0.0, 100.0, 70.0, "%"),
            Param::sample_gain("Gain"),
        ],
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Pad {
    pub name: String,
    pub note: u8,
    pub source: Source,
    /// A hit cuts off the other pads ringing in its group; 0 for none.
    pub choke: u8,
    /// Each source's parameters, normalized, kept while another source is chosen.
    pub synth: Vec<f32>,
    pub kick: Vec<f32>,
    pub sample: Vec<f32>,
    /// The preset of its synth its sound was last set from, by name.
    pub preset: Option<String>,
}

impl Pad {
    pub fn new(name: &str, note: u8, source: Source) -> Self {
        let defaults = |s: Source| template(s).iter().map(|p| p.default).collect();
        Self { name: name.into(), note, source, choke: 0, synth: defaults(Source::Synth), kick: defaults(Source::Kick), sample: defaults(Source::Sample), preset: None }
    }

    pub fn values(&self, source: Source) -> &[f32] {
        match source {
            Source::Synth => &self.synth,
            Source::Kick => &self.kick,
            Source::Sample => &self.sample,
        }
    }

    pub fn values_mut(&mut self, source: Source) -> &mut Vec<f32> {
        match source {
            Source::Synth => &mut self.synth,
            Source::Kick => &mut self.kick,
            Source::Sample => &mut self.sample,
        }
    }

    /// A source's parameters as this pad has them, to edit and give back with `set_params`.
    pub fn params(&self, source: Source) -> Vec<Param> {
        let mut params = template(source);
        for (p, v) in params.iter_mut().zip(self.values(source)) {
            p.value = *v;
        }
        params
    }

    pub fn set_params(&mut self, source: Source, params: &[Param]) {
        *self.values_mut(source) = params.iter().map(|p| p.value).collect();
    }

    /// The real values of what the pad plays, as its sound reads them.
    pub fn real(&self) -> Vec<f32> {
        self.params(self.source).iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// Takes a built-in Drum Synth or Kick Synth preset as this pad's sound, then `edits` (by
    /// parameter index, in real units) over it.
    pub fn load(&mut self, source: Source, preset: &str, edits: &[(usize, f32)]) {
        self.source = source;
        if let Some(preset) = source_device(source).and_then(|device| crate::presets::built_in_named(device, preset)) {
            self.take_preset(preset);
        }
        let mut params = self.params(source);
        for (i, v) in edits {
            if let Some(p) = params.get_mut(*i) {
                p.value = p.normalize(*v);
            }
        }
        self.set_params(source, &params);
    }

    /// Takes a preset of its synth as its sound. A Kick Synth's sample, for its click, is the
    /// machine's to keep (`Preset::first_sample`).
    pub fn take_preset(&mut self, preset: &crate::presets::Preset) {
        if let Some(mut synth) = self.as_device(Uid(0), None) {
            preset.apply(&mut synth);
            self.take_from(&synth);
        }
    }
}

/// The track a pad's sound is edited on in its synth's own editor: a stand-in, never in a project.
pub const STAND_IN: Uid = Uid(u64::MAX);

/// The id of the stand-in device a drum machine's pad is edited as.
pub fn stand_in_device(machine: Uid, pad: usize) -> Uid {
    Uid(u64::MAX / 2 + machine.0.wrapping_mul(PADS as u64) + pad as u64)
}

impl Pad {
    /// The pad's sound as its synth (a Drum Synth or Kick Synth), to edit in that synth's editor;
    /// a Kick Synth takes the pad's sample as its click's.
    pub fn as_device(&self, id: Uid, sample: Option<super::MediaRef>) -> Option<Device> {
        let mut device = Device::create(source_device(self.source)?, id)?;
        for (p, v) in device.params.iter_mut().zip(self.values(self.source)) {
            p.value = *v;
        }
        if let Some(slot) = device.samples.first_mut() {
            *slot = sample;
        }
        device.preset = self.preset.clone();
        Some(device)
    }

    /// Takes back the sound from the device `as_device` made.
    pub fn take_from(&mut self, device: &Device) {
        self.set_params(self.source, &device.params);
        self.preset = device.preset.clone();
    }
}

/// The device whose presets a source's sounds come from.
pub fn source_device(source: Source) -> Option<&'static str> {
    match source {
        Source::Synth => Some("Drum Synth"),
        Source::Kick => Some("Kick Synth"),
        Source::Sample => None,
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct DrumPattern {
    /// The note that plays it, from its first step for as long as it is held.
    pub note: u8,
    pub length: usize,
    /// Each pad's steps, as levels: 0 off, 1 soft, 2 normal, 3 accent.
    pub steps: [[u8; MAX_STEPS]; PADS],
}

impl DrumPattern {
    pub fn new(note: u8) -> Self {
        Self { note, length: 16, steps: [[0; MAX_STEPS]; PADS] }
    }

    /// Sets a pad's steps from a line like `x...X...o...`: `.` off, `o` soft, `x` normal, `X` accent.
    pub fn set_line(&mut self, pad: usize, line: &str) {
        for (i, c) in line.chars().take(MAX_STEPS).enumerate() {
            self.steps[pad][i] = level_of(c);
        }
    }

    /// A pad's steps as a line, as long as the pattern.
    pub fn line(&self, pad: usize) -> String {
        self.steps[pad][..self.length].iter().map(|l| LINE[*l as usize % 4]).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.steps.iter().all(|row| row[..self.length].iter().all(|l| *l == 0))
    }
}

impl Row for DrumPattern {
    const MOST: usize = MAX_STEPS;

    fn length(&self) -> usize {
        self.length.clamp(1, MAX_STEPS)
    }

    fn set_length(&mut self, length: usize) {
        self.length = length.clamp(1, MAX_STEPS);
    }

    fn shift(&mut self, by: isize) {
        let n = self.length();
        self.steps.iter_mut().for_each(|row| super::pattern::shift(row, n, by));
    }

    fn double(&mut self) {
        let n = self.length();
        if n * 2 > MAX_STEPS {
            return;
        }
        for row in &mut self.steps {
            row.copy_within(..n, n);
        }
        self.length = n * 2;
    }
}

/// How a pattern's levels are written, off to accent.
pub const LINE: [char; 4] = ['.', 'o', 'x', 'X'];

pub fn level_of(c: char) -> u8 {
    LINE.iter().position(|l| *l == c).unwrap_or(0) as u8
}

#[derive(Clone, PartialEq, Debug)]
pub struct Kit {
    pub pads: Vec<Pad>,
    pub patterns: Vec<DrumPattern>,
}

impl Kit {
    /// A General MIDI kit from the synths' presets, with a beat played by C0 and a variation on
    /// it by C#0.
    pub fn starter() -> Self {
        use super::{drum as d, kick as k};
        let synth = |name: &str, note: u8, preset: &str, edits: &[(usize, f32)]| {
            let mut pad = Pad::new(name, note, Source::Synth);
            pad.load(Source::Synth, preset, edits);
            pad
        };
        let hat = |name: &str, note: u8, decay: f32| {
            let mut pad = synth(name, note, "Hi-Hat", &[(d::GATE, 0.0), (d::CHOKE, 0.0), (d::METAL_DECAY, decay), (d::NOISE_DECAY, decay * 0.8), (d::MODEL_DECAY, decay * 0.8)]);
            pad.choke = 1;
            pad
        };
        let mut kick = Pad::new("Kick", 36, Source::Kick);
        kick.load(Source::Kick, "House", &[(k::OUTPUT, -2.0)]);
        let pads = vec![
            kick,
            synth("Side Stick", 37, "Sidestick", &[(d::OUTPUT, 3.0)]),
            synth("Snare", 38, "Snare", &[]),
            synth("Clap", 39, "Clap", &[]),
            hat("Closed Hat", 42, 70.0),
            hat("Pedal Hat", 44, 120.0),
            hat("Open Hat", 46, 700.0),
            synth("Low Tom", 41, "Tom", &[(d::KEY_TRACK, 0.0), (d::TUNE, -7.0)]),
            synth("Mid Tom", 45, "Tom", &[(d::KEY_TRACK, 0.0), (d::TUNE, -2.0)]),
            synth("High Tom", 48, "Tom", &[(d::KEY_TRACK, 0.0), (d::TUNE, 3.0)]),
            synth("Crash", 49, "Cymbal", &[]),
            synth("Ride", 51, "Cymbal", &[(d::METAL_PITCH, 400.0), (d::METAL_TONE, 6000.0), (d::METAL_DECAY, 1500.0), (d::NOISE_LEVEL, 15.0)]),
            synth("Cowbell", 56, "Cowbell", &[]),
            synth("Shaker", 70, "Shaker", &[(d::NOISE_DECAY, 70.0)]),
            synth("Conga", 63, "Hand Drum", &[(d::MODEL_PITCH, 300.0)]),
            Pad::new("Sample", 40, Source::Sample),
        ];
        let mut patterns = vec![DrumPattern::new(24), DrumPattern::new(25)];
        let beat = &mut patterns[0];
        beat.set_line(0, "x...x...x...x...");
        beat.set_line(2, "....x.......x...");
        beat.set_line(4, "X.x.X.x.X.x.X.x.");
        let fill = &mut patterns[1];
        fill.set_line(0, "x...x...x...x.x.");
        fill.set_line(3, "....x.......x...");
        fill.set_line(4, "X.x...x.X.x...x.");
        fill.set_line(6, "....x.......x...");
        fill.set_line(14, "..o...o...o...o.");
        Self { pads, patterns }
    }

    /// The lowest note from C0 up that no pad or pattern plays, for a new pattern.
    pub fn free_note(&self) -> Option<u8> {
        (24..128).chain(0..24).find(|n| self.pad_for(*n).is_none() && !self.patterns.iter().any(|p| p.note == *n))
    }

    /// A new pattern on a free note, a copy of pattern `from` or empty; its index, unless the kit
    /// has all the patterns it can.
    pub fn add_pattern(&mut self, from: Option<usize>) -> Option<usize> {
        if self.patterns.len() >= PATTERNS {
            return None;
        }
        let note = self.free_note()?;
        let pattern = match from.and_then(|i| self.patterns.get(i)) {
            Some(p) => DrumPattern { note, ..p.clone() },
            None => DrumPattern::new(note),
        };
        self.patterns.push(pattern);
        Some(self.patterns.len() - 1)
    }

    /// The pad a note plays.
    pub fn pad_for(&self, note: u8) -> Option<usize> {
        self.pads.iter().position(|p| p.note == note)
    }

    /// The pattern a note plays, if no pad plays it.
    pub fn pattern_for(&self, note: u8) -> Option<usize> {
        if self.pad_for(note).is_some() {
            return None;
        }
        self.patterns.iter().position(|p| p.note == note)
    }

    /// Every note it plays and what it plays: the pads, then the patterns with any steps.
    pub fn played_notes(&self) -> Vec<(u8, String)> {
        let mut notes: Vec<(u8, String)> = self.pads.iter().map(|p| (p.note, p.name.clone())).collect();
        for (i, p) in self.patterns.iter().enumerate() {
            if !p.is_empty() && self.pattern_for(p.note) == Some(i) {
                notes.push((p.note, format!("Pattern {}", i + 1)));
            }
        }
        notes.sort_by_key(|n| n.0);
        notes.dedup_by_key(|n| n.0);
        notes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_starter_kit_has_its_pads_and_patterns_apart() {
        let kit = Kit::starter();
        assert_eq!(kit.pads.len(), PADS);
        assert_eq!(kit.patterns.len(), 2, "a beat and a fill, no empty patterns");
        assert!(kit.patterns.iter().all(|p| !p.is_empty()));
        let mut notes: Vec<u8> = kit.pads.iter().map(|p| p.note).collect();
        notes.sort();
        notes.dedup();
        assert_eq!(notes.len(), PADS, "every pad has its own note");
        assert!(kit.patterns.iter().all(|p| kit.pad_for(p.note).is_none()), "no pattern shares a note with a pad");
        assert_eq!(kit.pad_for(38).map(|i| kit.pads[i].name.as_str()), Some("Snare"));
        assert_eq!(kit.pattern_for(24), Some(0));
        let named: Vec<(u8, String)> = kit.played_notes();
        assert!(named.contains(&(36, "Kick".into())) && named.contains(&(24, "Pattern 1".into())));
        let mut kit = kit;
        let new = kit.add_pattern(None).unwrap();
        assert_eq!(kit.patterns[new].note, 26, "the lowest free note");
        assert!(!kit.played_notes().iter().any(|n| n.0 == 26), "empty patterns are left out");
        let copy = kit.add_pattern(Some(0)).unwrap();
        assert_eq!((kit.patterns[copy].note, kit.patterns[copy].line(2)), (27, kit.patterns[0].line(2)));
        while kit.add_pattern(None).is_some() {}
        assert_eq!(kit.patterns.len(), PATTERNS);
        let mut notes: Vec<u8> = kit.patterns.iter().map(|p| p.note).collect();
        notes.sort();
        notes.dedup();
        assert_eq!(notes.len(), PATTERNS, "every pattern has its own note");
        assert!(kit.patterns.iter().all(|p| kit.pad_for(p.note).is_none()));
        assert_eq!(kit.patterns[0].line(2), "....x.......x...");
        assert_eq!(kit.pads[0].source, Source::Kick);
        assert!(kit.pads.iter().filter(|p| p.choke == 1).count() == 3, "the hats choke each other");
    }

    #[test]
    fn doubling_a_pattern_plays_it_twice() {
        let mut p = DrumPattern::new(24);
        p.set_line(0, "x..o");
        p.set_length(4);
        p.double();
        assert_eq!((p.length, p.line(0)), (8, "x..ox..o".to_string()));
        p.set_length(40);
        p.double();
        assert_eq!(p.length, 40, "no longer than a pattern can be");
    }

    #[test]
    fn a_pad_has_room_for_all_of_every_synths_settings() {
        for source in Source::ALL {
            assert!(template(source).len() <= crate::audio::drum_machine::VALUES, "{}", source.label());
        }
    }

    #[test]
    fn a_pad_is_edited_as_its_synth_and_takes_the_edits_back() {
        let kit = Kit::starter();
        let mut kick = kit.pads[0].clone();
        let mut sample = super::super::MediaRef::default();
        sample.set_path("/tmp/click.wav".into());
        let mut device = kick.as_device(stand_in_device(Uid(7), 0), Some(sample.clone())).unwrap();
        assert_eq!(device.name, "Kick Synth");
        assert_eq!(device.samples[0], Some(sample), "the pad's sample is the kick's click");
        assert!(device.params.iter().zip(&kick.kick).all(|(p, v)| p.value == *v));
        let pitch = &mut device.params[super::super::kick::PITCH];
        pitch.value = pitch.normalize(60.0);
        kick.take_from(&device);
        let back = kick.params(Source::Kick);
        assert!((back[super::super::kick::PITCH].denormalize(back[super::super::kick::PITCH].value) - 60.0).abs() < 0.01);
        assert_eq!(kit.pads[2].as_device(Uid(1), None).map(|d| d.name), Some("Drum Synth".into()));
        assert!(kit.pads[15].as_device(Uid(1), None).is_none(), "a sample pad has no synth to edit");
        assert_ne!(stand_in_device(Uid(7), 0), stand_in_device(Uid(7), 1));
    }

    #[test]
    fn a_pads_sources_keep_their_settings() {
        let mut pad = Pad::new("Test", 60, Source::Synth);
        let mut params = pad.params(Source::Synth);
        params[super::super::drum::PITCH].value = 0.9;
        pad.set_params(Source::Synth, &params);
        pad.source = Source::Sample;
        pad.source = Source::Synth;
        assert_eq!(pad.params(Source::Synth)[super::super::drum::PITCH].value, 0.9);
        assert_eq!(pad.real().len(), template(Source::Synth).len());
    }
}
