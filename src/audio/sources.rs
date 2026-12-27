//! What an Instrument Script's notes are made of: waves (`Osc`), things struck (`Struck`) and strings
//! (`Wound`). They are the built-in instruments' own: the Polysynth's tables, the FM Synth's sine and the
//! way its operators move one another, the Drum Synth's models, the String Synth's losses and
//! stiffness; each a part that is told what it is to be by the end of a block and gets there evenly.

use std::f64::consts::TAU;

use super::dsp::{Block, Ramp};
use super::fm::sine;
use super::modal::{Body, Shape as Struckness, Strike};
use super::strings::{Allpass, LOWEST, Line, Loss, MIDDLE, REGISTER, SHORTEST, STIFF_STAGES, inharmonicity, stiff_coefficient};
use super::synth::{level_for, square_level, tables};
use super::thiran::Thiran;
use super::voices::{UNISON, Unison, pan_gains, random};
use super::sampler::{Layer, Playing, Set};
use super::grains::{GrainSettings, Granulator};
use crate::script::sound::Shape;
use std::sync::Arc;

/// How many times a second a wave that moves itself is looked at, at the most: what it was goes back in
/// from one time to the next, so that a strong one sounds the same however fast a voice runs.
const LOOKED: f64 = 48000.0;
/// How far a wave moves itself at full, in turns: 1.6 radians.
const FEEDS: f64 = 1.6 / TAU;
/// The furthest one moves another, in radians.
const FURTHEST: f64 = 64.0;

/// One of a unison: where in its wave it is, how far it turns each sample and how loud it is on each
/// side.
#[derive(Clone, Copy, Default)]
struct Strand {
    phase: f64,
    turn: Ramp,
    sides: [Ramp; 2],
    /// What it was when last looked at, and what goes back into it from then on and from the next time.
    seen: f64,
    fed: [f64; 2],
}

/// A wave, or as many as eight of it a little out of tune with one another, that another may move.
#[derive(Default)]
pub(super) struct Osc {
    strands: [Strand; UNISON],
    depth: Ramp,
    feedback: Ramp,
    moved: Ramp,
    /// How many samples ago the strands were looked at.
    since: usize,
    begun: bool,
}

/// Where a wave is to be by the end of a block: `detune` in cents, `depth` in radians, and `moved` how
/// wide a square is or where in its row a table.
pub(super) struct Aim {
    pub(super) hz: f64,
    pub(super) detune: f64,
    pub(super) spread: f64,
    pub(super) depth: f64,
    pub(super) feedback: f64,
    pub(super) moved: f64,
}

impl Osc {
    /// From `at` in its wave, the others of a unison wherever `seed` has them.
    pub(super) fn start(&mut self, at: f64, mut seed: u32) {
        seed |= 1;
        *self = Self::default();
        for (k, strand) in self.strands.iter_mut().enumerate() {
            strand.phase = if k == 0 { at } else { random(&mut seed) };
        }
    }

