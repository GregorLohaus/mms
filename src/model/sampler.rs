//! The Sampler: samples laid out over the keys and how hard they are played (`Zone`s), or one loop
//! cut into slices, a key each (`Slicing`), and the parameters of the voice that plays them. What a
//! file's name says of the note in it is read here too, to lay out a set of files dropped at once.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::device::{Curve, Param};
use super::{MediaRef, filter, ids, poly};

pub const VOLUME: usize = 0;
pub const TRANSPOSE: usize = 1;
pub const FINE: usize = 2;
pub const ATTACK: usize = 3;
pub const HOLD: usize = 4;
pub const DECAY: usize = 5;
pub const SUSTAIN: usize = 6;
pub const RELEASE: usize = 7;
pub const CURVE: usize = 8;
/// How much softer the softest note is, and how the way there bends.
pub const VELOCITY: usize = 9;
pub const VELOCITY_CURVE: usize = 10;
pub const VOICES: usize = 11;
pub const GLIDE: usize = 12;
/// The filter, off until it is asked for: off, a sample comes out as it is.
pub const FILTER_ON: usize = 13;
pub const FILTER: usize = 14;
pub const CUTOFF: usize = 15;
pub const RESONANCE: usize = 16;
pub const DRIVE: usize = 17;
pub const KEY_TRACK: usize = 18;
pub const FILTER_ENV: usize = 19;
/// How much further open the filter is the harder a note is played.
pub const FILTER_VELOCITY: usize = 20;
pub const F_ATTACK: usize = 21;
pub const F_HOLD: usize = 22;
pub const F_DECAY: usize = 23;
pub const F_SUSTAIN: usize = 24;
pub const F_RELEASE: usize = 25;
pub const F_CURVE: usize = 26;
pub const LFO_SHAPE: usize = 27;
pub const LFO_RATE: usize = 28;
pub const LFO_SYNC: usize = 29;
pub const LFO_DELAY: usize = 30;
pub const LFO_PITCH: usize = 31;
pub const LFO_CUTOFF: usize = 32;
pub const LFO_LEVEL: usize = 33;
pub const LFO_PAN: usize = 34;
/// How far into its sample a note starts, as a share of it.
pub const START: usize = 35;
/// Whether notes play grains of their samples, short pieces over one another, from Start on: how long
/// each is, how many start a second, from how far either side of there, how fast that moves on, how
/// far out of tune and how far from left to right they are.
pub const GRAINS: usize = 36;
pub const GRAIN_SIZE: usize = 37;
pub const GRAIN_DENSITY: usize = 38;
pub const GRAIN_SPRAY: usize = 39;
pub const GRAIN_SCAN: usize = 40;
pub const GRAIN_JITTER: usize = 41;
pub const GRAIN_WIDTH: usize = 42;

/// The most zones one note plays at once: the microphones, layers and crossfades of a real set.
pub const LAYERS: usize = 8;
/// The most slices a loop is cut into.
pub const MOST_SLICES: usize = 128;
/// Round robin and choke groups: 0 is none.
pub const GROUPS: u8 = 64;

