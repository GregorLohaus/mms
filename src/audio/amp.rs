//! The Amp: an amplifier for a guitar or a bass played in directly, its loudspeakers and a microphone in
//! front of them (`cabinet`), or an impulse response of the user's own (`convolve`).
//!
//! The sound goes through a gate, then up to the shaping's rate once, through the tubes of the preamp
//! one after another (`tube`) with the tone stack where that amplifier has it (`tone_stack`), and
//! through the power amp, and down again: so it is as late whatever is switched off, and by no more than
//! what else bends a sound is. The cabinet adds nothing to that.
//!
//! Each of the amplifiers is what is in its `Circuit`: how many tubes, how each is set, what is lost
//! between them, its tone stack's parts, how much its power amp feeds back and how far it gives. A
//! louder one isn't heard as a better one: `Circuit::level` works out how loud a tone as loud as a guitar
//! rings comes out as the Gain and the Master have it and takes that off at once, and what is measured
//! (`makeup`) trims it over the next seconds.

use std::sync::Arc;

use rustfft::num_complex::Complex64;

use super::cabinet::{Cabinet, Chosen};
use super::convolve::{Found, Prompt, PromptConvolver};
use super::dsp::{Block, Context, Effect, Glide, Glides, Ramp, SLICE, STRETCH, db_to_gain, param, peak};
use super::filter::Pole;
use super::gate::Gate;
use super::makeup::AutoMakeup;
use super::oversample::{self, Decimator, Held, Interpolator};
use super::shaping::TRIODE;
use super::tone_stack::{Charges, Parts, ToneStack};
use super::tube::{Load, PowerAmp, PushPull, Set, Triode, Tuned, Valve, Wired};
use crate::audio_data::AudioBuffer;
use crate::model::amp as a;

/// How late it is, in samples: going up to the tubes' rate and down again.
pub const LATENCY: usize = 2 * oversample::DELAY;

/// How hard its probe says the tubes are driven (`Probe::key`): a sound that gets as far as where they
/// bend it is this far under 0 dB.
pub const DRIVEN_DB: f32 = 24.0;
/// How loud the tone is that the level is worked out by: as a guitar rings, some 6 dB under how it is
/// struck, as that is most of what is heard of it.
const RINGS: f64 = 0.12;
/// How long going from one amplifier or cabinet to another takes to get to silence and back, in seconds,
/// and how long the next has to settle in between.
const SWITCH: f64 = 0.006;
const SETTLES: f64 = 0.012;
/// Under what the preamp and the power amp give no lows, in Hz, and over what a power amp's transformer
/// gives no highs.
const LOWEST: f64 = 14.0;
const TRANSFORMER: f64 = 16000.0;
/// How long both sides have to be alike before they are played as one again, in seconds: long past what
/// any part of an amplifier remembers.
const ALIKE: f64 = 5.0;

/// The most tubes a preamp has.
const TUBES: usize = 5;

/// An amplifier.
struct Circuit {
    tubes: &'static [Triode],
    /// Before which of them the Gain is, and how much louder it makes the sound at 0 and at 10, in dB.
    gain_at: usize,
    gain: [f64; 2],
    /// Over what the Bright's capacitor lets the highs round the Gain, in Hz.
    bright: f64,
    /// Before which of them the tone stack is; after them all where that is how many there are.
    stack_at: usize,
    stack: Parts,
    power: PushPull,
    /// How much louder the sound is into the power amp with the Master at 0 and at 10, in dB.
    master: [f64; 2],
}

/// What is alike in most of them: a triode with its cathode held for all but the lows.
const TUBE: Triode = Triode { low: 20.0, gain: 1.0, rest: 0.05, cathode: 0.3, cathode_hz: 60.0, charge: Some(0.004), high: 12000.0 };
const TWELVE: Load = Load { resonance: 95.0, q: 1.4, peak: 0.9, coil_hz: 2600.0, coil: 1.1 };

