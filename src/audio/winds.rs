//! The Wind Synth: a bore as a digital waveguide, blown through a reed, across a jet or between the
//! lips (the STK's clarinet, flute and brass, after J. O. Smith and P. Cook), the reed's bore a
//! cylinder or a cone. The pressure in the bore runs to its open end and back, losing some of its
//! highs there; at the mouthpiece the breath meets it through something that opens and closes by
//! the difference between them, and that keeps the bore sounding at its note. A note sounds in the
//! register the instrument would at its pitch: overblown, the bore is fingered for the mode below
//! and a register hole spoils its fundamental, or the lips pick the partial. Its filters are set in
//! Hz and its delays less what they turn the phase by at the note, so it plays in tune and alike at
//! any rate. Played Mono or Legato, a new note retunes the sounding bore while the breath goes on.

use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use super::dsp::{Biquad, Block, Context, Expression, ExpressionKind, Glides, Instrument, NoteOn, Route, Routes, db_to_gain, midi_hz, param, white};
use super::strings::Line;
use crate::audio_data::AudioBuffer;
use crate::model::winds as w;

const VOICES: usize = 8;
/// The most parameters notes' expressions move, and the most keys held at once in Mono or Legato.
const ROUTES: usize = 64;
const HELD: usize = 64;
const SPARE: usize = 2;
const LOWEST: f64 = 20.0;
const SHORTEST: f64 = 2.5;
const STEAL_FADE: f64 = 0.005;
const SILENT: f64 = 1e-5;
/// How much of each instrument reaches the output, and how much its open end reflects.
const REED_OUT: f64 = 0.35;
const FLUTE_OUT: f64 = 0.1;
/// The reed: how far open it sits unblown, how much of the pressure across it a stiff and a soft
/// one (the Embouchure) let through at the breath it is blown with (the player sets the lip to the
/// breath, so it sits as far open and gives as much however hard it is blown, speaking in 60 to
/// 120 ms at any note; with a fixed table, the STK's, a soft note at C2 took 400), the breath
/// behind it from the softest to the hardest note, and the resonance above which it can't follow
/// the pressure (pinched at full breath, the STK's reed squeaked up a twelfth at C4 to G4).
const REED_OPEN: f64 = 0.3;
const REED_GIVE: (f64, f64) = (0.4, 0.55);
const REED_BREATH: (f64, f64) = (0.4, 0.9);
const REED_RESONANCE: f64 = 2500.0;
/// The reed's bore loses its highs along its walls: a one-pole lowpass in its loop this many
/// harmonics over the note. It gives the note the edge over the twelfth above it, which grows three
/// times as fast in time: without it, which register a low or a bright note spoke in was down to
/// chance in its attack (C2 and a bright C4 jumped to the twelfth).
const WALL_LOSS: f64 = 10.0;
/// The cone: a bore open at both ends blown through the reed this far along it from the
/// mouthpiece end (the STK's Saxofony). Open at both ends it sounds every harmonic, its round trip
/// a whole period, and the pressure at the reed has no steady part, so the reed sits where the
/// breath puts it. (A cylinder closed by the reed with its apex's reflection, an allpass turning
/// the wave over at the note, fed the reed back positively at every low frequency, and the bore
/// heaved at 20 to 40 Hz above G4.)
const CONE_BLOW: f64 = 0.36;
/// Overblown, the register hole lets this much of the bore's own fundamental out each round trip,
/// and the flute's jet is this much shorter.
const HOLE_LOSS: f64 = 0.7;
const OVERBLOWN_JET: f64 = 0.8;
/// Where each instrument breaks into its upper register at Tune 0, in Hz: a clarinet's (its
/// written B flat), a saxophone's octave key, a flute's second octave (its third, the bore's
/// third mode, never locked: C7 went a whole tone flat and all noise, where the second mode
/// plays it clean); and brass's pedal note, its bore's own fundamental, whose partials the lips
/// pick.
const REED_BREAK: f64 = 415.0;
const CONE_BREAK: f64 = 350.0;
const FLUTE_BREAK: f64 = 587.0;
const BRASS_PEDAL: f64 = 130.8;
/// How far off the edge the flute's jet hits it (straight at it, as the STK's, it sounds only odd
/// harmonics), how sharply the softest and hardest notes swing it, how much it bends the same way
/// either side (its even harmonics: with the jet's own feedback cancelling the second, it was 44 dB
/// under the note), the jet's own response in harmonics of the note (it amplifies its note, not the
/// harmonics above), its bore's round trip in periods of the note, and where what it sounds starts
/// to fall away, in harmonics of the note, blown softest and hardest.
const JET_OFFSET: f64 = 0.1;
const FLUTE_DRIVE: (f64, f64) = (3.0, 5.0);
const JET_BEND: f64 = 0.6;
const JET_RESPONSE: f64 = 1.25;
const FLUTE_TRIP: f64 = 1.0;
const FLUTE_TOP: (f64, f64) = (2.0, 4.5);
const BRASS_OUT: f64 = 3.0;
/// The lips' resonance: its Q, and how far open a steady push leaves them, the same at every note,
/// rate and breath (the player sets the embouchure to the breath: opened by a fixed gain, a soft
/// low note never spoke and a loud one took a second). (The STK's lips are 42 Hz wide at any note
/// with a fixed input gain: two octaves under C4 a steady push opened them sixteen times as far,
/// holding them wide open, and they never spoke.) Damped this much (a Q of 3) they follow the bore:
/// sharper (a Q of 12.5) they rang at their own frequency and beat against it, the note warbling
/// 30 Hz either side (its off-harmonic energy 10 dB under it at C4, more than it above C5).
const LIP_Q: f64 = 3.0;
const LIP_REST: f64 = 0.8;
/// The bell keeps this much of what reaches it, and what it keeps falls away over this at Tune 0
/// (it radiates the highs), never under this many times the note: the player's embouchure makes
/// up for a bell that reflects little at a high note.
const BELL_KEEP: f64 = 0.85;
const BELL_CUT: f64 = 1200.0;
const BELL_OVER: f64 = 1.5;
/// Brass played harder: its bell lifting the highs over 1.2 kHz from 6 dB down (barely blown) to
/// 15 dB up (blown as hard as it goes); its wave steepening in the bore, a crest arriving this
/// many ms sooner at full pressure (what gives a loud bore its brass); and louder, by its force to
/// this power.
const BRASSY_AT: f64 = 1200.0;
const BRASSY: (f64, f64) = (-6.0, 15.0);
const STEEP_MS: f64 = 0.1;
const LOUDER: f64 = 1.2;
/// The tongue: how much over its level the breath overshoots at a note's start, at full Tongue and
/// velocity, how long the push lasts, how far the tongue shortens the Attack, and how far the
/// breath drops when a Mono note is tongued again.
const TONGUE_PUSH: f64 = 0.8;
const TONGUE_T: f64 = 0.02;
const TONGUE_QUICK: f64 = 0.7;
const TONGUE_DIP: f64 = 0.4;
/// Flutter tongue's rate; the growl's note under the played one (not a harmonic of it, so they
/// beat) and how far it moves each instrument's breath (brass's lips make the most of it: at 0.4
/// a trumpet's note was all growl).
const FLUTTER_HZ: f64 = 28.0;
const GROWL_RATIO: f64 = 0.7;
const GROWL_DEPTH: [f64; 4] = [0.4, 0.4, 0.4, 0.15];
/// Turbulence: where the breath's noise sits, in Hz; how much of it goes into the bore with the
/// breath at full Noise and how much straight from the mouth, for each instrument (brass's lips
/// make the most of what goes in, a flute's mouth is the nearest the listener); and how much
/// louder the tongue's push makes it.
const TURBULENCE_HZ: f64 = 3000.0;
const NOISE_IN: [f64; 4] = [0.4, 0.4, 0.4, 0.2];
const NOISE_OUT: [f64; 4] = [0.1, 0.1, 0.25, 0.03];
const PUFF: f64 = 2.0;
/// Vibrato: how much of it is breath rather than pitch for each instrument (a flute's is nearly
/// all breath, brass's the lips), its depth in cents and breath at full, how long it takes to come
/// in after the onset, and how far its rate wanders.
const VIBRATO_BREATH: [f64; 4] = [0.5, 0.45, 0.85, 0.3];
const VIBRATO_CENTS: f64 = 40.0;
const VIBRATO_SWELL: f64 = 0.12;
const VIBRATO_IN: f64 = 0.35;
const VIBRATO_WANDER: f64 = 0.08;

