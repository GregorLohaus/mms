//! The Organ: a tonewheel organ. One motor turns 91 steel wheels with teeth for as long as it is on,
//! each before a magnet and a coil that sing its one pitch, near a sine; a key closes nine contacts,
//! each putting a wheel on one of nine rails, and a drawbar says how much of its rail is heard. So
//! every note played is made of the same 91 waves, wherever they happen to be round their turns: that
//! is worked out from the song, so a part sounds the same each time it is played and as it renders, and
//! one key costs next to what thirty do.
//!
//! What came of how it was built is what it is known for. The wheels' gears make a scale a little off
//! ours. There are no wheels below the lowest and above the highest, so a drawbar that would ask for one
//! sounds an octave nearer (`wheel`). Coils hear their neighbours' wheels, and two wheels on one axle
//! hear each other (`LEAKS`). The nine contacts close one after the other and bounce, each cutting into a
//! wave wherever it is: the key click. And there is one percussion for the whole manual, which a note
//! strikes only with every other key up.
//!
//! The rails then go through the scanner (`Scanner`), a line of coils and capacitors that a pickup turns
//! back and forth along, the pedal (swell), a tube amplifier, and a rotary speaker (`rotary`).

use std::f64::consts::TAU;

use super::dsp::{Block, Context, Eased, Expression, Glides, Instrument, NoteOn, Route, Routes, SLICE, db_to_gain, note_seed, param, peak, soft_clip};
use super::filter::Pole;
use super::oversample::Held;
use super::rotary::{Cabinet, Clock, amplifier};
use super::shaping::{self, Shape, Shaper};
use super::voices::{Keys, Note, Took, Voice, random};
use super::{Probe, rotary};
use crate::model::organ::{self as o, BARS};
use crate::model::poly;

const WHEELS: usize = 91;
/// How many keys can be down, and how many more there are for those let go to open their contacts.
const KEYS: usize = 61;
const SLOTS: usize = KEYS + 11;
/// As many parameters as each note's expressions can move: the drawbars.
const ROUTES: usize = 64;

/// The gears of the twelve notes from C up: teeth on the motor's side to teeth on the wheel's. The
/// motor turns twenty times a second.
const GEARS: [(f64, f64); 12] = [(85.0, 104.0), (71.0, 82.0), (67.0, 73.0), (105.0, 108.0), (103.0, 100.0), (84.0, 77.0), (74.0, 64.0), (98.0, 80.0), (96.0, 74.0), (88.0, 64.0), (67.0, 46.0), (108.0, 70.0)];
const MOTOR: f64 = 20.0;

/// How loud one drawbar all the way out is, from one key.
const UNIT: f64 = 0.042;
/// How much one coil hears of the others at full Leakage: of the wheel on its own axle, four octaves
/// off, and of the wheels beside it.
const LEAKS: [f64; 2] = [0.063, 0.02];
/// How much all of the wheels together are heard while a key is down, at full Leakage: what the wiring
/// under the keys picks up.
const WHINE: f64 = 0.0009;
/// How much less a wheel gives to each contact it feeds past what one drawbar all the way out takes.
const SHARED: f64 = 0.12;

/// How many times the scanner goes round in a second: it is on the wheels' own axle.
const SCAN: f64 = 412.0 / 60.0;
/// How long each coil and capacitor of its line holds a wave back, in seconds, how many there are, and
/// how many places on it the scanner passes.
const SECTION: f64 = 44.7e-6;
const SECTIONS: usize = 18;
const TAPS: usize = 9;
/// How much of the line each depth goes along.
const DEPTHS: [f64; 3] = [1.0 / 3.0, 0.5, 1.0];

/// How long the percussion takes to fall 60 dB, in seconds, fast and slow; how loud it strikes, normal
/// and soft; and how loud the drawbars are with it at each.
const FALLS: [f64; 2] = [1.0, 4.0];
const STRIKES: [f64; 2] = [2.0, 1.0];
const DRAWN: [f64; 2] = [0.71, 1.0];

/// How long a wheel's wave takes to get from where it was to where a jump in the song has it, in
/// samples.
const LEAP: usize = 64;
/// After this long with nothing to hear, in seconds, only the rotors are worked out.
const REST: f64 = 0.5;
/// The highest key that would play below the manual's wheels, and the lowest wheel the manual has: the
/// twelve below are the pedals'.
const MANUAL: i32 = 36;
const LOWEST: i32 = 13;

/// The wheel drawbar `bar` has key `pitch` sound, counted from 0. Where there is none it is one an
/// octave nearer the middle.
pub fn wheel(pitch: u8, bar: usize) -> usize {
    let lowest = if pitch as i32 >= MANUAL { LOWEST } else { 1 };
    let mut wheel = pitch as i32 - 23 + o::ABOVE[bar];
    while wheel > WHEELS as i32 {
        wheel -= 12;
    }
    while wheel < lowest {
        wheel += 12;
    }
    wheel as usize - 1
}

/// How fast wheel `wheel` sings.
pub fn frequency(wheel: usize) -> f64 {
    // The last seven would be twelve more of 256 teeth's: there was no room for so many, so they have 192
    // and the gears of the notes a fifth up.
    let (note, teeth) = if wheel < 84 { (wheel % 12, 2 << (wheel / 12)) } else { (wheel - 84 + 5, 192) };
    let (driving, driven) = GEARS[note];
    MOTOR * driving / driven * teeth as f64
}

/// How loud a drawbar `out` that far is: 3 dB for each step, from nothing.
pub fn drawn(out: f64) -> f64 {
    let out = out.clamp(0.0, o::OUT as f64);
    out.min(1.0) * db_to_gain(-3.0 * (o::OUT as f64 - out.max(1.0)))
}

