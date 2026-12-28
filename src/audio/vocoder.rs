//! The Vocoder: the shape a voice's spectrum has from moment to moment, given to another sound, the
//! carrier, which then speaks.
//!
//! It is a channel vocoder (Dudley, 1939): a bank of filters takes the voice apart into bands, another
//! alike takes the carrier apart, and each of the carrier's bands is turned up and down as loud as the
//! voice's is. The bands are evenly apart in hearing (see `filter_bank`): about twenty of them are as
//! many as speech needs, more is a finer picture of the voice that follows it slower, as narrow
//! filters ring longer. What makes the words clear is how fast the bands follow, which Shannon et al.
//! (Science 270, 1995) found carries speech even in three or four of them.
//!
//! How loud a band is comes from the band and itself a quarter turn on together (squared and added),
//! which is how far out its wave reaches at every moment of it, so nothing of the wave is left to be
//! smoothed away and the Attack and Release are only how fast it follows. They are the compressors'
//! smoothing (`dynamics::Smooth`): each rise taken at once and let go at the Release's pace, that
//! followed at the Attack's. The `Follower`'s hold on each peak, which keeps it still under a wave's
//! own turns, would only make the words run into each other here.
//!
//! The carrier comes as loud and as bright as it may. Each of its bands is weighed against how loud it
//! has lately been, all or (with less Flatten) part of the way to as loud as the others, so a dull
//! carrier has something to say an E with; the whole of it against the loudest it has been over the last
//! seconds, so its own notes still start and die away; and what comes out against what was asked of it,
//! by how loud both have been over the last second, so it is as loud as the voice whatever the carrier.
//!
//! No carrier hisses as an S does, so while the voice does (it has more over 2 kHz than under 800 Hz, as
//! Visser's detector has it, dB magazine 1981) the upper bands are given noise instead, by the
//! Sibilance.

use super::dsp::{Biquad, Block, Context, Effect, Glide, Glides, Ramp, db_to_gain, midi_hz, param, peak};
use super::dynamics::{Smooth, Times};
use super::filter_bank::{Design, FilterBank, Layout, MOST};
use super::psola::Voice;
use super::synth::{Level, square_level, tables};
use crate::model::{chord, nearest_note, scale, vocoder as v};

/// How often the bands' levels are looked at and their gains set, a second: every 16 samples at 48 kHz.
/// In between the gains glide.
const LOOKS: f64 = 3000.0;
/// How long each of the carrier's bands' level is measured over, in seconds.
const CARRIER_OVER: f64 = 0.03;
/// How far over the level measured a band of the carrier may be: past this (in power, against a tone's)
/// it is taken for as loud as it is now, so a note starting out of silence isn't lifted as silence was.
const CREST: f64 = 2.0;
/// The most a band of the carrier is lifted over how loud its bands are on average, in dB: under
/// that there is nothing in it but what its filter lets by of the others.
const MOST_LIFT: f64 = 30.0;
/// How long the carrier is remembered as loud as it was (its time constant, in seconds), and the least
/// it is taken for, a band: quieter it is silence, and stays quiet.
const LOUD_OVER: f64 = 3.0;
const LEAST_LOUD: f64 = 1e-3;
/// How long what comes out is weighed against the voice over, in seconds, and how far it is turned
/// either way at most.
const MATCH_OVER: f64 = 1.0;
const MOST_MATCH: f64 = 4.0;
/// The voice hisses once it is this many dB louder up high than down low, and does nothing else from the
/// second on; how fast that is taken up and let go, in seconds.
const HISSES: [f64; 2] = [-3.0, 6.0];
const HISS_ABOVE: f64 = 2000.0;
const VOICE_BELOW: f64 = 800.0;
const HISS_UP: f64 = 0.002;
const HISS_DOWN: f64 = 0.01;
/// From where on the bands take noise when it does, in Hz, and from where on nothing else.
const NOISE_FROM: f64 = 1000.0;
const NOISE_ALL: f64 = 2800.0;
/// How loud the carrier is where no voice shapes it (Depth at 0): -20 dBFS.
const UNSHAPED: f64 = 0.1;
/// How long it takes to go quiet before another carrier or number of bands is taken up, and to come back.
const FADE_OUT: f64 = 0.004;
const FADE_IN: f64 = 0.015;
/// The most notes the built-in carrier plays: the one it is on and a chord's.
const NOTES: usize = 1 + chord::MOST;
/// How long a note of its chord takes to come in or go, in seconds.
const NOTE_FADE: f64 = 0.01;
/// How much nearer another note of the scale the voice has to be than the one it is on, in semitones.
const HOLD_ON: f64 = 0.2;

/// What the bands were last doing, for the editor's picture: each one's root mean square.
#[derive(Clone, Copy, Debug)]
pub struct BandView {
    pub bands: usize,
    /// The voice's, the carrier's (against the loudest it has lately been) and what comes out.
    pub voice: [f32; MOST],
    pub carrier: [f32; MOST],
    pub out: [f32; MOST],
    /// How much of what comes out is noise, 0 to 1.
    pub noise: [f32; MOST],
}

/// How much of the way to where it is going something gets in `dt`, `over` its time constant.
fn share(over: f64, dt: f64) -> f64 {
    1.0 - (-dt / over.max(1e-6)).exp()
}