    /// A block of it into `out`, moved by `by`, at `rate`, which is `faster` times the output's.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run(&mut self, shape: Shape, table: usize, unison: usize, to: &Aim, by: Option<&Block>, rate: f64, faster: usize, len: usize, out: &mut Block) {
        out.clear();
        let glide = std::mem::replace(&mut self.begun, true).then_some(len);
        let hz = to.hz.clamp(0.0, rate * 0.45);
        // Running faster than the output, what the fullest table has past hearing is taken off after.
        let slow = rate / faster as f64;
        let level = if faster > 1 { level_for(hz, slow) } else { square_level(hz, slow) };
        let depth = self.depth.stretch(to.depth.clamp(-FURTHEST, FURTHEST) / TAU, glide);
        let feedback = self.feedback.stretch(to.feedback.clamp(0.0, 1.0) * FEEDS, glide);
        let goal = match shape {
            // The Pulse goes from half as wide as its wave to a twenty-fifth; one wider than half is one
            // as narrow, turned over.
            Shape::Square => (0.5 - (0.5 - to.moved).abs()).clamp(0.04, 0.5),
            _ => to.moved.clamp(0.0, 1.0),
        };
        let moved = self.moved.stretch(goal, glide);
        let mut push = [0f64; super::dsp::SLICE];
        if let Some(by) = by {
            for (k, push) in push[..len].iter_mut().enumerate() {
                *push = (by.l[k] + by.r[k]) as f64 * 0.5 * (depth.at + (k + 1) as f64 * depth.step);
            }
        }
        let feeds = feedback.at != 0.0 || feedback.step != 0.0;
        let every = (rate / LOOKED).round().max(1.0) as usize;
        let voices = Unison::new(unison, 1.0);
        let all = tables();
        let classic = |k: usize| move |x: f64, _: f64| all.classic[k].level(0, level, x);
        let row = all.tables.get(table).and_then(Option::as_ref);
        let mut heard = [[0f64; super::dsp::SLICE]; 2];
        for (u, (cents, place)) in voices.places.iter().enumerate() {
            let strand = &mut self.strands[u];
            let turn = strand.turn.stretch(hz * 2f64.powf(cents * to.detune / 1200.0) / rate, glide);
            let (l, r) = pan_gains(place * to.spread.clamp(0.0, 1.0));
            let loud = voices.level(u, 1.0);
            let sides = [strand.sides[0].stretch(l * loud, glide), strand.sides[1].stretch(r * loud, glide)];
            let way = Way { turn, moved, feedback: feeds.then_some(feedback), every, since: self.since, push: &push[..len] };
            let mut wave = [0f64; super::dsp::SLICE];
            let wave = &mut wave[..len];
            match shape {
                Shape::Sine => strand.run(&way, |x, _| sine(x), wave),
                Shape::Triangle => strand.run(&way, classic(1), wave),
                Shape::Saw => strand.run(&way, classic(2), wave),
                Shape::Square => strand.run(&way, |x, width| all.pulse((0.5 - width) / 0.46, level, x), wave),
                Shape::Table => match row {
                    Some(row) => strand.run(&way, |x, at| row.sample(at, level, x), wave),
                    None => return,
                },
            }
            for (side, heard) in sides.iter().zip(&mut heard) {
                for (k, (heard, x)) in heard.iter_mut().zip(&*wave).enumerate() {
                    *heard += x * (side.at + (k + 1) as f64 * side.step);
                }
            }
        }
        self.since = (self.since + len) % every;
        for k in 0..len {
            (out.l[k], out.r[k]) = (heard[0][k] as f32, heard[1][k] as f32);
        }
    }
}

/// How a strand goes through a block.
struct Way<'a> {
    turn: Ramp,
    moved: Ramp,
    feedback: Option<Ramp>,
    every: usize,
    since: usize,
    /// How far another wave has it, in turns, at each sample.
    push: &'a [f64],
}

impl Strand {
    /// `wave` at each place it comes by, into `out`.
    #[inline(always)]
    fn run(&mut self, way: &Way, wave: impl Fn(f64, f64) -> f64, out: &mut [f64]) {
        let Way { turn, moved, feedback, every, since, push } = way;
        let at = |k: f64| self.phase + k * turn.at + 0.5 * k * (k + 1.0) * turn.step;
        let width = |k: f64| moved.at + (k + 1.0) * moved.step;
        match feedback {
            None => {
                for (k, (out, push)) in out.iter_mut().zip(*push).enumerate() {
                    *out = wave(at(k as f64) + push, width(k as f64));
                }
            }
            Some(feedback) => {
                for (k, (out, push)) in out.iter_mut().zip(*push).enumerate() {
                    let since = (since + k) % every;
                    if since == 0 {
                        self.fed[0] = self.fed[1];
                    }
                    let back = self.fed[0] + (self.fed[1] - self.fed[0]) * since as f64 / *every as f64;
                    *out = wave(at(k as f64) + push + back * (feedback.at + (k + 1) as f64 * feedback.step), width(k as f64));
                    if since == 0 {
                        self.fed[1] = (*out + self.seen) / 2.0;
                        self.seen = *out;
                    }
                }
            }
        }
        self.phase = at(out.len() as f64).rem_euclid(1.0);
    }
}

