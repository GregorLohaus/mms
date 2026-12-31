pub mod acid;
pub mod amp;
pub mod arp;
pub mod auto_filter;
pub mod bands;
pub mod beat_repeat;
#[cfg(all(windows, feature = "asio"))]
mod asio;
mod body;
pub mod crew;
mod sink;
mod cabinet;
mod chord;
mod chorus;
pub mod convolve;
pub mod delay;
pub mod distortion;
pub mod drum;
pub mod drum_machine;
pub mod draw;
pub mod script;
mod audio_script;
pub mod instrument_script;
mod sources;
pub mod noted;
pub mod dsp;
pub mod dynamic_eq;
pub mod de_esser;
pub mod dynamics;
pub mod echo_line;
pub mod eq;
mod expression;
pub mod filter;
pub mod filter_bank;
mod follower;
pub mod harmonizer;
pub mod freeze;
pub mod grains;
mod held;
pub mod humanize;
pub mod hysteresis;
pub mod lfo;
pub mod phaser;
mod denormal;
pub mod ears;
pub mod heard;
pub mod frequency_shifter;
mod hilbert;
pub mod fm;
pub mod gate;
pub mod input;
mod outputs;
mod capture;
#[cfg(target_os = "linux")]
mod programs;
#[cfg(windows)]
#[path = "programs_win.rs"]
mod programs;
#[cfg(target_os = "macos")]
#[path = "programs_mac.rs"]
mod programs;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
#[path = "no_programs.rs"]
mod programs;
mod device;
pub mod ready;
#[cfg(target_os = "macos")]
mod system_mac;
pub mod recording;
pub mod kick;
mod layer;
mod line;
mod makeup;
pub mod melody;
pub mod meter;
pub mod modal;
mod note_echo;
pub mod note_fx;
pub mod offline;
mod on_note;
pub mod organ;
pub mod oversample;
pub mod pitch_correct;
pub mod pitch_shifter;
pub mod psola;
pub mod retune;
pub mod reverb;
mod render;
pub mod rest;
pub mod root;
pub mod rotary;
pub mod sample;
pub mod sampler;
pub mod saturator;
pub mod scope;
pub mod shaper;
pub mod shaping;
pub mod shift;
mod snapshot;
pub mod standing;
mod split;
pub mod stereo;
pub mod strings;
mod strum;
pub mod voices;
pub mod wow;
mod wind_body;
pub mod winds;
pub mod synth;
mod tap;
mod tape;
mod thiran;
pub mod time;
mod tone_stack;
pub mod transient;
mod tube;
pub mod utility;
pub mod velocity;
pub mod vocoder;
pub use snapshot::Snapshot;
pub mod stft;
pub mod stretch;
#[cfg(test)]
mod audition;
#[cfg(test)]
pub mod measure;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, HostId, SampleFormat, SizedSample};

use crate::model::{Project, Uid};
use crate::plugin::{Plugins, Waker};
use render::Renderer;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum LiveEvent {
    Note { channel: u8, pitch: u8, velocity: f32 },
    Control { channel: u8, controller: u8, value: u8 },
    Bend { channel: u8, value: u16 },
    Pressure { channel: u8, value: u8 },
}

impl LiveEvent {
    pub fn parse(message: &[u8]) -> Option<Self> {
        let status = *message.first()? & 0xF0;
        let channel = message[0] & 15;
        let a = message.get(1).copied().unwrap_or(0) & 0x7F;
        let b = message.get(2).copied().unwrap_or(0) & 0x7F;
        Some(match status {
            0x90 if b > 0 => LiveEvent::Note { channel, pitch: a, velocity: b as f32 / 127.0 },
            0x80 | 0x90 => LiveEvent::Note { channel, pitch: a, velocity: 0.0 },
            0xB0 => LiveEvent::Control { channel, controller: a, value: b },
            0xD0 => LiveEvent::Pressure { channel, value: a },
            0xE0 => LiveEvent::Bend { channel, value: ((b as u16) << 7) | a as u16 },
            _ => return None,
        })
    }

    pub fn channel(self) -> u8 {
        match self {
            LiveEvent::Note { channel, .. } | LiveEvent::Control { channel, .. } | LiveEvent::Bend { channel, .. } | LiveEvent::Pressure { channel, .. } => channel,
        }
    }

    /// The same event on channel 0, for keyboards that aren't treated as MPE.
    pub fn omni(self) -> Self {
        match self {
            LiveEvent::Note { pitch, velocity, .. } => LiveEvent::Note { channel: 0, pitch, velocity },
            LiveEvent::Control { controller, value, .. } => LiveEvent::Control { channel: 0, controller, value },
            LiveEvent::Bend { value, .. } => LiveEvent::Bend { channel: 0, value },
            LiveEvent::Pressure { value, .. } => LiveEvent::Pressure { channel: 0, value },
        }
    }