pub fn params() -> Vec<Param> {
    vec![
        Param::new("Volume", -36.0, 12.0, -6.0, "dB"),
        Param::with_curve("Transpose", -24.0, 24.0, 0.0, "st", Curve::Steps),
        Param::new("Fine", -100.0, 100.0, 0.0, "cents"),
        Param::with_curve("Attack", 0.0, 4000.0, 0.0, "ms", Curve::Square),
        Param::with_curve("Hold", 0.0, 2000.0, 0.0, "ms", Curve::Square),
        Param::with_curve("Decay", 1.0, 8000.0, 600.0, "ms", Curve::Square),
        Param::new("Sustain", 0.0, 100.0, 100.0, "%"),
        Param::with_curve("Release", 0.0, 8000.0, 80.0, "ms", Curve::Square),
        Param::new("Curve", -100.0, 100.0, 0.0, "%"),
        Param::new("Velocity", 0.0, 100.0, 70.0, "%"),
        Param::new("Velocity Curve", -100.0, 100.0, 0.0, "%"),
        Param::choice("Voices", &poly::VOICE_MODES, poly::POLY),
        Param::with_curve("Glide", 0.0, 2000.0, 0.0, "ms", Curve::Square),
        Param::choice("Filter On", &["Off", "On"], 0),
        Param::choice("Filter", &filter::KINDS, filter::STEEP),
        Param::with_curve("Cutoff", 20.0, 20000.0, 20000.0, "Hz", Curve::Log),
        Param::new("Resonance", 0.0, 100.0, 0.0, "%"),
        Param::new("Drive", 0.0, 100.0, 0.0, "%"),
        Param::new("Key Track", 0.0, 100.0, 0.0, "%"),
        Param::new("Filter Env", -100.0, 100.0, 0.0, "%"),
        Param::new("Filter Velocity", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Filter Attack", 0.0, 4000.0, 0.0, "ms", Curve::Square),
        Param::with_curve("Filter Hold", 0.0, 2000.0, 0.0, "ms", Curve::Square),
        Param::with_curve("Filter Decay", 1.0, 8000.0, 600.0, "ms", Curve::Square),
        Param::new("Filter Sustain", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Filter Release", 0.0, 8000.0, 300.0, "ms", Curve::Square),
        Param::new("Filter Curve", -100.0, 100.0, 0.0, "%"),
        Param::choice("LFO Shape", &poly::LFO_SHAPES, 0),
        Param::with_curve("LFO Rate", 0.05, 40.0, 5.0, "Hz", Curve::Log),
        Param::choice("LFO Sync", &poly::lfo_sync_names(), 0),
        Param::with_curve("LFO Delay", 0.0, 4000.0, 0.0, "ms", Curve::Square),
        Param::new("LFO Pitch", 0.0, 100.0, 0.0, "cents"),
        Param::new("LFO Cutoff", -100.0, 100.0, 0.0, "%"),
        Param::new("LFO Level", 0.0, 100.0, 0.0, "%"),
        Param::new("LFO Pan", 0.0, 100.0, 0.0, "%"),
        Param::new("Start", 0.0, 100.0, 0.0, "%"),
        Param::choice("Grains", &["Off", "On"], 0),
        Param::with_curve("Grain Size", 5.0, 500.0, 80.0, "ms", Curve::Square),
        Param::with_curve("Grain Density", 1.0, 200.0, 30.0, "/s", Curve::Square),
        Param::new("Grain Spray", 0.0, 100.0, 2.0, "%"),
        Param::new("Grain Scan", -200.0, 200.0, 0.0, "%"),
        Param::with_curve("Grain Jitter", 0.0, 1200.0, 0.0, "cents", Curve::Square),
        Param::new("Grain Width", 0.0, 100.0, 50.0, "%"),
    ]
}

/// What a zone's sample does at its end.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum LoopMode {
    #[default]
    Off,
    /// Round from the loop's start to its end for as long as the note sounds.
    Forward,
    /// To the loop's end and back again, over and over.
    PingPong,
    /// Round while the note is held, then on to the sample's end.
    UntilRelease,
}

impl LoopMode {
    pub const ALL: [LoopMode; 4] = [LoopMode::Off, LoopMode::Forward, LoopMode::PingPong, LoopMode::UntilRelease];

    pub fn label(self) -> &'static str {
        match self {
            LoopMode::Off => "Off",
            LoopMode::Forward => "Forward",
            LoopMode::PingPong => "Ping-Pong",
            LoopMode::UntilRelease => "Until Release",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            LoopMode::Off => "off",
            LoopMode::Forward => "forward",
            LoopMode::PingPong => "ping-pong",
            LoopMode::UntilRelease => "until-release",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.key() == key)
    }
}

/// What starts a zone and what ends it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Play {
    /// Sounds while the note is held, then over the release.
    #[default]
    Held,
    /// Plays to its end however short the note is: a drum.
    Whole,
    /// Starts when the note is let go: a key falling back, a damper.
    Release,
}

impl Play {
    pub const ALL: [Play; 3] = [Play::Held, Play::Whole, Play::Release];

    pub fn label(self) -> &'static str {
        match self {
            Play::Held => "While Held",
            Play::Whole => "To Its End",
            Play::Release => "On Release",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Play::Held => "held",
            Play::Whole => "whole",
            Play::Release => "release",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }
}

