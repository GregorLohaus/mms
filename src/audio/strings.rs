//! The String Synth: a string as a digital waveguide, plucked, struck or bowed at a place along it.
//! Waves run from that place to the nut and back and to the bridge and back, each end turning them
//! over; the bridge takes a little of their energy each time they reach it, more of their highs, so
//! the string rings down as the Decay and Damping have it whatever the rate; a stiff string sends
//! its highs round sooner, so its upper partials are sharp. A pluck or a strike is a push at that
//! place; a bow sticks to the string and slips on it by how fast each moves (J. O. Smith's bowed
//! string, as in the STK). A note may have up to three strings a little apart in tune, and the
//! sounding strings set each other ringing through the bridge. What reaches the bridge sounds,
//! through a body's resonances or a sampled body's impulse response. The loop's delays are read
//! between samples through allpasses, so its loss filter alone damps it (J. O. Smith, "Physical
//! Modeling using Digital Waveguides": the losses lumped in one filter whose gain is never over 1).

use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use super::dsp::{Biquad, Block, Context, Expression, ExpressionKind, Glides, Instrument, NoteOn, Route, Routes, db_to_gain, midi_hz, param, white};
use super::oversample::hermite;
use super::reverb::{Convolver, Found, PARTITION};
use super::thiran::Thiran;
use crate::audio_data::AudioBuffer;
use crate::model::strings as s;

const VOICES: usize = 16;
/// The most parameters notes' expressions move, and the most keys held at once in Mono or Legato.
const ROUTES: usize = 64;
const HELD: usize = 64;
/// Room for voices taken by new notes to fade out in.
const SPARE: usize = 4;
/// The most strings a note has.
const STRANDS: usize = 3;
/// The lowest a string is tuned, for how long its delay lines are.
const LOWEST: f64 = 20.0;
/// The shortest a stretch of string is, in samples, so its delay reads between samples it holds.
const SHORTEST: f64 = 2.5;
/// How long a taken voice takes to fade out.
const STEAL_FADE: f64 = 0.005;
/// The longest and shortest a hammer touches the string at C4: the softest and the hardest. A
/// pluck lets go at once, in this share of the note's period (no shorter than 0.1 ms, so it is the
/// same at any rate), and rounds its harmonics off from this many octaves over the note, softest to
/// hardest. (A pluck that pushed for longer the softer it was had nulls in its spectrum, a harmonic
/// missing, and at the top of the keys the push outlasted the period and the string barely spoke.)
const SOFT: f64 = 0.004;
const HARD: f64 = 0.0001;
const LET_GO: f64 = 0.05;
const ROUNDED: (f64, f64) = (1.0, 5.0);
/// A felt hammer: a softer push with a firmer core, this share of it and this much shorter, so no
/// harmonic falls in a null of the push's spectrum (a half sine alone took the fourth harmonic of a
/// soft strike at C4 down 23 dB).
const CORE: f64 = 0.45;
const CORE_SHARE: f64 = 0.4;
/// Where the bridge's loss filter starts taking the highs, as harmonics of the note: undamped, and
/// damped all the way. It is a Butterworth lowpass, flat to near there, so the note's lowest
/// harmonic rings as its Decay has it however damped.
const UNDAMPED: f64 = 60.0;
const DAMPED: f64 = 2.5;
const TOP: f64 = 16000.0;
/// How quiet a voice gets before it stops, after it is let go or rung out.
const SILENT: f64 = 1e-5;
/// How hard a pluck and a strike push and how fast a bow moves, against what reaches the bridge: a
/// push is half a sine of this area (in seconds) at `CONTACT` long, and of as much energy at any
/// other length, so a harder one is brighter, not louder (nor much taller).
const PLUCK: f64 = 12.8 / 48000.0;
const STRIKE: f64 = 6.3 / 48000.0;
const BOW_SPEED: f64 = 0.25;
const CONTACT: f64 = 0.00044;
/// The note a pluck and a strike are as loud as they are set at; others are made up toward it (a
/// pluck spreads its push over a period of its note, so a low one would come out louder).
const MIDDLE: f64 = 261.63;
/// Stiffness: a first-order allpass in the loop holding the lows back this many samples (at
/// 48 kHz and C4, scaled with the rate and the root of the string's length) more than the highs at
/// full Stiffness, so the upper partials come round sooner and sound sharp: at full, C4's eighth
/// partial 42 cents, C2's 9, C6's second 26, as a piano's spread (four allpasses of 3 samples
/// stretched C4's eighth 5 cents, their corner above its partials).
const STIFF_STAGES: usize = 1;
const STIFF_DELAY: f64 = 12.0;
/// How far apart a note's strings are tuned at full Detune, in cents, and what each string's
/// sound is scaled by so three aren't three times as loud.
const DETUNE_CENTS: f64 = 12.0;
/// Sympathy: how much of what the bridge takes from every string goes back into the others at
/// full. What it takes is shared among the other sounding notes, not given whole to each (given
/// whole, a chord of eight let go gave its strings seven times what they lost and grew without
/// bound), and each note takes in its share at half its strings' weight, as it goes into both
/// ends of every one of them (taken in whole, two notes an octave apart held at full grew).
const SYMPATHY: f64 = 1.0;
/// The left hand's vibrato: its depth in cents at full, how long it takes to come in after the
/// onset, and how far its rate wanders.
const VIBRATO_CENTS: f64 = 30.0;
const VIBRATO_IN: f64 = 0.3;
const VIBRATO_WANDER: f64 = 0.08;
/// Tension: how far a note goes sharp at full Tension when the wave at the bridge is this tall
/// (a hard pluck's), settling as it rings down.
const TENSION_CENTS: f64 = 60.0;
const TENSION_AT: f64 = 0.08;
/// The pick's scrape: noise shaped round this, into the string with the pluck over this long;
/// and the bow's hair: noise on its speed, more pressed harder and before it is up to speed.
const SCRAPE_HZ: f64 = 3000.0;
const SCRAPE_T: f64 = 0.012;
const SCRAPE: f64 = 12.0;
const HAIR: f64 = 0.25;
/// A light touch at a node: how much of the string's movement there it takes each pass, so the
/// modes that move there die and the harmonic that doesn't rings on.
const TOUCH: f64 = 0.45;
/// The finger at the nut end: a lowpass on what it sends back, from no lower than the top of
/// hearing (an open string on a fret) down to this at full Finger.
const FINGER_CUT: f64 = 800.0;
/// A hammer-on: a slurred pluck pushed this hard against a plucked one (at half, it added a
/// decibel to the string still ringing).
const HAMMER: f64 = 0.75;
/// A bow change: how far the bow's speed drops when a Mono note is bowed again.
const BOW_CHANGE: f64 = 0.3;
/// A sampled body: how loud its convolution is against the string, the impulse being scaled to
/// unit energy.
const BODY_SAMPLE: f64 = 1.0;

/// How loud the microphones on the string are against what reaches the bridge, and how far either
/// side of the Mic Position they sit at full width, as a share of the string. Each side's body
/// resonances are as far apart, in frequency, as the mics are wide.
const MIC_LEVEL: f64 = 0.8;
pub const MIC_SPREAD: f64 = 0.6;
const BODY_SPREAD: f64 = 0.04;

/// A body's resonances: frequency, Q and how loud.
const MODES: usize = 8;
const GUITAR: [(f64, f64, f64); MODES] = [(98.0, 6.0, 1.0), (196.0, 8.0, 0.8), (390.0, 7.0, 0.6), (550.0, 6.0, 0.4), (2700.0, 1.5, 0.25), (0.0, 1.0, 0.0), (0.0, 1.0, 0.0), (0.0, 1.0, 0.0)];
const VIOLIN: [(f64, f64, f64); MODES] = [(275.0, 10.0, 0.7), (460.0, 12.0, 1.0), (550.0, 12.0, 1.0), (1100.0, 5.0, 0.4), (2700.0, 1.2, 0.8), (0.0, 1.0, 0.0), (0.0, 1.0, 0.0), (0.0, 1.0, 0.0)];
const CELLO: [(f64, f64, f64); MODES] = [(100.0, 8.0, 0.8), (175.0, 10.0, 1.0), (220.0, 10.0, 0.9), (500.0, 5.0, 0.4), (1500.0, 1.5, 0.5), (0.0, 1.0, 0.0), (0.0, 1.0, 0.0), (0.0, 1.0, 0.0)];
/// A soundboard: many broad, even resonances from the lows up, none of them a formant.
const PIANO: [(f64, f64, f64); MODES] = [(55.0, 3.0, 0.7), (90.0, 3.0, 0.8), (140.0, 3.0, 0.8), (220.0, 2.5, 0.7), (350.0, 2.5, 0.6), (600.0, 2.0, 0.5), (1100.0, 1.5, 0.45), (2500.0, 1.2, 0.4)];
/// A banjo's head: a drum, one strong resonance and bright, quick ones over it.
const BANJO: [(f64, f64, f64); MODES] = [(290.0, 5.0, 1.0), (430.0, 5.0, 0.7), (640.0, 4.0, 0.6), (900.0, 3.0, 0.5), (1400.0, 2.5, 0.5), (2200.0, 2.0, 0.45), (3500.0, 1.5, 0.3), (0.0, 1.0, 0.0)];
/// A koto's long paulownia box: low and hollow, dry above.
const KOTO: [(f64, f64, f64); MODES] = [(150.0, 7.0, 1.0), (240.0, 8.0, 0.8), (380.0, 6.0, 0.6), (620.0, 4.0, 0.4), (1000.0, 3.0, 0.3), (1800.0, 2.0, 0.25), (0.0, 1.0, 0.0), (0.0, 1.0, 0.0)];
/// A double bass: an air resonance and a wood one at the bottom, broad bands over them.
const BASS: [(f64, f64, f64); MODES] = [(58.0, 6.0, 1.0), (105.0, 8.0, 0.9), (170.0, 6.0, 0.7), (260.0, 5.0, 0.5), (400.0, 4.0, 0.4), (700.0, 2.5, 0.3), (1400.0, 1.5, 0.3), (0.0, 1.0, 0.0)];

/// A delay line: what went in some samples ago, read between samples.
pub(super) struct Line {
    buf: Vec<f64>,
    at: usize,
}