/// Those of `model::amp::AMPS`.
static CIRCUITS: [Circuit; 6] = [
    // Clean: two tubes with the stack between them, a stiff power amp with a lot fed back.
    Circuit {
        tubes: &[Triode { gain: 0.8, charge: None, ..TUBE }, Triode { gain: 1.0, low: 12.0, rest: 0.1, ..TUBE }],
        gain_at: 1,
        gain: [-10.0, 22.0],
        bright: 1600.0,
        stack_at: 1,
        stack: Parts { treble: 250e3, bass: 250e3, middle: 10e3, slope: 100e3, treble_cap: 120e-12, bass_cap: 100e-9, middle_cap: 47e-9 },
        power: PushPull { feedback: 1.8, apart: 0.45, blocks: 0.2, lean: 0.03, depth_hz: 160.0, presence_hz: 2800.0, gives: 0.015, recovers: 0.12, load: TWELVE },
        master: [-14.0, 18.0],
    },
    // Edge: little fed back and a supply that gives, so it is the power amp that breaks up, and early.
    Circuit {
        tubes: &[Triode { gain: 1.3, charge: None, low: 25.0, ..TUBE }, Triode { gain: 1.0, low: 40.0, rest: 0.18, cathode: 0.5, cathode_hz: 110.0, ..TUBE }],
        gain_at: 1,
        gain: [-8.0, 28.0],
        bright: 1200.0,
        stack_at: 2,
        stack: Parts { treble: 250e3, bass: 1e6, middle: 25e3, slope: 56e3, treble_cap: 250e-12, bass_cap: 20e-9, middle_cap: 20e-9 },
        power: PushPull { feedback: 0.25, apart: 0.25, blocks: 0.35, lean: 0.08, depth_hz: 160.0, presence_hz: 2400.0, gives: 0.012, recovers: 0.16, load: TWELVE },
        master: [-12.0, 20.0],
    },
    // Crunch: three tubes, the first with its lows held back, and a power amp that is driven as well.
    Circuit {
        tubes: &[
            Triode { gain: 1.6, charge: None, low: 20.0, cathode: 0.9, cathode_hz: 160.0, high: 14000.0, ..TUBE },
            Triode { gain: 1.0, low: 60.0, rest: 0.25, cathode: 0.7, cathode_hz: 120.0, high: 9000.0, ..TUBE },
            Triode { gain: 1.8, low: 40.0, rest: -0.08, high: 9000.0, ..TUBE },
        ],
        gain_at: 1,
        gain: [-8.0, 32.0],
        bright: 1000.0,
        stack_at: 3,
        stack: Parts { treble: 220e3, bass: 1e6, middle: 22e3, slope: 33e3, treble_cap: 470e-12, bass_cap: 22e-9, middle_cap: 22e-9 },
        power: PushPull { feedback: 0.9, apart: 0.4, blocks: 0.35, lean: 0.05, depth_hz: 170.0, presence_hz: 2200.0, gives: 0.012, recovers: 0.14, load: TWELVE },
        master: [-16.0, 18.0],
    },
    // Lead: four tubes, round at the top, so that a note sings on.
    Circuit {
        tubes: &[
            Triode { gain: 1.8, charge: None, low: 30.0, cathode: 0.6, cathode_hz: 140.0, ..TUBE },
            Triode { gain: 1.0, low: 90.0, rest: 0.12, high: 7500.0, ..TUBE },
            Triode { gain: 3.0, low: 50.0, rest: -0.1, high: 7000.0, ..TUBE },
            Triode { gain: 2.2, low: 40.0, rest: 0.2, high: 7000.0, ..TUBE },
        ],
        gain_at: 1,
        gain: [-6.0, 34.0],
        bright: 900.0,
        stack_at: 4,
        stack: Parts { treble: 250e3, bass: 250e3, middle: 25e3, slope: 47e3, treble_cap: 330e-12, bass_cap: 47e-9, middle_cap: 33e-9 },
        power: PushPull { feedback: 1.0, apart: 0.35, blocks: 0.3, lean: 0.04, depth_hz: 150.0, presence_hz: 2400.0, gives: 0.014, recovers: 0.15, load: TWELVE },
        master: [-18.0, 16.0],
    },
    // High Gain: five tubes, the lows kept from all but the last, one of them nearly shut, and a stiff
    // power amp.
    Circuit {
        tubes: &[
            Triode { gain: 2.0, charge: None, low: 60.0, cathode: 1.0, cathode_hz: 220.0, high: 14000.0, ..TUBE },
            Triode { gain: 1.0, low: 120.0, rest: 0.1, high: 9000.0, ..TUBE },
            Triode { gain: 2.6, low: 70.0, rest: 0.6, cathode: 0.5, cathode_hz: 200.0, high: 7500.0, ..TUBE },
            Triode { gain: 3.4, low: 40.0, rest: -0.05, high: 6500.0, ..TUBE },
            Triode { gain: 1.6, low: 20.0, rest: 0.1, high: 6500.0, ..TUBE },
        ],
        gain_at: 1,
        gain: [-2.0, 38.0],
        bright: 1200.0,
        stack_at: 5,
        stack: Parts { treble: 250e3, bass: 1e6, middle: 25e3, slope: 47e3, treble_cap: 500e-12, bass_cap: 22e-9, middle_cap: 22e-9 },
        power: PushPull { feedback: 1.6, apart: 0.4, blocks: 0.2, lean: 0.03, depth_hz: 180.0, presence_hz: 2600.0, gives: 0.02, recovers: 0.1, load: TWELVE },
        master: [-20.0, 14.0],
    },
    // Bass: its lows whole from end to end, the loudest and stiffest.
    Circuit {
        tubes: &[
            Triode { gain: 0.9, charge: None, low: 6.0, cathode: 0.15, high: 9000.0, ..TUBE },
            Triode { gain: 1.0, low: 10.0, rest: 0.15, cathode: 0.2, high: 7000.0, charge: Some(0.008), ..TUBE },
            Triode { gain: 1.4, low: 8.0, rest: -0.06, cathode: 0.2, high: 7000.0, charge: Some(0.008), ..TUBE },
        ],
        gain_at: 1,
        gain: [-10.0, 28.0],
        bright: 1400.0,
        stack_at: 2,
        stack: Parts { treble: 250e3, bass: 1e6, middle: 25e3, slope: 68e3, treble_cap: 330e-12, bass_cap: 47e-9, middle_cap: 33e-9 },
        power: PushPull { feedback: 2.2, apart: 0.4, blocks: 0.15, lean: 0.03, depth_hz: 120.0, presence_hz: 2400.0, gives: 0.025, recovers: 0.12, load: Load { resonance: 60.0, q: 1.1, peak: 0.6, coil_hz: 1800.0, coil: 0.8 } },
        master: [-14.0, 18.0],
    },
];

/// Which parts there are.
#[derive(Clone, Copy, PartialEq)]
struct Parted {
    preamp: bool,
    power: bool,
}

/// How a circuit's knobs are turned, from what the parameters say.
#[derive(Clone, Copy)]
struct Knobs {
    gain: f64,
    /// How much louder the highs that go round the Gain get than it has them.
    bright: f64,
    pots: [f64; 3],
    master: f64,
    set: Set,
}

impl Knobs {
    /// Those at `value` of each parameter, for `circuit`.
    fn read(circuit: &Circuit, value: impl Fn(usize, f64) -> f64) -> Self {
        let knob = |index: usize, usual: f64| (value(index, usual) / 10.0).clamp(0.0, 1.0);
        let across = |[least, most]: [f64; 2], at: f64| db_to_gain(least + (most - least) * at);
        let turned = knob(a::GAIN, 5.0);
        // All the way up there is nothing to go round.
        let round = knob(a::BRIGHT, 4.0) * 0.6 * (1.0 - turned) * (circuit.gain[1] - circuit.gain[0]);
        let gain = across(circuit.gain, turned);
        Self {
            gain,
            bright: gain * (db_to_gain(round) - 1.0),
            pots: [knob(a::BASS, 5.0), knob(a::MIDDLE, 5.0), knob(a::TREBLE, 5.0)],
            master: across(circuit.master, knob(a::MASTER, 5.0)),
            set: Set { presence: knob(a::PRESENCE, 4.0), depth: knob(a::DEPTH, 4.0), sag: knob(a::SAG, 4.0) },
        }
    }
}

impl Circuit {
    /// What brings a tone as loud as a guitar rings (`RINGS`) out as loud as it came in, by how far each
    /// part bends it: at the frequency the parts are all as loud as they are set at, so only the drive
    /// counts, not the tone.
    fn level(&self, parts: Parted, knobs: &Knobs) -> f64 {
        // A sine's four Chebyshev points, which any curve's average over it is found by.
        const POINTS: [f64; 4] = [-0.923880, -0.382683, 0.382683, 0.923880];
        let mut loud = RINGS;
        if parts.preamp {
            for (i, tube) in self.tubes.iter().enumerate() {
                let into = loud * tube.gain * if i == self.gain_at { knobs.gain + knobs.bright * 0.3 } else { 1.0 };
                let out = POINTS.map(|x| (TRIODE.value)(x * into + tube.rest));
                let middle = out.iter().sum::<f64>() / 4.0;
                loud = (out.iter().map(|y| (y - middle) * (y - middle)).sum::<f64>() / 2.0).sqrt();
            }
        }
        if parts.power {
            loud = self.power.loud(loud * knobs.master, &knobs.set);
        }
        RINGS / loud.max(1e-9)
    }
}