/// A sample, and the notes that play it.
#[derive(Clone, PartialEq, Debug)]
pub struct Zone {
    pub id: u32,
    pub media: Option<MediaRef>,
    /// The key it plays at its own pitch, and how many cents it is moved from there.
    pub root: u8,
    pub tune: f32,
    /// How far its pitch follows the keys, in percent: at none it is the same on each of them.
    pub track: f32,
    /// The keys and the velocities (1 to 127) it plays for, the last ones with them, and over how
    /// many of them it fades in at the low edge and out at the high one. Two zones that overlap by
    /// what they fade are as loud all the way across as either.
    pub keys: [u8; 2],
    pub key_fade: [u8; 2],
    pub velocities: [u8; 2],
    pub velocity_fade: [u8; 2],
    /// In dB, and from -100 (left) to 100.
    pub gain: f32,
    pub pan: f32,
    /// What of the sample it plays, in seconds of it; no `end` is the sample's own.
    pub start: f64,
    pub end: Option<f64>,
    pub looping: LoopMode,
    pub loop_start: f64,
    pub loop_end: Option<f64>,
    /// How long the end of the loop is crossfaded with what is before its start, in seconds.
    pub loop_fade: f64,
    /// Zones of one round robin group that a note falls on take turns, a note each; 0 for none.
    pub robin: u8,
    /// A note cuts off what sounds of its choke group; 0 for none.
    pub choke: u8,
    pub play: Play,
}

impl Default for Zone {
    fn default() -> Self {
        Self {
            id: 0,
            media: None,
            root: 60,
            tune: 0.0,
            track: 100.0,
            keys: [0, 127],
            key_fade: [0; 2],
            velocities: [1, 127],
            velocity_fade: [0; 2],
            gain: 0.0,
            pan: 0.0,
            start: 0.0,
            end: None,
            looping: LoopMode::Off,
            loop_start: 0.0,
            loop_end: None,
            loop_fade: 0.0,
            robin: 0,
            choke: 0,
            play: Play::Held,
        }
    }
}

/// How loud a zone over `edges` with `fades` at them is at `at`: 1 within them, 0 outside, and by
/// equal power between.
fn within(at: f64, edges: [u8; 2], fades: [u8; 2]) -> f64 {
    let (low, high) = (edges[0] as f64, edges[1] as f64);
    if at.round() < low || at.round() > high {
        return 0.0;
    }
    let come = (at - low + 1.0) / (fades[0] as f64 + 1.0);
    let go = (high - at + 1.0) / (fades[1] as f64 + 1.0);
    (come.clamp(0.0, 1.0) * go.clamp(0.0, 1.0)).sqrt()
}

/// Gives the files of `zones` their ids, all at once.
pub fn give_ids(zones: &mut [Zone]) {
    let paths: Vec<PathBuf> = zones.iter().filter_map(|z| z.media.as_ref()?.path.clone()).collect();
    let with_file = zones.iter_mut().filter_map(|z| z.media.as_mut()).filter(|m| m.path.is_some());
    for (media, id) in with_file.zip(crate::media_store::ids_for(paths.iter().map(PathBuf::as_path))) {
        media.id = Some(id);
    }
}

impl Zone {
    pub fn of(media: MediaRef) -> Self {
        Self { media: Some(media), ..Self::default() }
    }

    /// How loud it is for a note on `key` as hard as `velocity` (0 to 1): none where it doesn't play.
    pub fn level(&self, key: u8, velocity: f64) -> f64 {
        within(key as f64, self.keys, self.key_fade) * within((velocity * 127.0).clamp(1.0, 127.0), self.velocities, self.velocity_fade)
    }

    /// Its file's name, without what kind it is.
    pub fn name(&self) -> String {
        let path = self.media.as_ref().and_then(|m| m.path.as_deref());
        path.and_then(Path::file_stem).map_or_else(|| "No sample".into(), |n| n.to_string_lossy().into_owned())
    }