impl Line {
    pub(super) fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len], at: 0 }
    }

    pub(super) fn clear(&mut self) {
        self.buf.fill(0.0);
    }

    /// What went in `delay` samples before what goes in next: kept to between 2 (for the four
    /// samples a cubic reads around it) and the line's length, whatever asks.
    pub(super) fn read(&self, delay: f64) -> f64 {
        let len = self.buf.len();
        let delay = if delay.is_finite() { delay.clamp(2.0, (len - 3) as f64) } else { 2.0 };
        let whole = delay.floor() as usize;
        let back = |k: usize| self.buf[(self.at + 2 * len - k) % len];
        hermite(back(whole - 1), back(whole), back(whole + 1), back(whole + 2), delay - delay.floor())
    }

    /// What went in `k` samples before what goes in next (1 the last), `k` under the line's length.
    pub(super) fn back(&self, k: usize) -> f64 {
        let len = self.buf.len();
        self.buf[(self.at + len - k) % len]
    }

    pub(super) fn len(&self) -> usize {
        self.buf.len()
    }

    pub(super) fn write(&mut self, x: f64) {
        self.buf[self.at] = x;
        self.at = (self.at + 1) % self.buf.len();
    }
}

/// A first-order allpass: `a` its coefficient, from -1 (holding the lows back most) to 0 (none).
#[derive(Clone, Copy, Default)]
struct Allpass {
    x1: f64,
    y1: f64,
}

impl Allpass {
    fn run(&mut self, a: f64, x: f64) -> f64 {
        let y = a * x + self.x1 - a * self.y1;
        (self.x1, self.y1) = (x, y);
        y
    }

    /// How many samples one with coefficient `a` holds back `w` radians a sample.
    fn delay(a: f64, w: f64) -> f64 {
        use rustfft::num_complex::Complex64;
        let z = Complex64::from_polar(1.0, -w);
        let h = (a + z) / (1.0 + a * z);
        -h.arg() / w
    }
}

/// One string of a note: its waves from where it is played to the bridge and back, and to the nut
/// and back (touched, to the touch and back, and from the touch to the nut and back), its loss at
/// the bridge, its stiffness and the finger at its nut.
struct Strand {
    bridge: Line,
    neck: Line,
    /// Touched: the wave from the touch back to where it is played, and from the touch to the
    /// nut and back.
    back: Line,
    beyond: Line,
    loss: Biquad,
    stiff: [Allpass; STIFF_STAGES],
    finger: Biquad,
    /// The reads inside the loop, through allpasses so only the loss filter damps it: at the
    /// bridge, toward the nut (or the touch), and, touched, beyond the touch and back from it.
    taps: [Thiran; 4],
    /// Where the delays were read at the end of the last stretch, so each stretch glides on from
    /// there sample by sample (a step in where a delay is read is a step in the wave).
    delays: [f64; 4],
}

impl Strand {
    fn new(len: usize) -> Self {
        Self { bridge: Line::new(len), neck: Line::new(len), back: Line::new(len), beyond: Line::new(len), loss: Biquad::default(), stiff: [Allpass::default(); STIFF_STAGES], finger: Biquad::default(), taps: [Thiran::default(); 4], delays: [f64::NAN; 4] }
    }

    fn clear(&mut self) {
        for line in [&mut self.bridge, &mut self.neck, &mut self.back, &mut self.beyond] {
            line.clear();
        }
        (self.loss, self.stiff, self.finger, self.taps, self.delays) = (Biquad::default(), [Allpass::default(); STIFF_STAGES], Biquad::default(), [Thiran::default(); 4], [f64::NAN; 4]);
    }
}

struct Voice {
    active: bool,
    age: u64,
    note: u8,
    velocity: f64,
    /// The beat its note ends at; infinite while it is held.
    end: f64,
    channel: u8,
    /// Its member channel's pitch bend, in semitones.
    bend: f64,
    released: bool,
    stolen: bool,
    fade: f64,
    /// The note it plays, in semitones, and the one it slides to at this many a second.
    pitch: f64,
    target: f64,
    slide: f64,
    strands: Vec<Strand>,
    /// The pluck's tilt and its softness, how long since it was struck (less than none, waiting
    /// its turn in a strum), and how hard this pluck pushes (a hammer-on's less).
    tilt: f64,
    soft: f64,
    t: f64,
    push_scale: f64,
    /// Not yet given its place in a strum.
    pending: bool,
    /// The bow's speed and grip from 0 to 1.
    bow: f64,
    /// What each round trip keeps, gliding to where the Decay or Release has it.
    keep: f64,
    /// Whether it was touched last stretch (its lines laid out so).
    touched: bool,
    /// How loud it has been lately, to know when it has rung out; and how tall the wave at its
    /// bridge is, smoothed, for the tension.
    level: f64,
    tall: f64,
    /// Its noise, and the scrape's shaping.
    noise: u32,
    scrape: Biquad,
    /// The vibrato's phase in turns and how its rate wanders.
    vibrato: f64,
    wander: f64,
    /// What the bridge took from it last stretch, sample by sample, so what it gets back of
    /// what the bridge took from all isn't its own.
    gave: [f64; super::dsp::SLICE],
}

impl Voice {
    fn new(len: usize) -> Self {
        Self {
            active: false,
            age: 0,
            note: 0,
            velocity: 0.0,
            end: 0.0,
            channel: 0,
            bend: 0.0,
            released: false,
            stolen: false,
            fade: 1.0,
            pitch: 60.0,
            target: 60.0,
            slide: 0.0,
            strands: (0..STRANDS).map(|_| Strand::new(len)).collect(),
            tilt: 0.0,
            soft: 0.0,
            t: 0.0,
            push_scale: 1.0,
            pending: false,
            bow: 0.0,
            keep: 0.0,
            touched: false,
            level: 0.0,
            tall: 0.0,
            noise: 1,
            scrape: Biquad::default(),
            vibrato: 0.0,
            wander: 0.0,
            gave: [0.0; super::dsp::SLICE],
        }
    }

    /// Slurs to `note` without starting over: the string slides to its pitch over `glide` seconds
    /// (at once if none); `again`, it is plucked, struck or bowed afresh (a Mono note), or else
    /// hammered on (plucked softly) or, bowed, left to the bow.
    fn slur(&mut self, note: NoteOn, bend: f64, glide: f64, again: bool, bowed: bool) {
        (self.note, self.velocity, self.end, self.channel, self.bend) = (note.pitch, note.velocity as f64, note.end, note.channel, bend);
        self.target = note.pitch as f64;
        self.slide = if glide > 0.0 { (self.target - self.pitch).abs() / glide } else { f64::INFINITY };
        if self.slide == 0.0 || !self.slide.is_finite() {
            self.pitch = self.target;
        }
        if bowed {
            if again {
                self.bow = self.bow.min(BOW_CHANGE);
            }
        } else {
            (self.t, self.tilt, self.soft, self.push_scale) = (0.0, 0.0, 0.0, if again { 1.0 } else { HAMMER });
        }
    }
}

/// The bow's friction: how much of the difference in speed between bow and string it passes on,
/// more the slower they slip (STK's bow table).
fn bow_table(slip: f64, slope: f64) -> f64 {
    ((slip * slope).abs() + 0.75).powi(-4).min(1.0)
}

/// How far along the string from the nut a touch is, as a share of its length.
fn touch_at(touch: usize) -> Option<f64> {
    match touch {
        1 => Some(0.5),
        2 => Some(1.0 / 3.0),
        3 => Some(0.25),
        _ => None,
    }
}

pub struct StringSynth {
    rate: f64,
    voices: Vec<Voice>,
    counter: u64,
    /// Each member channel's pitch bend, pressure and timbre.
    channels: [[f64; 3]; 16],
    /// The parameters each note's expressions move (room kept, so taking them allocates nothing).
    routes: Vec<Route>,
    /// The keys held, oldest first, in Mono or Legato: letting go of the last falls back to the
    /// one before.
    held: Vec<u8>,
    /// Each side's body resonances, and which body and width they are for.
    body: [[Biquad; MODES]; 2],
    body_kind: (usize, u32),
    /// A sampled body's convolution, and the microphones held back as long as it takes.
    convolver: Convolver,
    found: Found,
    mic_delay: Vec<[f64; 2]>,
    mic_at: usize,
    /// What the bridge took from every string last stretch, sample by sample, for sympathy.
    shared: [f64; super::dsp::SLICE],
    /// Holds back any offset a bow leaves, each side.
    dc: [f64; 2],
    glides: Glides,
}

impl StringSynth {
    pub fn new(sample_rate: f32) -> Self {
        let rate = sample_rate as f64;
        let len = ((rate / LOWEST) as usize + 8).next_power_of_two();
        Self {
            rate,
            voices: (0..VOICES + SPARE).map(|_| Voice::new(len)).collect(),
            counter: 0,
            channels: [[0.0; 3]; 16],
            routes: Vec::with_capacity(ROUTES),
            held: Vec::with_capacity(HELD),
            body: [[Biquad::default(); MODES]; 2],
            body_kind: (usize::MAX, 0),
            convolver: Convolver::new(),
            found: Found::default(),
            mic_delay: vec![[0.0; 2]; PARTITION],
            mic_at: 0,
            shared: [0.0; super::dsp::SLICE],
            dc: [0.0; 2],
            glides: Glides::new(),
        }
    }

    fn start(&mut self, slot: usize, note: NoteOn) {
        let v = &mut self.voices[slot];
        for strand in &mut v.strands {
            strand.clear();
        }
        (v.active, v.age, v.note, v.velocity, v.end, v.channel) = (true, self.counter, note.pitch, note.velocity as f64, note.end, note.channel);
        v.bend = if note.channel > 0 { self.channels[note.channel as usize & 15][0] } else { 0.0 };
        (v.pitch, v.target, v.slide) = (note.pitch as f64, note.pitch as f64, 0.0);
        (v.released, v.stolen, v.fade, v.tilt, v.soft, v.t, v.push_scale, v.pending, v.bow, v.keep, v.touched, v.level, v.tall) = (false, false, 1.0, 0.0, 0.0, 0.0, 1.0, true, 0.0, f64::NAN, false, 1.0, 0.0);
        (v.noise, v.scrape, v.vibrato, v.wander, v.gave) = (super::dsp::note_seed(&note), Biquad::default(), 0.0, 0.0, [0.0; super::dsp::SLICE]);
    }
}