    pub fn message(self) -> [u8; 3] {
        let ch = self.channel() & 15;
        match self {
            LiveEvent::Note { pitch, velocity, .. } if velocity > 0.0 => [0x90 | ch, pitch & 127, ((velocity * 127.0).round() as u8).clamp(1, 127)],
            LiveEvent::Note { pitch, .. } => [0x80 | ch, pitch & 127, 0],
            LiveEvent::Control { controller, value, .. } => [0xB0 | ch, controller & 127, value & 127],
            LiveEvent::Pressure { value, .. } => [0xD0 | ch, value & 127, 0],
            LiveEvent::Bend { value, .. } => [0xE0 | ch, (value & 127) as u8, ((value >> 7) & 127) as u8],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Played {
    pub track: Uid,
    pub pitch: u8,
    pub velocity: f32,
    pub beat: f64,
    /// How often the loop had come round when it was played, counted since the engine started.
    pub lap: u32,
    pub playing: bool,
    /// Set for MPE expression of the held note `pitch` (semitones of bend, or pressure or timbre
    /// from 0 to 1); `velocity` is unused then.
    pub expression: Option<(crate::model::ExpressionKind, f32)>,
}

#[derive(Clone, Default)]
pub struct LiveSender(Arc<Mutex<Option<rtrb::Producer<LiveEvent>>>>);

impl LiveSender {
    pub fn send(&self, event: LiveEvent) -> bool {
        match self.0.lock() {
            Ok(mut slot) => slot.as_mut().is_some_and(|p| p.push(event).is_ok()),
            Err(_) => false,
        }
    }
}

pub enum Command {
    Play { count_in: f64 },
    Pause,
    LiveTarget(Option<Uid>),
    Seek { beat: f64, seq: u64 },
    Snapshot(Box<Snapshot>),
    Halt,
    /// Plays a file being previewed, looping every `frames` frames (silent past the end of
    /// `buffer`): from a frame of it, or from its start on the song's next beat when `sync` and
    /// the song is playing. It plays at the preview's volume (`Shared::preview_gain`).
    PreviewLoop { buffer: Arc<crate::audio_data::AudioBuffer>, frames: usize, from: usize, sync: bool },
    PreviewStop,
    /// What an input device (or the system's sound) brings in from now on; None for nothing.
    DeviceInput(Option<Box<input::Reader>>),
    SystemInput(Option<Box<input::Reader>>),
    /// What a program plays, into one of the places for them.
    ProgramInput(usize, Option<(crate::model::Playing, Box<input::Reader>)>),
}

type Family = Option<(Vec<u32>, Vec<String>)>;

type Taken = (crate::model::Playing, Vec<u32>, programs::Capture, input::Silence);

#[cfg_attr(not(any(target_os = "linux", target_os = "macos", windows)), allow(dead_code))]
pub enum Whose {
    Named(String),
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Family { pids: Vec<u32>, names: Vec<String> },
    All,
}

/// How many programs tracks can take from at once, each alone.
pub const PROGRAMS: usize = 4;

pub struct Meter {
    pub id: Uid,
    pub peak: [f32; 2],
}

/// How many probes the app keeps per device for scopes.
pub const PROBE_HISTORY: usize = 2048;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Probe {
    /// The level it goes by: its key's, or what it hears of its input; a de-esser's, its band's
    /// against what is under it.
    pub key: f32,
    pub input: f32,
    pub output: f32,
    /// The furthest it turned down.
    pub gain: f32,
    /// The least it did, where its gain follows a waveform: a ducker's in Ring Mod with no
    /// lookahead. 0 elsewhere.
    pub most: f32,
    /// Per-band gain for multiband effects (low, mid, high).
    pub bands: [f32; 3],
    /// Where an effect's own slow wave is, from 0 to 1: a chorus's. How far along its curve a ducker is, 0
    /// at rest.
    pub phase: f32,
    /// Which of its turns that is, for a wave with something random in each.
    pub turn: i64,
    /// Where an effect's sweep is on each side, in Hz: a phaser's, a filter's cutoff; how far a frequency shifter moves it.
    pub swept: [f32; 2],
    /// Where a rotary speaker's horn and its drum are round their turns, from 0 (facing the front) to 1.
    pub turns: [f32; 2],
    /// A compressor's automatic makeup now, in dB; none with its makeup set by hand.
    pub makeup: Option<f32>,
    /// Where each of a Harmonizer's voices is, as MIDI note numbers between notes (0 for one that is
    /// silent, or on no pitch).
    pub voices: [f32; crate::model::harmonizer::COUNT],
    /// A Pitch Correct's pitch found, what it made of it and the note it pulls to, as MIDI note
    /// numbers between notes (0 where there is no pitch).
    pub pitch: [f32; 3],
    /// How far what a Freeze holds is in, from 0 to 1.
    pub held: f32,
    /// How far each of a Dynamic EQ's bands has moved its gain, and how loud it hears its part, in dB.
    pub moving: [[f32; 2]; crate::model::dynamic_eq::BANDS],
    /// Where in the song, as written, what comes out of a Beat Repeat is, and what it is repeating was
    /// caught; none while it repeats nothing.
    pub beat: f64,
    pub caught: Option<f64>,
}

/// How many devices can have their sound or notes copied out at once, for their editors.
pub const TAPS: usize = 8;

/// A sample of what a device takes in and one of what it gives out, both sides of each.
pub struct Tapped {
    pub device: Uid,
    pub input: [f32; 2],
    pub output: [f32; 2],
    /// Where in the song, as written, the two are; none with it stopped.
    pub at: Option<[f64; 2]>,
}

/// A device's recent input and output, both sides of each, while it hears anything.
#[derive(Default)]
pub struct Tap {
    pub input: std::collections::VecDeque<[f32; 2]>,
    pub output: std::collections::VecDeque<[f32; 2]>,
    /// When it last got any.
    pub heard: Option<std::time::Instant>,
    /// The same over a stretch of the song that repeats, where its editor asks for one.
    pub round: scope::Round,
}

#[derive(Default)]
pub struct Shared {
    /// The Scope panel's window in beats (as f64 bits), 0 while no panel shows it, and how many
    /// stretches it draws.
    scope_window: AtomicU64,
    scope_buckets: AtomicU32,
    /// The devices whose input and output (or notes) the renderer copies out, by id; 0 is none.
    taps: [AtomicU64; TAPS],
    /// The track (the master included) whose sound the renderer copies out for the Meters panel,
    /// by id; 0 while no panel shows it.
    metered: AtomicU64,
    playhead: AtomicU64,
    /// The output frame coming out of the speakers now, where the playhead is.
    sounding: AtomicU64,
    seq: AtomicU64,
    load: AtomicU32,
    xruns: AtomicU64,
    halted: std::sync::atomic::AtomicBool,
    lap: AtomicU32,
    counting: std::sync::atomic::AtomicBool,
    /// How long the device takes to play what it is given, in samples, as its driver reports.
    output_delay: AtomicU64,
    /// Where the preview loop is, in its frames; below 0 while it waits for the next beat.
    preview_frame: std::sync::atomic::AtomicI64,
    /// The most times faster than the output built-in devices may run, as the settings ask.
    oversample: Oversample,
    /// How loud the file preview plays, as a gain (f32 bits), which it glides to while playing.
    preview_gain: PreviewGain,
    /// Recording: what comes in is handed over to be written, and Auto monitoring lets it through.
    recording: std::sync::atomic::AtomicBool,
    heard_turn: AtomicU64,
    heard_beat: AtomicU64,
    heard_at: AtomicU64,
}

/// A gain for `Shared::preview_gain`, unity until the settings say otherwise.
struct PreviewGain(AtomicU32);

impl Default for PreviewGain {
    fn default() -> Self {
        Self(1f32.to_bits().into())
    }
}

/// A factor for `Context::oversample`, the most there is until the settings say otherwise.
struct Oversample(std::sync::atomic::AtomicUsize);

impl Default for Oversample {
    fn default() -> Self {
        Self(crate::config::Oversampling::default().factor().into())
    }
}

impl Shared {
    pub(crate) fn oversample(&self) -> usize {
        self.oversample.0.load(Ordering::Relaxed)
    }

    pub(crate) fn set_oversample(&self, oversampling: crate::config::Oversampling) {
        self.oversample.0.store(oversampling.factor(), Ordering::Relaxed);
    }

    pub(crate) fn preview_gain(&self) -> f32 {
        f32::from_bits(self.preview_gain.0.load(Ordering::Relaxed))
    }

    /// Whether the Meters panel is to have `track`'s sound.
    pub(crate) fn metered(&self, track: Uid) -> bool {
        self.metered.load(Ordering::Relaxed) == track.0
    }

    pub(crate) fn tapped(&self, device: Uid) -> bool {
        self.taps.iter().any(|t| t.load(Ordering::Relaxed) == device.0)
    }

    pub(crate) fn tell_heard(&self, beat: f64, at: std::time::Instant) {
        let turn = self.heard_turn.load(Ordering::Relaxed);
        self.heard_turn.store(turn + 1, Ordering::Relaxed);
        std::sync::atomic::fence(Ordering::Release);
        self.heard_beat.store(beat.to_bits(), Ordering::Relaxed);
        self.heard_at.store(input::nanos(at), Ordering::Relaxed);
        self.heard_turn.store(turn + 2, Ordering::Release);
    }

    fn heard(&self) -> Option<(f64, std::time::Instant)> {
        for _ in 0..64 {
            let turn = self.heard_turn.load(Ordering::Acquire);
            if turn % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let (beat, at) = (self.heard_beat.load(Ordering::Relaxed), self.heard_at.load(Ordering::Relaxed));
            std::sync::atomic::fence(Ordering::Acquire);
            if self.heard_turn.load(Ordering::Relaxed) == turn {
                return (turn > 0).then(|| (f64::from_bits(beat), input::instant(at)));
            }
        }
        None
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BufferSize {
    Default,
    Fixed(u32),
}

impl BufferSize {
    pub const OPTIONS: [BufferSize; 7] = [
        BufferSize::Default,
        BufferSize::Fixed(64),
        BufferSize::Fixed(128),
        BufferSize::Fixed(256),
        BufferSize::Fixed(512),
        BufferSize::Fixed(1024),
        BufferSize::Fixed(2048),
    ];

    pub fn label(self) -> String {
        match self {
            BufferSize::Default => "Default".into(),
            BufferSize::Fixed(n) => format!("{n} samples"),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    pub host: Option<HostId>,
    pub device: Option<String>,
    pub buffer: BufferSize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            host: None,
            device: None,
            buffer: BufferSize::Default,
        }
    }
}

impl Settings {
    /// As they were last set, in what mms keeps. A host that isn't there, as ASIO in an mms without it, is as none.
    pub fn kept(config: &crate::config::Settings) -> Self {
        let named = |name: &String| available_hosts().into_iter().find(|h| host_name(*h).eq_ignore_ascii_case(name));
        let host = config.audio_host.as_ref().map(named);
        Self {
            // A device of a host that isn't there isn't there either.
            device: config.audio_output.clone().filter(|_| host != Some(None)),
            host: host.flatten(),
            buffer: config.audio_buffer.map_or(BufferSize::Default, BufferSize::Fixed),
        }
    }

    /// Notes them in what mms keeps.
    pub fn keep_in(&self, config: &mut crate::config::Settings) {
        config.audio_host = self.host.map(|h| host_name(h).into());
        config.audio_output = self.device.clone();
        config.audio_buffer = match self.buffer {
            BufferSize::Fixed(n) => Some(n),
            BufferSize::Default => None,
        };
    }
}

#[derive(Clone, Default)]
pub struct Status {
    pub host: String,
    pub device: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub format: String,
    pub buffer: Option<u32>,
}

/// The stream that plays, for as long as it is kept.
enum Playing {
    Cpal { _stream: cpal::Stream },
    #[cfg(all(windows, feature = "asio"))]
    Asio { _stream: asio::Stream },
}

/// The engine's ends of a stream, which itself is with the drivers (`device`).
struct Running {
    /// The ASIO driver's own inputs, which are the only ones there are while it plays.
    #[cfg(all(windows, feature = "asio"))]
    inputs: Option<asio::Inputs>,
    commands: rtrb::Producer<Command>,
    garbage: rtrb::Consumer<Box<Snapshot>>,
    meters: rtrb::Consumer<Meter>,
    played: rtrb::Consumer<Played>,
    scope: rtrb::Consumer<[f32; 2]>,
    scopes: rtrb::Consumer<scope::Point>,
    metered: rtrb::Consumer<[f32; 2]>,
    probes: rtrb::Consumer<(Uid, Probe)>,
    rests: rtrb::Consumer<(Uid, bool)>,
    taps: rtrb::Consumer<Tapped>,
    grains: rtrb::Consumer<(Uid, usize, grains::GrainView)>,
    /// What the Audio modulators and the Visualizers heard.
    heard: ears::Reported,
    bands: rtrb::Consumer<(Uid, vocoder::BandView)>,
    flows: rtrb::Consumer<(Uid, note_fx::Seen)>,
    sample_rate: f32,
    /// Writes what is recorded to files.
    writer: recording::Writer,
    /// Input readers the audio thread let go of.
    readers: rtrb::Consumer<Box<input::Reader>>,
}

/// What the engine has of a stream once it plays.
pub struct Opened {
    running: Running,
    status: Status,
    live: rtrb::Producer<LiveEvent>,
}

/// What opening one takes from the engine.
struct Parts {
    shared: Arc<Shared>,
    stream_error: Arc<Mutex<Option<String>>>,
    #[cfg_attr(not(all(windows, feature = "asio")), allow(dead_code))]
    reset: Arc<std::sync::atomic::AtomicBool>,
    waker: Waker,
    target: Option<Uid>,
}

/// What tracks record and monitor, as open.
#[derive(Default)]
struct Capture {
    device: Option<(Box<dyn std::any::Any>, capture::Opened, input::Silence)>,
    system: Option<(capture::System, input::Silence)>,
    /// Why the device or the system's sound couldn't be opened: not tried again until the settings
    /// change or the engine starts again.
    device_error: Option<String>,
    system_error: Option<String>,
    /// The device that would be opened and its channels, and whether the system's sound can be
    /// had: found out once, for a track's choice of input.
    probed: Option<Result<(String, u16), String>>,
    system_probed: Option<Result<(), String>>,
    /// The programs tracks take from, each in its place, and why one couldn't be opened.
    programs: [Option<Taken>; PROGRAMS],
    program_errors: HashMap<crate::model::Playing, (String, std::time::Instant)>,
}

/// What a track's input can be, as the settings and the system have it.
#[derive(Clone, Debug, PartialEq)]
pub struct Inputs {
    /// The input device, or why there is none.
    pub device: Option<String>,
    pub channels: u16,
    /// Whether it is open now (a track takes from it), and why it couldn't be.
    pub open: bool,
    pub error: Option<String>,
    /// Whether the system's sound can be had, or why not.
    pub system: Result<(), String>,
    pub system_open: bool,
    /// Whether what is open has brought only digital silence: the system not letting mms hear it,
    /// or nothing to hear.
    pub silent: bool,
    pub system_silent: bool,
    /// The programs that play now, each of which a track can take alone.
    pub programs: Vec<String>,
    pub program_error: Option<String>,
    pub video: crate::screen::Offered,
}

/// Which input a track records from, and its channels there (see `recording::Spec`).
pub fn record_source(track: &crate::model::Track) -> Option<(recording::Input, (usize, usize), bool)> {
    use crate::model::TrackInput;
    use recording::Input;
    match track.input {
        TrackInput::None => None,
        TrackInput::Mono(c) => Some((Input::Device, (c.into(), c.into()), true)),
        TrackInput::Stereo(c) => Some((Input::Device, (c.into(), usize::from(c) + 1), false)),
        TrackInput::System => Some((Input::System, (0, 1), false)),
        TrackInput::Program(_) | TrackInput::Screen(_) | TrackInput::Screens | TrackInput::Window(_) => Some((Input::Program(track.input.playing()?), (0, 1), false)),
        TrackInput::Source(_) => Some((Input::Inside(track.id), (0, 1), false)),
    }
}

pub struct AudioEngine {
    running: Option<Running>,
    shared: Arc<Shared>,
    stream_error: Arc<Mutex<Option<String>>>,
    /// The driver wants the stream opened again.
    reset: Arc<std::sync::atomic::AtomicBool>,
    /// When it last was for that, so that a driver that never has enough isn't followed forever.
    reset_at: Option<std::time::Instant>,
    /// Where devices are opened, and what plays is.
    drivers: device::Drivers,
    /// Which opening is awaited, while one is.
    opening: Option<u64>,
    /// Whether one has come since last asked (`take_arrived`).
    arrived: bool,
    /// The devices of the hosts asked about, none for one that is being asked.
    listed: HashMap<HostId, Option<device::Devices>>,
    /// Has the app draw again, and so see to what the driver says.
    waker: Waker,
    known: snapshot::Known,
    regions: HashSet<snapshot::RegionKey>,
    /// What the snapshot playing was built from: the project, looping, the media generation, the
    /// silenced tracks and which plugins run in their own process.
    synced: Option<(Project, bool, u64, snapshot::Silent, Vec<String>)>,
    /// Each track's latency as of the last snapshot: its own plugins', and how long it is held
    /// back to line up with slower tracks; in samples.
    pub latency: HashMap<Uid, (u32, u32)>,
    /// How late the whole mix is, in samples.
    pub mix_latency: u32,
    seq: u64,
    live: LiveSender,
    /// Whether the engine counts its frames from nothing since what was heard was last taken in.
    restarted: bool,
    target: Option<Uid>,
    pub silent: snapshot::Silent,
    pub settings: Settings,
    pub status: Option<Status>,
    pub error: Option<String>,
    pub meters: HashMap<Uid, [f32; 2]>,
    pub plugins: Plugins,
    /// The input device the settings ask for: None for the output device's own inputs when it has
    /// them, else the system's default.
    input_device: Option<String>,
    capture: Capture,
    /// What finds the programs that play and opens what one plays: started once it is asked for.
    programs: Option<Result<programs::Programs, String>>,
}

pub fn host_name(id: HostId) -> &'static str {
    id.name()
}

pub fn available_hosts() -> Vec<HostId> {
    cpal::available_hosts()
}

/// The host used where the settings name none, among `hosts`: the system's own.
pub fn automatic_host(hosts: &[HostId]) -> Option<HostId> {
    hosts.iter().copied().find(|h| !capture::one_at_a_time(Some(*h)))
}

pub use capture::silence_hint;

fn output_devices(host: HostId) -> Vec<String> {
    cpal::host_from_id(host)
        .ok()
        .and_then(|h| h.output_devices().ok())
        .map(|devices| devices.map(|d| d.to_string()).collect())
        .unwrap_or_default()
}

impl AudioEngine {
    pub fn new(waker: Waker) -> Self {
        let mut engine = Self {
            plugins: Plugins::new(waker.clone()),
            drivers: device::Drivers::new(waker.clone()),
            opening: None,
            arrived: false,
            listed: HashMap::new(),
            waker,
            reset: Default::default(),
            reset_at: None,
            running: None,
            shared: Arc::new(Shared::default()),
            stream_error: Arc::new(Mutex::new(None)),
            known: Default::default(),
            regions: HashSet::new(),
            synced: None,
            latency: HashMap::new(),
            mix_latency: 0,
            seq: 0,
            restarted: false,
            live: LiveSender::default(),
            target: None,
            silent: None,
            settings: Settings::kept(&crate::config::settings()),
            status: None,
            error: None,
            meters: HashMap::new(),
            input_device: crate::config::settings().audio_input,
            capture: Capture::default(),
            programs: None,
        };
        engine.set_oversampling(crate::config::settings().oversampling);
        engine.set_preview_volume(crate::config::settings().preview_volume);
        engine.restart();
        engine
    }

    /// The devices of `host` there are to play on, and to record from. None while they are being looked for.
    pub fn devices(&mut self, host: HostId) -> Option<&device::Devices> {
        if !self.listed.contains_key(&host) {
            self.listed.insert(host, None);
            self.drivers.list(host);
            self.take_news();
        }
        self.listed.get(&host)?.as_ref()
    }

    /// Looks for them again.
    pub fn rescan_devices(&mut self) {
        // Not one that is being looked for.
        self.listed.retain(|_, devices| devices.is_none());
        self.rescan_inputs();
    }

    /// Whether the driver chosen has a window of its own, in which its devices and buffer are set.
    pub fn has_panel(&self) -> bool {
        capture::one_at_a_time(self.settings.host)
    }

    /// Opens that window. What is changed there the driver tells of itself, or Restart takes up.
    pub fn show_panel(&mut self) {
        #[cfg(all(windows, feature = "asio"))]
        self.drivers.show_panel(self.settings.device.clone());
    }

    /// Takes in what the drivers' thread has to say.
    fn take_news(&mut self) {
        for news in self.drivers.take_news() {
            match news {
                device::News::Opened(ticket, opened) if self.opening == Some(ticket) => {
                    self.opening = None;
                    match opened {
                        Ok(opened) => self.begin(*opened),
                        Err(e) => self.error = Some(e),
                    }
                }
                // Another has been asked for since.
                device::News::Opened(..) => {}
                device::News::Listed(host, devices) => {
                    self.listed.insert(host, Some(devices));
                }
                #[cfg(all(windows, feature = "asio"))]
                device::News::NoPanel(e) => self.error = Some(e),
            }
        }
    }

    /// Plays on what was opened.
    fn begin(&mut self, Opened { running, status, live }: Opened) {
        self.running = Some(running);
        self.status = Some(status);
        self.error = None;
        self.restarted = true;
        self.arrived = true;
        if let Ok(mut slot) = self.live.0.lock() {
            *slot = Some(live);
        }
    }

    /// Whether a device was opened since last asked: it is to be told where the song is, and to go on with it.
    pub fn take_arrived(&mut self) -> bool {
        self.take_news();
        std::mem::take(&mut self.arrived)
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Whether what is to play is still being opened.
    pub fn is_opening(&self) -> bool {
        self.opening.is_some()
    }

    pub fn load(&self) -> f32 {
        f32::from_bits(self.shared.load.load(Ordering::Relaxed))
    }

    pub fn xruns(&self) -> u64 {
        self.shared.xruns.load(Ordering::Relaxed)
    }

    /// Ends what plays. The plugins' processors are back here and gone after it, whenever the driver has let go
    /// of the rest.
    fn halt(&mut self) {
        let Some(mut running) = self.running.take() else { return };
        self.shared.halted.store(false, Ordering::Release);
        let mut halted = running.commands.push(Command::Halt).is_ok();
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        while halted && !self.shared.halted.load(Ordering::Acquire) {
            halted = std::time::Instant::now() < deadline;
            std::thread::sleep(Duration::from_millis(2));
        }
        while let Ok(old) = running.garbage.pop() {
            drop(old);
        }
        if !halted {
            // It has them still, and is to be gone before they are touched.
            self.drivers.close();
            self.drivers.settle();
        }
    }

    pub fn stop(&mut self) {
        self.halt();
        self.drivers.close();
        self.opening = None;
        self.status = None;
        self.capture = Capture::default();
    }

    /// Ends what plays as mms quits; says whether the driver has let go of it, and doesn't hang.
    pub fn end(&mut self) -> bool {
        self.stop();
        self.drivers.settle()
    }

    pub fn resync(&mut self) {
        self.plugins.retry();
        self.synced = None;
    }

    /// Puts the front project's plugins away and starts the engine afresh for the one coming in
    /// front, whose plugins come back in `states`. Says the states of the ones put away.
    pub fn swap_project(&mut self, states: HashMap<Uid, Arc<[u8]>>) -> HashMap<Uid, Arc<[u8]>> {
        let running = self.running.is_some() || self.opening.is_some();
        self.halt();
        let away = self.plugins.unload_all();
        self.plugins.restore(states);
        if running {
            self.restart();
        } else {
            self.known.clear();
            self.regions.clear();
            self.synced = None;
            self.meters.clear();
        }
        away
    }

    /// Opens what the settings say, which plays once it is there (`take_arrived`).
    pub fn restart(&mut self) {
        self.halt();
        self.shared.xruns.store(0, Ordering::Relaxed);
        self.status = None;
        self.plugins.retry();
        self.known.clear();
        self.regions.clear();
        self.synced = None;
        self.meters.clear();
        self.capture = Capture::default();
        self.error = None;
        self.stream_error = Arc::new(Mutex::new(None));
        let parts = Parts { shared: self.shared.clone(), stream_error: self.stream_error.clone(), reset: self.reset.clone(), waker: self.waker.clone(), target: self.target };
        self.opening = Some(self.drivers.open(self.settings.clone(), Box::new(move |settings| open(settings, parts))));
        self.take_news();
    }

    fn send(&mut self, command: Command) -> bool {
        match &mut self.running {
            Some(r) => r.commands.push(command).is_ok(),
            None => false,
        }
    }

    /// Plays `buffer` (at the output's rate) as the file preview, looping every `frames` frames:
    /// from frame `from`, or from its start on the song's next beat when `sync` and the song is
    /// playing.
    pub fn preview_loop(&mut self, buffer: Arc<crate::audio_data::AudioBuffer>, frames: usize, from: usize, sync: bool) {
        self.shared.preview_frame.store(-1, Ordering::Relaxed);
        self.send(Command::PreviewLoop { buffer, frames: frames.max(1), from, sync });
    }

    /// How loud the file preview plays, in dB: at once, also while it plays.
    pub fn set_preview_volume(&self, db: f32) {
        self.shared.preview_gain.0.store((dsp::db_to_gain(db as f64) as f32).to_bits(), Ordering::Relaxed);
    }

    /// Where the preview loop is, in its frames; None while it waits for the next beat.
    pub fn preview_frame(&self) -> Option<u64> {
        u64::try_from(self.shared.preview_frame.load(Ordering::Relaxed)).ok()
    }

    /// The output's sample rate, which preview loops are made at.
    pub fn output_rate(&self) -> Option<u32> {
        self.running.as_ref().map(|r| r.sample_rate as u32)
    }

    pub fn preview_stop(&mut self) {
        self.send(Command::PreviewStop);
    }

    pub fn play(&mut self, count_in: f64) {
        self.send(Command::Play { count_in });
    }

    pub fn live_sender(&self) -> LiveSender {
        self.live.clone()
    }

    pub fn set_live_target(&mut self, target: Option<Uid>) {
        if self.target != target && self.send(Command::LiveTarget(target)) {
            self.target = target;
        }
    }

    pub fn lap(&self) -> u32 {
        self.shared.lap.load(Ordering::Acquire)
    }

    /// How long the device takes to play what it is given, in samples.
    /// How much faster than the output built-in devices may run while playing.
    pub fn set_oversampling(&self, oversampling: crate::config::Oversampling) {
        self.shared.set_oversample(oversampling);
    }

    pub fn output_delay(&self) -> u64 {
        self.shared.output_delay.load(Ordering::Relaxed)
    }

    pub fn counting_in(&self) -> bool {
        self.shared.counting.load(Ordering::Acquire)
    }

    pub fn take_scope(&mut self, out: &mut std::collections::VecDeque<[f32; 2]>, keep: usize) {
        if let Some(running) = &mut self.running {
            while let Ok(s) = running.scope.pop() {
                out.push_back(s);
            }
        }
        while out.len() > keep {
            out.pop_front();
        }
    }

    /// Has the Scope devices' sound kept over a window of `beats` (0 for none: no panel shows it) in
    /// `buckets` stretches.
    pub fn show_scopes(&self, beats: f64, buckets: usize) {
        self.shared.scope_buckets.store(buckets as u32, Ordering::Relaxed);
        self.shared.scope_window.store(beats.to_bits(), Ordering::Relaxed);
    }

    /// The Scope devices' sound since last asked, into `traces`.
    pub fn take_scopes(&mut self, traces: &mut scope::Traces) {
        if let Some(running) = &mut self.running {
            while let Ok(p) = running.scopes.pop() {
                traces.take(p);
            }
        }
    }

    /// Has the sound of `track` (the master too) copied out for the Meters panel, after its fader;
    /// none for nothing.
    pub fn meter(&self, track: Option<Uid>) {
        self.shared.metered.store(track.map_or(0, |t| t.0), Ordering::Relaxed);
    }

    /// The metered track's sound since last asked, appended to `out`.
    pub fn take_metered(&mut self, out: &mut Vec<[f32; 2]>) {
        if let Some(running) = &mut self.running {
            let ready = running.metered.slots();
            if let Ok(chunk) = running.metered.read_chunk(ready) {
                let (a, b) = chunk.as_slices();
                out.extend_from_slice(a);
                out.extend_from_slice(b);
                chunk.commit_all();
            }
        }
    }

    /// Copies out the input and output of these devices (the first `TAPS` of them) while playing.
    pub fn watch(&self, devices: &[Uid]) {
        for (k, slot) in self.shared.taps.iter().enumerate() {
            slot.store(devices.get(k).map_or(0, |d| d.0), Ordering::Relaxed);
        }
    }

    /// Moves the watched devices' sound into `out`, keeping the last `keep` samples of each.
    /// The watched devices' grains since last asked, each oscillator's latest into `out` with
    /// when it came.
    pub fn take_grains(&mut self, out: &mut HashMap<(Uid, usize), (grains::GrainView, std::time::Instant)>) {
        if let Some(running) = &mut self.running {
            while let Ok((id, osc, view)) = running.grains.pop() {
                out.insert((id, osc), (view, std::time::Instant::now()));
            }
        }
    }

    /// The output frame coming out of the speakers now.
    pub fn sounding(&self) -> u64 {
        self.shared.sounding.load(Ordering::Relaxed)
    }

    /// Takes in what the Audio modulators and Visualizers heard since it last was and what the films
    /// played as samples show, and gives how loud the loudest of it was, in dB; None if there was
    /// nothing. A film just struck is louder than anything, one that plays on as quiet as silence.
    pub fn take_heard(&mut self, out: &mut heard::Heard) -> Option<f32> {
        let running = self.running.as_mut()?;
        if std::mem::take(&mut self.restarted) {
            out.restart(running.sample_rate as f64);
        }
        let mut loudest: Option<f32> = None;
        let mut hear = |db: f32| loudest = Some(loudest.map_or(db, |l| l.max(db)));
        while let Ok(level) = running.heard.levels.pop() {
            hear(level.level);
            out.level(level);
        }
        while let Ok(sound) = running.heard.sounds.pop() {
            hear(20.0 * sound.sides.iter().flatten().fold(1e-6f32, |m, s| m.max(s.abs())).log10());
            out.sound(&sound);
        }
        while let Ok(shot) = running.heard.shots.pop() {
            hear(if out.shot(shot) { f32::INFINITY } else { ears::SILENCE as f32 });
        }
        loudest
    }

    /// The watched effects' bands since last asked, each one's latest into `out` with when it came.
    pub fn take_bands(&mut self, out: &mut HashMap<Uid, (vocoder::BandView, std::time::Instant)>) {
        if let Some(running) = &mut self.running {
            while let Ok((id, view)) = running.bands.pop() {
                out.insert(id, (view, std::time::Instant::now()));
            }
        }
    }

    /// What went through the watched note effects since last asked, into the pictures of them in `out`.
    pub fn take_flows(&mut self, out: &mut HashMap<Uid, note_fx::Flow>) {
        if let Some(running) = &mut self.running {
            // Not asked for a while, as when the window is hidden, there was no room for the rest: what
            // is known of the notes is out of date, one that has ended still sounding among them.
            if running.flows.slots() == running.flows.buffer().capacity() {
                out.clear();
            }
            while let Ok((id, seen)) = running.flows.pop() {
                out.entry(id).or_default().take(seen);
            }
        }
    }

    pub fn take_taps(&mut self, out: &mut HashMap<Uid, Tap>, keep: usize) {
        if let Some(running) = &mut self.running {
            while let Ok(Tapped { device, input, output, at }) = running.taps.pop() {
                let tap = out.entry(device).or_default();
                if let Some(at) = at {
                    tap.round.take(at, [input, output]);
                }
                tap.input.push_back(input);
                tap.output.push_back(output);
                tap.heard = Some(std::time::Instant::now());
            }
        }
        for tap in out.values_mut() {
            for side in [&mut tap.input, &mut tap.output] {
                let extra = side.len().saturating_sub(keep);
                side.drain(..extra);
            }
        }
    }

    pub fn running_rate(&self) -> Option<f32> {
        self.running.as_ref().map(|r| r.sample_rate)
    }

    /// Brings `out`, the devices that rest, up to date, and says whether that changed it: nothing goes
    /// into them and nothing is left in them to be heard, so they aren't run (`rest`).
    pub fn take_rests(&mut self, out: &mut HashSet<Uid>) -> bool {
        let Some(running) = &mut self.running else {
            let any = !out.is_empty();
            out.clear();
            return any;
        };
        let mut changed = false;
        while let Ok((id, resting)) = running.rests.pop() {
            changed |= if resting { out.insert(id) } else { out.remove(&id) };
        }
        changed
    }

    /// Takes the probes the devices sent, counting them in `seen` and noting in `heard` when each
    /// device last sent one.
    pub fn take_probes(&mut self, out: &mut HashMap<Uid, std::collections::VecDeque<Probe>>, seen: &mut HashMap<Uid, u64>, heard: &mut HashMap<Uid, std::time::Instant>, keep: usize) {
        if let Some(running) = &mut self.running {
            let now = std::time::Instant::now();
            while let Ok((id, p)) = running.probes.pop() {
                out.entry(id).or_default().push_back(p);
                *seen.entry(id).or_default() += 1;
                heard.insert(id, now);
            }
        }
        for history in out.values_mut() {
            while history.len() > keep {
                history.pop_front();
            }
        }
    }

    pub fn take_played(&mut self) -> Vec<Played> {
        let mut out = Vec::new();
        if let Some(running) = &mut self.running {
            while let Ok(p) = running.played.pop() {
                out.push(p);
            }
        }
        out
    }

    pub fn pause(&mut self) {
        self.send(Command::Pause);
    }

    pub fn seek(&mut self, beat: f64) {
        self.seq += 1;
        let seq = self.seq;
        self.send(Command::Seek { beat, seq });
    }

    pub fn playhead(&self) -> Option<f64> {
        if self.running.is_none() || self.shared.seq.load(Ordering::Acquire) != self.seq {
            return None;
        }
        Some(f64::from_bits(self.shared.playhead.load(Ordering::Relaxed)))
    }

    pub fn heard(&self) -> Option<(f64, std::time::Instant)> {
        if self.running.is_none() || self.shared.seq.load(Ordering::Acquire) != self.seq {
            return None;
        }
        self.shared.heard()
    }

    /// The input device the settings ask for (None: the output device's own inputs, else the
    /// system's default), opened afresh when a track takes from it.
    pub fn set_input_device(&mut self, name: Option<String>) {
        self.input_device = name;
        self.close_device();
        self.capture.device_error = None;
        self.capture.probed = None;
    }

    pub fn input_device(&self) -> Option<&str> {
        self.input_device.as_deref()
    }

    /// Looks for the input device and the system's sound again.
    pub fn rescan_inputs(&mut self) {
        self.capture.probed = None;
        self.capture.system_probed = None;
        self.capture.device_error = None;
        self.capture.system_error = None;
    }

    fn close_device(&mut self) {
        if self.capture.device.is_some() && self.send(Command::DeviceInput(None)) {
            self.capture.device = None;
        }
    }

    /// What a track's input can be here.
    pub fn inputs(&mut self) -> Inputs {
        let host = self.settings.host;
        let output = self.settings.device.clone();
        let wanted = self.input_device.clone();
        // An ASIO driver is asked by its own thread alone, which has said it all.
        let only = capture::one_at_a_time(host).then(|| self.driver_inputs());
        let probed = only.unwrap_or_else(|| self.capture.probed.get_or_insert_with(|| capture::probe(host, wanted.as_deref(), output.as_deref())).clone());
        let system = self.capture.system_probed.get_or_insert_with(|| capture::system_available(host)).clone();
        let open = self.capture.device.as_ref().map(|(_, o, _)| (o.name.clone(), o.channels));
        let silent = self.capture.device.as_ref().is_some_and(|(_, _, s)| s.only());
        let (system_open, system_silent) = (self.capture.system.is_some(), self.capture.system.as_ref().is_some_and(|(_, s)| s.only()));
        let (device, channels) = match (open.clone(), probed) {
            (Some((name, channels)), _) | (None, Ok((name, channels))) => (Some(name), channels),
            (None, Err(e)) => {
                let (programs, program_error) = self.programs_playing();
                return Inputs { device: None, channels: 0, open: false, error: Some(e), system, system_open, silent, system_silent, programs, program_error, video: Default::default() };
            }
        };
        let (programs, program_error) = self.programs_playing();
        Inputs {
            device,
            channels,
            open: open.is_some(),
            error: self.capture.device_error.clone(),
            system: self.capture.system_error.clone().map_or(system, Err),
            system_open,
            silent,
            system_silent,
            programs,
            program_error,
            video: Default::default(),
        }
    }

    fn programs(&mut self) -> Result<&programs::Programs, String> {
        self.programs.get_or_insert_with(programs::Programs::start).as_ref().map_err(String::clone)
    }

    /// The programs that play now, and why one a track takes couldn't be opened.
    fn programs_playing(&mut self) -> (Vec<String>, Option<String>) {
        let error = self.capture.program_errors.iter().next().map(|(p, (e, _))| format!("{}: {e}", p.label()));
        (self.programs().map(|p| p.playing()).unwrap_or_default(), error)
    }

    /// The inputs of the ASIO driver that plays: its name and how many channels it has.
    fn driver_inputs(&self) -> Result<(String, u16), String> {
        #[cfg(all(windows, feature = "asio"))]
        if let (Some(inputs), Some(status)) = (self.running.as_ref().and_then(|r| r.inputs.as_ref()), &self.status) {
            return if inputs.channels > 0 { Ok((status.device.clone(), inputs.channels)) } else { Err(format!("\"{}\" has no inputs", status.device)) };
        }
        Err(if self.opening.is_some() { "The ASIO driver is being opened" } else { "The ASIO driver isn't open" }.into())
    }

    /// Opens the input device: an ASIO driver that plays is heard as well, there being no other then.
    fn open_input(&self, rate: u32) -> Result<(Box<dyn std::any::Any>, input::Reader, capture::Opened), String> {
        #[cfg(all(windows, feature = "asio"))]
        if let (Some(inputs), Some(status)) = (self.running.as_ref().and_then(|r| r.inputs.as_ref()), &self.status) {
            let (listening, reader) = inputs.listen()?;
            return Ok((Box::new(listening), reader, capture::Opened { name: status.device.clone(), channels: inputs.channels }));
        }
        let (stream, reader, opened) = capture::open_device(self.settings.host, self.input_device.as_deref(), self.settings.device.as_deref(), rate)?;
        Ok((Box::new(stream), reader, opened))
    }

    /// Opens what the project's tracks take from, and closes what none takes from.
    fn sync_capture(&mut self, project: &Project) {
        use crate::model::TrackInput;
        let Some(rate) = self.running.as_ref().map(|r| r.sample_rate as u32) else { return };
        let takes = |f: &dyn Fn(TrackInput) -> bool| project.tracks.iter().any(|t| t.takes_clips() && f(t.input));
        let (device, system) = (takes(&|i| matches!(i, TrackInput::Mono(_) | TrackInput::Stereo(_))), takes(&|i| i == TrackInput::System));
        if device && self.capture.device.is_none() && self.capture.device_error.is_none() {
            match self.open_input(rate) {
                Ok((stream, reader, opened)) => {
                    let silence = reader.silence();
                    if self.send(Command::DeviceInput(Some(Box::new(reader)))) {
                        self.capture.probed = Some(Ok((opened.name.clone(), opened.channels)));
                        self.capture.device = Some((stream, opened, silence));
                    }
                }
                Err(e) => self.capture.device_error = Some(e),
            }
        } else if !device {
            self.close_device();
        }
        if system && self.capture.system.is_none() && self.capture.system_error.is_none() {
            match capture::open_system(self.settings.host, rate) {
                Ok((open, reader)) => {
                    let silence = reader.silence();
                    if self.send(Command::SystemInput(Some(Box::new(reader)))) {
                        self.capture.system = Some((open, silence));
                    }
                }
                Err(e) => self.capture.system_error = Some(e),
            }
        } else if !system && self.capture.system.is_some() && self.send(Command::SystemInput(None)) {
            self.capture.system = None;
        }
        self.sync_programs(project, rate);
    }

    /// Opens what each program a track takes from plays, as many as there are places for, and closes what
    /// none takes from.
    fn sync_programs(&mut self, project: &Project, rate: u32) {
        use crate::model::Playing;
        let mut wanted: Vec<(Playing, Family)> = Vec::new();
        for track in project.tracks.iter().filter(|t| t.takes_clips()) {
            if let Some(playing) = track.input.playing()
                && !wanted.iter().any(|(p, _)| *p == playing)
            {
                let family = match playing {
                    Playing::Window(class) => crate::screen::family(class.name()),
                    _ => None,
                };
                wanted.push((playing, family));
            }
        }
        let pids = |family: &Family| family.as_ref().map_or(Vec::new(), |(p, _)| p.clone());
        for k in 0..PROGRAMS {
            let unwanted = self.capture.programs[k].as_ref().is_some_and(|(p, whose, ..)| !wanted.iter().any(|(w, family)| w == p && pids(family) == *whose));
            if unwanted && self.send(Command::ProgramInput(k, None)) {
                self.capture.programs[k] = None;
            }
        }
        let again = std::time::Duration::from_secs(2);
        self.capture.program_errors.retain(|p, (_, at)| wanted.iter().any(|(w, _)| w == p) && !(matches!(p, Playing::Window(_)) && at.elapsed() > again));
        for (playing, family) in wanted {
            if self.capture.programs.iter().flatten().any(|(p, ..)| *p == playing) || self.capture.program_errors.contains_key(&playing) {
                continue;
            }
            let Some(k) = self.capture.programs.iter().position(Option::is_none) else { break };
            let whose = pids(&family);
            let who = match (playing, family) {
                (Playing::Program(program), _) => Ok(Whose::Named(program.name().into())),
                (Playing::Window(_), Some((pids, names))) => Ok(Whose::Family { pids, names }),
                (Playing::Window(class), None) => Err(format!("No window of {} is open", class.name())),
                (Playing::All, _) => Ok(Whose::All),
            };
            match who.and_then(|who| self.programs().and_then(|p| p.open(who, rate))) {
                Ok((open, reader)) => {
                    let silence = reader.silence();
                    if self.send(Command::ProgramInput(k, Some((playing, Box::new(reader))))) {
                        self.capture.programs[k] = Some((playing, whose, open, silence));
                    }
                }
                Err(e) => {
                    self.capture.program_errors.insert(playing, (e, std::time::Instant::now()));
                }
            }
        }
    }

    /// What recording has written, while the engine runs.
    pub fn recording_progress(&self) -> Option<Arc<Mutex<recording::Progress>>> {
        self.running.as_ref().map(|r| r.writer.progress.clone())
    }

    /// Records the inputs of `specs` from the song's next moment on, into their files: what is
    /// written shows in `recording_progress`. Auto monitoring lets inputs through meanwhile.
    pub fn begin_recording(&mut self, specs: Vec<recording::Spec>) {
        let Some(running) = &self.running else { return };
        running.writer.begin(specs, running.sample_rate as u32);
        self.shared.recording.store(true, Ordering::Relaxed);
    }

    /// Ends recording: the files are closed once the audio thread has handed over the last of it.
    pub fn end_recording(&mut self) {
        self.shared.recording.store(false, Ordering::Relaxed);
        if let Some(running) = &self.running {
            running.writer.end();
        }
    }

    pub fn sync(&mut self, project: &Project, looping: bool, media: &mut crate::media_cache::MediaCache) {
        if self.reset_at.is_none_or(|at| at.elapsed() > Duration::from_secs(2)) && self.reset.swap(false, Ordering::Relaxed) {
            self.restart();
            // What it said is seen to.
            if let Ok(mut slot) = self.stream_error.lock() {
                *slot = None;
            }
            self.reset_at = Some(std::time::Instant::now());
        }
        self.take_news();
        self.sync_capture(project);
        let Some(running) = &mut self.running else { return };
        while let Ok(old) = running.readers.pop() {
            drop(old);
        }
        while let Ok(old) = running.garbage.pop() {
            drop(old);
        }
        while let Ok(meter) = running.meters.pop() {
            let entry = self.meters.entry(meter.id).or_insert([0.0; 2]);
            for (current, peak) in entry.iter_mut().zip(meter.peak) {
                *current = current.max(peak);
            }
        }
        if let Ok(mut slot) = self.stream_error.try_lock()
            && let Some(err) = slot.take()
        {
            self.error = Some(err);
        }
        media.set_rate(running.sample_rate as u32);
        let generation = media.generation();
        let isolated = crate::config::settings().isolated_plugins;
        for id in self.plugins.take_reloads() {
            self.known.remove(&id);
            self.synced = None;
        }
        // A plugin restarting is left out until its old processor comes back here as garbage, and
        // then gets a new one: built again each time until then.
        for id in self.plugins.restarting() {
            self.known.remove(&id);
            self.synced = None;
        }
        if self
            .synced
            .as_ref()
            .is_some_and(|(p, l, g, s, i)| p == project && *l == looping && *g == generation && *s == self.silent && *i == isolated)
        {
            return;
        }
        let mut known = self.known.clone();
        let mut regions = self.regions.clone();
        for id in self.plugins.retain(project, &isolated) {
            known.remove(&id);
        }
        let snapshot = snapshot::build(
            project,
            looping,
            self.silent.clone(),
            running.sample_rate,
            &mut known,
            Some(&mut self.plugins),
            Some(media),
            &mut regions,
        );
        let latency: HashMap<Uid, (u32, u32)> = snapshot.tracks.iter().chain(std::iter::once(&snapshot.master)).map(|t| (t.id, (t.latency, t.delay.len() as u32))).collect();
        let mix_latency = snapshot.latency;
        if running.commands.push(Command::Snapshot(snapshot)).is_ok() {
            self.latency = latency;
            self.mix_latency = mix_latency;
            self.known = known;
            self.regions = regions;
            self.synced = Some((project.clone(), looping, media.generation(), self.silent.clone(), isolated));
        }
    }

    pub fn decay_meters(&mut self, factor: f32) {
        for peak in self.meters.values_mut() {
            peak[0] *= factor;
            peak[1] *= factor;
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Opens what `settings` say, and an engine that plays on it. This is on the drivers' thread.
fn open(settings: &Settings, parts: Parts) -> Result<(Playing, Opened), String> {
    if cfg!(test) {
        return Err("Tests make no sound".into());
    }
    #[cfg(all(windows, feature = "asio"))]
    if capture::one_at_a_time(settings.host) {
        let loaded = asio::Loaded::new(settings.device.as_deref())?;
        let device = loaded.name.clone();
        let (mut renderer, mut opened) = engine(loaded.rate, loaded.outs, &parts);
        let signals = asio::Signals {
            reset: parts.reset.clone(),
            dropout: Box::new(move || {
                parts.shared.xruns.fetch_add(1, Ordering::Relaxed);
            }),
            waker: parts.waker.clone(),
        };
        let frames = match settings.buffer {
            BufferSize::Fixed(n) => Some(n),
            BufferSize::Default => None,
        };
        let stream = asio::Stream::open(loaded, frames, signals, move |data, delay| {
            renderer.set_output_delay(delay);
            renderer.process(data);
        })?;
        opened.running.inputs = Some(stream.inputs.clone());
        opened.status = Status { host: HostId::Asio.name().into(), device, format: stream.format.into(), buffer: Some(stream.frames), ..opened.status };
        return Ok((Playing::Asio { _stream: stream }, opened));
    }
    let host = match settings.host {
        Some(id) => cpal::host_from_id(id).map_err(|e| e.to_string())?,
        None => cpal::default_host(),
    };
    let device = match &settings.device {
        Some(name) => host
            .output_devices()
            .map_err(|e| e.to_string())?
            .find(|d| d.to_string() == *name)
            .ok_or_else(|| format!("Output device \"{name}\" not found"))?,
        None => host
            .default_output_device()
            .ok_or("No default output device")?,
    };
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let mut config = supported.config();
    if let BufferSize::Fixed(n) = settings.buffer {
        config.buffer_size = cpal::BufferSize::Fixed(n);
    }
    let format = supported.sample_format();
    let (renderer, mut opened) = engine(config.sample_rate, config.channels, &parts);
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, &config, renderer, parts),
        SampleFormat::F64 => build::<f64>(&device, &config, renderer, parts),
        SampleFormat::I16 => build::<i16>(&device, &config, renderer, parts),
        SampleFormat::I32 => build::<i32>(&device, &config, renderer, parts),
        SampleFormat::I24 => build::<cpal::I24>(&device, &config, renderer, parts),
        SampleFormat::U16 => build::<u16>(&device, &config, renderer, parts),
        other => return Err(format!("Unsupported sample format {other}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    let buffer = match config.buffer_size {
        cpal::BufferSize::Fixed(n) => Some(n),
        cpal::BufferSize::Default => None,
    };
    opened.status = Status { host: host.id().name().into(), device: device.to_string(), format: format.to_string(), buffer, ..opened.status };
    Ok((Playing::Cpal { _stream: stream }, opened))
}

/// What renders at `rate` on so many `channels`, and the engine's ends of it.
fn engine(rate: u32, channels: u16, parts: &Parts) -> (Renderer, Opened) {
    let (commands_tx, commands_rx) = rtrb::RingBuffer::new(1024);
    let (garbage_tx, garbage_rx) = rtrb::RingBuffer::new(256);
    let (meters_tx, meters_rx) = rtrb::RingBuffer::new(4096);
    let (live_tx, live_rx) = rtrb::RingBuffer::new(1024);
    let (played_tx, played_rx) = rtrb::RingBuffer::new(4096);
    let mut renderer = Renderer::new(rate as f32, channels as usize, commands_rx, garbage_tx, meters_tx, parts.shared.clone());
    renderer.connect_live(live_rx, played_tx, parts.target);
    let (scope_tx, scope_rx) = rtrb::RingBuffer::new(16384);
    renderer.connect_scope(scope_tx);
    let (scopes_tx, scopes_rx) = rtrb::RingBuffer::new(1 << 18);
    renderer.connect_scopes(scopes_tx);
    let (metered_tx, metered_rx) = rtrb::RingBuffer::new(1 << 16);
    renderer.connect_metered(metered_tx);
    let (probes_tx, probes_rx) = rtrb::RingBuffer::new(16384);
    renderer.connect_probes(probes_tx);
    let (rests_tx, rests_rx) = rtrb::RingBuffer::new(4096);
    renderer.connect_rests(rests_tx);
    let (taps_tx, taps_rx) = rtrb::RingBuffer::new(1 << 16);
    renderer.connect_taps(taps_tx);
    let (grains_tx, grains_rx) = rtrb::RingBuffer::new(256);
    renderer.connect_grains(grains_tx);
    // Two seconds of a dozen modulators, and of four Visualizers.
    let (reports, heard) = ears::Reports::new(1 << 15, 1 << 13, 1 << 13);
    renderer.connect_heard(reports);
    // With threads of its own ahead of all else, as the device's is.
    renderer.share(crew::Crew::new(Some(rate)), false);
    let (bands_tx, bands_rx) = rtrb::RingBuffer::new(128);
    renderer.connect_bands(bands_tx);
    let (flows_tx, flows_rx) = rtrb::RingBuffer::new(1024);
    renderer.connect_flows(flows_tx);
    // Three seconds of sixteen channels in, for the writer to keep up with.
    let (samples_tx, samples_rx) = rtrb::RingBuffer::new(16 * rate as usize * 3);
    let (pieces_tx, pieces_rx) = rtrb::RingBuffer::new(1 << 15);
    let (readers_tx, readers_rx) = rtrb::RingBuffer::new(16);
    renderer.connect_inputs(samples_tx, pieces_tx, readers_tx);
    let running = Running {
        #[cfg(all(windows, feature = "asio"))]
        inputs: None,
        commands: commands_tx,
        garbage: garbage_rx,
        meters: meters_rx,
        played: played_rx,
        scope: scope_rx,
        scopes: scopes_rx,
        metered: metered_rx,
        probes: probes_rx,
        rests: rests_rx,
        taps: taps_rx,
        grains: grains_rx,
        heard,
        bands: bands_rx,
        flows: flows_rx,
        sample_rate: rate as f32,
        writer: recording::Writer::start(samples_rx, pieces_rx),
        readers: readers_rx,
    };
    (renderer, Opened { running, status: Status { sample_rate: rate, channels, ..Default::default() }, live: live_tx })
}

fn build<T: SizedSample + FromSample<f32>>(device: &cpal::Device, config: &cpal::StreamConfig, mut renderer: Renderer, parts: Parts) -> Result<cpal::Stream, String> {
    let Parts { shared, stream_error, waker, .. } = parts;
    let rate = config.sample_rate as f64;
    #[cfg(target_os = "linux")]
    let (hz, mut ahead) = (config.sample_rate, false);
    device
        .build_output_stream::<T, _, _>(
            *config,
            move |data, info| {
                #[cfg(target_os = "linux")]
                if !ahead {
                    ahead = true;
                    crew::lead(hz);
                }
                // When the driver says the buffer will be heard, the playhead waits for it.
                let at = info.timestamp();
                let delay = (at.playback.duration_since(at.callback).as_secs_f64() * rate).round() as u64;
                renderer.set_output_delay(delay);
                renderer.process(data)
            },
            move |err| {
                match err.kind() {
                    cpal::ErrorKind::Xrun => {
                        shared.xruns.fetch_add(1, Ordering::Relaxed);
                        return;
                    }
                    cpal::ErrorKind::RealtimeDenied => return,
                    _ => {}
                }
                if let Ok(mut slot) = stream_error.try_lock() {
                    *slot = Some(capture::explain(&err));
                }
                waker();
            },
            Some(Duration::from_secs(3)),
        )
        .map_err(|e| capture::explain(&e))
}