    /// Takes over what is different of `now` from `was`: what is changed of one of several zones
    /// picked is changed of the others.
    pub fn follow(&mut self, was: &Zone, now: &Zone) {
        fn follow<T: PartialEq + Clone>(mine: &mut T, was: &T, now: &T) {
            if was != now {
                *mine = now.clone();
            }
        }
        follow(&mut self.media, &was.media, &now.media);
        follow(&mut self.root, &was.root, &now.root);
        follow(&mut self.tune, &was.tune, &now.tune);
        follow(&mut self.track, &was.track, &now.track);
        for side in 0..2 {
            follow(&mut self.keys[side], &was.keys[side], &now.keys[side]);
            follow(&mut self.key_fade[side], &was.key_fade[side], &now.key_fade[side]);
            follow(&mut self.velocities[side], &was.velocities[side], &now.velocities[side]);
            follow(&mut self.velocity_fade[side], &was.velocity_fade[side], &now.velocity_fade[side]);
        }
        follow(&mut self.gain, &was.gain, &now.gain);
        follow(&mut self.pan, &was.pan, &now.pan);
        follow(&mut self.start, &was.start, &now.start);
        follow(&mut self.end, &was.end, &now.end);
        follow(&mut self.looping, &was.looping, &now.looping);
        follow(&mut self.loop_start, &was.loop_start, &now.loop_start);
        follow(&mut self.loop_end, &was.loop_end, &now.loop_end);
        follow(&mut self.loop_fade, &was.loop_fade, &now.loop_fade);
        follow(&mut self.robin, &was.robin, &now.robin);
        follow(&mut self.choke, &was.choke, &now.choke);
        follow(&mut self.play, &was.play, &now.play);
    }

    /// Brings every setting into what it may be, edges in order.
    pub fn tidy(&mut self) {
        self.root = self.root.min(127);
        self.tune = self.tune.clamp(-1200.0, 1200.0);
        self.track = self.track.clamp(0.0, 200.0);
        for (edges, least) in [(&mut self.keys, 0), (&mut self.velocities, 1)] {
            *edges = [edges[0].min(edges[1]).clamp(least, 127), edges[0].max(edges[1]).clamp(least, 127)];
        }
        for (fades, edges) in [(&mut self.key_fade, self.keys), (&mut self.velocity_fade, self.velocities)] {
            let most = edges[1] - edges[0];
            *fades = [fades[0].min(most), fades[1].min(most)];
        }
        self.gain = self.gain.clamp(-Param::SAMPLE_GAIN, Param::SAMPLE_GAIN);
        self.pan = self.pan.clamp(-100.0, 100.0);
        self.start = self.start.max(0.0);
        self.end = self.end.map(|e| e.max(self.start));
        self.loop_start = self.loop_start.max(0.0);
        self.loop_end = self.loop_end.map(|e| e.max(self.loop_start));
        self.loop_fade = self.loop_fade.max(0.0);
        self.robin = self.robin.min(GROUPS);
        self.choke = self.choke.min(GROUPS);
    }
}

/// Where a loop is cut.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Cuts {
    /// At the hits heard in it.
    #[default]
    Hits,
    /// Before the syllables sung in it, each with the consonants before its vowel.
    Syllables,
    /// Into parts as long as each other.
    Equal,
    /// Where they were put by hand.
    Hand,
}

impl Cuts {
    pub const ALL: [Cuts; 4] = [Cuts::Hits, Cuts::Syllables, Cuts::Equal, Cuts::Hand];

    pub fn label(self) -> &'static str {
        match self {
            Cuts::Hits => "Hits",
            Cuts::Syllables => "Syllables",
            Cuts::Equal => "Equal",
            Cuts::Hand => "By Hand",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Cuts::Hits => "hits",
            Cuts::Syllables => "syllables",
            Cuts::Equal => "equal",
            Cuts::Hand => "hand",
        }
    }

    /// Whether where it is cut has to be heard in the loop first.
    pub fn heard(self) -> bool {
        matches!(self, Cuts::Hits | Cuts::Syllables)
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.key() == key)
    }
}

/// A loop cut into slices, each played by a key of its own from `first` up, at its own pitch.
#[derive(Clone, PartialEq, Debug)]
pub struct Slicing {
    pub media: Option<MediaRef>,
    pub cuts: Cuts,
    /// How faint a hit, or a syllable, still cuts, from 0 to 1.
    pub sensitivity: f32,
    /// How many equal parts.
    pub parts: usize,
    /// Where it is cut by hand, in seconds of the file, in order.
    pub hand: Vec<f64>,
    pub first: u8,
    /// Whether a slice plays to its end however short its note is.
    pub whole: bool,
    /// How loud the loop itself is, in dB, as a zone's sample.
    pub gain: f32,
}

impl Default for Slicing {
    fn default() -> Self {
        Self { media: None, cuts: Cuts::Hits, sensitivity: 0.5, parts: 16, hand: Vec::new(), first: 36, whole: false, gain: 0.0 }
    }
}