/// How loud a model is, so that one struck peaks at about as much as a wave.
const STRUCK: f64 = 0.4;
/// How long what is struck again takes to go, in seconds.
const GOES: f64 = 0.005;

/// Something struck: what it rings as now, and what it did before it was struck again.
#[derive(Default)]
pub(super) struct Struck {
    bodies: [Body; 2],
    /// How long ago each was struck, in seconds.
    since: [f64; 2],
    /// Which of the two is struck now, whether it is about to be, and how much is left of the other.
    now: usize,
    due: bool,
    left: f64,
}

/// A strike of `modal::Shape` number `shape`, `bend` semitones up.
pub(super) fn strike(shape: usize, hz: f64, decay: f64, damping: f64, position: f64, hardness: f64, bend: f64) -> Strike {
    let share = |x: f64| x.clamp(0.0, 1.0);
    Strike { shape: Struckness::from_index(shape), pitch: hz.clamp(10.0, 20000.0), decay: decay.clamp(0.01, 60.0), damping: share(damping), position: share(position), hardness: share(hardness), softer: 0.0, bend: (bend / 12.0).clamp(0.0, 4.0) }
}

impl Struck {
    /// Has it struck at the next block; what it rang as before fades out where that is still heard.
    pub(super) fn strike(&mut self, again: bool) {
        self.now ^= 1;
        self.left = again as u8 as f64;
        self.due = true;
    }

    /// A block of it into `out`; `strike` where it is by now.
    pub(super) fn run(&mut self, strike: &Strike, rate: f64, len: usize, out: &mut Block) {
        let now = self.now;
        if std::mem::take(&mut self.due) {
            self.bodies[now].strike(strike, rate);
            self.since[now] = 0.0;
        }
        self.bodies[now].follow(strike, self.since[now]);
        let dt = 1.0 / rate;
        for k in 0..len {
            let mut x = self.bodies[now].next(self.since[now]);
            self.since[now] += dt;
            if self.left > 0.0 {
                x += self.left * self.bodies[now ^ 1].next(self.since[now ^ 1]);
                self.since[now ^ 1] += dt;
                self.left -= dt / GOES;
            }
            (out.l[k], out.r[k]) = ((x * STRUCK) as f32, (x * STRUCK) as f32);
        }
    }
}

/// How long a pluck lasts, in seconds: by a thumb and by a pick.
const THUMB: f64 = 0.004;
const PICK: f64 = 0.00008;
/// How loud a string is, however long what plucked it was at it.
const PLUCKED: f64 = 0.9;
/// How far what drives a string goes into it.
const DRIVEN: f64 = 0.35;
/// How long a string takes to lose as much as it is asked to from now on, in seconds.
const FOLLOWS: f64 = 0.01;

/// A string: what goes round it, losing its highs on the way.
pub(super) struct Wound {
    line: Line,
    tap: Thiran,
    lost: [f64; 2],
    stiff: [Allpass; STIFF_STAGES],
    /// What it loses, once that is known, and how long the line is.
    loss: Option<Loss>,
    length: Ramp,
    /// How many samples ago it was plucked.
    since: f64,
}

/// What a string is to be by the end of a block.
pub(super) struct Strung {
    pub(super) hz: f64,
    pub(super) decay: f64,
    pub(super) damping: f64,
    pub(super) stiffness: f64,
    pub(super) position: f64,
    pub(super) hardness: f64,
}

/// A push `long` samples long, `t` samples into it: up and down again, as much in all however long.
fn push(t: f64, long: f64) -> f64 {
    if (0.0..long).contains(&t) { (1.0 - (TAU * t / long).cos()) / long } else { 0.0 }
}

impl Wound {
    pub(super) fn new(rate: f64) -> Self {
        let line = Line::new(((rate / LOWEST) as usize + 8).next_power_of_two());
        Self { line, tap: Thiran::default(), lost: [0.0; 2], stiff: Default::default(), loss: None, length: Ramp::default(), since: 0.0 }
    }

    /// Plucks it at the next block, as it still moves where it is `again`.
    pub(super) fn pluck(&mut self, again: bool) {
        self.since = 0.0;
        if !again {
            self.line.clear();
            self.tap.clear();
            (self.lost, self.stiff, self.loss) = ([0.0; 2], Default::default(), None);
        }
    }