/// White noise from -1 to 1 by where in the song it is, so it is the same live and rendered.
fn noise_at(sample: i64, side: u64) -> f64 {
    let mut h = (sample as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ side.wrapping_mul(0xD1B5_4A32_D192_ED03);
    h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (h >> 11) as f64 / (1u64 << 52) as f64 - 1.0
}

/// What it is set to at a moment, but for what it has to go quiet to change (`Kind`).
#[derive(Clone, Copy)]
struct Settings {
    pitch: usize,
    note: f64,
    chord: usize,
    tune: f64,
    pulse_width: f64,
    detune: f64,
    glide: f64,
    layout: Layout,
    attack: f64,
    release: f64,
    formant: f64,
    flatten: f64,
    sibilance: f64,
    freeze: bool,
    /// The notes the voice's pitch is put on, a bit for each of the twelve.
    scale: u16,
}

impl Settings {
    /// As they are at sample `i` of a block, for `bands` bands.
    fn at(glide: &Glide, i: usize, params: &[f32], bands: usize, scale: u16) -> Self {
        let choice = |index: usize| param(params, index, 0.0).round().max(0.0) as usize;
        let percent = |index: usize, fallback: f64| (glide.at(index, i, fallback) / 100.0).max(0.0);
        Self {
            pitch: choice(v::PITCH),
            note: v::LOWEST_NOTE as f64 + choice(v::NOTE) as f64,
            chord: choice(v::CHORD),
            tune: glide.at(v::TUNE, i, 0.0),
            pulse_width: percent(v::PULSE_WIDTH, 25.0),
            detune: glide.at(v::DETUNE, i, 0.0) / 100.0,
            glide: glide.at(v::GLIDE, i, 0.0) / 1000.0,
            layout: Layout { bands, low: glide.at(v::LOW, i, 100.0), high: glide.at(v::HIGH, i, 12000.0), width: percent(v::BANDWIDTH, 100.0) },
            attack: glide.at(v::ATTACK, i, 2.0),
            release: glide.at(v::RELEASE, i, 15.0),
            formant: glide.at(v::FORMANT, i, 0.0),
            flatten: percent(v::FLATTEN, 100.0).min(1.0),
            sibilance: percent(v::SIBILANCE, 60.0).min(1.0),
            freeze: param(params, v::FREEZE, 0.0) >= 0.5,
            scale,
        }
    }
}

/// What it goes quiet for a moment to change.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Kind {
    carrier: usize,
    wave: usize,
    bands: usize,
}

/// A note of the built-in carrier: an oscillator on each side.
#[derive(Clone, Copy, Default)]
struct Note {
    pitch: f64,
    level: f64,
    phase: [f64; 2],
    step: [f64; 2],
    cycle: [Level; 2],
}

/// The built-in carrier: a chord of the Polysynth's saws or pulses, on a note or on the voice's pitch,
/// or noise.
struct Synth {
    rate: f64,
    /// What passes for the voice, for its pitch.
    voice: Voice,
    /// The voice's pitch last found, and the note it is on when it is put on the scale's.
    found: Option<f64>,
    held: Option<f64>,
    notes: [Note; NOTES],
    pulse: f64,
}

impl Synth {
    fn new(rate: f64) -> Self {
        Self { rate, voice: Voice::new(rate), found: None, held: None, notes: [Note::default(); NOTES], pulse: 0.0 }
    }

    fn hear(&mut self, voice: f64) {
        let found = &mut self.found;
        self.voice.take([voice; 2], |pitch, _| {
            *found = pitch.or(*found);
            [0.0; 2]
        });
    }

    /// The note it is on: the one set until the voice has had a pitch.
    fn root(&mut self, s: &Settings) -> f64 {
        let found = match (s.pitch, self.found) {
            (v::FOLLOW, Some(found)) => return found,
            (v::IN_SCALE, Some(found)) => found,
            _ => return s.note,
        };
        let (near, was) = (nearest_note(s.scale, found), self.held.unwrap_or(f64::INFINITY));
        let stays = nearest_note(s.scale, was) == was && (found - was).abs() <= (found - near).abs() + HOLD_ON;
        let on = if stays { was } else { near };
        self.held = Some(on);
        on
    }

    /// Moves each note toward where it is asked to be, `dt` on; at once the `first` time.
    fn aim(&mut self, s: &Settings, dt: f64, first: bool) {
        let root = self.root(s) + s.tune;
        let chord = chord::named(s.chord);
        let loud = 0.25 / (1.0 + chord.len() as f64).sqrt();
        // The Glide is the time it takes nearly all the way (95%).
        let (moved, faded) = if first { (1.0, 1.0) } else { (share(s.glide / 3.0, dt), share(NOTE_FADE, dt)) };
        for (k, note) in self.notes.iter_mut().enumerate() {
            let over = if k == 0 { Some(0.0) } else { chord.get(k - 1).map(|(semitones, _)| *semitones as f64) };
            if let Some(over) = over {
                let to = root + over;
                note.pitch += (to - note.pitch) * if note.level < 1e-4 { 1.0 } else { moved };
            }
            note.level += (over.map_or(0.0, |_| loud) - note.level) * faded;
            if over.is_none() && note.level < 1e-6 {
                note.level = 0.0;
            }
            for (side, apart) in [-0.5, 0.5].into_iter().enumerate() {
                let hz = midi_hz(note.pitch + apart * s.detune).clamp(10.0, self.rate * 0.4);
                note.step[side] = hz / self.rate;
                note.cycle[side] = square_level(hz, self.rate);
            }
        }
        self.pulse = ((0.5 - s.pulse_width) / 0.46).clamp(0.0, 1.0);
    }

    /// Puts each note's wave where it is `sample` samples into the song, had it always been on it.
    fn start(&mut self, sample: i64) {
        for note in &mut self.notes {
            note.phase = note.step.map(|step| (sample as f64 * step).rem_euclid(1.0));
        }
    }

    fn next(&mut self, wave: usize, sample: i64) -> [f64; 2] {
        if wave == v::NOISE {
            return [1, 2].map(|side| noise_at(sample, side) * 0.4);
        }
        let tables = tables();
        let mut out = [0.0; 2];
        for note in self.notes.iter_mut().filter(|n| n.level > 0.0) {
            for (side, out) in out.iter_mut().enumerate() {
                let (phase, cycle) = (note.phase[side], note.cycle[side]);
                *out += note.level * if wave == v::PULSE { tables.pulse(self.pulse, cycle, phase) } else { tables.classic[2].sample(0.0, cycle, phase) };
                let next = phase + note.step[side];
                note.phase[side] = next - next.floor();
            }
        }
        out
    }
}