/// The shortest a slice is, in seconds: two cuts nearer than this are one.
pub const SHORTEST_SLICE: f64 = 0.005;
/// How long before each cut its slice plays from, in seconds: so a hit cut right where it starts is
/// whole after the moment a note takes to come in, and nothing of it is heard at the end of the
/// slice before. The first starts as early, in silence, so they all follow each other as in the loop.
const LEAD: f64 = 0.0008;

impl Slicing {
    /// Each slice of a file `duration` seconds long whose hits, or syllables, are at `hits`: from where to where. The
    /// first starts at the file's own start, but for the silence before the first hit.
    pub fn slices(&self, duration: f64, hits: &[f64]) -> Vec<[f64; 2]> {
        let mut starts = match self.cuts {
            Cuts::Hits | Cuts::Syllables => hits.to_vec(),
            Cuts::Equal => (0..self.parts.clamp(1, MOST_SLICES)).map(|k| duration * k as f64 / self.parts.clamp(1, MOST_SLICES) as f64).collect(),
            Cuts::Hand => self.hand.clone(),
        };
        if !self.cuts.heard() || starts.first().is_none_or(|first| *first > 0.05) {
            starts.insert(0, 0.0);
        }
        starts.retain(|s| s.is_finite() && (0.0..duration - SHORTEST_SLICE).contains(s));
        starts.sort_by(f64::total_cmp);
        starts.dedup_by(|b, a| *b - *a < SHORTEST_SLICE);
        starts.truncate(MOST_SLICES.min(128 - self.first.min(127) as usize));
        let ends: Vec<f64> = starts.iter().skip(1).copied().chain([duration]).collect();
        starts.into_iter().zip(ends).map(|(start, end)| [start, end]).collect()
    }

    /// The slices as zones, as the voices play them.
    pub fn zones(&self, duration: f64, hits: &[f64]) -> Vec<Zone> {
        let key = |k: usize| self.first + k as u8;
        let slices = self.slices(duration, hits);
        let last = slices.len().saturating_sub(1);
        slices
            .into_iter()
            .enumerate()
            .map(|(k, [start, end])| Zone {
                id: k as u32,
                media: self.media.clone(),
                root: key(k),
                keys: [key(k); 2],
                start: start - LEAD,
                end: Some(if k == last { end } else { end - LEAD }),
                play: if self.whole { Play::Whole } else { Play::Held },
                gain: self.gain,
                ..Zone::default()
            })
            .collect()
    }
}

/// What a Sampler plays: its zones, or its loop's slices. Both are kept while the other plays.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Sampler {
    pub slices: bool,
    pub zones: Vec<Zone>,
    pub slicing: Slicing,
}

impl Sampler {
    /// Adds `zones`, giving each an id, and says which they got.
    pub fn add(&mut self, zones: impl IntoIterator<Item = Zone>) -> Vec<u32> {
        let first = ids::past(self.zones.iter().map(|z| z.id));
        let mut given = Vec::new();
        for (n, zone) in zones.into_iter().enumerate() {
            let mut zone = Zone { id: ids::later(first, n as u32), ..zone };
            zone.tidy();
            given.push(zone.id);
            self.zones.push(zone);
        }
        given
    }

    pub fn zone(&self, id: u32) -> Option<&Zone> {
        self.zones.iter().find(|z| z.id == id)
    }

    pub fn zone_mut(&mut self, id: u32) -> Option<&mut Zone> {
        self.zones.iter_mut().find(|z| z.id == id)
    }

    /// Has it slice the loop at `path`, where it is cut found anew: by hand it was for another.
    pub fn slice(&mut self, path: PathBuf) {
        let mut media = MediaRef::default();
        media.set_path(path);
        self.slices = true;
        self.slicing.media = Some(media);
        self.slicing.hand.clear();
        if self.slicing.cuts == Cuts::Hand {
            self.slicing.cuts = Cuts::Hits;
        }
    }

    /// The first key above every zone's that has one of its own: where another without a note goes.
    fn free_key(&self) -> u8 {
        self.zones.iter().filter(|z| z.keys[0] == z.keys[1]).map(|z| z.keys[1] + 1).max().unwrap_or(36).min(127)
    }