impl Instrument for StringSynth {
    fn note_on(&mut self, note: NoteOn, params: &[f32]) {
        let voicing = param(params, s::VOICES, 0.0).round() as usize;
        let bowed = param(params, s::EXCITER, 0.0).round() as usize == s::BOW;
        if note.is_off() {
            self.held.retain(|&n| n != note.pitch);
            if matches!(voicing, s::MONO | s::LEGATO) {
                // The sounding note let go falls back to the key still held, if any.
                let back = self.held.last().copied();
                let glide = param(params, s::GLIDE, 40.0) / 1000.0;
                let channels = self.channels;
                if let Some(v) = self.voices.iter_mut().find(|v| v.active && !v.released && !v.stolen && v.note == note.pitch) {
                    match back {
                        Some(n) => v.slur(NoteOn::held(n, v.velocity as f32).on_channel(v.channel), if v.channel > 0 { channels[v.channel as usize & 15][0] } else { 0.0 }, glide, false, bowed),
                        None => v.released = true,
                    }
                }
                return;
            }
            for v in self.voices.iter_mut().filter(|v| v.active && v.note == note.pitch && v.end.is_infinite()) {
                v.released = true;
            }
            return;
        }
        self.counter += 1;
        if matches!(voicing, s::MONO | s::LEGATO) {
            if note.end.is_infinite() {
                self.held.retain(|&n| n != note.pitch);
                if self.held.len() == HELD {
                    self.held.remove(0);
                }
                self.held.push(note.pitch);
            }
            let glide = param(params, s::GLIDE, 40.0) / 1000.0;
            let bend = if note.channel > 0 { self.channels[note.channel as usize & 15][0] } else { 0.0 };
            if let Some(v) = self.voices.iter_mut().find(|v| v.active && !v.released && !v.stolen) {
                v.slur(note, bend, glide, voicing == s::MONO, bowed);
                return;
            }
        }
        // With every voice playing, the oldest fades out to make room.
        if self.voices.iter().filter(|v| v.active && !v.stolen).count() >= VOICES
            && let Some(v) = self.voices.iter_mut().filter(|v| v.active && !v.stolen).min_by_key(|v| v.age)
        {
            (v.stolen, v.fade) = (true, 1.0);
        }
        // Every slot busy fading: the one furthest faded.
        let slot = self.voices.iter().position(|v| !v.active).unwrap_or_else(|| self.voices.iter().enumerate().filter(|(_, v)| v.stolen).min_by(|a, b| a.1.fade.total_cmp(&b.1.fade)).map_or(0, |(i, _)| i));
        self.start(slot, note);
    }

    fn express(&mut self, routes: &[Route]) {
        self.routes.clear();
        self.routes.extend(routes.iter().take(ROUTES));
    }

    fn expression(&mut self, e: Expression) {
        let (slot, value) = match e.kind {
            ExpressionKind::Pitch => (0, e.value as f64),
            ExpressionKind::Pressure => (1, e.value as f64),
            // Around its middle.
            ExpressionKind::Timbre => (2, e.value as f64 - 0.5),
            _ => return,
        };
        self.channels[e.channel as usize & 15][slot] = value;
        if slot == 0 && e.channel > 0 {
            for v in self.voices.iter_mut().filter(|v| v.active && v.channel == e.channel) {
                v.bend = e.value as f64;
            }
        }
    }

    fn release_all(&mut self) {
        self.held.clear();
        for v in &mut self.voices {
            v.released = true;
        }
    }

    fn release_timed(&mut self) {
        for v in self.voices.iter_mut().filter(|v| v.end.is_finite()) {
            v.released = true;
        }
    }

    fn kill_all(&mut self) {
        self.held.clear();
        for v in &mut self.voices {
            v.active = false;
        }
    }