struct Voice {
    active: bool,
    age: u64,
    note: u8,
    velocity: f64,
    end: f64,
    channel: u8,
    bend: f64,
    released: bool,
    stolen: bool,
    fade: f64,
    /// The note it plays, in semitones, and the one it slides to at this many a second.
    pitch: f64,
    target: f64,
    slide: f64,
    /// The bore, and the flute's jet across its mouth (the cone's bore from the reed to its
    /// mouthpiece end).
    bore: Line,
    jet: Line,
    /// The open end's loss filter, the lips' resonance, and what holds back an offset.
    end_filter: Biquad,
    lips: Biquad,
    /// The jet's response, falling away above the note: it amplifies its own note, not the harmonics
    /// above.
    jet_filter: Biquad,
    /// Brass's bell: what it radiates better the higher (a first-order highpass at twice the note),
    /// how much brighter it is blown harder, what it reflects back (a lowpass), and its mute.
    radiate: Biquad,
    brassy: Biquad,
    bell: Biquad,
    mute: [Biquad; 2],
    /// The register hole; the breath's turbulence.
    hole: Biquad,
    turbulence: Biquad,
    dc: f64,
    /// The reed's own response: it can't follow the pressure across it above its resonance.
    reed_lag: f64,
    /// The reed's bore's wall loss: a one-pole lowpass in its loop.
    wall: f64,
    /// How much longer than worked out its bore is, so it plays at its note: learned from its own
    /// period, a player lipping it into tune (a flute's jet and brass lips pull it off by tens of
    /// cents, more the further from the middle). The fundamental it listens to, the last sample of
    /// it, and when it last rose through zero, in samples.
    tuning: f64,
    listen: [Biquad; 3],
    heard: f64,
    rose: f64,
    /// The period before, so one is only believed when the next agrees with it.
    measured: f64,
    /// The breath from 0 to 1, how long it has been blown, when it was last tongued, and its noise.
    breath: f64,
    t: f64,
    tongued: f64,
    noise: u32,
    /// The vibrato's phase in turns and how its rate wanders; the growl's phase.
    vibrato: f64,
    wander: f64,
    growl: f64,
    level: f64,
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
            bore: Line::new(len),
            jet: Line::new(len),
            end_filter: Biquad::default(),
            lips: Biquad::default(),
            jet_filter: Biquad::default(),
            radiate: Biquad::default(),
            brassy: Biquad::default(),
            bell: Biquad::default(),
            mute: [Biquad::default(); 2],
            hole: Biquad::default(),
            turbulence: Biquad::default(),
            dc: 0.0,
            reed_lag: 0.0,
            wall: 0.0,
            tuning: 1.0,
            listen: [Biquad::default(); 3],
            heard: 0.0,
            rose: f64::NAN,
            measured: 0.0,
            breath: 0.0,
            t: 0.0,
            tongued: 0.0,
            noise: 1,
            vibrato: 0.0,
            wander: 0.0,
            growl: 0.0,
            level: 0.0,
        }
    }

    /// Slurs to `note` without starting over: the bore slides to its pitch over `glide` seconds
    /// (at once if none), its tuning carried over and lipped in again; `tongued`, the breath is
    /// cut and pushed again as a tongue does.
    fn slur(&mut self, note: NoteOn, bend: f64, glide: f64, tongued: bool) {
        (self.note, self.velocity, self.end, self.channel, self.bend) = (note.pitch, note.velocity as f64, note.end, note.channel, bend);
        self.target = note.pitch as f64;
        self.slide = if glide > 0.0 { (self.target - self.pitch).abs() / glide } else { f64::INFINITY };
        if self.slide == 0.0 || !self.slide.is_finite() {
            self.pitch = self.target;
        }
        if tongued {
            self.tongued = self.t;
            self.breath = self.breath.min(TONGUE_DIP);
        }
    }
}

pub struct WindSynth {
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
    /// Holds back the offset a bore's pressure has.
    dc: f64,
    glides: Glides,
}

impl WindSynth {
    pub fn new(sample_rate: f32) -> Self {
        let rate = sample_rate as f64;
        let len = ((12.0 * rate / LOWEST) as usize + 8).next_power_of_two();
        Self { rate, voices: (0..VOICES + SPARE).map(|_| Voice::new(len)).collect(), counter: 0, channels: [[0.0; 3]; 16], routes: Vec::with_capacity(ROUTES), held: Vec::with_capacity(HELD), dc: 0.0, glides: Glides::new() }
    }

    fn start(&mut self, slot: usize, note: NoteOn) {
        let v = &mut self.voices[slot];
        v.bore.clear();
        v.jet.clear();
        (v.active, v.age, v.note, v.velocity, v.end, v.channel) = (true, self.counter, note.pitch, note.velocity as f64, note.end, note.channel);
        v.bend = if note.channel > 0 { self.channels[note.channel as usize & 15][0] } else { 0.0 };
        (v.pitch, v.target, v.slide) = (note.pitch as f64, note.pitch as f64, 0.0);
        (v.released, v.stolen, v.fade, v.end_filter, v.lips, v.dc, v.breath, v.t, v.level) = (false, false, 1.0, Biquad::default(), Biquad::default(), 0.0, 0.0, 0.0, 1.0);
        (v.radiate, v.brassy, v.jet_filter, v.reed_lag, v.wall) = (Biquad::default(), Biquad::default(), Biquad::default(), 0.0, 0.0);
        (v.bell, v.mute, v.hole, v.turbulence) = (Biquad::default(), [Biquad::default(); 2], Biquad::default(), Biquad::default());
        (v.tuning, v.listen, v.heard, v.rose, v.measured) = (1.0, [Biquad::default(); 3], 0.0, f64::NAN, 0.0);
        (v.tongued, v.vibrato, v.wander, v.growl) = (0.0, 0.0, 0.0, 0.0);
        v.noise = super::dsp::note_seed(&note);
    }
}

/// How many samples a one-pole highpass (`x` less a one-pole lowpass of it, `cut` per sample) holds
/// back a frequency `w` radians a sample: less than none, as it leads.
fn highpass_delay(cut: f64, w: f64) -> f64 {
    use rustfft::num_complex::Complex64;
    let z = Complex64::from_polar(1.0, -w);
    let h = (1.0 - cut) * (1.0 - z) / (1.0 - (1.0 - cut) * z);
    -h.arg() / w
}

/// How many samples `x - loss * filter(x)` holds back `freq`, the filter's gain and delay there
/// being `at`.
fn less_delay(at: (f64, f64), loss: f64, freq: f64, rate: f64) -> f64 {
    use rustfft::num_complex::Complex64;
    let w = TAU * freq / rate;
    let h = Complex64::new(1.0, 0.0) - loss * at.0 * Complex64::from_polar(1.0, -w * at.1);
    -h.arg() / w
}

/// Which of its bore's modes a note at `freq` sounds, its instrument `size` times a Tune-0 one's:
/// the register. Reeds overblow to the twelfth, the rest to the octave; brass's lips pick the
/// partial nearest the note.
fn mode(kind: usize, register: usize, freq: f64, size: f64) -> usize {
    let (low, high) = match kind {
        w::REED => (1, 3),
        w::BRASS => (2, 4),
        _ => (1, 2),
    };
    match register {
        w::LOW => low,
        w::HIGH => high,
        _ => match kind {
            w::REED => if freq > REED_BREAK * size { 3 } else { 1 },
            w::CONE => if freq > CONE_BREAK * size { 2 } else { 1 },
            w::FLUTE => if freq > FLUTE_BREAK * size { 2 } else { 1 },
            _ => ((freq / (BRASS_PEDAL * size)).round() as usize).clamp(2, 12),
        },
    }
}