    /// Zones for `files`, each with what it says of itself (`Said`), as they go beside the zones there
    /// are: over the keys by the notes in their names, those of one note split by how hard or taking
    /// turns; without notes a key each from `key` or the first free one up; and a single file, asked
    /// for on no key, over all of them, at the note it was heard to be.
    pub fn lay_out(&self, files: Vec<Said>, key: Option<u8>) -> Vec<Zone> {
        let (noted, plain): (Vec<Said>, Vec<Said>) = files.into_iter().partition(|f| f.note.is_some());
        let alone = noted.is_empty() && plain.len() == 1 && self.zones.is_empty() && key.is_none();
        let first = key.unwrap_or_else(|| self.free_key()) as usize;
        let mut zones: Vec<Zone> = plain
            .into_iter()
            .enumerate()
            .map(|(k, said)| if alone { said.alone() } else { said.zone((first + k).min(127) as u8, [(first + k).min(127) as u8; 2]) })
            .collect();
        let mut notes: BTreeMap<u8, Vec<Said>> = BTreeMap::new();
        for said in noted {
            notes.entry(said.note.unwrap_or(60)).or_default().push(said);
        }
        let keys: Vec<u8> = notes.keys().copied().collect();
        for (k, (note, files)) in notes.into_iter().enumerate() {
            // Up to halfway to the notes either side, the last ones to the keyboard's ends.
            let low = if k == 0 { 0 } else { ((keys[k - 1] as u16 + note as u16) / 2 + 1) as u8 };
            let high = keys.get(k + 1).map_or(127, |next| ((note as u16 + *next as u16) / 2) as u8);
            let mut layers: BTreeMap<u32, Vec<Said>> = BTreeMap::new();
            for said in files {
                layers.entry(said.hardness.unwrap_or(0)).or_default().push(said);
            }
            let count = layers.len();
            for (l, mut takes) in layers.into_values().enumerate() {
                takes.sort_by_key(|t| t.turn);
                let robin = (takes.len() > 1) as u8;
                for said in takes {
                    let edge = |l: usize| (l * 127 / count) as u8;
                    zones.push(Zone { velocities: [edge(l) + 1, edge(l + 1)], robin, ..said.zone(note, [low, high]) });
                }
            }
        }
        give_ids(&mut zones);
        zones
    }
}

/// What a sample's file says of how it is played: by its name, and by what is written in it.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Said {
    pub path: PathBuf,
    pub note: Option<u8>,
    /// Which velocity layer it is, the softest first, and which of the takes that take turns.
    pub hardness: Option<u32>,
    pub turn: Option<u32>,
    pub tune: f32,
    /// Its loop, in seconds.
    pub looped: Option<(LoopMode, f64, f64)>,
    /// The note its sound was heard to be, with its cents behind the point, where its file says none.
    pub heard: Option<f64>,
}

impl Said {
    /// What `path`'s name says.
    pub fn by_name(path: &Path) -> Self {
        let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let words: Vec<&str> = name.split(|c: char| !(c.is_alphanumeric() || c == '#' || c == '♯' || c == '♭')).filter(|w| !w.is_empty()).collect();
        // A minus before an octave is lost with what words are parted by: "C-1" is a word and a number.
        let note = words.iter().rev().find_map(|w| note_in(w)).or_else(|| low_note_in(&name));
        let counted = |marks: &[&str]| {
            words.iter().find_map(|w| {
                let lower = w.to_lowercase();
                marks.iter().find_map(|m| lower.strip_prefix(m).filter(|n| !n.is_empty() && n.len() <= 3).and_then(|n| n.parse::<u32>().ok()))
            })
        };
        const DYNAMICS: [&str; 9] = ["pppp", "ppp", "pp", "p", "mp", "mf", "f", "ff", "fff"];
        let dynamic = || words.iter().find_map(|w| DYNAMICS.iter().position(|d| *d == w.to_lowercase()).map(|d| d as u32 + 1));
        Self { path: path.to_path_buf(), note, hardness: counted(&["velocity", "vel", "layer", "v"]).or_else(dynamic), turn: counted(&["rr", "take", "round"]), ..Self::default() }
    }