    fn render(&mut self, ctx: &Context, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let rate = self.rate;
        let dt = 1.0 / rate;
        let knobs = self.glides.begin(params, ctx.len);
        let exciter = param(params, s::EXCITER, 0.0).round() as usize;
        let width = (param(params, s::MIC_WIDTH, 50.0) / 100.0).clamp(0.0, 1.0);
        let mic = (param(params, s::MIC_POSITION, 30.0) / 100.0).clamp(0.02, 0.5);
        let mics = [mic * (1.0 - MIC_SPREAD * width), (mic * (1.0 + MIC_SPREAD * width)).min(0.95)];
        let strands = (param(params, s::STRINGS, 1.0).round() as usize).clamp(1, STRANDS);
        let touch = touch_at(param(params, s::TOUCH, 0.0).round() as usize);
        let strum = param(params, s::STRUM, 0.0) / 1000.0;
        let sympathy = (param(params, s::SYMPATHY, 0.0) / 100.0).clamp(0.0, 1.0) * SYMPATHY;
        let routes = Routes::new(&self.routes);
        let bps = if ctx.playing { ctx.beats_per_sample } else { 0.0 };
        // A chord's notes take their places in the strum, low to high.
        let mut pending: Vec<(u8, usize)> = self.voices.iter().enumerate().filter(|(_, v)| v.active && v.pending).map(|(i, v)| (v.note, i)).collect();
        pending.sort();
        for (rank, (_, i)) in pending.into_iter().enumerate() {
            let v = &mut self.voices[i];
            v.pending = false;
            v.t = -(rank as f64) * strum;
        }
        // What reaches the bridge, what each microphone hears, and what the bridge takes from
        // every string this stretch.
        let mut mix = [0f64; super::dsp::SLICE];
        let mut heard = [[0f64; super::dsp::SLICE]; 2];
        let mut shared = [0f64; super::dsp::SLICE];
        let global = self.channels[0];
        // Each note's share of what the bridge takes from the others' strings.
        let others = self.voices.iter().filter(|v| v.active).count().saturating_sub(1).max(1) as f64;
        let scrape_hz = SCRAPE_HZ.min(rate * 0.4);
        for v in self.voices.iter_mut().filter(|v| v.active) {
            let channel = self.channels[v.channel as usize & 15];
            let pressure = (channel[1] + global[1]).clamp(0.0, 1.0);
            v.scrape.bandpass(scrape_hz, 0.7, rate);
            // Its strings' sound scaled so three aren't three times as loud.
            let each = 1.0 / (strands as f64).sqrt();
            let mut i = 0;
            while i < ctx.len {
                let n = (ctx.len - i).min(16);
                // Sliding to a note, in semitones a second.
                if v.pitch != v.target {
                    let step = v.slide * n as f64 * dt;
                    v.pitch = if (v.target - v.pitch).abs() <= step { v.target } else { v.pitch + step * (v.target - v.pitch).signum() };
                }
                // Each setting for this note, moved by its expressions.
                let shift = routes.note(pressure, (channel[2] + global[2]) * 2.0, v.bend + global[0]);
                let p = |index: usize, fallback: f64| shift.value(index, param(params, index, fallback));
                let position = (shift.value(s::POSITION, knobs.at(s::POSITION, i + n - 1, 13.0)) / 100.0).clamp(0.02, 0.5);
                let hardness = p(s::HARDNESS, 60.0) / 100.0;
                let bow_pressure = (p(s::PRESSURE, 50.0) / 100.0).clamp(0.0, 1.0);
                let slope = 5.0 - 4.0 * bow_pressure;
                let attack = p(s::BOW_ATTACK, 120.0).max(1.0) / 1000.0;
                let decay = p(s::DECAY, 4.0).max(0.01);
                let damping = (p(s::DAMPING, 40.0) / 100.0).clamp(0.0, 1.0);
                let release = p(s::RELEASE, 200.0).max(1.0) / 1000.0;
                let tune = p(s::TUNE, 0.0);
                let sensitivity = p(s::VELOCITY, 70.0) / 100.0;
                let stiffness = (p(s::STIFFNESS, 0.0) / 100.0).clamp(0.0, 1.0);
                let detune = (p(s::DETUNE, 20.0) / 100.0).clamp(0.0, 1.0);
                let vibrato = (p(s::VIBRATO, 0.0) / 100.0).clamp(0.0, 1.0);
                let vibrato_rate = p(s::VIBRATO_RATE, 5.5);
                let tension = (p(s::TENSION, 0.0) / 100.0).clamp(0.0, 1.0);
                let noise = (p(s::NOISE, 15.0) / 100.0).clamp(0.0, 1.0);
                let finger = (p(s::FINGER, 0.0) / 100.0).clamp(0.0, 1.0);
                let gain = (1.0 - sensitivity + sensitivity * v.velocity) * v.push_scale;
                // A softer note pushes for longer, so it is darker as well as quieter.
                let softer = 1.0 + 1.5 * sensitivity * (1.0 - v.velocity);
                if ctx.beat + i as f64 * bps >= v.end {
                    v.released = true;
                }
                // The vibrato comes in after the onset, its rate wandering; the tension takes a
                // loud note sharp, settling as it rings down.
                let vib = (v.t.max(0.0) / VIBRATO_IN).min(1.0) * vibrato * VIBRATO_CENTS * (TAU * v.vibrato).sin();
                let sharp = tension * TENSION_CENTS * (v.tall / TENSION_AT).powi(2).min(4.0);
                let freq = midi_hz(v.pitch + tune + v.bend + global[0] + (vib + sharp) / 100.0).clamp(LOWEST, rate * 0.2);
                let cut = (freq * (DAMPED + (UNDAMPED - DAMPED) * (1.0 - damping).powi(2))).min(TOP);
                // The stiffness allpasses: each holding the lows back so many samples more than
                // the highs; and the finger's lowpass at the nut.
                let stiff_delay = STIFF_DELAY * stiffness * (MIDDLE / freq).sqrt() * rate / 48000.0;
                let a = (1.0 - stiff_delay) / (1.0 + stiff_delay);
                let finger_cut = if finger > 0.0 { Some((TOP * (FINGER_CUT / TOP).powf(finger)).min(rate * 0.45)) } else { None };
                let contact = match exciter {
                    s::STRIKE => (SOFT * (HARD / SOFT).powf(hardness) * softer * (MIDDLE / freq).sqrt()).min(0.45 / freq),
                    _ => (LET_GO / freq).max(0.0001),
                };
                let rounded = freq * 2f64.powf(ROUNDED.0 + (ROUNDED.1 - ROUNDED.0) * hardness) / softer;
                let soft_cut = 1.0 - (-TAU * rounded.min(rate * 0.45) / rate).exp();
                // Each round trip loses what makes the note's lowest harmonic fall 60 dB over the
                // Decay, or the Release once let go; never more than it takes in, or the loop would
                // grow.
                let ring = if v.released { decay.min(release) } else { decay };
                let touched = touch.is_some();
                if touched != v.touched {
                    v.touched = touched;
                    for strand in &mut v.strands {
                        strand.delays = [f64::NAN; 4];
                        for tap in &mut strand.taps {
                            tap.clear();
                        }
                    }
                }
                // Each string's lengths this stretch and last, tuned a stretch at a time: the
                // loop's whole delay a period, less what its filters turn the phase by at the note.
                let mut lengths = [[0.0; 4]; STRANDS];
                let mut froms = [[0.0; 4]; STRANDS];
                let mut keep = 1.0;
                for (k, strand) in v.strands.iter_mut().take(strands).enumerate() {
                    let cents = DETUNE_CENTS * detune * match k { 1 => 1.0, 2 => -1.0, _ => 0.0 };
                    let f = freq * 2f64.powf(cents / 1200.0);
                    strand.loss.lowpass_q(cut, std::f64::consts::FRAC_1_SQRT_2, rate);
                    let (magnitude, turned) = strand.loss.at(f, rate);
                    let w = TAU * f / rate;
                    let stiff_turned = if stiffness > 0.0 { STIFF_STAGES as f64 * Allpass::delay(a, w) } else { 0.0 };
                    let finger_turned = match finger_cut {
                        Some(c) => {
                            strand.finger.lowpass_q(c, std::f64::consts::FRAC_1_SQRT_2, rate);
                            strand.finger.at(f, rate).1
                        }
                        None => 0.0,
                    };
                    let period = rate / f - turned - stiff_turned - finger_turned;
                    let to_bridge = (period * position).max(SHORTEST);
                    let to_nut = (period - to_bridge).max(SHORTEST);
                    // Touched: from where it is played to the touch, and from the touch to the nut.
                    let (da, db2) = match touch {
                        Some(at) => (((1.0 - position - at) * period / 2.0).max(SHORTEST), (at * period).max(SHORTEST)),
                        None => (0.0, 0.0),
                    };
                    // Less what the loop's allpass reads hold the note back by over their delays.
                    let [bridge_tap, nut_tap, beyond_tap, back_tap] = &strand.taps;
                    let now = match touch {
                        Some(_) => [to_bridge - bridge_tap.error(to_bridge, w), to_nut, da - 0.5 * (nut_tap.error(da, w) + back_tap.error(da, w)), db2 - beyond_tap.error(db2, w)],
                        None => [to_bridge - bridge_tap.error(to_bridge, w), to_nut - nut_tap.error(to_nut, w), da, db2],
                    };
                    if strand.delays[0].is_nan() {
                        strand.delays = now;
                    }
                    froms[k] = strand.delays;
                    strand.delays = now;
                    lengths[k] = now;
                    if k == 0 {
                        keep = (10f64.powf(-3.0 / (f * ring)) / magnitude).min(0.99999);
                    }
                }
                // Gliding there over a few milliseconds: a step in what the bridge reflects is a
                // step in the wave, a click.
                if v.keep.is_nan() {
                    v.keep = keep;
                }
                let glide = 1.0 - (-dt / 0.005).exp();
                let speed = BOW_SPEED * gain * (0.5 + pressure);
                let wander_c = 1.0 - (-TAU * dt).exp();
                let tall_c = 1.0 - (-dt / 0.01).exp();
                for (k, sample) in mix[i..i + n].iter_mut().enumerate() {
                    let along = (k + 1) as f64 / n as f64;
                    v.wander += (white(&mut v.noise) - v.wander) * wander_c;
                    v.vibrato = (v.vibrato + vibrato_rate * (1.0 + VIBRATO_WANDER * 3.0 * v.wander.clamp(-1.0, 1.0)) * dt).fract();
                    v.keep += (keep - v.keep) * glide;
                    let scrape = v.scrape.run(white(&mut v.noise), 0);
                    // Waiting its turn in a strum, nothing happens to it yet.
                    let playing = v.t >= 0.0;
                    // The push, shared by its strings: the bow's speed against the strings' (the
                    // first's), the pick's or hammer's pulse; and what the bridge took from the
                    // other strings last stretch.
                    // Each string read before this sample goes in, as the ends are: what reaches
                    // the bridge and what it sends back (dulled, and stiffened), what comes back
                    // from the nut (or the touch), what sounds, and what each microphone hears.
                    let mut reads = [(0.0, 0.0, 0.0, 0.0, 0.0, 0.0); STRANDS];
                    let mut delays = [[0.0; 4]; STRANDS];
                    for (sk, strand) in v.strands.iter_mut().take(strands).enumerate() {
                        for (j, slot) in delays[sk].iter_mut().enumerate() {
                            *slot = froms[sk][j] + (lengths[sk][j] - froms[sk][j]) * along;
                        }
                        let [to_bridge, to_nut, da, db2] = delays[sk];
                        // Each microphone hears the string moving where it is: the wave going one
                        // way there and the one coming back, turned over by the end it came from.
                        let (out_bridge, out_nut) = (to_bridge / 2.0, to_nut / 2.0);
                        let [left, right] = mics.map(|at| {
                            let at = at * (out_bridge + out_nut);
                            if at <= out_bridge {
                                // No nearer the bridge than the string's stretch to it lets it be heard.
                                let at = at.min(out_bridge - SHORTEST).max(0.0);
                                strand.bridge.read(out_bridge - at) - v.keep.max(0.0) * strand.bridge.read(out_bridge + at)
                            } else if !touched {
                                let from = (at - out_bridge).clamp(SHORTEST, (to_nut - SHORTEST).max(SHORTEST));
                                strand.neck.read(from) - strand.neck.read(to_nut - from)
                            } else {
                                let from = at - out_bridge;
                                if from < da {
                                    // Between where it is played and the touch.
                                    let from = from.clamp(SHORTEST, (da - SHORTEST).max(SHORTEST));
                                    strand.neck.read(from) + strand.back.read((da - from).max(SHORTEST))
                                } else {
                                    // Beyond the touch, toward the nut.
                                    let from = (from - da).clamp(SHORTEST, (db2 - SHORTEST).max(SHORTEST));
                                    strand.beyond.read(from) - strand.beyond.read((db2 - from).max(SHORTEST))
                                }
                            }
                        });
                        let arriving = strand.taps[0].read(&strand.bridge, to_bridge);
                        // What sounds is the wave as it reaches the bridge, now, as the microphones
                        // hear the string now: the round trip's end is the same wave half a trip
                        // later, and mixed with them it cancelled their note (half a period apart,
                        // plucked in the middle).
                        let at_bridge = strand.bridge.read(out_bridge.max(SHORTEST));
                        let lost = strand.loss.run(arriving, 0);
                        let stiffened = if stiffness > 0.0 { strand.stiff.iter_mut().fold(lost, |x, ap| ap.run(a, x)) } else { lost };
                        let from_bridge = -stiffened * v.keep;
                        let from_nut = if touched {
                            // At the touch, the two waves meet: what the finger doesn't take goes
                            // on, each way.
                            let toward_nut = strand.taps[1].read(&strand.neck, da);
                            let from_beyond = -strand.taps[2].read(&strand.beyond, db2);
                            let from_beyond = match finger_cut {
                                Some(_) => strand.finger.run(from_beyond, 0),
                                None => from_beyond,
                            };
                            let taken = TOUCH * (toward_nut + from_beyond);
                            strand.beyond.write(toward_nut - taken);
                            strand.back.write(from_beyond - taken);
                            strand.taps[3].read(&strand.back, da)
                        } else {
                            let back = -strand.taps[1].read(&strand.neck, to_nut);
                            match finger_cut {
                                Some(_) => strand.finger.run(back, 0),
                                None => back,
                            }
                        };
                        reads[sk] = (arriving, from_bridge, from_nut, at_bridge, left, right);
                    }
                    let returning = (reads[0].1, reads[0].2);
                    let push = match exciter {
                        s::BOW if playing => {
                            v.bow = if v.released { (v.bow - dt / release).max(0.0) } else { (v.bow + dt / attack).min(1.0) };
                            // Its grip on the string comes and goes with it: a bow lifted at once let
                            // go of the string at once, a click. Its hair is rough: more so pressed
                            // harder, and before it is up to speed.
                            let hair = 1.0 + noise * HAIR * (0.5 + bow_pressure) * (1.0 + 2.0 * (1.0 - v.bow)) * scrape;
                            let slip = speed * hair * v.bow - (returning.0 + returning.1);
                            slip * bow_table(slip, slope) * v.bow
                        }
                        s::BOW => 0.0,
                        _ if playing && v.t < contact.max(SCRAPE_T) => {
                            // Half a sine of unit area over `length`.
                            let pulse = |length: f64| if v.t < length { (PI * v.t / length).sin() * PI / (2.0 * length) } else { 0.0 };
                            if exciter == s::STRIKE {
                                ((1.0 - CORE_SHARE) * pulse(contact) + CORE_SHARE * pulse(contact * CORE)) * gain * (contact / CONTACT).sqrt() * STRIKE * (MIDDLE / freq).powf(0.35)
                            } else {
                                pulse(contact) * gain * PLUCK * (MIDDLE / freq).powf(0.7)
                            }
                        }
                        _ => 0.0,
                    };
                    // A pluck tilted down from the note, so its harmonics fall as a plucked string's;
                    // the pick's scrape over it, not tilted (it is the pick's, not the string's).
                    let push = if exciter == s::PLUCK {
                        v.tilt += (push - v.tilt) * (1.0 - (-TAU * freq / rate).exp());
                        v.soft += (v.tilt - v.soft) * soft_cut;
                        let scraped = if playing && v.t < SCRAPE_T { noise * SCRAPE * gain * (0.3 + hardness) * PLUCK * (MIDDLE / freq).powf(0.7) / CONTACT * scrape * (-v.t / SCRAPE_T).exp() * 0.1 } else { 0.0 };
                        v.soft + scraped
                    } else {
                        push
                    };
                    let push = push + sympathy * (self.shared[i + k] - v.gave[i + k]) / others * each / 2.0;
                    let mut at_bridge_sum = 0.0;
                    let mut arriving_sum = 0.0;
                    let mut gave = 0.0;
                    let mut left_sum = 0.0;
                    let mut right_sum = 0.0;
                    for (sk, strand) in v.strands.iter_mut().take(strands).enumerate() {
                        let (arriving, from_bridge, from_nut, at_bridge, left, right) = reads[sk];
                        strand.neck.write(from_bridge + push);
                        strand.bridge.write(from_nut + push);
                        at_bridge_sum += at_bridge;
                        arriving_sum += arriving;
                        gave += arriving * (1.0 - v.keep.max(0.0));
                        left_sum += left;
                        right_sum += right;
                    }
                    let fade = if v.stolen {
                        v.fade = (v.fade - dt / STEAL_FADE).max(0.0);
                        v.fade
                    } else {
                        1.0
                    };
                    *sample += at_bridge_sum * each * fade;
                    heard[0][i + k] += left_sum * each * fade;
                    heard[1][i + k] += right_sum * each * fade;
                    let gave = gave * each * fade;
                    shared[i + k] += gave;
                    v.gave[i + k] = gave;
                    let arriving = arriving_sum * each;
                    v.level = arriving.abs().max(v.level * (1.0 - dt / 0.05));
                    v.tall += (arriving.abs() - v.tall) * tall_c;
                    v.t += dt;
                }
                i += n;
            }
            let rung_out = v.level < SILENT && (v.released || v.t > 0.1) && (exciter != s::BOW || v.bow <= 0.0);
            if rung_out || (v.stolen && v.fade <= 0.0) {
                v.active = false;
            }
        }
        self.shared = shared;
        // The body, the same for every string, each side's resonances a little apart; or a
        // sampled one, convolved, the dry sound and the microphones held back as long as it takes.
        let body = param(params, s::BODY, 1.0).round() as usize;
        let modes = match body {
            1 => GUITAR,
            2 => VIOLIN,
            3 => CELLO,
            4 => PIANO,
            5 => BANJO,
            6 => KOTO,
            7 => BASS,
            _ => [(0.0, 1.0, 0.0); MODES],
        };
        if (body, width.to_bits() as u32) != self.body_kind {
            self.body_kind = (body, width.to_bits() as u32);
            for (side, sign) in [-1.0, 1.0].into_iter().enumerate() {
                for (filter, (freq, q, _)) in self.body[side].iter_mut().zip(&modes) {
                    filter.bandpass((freq * (1.0 + sign * BODY_SPREAD * width)).max(20.0), *q, rate);
                }
            }
        }
        let impulse = if body == s::SAMPLE_BODY { samples.first().and_then(|b| b.as_ref()).and_then(|b| self.found.find(b, rate as u32)) } else { None };
        if let Some(impulse) = &impulse {
            self.convolver.prepare(impulse);
        }
        for (j, x) in mix.iter().take(ctx.len).enumerate() {
            let amount = if body == 0 { 0.0 } else { (knobs.at(s::BODY_AMOUNT, j, 60.0) / 100.0).clamp(0.0, 1.0) };
            let blend = (knobs.at(s::MIC_MIX, j, 40.0) / 100.0).clamp(0.0, 1.0);
            let volume = db_to_gain(knobs.at(s::VOLUME, j, 0.0));
            let mut sides = [0.0; 2];
            let (dry, through, mics_heard) = match &impulse {
                Some(impulse) => {
                    let wet = self.convolver.next(impulse, [*x as f32, *x as f32], impulse.partitions());
                    let dry = self.convolver.delay_dry([*x as f32, *x as f32]);
                    let late = self.mic_delay[self.mic_at];
                    self.mic_delay[self.mic_at] = [heard[0][j], heard[1][j]];
                    self.mic_at = (self.mic_at + 1) % PARTITION;
                    ([dry[0] as f64, dry[1] as f64], [wet[0] as f64 * BODY_SAMPLE, wet[1] as f64 * BODY_SAMPLE], late)
                }
                None => ([*x; 2], [0.0; 2], [heard[0][j], heard[1][j]]),
            };
            for (side, y) in sides.iter_mut().enumerate() {
                let resonance: f64 = if impulse.is_some() { through[side] } else { self.body[side].iter_mut().zip(&modes).map(|(filter, (_, _, level))| filter.run(*x, 0) * level).sum::<f64>() * 1.6 };
                let through_body = dry[side] * (1.0 - amount) + resonance * amount;
                let mixed = through_body * (1.0 - blend) + mics_heard[side] * MIC_LEVEL * blend;
                // Any offset a bow leaves goes, below 10 Hz.
                self.dc[side] += (mixed - self.dc[side]) * (1.0 - (-TAU * 10.0 / rate).exp());
                *y = (mixed - self.dc[side]) * volume;
            }
            out.l[j] += sides[0] as f32;
            out.r[j] += sides[1] as f32;
        }
    }
}