/// An amplifier's numbers, its knobs turned.
#[derive(Clone, Copy)]
struct Turned {
    gain: Ramp,
    bright: Ramp,
    master: Ramp,
    level: Ramp,
    stack: ToneStack,
    power: Wired,
}

/// What an amplifier holds of one side of the sound.
#[derive(Clone, Copy, Default)]
struct Side {
    bright: Pole,
    valves: [Valve; TUBES],
    stack: Charges,
    /// What is under the lowest it passes, into the power amp and out of it, and over the highest.
    under: [Pole; 2],
    over: Pole,
    power: PowerAmp,
}

/// The parts of a stretch that stay the same all through it.
struct Fixed<'a> {
    circuit: &'a Circuit,
    parts: Parted,
    tubes: [Tuned; TUBES],
    bright: f64,
    lowest: f64,
    highest: f64,
}

impl Side {
    /// Plays `sound` through the amplifier, `turned` on its way over it.
    fn run(&mut self, sound: &mut [f64], fixed: &Fixed, mut turned: Turned, driven: &mut [f64; 2]) {
        let Fixed { circuit, parts, tubes, .. } = fixed;
        let count = circuit.tubes.len();
        // An odd number of tubes leaves the wave turned over: turned back, the dry adds to it.
        let upright = if count % 2 == 1 { -1.0 } else { 1.0 };
        for x in sound {
            let mut y = *x;
            let (gain, bright) = (turned.gain.next(), turned.bright.next());
            if parts.preamp {
                for (i, (valve, tuned)) in self.valves.iter_mut().zip(tubes).take(count).enumerate() {
                    if i == circuit.stack_at {
                        y = turned.stack.run(y, &mut self.stack);
                    }
                    if i == circuit.gain_at {
                        y = y * gain + (y - self.bright.run(y, fixed.bright)) * bright;
                    }
                    y = valve.run(y, tuned, &mut driven[0]);
                }
                if circuit.stack_at == count {
                    y = turned.stack.run(y, &mut self.stack);
                }
                y = (y - self.under[0].run(y, fixed.lowest)) * upright;
            }
            let master = turned.master.next();
            if parts.power {
                y = self.power.run(y * master, &turned.power, &mut driven[1]);
                y -= self.under[1].run(y, fixed.lowest);
                y = self.over.run(y, fixed.highest);
            }
            *x = y * turned.level.next();
        }
    }
}

/// What it plays, all that is gone over to by way of silence.
#[derive(Clone, Copy, PartialEq)]
struct Picked {
    amp: usize,
    parts: Parted,
    cabinet: bool,
    chosen: Chosen,
    input: usize,
}

pub struct Amp {
    rate: f64,
    gate: Gate,
    /// Whether the gate had anything turned down.
    gated: bool,
    up: Interpolator,
    down: Decimator,
    sides: [Side; 2],
    /// How many samples both sides have been alike for, and whether they are played as one.
    alike: usize,
    one: bool,
    turned: Option<Turned>,
    fast: f64,
    cabinet: Cabinet,
    convolver: PromptConvolver,
    found: Found<Prompt>,
    response: Option<Arc<Prompt>>,
    picked: Option<Picked>,
    /// How much of it is heard while it goes over to another, under 0 while that settles.
    heard: f64,
    dry: Held<LATENCY>,
    makeup: AutoMakeup,
    glides: Glides,
    last: Option<super::Probe>,
}

/// What the gate is set to but for its threshold: it shuts all the way, quickly enough for a palm muted
/// string and slowly enough for one that is let ring.
const GATE: [f32; 12] = [0.0, 6.0, 100.0, crate::model::gate::SHUT, 6.0, 0.5, 40.0, 120.0, 60.0, 20000.0, 0.0, 0.0];

fn picked(params: &[f32]) -> Picked {
    let chosen = |index: usize, usual: usize, of: usize| (param(params, index, usual as f64).round().max(0.0) as usize).min(of - 1);
    let on = |index: usize| chosen(index, 1, 2) == 1;
    Picked {
        amp: chosen(a::AMP, a::EDGE, a::AMPS.len()),
        parts: Parted { preamp: on(a::PREAMP), power: on(a::POWER) },
        cabinet: on(a::CABINET),
        chosen: Chosen { speakers: chosen(a::SPEAKER, 1, a::SPEAKERS.len()), microphone: chosen(a::MICROPHONE, 0, a::MICROPHONES.len()) },
        input: chosen(a::INPUT, a::STEREO, a::INPUTS.len()),
    }
}

/// Where the parameters put the microphone.
fn place(value: impl Fn(usize, f64) -> f64) -> super::cabinet::Place {
    [(value(a::POSITION, 35.0) / 100.0).clamp(0.0, 1.0), value(a::DISTANCE, 3.0).max(0.0) / 100.0, (value(a::ANGLE, 0.0) / 90.0).clamp(0.0, 1.0)]
}