    /// What its name says and what is written in it. The name goes first, as many a sample of no pitch
    /// has C3 written in it.
    pub fn of_file(path: &Path) -> Self {
        let mut said = Self::by_name(path);
        let Some(says) = crate::audio_file::describe(path) else { return said };
        if said.note.is_none()
            && let Some((note, cents)) = says.root.filter(|(note, _)| *note != 60)
        {
            (said.note, said.tune) = (Some(note), -cents);
        }
        let rate = says.rate.max(1) as f64;
        said.looped = says.looped.map(|(start, end, back)| (if back { LoopMode::PingPong } else { LoopMode::Forward }, start as f64 / rate, end as f64 / rate));
        said
    }

    /// Its zone where it is the only one: over all the keys, at the note it was heard to be.
    fn alone(self) -> Zone {
        let root = self.heard.map_or(60.0, |heard| heard.round().clamp(0.0, 127.0));
        let tune = self.heard.map_or(self.tune, |heard| ((root - heard) * 100.0).round() as f32);
        Self { tune, ..self }.zone(root as u8, [0, 127])
    }

    fn zone(self, root: u8, keys: [u8; 2]) -> Zone {
        let mut zone = Zone { root, keys, tune: self.tune, ..Zone::of(MediaRef { path: Some(self.path), ..MediaRef::default() }) };
        if let Some((mode, start, end)) = self.looped {
            (zone.looping, zone.loop_start, zone.loop_end) = (mode, start, Some(end));
        }
        zone
    }
}

/// The note `word` is, where it is one and nothing else: "C3", "F#1", "Bb2", "as4" for A sharp.
fn note_in(word: &str) -> Option<u8> {
    let plain = word.replace('♯', "#").replace('♭', "b");
    let mut letters = plain.chars();
    let letter = letters.next().filter(|c| matches!(c.to_ascii_uppercase(), 'A'..='G'))?;
    let rest = letters.as_str();
    let rest = rest.strip_prefix(['s', 'S']).map_or_else(|| rest.to_string(), |octave| format!("#{octave}"));
    if !rest.chars().all(|c| c.is_ascii_digit() || matches!(c, '#' | 'b')) || !rest.ends_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    super::pattern::parse_note(&format!("{letter}{rest}"))
}