/// The reed: how far open it is, by the difference in pressure across it (STK's reed table).
fn reed(difference: f64, slope: f64) -> f64 {
    (REED_OPEN + slope * difference).clamp(-1.0, 1.0)
}

/// The jet: how much of it goes into the bore as the bore's sound deflects it, swinging smoothly
/// from one side of the edge to the other, `drive` how sharply, and bending the same way however
/// it is deflected (flat where it sits, so it amplifies as it would without). (The STK's jet
/// table, x³ − x, turns back on itself past ±1: a wavefolder, and the flute sounded like a folded
/// sine.)
fn jet(x: f64, drive: f64) -> f64 {
    let t = (drive * x).tanh();
    let t0 = (drive * JET_OFFSET).tanh();
    t - JET_BEND * (t - t0) * (t - t0)
}

/// A mute's two filters: what it cuts and the formant it adds.
fn mute(filters: &mut [Biquad; 2], kind: usize, rate: f64) {
    let peak = |f: &mut Biquad, hz: f64, db: f64, q: f64| {
        let g = 10f64.powf(db / 20.0);
        f.analog([1.0, g / q, 1.0], [1.0, 1.0 / q, 1.0], hz, rate);
    };
    match kind {
        w::STRAIGHT => {
            filters[0].highpass(500.0, rate);
            peak(&mut filters[1], 2200.0, 8.0, 2.0);
        }
        w::CUP => {
            filters[0].lowpass_q(900.0, 0.9, rate);
            peak(&mut filters[1], 550.0, 6.0, 1.5);
        }
        w::HARMON => {
            filters[0].highpass(900.0, rate);
            peak(&mut filters[1], 2600.0, 12.0, 3.0);
        }
        _ => {}
    }
}