impl Amp {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            gate: Gate::new(rate),
            gated: false,
            up: Interpolator::default(),
            down: Decimator::default(),
            sides: [Side::default(); 2],
            alike: 0,
            one: true,
            turned: None,
            fast: 0.0,
            cabinet: Cabinet::new(rate),
            convolver: PromptConvolver::new(rate),
            found: Found::default(),
            response: None,
            picked: None,
            heard: 1.0,
            dry: Held::default(),
            makeup: AutoMakeup::either_way(rate),
            glides: Glides::new(),
            last: None,
        }
    }

    /// Plays the first `n` samples of `sound` through the amplifier, at `f` times the rate.
    fn amplify(&mut self, sound: &mut [[f64; SLICE]; 2], n: usize, f: usize, picked: &Picked, glide: &Glide, driven: &mut [f64; 2]) {
        let circuit = &CIRCUITS[picked.amp];
        let fast = self.rate * f as f64;
        if fast != self.fast {
            (self.fast, self.turned) = (fast, None);
            self.sides = [Side::default(); 2];
        }
        self.up.set(f);
        self.down.set(f);
        let mut high = [[0f64; SLICE * oversample::FASTEST]; 2];
        let [left, right] = &mut high;
        self.up.run([&sound[0][..n], &sound[1][..n]], [&mut left[..n * f], &mut right[..n * f]]);
        if picked.parts.preamp || picked.parts.power {
            let mut tubes = [circuit.tubes[0].at(fast); TUBES];
            tubes.iter_mut().zip(circuit.tubes).for_each(|(tuned, tube)| *tuned = tube.at(fast));
            let fixed = Fixed { circuit, parts: picked.parts, tubes, bright: Pole::part(circuit.bright, fast), lowest: Pole::part(LOWEST, fast), highest: Pole::part(TRANSFORMER, fast) };
            let moves = glide.moved(a::GAIN..=a::SAG);
            for start in (0..n).step_by(STRETCH) {
                let end = (start + STRETCH).min(n);
                let over = self.turned.is_some().then_some((end - start) * f);
                let mut way = self.turned;
                if over.is_none() || moves {
                    let knobs = Knobs::read(circuit, |index, usual| glide.at(index, end - 1, usual));
                    let turned = self.turned.get_or_insert_with(|| Turned {
                        gain: Ramp::default(),
                        bright: Ramp::default(),
                        master: Ramp::default(),
                        level: Ramp::default(),
                        stack: ToneStack::new(circuit.stack),
                        power: circuit.power.at(&knobs.set, fast),
                    });
                    turned.power = circuit.power.at(&knobs.set, fast);
                    way = Some(Turned {
                        gain: turned.gain.stretch(knobs.gain, over),
                        bright: turned.bright.stretch(knobs.bright, over),
                        master: turned.master.stretch(knobs.master, over),
                        level: turned.level.stretch(circuit.level(picked.parts, &knobs), over),
                        stack: turned.stack.stretch(knobs.pots, fast, over),
                        power: turned.power,
                    });
                }
                let Some(way) = way else { continue };
                let part = start * f..end * f;
                self.sides[0].run(&mut left[part.clone()], &fixed, way, driven);
                if self.one {
                    right[part.clone()].copy_from_slice(&left[part]);
                } else {
                    self.sides[1].run(&mut right[part], &fixed, way, driven);
                }
            }
        }
        let [l, r] = sound;
        l[..n].fill(0.0);
        r[..n].fill(0.0);
        self.down.run([&left[..n * f], &right[..n * f]], [&mut l[..n], &mut r[..n]]);
    }
}

impl Effect for Amp {
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        self.process_with(ctx, params, buf, None, &[]);
    }

    fn process_with(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, _key: Option<&Block>, samples: &[Option<Arc<AudioBuffer>>]) {
        let (rate, n) = (self.rate, ctx.len);
        let input = peak(buf, n);
        let glide = self.glides.begin(params, n);
        let dry: [[f32; SLICE]; 2] = [buf.l, buf.r];

        let asked = picked(params);
        let response = if asked.cabinet && asked.chosen.speakers == a::LOADED { samples.first().and_then(|s| s.as_ref()).and_then(|b| self.found.find(b, rate as u32)) } else { None };
        let same = self.picked == Some(asked) && self.response.as_ref().map(Arc::as_ptr) == response.as_ref().map(Arc::as_ptr);
        let step = 1.0 / (SWITCH * rate);
        let turned = !same && (self.picked.is_none() || self.heard <= 0.0);
        if turned {
            self.heard = if self.picked.is_some() { -SETTLES / SWITCH } else { 1.0 };
            (self.picked, self.response) = (Some(asked), response);
            self.sides = [Side::default(); 2];
            self.turned = None;
            self.cabinet.clear();
            self.convolver.forget();
        }
        let picked = self.picked.unwrap_or(asked);
        let hear = if same || turned { step } else { -step };

        // What of the sound is played in.
        if picked.input != a::STEREO {
            for (l, r) in buf.l[..n].iter_mut().zip(&mut buf.r) {
                let x = match picked.input {
                    a::MONO => (*l + *r) * 0.5,
                    a::LEFT => *l,
                    _ => *r,
                };
                (*l, *r) = (x, x);
            }
        }
        let threshold = param(params, a::GATE, a::NO_GATE);
        if threshold > a::NO_GATE || self.gated {
            let mut set = GATE;
            // Switched off, it opens.
            set[crate::model::gate::THRESHOLD] = if threshold > a::NO_GATE { threshold as f32 } else { -200.0 };
            self.gate.process_keyed(ctx, &set, buf, None);
            self.gated = self.gate.probe().is_some_and(|gate| gate.gain < 1.0);
        }
        // One amplifier plays both sides while they are alike.
        self.alike = if buf.l[..n] == buf.r[..n] { self.alike.saturating_add(n) } else { 0 };
        if self.one && self.alike == 0 {
            self.sides[1] = self.sides[0];
            self.one = false;
        } else if turned || self.alike as f64 > ALIKE * rate {
            self.one = self.alike > 0;
        }

        let mut sound = [[0f64; SLICE]; 2];
        for (sound, data) in sound.iter_mut().zip([&buf.l, &buf.r]) {
            sound[..n].iter_mut().zip(data).for_each(|(sound, x)| *sound = *x as f64);
        }
        let mut driven = [0.0; 2];
        self.amplify(&mut sound, n, oversample::FASTEST.min(ctx.oversample.max(1)), &picked, &glide, &mut driven);
        if picked.cabinet {
            if picked.chosen.speakers != a::LOADED {
                self.cabinet.set(picked.chosen, place(|index, usual| param(params, index, usual)));
                self.cabinet.run(&mut sound, n);
            } else if let Some(response) = &self.response {
                self.convolver.prepare(response);
                let [left, right] = &mut sound;
                for (l, r) in left.iter_mut().zip(right).take(n) {
                    [*l, *r] = self.convolver.next(response, [*l as f32, *r as f32]).map(|y| y as f64);
                }
            }
        }

        let auto = param(params, a::MAKEUP_MODE, 1.0).round() as usize == crate::model::makeup::AUTO;
        if auto {
            self.makeup.settings(turned || glide.moved((a::GAIN..=a::SAG).chain([a::POSITION, a::DISTANCE, a::ANGLE])), n);
        }
        for i in 0..n {
            self.heard = (self.heard + hear).min(1.0);
            let dry = self.dry.pass([dry[0][i] as f64, dry[1][i] as f64]);
            let mut wet = [sound[0][i], sound[1][i]];
            if auto {
                let gain = self.makeup.next(dry, wet);
                wet = wet.map(|x| x * gain);
            }
            let mix = glide.at(a::MIX, i, 100.0) / 100.0;
            let (heard, output) = (mix * self.heard.max(0.0), db_to_gain(glide.at(a::OUTPUT, i, 0.0)));
            for (out, (wet, dry)) in [&mut buf.l[i], &mut buf.r[i]].into_iter().zip(wet.into_iter().zip(dry)) {
                *out = ((dry * (1.0 - mix) + wet * heard) * output) as f32;
            }
        }
        let supply = if picked.parts.power { self.sides[..if self.one { 1 } else { 2 }].iter().fold(1.0, |least: f64, side| least.min(side.power.supply)) } else { 1.0 };
        self.last = Some(super::Probe { key: (driven[0].max(driven[1]) * db_to_gain(-DRIVEN_DB as f64)) as f32, input, output: peak(buf, n), gain: supply as f32, makeup: auto.then(|| self.makeup.db() as f32), ..Default::default() });
    }

    fn rests(&self, _ctx: &Context, _params: &[f32], _samples: &[Option<Arc<AudioBuffer>>]) -> Option<super::rest::After> {
        // Once its power supply has filled up again.
        Some(super::rest::After::fed(1.5))
    }

    fn rested(&mut self, samples: u32) {
        self.makeup.rested(samples);
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }
}