/// How smoothly `x` goes from 0 to 1.
fn ease(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// How a wheel sings: its pitch, how loud its coil's filter leaves it, and how much of its second and
/// third harmonic that leaves with it.
#[derive(Clone, Copy, Default)]
struct Wheel {
    hz: f64,
    loud: f64,
    second: f64,
    third: f64,
}

impl Wheel {
    fn new(wheel: usize) -> Self {
        let hz = frequency(wheel);
        // The pedals' twelve are cut square, with a third harmonic that is heard where they aren't.
        let third = if wheel < 12 { 0.25 } else { 0.004 };
        // The ear and what follows make less of the lowest and the highest.
        let octaves = (hz / 1000.0).log2();
        let db = if octaves > 0.0 { -1.6 * octaves } else { 0.2 * octaves * octaves };
        Self { hz, loud: db_to_gain(db) * UNIT, second: 0.008, third }
    }

    /// Its wave from `phase` on (in turns), `step` a sample, into `out`: as much of it as an output that
    /// slow holds, so nothing folds back from over it (a headset's may end at 8 kHz).
    fn sing(&self, phase: f64, step: f64, out: &mut [f64]) {
        let [loud, second, third] = [(1.0, self.loud), (2.0, self.second), (3.0, self.third)].map(|(times, much)| if step * times < 0.5 { much } else { 0.0 });
        // Eight at a time, each going round by eight steps: they can be worked out side by side.
        const LANES: usize = 8;
        let (mut cos, mut sin) = ([0.0; LANES], [0.0; LANES]);
        let (turn_sin, turn_cos) = (TAU * step).sin_cos();
        (sin[0], cos[0]) = (TAU * phase.fract()).sin_cos();
        for k in 1..LANES {
            cos[k] = cos[k - 1] * turn_cos - sin[k - 1] * turn_sin;
            sin[k] = sin[k - 1] * turn_cos + cos[k - 1] * turn_sin;
        }
        let (far_sin, far_cos) = (TAU * step * LANES as f64).sin_cos();
        for out in out.chunks_mut(LANES) {
            for (k, x) in out.iter_mut().enumerate() {
                let (c, s) = (cos[k], sin[k]);
                *x = (s + 2.0 * second * s * c + third * s * (3.0 - 4.0 * s * s)) * loud;
            }
            for k in 0..LANES {
                (cos[k], sin[k]) = (cos[k] * far_cos - sin[k] * far_sin, sin[k] * far_cos + cos[k] * far_sin);
            }
        }
    }
}

type Waves = [[f64; SLICE]; WHEELS];

/// The motor and its wheels.
struct Generator {
    wheels: [Wheel; WHEELS],
    clock: Clock,
    /// How long it has turned at its own speed to be where it is, in seconds.
    turned: f64,
    /// Where it was before the song jumped, and how many samples ago that was, while its waves go over
    /// from there.
    leaving: Option<(f64, usize)>,
    /// The block's waves.
    waves: Box<Waves>,
}

impl Generator {
    fn new() -> Self {
        Self { wheels: std::array::from_fn(Wheel::new), clock: Clock::default(), turned: 0.0, leaving: None, waves: Box::new([[0.0; SLICE]; WHEELS]) }
    }

    /// Turns through a block at `speed` times its own, each wheel's wave into `waves`. With `sounding`,
    /// waves are heard already, and are to go on without a click. Gives where it started from.
    fn turn(&mut self, ctx: &Context, speed: f64, sounding: bool) -> f64 {
        let (seconds, jumped) = self.clock.tick(ctx);
        if !sounding {
            (self.turned, self.leaving) = (seconds * speed, None);
        } else if jumped {
            self.leaving = Some((self.turned, 0));
            self.turned = seconds * speed;
        }
        let (n, by) = (ctx.len, speed / ctx.sample_rate as f64);
        for (wheel, wave) in self.wheels.iter().zip(self.waves.iter_mut()) {
            wheel.sing(wheel.hz * self.turned, wheel.hz * by, &mut wave[..n]);
            if let Some((turned, gone)) = self.leaving {
                let mut was = [0.0; SLICE];
                wheel.sing(wheel.hz * turned, wheel.hz * by, &mut was[..n]);
                for (i, (x, was)) in wave[..n].iter_mut().zip(was).enumerate() {
                    *x = was + (*x - was) * ease((gone + i + 1) as f64 / LEAP as f64);
                }
            }
        }
        self.leaving = self.leaving.map(|(turned, gone)| (turned + n as f64 * by, gone + n)).filter(|(_, gone)| *gone < LEAP);
        let turned = self.turned;
        self.turned += n as f64 * by;
        turned
    }
}

/// What a rail is given of each wheel over a block: evenly from one amount to another by contacts that
/// stay closed, sample by sample by those that move.
struct Rail {
    from: [f64; WHEELS],
    to: [f64; WHEELS],
    moving: Box<Waves>,
    moved: [bool; WHEELS],
}

impl Rail {
    fn new() -> Self {
        Self { from: [0.0; WHEELS], to: [0.0; WHEELS], moving: Box::new([[0.0; SLICE]; WHEELS]), moved: [false; WHEELS] }
    }

    fn clear(&mut self) {
        (self.from, self.to, self.moved) = ([0.0; WHEELS], [0.0; WHEELS], [false; WHEELS]);
    }

    /// How much each sample is given of `wheel` by contacts that move, to add to.
    fn moving(&mut self, wheel: usize) -> &mut [f64; SLICE] {
        if !std::mem::replace(&mut self.moved[wheel], true) {
            self.moving[wheel] = [0.0; SLICE];
        }
        &mut self.moving[wheel]
    }

    /// Adds what it hears of the `waves` to `out`, each wheel's coil hearing the others by `leakage`.
    fn hear(&self, waves: &Waves, leakage: f64, out: &mut [f64]) {
        let n = out.len();
        let still = [0.0; SLICE];
        for w in (0..WHEELS).filter(|w| self.moved[*w] || self.from[*w] != 0.0 || self.to[*w] != 0.0) {
            let (from, by) = (self.from[w], (self.to[w] - self.from[w]) / n as f64);
            let moving = if self.moved[w] { &self.moving[w] } else { &still };
            let near = |other: Option<usize>| other.and_then(|k| waves.get(k)).unwrap_or(&still);
            let (own, axle) = (&waves[w], near(if w < 48 { Some(w + 48) } else { Some(w - 48) }));
            let (below, above) = (near(w.checked_sub(1)), near(Some(w + 1)));
            let [far, beside] = LEAKS.map(|leak| leak * leakage);
            for i in 0..n {
                let given = from + by * (i + 1) as f64 + moving[i];
                let given = given / (1.0 + SHARED * (given - 1.0).max(0.0));
                out[i] += given * (own[i] + axle[i] * far + (below[i] + above[i]) * beside);
            }
        }
    }
}

/// One of a key's contacts: when it closes after the key goes down, in seconds, how it bounces, and
/// when it opens after the key is let go.
#[derive(Clone, Copy, Default)]
struct Contact {
    closes: f64,
    /// How long after closing it is furthest open again, how long that takes, and how far it opens.
    bounces: f64,
    bounce: f64,
    apart: f64,
    opens: f64,
}

impl Contact {
    /// How far it is closed `gone` seconds after its key went down and `up` after that was let go,
    /// closing and opening over `edge`.
    fn closed(&self, gone: f64, up: f64, edge: f64) -> f64 {
        let x = (gone - self.closes - self.bounces) / self.bounce;
        let bounced = if x.abs() < 1.0 { self.apart * (1.0 - x * x) * (1.0 - x * x) } else { 0.0 };
        ease((gone - self.closes) / edge) * (1.0 - bounced) * (1.0 - ease((up - self.opens) / edge))
    }
}

/// A key that is down, or on its way up.
#[derive(Clone, Copy, Default)]
struct Key {
    note: Note,
    contacts: [Contact; BARS],
    /// How long its contacts take to close or open, in seconds, and when the last has settled.
    edge: f64,
    settles: f64,
    /// How long it has been down, and since it was let go (below 0 before), in seconds.
    gone: f64,
    up: Option<f64>,
    /// How loud its velocity makes it.
    loud: f64,
    /// Its drawbars as they were at the last block's end; none before the first.
    bars: Option<[f64; BARS]>,
    /// How many semitones it is bent, and how far that has taken it from where the wheels are, in
    /// seconds of their turning: once bent it has nine of its own.
    bend: f64,
    ahead: f64,
}

impl Voice for Key {
    fn note(&self) -> &Note {
        &self.note
    }

    fn note_mut(&mut self) -> &mut Note {
        &mut self.note
    }
}

impl Key {
    /// Its contacts, for a key pressed with `velocity`, `click` (0 to 1) saying how suddenly they close
    /// and how they bounce.
    fn press(&mut self, note: &NoteOn, click: f64, velocity: f64) {
        let mut seed = note_seed(note);
        // A key pressed softly goes down slowly, and its contacts close further apart.
        let spread = 0.002 + 0.01 * (1.0 - note.velocity as f64).clamp(0.0, 1.0).powi(2);
        self.edge = 0.008 * (0.00008f64 / 0.008).powf(click.sqrt());
        self.contacts = std::array::from_fn(|k| Contact {
            closes: (k as f64 + random(&mut seed)) / BARS as f64 * spread,
            bounces: 0.0006 + 0.0022 * random(&mut seed),
            bounce: 0.0002 + 0.0006 * random(&mut seed),
            apart: click * random(&mut seed),
            opens: 0.003 * random(&mut seed),
        });
        self.settles = self.contacts.iter().map(|c| c.closes + self.edge.max(c.bounces + c.bounce)).fold(0.0, f64::max);
        self.loud = 1.0 - velocity * (1.0 - note.velocity as f64 * note.velocity as f64);
    }
}

/// The vibrato: the sound goes down a line of coils and capacitors, each later than the last, and a
/// scanner goes along it and back, so what it hears comes later and later, its pitch down, then sooner
/// and sooner, its pitch up. With the sound itself beside it that is the chorus.
struct Scanner {
    /// What is on each capacitor and what goes through each coil.
    volts: [f64; SECTIONS + 1],
    amps: [f64; SECTIONS],
    last: f64,
    /// How much of the line it goes along, and how much of the line and of the sound itself is heard.
    set: Eased<3>,
}

impl Scanner {
    fn new(rate: f64) -> Self {
        Self { volts: [0.0; SECTIONS + 1], amps: [0.0; SECTIONS], last: 0.0, set: Eased::new(0.005, rate) }
    }

    /// Takes `sound` through, the wheels having turned for `turned` seconds at its start and `by` a
    /// sample on, set to one of `VIBRATOS`.
    fn run(&mut self, sound: &mut [f64], turned: f64, by: f64, setting: usize, rate: f64) {
        let to = match setting {
            // As far along as it was, while it fades out.
            0 => [Some(self.set.at()[0]).filter(|along| along.is_finite()).unwrap_or(1.0), 0.0, 1.0],
            // The sound and the line's together: as loud as one.
            k if k % 2 == 0 => [DEPTHS[(k - 1) / 2], 0.62, 0.62],
            k => [DEPTHS[(k - 1) / 2], 1.0, 0.0],
        };
        self.set.ask(to);
        if self.set.rests_at(to) && to[1] == 0.0 {
            (self.volts, self.amps) = Default::default();
            return;
        }
        // Often enough that a wave going down it doesn't outrun how it is worked out.
        let steps = (80000.0 / rate).ceil().max(1.0);
        let a = 1.0 / (rate * steps * SECTION);
        for (i, x) in sound.iter_mut().enumerate() {
            self.set.step();
            let [reach, line, own] = self.set.at();
            for step in 0..steps as usize {
                let x = self.last + (*x - self.last) * (step + 1) as f64 / steps;
                for k in 0..SECTIONS {
                    self.amps[k] += a * (self.volts[k] - self.volts[k + 1]);
                }
                // Driven and ended by as much as the line itself resists, so nothing comes back off its ends.
                self.volts[0] = (self.volts[0] + 2.0 * a * (2.0 * x - self.amps[0])) / (1.0 + 2.0 * a);
                for k in 1..SECTIONS {
                    self.volts[k] += a * (self.amps[k - 1] - self.amps[k]);
                }
                self.volts[SECTIONS] = (self.volts[SECTIONS] + 2.0 * a * self.amps[SECTIONS - 1]) / (1.0 + 2.0 * a);
            }
            self.last = *x;
            // Along the places and back in a turn, each fading into the next as the pickup goes over.
            let round = ((turned + by * i as f64) * SCAN).fract() * (2 * (TAPS - 1)) as f64;
            let (at, part) = (round as usize, round.fract());
            let tap = |k: usize| {
                let k = if k < TAPS { k } else { 2 * (TAPS - 1) - k.min(2 * (TAPS - 1)) };
                // Closer together near its ends, as the scanner turning evenly would sweep them.
                let along = PLACES[k] * reach * SECTIONS as f64;
                let (section, part) = ((along as usize).min(SECTIONS - 1), along);
                let part = part - section as f64;
                self.volts[section] + (self.volts[section + 1] - self.volts[section]) * part
            };
            let heard = tap(at) + (tap(at + 1) - tap(at)) * part;
            *x = *x * own + heard * line;
        }
    }
}

/// How far along the part of the line it goes along each place is: (1 - cos) / 2 over half a turn.
const PLACES: [f64; TAPS] = [0.0, 0.038_060, 0.146_447, 0.308_658, 0.5, 0.691_342, 0.853_553, 0.961_940, 1.0];

pub struct Organ {
    keys: Keys,
    pressed: Vec<Key>,
    routes: Vec<Route>,
    generator: Generator,
    /// What the drawbars hear, and the percussion.
    drawbars: Rail,
    struck: Rail,
    /// The drawbars as they were at the last block's end; none before the first.
    bars: Option<[f64; BARS]>,
    /// How loud the percussion still is of what it was struck at.
    percussion: f64,
    /// How many semitones every note is bent.
    bend: f64,
    /// How much of the wiring's whine is heard.
    whine: Eased<1>,
    scanner: Scanner,
    /// The lows, which the pedal takes less of, and what is below the Tone.
    lows: Pole,
    tone: Pole,
    amplifier: Shaper,
    cabinet: Cabinet,
    /// The sound past the cabinet, and how much of the cabinet is heard.
    direct: Held<{ rotary::LATENCY }>,
    speaker: Eased<1>,
    glides: Glides,
    /// Whether a key was heard at the last block's end, and how long nothing has been since, in seconds.
    sounding: bool,
    resting: f64,
    last: Option<Probe>,
}

/// How late it sounds: its amplifier and its rotary speaker.
pub const LATENCY: usize = shaping::LATENCY + rotary::LATENCY;

impl Organ {
    pub fn new(rate: f64) -> Self {
        Self {
            keys: Keys::default(),
            pressed: vec![Key::default(); SLOTS],
            routes: Vec::with_capacity(ROUTES),
            generator: Generator::new(),
            drawbars: Rail::new(),
            struck: Rail::new(),
            bars: None,
            percussion: 0.0,
            bend: 0.0,
            whine: Eased::new(0.002, rate),
            scanner: Scanner::new(rate),
            lows: Pole::default(),
            tone: Pole::default(),
            amplifier: Shaper::new(1),
            cabinet: Cabinet::new(rate),
            direct: Held::default(),
            speaker: Eased::new(0.005, rate),
            glides: Glides::new(),
            sounding: false,
            resting: f64::INFINITY,
            last: None,
        }
    }

    /// Puts the block's keys on the rails: each contact's wheel, as far as its drawbar is out. Keys bent
    /// away from the wheels go straight into `out`, on wheels of their own.
    fn play(&mut self, ctx: &Context, params: &[f32], turned: f64, speed: f64, out: &mut [[f64; SLICE]; 2]) {
        let (n, rate) = (ctx.len, ctx.sample_rate as f64);
        let striking = o::STRUCK[(param(params, o::PERCUSSION, 0.0).round() as usize).min(2)];
        let level = param(params, o::PERCUSSION_LEVEL, 0.0).round() as usize;
        let drawn_by = |bar: usize, out: f64| match striking {
            Some(_) if bar == o::TAKEN => 0.0,
            Some(_) => drawn(out) * DRAWN[level.min(1)],
            None => drawn(out),
        };
        let to: [f64; BARS] = std::array::from_fn(|bar| drawn_by(bar, param(params, o::BAR + bar, 0.0)));
        let from = self.bars.replace(to).unwrap_or(to);
        let routes = Routes::new(&self.routes);
        let everywhere = self.keys.everywhere();
        let near = 1.0 - (-(n as f64) / (0.005 * rate)).exp();
        self.drawbars.clear();
        self.struck.clear();
        for key in self.pressed.iter_mut().filter(|key| key.note.active) {
            if key.bars.is_none() {
                (key.note.expressed, key.bend) = (std::array::from_fn(|k| key.note.expression[k] + everywhere[k]), key.note.expression[0]);
            }
            key.note.follow(&everywhere, near);
            // It is let go where its note ends, or its voice was asked for.
            if key.up.is_none() {
                let left = (key.note.end - ctx.beat) / ctx.beats_per_sample.max(1e-12) / rate;
                if key.note.releasing || key.note.stolen {
                    key.up = Some(0.0);
                } else if key.note.end.is_finite() && left < n as f64 / rate {
                    key.up = Some(-left.max(0.0));
                    key.note.releasing = true;
                }
            }
            let shift = routes.note(key.note.expressed[1], key.note.expressed[2] * 2.0, key.note.expressed[0]);
            let own_to = if shift.moved() { std::array::from_fn(|bar| drawn_by(bar, shift.value(o::BAR + bar, param(params, o::BAR + bar, 0.0)))) } else { to };
            let own_from = match key.bars.replace(own_to) {
                Some(bars) => bars,
                None if shift.moved() => own_to,
                None => from,
            };
            let bent = key.bend + (key.note.expression[0] - key.bend) * near;
            let own = key.ahead != 0.0 || bent.abs() > 1e-4;
            // Its own wheels turn faster or slower than the rest.
            let faster = 2f64.powf((key.bend + bent) / 24.0);
            let gone: [f64; SLICE] = std::array::from_fn(|i| key.gone + (i + 1) as f64 / rate);
            let up = key.up.unwrap_or(f64::NEG_INFINITY);
            let settled = key.gone >= key.settles && key.up.is_none();
            for bar in 0..BARS {
                let struck = striking == Some(bar);
                let (from, to) = (own_from[bar] * key.loud, own_to[bar] * key.loud);
                if from == 0.0 && to == 0.0 && !struck {
                    continue;
                }
                let at = wheel(key.note.root, bar);
                if settled && !own {
                    self.drawbars.from[at] += from;
                    self.drawbars.to[at] += to;
                    if struck {
                        self.struck.from[at] += key.loud;
                        self.struck.to[at] += key.loud;
                    }
                    continue;
                }
                let contact = key.contacts[bar];
                let closed: [f64; SLICE] = std::array::from_fn(|i| if i >= n { 0.0 } else if settled { 1.0 } else { contact.closed(gone[i], up + (i + 1) as f64 / rate, key.edge) });
                let given = |i: usize| (from + (to - from) * (i + 1) as f64 / n as f64) * closed[i];
                if own {
                    let mut wave = [0.0; SLICE];
                    let its = &self.generator.wheels[at];
                    its.sing(its.hz * (turned + key.ahead), its.hz * speed * faster / rate, &mut wave[..n]);
                    for i in 0..n {
                        out[0][i] += wave[i] * given(i);
                        if struck {
                            out[1][i] += wave[i] * closed[i] * key.loud;
                        }
                    }
                    continue;
                }
                for (i, x) in self.drawbars.moving(at)[..n].iter_mut().enumerate() {
                    *x += given(i);
                }
                if struck {
                    for (x, closed) in self.struck.moving(at).iter_mut().zip(closed) {
                        *x += closed * key.loud;
                    }
                }
            }
            key.gone += n as f64 / rate;
            key.bend = bent;
            if own {
                key.ahead += (faster - 1.0) * speed * n as f64 / rate;
            }
            if let Some(up) = &mut key.up {
                *up += n as f64 / rate;
                key.note.active = *up < key.contacts.iter().map(|c| c.opens).fold(0.0, f64::max) + key.edge;
            }
        }
    }
}

impl Instrument for Organ {
    fn note_on(&mut self, note: NoteOn, params: &[f32]) {
        if note.is_off() {
            self.keys.release(&mut self.pressed, note, poly::POLY, false);
            return;
        }
        // The percussion is struck again only once every key has been up.
        let down = self.pressed.iter().map(|key| &key.note).any(|held| held.active && !held.releasing && !held.stolen && held.end > note.beat + 1e-6);
        if !down {
            self.percussion = 1.0;
        }
        let (Took::Free(slot) | Took::Again(slot) | Took::Slid(slot)) = self.keys.start(&mut self.pressed, KEYS, poly::POLY, false, note.pitch, note.pitch, note, false);
        let key = &mut self.pressed[slot];
        *key = Key { note: key.note, ..Key::default() };
        key.press(&note, param(params, o::CLICK, 40.0) / 100.0, param(params, o::VELOCITY, 0.0) / 100.0);
    }

    fn express(&mut self, routes: &[Route]) {
        self.routes.clear();
        self.routes.extend(routes.iter().take(ROUTES));
    }

    fn expression(&mut self, e: Expression) {
        self.keys.express(&mut self.pressed, e);
    }

    fn release_all(&mut self) {
        self.keys.release_all(&mut self.pressed);
    }

    fn release_timed(&mut self) {
        self.keys.release_timed(&mut self.pressed);
    }

    fn kill_all(&mut self) {
        self.keys.kill_all(&mut self.pressed);
    }

    fn rests(&self, _ctx: &Context, _params: &[f32]) -> Option<super::rest::After> {
        (!self.pressed.iter().any(|key| key.note.active) && self.cabinet.steady()).then(|| super::rest::After::fed(REST + 0.5))
    }

    fn render(&mut self, ctx: &Context, params: &[f32], _samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>], out: &mut Block) {
        let (n, rate) = (ctx.len, ctx.sample_rate as f64);
        let glide = self.glides.begin(params, n);
        let cabinet = params.get(o::ROTARY..).unwrap_or(&[]);
        let playing = self.pressed.iter().any(|key| key.note.active);
        if !playing {
            self.percussion = 0.0;
            if self.resting > REST {
                self.cabinet.turn(ctx, cabinet, false);
                self.last = Some(Probe { gain: 1.0, turns: self.cabinet.turns(), ..Default::default() });
                self.sounding = false;
                self.bars = None;
                return;
            }
        }
        self.resting = if playing { 0.0 } else { self.resting + n as f64 / rate };

        // The rails: the drawbars' and the percussion's.
        let mut rails = [[0.0; SLICE]; 2];
        let bend = self.bend + (self.keys.everywhere()[0] - self.bend) * if self.sounding { 1.0 - (-(n as f64) / (0.005 * rate)).exp() } else { 1.0 };
        let speed = 2f64.powf(((self.bend + bend) * 0.5 + param(params, o::TUNE, 0.0) / 100.0) / 12.0);
        self.bend = bend;
        let leakage = param(params, o::LEAKAGE, 0.0) / 100.0;
        let by = speed / rate;
        let whine = [if playing { leakage * WHINE } else { 0.0 }];
        self.whine.ask(whine);
        let whines = !self.whine.rests_at([0.0]);
        let turned = if playing || whines { self.generator.turn(ctx, speed, self.sounding) } else { self.generator.clock.tick(ctx).0 * speed };
        if playing {
            self.play(ctx, params, turned, speed, &mut rails);
            self.drawbars.hear(&self.generator.waves, leakage, &mut rails[0][..n]);
            if self.percussion > 1e-5 {
                self.struck.hear(&self.generator.waves, leakage, &mut rails[1][..n]);
            }
        }
        if whines {
            let mut all = [0.0; SLICE];
            for wave in self.generator.waves.iter() {
                for (all, x) in all[..n].iter_mut().zip(wave) {
                    *all += x;
                }
            }
            for (x, all) in rails[0][..n].iter_mut().zip(all) {
                self.whine.step();
                *x += all * self.whine.at()[0];
            }
        }
        self.sounding = playing || whines;

        let [mut sound, struck] = rails;
        self.scanner.run(&mut sound[..n], turned, by, param(params, o::VIBRATO, 0.0).round() as usize, rate);
        let level = STRIKES[(param(params, o::PERCUSSION_LEVEL, 0.0).round() as usize).min(1)];
        let fall = 0.001f64.powf(1.0 / (FALLS[(param(params, o::PERCUSSION_DECAY, 0.0).round() as usize).min(1)] * rate));

        // The preamplifier: the percussion joins, the pedal takes more of the middle than of the lows, and
        // the Tone rounds the top.
        let below = Pole::part(150.0, rate);
        let mut tone = 0.0;
        for i in 0..n {
            let x = sound[i] + struck[i] * self.percussion * level;
            self.percussion *= fall;
            let pedal = glide.at(o::SWELL, i, 100.0) / 100.0;
            let swell = 0.02 + 0.98 * pedal * pedal;
            let x = x * swell + self.lows.run(x, below) * (swell.sqrt() - swell) * 0.4;
            if i % 16 == 0 {
                tone = Pole::part(glide.at(o::TONE, i, 12000.0), rate);
            }
            sound[i] = self.tone.run(x, tone);
        }
        let amplifiers: [(Shape, f64); SLICE] = if glide.moved([o::DRIVE]) { std::array::from_fn(|i| amplifier(glide.at(o::DRIVE, i, 10.0))) } else { [amplifier(param(params, o::DRIVE, 10.0)); SLICE] };
        let mut sound = [sound];
        self.amplifier.run(&amplifiers.map(|(shape, _)| shape), &mut sound, n, rate, ctx.oversample);
        for (i, (x, (_, level))) in sound[0][..n].iter_mut().zip(amplifiers).enumerate() {
            *x *= level * db_to_gain(glide.at(o::VOLUME, i, 0.0));
        }

        self.speaker.ask([if param(params, o::SPEAKER, 1.0) >= 0.5 { 1.0 } else { 0.0 }]);
        let mut heard = [[0.0; SLICE]; 2];
        if self.speaker.rests_at([0.0]) {
            self.cabinet.turn(ctx, cabinet, false);
        } else {
            self.cabinet.run(ctx, cabinet, &sound[0], &mut heard);
        }
        for i in 0..n {
            let [direct, _] = self.direct.pass([sound[0][i], 0.0]);
            self.speaker.step();
            let [speaker] = self.speaker.at();
            out.l[i] += soft_clip((direct + (heard[0][i] - direct) * speaker) as f32);
            out.r[i] += soft_clip((direct + (heard[1][i] - direct) * speaker) as f32);
        }
        self.last = Some(Probe { output: peak(out, n), gain: 1.0, turns: self.cabinet.turns(), ..Default::default() });
    }

    fn probe(&self) -> Option<Probe> {
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::ExpressionKind;
    use crate::audio::measure::{context, db, level, rms, values};
    use crate::model::rotary as r;

    const RATE: f32 = 48000.0;
    /// The wheels alone: nothing after them, and nothing with them.
    const BARE: [(usize, f32); 6] = [(o::PERCUSSION, 0.0), (o::VIBRATO, 0.0), (o::SPEAKER, 0.0), (o::DRIVE, 0.0), (o::LEAKAGE, 0.0), (o::TONE, 20000.0)];

    /// A note played from a time to another, in seconds, and its velocity.
    type Played = (f64, f64, u8, f32);

    fn bars(out: [u8; BARS]) -> Vec<(usize, f32)> {
        out.iter().enumerate().map(|(bar, out)| (o::BAR + bar, *out as f32)).collect()
    }

    /// The bare wheels with the drawbars `out`, and `more` besides.
    fn bare(out: [u8; BARS], more: &[(usize, f32)]) -> Vec<f32> {
        values("Organ", &[&BARE[..], &bars(out), more].concat())
    }

    /// The left side of `notes` from `from` seconds into the song for `seconds`, in blocks of `len`.
    fn play_from(rate: f32, params: &[f32], notes: &[Played], from: f64, seconds: f64, len: usize) -> Vec<f32> {
        let mut organ = Organ::new(rate as f64);
        let mut out = Vec::new();
        let (mut at, end) = ((from * rate as f64) as usize, ((from + seconds) * rate as f64) as usize);
        while at < end {
            // Up to the next note, as the renderer goes.
            let mut n = len - at % len;
            for (start, stop, pitch, velocity) in notes {
                let first = (start * rate as f64).round() as usize;
                if first == at {
                    organ.note_on(NoteOn { pitch: *pitch, velocity: *velocity, beat: start * 2.0, end: stop * 2.0, channel: 0 }, params);
                } else if first > at {
                    n = n.min(first - at);
                }
            }
            let mut block = Block::default();
            organ.render(&context(rate, at, n), params, &[], &mut block);
            out.extend_from_slice(&block.l[..n]);
            at += n;
        }
        out
    }

    fn play(params: &[f32], notes: &[Played], seconds: f64) -> Vec<f32> {
        play_from(RATE, params, notes, 0.0, seconds, SLICE)
    }

    fn at(seconds: f64) -> usize {
        (seconds * RATE as f64) as usize
    }

    fn gain(x: f64) -> f64 {
        2.0 * db(x)
    }

    /// The gears come within about a cent of the scale, and the last seven wheels, a pure fifth over
    /// gears of the others, within three.
    #[test]
    fn the_wheels_sing_what_the_gears_make_them() {
        for wheel in 0..WHEELS {
            let ideal = 440.0 * 2f64.powf((wheel as f64 + 24.0 - 69.0) / 12.0);
            let cents = 1200.0 * (frequency(wheel) / ideal).log2();
            assert!(cents.abs() < if wheel < 84 { 1.3 } else { 3.0 }, "wheel {} is {cents:.2} cents off", wheel + 1);
        }
        assert!((frequency(0) - 32.692).abs() < 0.001 && (frequency(45) - 440.0).abs() < 1e-9 && (frequency(90) - 5924.57).abs() < 0.1, "{} {} {}", frequency(0), frequency(45), frequency(90));
    }

    /// Where a drawbar has no wheel it takes the same note's an octave nearer.
    #[test]
    fn drawbars_fold_back_where_the_wheels_end() {
        assert_eq!(wheel(60, 2), 60 - 24, "middle C at 8'");
        assert_eq!(wheel(36, 0), wheel(36, 2), "the lowest octave's 16' is its 8'");
        assert_eq!(wheel(48, 0), wheel(36, 2));
        assert_eq!(wheel(96, 8), wheel(84, 8), "the highest octave's 1' is the one's below it");
        for pitch in 0..128u8 {
            for bar in 0..BARS {
                let own = pitch as i32 + o::ABOVE[bar];
                let has = wheel(pitch, bar) as i32 + 24;
                assert_eq!((has - own).rem_euclid(12), 0, "key {pitch}, drawbar {bar}");
            }
        }
    }

    /// Each drawbar sounds its harmonic alone, 3 dB less for each step it goes in.
    #[test]
    fn each_drawbar_is_one_harmonic_in_steps_of_3_db() {
        for bar in 0..BARS {
            let mut out = [0; BARS];
            let heard = [8, 7, 4, 1].map(|to| {
                out[bar] = to;
                let x = play(&bare(out, &[]), &[(0.0, 9.0, 60, 0.8)], 1.0);
                let hz = frequency(wheel(60, bar));
                assert!(rms(&x[at(0.5)..]) * 2f64.sqrt() < level(&x[at(0.5)..], hz, RATE) * 1.01, "drawbar {bar} at {to} sounds more than {hz:.0} Hz");
                level(&x[at(0.5)..], hz, RATE)
            });
            for (at, steps) in heard.iter().zip([0.0, 1.0, 4.0, 7.0]) {
                assert!((gain(at / heard[0]) + 3.0 * steps).abs() < 0.3, "drawbar {bar}, {steps} steps in: {:.1} dB", gain(at / heard[0]));
            }
        }
    }

    /// No key stands out: over the manual each is as loud as the next, within what an ear takes for even.
    #[test]
    fn the_keys_are_evenly_loud() {
        for out in [[8, 8, 8, 0, 0, 0, 0, 0, 0], [8; BARS], [0, 0, 8, 8, 0, 0, 0, 0, 0]] {
            let params = bare(out, &[]);
            let loud: Vec<f64> = (36..=96).step_by(5).map(|key| {
                let mut meter = crate::audio::meter::Loudness::new(RATE);
                play(&params, &[(0.0, 9.0, key, 0.8)], 1.0).iter().for_each(|x| meter.feed([*x; 2]));
                meter.integrated().unwrap()
            }).collect();
            let (low, high) = loud.iter().fold((f64::MAX, f64::MIN), |(low, high), v| (low.min(*v), high.max(*v)));
            assert!(high - low < 4.0, "{out:?}: from {low:.1} to {high:.1} LUFS over the keys");
        }
    }

    /// The percussion is struck by a note on its own, not by one played over another held, and by the
    /// next once every key has been up. It falls away as it is set to, and has the 1' drawbar's contacts.
    #[test]
    fn the_percussion_is_struck_once_for_all_the_keys_held() {
        let struck = |notes: &[Played], decay: f32, from: f64| {
            let x = play(&bare([0; BARS], &[(o::PERCUSSION, 2.0), (o::PERCUSSION_DECAY, decay)]), notes, 3.0);
            rms(&x[at(from)..at(from + 0.05)])
        };
        let first = struck(&[(0.0, 2.9, 60, 0.8)], 0.0, 0.02);
        assert!(first > 0.018, "struck, it is {first}");
        let over = struck(&[(0.0, 2.9, 60, 0.8), (1.5, 2.9, 64, 0.8)], 0.0, 1.52);
        assert!(gain(over / first) < -40.0, "played over another it is {:.1} dB down", gain(over / first));
        let again = struck(&[(0.0, 1.4, 60, 0.8), (1.5, 2.9, 64, 0.8)], 0.0, 1.52);
        assert!(gain(again / first).abs() < 2.0, "played after it, {:.1} dB", gain(again / first));
        let next = struck(&[(0.0, 1.5, 60, 0.8), (1.5, 2.9, 64, 0.8)], 0.0, 1.52);
        assert!(gain(next / first).abs() < 2.0, "played as it ends, {:.1} dB", gain(next / first));
        for (decay, fall) in [(0.0, 30.0), (1.0, 7.5)] {
            let fell = gain(struck(&[(0.0, 2.9, 60, 0.8)], decay, 0.1) / struck(&[(0.0, 2.9, 60, 0.8)], decay, 0.6));
            assert!((fell - fall).abs() < 1.5, "in half a second it falls {fell:.1} dB");
        }
        let taken = play(&bare([0, 0, 0, 0, 0, 0, 0, 0, 8], &[(o::PERCUSSION, 1.0)]), &[(0.0, 2.9, 60, 0.8)], 1.0);
        let one = level(&taken[at(0.5)..], frequency(wheel(60, 8)), RATE);
        assert!(one < 1e-5, "the 1' is {one} with the percussion on");
    }

    /// The more Click, the more a key's contacts cut into their waves: heard far above what they sing.
    #[test]
    fn keys_click_as_they_are_set_to() {
        let click = |click: f32| {
            let x = play(&bare([8, 8, 8, 0, 0, 0, 0, 0, 0], &[(o::CLICK, click)]), &[(0.1, 9.0, 60, 0.8)], 0.5);
            let mut high = super::super::dsp::Biquad::default();
            high.highpass(3000.0, RATE as f64);
            let once: Vec<f64> = x.iter().map(|x| high.run(*x as f64, 0)).collect();
            let high: Vec<f32> = once.iter().map(|x| high.run(*x, 1) as f32).collect();
            gain(rms(&high[at(0.1)..at(0.13)]) / rms(&x[at(0.3)..]))
        };
        let [none, some, most] = [0.0, 40.0, 100.0].map(click);
        assert!(none < -55.0 && some > none + 12.0 && most > some + 3.0 && most < -8.0, "clicks of {none:.1}, {some:.1} and {most:.1} dB");
    }

    /// Scanned, a note's pitch goes up and down nearly seven times a second, further the deeper it is
    /// set; Chorus adds the note itself.
    #[test]
    fn the_scanner_bends_the_pitch_by_its_depth() {
        let hz = frequency(wheel(72, 2));
        // How far from its own pitch it gets, in cents, over an eighth of its cycle at a time.
        let bend = |setting: f32| {
            let x = play(&bare([0, 0, 8, 0, 0, 0, 0, 0, 0], &[(o::VIBRATO, setting)]), &[(0.0, 9.0, 72, 0.8)], 2.0);
            let n = at(0.018);
            let phase = |from: usize| {
                let (mut re, mut im) = (0.0, 0.0);
                for i in 0..n {
                    let w = 0.5 - 0.5 * (TAU * i as f64 / n as f64).cos();
                    let (sin, cos) = (TAU * hz * (from + i) as f64 / RATE as f64).sin_cos();
                    (re, im) = (re + x[from + i] as f64 * w * cos, im - x[from + i] as f64 * w * sin);
                }
                im.atan2(re) / TAU
            };
            let step = at(0.004);
            (at(0.5)..at(1.9)).step_by(step).map(|i| ((phase(i + step) - phase(i) + 0.5).rem_euclid(1.0) - 0.5) * RATE as f64 / step as f64).map(|off| 1200.0 * (1.0 + off / hz).log2()).fold(0.0, |m: f64, c| m.max(c.abs()))
        };
        let [off, one, two, three] = [0.0, 1.0, 3.0, 5.0].map(bend);
        assert!(off < 0.5, "off, it bends {off:.1} cents");
        assert!(one > 5.0 && two > one * 1.2 && three > two * 1.5 && (20.0..45.0).contains(&three), "V1, V2 and V3 bend {one:.1}, {two:.1} and {three:.1} cents");
        let swells = |setting: f32| {
            let x = play(&bare([0, 0, 0, 0, 0, 8, 0, 0, 0], &[(o::VIBRATO, setting)]), &[(0.0, 9.0, 72, 0.8)], 3.0);
            let power: Vec<f32> = x[at(0.5)..].iter().map(|v| v * v).collect();
            level(&power, SCAN, RATE) / rms(&x[at(0.5)..]).powi(2)
        };
        assert!(swells(6.0) > 3.0 * swells(5.0).max(0.05), "the chorus swells {:.2}, the vibrato {:.2}", swells(6.0), swells(5.0));
    }

    /// Where the wheels are comes from the song: played from the middle, a part is what it was played
    /// from the start, and in other blocks.
    #[test]
    fn it_sounds_the_same_each_time() {
        let params = values("Organ", &[]);
        let notes = [(0.0, 1.0, 48, 0.8), (0.2, 1.0, 64, 0.5), (3.0, 4.0, 60, 0.8), (3.01, 4.0, 67, 0.9), (3.5, 3.9, 72, 0.4)];
        let whole = play_from(RATE, &params, &notes, 0.0, 4.5, SLICE);
        let middle = play_from(RATE, &params, &notes[2..], 2.0, 2.5, SLICE);
        let off: Vec<f32> = whole[at(3.0)..].iter().zip(&middle[at(1.0)..]).map(|(a, b)| a - b).collect();
        let heard = rms(&middle[at(1.0)..]);
        assert!(gain(rms(&off) / heard) < -60.0, "from the middle it is {:.1} dB off", gain(rms(&off) / heard));
        let blocks = play_from(RATE, &params, &notes, 0.0, 4.5, 40);
        let off: Vec<f32> = whole.iter().zip(&blocks).map(|(a, b)| a - b).collect();
        assert!(gain(rms(&off) / rms(&whole)) < -50.0, "in other blocks it is {:.1} dB off", gain(rms(&off) / rms(&whole)));
    }

    /// At any rate it is the same organ: as loud, each harmonic of it.
    #[test]
    fn it_is_the_same_at_any_rate() {
        let params = values("Organ", &[&bars([8, 6, 8, 5, 0, 4, 0, 0, 6])[..], &[(o::PERCUSSION, 0.0), (o::ROTARY + r::SPEED, 0.0)]].concat());
        let heard = |rate: f32| {
            let x = play_from(rate, &params, &[(0.0, 9.0, 60, 0.8)], 0.0, 1.5, SLICE);
            [0, 2, 3, 5, 8].map(|bar| level(&x[(rate * 0.5) as usize..], frequency(wheel(60, bar)), rate))
        };
        let own = heard(48000.0);
        for rate in [44100.0, 96000.0] {
            for (a, b) in heard(rate).iter().zip(own) {
                assert!(gain(a / b).abs() < 0.8, "at {rate} a harmonic is {:.1} dB off", gain(a / b));
            }
        }
        // A headset's, slower than its filters and its horn go up.
        for rate in [16000.0, 24000.0] {
            for (a, b) in heard(rate).iter().zip(own) {
                assert!(gain(a / b).abs() < 3.0, "at {rate} a harmonic is {:.1} dB off", gain(a / b));
            }
        }
    }

    /// Leakage lets the wheel on the same axle and those beside it through, quietly, and none comes
    /// without a key down.
    #[test]
    fn leakage_lets_other_wheels_through() {
        let beside = |leakage: f32| {
            let x = play(&bare([0, 0, 8, 0, 0, 0, 0, 0, 0], &[(o::LEAKAGE, leakage)]), &[(0.0, 1.5, 60, 0.8)], 3.0);
            let own = level(&x[at(0.5)..at(1.5)], frequency(36), RATE);
            assert!(x[at(2.8)..].iter().all(|x| x.abs() < 1e-6), "it goes on without a key");
            [84, 35, 37].map(|w| gain(level(&x[at(0.5)..at(1.5)], frequency(w), RATE) / own))
        };
        assert!(beside(0.0).iter().all(|leak| *leak < -75.0), "without any: {:?}", beside(0.0));
        let [axle, below, above] = beside(100.0);
        assert!((-34.0..-20.0).contains(&axle) && (-40.0..-30.0).contains(&below) && (-40.0..-30.0).contains(&above), "with all of it: {axle:.1}, {below:.1} and {above:.1} dB");
    }

    /// Both hands with every drawbar out, driven or not, are hardly over full scale before its last
    /// guard, which they are 6 dB under here, and let go it is over at once, with nothing left.
    #[test]
    fn full_chords_stay_under_full_scale_and_end() {
        let keys = [36, 43, 48, 55, 60, 64, 67, 72, 76, 79];
        for edits in [&[][..], &[(o::ROTARY + r::SPEED, 2.0)], &[(o::DRIVE, 36.0)], &[(o::DRIVE, 0.0), (o::VIBRATO, 0.0)], &[(o::SPEAKER, 0.0)]] {
            let params = values("Organ", &[&bars([8; BARS])[..], edits, &[(o::VOLUME, -6.0)]].concat());
            let x = play(&params, &keys.map(|key| (0.0, 1.5, key, 1.0)), 3.0);
            let peak = 2.0 * x.iter().fold(0f32, |m, x| m.max(x.abs()));
            assert!(peak < 1.8, "{edits:?} peaks at {peak:.2}");
            assert!(rms(&x[at(1.6)..at(1.7)]) < 1e-3 && x[at(2.5)..].iter().all(|x| x.abs() < 1e-6), "{edits:?} goes on after its keys");
        }
    }

    /// A note on a channel of its own bends by itself, and its expression moves its drawbars alone.
    #[test]
    fn a_note_bends_on_its_own() {
        let params = bare([0, 0, 8, 0, 0, 0, 0, 0, 0], &[]);
        let device = crate::model::Device::create("Organ", crate::model::Uid(1)).unwrap();
        let route = Route { param: o::BAR + 5, source: crate::model::ModSource::Pressure, amount: 1.0, scale: device.params[o::BAR + 5].scale() };
        let mut organ = Organ::new(RATE as f64);
        let mut out = Vec::new();
        for (channel, pitch) in [(1, 60), (2, 67)] {
            organ.note_on(NoteOn { pitch, velocity: 0.8, beat: 0.0, end: f64::INFINITY, channel }, &params);
        }
        for k in 0..RATE as usize / SLICE {
            organ.express(&[route]);
            if k == 100 {
                organ.expression(Expression { channel: 2, kind: ExpressionKind::Pitch, value: 2.0 });
                organ.expression(Expression { channel: 2, kind: ExpressionKind::Pressure, value: 1.0 });
            }
            let mut block = Block::default();
            organ.render(&context(RATE, k * SLICE, SLICE), &params, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        let x = &out[at(0.5)..];
        let one = level(x, frequency(wheel(60, 2)), RATE);
        let [stayed, bent, drawn, other] = [frequency(wheel(67, 2)), frequency(wheel(67, 2)) * 2f64.powf(2.0 / 12.0), frequency(wheel(67, 5)) * 2f64.powf(2.0 / 12.0), frequency(wheel(60, 5))].map(|hz| gain(level(x, hz, RATE) / one));
        assert!(stayed < -40.0 && bent > -2.0, "the note bent is {bent:.1} dB, where it was {stayed:.1}");
        assert!(drawn > -4.0 && other < -60.0, "its 2' is {drawn:.1} dB, the other note's {other:.1}");
    }
}