    /// A block of it into `out`, set going by `by` where that is given.
    pub(super) fn run(&mut self, to: &Strung, by: Option<&Block>, rate: f64, len: usize, out: &mut Block) {
        let hz = to.hz.clamp(LOWEST, (rate * 0.2).min(12000.0));
        let (period, w) = (rate / hz, TAU * hz / rate);
        let rings = to.decay.clamp(0.01, 60.0) * (MIDDLE / hz).powf(REGISTER);
        let (loss, held) = Loss::new(hz, [rings; 2], to.damping.clamp(0.0, 1.0), rate);
        let stiffness = to.stiffness.clamp(0.0, 1.0);
        let stiff = if stiffness > 0.0 { stiff_coefficient(inharmonicity(hz, stiffness), period, period - held - 2.5 * SHORTEST) } else { 0.0 };
        let turned = if stiffness > 0.0 { STIFF_STAGES as f64 * Allpass::delay(stiff, w) } else { 0.0 };
        let length = (period - held - turned).max(SHORTEST);
        let length = (length - self.tap.error(length, w)).max(SHORTEST);
        self.length.aim(length, self.loss.is_some().then_some(len));
        let mut now = self.loss.unwrap_or(loss);
        let share = 1.0 - (-1.0 / (FOLLOWS * rate)).exp();
        // As long as it takes to let go, but no longer than half a turn of the string.
        let long = (THUMB * (PICK / THUMB).powf(to.hardness.clamp(0.0, 1.0)) * rate).min(period * 0.5).max(2.0);
        let apart = to.position.clamp(0.02, 0.5) * period;
        // As much power in the string from a short push as from a long one.
        let loud = PLUCKED * (long * period / 3.0).sqrt() * 0.5;
        for k in 0..len {
            now.glide(&loss, share);
            let x = self.tap.read(&self.line, self.length.next());
            let mut x = now.run(&mut self.lost, x) * now.keep[0];
            if stiffness > 0.0 {
                x = self.stiff.iter_mut().fold(x, |x, stage| stage.run(stiff, x));
            }
            x += match by {
                Some(by) => (by.l[k] + by.r[k]) as f64 * 0.5 * DRIVEN,
                // Away from where it is plucked both ways: what comes back from the bridge is turned over.
                None => loud * (push(self.since, long) - push(self.since - apart, long)),
            };
            self.line.write(x);
            self.since += 1.0;
            (out.l[k], out.r[k]) = (x as f32, x as f32);
        }
        self.loss = Some(now);
    }
}

/// How long a note taken again takes from what it played to what it plays now, in seconds.
const AGAIN: f64 = 0.004;

/// A sample as a note reads it: a Sampler's layer, and those before it going out where the note was
/// taken again, each with how much of it is still heard.
#[derive(Default)]
pub(super) struct Reading {
    now: Layer,
    before: [(Layer, f64); 2],
    /// Whether it starts with the next block.
    due: bool,
}

impl Reading {
    pub(super) fn start(&mut self, again: bool) {
        let now = std::mem::take(&mut self.now);
        if again {
            // In the place of the one that is gone the furthest.
            let gone = usize::from(self.before[1].1 < self.before[0].1);
            self.before[gone] = (now, 1.0);
        } else {
            self.before = Default::default();
        }
        self.due = true;
    }

    /// Lets go of what it read.
    pub(super) fn rest(&mut self) {
        *self = Self::default();
    }

    /// Whether there is more of it to come.
    pub(super) fn reads(&self) -> bool {
        self.now.zone.is_some()
    }

    pub(super) fn layer(&self) -> &Layer {
        &self.now
    }

    pub(super) fn follow(&mut self, set: &Set) {
        self.now.follow(set);
        self.before.iter_mut().for_each(|(layer, _)| layer.follow(set));
    }