/// How loud each of `freqs` comes out of a quiet sound, in dB, with the knobs at `params`: through the
/// amplifier, through the cabinet, and through both. For the editor's picture.
pub struct Response {
    pub amp: Vec<f32>,
    pub cabinet: Vec<f32>,
}

pub fn response(params: &[f32], freqs: &[f32], rate: f64, loaded: Option<&Prompt>) -> Response {
    let picked = picked(params);
    let circuit = &CIRCUITS[picked.amp];
    let knobs = Knobs::read(circuit, |index, usual| param(params, index, usual));
    let mut stack = ToneStack::new(circuit.stack);
    stack.turn(knobs.pots, rate * 4.0);
    let through = |hz: f64| {
        let mut y = Complex64::new(1.0, 0.0);
        if picked.parts.preamp {
            y *= stack.passes(hz, rate * 4.0);
            for tube in circuit.tubes {
                y *= tube.passes(hz);
            }
            let low = Complex64::new(1.0, hz / circuit.bright).inv();
            y *= 1.0 + (1.0 - low) * (knobs.bright / knobs.gain);
        }
        if picked.parts.power {
            y *= circuit.power.passes(&knobs.set, hz) * Complex64::new(1.0, hz / TRANSFORMER).inv();
        }
        y.norm()
    };
    let db = |gain: f64| (20.0 * gain.max(1e-6).log10()) as f32;
    let middle = super::convolve::level(|hz| through(hz).powi(2));
    let mut cabinet = Cabinet::new(rate);
    if picked.cabinet && picked.chosen.speakers != a::LOADED {
        cabinet.set(picked.chosen, place(|index, usual| param(params, index, usual)));
    }
    Response {
        amp: freqs.iter().map(|hz| db(through(*hz as f64) / middle)).collect(),
        cabinet: freqs.iter().map(|hz| match loaded {
            _ if !picked.cabinet => 0.0,
            _ if picked.chosen.speakers != a::LOADED => db(cabinet.passes(*hz as f64)),
            Some(loaded) => loaded.passes(*hz),
            None => 0.0,
        }).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::convolve::Response as _;
    use crate::audio::measure;
    use crate::audio::meter::Loudness;
    use crate::model::{Device, Uid, makeup};
    use std::f64::consts::TAU;

    const CLEAN: usize = 0;
    const CRUNCH: usize = 2;
    const LEAD: usize = 3;
    const HIGH_GAIN: usize = 4;
    const MANUAL: (usize, f32) = (a::MAKEUP_MODE, makeup::MANUAL as f32);
    /// No cabinet, no makeup measured.
    const BARE: [(usize, f32); 2] = [(a::CABINET, 0.0), MANUAL];

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut dev = Device::create("Amp", Uid(1)).unwrap();
        for (i, v) in edits {
            dev.params[*i].value = dev.params[*i].normalize(*v);
        }
        dev.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// How it is played: the rate, the oversampling, and how long its blocks are, in turn.
    #[derive(Clone, Copy)]
    struct Played {
        rate: f64,
        oversample: usize,
        blocks: &'static [usize],
    }

    const USUAL: Played = Played { rate: 48000.0, oversample: 4, blocks: &[SLICE] };

    impl Played {
        /// `seconds` of `sound` (each side by the time) with the settings `at` gives for each block's
        /// time, and what the probe said after each block.
        fn probed(self, seconds: f64, at: impl Fn(f64) -> Vec<f32>, samples: &[Option<Arc<AudioBuffer>>], sound: impl Fn(f64) -> [f64; 2]) -> ([Vec<f32>; 2], Vec<super::super::Probe>) {
            let mut fx = Amp::new(self.rate);
            let (mut out, mut probes) = ([Vec::new(), Vec::new()], Vec::new());
            for len in self.blocks.iter().cycle() {
                let done = out[0].len();
                if done as f64 >= seconds * self.rate {
                    break;
                }
                let time = |i: usize| (done + i) as f64 / self.rate;
                let beat = time(0) * 2.0;
                let ctx = Context { sample_rate: self.rate as f32, beat, position: beat, beats_per_sample: 2.0 / self.rate, len: *len, tempo: 120.0, playing: true, frame: done as u64, scale: 0, swing: Default::default(), oversample: self.oversample, behind: 0.0 };
                let mut block = Block::default();
                for i in 0..*len {
                    [block.l[i], block.r[i]] = sound(time(i)).map(|v| v as f32);
                }
                fx.process_with(&ctx, &at(time(0)), &mut block, None, samples);
                out[0].extend_from_slice(&block.l[..*len]);
                out[1].extend_from_slice(&block.r[..*len]);
                probes.push(fx.probe().unwrap());
            }
            (out, probes)
        }

        fn run(self, seconds: f64, at: impl Fn(f64) -> Vec<f32>, sound: impl Fn(f64) -> [f64; 2]) -> [Vec<f32>; 2] {
            self.probed(seconds, at, &[], sound).0
        }
    }

    fn sine(hz: f64, level: f64) -> impl Fn(f64) -> [f64; 2] {
        move |t| [(TAU * hz * t).sin() * level; 2]
    }

    /// A chord on a guitar's five lower strings, struck every half second and dying away.
    fn chord(level: f64) -> impl Fn(f64) -> [f64; 2] {
        move |t| {
            let since = t % 0.5;
            let sum: f64 = [82.41, 123.47, 164.81, 207.65, 246.94].iter().map(|hz| (1..8).map(|h| (TAU * hz * h as f64 * t).sin() / h as f64 * (-since * (2.0 + h as f64)).exp()).sum::<f64>()).sum();
            [sum * level * 0.2 * (since / 0.002).min(1.0); 2]
        }
    }

    /// `edits` on top of `with`.
    fn also(with: &[(usize, f32)], edits: &[(usize, f32)]) -> Vec<f32> {
        values(&[with, edits].concat())
    }

    /// How loud `hz` is in the last half second of `x`, in dB.
    fn db_of(x: &[f32], hz: f64, rate: f64) -> f64 {
        let x = &x[x.len() - (rate * 0.5) as usize..];
        let (mut re, mut im, mut sum) = (0.0, 0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let w = 0.5 - 0.5 * (TAU * i as f64 / x.len() as f64).cos();
            let (sin, cos) = (TAU * hz * i as f64 / rate).sin_cos();
            (re, im, sum) = (re + *v as f64 * w * cos, im + *v as f64 * w * sin, sum + w);
        }
        20.0 * (2.0 * f64::hypot(re, im) / sum).max(1e-9).log10()
    }

    fn rms_db(x: &[f32]) -> f64 {
        20.0 * measure::rms(x).max(1e-9).log10()
    }

    fn loudness(x: &[Vec<f32>; 2], rate: f32) -> f64 {
        let mut meter = Loudness::new(rate);
        x[0].iter().zip(&x[1]).for_each(|(l, r)| meter.feed([*l, *r]));
        meter.integrated().unwrap()
    }

    #[test]
    fn it_is_as_late_as_it_says_whatever_is_switched_off() {
        let device = Device::create("Amp", Uid(1)).unwrap();
        assert_eq!(device.builtin_latency(48000.0), LATENCY as u32);
        assert_eq!(LATENCY, 24);
        // With all of it off the sound comes through as it was, and with no Mix to the bit.
        let sound = |t: f64| [(TAU * 330.0 * t).sin() * 0.4 + (TAU * 3000.0 * t).sin() * 0.2, (TAU * 500.0 * t).sin() * 0.3];
        let off = [(a::PREAMP, 0.0), (a::POWER, 0.0), (a::CABINET, 0.0), MANUAL];
        for (edits, within) in [(&off[..], 2e-4), (&[(a::MIX, 0.0)][..], 0.0)] {
            for oversample in [1, 4] {
                let out = Played { oversample, ..USUAL }.run(0.3, |_| values(edits), sound);
                for i in 2000..14000 {
                    let want = sound((i - LATENCY) as f64 / 48000.0).map(|v| v as f32);
                    assert!((out[0][i] - want[0]).abs() <= within && (out[1][i] - want[1]).abs() <= within, "{edits:?} at {oversample}x, sample {i}: {} for {}", out[0][i], want[0]);
                }
            }
        }
        // A click through the whole of it starts no later.
        let out = USUAL.run(0.1, |_| values(&[]), |t| [if (t * 48000.0).round() == 1000.0 { 0.5 } else { 0.0 }; 2]);
        let most = out[0].iter().fold(0f32, |m, v| m.max(v.abs()));
        let first = out[0].iter().position(|v| v.abs() > most * 0.1).unwrap();
        assert!((1000 + LATENCY - 3..1000 + LATENCY + 12).contains(&first), "a click at 1000 comes out at {first}");
    }

    #[test]
    fn silence_stays_silent() {
        for amp in 0..a::AMPS.len() {
            let out = USUAL.run(0.2, |_| values(&[(a::AMP, amp as f32), (a::GAIN, 10.0)]), |_| [0.0; 2]);
            assert!(out[0].iter().all(|v| v.abs() < 1e-7), "{}: {:?}", a::AMPS[amp], out[0].iter().fold(0f32, |m, v| m.max(v.abs())));
        }
    }

    #[test]
    fn each_amp_breaks_up_later_than_the_next_and_the_harder_it_is_played() {
        // How far all it adds to a tone is under the tone, in dB.
        let adds = |amp: usize, gain: f32, level: f64| {
            let out = USUAL.run(1.0, |_| also(&BARE, &[(a::AMP, amp as f32), (a::GAIN, gain)]), sine(220.0, level));
            let one = db_of(&out[0], 220.0, 48000.0);
            10.0 * (2..20).map(|h| 10f64.powf((db_of(&out[0], 220.0 * h as f64, 48000.0) - one) / 10.0)).sum::<f64>().log10()
        };
        let mut last = -100.0;
        for amp in [CLEAN, a::EDGE, CRUNCH, LEAD, HIGH_GAIN] {
            let (soft, hard) = (adds(amp, 5.0, 0.05), adds(amp, 5.0, 0.25));
            println!("{}: {soft:.1} dB played softly, {hard:.1} hard, {:.1} with the Gain up", a::AMPS[amp], adds(amp, 9.0, 0.25));
            assert!(hard > soft + 2.0 || amp == HIGH_GAIN, "{} answers to how hard it is played: {soft:.1} and {hard:.1}", a::AMPS[amp]);
            assert!(soft > last + 1.0, "{} adds more than the one before: {soft:.1} after {last:.1}", a::AMPS[amp]);
            last = soft;
        }
        assert!(adds(CLEAN, 5.0, 0.05) < -45.0 && adds(HIGH_GAIN, 5.0, 0.05) > -16.0);
    }

    #[test]
    fn nothing_folds_back_that_is_heard_at_high_gain() {
        for amp in [CRUNCH, LEAD, HIGH_GAIN] {
            for hz in [1244.5, 2637.0] {
                let at = |oversample: usize| {
                    let out = Played { oversample, ..USUAL }.run(1.0, |_| also(&[MANUAL], &[(a::AMP, amp as f32), (a::GAIN, 10.0), (a::SPEAKER, 3.0)]), sine(hz, 0.4));
                    measure::db(measure::folded(&out[0], hz as f32, 48000.0))
                };
                let (four, one) = (at(4), at(1));
                println!("{} at {hz} Hz: {four:.1} dB at 4x, {one:.1} at 1x", a::AMPS[amp]);
                assert!(four < -60.0, "{} at {hz} Hz: {four:.1} dB of it isn't the note", a::AMPS[amp]);
            }
        }
    }

    #[test]
    fn it_is_about_as_loud_whatever_the_gain() {
        for amp in 0..a::AMPS.len() {
            let at = |mode: usize, gain: f32| loudness(&USUAL.run(6.0, |_| values(&[(a::AMP, amp as f32), (a::GAIN, gain), (a::MAKEUP_MODE, mode as f32)]), chord(0.6)), 48000.0);
            let auto = [2.0, 5.0, 9.0].map(|gain| at(makeup::AUTO, gain));
            let by_hand = [2.0, 5.0, 9.0].map(|gain| at(makeup::MANUAL, gain));
            println!("{}: {auto:.1?} LUFS, by hand {by_hand:.1?}", a::AMPS[amp]);
            let apart = |x: [f64; 3]| x.iter().fold(f64::MIN, |m, v| m.max(*v)) - x.iter().fold(f64::MAX, |m, v| m.min(*v));
            assert!(apart(auto) < 2.0, "{}: {auto:.1?} LUFS", a::AMPS[amp]);
            assert!(apart(by_hand) < 9.0, "{} by hand: {by_hand:.1?} LUFS", a::AMPS[amp]);
        }
    }

    #[test]
    fn the_supply_gives_under_a_chord_and_recovers() {
        let struck = |t: f64| if (0.5..1.0).contains(&t) { chord(0.9)(t).map(|v| v * 1.5) } else { sine(330.0, 0.02)(t) };
        let run = |sag: f32| USUAL.probed(2.0, |_| also(&BARE, &[(a::AMP, a::EDGE as f32), (a::GAIN, 6.0), (a::SAG, sag)]), &[], struck);
        let (_, probes) = run(8.0);
        let at = |seconds: f64| 20.0 * (probes[(seconds * 750.0) as usize].gain as f64).log10();
        assert!(at(0.45) > -2.0 && at(0.56) < -4.0 && at(1.9) > -2.0, "{:.1} dB before it, {:.1} in it, {:.1} after", at(0.45), at(0.56), at(1.9));
        // On its way back it is slower than it was down.
        assert!(at(1.05) < at(1.3) - 0.5, "{:.1} and {:.1}", at(1.05), at(1.3));
        let (_, probes) = run(0.0);
        assert!(probes.iter().all(|p| p.gain == 1.0), "with no Sag it doesn't give");
    }

    #[test]
    fn it_sounds_the_same_at_any_rate_and_however_the_blocks_fall() {
        for amp in 0..a::AMPS.len() {
            let set = values(&[(a::AMP, amp as f32), (a::GAIN, 7.0), (a::SPEAKER, 1.0), MANUAL]);
            let bands = |rate: f64| {
                let out = Played { rate, ..USUAL }.run(2.0, |_| set.clone(), chord(0.6));
                [100.0, 200.0, 400.0, 800.0, 1600.0, 3200.0, 5000.0].map(|hz| {
                    let mut filters = [super::super::dsp::Biquad::default(); 2];
                    filters.iter_mut().for_each(|f| f.bandpass(hz, 1.4, rate));
                    let y: Vec<f32> = out[0].iter().map(|v| filters.iter_mut().fold(*v as f64, |v, f| f.run(v, 0)) as f32).collect();
                    rms_db(&y[(rate * 0.5) as usize..])
                })
            };
            let usual = bands(48000.0);
            // Far under the loudest what is measured is how the bands' own filters let that through.
            let heard = usual.iter().fold(f64::MIN, |m, v| m.max(*v)) - 30.0;
            for rate in [44100.0, 96000.0] {
                let other = bands(rate);
                println!("{} at {rate}: {usual:.1?} {other:.1?}", a::AMPS[amp]);
                assert!(usual.iter().zip(&other).all(|(x, y)| *x < heard || (x - y).abs() < 1.0), "{} at {rate}: {other:.1?} for {usual:.1?} dB", a::AMPS[amp]);
            }
            let [whole, _] = USUAL.run(0.5, |_| set.clone(), chord(0.6));
            let [parts, _] = Played { blocks: &[7, 64, 1, 33, 50], ..USUAL }.run(0.5, |_| set.clone(), chord(0.6));
            assert!(whole.iter().zip(&parts).all(|(x, y)| (x - y).abs() < 1e-5), "{} by other blocks", a::AMPS[amp]);
        }
    }

    #[test]
    fn no_preset_makes_a_wide_sound_mono() {
        // Small Radio had its Input on Mono: after a Reverb nothing was left of its width.
        for preset in crate::presets::built_in("Amp") {
            let mut device = crate::model::Device::create("Amp", crate::model::Uid(1)).unwrap();
            preset.apply(&mut device);
            let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            let out = USUAL.run(0.5, |_| params.clone(), |t| [chord(0.8)(t)[0], 0.0]);
            assert!(rms_db(&out[0]) > rms_db(&out[1]) + 40.0, "{}: the left at {:.1} dB, the right at {:.1}", preset.name, rms_db(&out[0]), rms_db(&out[1]));
        }
    }

    #[test]
    fn both_sides_have_an_amp_of_their_own_or_one_plays_both() {
        // The left alone: nothing of it on the right.
        let left = |t: f64| [chord(0.8)(t)[0], 0.0];
        let out = USUAL.run(0.5, |_| values(&[(a::AMP, LEAD as f32)]), left);
        assert!(rms_db(&out[0]) > -40.0 && out[1].iter().all(|v| v.abs() < 1e-6), "{:.1} dB", rms_db(&out[1]));
        for (input, silent) in [(a::MONO, false), (a::LEFT, false), (a::INPUTS.len() - 1, true)] {
            let out = USUAL.run(0.5, |_| values(&[(a::INPUT, input as f32)]), left);
            assert_eq!(out[0], out[1], "{}", a::INPUTS[input]);
            assert_eq!(out[0].iter().all(|v| v.abs() < 1e-6), silent, "{}", a::INPUTS[input]);
        }
        // Alike at first and then apart, the right goes on as if it had been apart all along.
        let set = || values(&[(a::AMP, CRUNCH as f32), MANUAL]);
        let later = |t: f64| [chord(0.8)(t)[0], if t < 0.3 { chord(0.8)(t)[0] } else { chord(0.8)(t)[0] * 0.5 }];
        let apart = |t: f64| [0.0, later(t)[1]];
        let (one, two) = (USUAL.run(0.6, |_| set(), later), USUAL.run(0.6, |_| set(), apart));
        assert!(one[1].iter().zip(&two[1]).all(|(x, y)| (x - y).abs() < 1e-6));
    }

    #[test]
    fn the_dry_adds_to_what_it_is_mixed_with() {
        for (amp, name) in a::AMPS.iter().enumerate() {
            for hz in [200.0, 350.0, 700.0] {
                let [dry, half, wet] = [0.0, 50.0, 100.0].map(|mix| 10f64.powf(db_of(&USUAL.run(0.7, |_| also(&BARE, &[(a::AMP, amp as f32), (a::MIX, mix)]), sine(hz, 0.01))[0], hz, 48000.0) / 20.0));
                let adds = half / ((dry + wet) * 0.5);
                println!("{name} at {hz} Hz: {adds:.2} of both");
                assert!(adds > 0.7, "{name} at {hz} Hz: half of each is {adds:.2} of both");
            }
        }
    }

    #[test]
    fn nothing_clicks_that_is_turned_or_switched_while_it_plays() {
        // The most a quiet low tone's highs jump, while something is turned, against while it isn't: in dB
        // under the tone.
        let highs = |edits: &dyn Fn(f64) -> Vec<(usize, f32)>| {
            let out = USUAL.run(1.2, |t| also(&[(a::AMP, CLEAN as f32), (a::GAIN, 3.0), MANUAL], &edits(t)), sine(110.0, 0.1));
            let mut filters = [super::super::dsp::Biquad::default(); 2];
            filters.iter_mut().for_each(|f| f.highpass(6000.0, 48000.0));
            let y: Vec<f32> = out[0].iter().map(|v| filters.iter_mut().fold(*v as f64, |v, f| f.run(v, 0)) as f32).collect();
            let most = |x: &[f32]| 20.0 * x.iter().fold(1e-9f32, |m, v| m.max(v.abs())).log10();
            most(&y[24000..]) - most(&out[0][24000..])
        };
        let later = |index: usize, value: f32| move |t: f64| if t > 0.7 { vec![(index, value)] } else { Vec::new() };
        for (index, value) in [(a::AMP, HIGH_GAIN as f32), (a::PREAMP, 0.0), (a::POWER, 0.0), (a::CABINET, 0.0), (a::SPEAKER, 6.0), (a::MICROPHONE, 2.0), (a::POSITION, 90.0), (a::DISTANCE, 60.0), (a::ANGLE, 50.0)] {
            let most = highs(&later(index, value));
            println!("parameter {index} to {value}: {most:.1} dB");
            assert!(most < -50.0, "parameter {index} to {value} ticks: {most:.1} dB");
        }
        for index in [a::GAIN, a::BASS, a::TREBLE, a::PRESENCE, a::MASTER, a::SAG] {
            // Turned over a third of a second, as by hand, sixty times a second.
            let most = highs(&|t| vec![(index, 3.0 + 4.0 * ((((t - 0.7) * 60.0).floor() / 20.0) as f32).clamp(0.0, 1.0))]);
            println!("parameter {index} turned: {most:.1} dB");
            assert!(most < -50.0, "parameter {index} turned ticks: {most:.1} dB");
        }
    }

    #[test]
    fn the_gate_shuts_out_the_hum_between_notes_before_it_is_amplified() {
        let hum = |t: f64| [0.003 * (TAU * 100.0 * t).sin() + if t < 0.5 { 0.3 * (TAU * 220.0 * t).sin() } else { 0.0 }; 2];
        let set = |gate: f32| values(&[(a::AMP, HIGH_GAIN as f32), (a::GAIN, 8.0), (a::GATE, gate), MANUAL]);
        let (open, shut) = (USUAL.run(1.5, |_| set(a::NO_GATE as f32), hum), USUAL.run(1.5, |_| set(-40.0), hum));
        let (plays, rests) = (12000..23000, 60000..72000);
        assert!(rms_db(&open[0][rests.clone()]) > rms_db(&open[0][plays.clone()]) - 25.0, "without it the hum is loud: {:.1}", rms_db(&open[0][rests.clone()]));
        assert!(rms_db(&shut[0][rests.clone()]) < -90.0, "with it there is none: {:.1}", rms_db(&shut[0][rests]));
        assert!((rms_db(&shut[0][plays.clone()]) - rms_db(&open[0][plays])).abs() < 0.2, "and the note is as it was");
    }

    #[test]
    fn a_loaded_cabinet_plays_as_soon_and_about_as_loud() {
        // An echo 3 ms late: heard as late as that, after what the amp itself takes.
        let mut response = vec![0f32; 4000];
        response[144] = 0.2;
        response[900] = -0.1;
        let response = Arc::new(AudioBuffer::new(48000, response.clone(), response));
        Prompt::ensure(&response, 48000);
        let off = [(a::PREAMP, 0.0), (a::POWER, 0.0), (a::SPEAKER, a::LOADED as f32), MANUAL];
        let (out, _) = USUAL.probed(0.2, |_| values(&off), &[Some(response.clone())], |t| [if (t * 48000.0).round() == 1000.0 { 0.5 } else { 0.0 }; 2]);
        let loudest = |from: usize| (from..out[0].len()).max_by(|i, j| out[0][*i].abs().total_cmp(&out[0][*j].abs())).unwrap();
        assert_eq!((loudest(0), loudest(1000 + LATENCY + 500)), (1000 + LATENCY + 144, 1000 + LATENCY + 900));
        // Without one the amplifier is heard by itself.
        let sound = chord(0.6);
        let (with, _) = USUAL.probed(2.0, |_| values(&[(a::SPEAKER, a::LOADED as f32), MANUAL]), &[Some(response)], &sound);
        let (without, _) = USUAL.probed(2.0, |_| values(&[(a::SPEAKER, a::LOADED as f32), MANUAL]), &[None], &sound);
        assert!((rms_db(&with[0]) - rms_db(&without[0])).abs() < 1.5, "{:.1} and {:.1} dB", rms_db(&with[0]), rms_db(&without[0]));
    }

    #[test]
    fn the_picture_is_what_a_quiet_sound_gets() {
        let freqs = [60.0, 150.0, 400.0, 1000.0, 2500.0, 5000.0];
        for amp in 0..a::AMPS.len() {
            for turned in [vec![], vec![(a::BASS, 8.0), (a::MIDDLE, 2.0), (a::TREBLE, 8.0), (a::PRESENCE, 9.0), (a::DEPTH, 9.0), (a::GAIN, 2.0), (a::BRIGHT, 9.0)]] {
                let set = also(&[(a::AMP, amp as f32), (a::SPEAKER, 3.0), MANUAL], &turned);
                let drawn = response(&set, &freqs, 48000.0, None);
                let heard: Vec<f64> = freqs.iter().map(|hz| db_of(&USUAL.run(1.0, |_| set.clone(), sine(*hz as f64, 1e-5))[0], *hz as f64, 48000.0)).collect();
                let apart: Vec<f64> = (0..freqs.len()).map(|i| heard[i] - (drawn.amp[i] + drawn.cabinet[i]) as f64).collect();
                let middle = apart.iter().sum::<f64>() / apart.len() as f64;
                assert!(apart.iter().all(|v| (v - middle).abs() < 0.8), "{} {turned:?}: off by {:.2?}", a::AMPS[amp], apart.iter().map(|v| v - middle).collect::<Vec<_>>());
            }
        }
    }
}