/// The bands: the voice's levels and what is made of the carrier with them.
struct Bands {
    rate: f64,
    /// How many samples there are between looks, how long that is, and how many have come since the last.
    every: usize,
    dt: f64,
    since: usize,
    layout: Layout,
    design: Design,
    voice: FilterBank,
    carrier: [FilterBank; 2],
    noise: FilterBank,
    /// Since the last look, each band's power summed: the voice's, and the carrier's with the most it
    /// reached; the voice's low and high parts', and what came out's.
    heard: [f64; MOST],
    carried: [f64; MOST],
    reached: [f64; MOST],
    parts: [f64; 2],
    came: f64,
    /// Each band's level: the voice's, smoothed, and the carrier's, in power.
    smooth: [Smooth; MOST],
    levels: [f64; MOST],
    carrying: [f64; MOST],
    /// Which of the voice's bands each is given (between two, a fraction) at the Formant it was worked
    /// out for, and how much of it is noise when the voice only hisses.
    from: [f64; MOST],
    formant: f64,
    takes: [f64; MOST],
    /// The voice's power low and high, and how far it hisses.
    low: Biquad,
    high: Biquad,
    tilt: [f64; 2],
    hiss: f64,
    /// The loudest the carrier has lately been, a band, and the power asked of it since the last look.
    loudest: f64,
    asked: f64,
    /// Over the last second, the voice's power and that of its levels (which reach for its peaks), and
    /// the power asked of the carrier and that which came out; and what that turns the sound up by.
    spoken: [f64; 2],
    matched: [f64; 2],
    trim: Ramp,
    /// Each band's gain, the carrier's and the noise's, and how far it moves a sample.
    gains: [f64; MOST],
    noises: [f64; MOST],
    gain_steps: [f64; MOST],
    noise_steps: [f64; MOST],
    /// Whether there is any noise in it: through most of what a voice says there is none, and none is
    /// made then.
    hissing: bool,
    /// The gain of the carrier's bands left as they are, for a Depth under 100%.
    unshaped: Ramp,
}

impl Bands {
    fn new(rate: f64) -> Self {
        let every = ((rate / LOOKS).round() as usize).max(1);
        let layout = Layout { bands: 0, low: 0.0, high: 0.0, width: 0.0 };
        let (mut low, mut high) = (Biquad::default(), Biquad::default());
        low.lowpass(VOICE_BELOW, rate);
        high.highpass(HISS_ABOVE, rate);
        Self {
            rate,
            every,
            dt: every as f64 / rate,
            since: 0,
            layout,
            design: Design::default(),
            voice: FilterBank::default(),
            carrier: Default::default(),
            noise: FilterBank::default(),
            heard: [0.0; MOST],
            carried: [0.0; MOST],
            reached: [0.0; MOST],
            parts: [0.0; 2],
            came: 0.0,
            smooth: [Smooth::default(); MOST],
            levels: [0.0; MOST],
            carrying: [0.0; MOST],
            from: [0.0; MOST],
            formant: 0.0,
            takes: [0.0; MOST],
            low,
            high,
            tilt: [0.0; 2],
            hiss: 0.0,
            loudest: 0.0,
            asked: 0.0,
            spoken: [0.0; 2],
            matched: [0.0; 2],
            trim: Ramp { at: 1.0, step: 0.0 },
            gains: [0.0; MOST],
            noises: [0.0; MOST],
            gain_steps: [0.0; MOST],
            noise_steps: [0.0; MOST],
            hissing: false,
            unshaped: Ramp::default(),
        }
    }

    /// Puts the bands at `layout` and moves the voice's `formant` semitones over them.
    fn tune(&mut self, layout: Layout, formant: f64) {
        let moved = layout != self.layout;
        if moved {
            self.layout = layout;
            self.design.set(&layout, self.rate);
        }
        if moved || formant != self.formant {
            self.formant = formant;
            let ratio = 2f64.powf(-formant / 12.0);
            for k in 0..layout.bands {
                let middle = layout.middle(k);
                self.from[k] = if formant == 0.0 { k as f64 } else { layout.place(middle * ratio) };
                self.takes[k] = ((middle / NOISE_FROM).ln() / (NOISE_ALL / NOISE_FROM).ln()).clamp(0.0, 1.0);
            }
        }
    }

    /// Starts over with another carrier or number of bands, the voice's levels carried over to the
    /// bands nearest: a held (frozen) voice goes on saying what it said. How it was matched counts for
    /// less, as another carrier may need another.
    fn restart(&mut self, layout: Layout) {
        let (was, levels, smooth) = (self.layout, self.levels, self.smooth);
        *self = Self { spoken: self.spoken, matched: self.matched.map(|m| m * 0.1), trim: self.trim, hiss: self.hiss, tilt: self.tilt, low: self.low, high: self.high, ..Self::new(self.rate) };
        self.tune(layout, 0.0);
        if was.bands > 0 {
            for k in 0..layout.bands {
                let from = (was.place(layout.middle(k)).round().max(0.0) as usize).min(was.bands - 1);
                (self.levels[k], self.smooth[k]) = (levels[from], smooth[from]);
            }
        }
    }