/// How long the editor draws a note for: a pluck or a strike until it has rung down (60 dB), a bowed
/// one bowed for a second and let go.
pub fn length(params: &[f32]) -> f32 {
    (if param(params, s::EXCITER, 0.0).round() as usize == s::BOW { 1.0 + param(params, s::RELEASE, 200.0) / 1000.0 } else { param(params, s::DECAY, 4.0) }) as f32
}

/// One note at C3 for `seconds` at `rate`, both sides, a bowed one let go after a second: for the
/// editor to draw.
pub fn preview(params: &[f32], seconds: f32, rate: f32) -> (Vec<f32>, Vec<f32>) {
    let mut synth = StringSynth::new(rate);
    let bowed = param(params, s::EXCITER, 0.0).round() as usize == s::BOW;
    synth.note_on(NoteOn::held(60, 1.0), params);
    let (mut l, mut r) = (Vec::new(), Vec::new());
    let slice = super::dsp::SLICE;
    for frame in 0..(seconds * rate / slice as f32).ceil() as u64 {
        if bowed && frame as f32 * slice as f32 / rate >= 1.0 {
            synth.note_on(NoteOn::off(60), params);
        }
        let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: slice, tempo: 120.0, playing: true, frame: frame * slice as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
        let mut block = Block::default();
        synth.render(&ctx, params, &[], &mut block);
        l.extend_from_slice(&block.l);
        r.extend_from_slice(&block.r);
    }
    (l, r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustfft::FftPlanner;
    use rustfft::num_complex::Complex;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = crate::model::Device::create("String Synth", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// `note` played at `rate` for `seconds`, let go at `release` (seconds).
    fn play(params: &[f32], note: u8, rate: f32, seconds: f32, release: f32) -> Vec<f32> {
        let mut synth = StringSynth::new(rate);
        synth.note_on(NoteOn::held(note, 1.0), params);
        let mut out = Vec::new();
        let slice = super::super::dsp::SLICE;
        for frame in 0..(seconds * rate / slice as f32) as u64 {
            if frame as f32 * slice as f32 / rate >= release {
                synth.note_on(NoteOn::off(note), params);
            }
            let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: slice, tempo: 120.0, playing: true, frame: frame * slice as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        out
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    /// The level of each of the first `count` harmonics of `f0` in `x` (at `rate`), in dB.
    fn harmonics(x: &[f32], f0: f64, rate: f64, count: usize) -> Vec<f64> {
        let n = x.len().next_power_of_two() / 2;
        let x = &x[..n];
        let window = |i: usize| {
            let t = TAU * i as f64 / n as f64;
            0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
        };
        let mut s: Vec<Complex<f64>> = x.iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * window(i), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let bin = rate / n as f64;
        (1..=count)
            .map(|h| {
                let k = (h as f64 * f0 / bin).round() as usize;
                let peak = s[k.saturating_sub(4)..=(k + 4).min(n / 2 - 1)].iter().map(|c| c.norm()).fold(0.0, f64::max);
                20.0 * (peak / n as f64).max(1e-12).log10()
            })
            .collect()
    }

    /// The frequency of `x`'s strongest component near `near`, to a hundredth of a cent or so: the
    /// peak bin of a long window, refined between bins.
    fn frequency(x: &[f32], near: f64, rate: f64) -> f64 {
        let n = x.len().next_power_of_two() / 2;
        let mut s: Vec<Complex<f64>> = x[..n].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let bin = rate / n as f64;
        let around = ((near * 0.9 / bin) as usize)..((near * 1.1 / bin) as usize);
        let k = around.max_by(|a, b| s[*a].norm().total_cmp(&s[*b].norm())).unwrap();
        let (l, c, r) = (s[k - 1].norm().ln(), s[k].norm().ln(), s[k + 1].norm().ln());
        (k as f64 + 0.5 * (l - r) / (l - 2.0 * c + r)) * bin
    }

    #[test]
    fn a_plucked_string_is_in_tune_at_any_rate_and_pitch() {
        let params = values(&[(s::BODY, 0.0)]);
        for rate in [44100.0f32, 48000.0, 96000.0] {
            for note in [33u8, 57, 81, 93] {
                let x = play(&params, note, rate, 1.5, 9.0);
                let want = midi_hz(note as f64);
                let got = frequency(&x[(0.2 * rate) as usize..], want, rate as f64);
                let cents = 1200.0 * (got / want).log2();
                assert!(cents.abs() < 1.0, "{note} at {rate}: {cents:.2} cents off");
            }
        }
    }

    #[test]
    fn it_rings_down_over_its_decay_and_damping_dulls_the_highs() {
        let rate = 48000.0;
        let params = values(&[(s::BODY, 0.0), (s::DECAY, 2.0), (s::DAMPING, 0.0)]);
        let x = play(&params, 57, rate, 2.8, 9.0);
        let at = |t: f32| harmonics(&x[(t * rate) as usize..(t * rate) as usize + 16384], 220.0, rate as f64, 1)[0];
        let fall = at(0.3) - at(2.3);
        assert!((fall - 60.0).abs() < 6.0, "the fundamental falls {fall:.1} dB over 2 s of a 2 s decay");
        let bright = |damping: f32| {
            let x = play(&values(&[(s::BODY, 0.0), (s::DAMPING, damping)]), 57, rate, 1.2, 9.0);
            let h = harmonics(&x[(1.0 * rate) as usize..], 220.0, rate as f64, 8);
            h[7] - h[0]
        };
        assert!(bright(0.0) > bright(90.0) + 15.0, "damping takes the eighth harmonic down: {:.1} against {:.1} dB", bright(0.0), bright(90.0));
    }

    /// Both sides of `note` played for `seconds` at 48 kHz.
    fn sides(params: &[f32], note: u8, seconds: f32) -> (Vec<f32>, Vec<f32>) {
        let mut synth = StringSynth::new(48000.0);
        synth.note_on(NoteOn::held(note, 1.0), params);
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for frame in 0..(seconds * 48000.0 / 64.0) as u64 {
            let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            l.extend_from_slice(&block.l[..64]);
            r.extend_from_slice(&block.r[..64]);
        }
        (l, r)
    }

    #[test]
    fn the_mics_spread_it_and_mix_with_the_body_without_cancelling() {
        let correlation = |(l, r): (Vec<f32>, Vec<f32>)| {
            let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (*x * *y) as f64).sum::<f64>();
            dot(&l, &r) / (dot(&l, &l) * dot(&r, &r)).sqrt()
        };
        for exciter in [s::PLUCK, s::BOW] {
            let with = |edits: &[(usize, f32)]| {
                let mut all = vec![(s::EXCITER, exciter as f32)];
                all.extend_from_slice(edits);
                values(&all)
            };
            let (l, r) = sides(&with(&[(s::MIC_WIDTH, 0.0)]), 52, 0.5);
            assert_eq!(l, r, "{}: no width, no difference", s::EXCITERS[exciter]);
            let (l, r) = sides(&with(&[(s::MIC_MIX, 0.0), (s::BODY, 0.0)]), 52, 0.5);
            assert_eq!(l, r, "{}: the body alone in the middle", s::EXCITERS[exciter]);
            let c = correlation(sides(&with(&[(s::MIC_WIDTH, 100.0), (s::MIC_MIX, 70.0)]), 52, 0.5));
            assert!(c < 0.95, "{}: wide mics spread it: {c:.3}", s::EXCITERS[exciter]);
        }
        // Plucked in the middle, the bridge and the mics a quarter period apart each way once
        // cancelled its note when mixed.
        let fundamental = |blend: f32| {
            let x = play(&values(&[(s::BODY, 0.0), (s::POSITION, 50.0), (s::MIC_MIX, blend), (s::MIC_WIDTH, 0.0)]), 45, 48000.0, 1.0, 9.0);
            harmonics(&x[14400..], midi_hz(45.0), 48000.0, 1)[0]
        };
        let (body, mics, both) = (fundamental(0.0), fundamental(100.0), fundamental(40.0));
        assert!(both > body.min(mics) - 3.0, "mixed {both:.1} dB, the body {body:.1}, the mics {mics:.1}");
    }

    #[test]
    fn plucked_at_its_middle_it_has_no_even_harmonics() {
        let rate = 48000.0;
        let h = |position: f32| {
            let x = play(&values(&[(s::BODY, 0.0), (s::POSITION, position), (s::DAMPING, 0.0)]), 45, rate, 1.0, 9.0);
            harmonics(&x[(0.3 * rate) as usize..], midi_hz(45.0), rate as f64, 4)
        };
        let (middle, near) = (h(50.0), h(13.0));
        assert!(middle[1] < middle[0] - 40.0 && middle[3] < middle[0] - 40.0, "the middle: {middle:?}");
        assert!(near[1] > near[0] - 20.0, "near the bridge: {near:?}");
    }

    #[test]
    fn a_bowed_string_sings_while_bowed_and_stops_when_let_go() {
        let rate = 48000.0;
        let params = values(&[(s::EXCITER, s::BOW as f32), (s::BODY, 0.0), (s::DECAY, 1.0), (s::RELEASE, 100.0)]);
        let x = play(&params, 55, rate, 2.0, 1.2);
        let at = |a: f32, b: f32| rms(&x[(a * rate) as usize..(b * rate) as usize]);
        assert!(at(0.6, 0.8) > 0.02 && (at(0.9, 1.1) / at(0.6, 0.8) - 1.0).abs() < 0.3, "it holds its level: {} then {}", at(0.6, 0.8), at(0.9, 1.1));
        assert!(at(1.6, 2.0) < 1e-3 * at(0.6, 0.8), "and stops once let go: {}", at(1.6, 2.0));
        // At its pitch, not squealing.
        let got = frequency(&x[(0.4 * rate) as usize..(1.15 * rate) as usize], midi_hz(55.0), rate as f64);
        assert!((1200.0 * (got / midi_hz(55.0)).log2()).abs() < 10.0, "bowed at {got} Hz");
        assert!(x.iter().all(|v| v.is_finite() && v.abs() < 1.0));
    }

    #[test]
    fn it_is_as_loud_at_any_rate_and_about_as_loud_across_the_keys() {
        for exciter in [s::PLUCK, s::STRIKE, s::BOW] {
            let params = values(&[(s::EXCITER, exciter as f32), (s::BODY, 0.0)]);
            let loud = |note: u8, rate: f32| rms(&play(&params, note, rate, 0.5, 9.0));
            for note in [40u8, 60, 84] {
                let apart = 20.0 * (loud(note, 48000.0) / loud(note, 96000.0)).log10();
                assert!(apart.abs() < 1.0, "{} {note}: {apart:.2} dB louder at 48 kHz than 96", s::EXCITERS[exciter]);
            }
            let (low, mid, high) = (loud(40, 48000.0), loud(60, 48000.0), loud(84, 48000.0));
            for (note, level) in [(40, low), (84, high)] {
                let apart = 20.0 * (level / mid).log10();
                assert!(apart.abs() < 6.0, "{} {note}: {apart:.1} dB against C3", s::EXCITERS[exciter]);
            }
            assert!(mid > 0.05 && mid < 0.3, "{} at C3: {mid}", s::EXCITERS[exciter]);
        }
    }

    /// The worst jump in the highs (above 8 kHz) of a 20 ms window (longer than a low note's
    /// period, whose highs come as a pulse each time round) over the median of the 20 around it,
    /// in dB, among windows loud enough to hear (−80 dB), and when.
    fn worst_click(x: &[f32], rate: f32) -> (f64, f64) {
        let mut hp = Biquad::default();
        hp.highpass(8000.0, rate as f64);
        let y: Vec<f64> = x.iter().map(|v| hp.run(*v as f64, 0)).collect();
        let n = (0.02 * rate) as usize;
        let e: Vec<f64> = y.chunks(n).map(|c| c.iter().map(|v| v * v).sum::<f64>() / c.len() as f64).collect();
        let mut worst = (f64::MIN, 0.0);
        for k in 10..e.len().saturating_sub(10) {
            if e[k] < 1e-8 {
                continue;
            }
            let mut around: Vec<f64> = (k - 10..k + 10).filter(|j| *j != k).map(|j| e[j] + 1e-12).collect();
            around.sort_by(f64::total_cmp);
            let jump = 10.0 * (e[k] / around[around.len() / 2]).log10();
            if jump > worst.0 {
                worst = (jump, k as f64 * 0.02);
            }
        }
        worst
    }

    #[test]
    fn no_clicks_when_let_go_or_as_the_bow_lifts() {
        for exciter in [s::PLUCK, s::STRIKE, s::BOW] {
            for note in [45u8, 60, 76] {
                let x = play(&values(&[(s::EXCITER, exciter as f32), (s::BODY, 0.0)]), note, 48000.0, 2.0, 1.0);
                // From 100 ms in, past the attack.
                let (jump, at) = worst_click(&x[4800..], 48000.0);
                // The bow let go of the string at once as it lifted: 22 dB at A2.
                assert!(jump < 10.0, "{} {note}: the highs jump {jump:.1} dB at {:.3} s", s::EXCITERS[exciter], at + 0.1);
            }
        }
    }


    #[test]
    fn a_notes_timbre_moves_what_it_maps_for_that_note_alone() {
        use crate::model::ModSource;
        let device = crate::model::Device::create("String Synth", crate::model::Uid(1)).unwrap();
        // Timbre at its top takes a note up an octave (Tune's range is four).
        let routes = [Route { param: s::TUNE, source: ModSource::Timbre, amount: 0.25, scale: device.params[s::TUNE].scale() }];
        let params = values(&[(s::EXCITER, s::BOW as f32), (s::BODY, 0.0)]);
        let note = |timbre: f32| {
            let mut synth = StringSynth::new(48000.0);
            synth.express(&routes);
            synth.note_on(NoteOn::held(57, 1.0).on_channel(2), &params);
            synth.expression(Expression { channel: 2, kind: ExpressionKind::Timbre, value: timbre });
            let mut out = Vec::new();
            for frame in 0..(1.2 * 48000.0 / 64.0) as u64 {
                let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                let mut block = Block::default();
                synth.render(&ctx, &params, &[], &mut block);
                out.extend_from_slice(&block.l);
            }
            out
        };
        let (up, middle) = (note(1.0), note(0.5));
        let hz = |x: &[f32], near: f64| frequency(&x[(0.4 * 48000.0) as usize..], near, 48000.0);
        assert!((hz(&middle, 220.0) - 220.0).abs() < 2.0, "in the middle it stays: {}", hz(&middle, 220.0));
        assert!((hz(&up, 440.0) - 440.0).abs() < 4.0, "at the top an octave up: {}", hz(&up, 440.0));
    }

    #[test]
    fn its_extremes_play_without_a_fault() {
        // At the top of the keys, played and heard at the bridge or the middle, wide or not: the
        // stretch to the bridge at its shortest once had a mic read a sample less than none back.
        for exciter in [s::PLUCK, s::BOW] {
            for (position, mic, width) in [(2.0, 2.0, 100.0), (2.0, 50.0, 100.0), (50.0, 2.0, 0.0), (50.0, 50.0, 100.0)] {
                let params = values(&[(s::EXCITER, exciter as f32), (s::POSITION, position), (s::MIC_POSITION, mic), (s::MIC_WIDTH, width), (s::MIC_MIX, 100.0), (s::TUNE, 24.0)]);
                for note in [0u8, 60, 108, 127] {
                    for rate in [22050.0f32, 48000.0, 192000.0] {
                        let x = play(&params, note, rate, 0.05, 9.0);
                        assert!(x.iter().all(|v| v.is_finite()), "{} at {note}, {rate}", s::EXCITERS[exciter]);
                    }
                }
            }
        }
    }

    #[test]
    fn the_presets_play_and_stay_under_full_scale() {
        let presets = crate::presets::built_in("String Synth");
        assert!(presets.len() >= 14, "{}", presets.len());
        for preset in presets {
            let mut device = crate::model::Device::create("String Synth", crate::model::Uid(1)).unwrap();
            preset.apply(&mut device);
            let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            for note in [36u8, 60, 84] {
                let x = play(&params, note, 48000.0, 1.5, 1.0);
                let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
                assert!(peak < 1.0 && rms(&x[..48000]) > 0.01, "{} at {note}: peak {peak}, {}", preset.name, rms(&x[..48000]));
            }
        }
    }

    #[test]
    fn a_soft_pluck_at_the_top_is_as_loud_as_one_in_the_middle_and_a_soft_strike_misses_no_harmonic() {
        let rate = 48000.0;
        // A soft pluck once pushed for longer than a high note's period, and C7 came out 20 dB
        // under C4.
        let loud = |note: u8| {
            let mut synth = StringSynth::new(rate);
            let params = values(&[(s::BODY, 0.0), (s::HARDNESS, 35.0)]);
            synth.note_on(NoteOn::held(note, 0.4), &params);
            let mut x = Vec::new();
            for frame in 0..(0.3 * rate / 64.0) as u64 {
                let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                let mut block = Block::default();
                synth.render(&ctx, &params, &[], &mut block);
                x.extend_from_slice(&block.l);
            }
            rms(&x)
        };
        let apart = 20.0 * (loud(96) / loud(60)).log10();
        assert!(apart.abs() < 6.0, "a soft C7 is {apart:.1} dB from a soft C4");
        // A soft strike's push, half a sine, had a null at its fourth harmonic (23 dB down at C4).
        let mut synth = StringSynth::new(rate);
        let params = values(&[(s::EXCITER, s::STRIKE as f32), (s::BODY, 0.0), (s::HARDNESS, 40.0), (s::DAMPING, 20.0)]);
        synth.note_on(NoteOn::held(60, 0.4), &params);
        let mut x = Vec::new();
        for frame in 0..(0.5 * rate / 64.0) as u64 {
            let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, &params, &[], &mut block);
            x.extend_from_slice(&block.l);
        }
        let h = harmonics(&x[(0.03 * rate) as usize..], midi_hz(60.0), rate as f64, 5);
        let loudest = h.iter().cloned().fold(f64::MIN, f64::max);
        assert!(h.iter().all(|l| *l > loudest - 15.0), "the first five harmonics: {h:?}");
    }

    #[test]
    fn a_let_go_note_is_damped_over_the_release() {
        let rate = 48000.0;
        let x = play(&values(&[(s::BODY, 0.0), (s::DECAY, 10.0), (s::RELEASE, 100.0)]), 60, rate, 1.0, 0.3);
        let before = rms(&x[(0.2 * rate) as usize..(0.3 * rate) as usize]);
        let after = rms(&x[(0.5 * rate) as usize..(0.6 * rate) as usize]);
        assert!(after < before * 1e-3, "{before} then {after}");
    }

    /// Notes as (start s, end s, pitch, velocity), the whole lasting `seconds`, with `samples`.
    fn play_notes(params: &[f32], notes: &[(f32, f32, u8, f32)], rate: f32, seconds: f32, samples: &[Option<Arc<AudioBuffer>>]) -> Vec<f32> {
        let mut synth = StringSynth::new(rate);
        let mut out = Vec::new();
        let slice = super::super::dsp::SLICE;
        let (mut started, mut ended) = (vec![false; notes.len()], vec![false; notes.len()]);
        for frame in 0..(seconds * rate / slice as f32) as u64 {
            let t = frame as f32 * slice as f32 / rate;
            for (k, n) in notes.iter().enumerate() {
                if !started[k] && t >= n.0 {
                    started[k] = true;
                    synth.note_on(NoteOn::held(n.2, n.3), params);
                }
                if started[k] && !ended[k] && t >= n.1 {
                    ended[k] = true;
                    synth.note_on(NoteOn::off(n.2), params);
                }
            }
            let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: slice, tempo: 120.0, playing: true, frame: frame * slice as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, params, samples, &mut block);
            out.extend_from_slice(&block.l);
        }
        out
    }

    /// Partial `h`'s frequency against `h * f0`, in cents, over `x`'s first power-of-two samples.
    fn stretch(x: &[f32], f0: f64, h: usize, rate: f64) -> f64 {
        let got = frequency(x, h as f64 * f0, rate);
        1200.0 * (got / (h as f64 * f0)).log2()
    }

    fn centroid(x: &[f32], rate: f64) -> f64 {
        let n = x.len().next_power_of_two() / 2;
        let mut s: Vec<Complex<f64>> = x[..n].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let (w, t) = s[..n / 2].iter().enumerate().fold((0.0, 0.0), |(w, t), (k, c)| (w + c.norm_sqr() * k as f64, t + c.norm_sqr()));
        w / t.max(1e-12) * rate / n as f64
    }

    fn off_db(x: &[f32], f0: f32, rate: f32) -> f64 {
        super::super::measure::db(super::super::measure::folded(x, f0, rate))
    }

    fn level_db(x: &[f32]) -> f32 {
        20.0 * rms(x).max(1e-9).log10()
    }

    /// How long the component of `x` at `hz` takes to fall 60 dB: the slope of its level over
    /// windows of 8192 samples 2048 apart, until it is 50 dB down.
    fn t60(x: &[f32], hz: f64, rate: f64) -> f64 {
        let (n, hop) = (8192, 2048);
        let k = (hz * n as f64 / rate).round() as usize;
        let levels: Vec<f64> = (0..)
            .map(|j| j * hop)
            .take_while(|a| a + n <= x.len())
            .map(|a| {
                let mut s: Vec<Complex<f64>> = x[a..a + n].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
                FftPlanner::new().plan_fft_forward(n).process(&mut s);
                20.0 * s[k - 2..=k + 2].iter().map(|c| c.norm()).fold(1e-30, f64::max).log10()
            })
            .collect();
        let top = levels.iter().cloned().fold(f64::MIN, f64::max);
        let points: Vec<(f64, f64)> = levels.iter().enumerate().take_while(|(_, l)| **l > top - 50.0).map(|(j, l)| ((j * hop) as f64 / rate, *l)).collect();
        let m = points.len() as f64;
        let (mx, my) = (points.iter().map(|p| p.0).sum::<f64>() / m, points.iter().map(|p| p.1).sum::<f64>() / m);
        let slope = points.iter().map(|(x, y)| (x - mx) * (y - my)).sum::<f64>() / points.iter().map(|(x, _)| (x - mx).powi(2)).sum::<f64>();
        -60.0 / slope
    }

    #[test]
    fn the_top_of_the_keys_rings_as_its_decay_has_it_from_note_to_note() {
        // Read between samples by cubics, the loop lost its highs by where between samples each
        // note's delay fell: undamped at a 4 s Decay, from C6 up the fundamental rang 3.45 to
        // 3.98 s, and the second partial 1.03 to 3.64 s, from one semitone to the next 3.61 then
        // 2.83 then 2.36 s. Through allpasses only the loss filter damps the loop.
        let rate = 48000.0;
        let params = values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::DAMPING, 0.0), (s::DECAY, 4.0)]);
        let mut last = f64::NAN;
        for note in 84u8..=96 {
            let x = play(&params, note, rate, 4.0, 9.0);
            let f0 = midi_hz(note as f64);
            let first = t60(&x[2400..], f0, rate as f64);
            assert!((first / 4.0 - 1.0).abs() < 0.03, "{note}: the fundamental rings {first:.2} s");
            let second = t60(&x[2400..], 2.0 * f0, rate as f64);
            assert!(second > 2.6, "{note}: the second partial rings {second:.2} s");
            assert!(last.is_nan() || (second / last - 1.0).abs() < 0.1, "{note}: the second partial rings {second:.2} s, a semitone down {last:.2}");
            last = second;
        }
    }

    #[test]
    fn it_stays_bounded_at_its_extremes_held_long() {
        // The longest Decay, no damping, three strings feeding each other through the bridge, as
        // stiff and as tense as it goes, with vibrato: nothing grows, from the bottom to the top.
        for exciter in [s::PLUCK, s::STRIKE, s::BOW] {
            let params = values(&[(s::EXCITER, exciter as f32), (s::BODY, 0.0), (s::DECAY, 30.0), (s::DAMPING, 0.0), (s::STRINGS, 3.0), (s::DETUNE, 100.0), (s::SYMPATHY, 100.0), (s::STIFFNESS, 100.0), (s::TENSION, 100.0), (s::VIBRATO, 100.0), (s::PRESSURE, 100.0), (s::HARDNESS, 100.0)]);
            for note in [12u8, 36, 60, 96, 120] {
                let x = play(&params, note, 48000.0, 8.0, 9.0);
                let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
                assert!(x.iter().all(|v| v.is_finite()) && peak < 4.0, "{} {note}: peak {peak}", s::EXCITERS[exciter]);
                // Never louder late than early (the strings beat, so by the loudest half second).
                let loudest = |x: &[f32]| x.chunks(24000).map(rms).fold(0.0f32, f32::max);
                let (early, late) = (loudest(&x[..4 * 48000]), loudest(&x[5 * 48000..]));
                assert!(late <= early * 1.2 + 1e-6, "{} {note}: {early} then {late}", s::EXCITERS[exciter]);
            }
        }
    }

    #[test]
    fn a_stiff_string_stretches_its_upper_partials() {
        // Four allpasses of three samples stretched C4's eighth partial 5 cents, their corner
        // above its partials.
        let rate = 48000.0;
        let stretched = |note: u8, stiffness: f32, rate: f32, h: usize| {
            let x = play(&values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::STIFFNESS, stiffness)]), note, rate, 1.0, 9.0);
            stretch(&x[(0.05 * rate) as usize..(0.05 * rate) as usize + 32768], midi_hz(note as f64), h, rate as f64)
        };
        assert!(stretched(60, 0.0, rate, 8).abs() < 2.0, "none: {:.1}", stretched(60, 0.0, rate, 8));
        let eighth = stretched(60, 100.0, rate, 8);
        assert!((25.0..65.0).contains(&eighth), "C4 at full: the eighth partial {eighth:.1} cents sharp");
        assert!((stretched(60, 100.0, 96000.0, 8) - eighth).abs() < 6.0, "the same at 96 kHz: {:.1}", stretched(60, 100.0, 96000.0, 8));
        assert!(stretched(36, 100.0, rate, 8) > 5.0, "C2 at full: {:.1}", stretched(36, 100.0, rate, 8));
        assert!(stretched(84, 50.0, rate, 3) > 6.0, "C6 at half, its third: {:.1}", stretched(84, 50.0, rate, 3));
    }

    #[test]
    fn three_strings_beat_and_the_sounding_strings_set_each_other_ringing() {
        let rate = 48000.0;
        let x = play(&values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::STRINGS, 3.0), (s::DETUNE, 60.0)]), 60, rate, 3.0, 9.0);
        let steps: Vec<f32> = x[4800..].chunks(4800).take(28).map(level_db).collect();
        let rises = steps.windows(2).map(|w| w[1] - w[0]).fold(f32::MIN, f32::max);
        assert!(rises > 1.0, "three detuned strings beat: the level rises {rises:.1} dB between tenths of a second as they do");
        // A string held silent (plucked barely) a twelfth under a plucked one rings at its note
        // once that one is damped; and a dozen strings together die away.
        let ringing = |sympathy: f32| {
            let p = values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::SYMPATHY, sympathy), (s::DECAY, 20.0), (s::RELEASE, 30.0)]);
            let x = play_notes(&p, &[(0.0, 9.0, 48, 0.02), (0.5, 0.7, 67, 1.0)], rate, 2.5, &[]);
            let a = (2.0 * rate) as usize;
            let n = 16384;
            let mut s: Vec<Complex<f64>> = x[a..a + n].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
            FftPlanner::new().plan_fft_forward(n).process(&mut s);
            let k = (392.0 * n as f64 / rate as f64).round() as usize;
            20.0 * s[k - 3..=k + 3].iter().map(|c| c.norm()).fold(0.0, f64::max).log10()
        };
        // 11 dB: more took twice what an octave held at full gives back, and grew.
        assert!(ringing(100.0) > ringing(0.0) + 10.0, "sympathy: {:.0} dB against {:.0}", ringing(100.0), ringing(0.0));
        let p = values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::SYMPATHY, 100.0), (s::DECAY, 30.0)]);
        let notes: Vec<(f32, f32, u8, f32)> = (0..12).map(|k| (0.0, 9.0, 48 + k as u8, 1.0)).collect();
        let x = play_notes(&p, &notes, rate, 6.0, &[]);
        assert!(level_db(&x[(5.5 * rate) as usize..]) < level_db(&x[(0.5 * rate) as usize..rate as usize]) - 6.0, "a dozen strings don't grow on each other");
    }

    #[test]
    fn chords_held_and_let_go_never_grow_on_each_other() {
        // What the bridge took from each note went whole into every other one: the 12-String
        // Guitar's chord of eight let go grew 60 dB a second, two Sitar notes let go never died,
        // and two Banjo notes an octave apart held at full Sympathy grew without bound.
        let rate = 48000.0;
        let chords: [&[u8]; 5] = [&[60, 67], &[60, 72], &[48, 67], &[48, 52, 55], &[36, 43, 48, 52, 55, 60, 64, 67]];
        for name in ["12-String Guitar", "Sitar", "Banjo", "Pizzicato", "Kalimba", "Soft Mallet", "Harpsichord"] {
            for sympathy in [None, Some(100.0)] {
                let mut d = crate::model::Device::create("String Synth", crate::model::Uid(1)).unwrap();
                crate::presets::built_in_named("String Synth", name).unwrap().apply(&mut d);
                if let Some(v) = sympathy {
                    d.params[s::SYMPATHY].value = d.params[s::SYMPATHY].normalize(v);
                }
                let params: Vec<f32> = d.params.iter().map(|p| p.denormalize(p.value)).collect();
                let release = params[s::RELEASE].max(1.0) / 1000.0;
                for chord in chords {
                    let notes: Vec<(f32, f32, u8, f32)> = chord.iter().map(|&n| (0.0, 2.0, n, 0.8)).collect();
                    let x = play_notes(&params, &notes, rate, 4.0, &[]);
                    let peak = |a: f32, b: f32| x[(a * rate) as usize..(b * rate) as usize].iter().fold(0.0f32, |m, v| if v.is_finite() { m.max(v.abs()) } else { f32::INFINITY });
                    let first = peak(0.0, 0.5);
                    let (held, after) = (peak(1.5, 2.0), peak(2.0 + (8.0 * release).clamp(0.5, 1.5), 4.0));
                    assert!(held < first, "{name} at {sympathy:?}, {chord:?} held: {first} then {held}");
                    assert!(after < 0.05 * first, "{name} at {sympathy:?}, {chord:?} let go: {first} then {after}");
                }
            }
        }
    }

    #[test]
    fn legato_slides_and_hammers_on_and_mono_plucks_or_bows_again() {
        let rate = 48000.0;
        let notes = [(0.0, 1.2, 60u8, 0.8f32), (0.5, 1.0, 67, 0.8)];
        let hz = |x: &[f32], t: f32, near: f64| frequency(&x[(t * rate) as usize..(t * rate) as usize + 4096], near, rate as f64);
        let at = |x: &[f32], a: f32, b: f32| level_db(&x[(a * rate) as usize..(b * rate) as usize]);
        let played = |exciter: usize, voicing: usize| play_notes(&values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::EXCITER, exciter as f32), (s::VOICES, voicing as f32), (s::GLIDE, 40.0)]), &notes, rate, 1.5, &[]);
        let x = played(s::PLUCK, s::LEGATO);
        assert!((hz(&x, 0.6, 392.0) - 392.0).abs() < 4.0 && (hz(&x, 1.1, 261.6) - 261.6).abs() < 3.0, "a pluck slurs to G4 and falls back to the held C4: {} and {}", hz(&x, 0.6, 392.0), hz(&x, 1.1, 261.6));
        let hammer = at(&x, 0.55, 0.65) - at(&x, 0.4, 0.5);
        assert!((0.5..8.0).contains(&hammer), "a hammer-on, plucked softly: {hammer:.1} dB");
        let x = played(s::PLUCK, s::MONO);
        assert!(at(&x, 0.55, 0.65) - at(&x, 0.4, 0.5) > hammer + 1.0, "mono plucks again in full");
        let x = played(s::BOW, s::LEGATO);
        assert!((at(&x, 0.5, 0.6) - at(&x, 0.4, 0.5)).abs() < 1.5 && (hz(&x, 0.7, 392.0) - 392.0).abs() < 4.0, "a bowed slur keeps its level: {:.1} dB, {}", at(&x, 0.5, 0.6) - at(&x, 0.4, 0.5), hz(&x, 0.7, 392.0));
        let x = played(s::BOW, s::MONO);
        let dip = x[(0.5 * rate) as usize..(0.65 * rate) as usize].chunks(480).map(level_db).fold(f32::MAX, f32::min);
        assert!(dip < at(&x, 0.4, 0.5) - 3.0, "a bow change: {:.1} dB", dip - at(&x, 0.4, 0.5));
    }

    #[test]
    fn vibrato_comes_in_after_the_onset() {
        let rate = 48000.0;
        let x = play(&values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::VIBRATO, 100.0), (s::VIBRATO_RATE, 5.5), (s::DECAY, 10.0)]), 60, rate, 2.0, 9.0);
        let swing = |from: f32, to: f32| {
            let mut hz = Vec::new();
            let mut t = from;
            while t < to {
                let a = (t * rate) as usize;
                hz.push(frequency(&x[a..a + 2048], 261.6, rate as f64));
                t += 0.01;
            }
            let (lo, hi) = hz.iter().fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
            1200.0 * (hi / lo).log2()
        };
        let (early, late) = (swing(0.03, 0.15), swing(1.0, 1.4));
        assert!(late > 30.0 && early < 0.5 * late, "{early:.0} cents early, {late:.0} late");
    }

    #[test]
    fn tension_takes_a_hard_pluck_sharp_then_lets_it_settle() {
        let rate = 48000.0;
        let sharp = |tension: f32, t: f32| {
            let x = play(&values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::TENSION, tension), (s::HARDNESS, 90.0)]), 52, rate, 1.5, 9.0);
            let a = (t * rate) as usize;
            1200.0 * (frequency(&x[a..a + 8192], midi_hz(52.0), rate as f64) / midi_hz(52.0)).log2()
        };
        assert!(sharp(100.0, 0.0) > 15.0 && sharp(100.0, 0.8) < 5.0, "at full: {:.0} cents at the start, {:.0} at 800 ms", sharp(100.0, 0.0), sharp(100.0, 0.8));
        assert!(sharp(0.0, 0.0) < 3.0, "none: {:.0}", sharp(0.0, 0.0));
    }

    #[test]
    fn the_pick_scrapes_and_the_bow_hair_rasps() {
        let rate = 48000.0;
        let played = |exciter: usize, noise: f32| play(&values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::EXCITER, exciter as f32), (s::NOISE, noise)]), 60, rate, 1.5, 1.2);
        let early = |x: &[f32]| centroid(&x[..(0.03 * rate) as usize], rate as f64);
        // A scrape tilted with the pluck was 36 dB under it and changed nothing.
        assert!(early(&played(s::PLUCK, 100.0)) > 2.0 * early(&played(s::PLUCK, 0.0)), "the scrape brightens the first 30 ms: {:.0} against {:.0} Hz", early(&played(s::PLUCK, 100.0)), early(&played(s::PLUCK, 0.0)));
        let steady = |x: &[f32]| off_db(&x[(0.5 * rate) as usize..(1.0 * rate) as usize], 261.6, rate);
        let (clean, rough) = (steady(&played(s::BOW, 0.0)), steady(&played(s::BOW, 100.0)));
        assert!(clean < -40.0 && rough > clean + 10.0, "the hair rasps: {rough:.1} dB against {clean:.1}");
    }

    #[test]
    fn a_touch_at_a_node_sounds_the_harmonic_and_a_finger_at_the_nut_dulls_the_string() {
        let rate = 48000.0;
        let levels = |exciter: usize, touch: f32, finger: f32| {
            let x = play(&values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::EXCITER, exciter as f32), (s::TOUCH, touch), (s::FINGER, finger), (s::POSITION, 13.0)]), 48, rate, 1.5, 1.2);
            let from = (0.1 * rate) as usize;
            harmonics(&x[from..from + 32768], midi_hz(48.0), rate as f64, 12)
        };
        for (touch, h) in [(1usize, 2usize), (2, 3), (3, 4)] {
            let l = levels(s::PLUCK, touch as f32, 0.0);
            assert!(l[h - 1] > l[0] + 30.0, "plucked, touched at a {}: harmonic {h} {:.0} dB over the note", s::TOUCHES[touch], l[h - 1] - l[0]);
        }
        let l = levels(s::BOW, 1.0, 0.0);
        assert!(l[1] > l[0] + 30.0, "bowed, touched at a half: {:.0} dB", l[1] - l[0]);
        let (open, fingered) = (levels(s::PLUCK, 0.0, 0.0), levels(s::PLUCK, 0.0, 100.0));
        assert!(fingered[8] < open[8] - 20.0 && (fingered[0] - open[0]).abs() < 3.0, "the ninth harmonic {:.0} dB down, the note {:.0}", open[8] - fingered[8], fingered[0] - open[0]);
    }

    #[test]
    fn a_chord_strums_low_to_high() {
        let rate = 48000.0;
        let chord = [(0.0, 9.0, 52u8, 0.9f32), (0.0, 9.0, 59, 0.9), (0.0, 9.0, 64, 0.9), (0.0, 9.0, 67, 0.9)];
        let first_against_later = |strum: f32| {
            let x = play_notes(&values(&[(s::BODY, 0.0), (s::MIC_MIX, 0.0), (s::STRUM, strum)]), &chord, rate, 0.5, &[]);
            level_db(&x[..480]) - level_db(&x[4320..4800])
        };
        assert!(first_against_later(30.0) < -3.0 && first_against_later(0.0) > -1.0, "{:.1} dB strummed, {:.1} together", first_against_later(30.0), first_against_later(0.0));
    }

    #[test]
    fn bodies_colour_the_string_and_a_sampled_body_convolves_a_partition_late() {
        let rate = 48000.0;
        let through = |body: usize, samples: &[Option<Arc<AudioBuffer>>]| play_notes(&values(&[(s::BODY, body as f32), (s::MIC_MIX, 0.0), (s::BODY_AMOUNT, 60.0)]), &[(0.0, 9.0, 48, 1.0)], rate, 1.5, samples);
        let bright = |x: &[f32]| centroid(&x[(0.05 * rate) as usize..(0.6 * rate) as usize], rate as f64);
        let none = bright(&through(0, &[]));
        assert!(bright(&through(5, &[])) > none && bright(&through(6, &[])) < none && bright(&through(4, &[])) < none, "banjo brighter, koto and piano darker than none: {:.0}, {:.0}, {:.0} against {none:.0}", bright(&through(5, &[])), bright(&through(6, &[])), bright(&through(4, &[])));
        // A sampled body: a short, decaying, filtered noise, as a body's response would be.
        let mut seed = 7u32;
        let ir: Vec<f32> = (0..4800).map(|i| super::super::dsp::white(&mut seed) as f32 * (-(i as f32) / 800.0).exp()).collect();
        let buffer = Arc::new(AudioBuffer::new(48000, ir.clone(), ir));
        super::super::reverb::ensure_impulse(&buffer, 48000);
        let x = through(s::SAMPLE_BODY, &[Some(buffer)]);
        let dry = through(0, &[]);
        let starts = |x: &[f32]| x.iter().position(|v| v.abs() > 1e-4).unwrap_or(0);
        assert!((starts(&x) as i64 - starts(&dry) as i64 - super::super::reverb::PARTITION as i64).abs() <= 2, "{} against {}", starts(&x), starts(&dry));
        assert!(x.iter().all(|v| v.is_finite() && v.abs() < 1.0) && (level_db(&x[24000..48000]) - level_db(&dry[24000..48000])).abs() < 8.0, "about as loud through it: {:.1} against {:.1} dB", level_db(&x[24000..48000]), level_db(&dry[24000..48000]));
    }
}