/// A note below C0 in `name`, whose minus parts its words: "Sub C-1".
fn low_note_in(name: &str) -> Option<u8> {
    let at = name.find('-')?;
    let letter = name[..at].rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '#')).next().filter(|w| !w.is_empty() && w.len() <= 2)?;
    let octave = name[at + 1..].chars().next().filter(|c| matches!(c, '1' | '2'))?;
    if name[at + 2..].starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    super::pattern::parse_note(&format!("{letter}-{octave}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_changes_of_one_zone_changes_of_another_and_nothing_else_does() {
        let was = Zone { keys: [10, 20], gain: -3.0, ..Zone::default() };
        let now = Zone { keys: [10, 25], play: Play::Whole, ..was.clone() };
        let mut other = Zone { keys: [40, 60], gain: 2.0, pan: 30.0, ..Zone::default() };
        other.follow(&was, &now);
        assert_eq!(other, Zone { keys: [40, 25], gain: 2.0, pan: 30.0, play: Play::Whole, ..Zone::default() });
        other.tidy();
        assert_eq!(other.keys, [25, 40]);
    }

    fn said(name: &str) -> (Option<u8>, Option<u32>, Option<u32>) {
        let said = Said::by_name(Path::new(name));
        (said.note, said.hardness, said.turn)
    }

    #[test]
    fn names_say_the_note_the_layer_and_the_turn() {
        assert_eq!(said("Grand Piano C3.wav"), (Some(60), None, None));
        assert_eq!(said("piano_F#2_vel3_rr2.flac"), (Some(54), Some(3), Some(2)));
        assert_eq!(said("Bb1-ff.wav"), (Some(46), Some(8), None));
        assert_eq!(said("Rhodes As4 v12.wav"), (Some(82), Some(12), None));
        assert_eq!(said("Sub C-1.wav"), (Some(12), None, None));
        for other in ["Kick 01.wav", "Bass Loop 120.wav", "A Day.wav", "Cab.wav", "808.wav"] {
            assert_eq!(said(other), (None, None, None), "{other}");
        }
    }

    #[test]
    fn files_with_notes_share_the_keys_out_between_them() {
        let files = ["P C2 v1.wav", "P C2 v2.wav", "P C3 v1 rr1.wav", "P C3 v1 rr2.wav", "P C3 v2.wav", "P E3.wav"].map(|n| Said::by_name(Path::new(n))).to_vec();
        let zones = Sampler::default().lay_out(files, None);
        let of = |note: u8| zones.iter().filter(|z| z.root == note).collect::<Vec<_>>();
        assert_eq!((of(48)[0].keys, of(60)[0].keys, of(64)[0].keys), ([0, 54], [55, 62], [63, 127]), "every key has one, the nearest");
        assert_eq!((of(48)[0].velocities, of(48)[1].velocities), ([1, 63], [64, 127]));
        assert_eq!(of(60).iter().map(|z| (z.velocities, z.robin)).collect::<Vec<_>>(), [([1, 63], 1), ([1, 63], 1), ([64, 127], 0)]);
        assert_eq!(of(64)[0].velocities, [1, 127]);
    }

    #[test]
    fn files_without_notes_get_a_key_each_and_one_alone_gets_them_all() {
        let mut sampler = Sampler::default();
        let one = |name: &str| vec![Said::by_name(Path::new(name))];
        let alone = sampler.lay_out(one("Vox.wav"), None);
        assert_eq!((alone[0].root, alone[0].keys), (60, [0, 127]));
        let drums = sampler.lay_out(["Kick.wav", "Snare.wav"].iter().flat_map(|n| one(n)).collect(), None);
        assert_eq!(drums.iter().map(|z| (z.root, z.keys)).collect::<Vec<_>>(), [(36, [36, 36]), (37, [37, 37])]);
        let ids = sampler.add(drums);
        assert_eq!(sampler.lay_out(one("Hat.wav"), None)[0].keys, [38, 38], "after those there are");
        assert_eq!(ids.len(), 2);
        assert!(ids[0] != ids[1] && sampler.zone(ids[1]).is_some());
    }

    #[test]
    fn fading_zones_are_as_loud_across_the_overlap() {
        let low = Zone { keys: [0, 64], key_fade: [0, 9], ..Zone::default() };
        let high = Zone { keys: [55, 127], key_fade: [9, 0], ..Zone::default() };
        for key in 50..70 {
            let power = low.level(key, 1.0).powi(2) + high.level(key, 1.0).powi(2);
            assert!((power - 1.0).abs() < 0.11, "key {key}: {power:.3}");
        }
        assert_eq!((low.level(65, 1.0), high.level(54, 1.0)), (0.0, 0.0));
    }

    #[test]
    fn a_loop_is_cut_where_it_is_told_to_be() {
        let equal = Slicing { cuts: Cuts::Equal, parts: 4, ..Slicing::default() };
        assert_eq!(equal.slices(2.0, &[]), [[0.0, 0.5], [0.5, 1.0], [1.0, 1.5], [1.5, 2.0]]);
        let hits = Slicing::default();
        assert_eq!(hits.slices(2.0, &[0.01, 0.7]), [[0.01, 0.7], [0.7, 2.0]]);
        assert_eq!(hits.slices(2.0, &[0.5]), [[0.0, 0.5], [0.5, 2.0]], "what is before the first hit is a slice of its own");
        let hand = Slicing { cuts: Cuts::Hand, hand: vec![1.2, 0.3, 0.301, 9.0], first: 126, ..Slicing::default() };
        assert_eq!(hand.slices(2.0, &[]), [[0.0, 0.3], [0.3, 2.0]], "as many as there are keys left");
        let zones = equal.zones(2.0, &[]);
        assert_eq!((zones[2].keys, zones[2].root, zones[2].start, zones[2].end), ([38, 38], 38, 1.0 - LEAD, Some(1.5 - LEAD)));
        assert_eq!((zones[0].start, zones[2].start, zones[3].end), (-LEAD, zones[1].end.unwrap(), Some(2.0)), "each from where the one before it ends");
    }

    #[test]
    fn a_zone_is_brought_into_what_it_may_be() {
        let mut zone = Zone { keys: [90, 40], key_fade: [80, 3], velocities: [0, 200], gain: 90.0, start: 2.0, end: Some(1.0), loop_start: -1.0, ..Zone::default() };
        zone.tidy();
        assert_eq!((zone.keys, zone.key_fade, zone.velocities, zone.gain, zone.start, zone.end, zone.loop_start), ([40, 90], [50, 3], [1, 127], 48.0, 2.0, Some(2.0), 0.0));
    }
}