    /// Looks at the levels since the last look and sets where the gains go from here.
    fn look(&mut self, s: &Settings) {
        let (n, dt, each) = (self.design.bands(), self.dt, 1.0 / self.every as f64);
        let forget = 1.0 - share(MATCH_OVER, dt);
        // How loud each of the voice's bands is, and whether it hisses. A band and itself a quarter
        // turn on have twice its power between them.
        if !s.freeze {
            let times = Times::new(s.attack, s.release, false, 1.0 / dt);
            for ((level, smooth), heard) in self.levels[..n].iter_mut().zip(&mut self.smooth).zip(&self.heard) {
                *level = smooth.next((heard * 0.5 * each).sqrt(), &times);
            }
            let powers = [self.heard[..n].iter().sum::<f64>() * 0.5 * each, self.levels[..n].iter().map(|l| l * l).sum()];
            for (spoken, power) in self.spoken.iter_mut().zip(powers) {
                *spoken = (*spoken + power * dt) * forget;
            }
            for (tilt, part) in self.tilt.iter_mut().zip(self.parts) {
                let now = part * each;
                *tilt += (now - *tilt) * share(if now > *tilt { HISS_UP } else { HISS_DOWN }, dt);
            }
            let over = 10.0 * ((self.tilt[1] + 1e-12) / (self.tilt[0] + 1e-12)).log10();
            let along = ((over - HISSES[0]) / (HISSES[1] - HISSES[0])).clamp(0.0, 1.0);
            self.hiss = along * along * (3.0 - 2.0 * along);
        }
        // How loud each of the carrier's is, both sides together, and all of them on average.
        let settle = share(CARRIER_OVER, dt);
        let mut carrying = [0.0; MOST];
        for (k, carrying) in carrying[..n].iter_mut().enumerate() {
            self.carrying[k] += (self.carried[k] * 0.25 * each - self.carrying[k]) * settle;
            *carrying = self.carrying[k].max(self.reached[k] * 0.25 / CREST);
        }
        let average = (carrying[..n].iter().sum::<f64>() / n as f64).sqrt();
        self.loudest = average.max(self.loudest * (1.0 - share(LOUD_OVER, dt))).max(LEAST_LOUD);
        // What came out against what was asked of the carrier, as far as it was there to say it. Both are
        // forgotten alike, so what one is to the other holds through silence.
        let now = average / self.loudest;
        self.matched = [(self.matched[0] + self.asked * dt) * forget, (self.matched[1] + self.came * 0.5 * each * dt) * forget];
        // It starts as it is: this much was matched before there was any.
        let [spoken, level, asked, came] = [self.spoken[0], self.spoken[1], self.matched[0], self.matched[1]].map(|p| p + 1e-8);
        let trim = ((spoken / level).min(1.0) * asked / came).sqrt();
        self.trim.aim(trim.clamp(1.0 / MOST_MATCH, MOST_MATCH), Some(self.every));
        // Each band's gains: as loud as the voice's, the carrier's own loudness taken off as far as the
        // Flatten asks.
        let least = average * db_to_gain(-MOST_LIFT) + 1e-12;
        let bands = n as f64;
        self.asked = 0.0;
        let level = |at: f64| if (0.0..bands).contains(&at) { self.levels[at as usize].powi(2) } else { 0.0 };
        for (k, carrying) in carrying[..n].iter().enumerate() {
            let (below, between) = (self.from[k].floor(), self.from[k] - self.from[k].floor());
            let given = (level(below) * (1.0 - between) + level(below + 1.0) * between).sqrt();
            let over = average / carrying.sqrt().max(least);
            let evened = if s.flatten >= 1.0 { over } else { over.powf(s.flatten) };
            let noise = s.sibilance * self.hiss * self.takes[k];
            self.asked += (given * now).powi(2);
            self.gain_steps[k] = (given * evened / self.loudest * (1.0 - noise).sqrt() - self.gains[k]) * each;
            self.noise_steps[k] = (given / self.design.noise[k] * now * noise.sqrt() - self.noises[k]) * each;
        }
        self.hissing = s.sibilance * self.hiss > 0.0 || self.noises[..n].iter().any(|g| *g > 1e-9);
        self.unshaped.aim(UNSHAPED / (self.loudest * bands.sqrt()), Some(self.every));
        self.heard[..n].fill(0.0);
        self.carried[..n].fill(0.0);
        self.reached[..n].fill(0.0);
        (self.parts, self.came) = ([0.0; 2], 0.0);
    }

    /// The next sample of the `voice` and the `carrier`'s two sides, with `noise` for what it hisses: the
    /// carrier as the voice shapes it `depth` of the way.
    fn next(&mut self, voice: f64, carrier: [f64; 2], noise: impl Fn() -> f64, depth: f64) -> [f64; 2] {
        let n = self.design.bands().min(MOST);
        self.voice.run(voice, &self.design);
        for (bank, x) in self.carrier.iter_mut().zip(carrier) {
            bank.run(x, &self.design);
        }
        if self.hissing {
            // White noise as `noise_at` gives it has a third of the power of one of 1.
            self.noise.run(noise() * 3f64.sqrt(), &self.design);
        }
        self.parts[0] += self.low.run(voice, 0).powi(2);
        self.parts[1] += self.high.run(voice, 0).powi(2);
        let ([left, right], [mut l, mut r, mut plain_l, mut plain_r]) = (&self.carrier, [0.0; 4]);
        for k in 0..n {
            self.heard[k] += self.voice.out[k] * self.voice.out[k] + self.voice.turned[k] * self.voice.turned[k];
            let power = left.out[k] * left.out[k] + left.turned[k] * left.turned[k] + right.out[k] * right.out[k] + right.turned[k] * right.turned[k];
            self.carried[k] += power;
            self.reached[k] = self.reached[k].max(power);
            self.gains[k] += self.gain_steps[k];
            self.noises[k] += self.noise_steps[k];
        }
        for k in 0..n {
            let hiss = self.noise.out[k] * self.noises[k];
            l += left.out[k] * self.gains[k] + hiss;
            r += right.out[k] * self.gains[k] + hiss;
            plain_l += left.out[k];
            plain_r += right.out[k];
        }
        self.came += l * l + r * r;
        let (shaped, plain) = (self.trim.next() * depth, self.unshaped.next() * (1.0 - depth));
        [l * shaped + plain_l * plain, r * shaped + plain_r * plain]
    }

    /// Whether the voice is silent (-70 dBFS a band), so what the carrier does can't be heard.
    fn quiet(&self) -> bool {
        self.levels[..self.design.bands()].iter().all(|l| *l < 3e-4)
    }

    fn view(&self) -> BandView {
        let n = self.design.bands();
        let mut view = BandView { bands: n, voice: [0.0; MOST], carrier: [0.0; MOST], out: [0.0; MOST], noise: [0.0; MOST] };
        for k in 0..n {
            let carrier = self.carrying[k].sqrt();
            view.voice[k] = self.levels[k] as f32;
            view.carrier[k] = (carrier / self.loudest) as f32;
            let (sung, hissed) = (self.gains[k] * carrier, self.noises[k] * self.design.noise[k]);
            let power = sung * sung + hissed * hissed;
            view.out[k] = (power.sqrt() * self.trim.at) as f32;
            view.noise[k] = if power > 0.0 { (hissed * hissed / power) as f32 } else { 0.0 };
        }
        view
    }
}