    /// A block of `read` in `set` at `rate`, `speed` times as fast as it was recorded by its end, `held`
    /// while the note is. It starts `from` of the way into the sample.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run(&mut self, set: Option<&Set>, read: usize, from: f64, speed: f64, held: bool, rate: f64, len: usize, out: &mut Block) {
        out.clear();
        let begun = !std::mem::take(&mut self.due);
        if !begun && let Some((index, zone)) = set.and_then(|s| s.zone(read)).filter(|(_, zone)| zone.share(from) < 1.0) {
            self.now = Layer::start(zone, index, 1.0, zone.share(from));
        }
        let mut sound = [[0f64; super::dsp::SLICE]; 2];
        let [l, r] = &mut sound;
        let run = |layer: &mut Layer, begun: bool, l: &mut [f64], r: &mut [f64]| {
            let Some(zone) = &layer.zone else { return };
            let glide = begun.then_some(len);
            layer.step.aim((speed.abs() * zone.rate() / rate).clamp(1e-6, 64.0), glide);
            layer.gains.iter_mut().for_each(|g| g.aim(1.0, glide));
            layer.run(rate, held, [l, r]);
        };
        for (layer, left) in self.before.iter_mut().filter(|(layer, _)| layer.zone.is_some()) {
            let mut going = [[0f64; super::dsp::SLICE]; 2];
            let [gl, gr] = &mut going;
            run(layer, true, &mut gl[..len], &mut gr[..len]);
            for k in 0..len {
                *left = (*left - 1.0 / (AGAIN * rate)).max(0.0);
                (l[k], r[k]) = (l[k] + gl[k] * *left, r[k] + gr[k] * *left);
            }
            if *left == 0.0 {
                *layer = Layer::default();
            }
        }
        run(&mut self.now, begun, &mut l[..len], &mut r[..len]);
        for k in 0..len {
            (out.l[k], out.r[k]) = (l[k] as f32, r[k] as f32);
        }
    }
}

/// A cloud of grains of a sample.
#[derive(Default)]
pub(super) struct Cloud {
    grains: Granulator,
    zone: Option<Arc<Playing>>,
    /// Which of the set's that is.
    index: usize,
    seed: u32,
    due: bool,
}

/// How a cloud is by the end of a block: `position` from 0 to 1 of the sample, `detune` in cents.
pub(super) struct Drifting {
    pub(super) settings: GrainSettings,
    pub(super) speed: f64,
    pub(super) position: f64,
    pub(super) unison: usize,
    pub(super) detune: f64,
}

impl Cloud {
    pub(super) fn start(&mut self, seed: u32) {
        *self = Self { seed: seed | 1, due: true, ..Self::default() };
    }

    pub(super) fn rest(&mut self) {
        *self = Self::default();
    }

    /// Which of its set's zones they are of, and where in it, in seconds.
    pub(super) fn place(&self) -> Option<(usize, f64)> {
        Some((self.index, self.grains.at() * self.zone.as_ref()?.sample().buffer().duration()))
    }

    /// The film they are of, if it is one, and where in it they are, in seconds.
    pub(super) fn film(&self) -> Option<(u32, f64)> {
        let zone = self.zone.as_ref()?;
        Some((zone.film()?, self.place()?.1))
    }

    pub(super) fn follow(&mut self, set: &Set) {
        let Some(old) = &self.zone else { return };
        if let Some((index, new)) = set.zone(old.id()) {
            (self.index, self.zone) = (index, Some(new.clone()));
        }
    }

    pub(super) fn run(&mut self, set: Option<&Set>, read: usize, to: &Drifting, rate: f64, len: usize, out: &mut Block) {
        out.clear();
        if std::mem::take(&mut self.due) {
            if let Some((index, zone)) = set.and_then(|s| s.zone(read)) {
                (self.index, self.zone) = (index, Some(zone.clone()));
            }
        }
        let Some(zone) = &self.zone else { return };
        // Each starts where the position is by now, not where the first one did.
        self.grains.scan = to.position;
        let sample = zone.sample();
        for k in 0..len {
            let (l, r) = self.grains.next(sample.buffer(), Some(sample), [0.0, sample.buffer().len() as f64], to.settings, to.speed, to.position, to.unison, to.detune / 100.0, rate, &mut self.seed);
            (out.l[k], out.r[k]) = (l as f32, r as f32);
        }
    }
}