impl Instrument for WindSynth {
    fn note_on(&mut self, note: NoteOn, params: &[f32]) {
        let voicing = param(params, w::VOICES, 0.0).round() as usize;
        if note.is_off() {
            self.held.retain(|&n| n != note.pitch);
            if matches!(voicing, w::MONO | w::LEGATO) {
                // The sounding note let go falls back to the key still held, if any.
                let back = self.held.last().copied();
                let glide = param(params, w::GLIDE, 30.0) / 1000.0;
                let channels = self.channels;
                if let Some(v) = self.voices.iter_mut().find(|v| v.active && !v.released && !v.stolen && v.note == note.pitch) {
                    match back {
                        Some(n) => v.slur(NoteOn::held(n, v.velocity as f32).on_channel(v.channel), if v.channel > 0 { channels[v.channel as usize & 15][0] } else { 0.0 }, glide, false),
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
        if matches!(voicing, w::MONO | w::LEGATO) {
            if note.end.is_infinite() {
                self.held.retain(|&n| n != note.pitch);
                if self.held.len() == HELD {
                    self.held.remove(0);
                }
                self.held.push(note.pitch);
            }
            let glide = param(params, w::GLIDE, 30.0) / 1000.0;
            let bend = if note.channel > 0 { self.channels[note.channel as usize & 15][0] } else { 0.0 };
            if let Some(v) = self.voices.iter_mut().find(|v| v.active && !v.released && !v.stolen) {
                v.slur(note, bend, glide, voicing == w::MONO);
                return;
            }
        }
        if self.voices.iter().filter(|v| v.active && !v.stolen).count() >= VOICES
            && let Some(v) = self.voices.iter_mut().filter(|v| v.active && !v.stolen).min_by_key(|v| v.age)
        {
            (v.stolen, v.fade) = (true, 1.0);
        }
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

    fn render(&mut self, ctx: &Context, params: &[f32], _samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let rate = self.rate;
        let dt = 1.0 / rate;
        let knobs = self.glides.begin(params, ctx.len);
        let kind = param(params, w::INSTRUMENT, 0.0).round() as usize;
        let register = param(params, w::REGISTER, 0.0).round() as usize;
        let muted = param(params, w::MUTE, 0.0).round() as usize;
        let routes = Routes::new(&self.routes);
        let bps = if ctx.playing { ctx.beats_per_sample } else { 0.0 };
        let global = self.channels[0];
        let mut mix = [0f64; super::dsp::SLICE];
        let turbulence_hz = TURBULENCE_HZ.min(rate * 0.4);
        for v in self.voices.iter_mut().filter(|v| v.active) {
            let channel = self.channels[v.channel as usize & 15];
            let pressure = (channel[1] + global[1]).clamp(0.0, 1.0);
            v.turbulence.bandpass(turbulence_hz, 0.7, rate);
            if kind == w::BRASS {
                mute(&mut v.mute, muted, rate);
            }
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
                let blow = (p(w::BREATH, 70.0) / 100.0).clamp(0.0, 1.0);
                let embouchure = (p(w::EMBOUCHURE, 50.0) / 100.0).clamp(0.0, 1.0);
                let tone = (p(w::TONE, 50.0) / 100.0).clamp(0.0, 1.0);
                let hiss = (p(w::NOISE, 15.0) / 100.0).clamp(0.0, 1.0);
                let tongue = (p(w::TONGUE, 30.0) / 100.0).clamp(0.0, 1.0);
                let flutter = (p(w::FLUTTER, 0.0) / 100.0).clamp(0.0, 1.0);
                let growl = (p(w::GROWL, 0.0) / 100.0).clamp(0.0, 1.0);
                let attack = p(w::ATTACK, 40.0).max(0.5) / 1000.0 * (1.0 - TONGUE_QUICK * tongue);
                let release = p(w::RELEASE, 120.0).max(1.0) / 1000.0;
                let vibrato = p(w::VIBRATO, 0.0) / 100.0;
                let vibrato_rate = p(w::VIBRATO_RATE, 5.0);
                let tune = p(w::TUNE, 0.0);
                let sensitivity = p(w::VELOCITY, 70.0) / 100.0;
                let size = 2f64.powf(tune / 12.0);
                // A note's pressure blows harder, besides what it is mapped to.
                let gain = (1.0 - sensitivity + sensitivity * v.velocity) * (0.75 + 0.5 * pressure);
                let force = (blow * gain / 0.75).clamp(0.0, 1.0);
                // The open end keeps more of the highs the brighter the tone: from 1.5 to 10 kHz.
                let end_cutoff = 1500.0 * (10000.0f64 / 1500.0).powf(tone);
                if ctx.beat + i as f64 * bps >= v.end {
                    v.released = true;
                }
                // The vibrato comes in after the onset, its rate wandering; as much of it pitch as
                // the instrument's is (the rest swells the breath).
                let vib_in = (v.t / VIBRATO_IN).min(1.0) * vibrato;
                let vib = (TAU * v.vibrato).sin();
                let breath_share = VIBRATO_BREATH[kind.min(3)];
                let cents = vib_in * (1.0 - breath_share) * VIBRATO_CENTS * vib;
                let freq = midi_hz(v.pitch + tune + v.bend + global[0] + cents / 100.0).clamp(LOWEST, rate * 0.2);
                let mode = mode(kind, register, freq, size) as f64;
                let fundamental = freq / mode;
                v.end_filter.lowpass_q(end_cutoff.min(rate * 0.45), std::f64::consts::FRAC_1_SQRT_2, rate);
                let (_, turned) = v.end_filter.at(freq, rate);
                // The bore's round trip, less what its open end's filter holds back: a reed's half
                // the note's period (the bore closed at the reed, its odd harmonics), a cone's and a
                // flute's a whole one (every harmonic), brass's two (the lips sound its second
                // mode); and as many times that as the mode the note sounds in.
                let trip = mode
                    * match kind {
                        w::REED => rate / (2.0 * freq),
                        w::FLUTE => FLUTE_TRIP * rate / freq,
                        _ => rate / freq,
                    };
                // The flute, brass and the cone block an offset in the loop, which leads the phase
                // at the bore's lowest note.
                let lowest = rate / trip;
                let blocked = match kind {
                    w::FLUTE => highpass_delay(1.0 - (-TAU * 10.0 / rate).exp(), TAU * lowest / rate),
                    w::BRASS => highpass_delay(1.0 - (-TAU * 70.0 / rate).exp(), TAU * lowest / rate),
                    _ => 0.0,
                };
                // The reed's wall loss, and how many samples it holds the note back by.
                let wall_c = 1.0 - (-TAU * (WALL_LOSS * freq).min(rate * 0.45) / rate).exp();
                let wall_delay = if matches!(kind, w::REED | w::CONE) {
                    let w0 = TAU * freq / rate;
                    ((1.0 - wall_c) * w0.sin()).atan2(1.0 - (1.0 - wall_c) * w0.cos()) / w0
                } else {
                    0.0
                };
                // Overblown, the register hole lets the bore's own fundamental out.
                let overblown = mode > 1.0 && kind != w::BRASS;
                let hole_delay = if overblown {
                    v.hole.bandpass(fundamental, 4.0, rate);
                    less_delay(v.hole.at(freq, rate), HOLE_LOSS, freq, rate)
                } else {
                    0.0
                };
                // Brass's bell reflects the lows and lets the highs out.
                let bell_delay = if kind == w::BRASS {
                    v.bell.lowpass_q((BELL_CUT * size).max(BELL_OVER * freq).min(rate * 0.45), std::f64::consts::FRAC_1_SQRT_2, rate);
                    v.bell.at(freq, rate).1
                } else {
                    0.0
                };
                let bore = ((trip - blocked - wall_delay - hole_delay - bell_delay - if kind == w::BRASS { 0.0 } else { turned }) * v.tuning).max(SHORTEST);
                // The cone's two parts: from the reed to the mouthpiece end and back, and to the
                // bell and back, the filters all on the bell's.
                let mouth_len = if kind == w::CONE { (trip * CONE_BLOW * v.tuning).max(SHORTEST) } else { 0.0 };
                let bore = if kind == w::CONE { (bore - mouth_len).max(SHORTEST) } else { bore };
                // Its own note alone, to time its period by: brass's next harmonics are louder
                // than it, and the bore's modes under it are there too.
                v.listen[0].highpass(freq * 0.6, rate);
                v.listen[1].lowpass_q(freq * 1.15, std::f64::consts::FRAC_1_SQRT_2, rate);
                v.listen[2].lowpass_q(freq * 1.15, std::f64::consts::FRAC_1_SQRT_2, rate);
                let period = rate / freq;
                // The jet, half the note's round trip or so, less what its response holds back;
                // shorter overblown, as the player makes it.
                let jet_turned = if kind == w::FLUTE {
                    v.jet_filter.lowpass_q(freq * JET_RESPONSE, 0.5, rate);
                    v.jet_filter.at(freq, rate).1
                } else {
                    0.0
                };
                let jet_delay = (bore / mode * (0.35 + 0.3 * embouchure) * if overblown { OVERBLOWN_JET } else { 1.0 } - jet_turned).max(SHORTEST);
                if kind == w::FLUTE {
                    // What it sounds falls away past its second or third harmonic, as a flute's
                    // does, higher the harder it is blown.
                    v.radiate.lowpass_q(freq * (FLUTE_TOP.0 + (FLUTE_TOP.1 - FLUTE_TOP.0) * force), std::f64::consts::FRAC_1_SQRT_2, rate);
                }
                // Brass's steady mouth pressure, from barely blown to as hard as it goes.
                let mouth_steady = 0.3 * (0.5 + 0.5 * blow * gain);
                let steep = STEEP_MS * rate / 1000.0 * force;
                if kind == w::BRASS {
                    // The lips' resonance at the note, a little sharp or flat by their tension, and
                    // moved with the bore as it is tuned (they pull the note more than it does).
                    let lip = freq * 2f64.powf((embouchure - 0.5) * 0.5) / v.tuning;
                    let (radius, theta) = ((-PI * lip / (LIP_Q * rate)).exp(), TAU * lip / rate);
                    // Opened at rest the same whatever the pressure behind them: the player sets
                    // the embouchure to the breath.
                    v.lips.resonator(lip, radius, LIP_REST / mouth_steady.max(0.05) * (1.0 - 2.0 * radius * theta.cos() + radius * radius), rate);
                    // The bell: rising 6 dB an octave to twice the note, then flat; and a shelf
                    // over 1.2 kHz as bright as it is blown hard.
                    v.radiate.analog([0.0, 1.0, 0.0], [0.0, 1.0, 1.0], 2.0 * freq, rate);
                    // As hard as it is blown, a full note with no pressure on it all of it.
                    let shelf = 10f64.powf((BRASSY.0 + (BRASSY.1 - BRASSY.0) * force * force) / 20.0);
                    v.brassy.analog([0.0, shelf, 1.0], [0.0, 1.0, 1.0], BRASSY_AT, rate);
                }
                // Let go, the bore itself dies away over the Release, whatever its ends keep: as
                // much lost each trip through it (and through the jet) as that trip takes.
                let damp = |trip: f64| if v.released { 10f64.powf(-3.0 * trip * dt / release) } else { 1.0 };
                let (damp, jet_damp, mouth_damp) = (damp(bore), damp(jet_delay), damp(mouth_len));
                // The tongue's push at the onset, fading over its moment.
                let pulse = tongue * (0.4 + 0.6 * v.velocity) * (-(v.t - v.tongued) / TONGUE_T).exp();
                let puff = 1.0 + PUFF * pulse;
                let growl_hz = freq * GROWL_RATIO;
                let wander_c = 1.0 - (-TAU * 1.0 * dt).exp();
                for sample in &mut mix[i..i + n] {
                    v.breath = if v.released { (v.breath - dt / release).max(0.0) } else { (v.breath + dt / attack).min(1.0) };
                    // The vibrato's wave, flutter tongue cutting the breath, the growl sung into it,
                    // and the turbulence, more than in step with the breath.
                    v.wander += (white(&mut v.noise) - v.wander) * wander_c;
                    v.vibrato = (v.vibrato + vibrato_rate * (1.0 + VIBRATO_WANDER * v.wander.clamp(-1.0, 1.0) * 3.0) * dt).fract();
                    v.growl = (v.growl + growl_hz * dt).fract();
                    let turbulence = v.turbulence.run(white(&mut v.noise), 0);
                    let flutter = 1.0 - flutter * 0.5 * (0.5 + 0.5 * (TAU * FLUTTER_HZ * v.t).sin());
                    let growled = 1.0 + growl * GROWL_DEPTH[kind.min(3)] * (2.0 * v.growl - 1.0);
                    let swell = ((1.0 + vib_in * breath_share * VIBRATO_SWELL * vib) * flutter * growled + hiss * NOISE_IN[kind.min(3)] * turbulence * v.breath.sqrt() * puff) * (1.0 + TONGUE_PUSH * pulse);
                    let mouth = hiss * NOISE_OUT[kind.min(3)] * turbulence * v.breath.powf(1.5) * puff * (0.5 + 0.5 * gain);
                    let back = if kind == w::BRASS && steep > 0.0 {
                        // A crest arrives sooner, a trough later: the wave steepens.
                        let about = v.bore.read(bore);
                        v.bore.read(bore - steep * about.clamp(-1.0, 1.0))
                    } else {
                        v.bore.read(bore)
                    };
                    let back = if overblown && kind != w::CONE { back - HOLE_LOSS * v.hole.run(back, 0) } else { back };
                    let y = match kind {
                        w::CONE => {
                            let breath_steady = REED_BREATH.0 + (REED_BREATH.1 - REED_BREATH.0) * blow * gain;
                            let breath = breath_steady * v.breath * swell;
                            // Back from the bell, turned over and dulled, less what the register
                            // hole lets out; on to the mouthpiece end, and back from there turned
                            // over again: the pressure at the reed is the two together.
                            let filtered = v.end_filter.run(back, 0);
                            v.wall += (filtered - v.wall) * wall_c;
                            let from_bell = -0.95 * v.wall;
                            let from_bell = if overblown { from_bell - HOLE_LOSS * v.hole.run(from_bell, 0) } else { from_bell };
                            let from_mouth = v.jet.read(mouth_len);
                            let at_reed = from_bell - from_mouth;
                            let difference = at_reed - breath;
                            let give = REED_GIVE.0 + (REED_GIVE.1 - REED_GIVE.0) * embouchure;
                            v.reed_lag += (difference - v.reed_lag) * (1.0 - (-TAU * REED_RESONANCE / rate).exp());
                            v.jet.write(from_bell * mouth_damp);
                            v.bore.write((breath + difference * reed(v.reed_lag, -give / breath_steady) - from_bell) * damp);
                            (at_reed + force * (back - filtered)) * REED_OUT * (0.5 + 0.5 * force)
                        }
                        w::REED => {
                            let breath_steady = REED_BREATH.0 + (REED_BREATH.1 - REED_BREATH.0) * blow * gain;
                            let breath = breath_steady * v.breath * swell;
                            let filtered = v.end_filter.run(back, 0);
                            v.wall += (filtered - v.wall) * wall_c;
                            let difference = -0.95 * v.wall - breath;
                            // The player sets the lip to the breath: however hard it is blown the reed
                            // sits as far open and gives as much, a softer one more.
                            let give = REED_GIVE.0 + (REED_GIVE.1 - REED_GIVE.0) * embouchure;
                            v.reed_lag += (difference - v.reed_lag) * (1.0 - (-TAU * REED_RESONANCE / rate).exp());
                            v.bore.write((breath + difference * reed(v.reed_lag, -give / breath_steady)) * damp);
                            // What the open end doesn't reflect it radiates: the bite, more blown
                            // harder; and louder blown harder.
                            (back + force * (back - filtered)) * REED_OUT * (0.5 + 0.5 * force)
                        }
                        w::FLUTE => {
                            // Blown harder, the jet carries more air and swings more sharply.
                            let drive = FLUTE_DRIVE.0 + (FLUTE_DRIVE.1 - FLUTE_DRIVE.0) * force;
                            let breath = v.breath * swell;
                            // Open at both ends, each turning the wave over: back as it went.
                            let reflected = v.end_filter.run(back, 0);
                            v.dc += (reflected - v.dc) * (1.0 - (-TAU * 10.0 / rate).exp());
                            let reflected = reflected - v.dc;
                            // What deflects the jet reaches the edge a moment later.
                            v.jet.write(-0.5 * reflected * jet_damp);
                            let deflected = v.jet_filter.run(v.jet.read(jet_delay), 0);
                            let pushed = breath * jet(deflected + JET_OFFSET, drive) + 0.5 * reflected;
                            v.bore.write(pushed * damp);
                            v.radiate.run(back, 0) * FLUTE_OUT * (0.35 + 0.65 * force)
                        }
                        _ => {
                            // The bell keeps the lows of what reaches it, the lips doing the rest
                            // of the filtering.
                            let mouth_pressure = mouth_steady * v.breath * swell;
                            let returning = BELL_KEEP * v.bell.run(back, 0);
                            let opening = v.lips.run(mouth_pressure - returning, 0).powi(2).min(1.0);
                            let into = opening * mouth_pressure + (1.0 - opening) * returning;
                            // The mouth's steady pressure kept out of the bore, below 70 Hz (STK's).
                            v.dc += (into - v.dc) * (1.0 - (-TAU * 70.0 / rate).exp());
                            v.bore.write((into - v.dc) * damp);
                            // What leaves the bell, as bright as the tone and through any mute:
                            // outside the loop, so it doesn't move the note.
                            let bell = v.brassy.run(v.radiate.run(v.end_filter.run(back, 0), 0), 0);
                            let bell = if muted == w::OPEN {
                                bell
                            } else {
                                let cut = v.mute[0].run(bell, 0);
                                0.6 * v.mute[1].run(cut, 0)
                            };
                            bell * BRASS_OUT * force.powf(LOUDER)
                        }
                    };
                    let fade = if v.stolen {
                        v.fade = (v.fade - dt / STEAL_FADE).max(0.0);
                        v.fade
                    } else {
                        1.0
                    };
                    *sample += (y + mouth) * fade;
                    v.level = y.abs().max(v.level * (1.0 - dt / 0.05));
                    // Each time its note rises through zero, the bore goes a tenth of the way to the
                    // length that would have made that period its note's. The bore itself, before
                    // any bell takes its fundamental down.
                    let heard = v.listen.iter_mut().fold(back, |x, f| f.run(x, 0));
                    let now = v.t * rate;
                    if v.heard < 0.0 && heard >= 0.0 {
                        let rose = now - 1.0 + v.heard / (v.heard - heard);
                        let measured = rose - v.rose;
                        if !v.released && back.abs().max(v.level) > 1e-3 && (0.75 * period..1.33 * period).contains(&measured) && (measured / v.measured - 1.0).abs() < 0.05 {
                            v.tuning = (v.tuning * (period / measured).powf(0.1)).clamp(0.8, 1.25);
                        }
                        (v.rose, v.measured) = (rose, measured);
                    }
                    v.heard = heard;
                    v.t += dt;
                }
                i += n;
            }
            if (v.released && v.breath <= 0.0 && v.level < SILENT) || (v.stolen && v.fade <= 0.0) {
                v.active = false;
            }
        }
        for (j, x) in mix.iter().take(ctx.len).enumerate() {
            // The bore's mean pressure isn't heard: below 10 Hz goes.
            self.dc += (x - self.dc) * (1.0 - (-TAU * 10.0 / rate).exp());
            let y = (x - self.dc) * db_to_gain(knobs.at(w::VOLUME, j, 0.0));
            out.l[j] += y as f32;
            out.r[j] += y as f32;
        }
    }
}

/// One note at C3 blown for a second and let go, `seconds` long at `rate`, both sides: for the
/// editor to draw.
pub fn preview(params: &[f32], seconds: f32, rate: f32) -> (Vec<f32>, Vec<f32>) {
    let mut synth = WindSynth::new(rate);
    synth.note_on(NoteOn::held(60, 1.0), params);
    let (mut l, mut r) = (Vec::new(), Vec::new());
    let slice = super::dsp::SLICE;
    for frame in 0..(seconds * rate / slice as f32).ceil() as u64 {
        if frame as f32 * slice as f32 / rate >= 1.0 {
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

/// How long the editor draws a note for: blown a second, then let go.
pub fn length(params: &[f32]) -> f32 {
    1.0 + (param(params, w::RELEASE, 120.0) / 1000.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustfft::FftPlanner;
    use rustfft::num_complex::Complex;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = crate::model::Device::create("Wind Synth", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    fn play(params: &[f32], note: u8, rate: f32, seconds: f32, release: f32) -> Vec<f32> {
        let mut synth = WindSynth::new(rate);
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

    /// The strongest frequency in `x` between half and twice `near`, refined between bins.
    fn frequency(x: &[f32], near: f64, rate: f64) -> f64 {
        let n = x.len().next_power_of_two() / 2;
        let mut s: Vec<Complex<f64>> = x[..n].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let bin = rate / n as f64;
        let k = ((near * 0.7 / bin) as usize..(near * 1.4 / bin) as usize).max_by(|a, b| s[*a].norm().total_cmp(&s[*b].norm())).unwrap();
        let (l, c, r) = (s[k - 1].norm().ln(), s[k].norm().ln(), s[k + 1].norm().ln());
        (k as f64 + 0.5 * (l - r) / (l - 2.0 * c + r)) * bin
    }

    #[test]
    fn each_instrument_speaks_in_tune_holds_and_stops() {
        for (kind, name) in w::INSTRUMENTS.iter().enumerate() {
            let params = values(&[(w::INSTRUMENT, kind as f32), (w::NOISE, 0.0)]);
            for rate in [48000.0f32, 96000.0] {
                for note in [48u8, 60, 72] {
                    let x = play(&params, note, rate, 2.0, 1.2);
                    let at = |a: f32, b: f32| rms(&x[(a * rate) as usize..(b * rate) as usize]);
                    assert!(at(0.6, 0.8) > 0.02, "{name} {note} at {rate} speaks: {}", at(0.6, 0.8));
                    assert!((at(0.9, 1.1) / at(0.6, 0.8) - 1.0).abs() < 0.25, "{name} {note} holds: {} then {}", at(0.6, 0.8), at(0.9, 1.1));
                    assert!(at(1.7, 2.0) < 1e-3 * at(0.6, 0.8), "{name} {note} stops once let go: {}", at(1.7, 2.0));
                    let want = midi_hz(note as f64);
                    let got = frequency(&x[(0.4 * rate) as usize..(1.15 * rate) as usize], want, rate as f64);
                    let cents = 1200.0 * (got / want).log2();
                    assert!(cents.abs() < 10.0, "{name} {note} at {rate}: {cents:.1} cents off ({got:.2} Hz)");
                    assert!(x.iter().all(|v| v.is_finite() && v.abs() < 1.0), "{name} {note} stays under full scale");
                }
            }
        }
    }

    #[test]
    fn the_presets_speak_and_stay_under_full_scale() {
        let presets = crate::presets::built_in("Wind Synth");
        assert!(presets.len() >= 8, "{}", presets.len());
        for preset in presets {
            let mut device = crate::model::Device::create("Wind Synth", crate::model::Uid(1)).unwrap();
            preset.apply(&mut device);
            let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            for note in [48u8, 60, 72] {
                let x = play(&params, note, 48000.0, 1.5, 1.0);
                let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
                let level = rms(&x[24000..48000]);
                assert!(peak < 1.0 && level > 0.02, "{} at {note}: peak {peak}, {level}", preset.name);
            }
        }
    }


    #[test]
    fn a_notes_timbre_moves_what_it_maps_for_that_note_alone() {
        use crate::model::ModSource;
        let device = crate::model::Device::create("Wind Synth", crate::model::Uid(1)).unwrap();
        // Timbre at its top takes a note up an octave (Tune's range is four).
        let routes = [Route { param: w::TUNE, source: ModSource::Timbre, amount: 0.25, scale: device.params[w::TUNE].scale() }];
        let params = values(&[(w::NOISE, 0.0)]);
        let note = |timbre: f32| {
            let mut synth = WindSynth::new(48000.0);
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
    fn brass_blown_harder_is_louder_and_brighter() {
        use rustfft::FftPlanner;
        use rustfft::num_complex::Complex;
        let preset = crate::presets::built_in("Wind Synth").into_iter().find(|p| p.name == "Trumpet").unwrap();
        let mut device = crate::model::Device::create("Wind Synth", crate::model::Uid(1)).unwrap();
        preset.apply(&mut device);
        let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        let blown = |velocity: f32| {
            let mut synth = WindSynth::new(48000.0);
            synth.note_on(NoteOn::held(60, velocity), &params);
            let mut out = Vec::new();
            for frame in 0..(48000 / 64) as u64 {
                let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                let mut block = Block::default();
                synth.render(&ctx, &params, &[], &mut block);
                out.extend_from_slice(&block.l);
            }
            let x = out[16384..32768].to_vec();
            let n = x.len();
            let mut s: Vec<Complex<f64>> = x.iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
            FftPlanner::new().plan_fft_forward(n).process(&mut s);
            let (w, t) = s[1..n / 2].iter().enumerate().fold((0.0, 0.0), |(w, t), (k, c)| (w + c.norm_sqr() * (k + 1) as f64, t + c.norm_sqr()));
            (rms(&x), w / t * 48000.0 / n as f64)
        };
        let ((soft, dull), (loud, bright)) = (blown(0.3), blown(1.0));
        // It was 1.6 dB louder and 10% brighter.
        assert!(20.0 * (loud / soft).log10() > 9.0, "{:.1} dB louder", 20.0 * (loud / soft).log10());
        assert!(bright > 1.3 * dull, "{bright:.0} Hz against {dull:.0} Hz");
    }

    #[test]
    fn a_flute_is_round_not_a_square_buzz_and_sounds_its_second_harmonic() {
        use rustfft::FftPlanner;
        use rustfft::num_complex::Complex;
        for note in [48u8, 60, 72] {
            let x = play(&values(&[(w::INSTRUMENT, w::FLUTE as f32), (w::NOISE, 0.0)]), note, 48000.0, 1.0, 9.0);
            let n = 16384;
            let mut s: Vec<Complex<f64>> = x[16384..16384 + n].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
            FftPlanner::new().plan_fft_forward(n).process(&mut s);
            let level = |h: f64| {
                let k = (h * midi_hz(note as f64) * n as f64 / 48000.0).round() as usize;
                20.0 * s[k - 2..=k + 2].iter().map(|c| c.norm()).fold(0.0, f64::max).log10()
            };
            // A jet clipped straight at the edge sounded a square wave's: 10, 16 and 21 dB under;
            // and with the jet's own feedback cancelling the even harmonics, the second was 44 under.
            let (second, third, fifth) = (level(2.0) - level(1.0), level(3.0) - level(1.0), level(5.0) - level(1.0));
            assert!(third < -10.0 && fifth < -20.0, "{note}: the third {third:.1} dB, the fifth {fifth:.1} dB under the note");
            assert!(second > -26.0, "{note}: the second {second:.1} dB under the note");
        }
    }

    #[test]
    fn a_reed_speaks_at_once_and_never_squeaks_blown_hard() {
        let rate = 48000.0;
        // Blown as hard as it goes, every fourth note from E2 to C6 sounds its own note, not the
        // twelfth above (the STK's reed table, pinched, squeaked at C4 to G4).
        let hard = values(&[(w::NOISE, 0.0), (w::BREATH, 100.0)]);
        for note in (40u8..=84).step_by(4) {
            let x = play(&hard, note, rate, 1.2, 9.0);
            let want = midi_hz(note as f64);
            let got = frequency(&x[(0.6 * rate) as usize..], want, rate as f64);
            assert!((1200.0 * (got / want).log2()).abs() < 50.0, "{note} blown hard sounds {got:.1} Hz, not {want:.1}");
        }
        // Blown as a note is, and softly, it is at its level within 150 ms at C2 (it took 370 ms,
        // and a soft note 500).
        for velocity in [0.4f32, 1.0] {
            let mut synth = WindSynth::new(rate);
            let params = values(&[(w::NOISE, 0.0)]);
            synth.note_on(NoteOn::held(48, velocity), &params);
            let mut x = Vec::new();
            for frame in 0..(rate / 64.0) as u64 {
                let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                let mut block = Block::default();
                synth.render(&ctx, &params, &[], &mut block);
                x.extend_from_slice(&block.l);
            }
            let steady = rms(&x[(0.7 * rate) as usize..]);
            let rise = x.chunks((0.01 * rate) as usize).position(|c| rms(c) > 0.7 * steady).map_or(f64::NAN, |k| k as f64 * 0.01);
            assert!(rise <= 0.15, "at velocity {velocity} it takes {rise:.2} s to speak");
        }
    }

    #[test]
    fn brass_blown_softly_speaks_at_the_bottom() {
        // The French Horn's C2, played softly, never spoke (−48 dB a second in).
        let preset = crate::presets::built_in("Wind Synth").into_iter().find(|p| p.name == "French Horn").unwrap();
        let mut device = crate::model::Device::create("Wind Synth", crate::model::Uid(1)).unwrap();
        preset.apply(&mut device);
        let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        let mut synth = WindSynth::new(48000.0);
        synth.note_on(NoteOn::held(48, 0.4), &params);
        let mut x = Vec::new();
        for frame in 0..(1.5 * 48000.0 / 64.0) as u64 {
            let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, &params, &[], &mut block);
            x.extend_from_slice(&block.l);
        }
        let level = rms(&x[48000..]);
        assert!(level > 0.02, "a soft C2 a second in: {:.1} dB", 20.0 * level.log10());
    }

    #[test]
    fn flute_and_brass_hold_their_note_without_warbling() {
        // Brass's lips rang at their own frequency and beat against the bore: 10 dB under the note
        // at C4 away from its harmonics, more than the note above C5.
        for (kind, notes) in [(w::FLUTE, [60u8, 72, 84]), (w::BRASS, [48, 60, 72])] {
            for note in notes {
                let x = play(&values(&[(w::INSTRUMENT, kind as f32), (w::NOISE, 0.0)]), note, 48000.0, 1.0, 9.0);
                let off = super::super::measure::db(super::super::measure::folded(&x, midi_hz(note as f64) as f32, 48000.0));
                assert!(off < -50.0, "{} {note}: {off:.1} dB away from its harmonics", w::INSTRUMENTS[kind]);
            }
        }
    }

    #[test]
    fn a_reed_sounds_its_odd_harmonics() {
        let rate = 48000.0;
        let x = play(&values(&[(w::NOISE, 0.0)]), 48, rate, 1.5, 9.0);
        let n = 32768;
        let mut s: Vec<Complex<f64>> = x[x.len() - n..].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let level = |h: f64| {
            let k = (h * midi_hz(48.0) * n as f64 / rate as f64).round() as usize;
            s[k - 3..=k + 3].iter().map(|c| c.norm()).fold(0.0, f64::max)
        };
        assert!(level(2.0) < 0.2 * level(1.0) && level(3.0) > level(2.0), "the second {} against the first {} and third {}", level(2.0), level(1.0), level(3.0));
    }

    /// Notes as (start s, end s, pitch, velocity), the whole lasting `seconds`.
    fn play_notes(params: &[f32], notes: &[(f32, f32, u8, f32)], rate: f32, seconds: f32) -> Vec<f32> {
        let mut synth = WindSynth::new(rate);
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
            synth.render(&ctx, params, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        out
    }

    fn preset(name: &str) -> Vec<f32> {
        let preset = crate::presets::built_in("Wind Synth").into_iter().find(|p| p.name == name).unwrap();
        let mut d = crate::model::Device::create("Wind Synth", crate::model::Uid(1)).unwrap();
        preset.apply(&mut d);
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    fn spectrum(x: &[f32]) -> Vec<f64> {
        let n = x.len();
        let mut s: Vec<Complex<f64>> = x.iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        s[..n / 2].iter().map(|c| c.norm()).collect()
    }

    /// Harmonic `h` of `f0` in dB against the first, over the last 16384 samples.
    fn harmonic_db(x: &[f32], f0: f64, h: f64, rate: f64) -> f64 {
        let n = 16384;
        let s = spectrum(&x[x.len() - n..]);
        let level = |h: f64| {
            let k = (h * f0 * n as f64 / rate).round() as usize;
            s[k - 3..=k + 3].iter().cloned().fold(0.0, f64::max)
        };
        20.0 * (level(h) / level(1.0)).log10()
    }

    fn centroid(x: &[f32], rate: f64) -> f64 {
        let n = x.len().next_power_of_two() / 2;
        let s = spectrum(&x[x.len() - n..]);
        let (w, t) = s.iter().enumerate().fold((0.0, 0.0), |(w, t), (k, c)| (w + c * c * k as f64, t + c * c));
        w / t * rate / n as f64
    }

    fn off_db(x: &[f32], f0: f32, rate: f32) -> f64 {
        super::super::measure::db(super::super::measure::folded(x, f0, rate))
    }

    fn cents_off(x: &[f32], note: u8, rate: f32) -> f64 {
        let want = midi_hz(note as f64);
        1200.0 * (frequency(x, want, rate as f64) / want).log2()
    }

    /// How far the pitch (in cents) and level (in dB) swing over 10 ms windows between `from` and `to` seconds.
    fn swing(x: &[f32], near: f64, from: f32, to: f32, rate: f32) -> (f64, f32) {
        let (mut hz, mut lv) = (Vec::new(), Vec::new());
        let mut t = from;
        while t < to {
            let a = (t * rate) as usize;
            hz.push(frequency(&x[a..a + 2048], near, rate as f64));
            lv.push(rms(&x[a..a + 2048]));
            t += 0.01;
        }
        let (lo, hi) = hz.iter().fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
        let (llo, lhi) = lv.iter().fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
        (1200.0 * (hi / lo).log2(), 20.0 * (lhi / llo).log10())
    }

    /// How long it takes to reach 70% of its steady level, in ms.
    fn rise_ms(x: &[f32], rate: f32) -> f64 {
        let steady = rms(&x[(0.5 * rate) as usize..]);
        x.chunks((0.005 * rate) as usize).position(|c| rms(c) > 0.7 * steady).map_or(f64::NAN, |k| k as f64 * 5.0)
    }

    #[test]
    fn a_cone_sounds_every_harmonic_in_tune_in_both_registers() {
        // A cylinder closed by the reed with its apex's reflection as an allpass heaved at 20 to
        // 40 Hz above G4; blown a fifth of the way along an open bore it overblew to its third
        // mode (a fifth over the note).
        let rate = 48000.0;
        for note in [48u8, 60, 72, 84] {
            let x = play(&values(&[(w::INSTRUMENT, w::CONE as f32), (w::NOISE, 0.0)]), note, rate, 1.2, 9.0);
            let f0 = midi_hz(note as f64);
            assert!(cents_off(&x[(0.6 * rate) as usize..], note, rate).abs() < 10.0, "{note}: {:.1} cents", cents_off(&x[(0.6 * rate) as usize..], note, rate));
            assert!(harmonic_db(&x, f0, 2.0, rate as f64) > -9.0, "{note}: the second harmonic {:.1} dB under", harmonic_db(&x, f0, 2.0, rate as f64));
            assert!(off_db(&x, f0 as f32, rate) < -45.0, "{note}: {:.1} dB away from its harmonics", off_db(&x, f0 as f32, rate));
        }
    }

    #[test]
    fn a_reed_overblows_to_its_twelfth_and_a_flute_to_its_octave() {
        let rate = 48000.0;
        // Above its break a reed's bore is fingered a twelfth down and overblown; told to, below it too.
        for (note, register) in [(72u8, w::AUTO), (84, w::AUTO), (72, w::LOW), (60, w::HIGH)] {
            let x = play(&values(&[(w::NOISE, 0.0), (w::REGISTER, register as f32)]), note, rate, 1.2, 9.0);
            let off = cents_off(&x[(0.6 * rate) as usize..], note, rate);
            assert!(off.abs() < 12.0 && off_db(&x, midi_hz(note as f64) as f32, rate) < -40.0, "reed {note} in register {}: {off:.1} cents, {:.1} dB off", w::REGISTERS[register], off_db(&x, midi_hz(note as f64) as f32, rate));
        }
        for (note, register) in [(84u8, w::AUTO), (72, w::HIGH), (96, w::AUTO)] {
            let x = play(&values(&[(w::INSTRUMENT, w::FLUTE as f32), (w::NOISE, 0.0), (w::REGISTER, register as f32)]), note, rate, 1.2, 9.0);
            let off = cents_off(&x[(0.6 * rate) as usize..], note, rate);
            assert!(off.abs() < 12.0 && off_db(&x, midi_hz(note as f64) as f32, rate) < -40.0, "flute {note} in register {}: {off:.1} cents, {:.1} dB off", w::REGISTERS[register], off_db(&x, midi_hz(note as f64) as f32, rate));
        }
    }

    #[test]
    fn brass_picks_its_partial_by_the_note() {
        let rate = 48000.0;
        // A trumpet's C6 is its bore's eighth partial, a horn's C3 (an octave down) its fourth.
        for (name, note) in [("Trumpet", 84u8), ("Trumpet", 79), ("French Horn", 48)] {
            let p = preset(name);
            let x = play(&p, note, rate, 1.2, 9.0);
            let want = midi_hz(note as f64 + p[w::TUNE] as f64);
            let off = 1200.0 * (frequency(&x[(0.6 * rate) as usize..], want, rate as f64) / want).log2();
            assert!(off.abs() < 12.0 && off_db(&x, want as f32, rate) < -35.0, "{name} {note}: {off:.1} cents, {:.1} dB off", off_db(&x, want as f32, rate));
        }
    }

    #[test]
    fn legato_slides_without_starting_over_and_mono_tongues_again() {
        let rate = 48000.0;
        let notes = [(0.0, 1.2, 60u8, 0.8f32), (0.5, 1.0, 67, 0.8)];
        let at = |x: &[f32], a: f32, b: f32| rms(&x[(a * rate) as usize..(b * rate) as usize]);
        let hz = |x: &[f32], t: f32, near: f64| frequency(&x[(t * rate) as usize..(t * rate) as usize + 4096], near, rate as f64);
        let mut p = values(&[(w::NOISE, 0.0), (w::GLIDE, 30.0)]);
        p[w::VOICES] = w::LEGATO as f32;
        let x = play_notes(&p, &notes, rate, 1.5);
        assert!((20.0 * (at(&x, 0.5, 0.55) / at(&x, 0.4, 0.5)).log10()).abs() < 1.5, "legato keeps its level through the slur");
        assert!((hz(&x, 0.55, 392.0) - 392.0).abs() < 4.0 && (hz(&x, 1.1, 261.6) - 261.6).abs() < 3.0, "it slides to G4 and back to the held C4: {} and {}", hz(&x, 0.55, 392.0), hz(&x, 1.1, 261.6));
        p[w::VOICES] = w::MONO as f32;
        let x = play_notes(&p, &notes, rate, 1.5);
        let dip = x[(0.5 * rate) as usize..(0.6 * rate) as usize].chunks(480).map(rms).fold(f32::MAX, f32::min);
        assert!(20.0 * (dip / at(&x, 0.4, 0.5)).log10() < -2.0, "mono tongues the new note: {:.1} dB", 20.0 * (dip / at(&x, 0.4, 0.5)).log10());
        assert!((hz(&x, 0.7, 392.0) - 392.0).abs() < 4.0);
        p[w::VOICES] = w::POLY as f32;
        let x = play_notes(&p, &notes, rate, 1.5);
        assert!(20.0 * (at(&x, 0.7, 0.9) / at(&x, 0.4, 0.5)).log10() > 1.5, "poly sounds both");
        // A trombone slides over its glide.
        let mut p = preset("Slide Trombone");
        (p[w::VOICES], p[w::GLIDE], p[w::NOISE]) = (w::LEGATO as f32, 300.0, 0.0);
        let x = play_notes(&p, &[(0.0, 1.5, 48, 0.8), (0.5, 1.5, 55, 0.8)], rate, 1.8);
        let mid = hz(&x, 0.65, 85.0);
        assert!(mid > 72.0 && mid < 92.0, "halfway through the slide: {mid:.1} Hz");
    }

    #[test]
    fn the_tongue_speaks_sooner() {
        let rate = 48000.0;
        for (kind, share) in [(w::REED, 0.5), (w::FLUTE, 0.5), (w::BRASS, 0.8)] {
            let rise = |tongue: f32| rise_ms(&play(&values(&[(w::INSTRUMENT, kind as f32), (w::NOISE, 0.0), (w::TONGUE, tongue)]), 60, rate, 1.0, 9.0), rate);
            assert!(rise(100.0) <= share * rise(0.0), "{}: {} ms tongued against {} ms", w::INSTRUMENTS[kind], rise(100.0), rise(0.0));
        }
    }

    #[test]
    fn breath_noise_is_breathy_at_full_and_quiet_at_a_little() {
        let rate = 48000.0;
        let off = |kind: usize, noise: f32| off_db(&play(&values(&[(w::INSTRUMENT, kind as f32), (w::NOISE, noise)]), 60, rate, 1.2, 9.0), 261.6, rate);
        assert!(off(w::FLUTE, 100.0) > -16.0, "a flute at full Noise: {:.1} dB", off(w::FLUTE, 100.0));
        assert!(off(w::FLUTE, 15.0) < -24.0 && off(w::REED, 15.0) < -30.0 && off(w::BRASS, 15.0) < -30.0, "{:.1} {:.1} {:.1}", off(w::FLUTE, 15.0), off(w::REED, 15.0), off(w::BRASS, 15.0));
    }

    #[test]
    fn vibrato_is_the_lips_for_brass_and_the_breath_for_a_flute_and_comes_in_late() {
        let rate = 48000.0;
        let play_vib = |kind: usize| play(&values(&[(w::INSTRUMENT, kind as f32), (w::NOISE, 0.0), (w::VIBRATO, 100.0), (w::VIBRATO_RATE, 5.0)]), 60, rate, 2.0, 9.0);
        let (brass_cents, brass_db) = swing(&play_vib(w::BRASS), 261.6, 1.0, 1.4, rate);
        let (flute_cents, flute_db) = swing(&play_vib(w::FLUTE), 261.6, 1.0, 1.4, rate);
        assert!(brass_cents > 40.0 && brass_db < 1.5, "brass: {brass_cents:.0} cents, {brass_db:.1} dB");
        assert!(flute_cents < 20.0 && flute_db > 1.2, "flute: {flute_cents:.0} cents, {flute_db:.1} dB");
        let reed = play_vib(w::REED);
        let (early, _) = swing(&reed, 261.6, 0.05, 0.25, rate);
        let (late, _) = swing(&reed, 261.6, 1.0, 1.4, rate);
        assert!(early < 0.8 * late, "a reed's vibrato comes in: {early:.0} cents early, {late:.0} late");
    }

    #[test]
    fn mutes_colour_the_bell() {
        let rate = 48000.0;
        let base = preset("Trumpet");
        let muted = |m: usize| {
            let mut p = base.clone();
            (p[w::MUTE], p[w::NOISE]) = (m as f32, 0.0);
            let x = play(&p, 60, rate, 1.0, 9.0);
            let s = x[(0.5 * rate) as usize..].to_vec();
            (rms(&s), centroid(&s, rate as f64))
        };
        let (open, open_c) = muted(w::OPEN);
        let (straight, straight_c) = muted(w::STRAIGHT);
        let (cup, cup_c) = muted(w::CUP);
        let (harmon, harmon_c) = muted(w::HARMON);
        assert!(straight_c > 1.5 * open_c && straight < 0.7 * open, "straight: {straight_c:.0} against {open_c:.0} Hz");
        assert!(harmon_c > 2.0 * open_c && harmon < 0.6 * open, "harmon: {harmon_c:.0} against {open_c:.0} Hz");
        assert!(cup_c < open_c && cup < open, "cup: {cup_c:.0} against {open_c:.0} Hz");
    }

    #[test]
    fn flutter_and_growl_rough_the_note() {
        let rate = 48000.0;
        let x = play(&values(&[(w::NOISE, 0.0), (w::FLUTTER, 100.0)]), 60, rate, 1.2, 9.0);
        let (lo, hi) = x[(0.6 * rate) as usize..].chunks(240).map(rms).fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v), h.max(v)));
        assert!(20.0 * (hi / lo).log10() > 6.0, "flutter tongue cuts the breath: {:.1} dB", 20.0 * (hi / lo).log10());
        let x = play(&values(&[(w::NOISE, 0.0), (w::GROWL, 100.0)]), 60, rate, 1.2, 9.0);
        assert!(off_db(&x, 261.6, rate) > -25.0, "a growl roughs a reed: {:.1} dB", off_db(&x, 261.6, rate));
        let x = play(&values(&[(w::INSTRUMENT, w::BRASS as f32), (w::NOISE, 0.0), (w::GROWL, 100.0)]), 60, rate, 1.2, 9.0);
        assert!(off_db(&x, 261.6, rate) > -15.0 && cents_off(&x[(0.6 * rate) as usize..], 60, rate).abs() < 30.0, "a growl roughs brass without losing the note: {:.1} dB, {:.0} cents", off_db(&x, 261.6, rate), cents_off(&x[(0.6 * rate) as usize..], 60, rate));
    }
}