pub struct Vocoder {
    rate: f64,
    bands: Bands,
    synth: Synth,
    /// What it is; none before its first block.
    kind: Option<Kind>,
    /// How far it is there, 0 to 1: down to 0 before it becomes another `Kind`.
    fade: f64,
    /// The sample of the song that comes next, if nothing jumps.
    sample: i64,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Vocoder {
    pub fn new(rate: f64) -> Self {
        // Made here, not on the audio thread.
        tables();
        Self { rate, bands: Bands::new(rate), synth: Synth::new(rate), kind: None, fade: 1.0, sample: 0, glides: Glides::new(), last: None }
    }
}

impl Effect for Vocoder {
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        self.process_keyed(ctx, params, buf, None);
    }

    /// The input is the voice, or the carrier with the key the voice; without a key, both.
    fn process_keyed(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, key: Option<&Block>) {
        let mut probe = super::Probe { input: peak(buf, ctx.len), key: key.map_or(0.0, |k| peak(k, ctx.len)), gain: 1.0, ..Default::default() };
        let glide = self.glides.begin(params, ctx.len);
        let choice = |index: usize| param(params, index, 0.0).round().max(0.0) as usize;
        let carrier = choice(v::CARRIER);
        let asked = Kind { carrier, wave: if carrier == v::BUILT_IN { choice(v::WAVE) } else { v::SAW }, bands: choice(v::BANDS).clamp(v::LEAST_BANDS, v::MOST_BANDS) };
        let scale = scale::mask(0, 0, ctx.scale);
        let settings = |i: usize, bands: usize| Settings::at(&glide, i, params, bands, scale);
        // Where in the song it is, in samples. After a jump the built-in carrier goes on as it was, but
        // where nothing of it is heard: there it starts as if it had played from the song's start, so
        // it is the same however it was got to.
        let sample = if ctx.beats_per_sample > 0.0 { (ctx.beat / ctx.beats_per_sample).round() as i64 } else { self.sample };
        let jumped = (sample - self.sample).abs() > 1;
        self.sample = sample + ctx.len as i64;
        if self.kind.is_none() || (jumped && self.bands.quiet()) {
            self.synth.aim(&settings(0, asked.bands), self.bands.dt, true);
            self.synth.start(sample);
        }
        let mut kind = *self.kind.get_or_insert_with(|| {
            self.bands.restart(settings(0, asked.bands).layout);
            asked
        });
        let (out, back) = (1.0 / (FADE_OUT * self.rate), 1.0 / (FADE_IN * self.rate));
        for i in 0..ctx.len {
            if kind != asked {
                self.fade = (self.fade - out).max(0.0);
                if self.fade == 0.0 {
                    kind = asked;
                    self.bands.restart(settings(i, asked.bands).layout);
                }
            } else if self.fade < 1.0 {
                self.fade = (self.fade + back).min(1.0);
            }
            let input = [buf.l[i] as f64, buf.r[i] as f64];
            let other = key.map_or(input, |k| [k.l[i] as f64, k.r[i] as f64]);
            let voice = if kind.carrier == v::INPUT { other } else { input };
            let voice = 0.5 * (voice[0] + voice[1]);
            let at = sample + i as i64;
            let carrier = match kind.carrier {
                v::SIDECHAIN => other,
                v::INPUT => input,
                _ => {
                    if kind.wave != v::NOISE && choice(v::PITCH) != v::NOTE_SET && param(params, v::FREEZE, 0.0) < 0.5 {
                        self.synth.hear(voice);
                    }
                    self.synth.next(kind.wave, at)
                }
            };
            let depth = (glide.at(v::DEPTH, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let wet = self.bands.next(voice, carrier, || noise_at(at, 0), depth);
            self.bands.since += 1;
            if self.bands.since >= self.bands.every {
                self.bands.since = 0;
                let s = settings(i, kind.bands);
                self.bands.tune(s.layout, s.formant);
                self.bands.look(&s);
                if kind.carrier == v::BUILT_IN {
                    self.synth.aim(&s, self.bands.dt, false);
                }
            }
            // As loud between the two as either, as they are nothing alike.
            let (loud, dry) = ((glide.at(v::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0) * std::f64::consts::FRAC_PI_2).sin_cos();
            let loud = loud * self.fade * db_to_gain(glide.at(v::OUTPUT, i, 0.0));
            buf.l[i] = (input[0] * dry + wet[0] * loud) as f32;
            buf.r[i] = (input[1] * dry + wet[1] * loud) as f32;
        }
        self.kind = Some(kind);
        probe.output = peak(buf, ctx.len);
        self.last = Some(probe);
    }

    fn rests(&self, _ctx: &Context, params: &[f32], _samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>]) -> Option<super::rest::After> {
        Some(super::rest::After::fed(1.5 + 14.0 * param(params, v::RELEASE, 50.0) / 1000.0))
    }

    fn rested(&mut self, samples: u32) {
        // The carrier's waves go on through it, and it is told of no jump.
        self.sample += samples as i64;
        for note in &mut self.synth.notes {
            for (phase, step) in note.phase.iter_mut().zip(note.step) {
                *phase = (*phase + step * samples as f64).rem_euclid(1.0);
            }
        }
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn bands(&self) -> Option<BandView> {
        Some(self.bands.view())
    }
}

#[cfg(test)]
mod tests {
    use rustfft::FftPlanner;
    use rustfft::num_complex::Complex;

    use super::*;
    use crate::model::{Device, Uid};

    const RATE: f64 = 48000.0;
    const AH: [f64; 4] = [700.0, 1220.0, 2600.0, 3500.0];
    const EE: [f64; 4] = [300.0, 2200.0, 3000.0, 3700.0];
    const OO: [f64; 4] = [320.0, 800.0, 2300.0, 3400.0];

    fn params(values: &[(usize, f32)]) -> Vec<f32> {
        let device = Device::create("Vocoder", Uid(0)).unwrap();
        let mut p: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        for (i, v) in values {
            p[*i] = *v;
        }
        p
    }

    /// Runs `x` (on both sides) through it `from` samples into the song, in blocks as long as `cut`
    /// says in turn, with the parameters `set` gives at each block's start.
    fn run_as(rate: f64, x: &[f64], key: Option<&[f64]>, set: impl Fn(usize) -> Vec<f32>, cut: &[usize], from: i64) -> Vec<[f64; 2]> {
        let mut device = Vocoder::new(rate);
        let step = 2.0 / rate;
        let mut out = Vec::with_capacity(x.len());
        let mut cuts = cut.iter().cycle();
        while out.len() < x.len() {
            let at = out.len();
            let len = (*cuts.next().unwrap()).min(x.len() - at);
            let block = |x: &[f64]| {
                let mut b = Block::default();
                for (i, v) in x[at..at + len].iter().enumerate() {
                    (b.l[i], b.r[i]) = (*v as f32, *v as f32);
                }
                b
            };
            let beat = (from + at as i64) as f64 * step;
            let ctx = Context { sample_rate: rate as f32, beat, position: beat, beats_per_sample: step, len, tempo: 120.0, playing: true, frame: at as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut b = block(x);
            device.process_keyed(&ctx, &set(at), &mut b, key.map(block).as_ref());
            out.extend((0..len).map(|i| [b.l[i] as f64, b.r[i] as f64]));
        }
        out
    }

    fn run(x: &[f64], key: Option<&[f64]>, params: &[f32]) -> Vec<f64> {
        run_as(RATE, x, key, |_| params.to_vec(), &[64], 0).into_iter().map(|[l, _]| l).collect()
    }

    fn saw(rate: f64, hz: f64, seconds: f64) -> Vec<f64> {
        let partials = (rate * 0.45 / hz) as usize;
        (0..(rate * seconds) as usize).map(|i| (1..=partials).map(|k| (std::f64::consts::TAU * hz * k as f64 * i as f64 / rate).sin() / k as f64).sum::<f64>() * 0.3).collect()
    }

    fn hiss(seconds: f64) -> Vec<f64> {
        (0..(RATE * seconds) as i64).map(|i| noise_at(i, 77)).collect()
    }

    /// A voice at `hz` saying a vowel: a saw through resonators at its formants, at -20 dBFS.
    fn vowel(rate: f64, hz: f64, formants: &[f64], seconds: f64) -> Vec<f64> {
        let source = saw(rate, hz, seconds);
        let mut out = vec![0.0; source.len()];
        // Side by side, each a little quieter than the one below, as formants of a voice are.
        for (n, f) in formants.iter().enumerate() {
            let mut filter = Biquad::default();
            filter.bandpass(*f, f / (80.0 + 0.04 * f), rate);
            for (o, x) in out.iter_mut().zip(&source) {
                *o += filter.run(*x, 0) * if n % 2 == 0 { 1.0 } else { -1.0 };
            }
        }
        let level = rms(&out);
        out.iter().map(|v| v / level * 0.1).collect()
    }

    fn rms(x: &[f64]) -> f64 {
        (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt()
    }

    fn db(ratio: f64) -> f64 {
        20.0 * ratio.max(1e-12).log10()
    }

    /// The power in each bin of the last 32768 samples.
    fn power(x: &[f64]) -> Vec<f64> {
        let n = 32768;
        let mut s: Vec<Complex<f64>> = x[x.len() - n..].iter().enumerate().map(|(i, v)| Complex::new(v * (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        s[..n / 2].iter().map(|c| c.norm_sqr()).collect()
    }

    /// How loud `x` is about each of 20 places from 200 to 4500 Hz against all of them, in dB: the shape
    /// a vowel is known by. Each takes in three places' width, so where the harmonics fall matters less.
    fn shape(x: &[f64], rate: f64) -> Vec<f64> {
        let (bins, layout) = (power(x), Layout { bands: 20, low: 200.0, high: 4500.0, width: 1.0 });
        let bin = |hz: f64| (hz * 32768.0 / rate).round() as usize;
        let bands: Vec<f64> = (0..20).map(|k| bins[bin(layout.at(k as f64 - 1.0))..bin(layout.at(k as f64 + 2.0))].iter().sum()).collect();
        let all: f64 = bands.iter().sum();
        bands.iter().map(|p| 10.0 * (p / all).log10()).collect()
    }

    /// How far two shapes are apart, in dB on average.
    fn apart(a: &[f64], b: &[f64]) -> f64 {
        a.iter().zip(b).map(|(a, b)| (a.max(-45.0) - b.max(-45.0)).abs()).sum::<f64>() / a.len() as f64
    }

    fn chord() -> Vec<f64> {
        let notes: Vec<Vec<f64>> = [110.0, 164.8, 220.0, 277.2].iter().map(|hz| saw(RATE, *hz, 1.5)).collect();
        (0..notes[0].len()).map(|i| notes.iter().map(|n| n[i]).sum()).collect()
    }

    fn through(filter: impl Fn(&mut Biquad), x: &[f64]) -> Vec<f64> {
        let mut f = Biquad::default();
        filter(&mut f);
        x.iter().map(|v| f.run(*v, 0)).collect()
    }

    /// The vowels a voice says come out of every carrier, each nearest the shape of the one said.
    #[test]
    fn a_vowels_formants_come_through_any_carrier() {
        let said = [AH, EE, OO].map(|f| vowel(RATE, 130.0, &f, 1.5));
        let shapes = said.each_ref().map(|x| shape(x, RATE));
        let pad = chord();
        let noise = hiss(1.5);
        let dull = through(|f| f.lowpass(1000.0, RATE), &pad);
        let keyed = params(&[(v::CARRIER, v::SIDECHAIN as f32)]);
        assert!(Device::create("Vocoder", Uid(0)).unwrap().takes_key());
        let carriers: [(&str, Vec<f32>, Option<&[f64]>); 7] = [
            ("chord", params(&[]), None),
            ("one saw", params(&[(v::CHORD, 0.0)]), None),
            ("pulse", params(&[(v::WAVE, v::PULSE as f32)]), None),
            ("noise", params(&[(v::WAVE, v::NOISE as f32)]), None),
            ("pad", keyed.clone(), Some(&pad)),
            ("dull pad", keyed.clone(), Some(&dull)),
            ("hiss", keyed, Some(&noise)),
        ];
        for (name, p, key) in carriers {
            for (i, x) in said.iter().enumerate() {
                let came = shape(&run(x, key, &p), RATE);
                let far: Vec<f64> = shapes.iter().map(|s| apart(&came, s)).collect();
                assert!(far[i] < 3.5, "{name}, vowel {i}: {:.1} dB from it", far[i]);
                assert!((0..3).all(|k| k == i || far[k] > far[i] * 1.5), "{name}, vowel {i} is as near another: {far:.1?}");
            }
        }
    }

    /// It comes out as loud as the voice whatever the carrier, however loud that is.
    #[test]
    fn it_is_as_loud_as_the_voice() {
        let pad = chord();
        let dull = through(|f| f.lowpass(500.0, RATE), &pad);
        let sine: Vec<f64> = (0..72000).map(|i| (std::f64::consts::TAU * 440.0 * i as f64 / RATE).sin() * 0.5).collect();
        let quiet: Vec<f64> = pad.iter().map(|v| v * 0.03).collect();
        let loud: Vec<f64> = pad.iter().map(|v| v * 4.0).collect();
        for formants in [AH, EE] {
            let x = vowel(RATE, 130.0, &formants, 1.5);
            for (wave, chord) in [(v::SAW, 0.0), (v::SAW, 24.0), (v::PULSE, 0.0), (v::NOISE, 0.0)] {
                let level = db(rms(&run(&x, None, &params(&[(v::WAVE, wave as f32), (v::CHORD, chord)]))[24000..]) / rms(&x[24000..]));
                assert!(level.abs() < 1.5, "wave {wave}, chord {chord}: {level:+.1} dB");
            }
            for (name, key) in [("pad", &pad), ("dull", &dull), ("sine", &sine), ("quiet", &quiet), ("loud", &loud)] {
                for flatten in [0.0, 100.0] {
                    let level = db(rms(&run(&x, Some(key), &params(&[(v::CARRIER, v::SIDECHAIN as f32), (v::FLATTEN, flatten)]))[24000..]) / rms(&x[24000..]));
                    assert!(level.abs() < 2.0, "{name}, flatten {flatten}: {level:+.1} dB");
                }
            }
        }
    }

    /// What starts out of silence doesn't burst: neither the voice, nor a carrier under it.
    #[test]
    fn nothing_bursts_as_it_starts() {
        let (x, pad) = (vowel(RATE, 130.0, &AH, 1.5), chord());
        let after = |x: &[f64], at: usize| -> Vec<f64> { x.iter().enumerate().map(|(i, v)| if i < at { 0.0 } else { *v }).collect() };
        let keyed = params(&[(v::CARRIER, v::SIDECHAIN as f32)]);
        for (name, x, key) in [("voice", after(&x, 24000), pad.clone()), ("carrier", x.clone(), after(&pad, 24000)), ("both", after(&x, 24000), after(&pad, 24000))] {
            let out = run(&x, Some(&key), &keyed);
            let most = |x: &[f64]| x.iter().fold(0f64, |m, v| m.max(v.abs()));
            assert!(most(&out[..24000]) < 1e-3, "{name}: something before either");
            assert!(most(&out[24000..36000]) < 1.6 * most(&out[48000..]), "{name}: {:.2} at first, {:.2} later", most(&out[24000..36000]), most(&out[48000..]));
        }
    }

    /// The middle of the energy between 150 and 1600 Hz over a flat carrier, in Hz: the first formants.
    fn formant(x: &[f64]) -> f64 {
        let bins = power(x);
        let hz = |k: usize| k as f64 * RATE / 32768.0;
        let most = (103..1092).max_by(|a, b| { let sum = |k: usize| bins[k - 40..k + 40].iter().sum::<f64>(); sum(*a).total_cmp(&sum(*b)) }).unwrap();
        hz(most)
    }

    /// The Formant moves the voice's shape by its semitones, over a carrier that stays.
    #[test]
    fn formant_moves_the_voices_shape() {
        let x = vowel(RATE, 100.0, &[600.0, 1800.0, 2900.0], 1.5);
        let at = |st: f32| formant(&run(&x, None, &params(&[(v::WAVE, v::NOISE as f32), (v::BANDS, 32.0), (v::FORMANT, st), (v::SIBILANCE, 0.0)])));
        let still = at(0.0);
        assert!((still / 600.0).log2().abs() * 12.0 < 2.0, "unmoved at {still:.0} Hz");
        for st in [-7.0, 7.0] {
            let moved = 12.0 * (at(st) / still).log2();
            assert!((moved - st as f64).abs() < 2.0, "{st} st came to {moved:.1}");
        }
    }

    /// An S is noise where the carrier has none to give, by the Sibilance; a vowel is all carrier.
    #[test]
    fn what_hisses_is_noise() {
        let s = through(|f| f.highpass_q(5000.0, 0.7, RATE), &hiss(1.5));
        let ah = vowel(RATE, 130.0, &AH, 1.5);
        let away = |x: &[f64], sibilance: f32| {
            let out = run(x, None, &params(&[(v::NOTE, 45.0), (v::CHORD, 0.0), (v::DETUNE, 0.0), (v::SIBILANCE, sibilance)]));
            crate::audio::measure::db(crate::audio::measure::folded(&out.iter().map(|v| *v as f32).collect::<Vec<_>>(), 440.0, RATE as f32))
        };
        let (with, without, vowel) = (away(&s, 100.0), away(&s, 0.0), away(&ah, 100.0));
        assert!(with > -3.0, "an S is {with:.1} dB noise");
        assert!(without < with - 3.0, "without Sibilance it is {without:.1} dB, with it {with:.1}");
        assert!(vowel < -20.0, "a vowel has {vowel:.1} dB of noise");
    }

    /// At Mix 0 what comes in goes out, to the bit; without a voice nothing does.
    #[test]
    fn mix_off_and_silence_are_left_alone() {
        let x: Vec<f64> = vowel(RATE, 130.0, &AH, 0.5).iter().map(|v| *v as f32 as f64).collect();
        assert_eq!(run(&x, None, &params(&[(v::MIX, 0.0)])), x);
        assert!(run(&vec![0.0; 24000], None, &params(&[])).iter().all(|v| v.abs() < 1e-9));
    }

    /// With the voice gone, a held (Freeze) vowel goes on; let go, it dies away.
    #[test]
    fn freeze_holds_the_vowel() {
        let mut x = vowel(RATE, 130.0, &EE, 2.5);
        x[48000..].fill(0.0);
        let held = |until: usize| run_as(RATE, &x, None, |at| params(&[(v::FREEZE, if (43200..until).contains(&at) { 1.0 } else { 0.0 })]), &[64], 0).into_iter().map(|[l, _]| l).collect::<Vec<_>>();
        let on = held(usize::MAX);
        let before = shape(&on[..43200], RATE);
        assert!(apart(&shape(&on, RATE), &before) < 1.0, "the vowel drifts");
        assert!(db(rms(&on[96000..]) / rms(&on[24000..43200])).abs() < 1.0);
        assert!(rms(&held(72000)[96000..]) < 1e-4);
    }

    /// Where the output runs slower than the bands go up (a headset's 16 kHz), those over it are silent
    /// and the rest say what they do elsewhere, an S and a vowel alike.
    #[test]
    fn a_slow_output_leaves_out_what_it_cannot_hold() {
        let rate = 16000.0;
        for x in [vowel(rate, 130.0, &AH, 3.0), through(|f| f.highpass_q(4000.0, 0.7, rate), &hiss(1.0))] {
            let out: Vec<f64> = run_as(rate, &x, None, |_| params(&[(v::SIBILANCE, 100.0)]), &[64], 0).into_iter().map(|[l, _]| l).collect();
            assert!(out.iter().all(|v| v.is_finite()));
            let level = db(rms(&out[16000..]) / rms(&x[16000..]));
            assert!(level.abs() < 2.0, "{level:+.1} dB");
        }
    }

    /// The same however the blocks fall, and at every rate.
    #[test]
    fn blocks_and_rates_change_nothing() {
        let x = vowel(RATE, 130.0, &AH, 1.5);
        let p = params(&[]);
        let whole = run_as(RATE, &x, None, |_| p.clone(), &[64], 0);
        let cut = run_as(RATE, &x, None, |_| p.clone(), &[1, 17, 64, 5, 33], 0);
        let most = whole.iter().zip(&cut).fold(0f64, |m, (a, b)| m.max((a[0] - b[0]).abs()).max((a[1] - b[1]).abs()));
        assert!(most < 1e-6, "{most}");
        for rate in [44100.0, 96000.0] {
            let y = vowel(rate, 130.0, &AH, 1.5);
            let out: Vec<f64> = run_as(rate, &y, None, |_| p.clone(), &[64], 0).into_iter().map(|[l, _]| l).collect();
            let here: Vec<f64> = whole.iter().map(|[l, _]| *l).collect();
            // The last 32768 samples are another length of it at each rate, but the vowel is steady.
            let off = apart(&shape(&out, rate), &shape(&here, RATE));
            assert!(off < 1.0, "{rate}: {off:.2} dB apart");
            let level = db(rms(&out[out.len() / 2..]) / rms(&here[here.len() / 2..]));
            assert!(level.abs() < 0.3, "{rate}: {level:.2} dB");
        }
    }

    /// Following the voice the carrier is on its pitch, and in a scale on the note nearest it.
    #[test]
    fn the_carrier_follows_the_voices_pitch() {
        let hz = 440.0 * 2f64.powf((57.3 - 69.0) / 12.0);
        let x = vowel(RATE, hz, &AH, 1.5);
        let found = |pitch: usize, tune: f32| {
            let out = run(&x, None, &params(&[(v::PITCH, pitch as f32), (v::CHORD, 0.0), (v::DETUNE, 0.0), (v::TUNE, tune)]));
            let (mut voice, mut found) = (Voice::new(RATE), None);
            for v in &out {
                voice.take([*v; 2], |pitch, _| {
                    found = pitch;
                    [0.0; 2]
                });
            }
            found.unwrap()
        };
        assert!((found(v::FOLLOW, 0.0) - 57.3).abs() < 0.05);
        assert!((found(v::FOLLOW, 7.0) - 64.3).abs() < 0.05);
        assert!((found(v::IN_SCALE, 0.0) - 57.0).abs() < 0.05);
    }

    /// Another carrier, wave or number of bands comes in without a click: nothing steps further than
    /// the sound itself does.
    #[test]
    fn switching_does_not_click() {
        let x = vowel(RATE, 130.0, &AH, 1.0);
        let step = |x: &[[f64; 2]]| x.windows(2).fold(0f64, |m, w| m.max((w[1][0] - w[0][0]).abs()));
        for (index, to) in [(v::BANDS, 36.0), (v::WAVE, 1.0), (v::CARRIER, 2.0), (v::CHORD, 4.0), (v::FORMANT, 12.0), (v::LOW, 400.0), (v::OUTPUT, 6.0)] {
            let out = run_as(RATE, &x, None, |at| if at < 24000 { params(&[]) } else { params(&[(index, to)]) }, &[64], 0);
            let (before, over) = (step(&out[12000..23900]), step(&out[23990..28000]));
            assert!(over < before * 2.5 * if index == v::OUTPUT { 2.0 } else { 1.0 }, "{index} to {to}: {over:.4} against {before:.4}");
        }
    }
}
