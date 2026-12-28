//! The Audio Script: plays the plan a script made of a sound's way (`script::sound::Plan`). Its parts are
//! run one after the other, a block at a time, each on what those before it gave: mms's own effects as
//! they are, and beside them gains, filters, crossovers and lines that hold a sound back.
//!
//! The plan says how late each part is. Here the sounds a part takes are held back until the latest of
//! them is there, what follows a sound's loudness hears it as late as the part it moves plays, and what
//! goes with the song is where the song was as many samples ago; so all of it is in step, and the whole as
//! late as the device says.
//!
//! A script changed by its numbers alone goes on as it was. Another one fades in while the one before
//! gets no more sound and rings out.
//!
//! What plays the parts (`Wiring`) is an Instrument Script's too (`instrument_script`): each note goes
//! through one of its own, and all of them through another after.

use std::sync::Arc;

use super::draw::Draw;
use super::dsp::{Block, Context, Effect, Processor, Ramp, SLICE, blep, db_to_gain, white, midi_hz};
use super::echo_line::{EchoLine, NEAREST, contain};
use super::filter::{Drive, Filter, FilterState, Stage, Svf, warped};
use super::lfo::{Lfo, Rate};
use super::snapshot::DelayLine;
use super::sampler::Set;
use super::sources::{self, Cloud, Osc, Reading, Struck, Wound};
use super::grains::GrainSettings;
use super::split::Splitter;
use super::stereo;
use super::synth::fold_from;
use crate::model::filter::COMB;
use crate::model::{Bars, seconds_per_beat, split};
use crate::script::sound::{Ear, LONGEST, LONGEST_MOVING, Lift, Node, Plan, Side, Stamps, Time};
use crate::script::value::{At, Played, Song, Value, Wave};
use crate::script::{Language, Made};

/// How long one script takes to fade over to the next, and how long the one before may ring out, in
/// seconds; it fades over the last half second of it.
pub(super) const FADE: f64 = 0.03;
pub(super) const RINGS: f64 = 3.0;
pub(super) const FALLS: f64 = 0.5;
/// How many sections of the song's bars there is room for.
pub(super) const SECTIONS: usize = 256;
/// The slope a sound is parted at, a choice of `split::SLOPES`: 24 dB an octave.
const SLOPE: usize = 1;
/// The most a part makes louder, in dB.
const LOUDEST: f64 = 48.0;
/// The most times as loud it makes something, and the fastest a wave turns, in Hz.
const MOST_TIMES: f64 = 256.0;
pub(super) const MOST_TURNS: f64 = 1000.0;
/// How many times over a wave is as loud as it is before it is folded all the way.
const MOST_FOLDED: f64 = 7.0;

/// What a part keeps from one block to the next.
enum State {
    Nothing,
    Tone(f64),
    Noise([u32; 2]),
    Filter(Box<(Filter, [FilterState; 2])>),
    Lift([Svf; 2]),
    /// With what is above, for the part that gives it.
    Split(Box<(Splitter, Block)>),
    Line(EchoLine),
    /// With its parameters, in their own units.
    Effect(Box<dyn Effect>, Vec<f32>),
    Osc(Box<Osc>),
    Sample(Box<Reading>),
    Grains(Box<Cloud>),
    Struck(Box<Struck>),
    Pluck(Box<Wound>),
    Drive([Drive; 2]),
    /// What came last on each side.
    Fold([f64; 2]),
}

/// A sound followed for one part: held back until it is as late as that part, and how loud it is.
struct Follow {
    line: DelayLine,
    loud: f64,
}

struct Unit {
    state: State,
    /// Holds each sound it takes back until the latest is there.
    lines: Vec<DelayLine>,
    /// What moves it, as `Moved` has it, and all there is to read of it: how loud, and how many turns.
    follows: Vec<Follow>,
    turning: Vec<Lfo>,
    heard: Vec<f64>,
    turns: Vec<f64>,
    numbers: Numbers,
    out: Block,
}

/// A part's numbers on their way to where they are asked to be, once they were somewhere.
#[derive(Default)]
struct Numbers {
    ramps: [Ramp; 3],
    begun: bool,
}

impl Numbers {
    /// Has them go to `to` over the block, or start there.
    fn aim<const N: usize>(&mut self, to: [f64; N], len: usize) -> &mut [Ramp; 3] {
        for (ramp, to) in self.ramps.iter_mut().zip(to) {
            ramp.aim(to, self.begun.then_some(len));
        }
        self.begun = true;
        &mut self.ramps
    }
}

/// The parts of a plan at work: whoever has it runs it by that plan.
pub(super) struct Wiring {
    stamps: Stamps,
    units: Vec<Unit>,
    /// The knobs as they were last.
    pub(super) knobs: Vec<f32>,
}

/// A script's parts at work.
struct Graph {
    made: Option<Arc<Made>>,
    wiring: Wiring,
}

/// What the block is of the song and the device.
pub(super) struct Here<'a> {
    pub(super) ctx: &'a Context,
    pub(super) bars: &'a Bars,
    /// How late what comes into the device is.
    pub(super) late: i64,
    pub(super) input: &'a Block,
    pub(super) key: Option<&'a Block>,
    pub(super) voice: Option<Voicing<'a>>,
}

/// The note the parts play, for those that play one.
#[derive(Clone, Copy)]
pub(super) struct Voicing<'a> {
    pub(super) played: Played<'a>,
    pub(super) velocity: f64,
    /// What is left to chance in it.
    pub(super) draw: Draw,
    /// How many turns each wave with a speed of its own has made since it began.
    pub(super) turns: &'a [f64],
    /// How many times faster than the output it runs.
    pub(super) faster: usize,
    /// Whether it is still held.
    pub(super) held: bool,
    /// The samples there are to read.
    pub(super) set: Option<&'a Set>,
}

fn plan(made: &Option<Arc<Made>>) -> Option<&Plan> {
    made.as_ref()?.as_ref().as_ref().ok()?.sound()
}

/// Holds a sound back so many samples, none if it is late enough already.
pub(super) fn held(samples: i64) -> DelayLine {
    DelayLine::new(samples.max(0) as usize)
}

impl Unit {
    fn new(i: usize, plan: &Plan, stamps: &Stamps, rate: f64) -> Self {
        let node = &plan.nodes[i];
        let state = match node {
            Node::Tone { .. } => State::Tone(0.0),
            // Each side its own, and each part of a script too.
            Node::Noise => State::Noise([0x9E37_79B9 ^ (i as u32 + 1), 0x7F4A_7C15 ^ ((i as u32 + 1) << 8)]),
            Node::Filter { filter: kind, .. } => {
                let mut sides: [FilterState; 2] = Default::default();
                if *kind == COMB {
                    sides.iter_mut().for_each(|s| s.room(rate));
                }
                State::Filter(Box::new((Filter::default(), sides)))
            }
            Node::Lift { .. } => State::Lift(Default::default()),
            Node::Split { .. } => State::Split(Box::new((Splitter::new(rate), Block::default()))),
            Node::Delay { time, .. } | Node::Round { time } => State::Line(EchoLine::new(time.room() + (2 * SLICE) as f64 / rate, rate)),
            Node::Effect(e) => match super::dsp::create(&e.device.name, rate as f32) {
                Some(Processor::Effect(fx)) => State::Effect(fx, e.device.params.iter().map(|p| p.denormalize(p.value)).collect()),
                _ => State::Nothing,
            },
            Node::Osc { .. } => State::Osc(Box::default()),
            Node::Sample { .. } => State::Sample(Box::default()),
            Node::Grains { .. } => State::Grains(Box::default()),
            Node::Struck { .. } => State::Struck(Box::default()),
            Node::Pluck { .. } => State::Pluck(Box::new(Wound::new(rate))),
            Node::Drive { .. } => State::Drive(Default::default()),
            Node::Fold { .. } => State::Fold([0.0; 2]),
            _ => State::Nothing,
        };
        let moved = &plan.moved[i];
        Self {
            state,
            lines: node.takes().iter().map(|from| held(stamps.takes[i] - stamps.gives[*from])).collect(),
            follows: moved.ears.iter().map(|e| Follow { line: held(stamps.takes[i] - stamps.gives[plan.ears[*e].of]), loud: 0.0 }).collect(),
            turning: vec![Lfo::default(); moved.turns.len()],
            heard: vec![0.0; if moved.ears.is_empty() { 0 } else { plan.ears.len() }],
            turns: vec![0.0; if moved.turns.is_empty() { 0 } else { plan.turns.len() }],
            numbers: Numbers::default(),
            out: Block::default(),
        }
    }

    /// Has it play part `i` of a note from the start, `seed` what that leaves to chance: from silence, or
    /// `again` where the note before is still heard, whose waves and filters go on.
    fn start(&mut self, i: usize, node: &Node, seed: u32, again: bool, rate: f64) {
        match &mut self.state {
            State::Struck(struck) => struck.strike(again),
            State::Pluck(string) => string.pluck(again),
            State::Sample(reading) => reading.start(again),
            _ => {}
        }
        if again {
            return;
        }
        self.numbers = Numbers::default();
        match &mut self.state {
            State::Osc(osc) => {
                if let Node::Osc { start, .. } = node {
                    osc.start(*start, seed.rotate_left(i as u32 * 5));
                }
            }
            State::Grains(cloud) => cloud.start(seed.rotate_left(i as u32 * 5 + 3)),
            State::Noise(seeds) => *seeds = [seed.rotate_left(i as u32 * 7) | 1, seed.rotate_left(i as u32 * 7 + 11) ^ 0x7F4A_7C15 | 1],
            State::Filter(own) => own.1.iter_mut().for_each(FilterState::clear),
            State::Lift(sides) => *sides = Default::default(),
            State::Split(own) => own.0 = Splitter::new(rate),
            State::Drive(sides) => *sides = Default::default(),
            State::Fold(before) => *before = [0.0; 2],
            _ => {}
        }
    }

    /// One for a part nothing is heard of.
    fn idle() -> Self {
        Self { state: State::Nothing, lines: Vec::new(), follows: Vec::new(), turning: Vec::new(), heard: Vec::new(), turns: Vec::new(), numbers: Numbers::default(), out: Block::default() }
    }
}

/// `each` on both sides of every sample.
fn on(block: &mut Block, len: usize, mut each: impl FnMut([f64; 2]) -> [f64; 2]) {
    for (l, r) in block.l[..len].iter_mut().zip(&mut block.r[..len]) {
        let out = each([*l as f64, *r as f64]);
        (*l, *r) = (out[0] as f32, out[1] as f32);
    }
}

fn frame(block: &Block, i: usize) -> [f64; 2] {
    [block.l[i] as f64, block.r[i] as f64]
}

/// A wave at `phase` of its turn, each sample `step` of one, without what its corners would fold back.
fn tone(shape: Wave, phase: f64, step: f64) -> f64 {
    match shape {
        Wave::Sine => (phase * std::f64::consts::TAU).sin(),
        // Its harmonics fall away fast enough by themselves.
        Wave::Triangle => 1.0 - 4.0 * ((phase + 0.25).rem_euclid(1.0) - 0.5).abs(),
        Wave::Square => (if phase < 0.5 { 1.0 } else { -1.0 }) + blep(phase, step) - blep((phase + 0.5).rem_euclid(1.0), step),
    }
}

impl Graph {
    fn new(made: Arc<Made>, rate: f64) -> Self {
        let made = Some(made);
        let Some(p) = plan(&made) else { return Self::empty() };
        Self { wiring: Wiring::new(p, rate), made }
    }

    /// One that is silent, and takes no room.
    fn empty() -> Self {
        Self { made: None, wiring: Wiring { stamps: Stamps { takes: Vec::new(), gives: Vec::new(), total: 0 }, units: Vec::new(), knobs: Vec::new() } }
    }

    /// Whether `next` is this with other numbers.
    fn same(&self, next: &Graph) -> bool {
        self.wiring.stamps == next.wiring.stamps && plan(&self.made).zip(plan(&next.made)).is_some_and(|(a, b)| a.same(b))
    }

    /// Whether it sounds by itself.
    fn sounds(&self) -> bool {
        plan(&self.made).is_some_and(|p| p.parts().any(|(_, n)| matches!(n, Node::Tone { .. } | Node::Noise)))
    }

    /// Plays a block of it: what comes out.
    fn run(&mut self, here: &Here) -> Option<&Block> {
        Some(self.wiring.run(plan(&self.made)?, here))
    }
}

impl Wiring {
    pub(super) fn new(plan: &Plan, rate: f64) -> Self {
        let stamps = plan.stamps(rate as f32);
        let units = (0..plan.nodes.len()).map(|i| if plan.used[i] { Unit::new(i, plan, &stamps, rate) } else { Unit::idle() }).collect();
        Self { stamps, units, knobs: vec![0.0; plan.knobs.len()] }
    }

    /// How much later or sooner what `plan` plays comes out than the song's own time.
    pub(super) fn gives(&self, plan: &Plan) -> i64 {
        self.stamps.gives[plan.plays]
    }

    /// Has the parts of `plan` play a note from its start (see `Unit::start`).
    pub(super) fn start(&mut self, plan: &Plan, seed: u32, again: bool, rate: f64) {
        for (i, node) in plan.parts() {
            self.units[i].start(i, node, seed, again, rate);
        }
    }

    /// Whether any of the samples that `parts` play goes on.
    pub(super) fn reads(&self, parts: &[usize]) -> bool {
        parts.iter().any(|i| matches!(&self.units[*i].state, State::Sample(reading) if reading.reads()))
    }

    /// The samples it plays, by where they are in their set, and where in each it is, in seconds.
    pub(super) fn places(&self) -> impl Iterator<Item = (usize, f64)> {
        self.units.iter().filter_map(|u| match &u.state {
            State::Sample(reading) => Some((reading.layer().index, reading.layer().shown()?)),
            State::Grains(cloud) => cloud.place(),
            _ => None,
        })
    }

    /// The first film it plays: which of the samples it reads that is, and where in it, in seconds.
    pub(super) fn film(&self) -> Option<(u32, f64)> {
        self.units.iter().find_map(|u| match &u.state {
            State::Sample(reading) => reading.layer().film(),
            State::Grains(cloud) => cloud.film(),
            _ => None,
        })
    }

    /// Goes on with what `set` has of the samples it plays.
    pub(super) fn follow(&mut self, set: &Set) {
        for unit in &mut self.units {
            match &mut unit.state {
                State::Sample(reading) => reading.follow(set),
                State::Grains(cloud) => cloud.follow(set),
                _ => {}
            }
        }
    }

    /// Lets go of the samples it played.
    pub(super) fn rest(&mut self) {
        for unit in &mut self.units {
            match &mut unit.state {
                State::Sample(reading) => reading.rest(),
                State::Grains(cloud) => cloud.rest(),
                _ => {}
            }
        }
    }

    /// Plays a block of `plan`, which it was made for: what comes out.
    pub(super) fn run(&mut self, plan: &Plan, here: &Here) -> &Block {
        let Self { stamps, units, knobs } = self;
        for (i, node) in plan.parts() {
            let (before, rest) = units.split_at_mut(i);
            part(i, node, plan, stamps, knobs, before, &mut rest[0], here);
        }
        &units[plan.plays].out
    }
}

/// How many times as fast a sample recorded at the key `root` goes at `hz`; as fast as it was without.
fn tuned(hz: Option<f64>, root: Option<f64>) -> f64 {
    hz.map_or(1.0, |hz| hz / midi_hz(root.unwrap_or(60.0)))
}

/// Plays a block of part `i`, `unit`, on what those `before` it gave.
#[allow(clippy::too_many_arguments)]
fn part(i: usize, node: &Node, plan: &Plan, stamps: &Stamps, knobs: &[f32], before: &mut [Unit], unit: &mut Unit, here: &Here) {
    let (ctx, len) = (here.ctx, here.ctx.len);
    let rate = ctx.sample_rate as f64;
    let Unit { state, lines, follows, turning, heard, turns, numbers, out } = unit;
    // Its numbers are on their way to those of the end of the block, as late in the song as its sound is.
    let late = here.late + stamps.takes[i];
    let place = ctx.swing.written(ctx.beat + (len as i64 - late) as f64 * ctx.beats_per_sample);
    let song = Song { bars: here.bars, tempo: ctx.tempo };
    let voice = here.voice;
    let (velocity, played, draw, drawn) = voice.map_or((0.0, Played::default(), Draw::new(0), place), |v| (v.velocity, v.played, v.draw, 0.0));
    let number = |value: &Value, heard: &[f64], turns: &[f64]| value.at(&At { knobs, song, place, drawn, pitch: 60, velocity, draw, heard, turns, played });
    let moved = &plan.moved[i];
    for (follow, ear) in follows.iter_mut().zip(&moved.ears) {
        let Ear { of, attack, release } = plan.ears[*ear];
        let mut sound = before[of].out.clone();
        follow.line.process(&mut sound, len);
        let [rise, fall] = [attack, release].map(|ms| 1.0 - (-1.0 / (ms / 1000.0 * rate).max(1e-3)).exp());
        for i in 0..len {
            let x = sound.l[i].abs().max(sound.r[i].abs()) as f64;
            follow.loud += (x - follow.loud) * if x > follow.loud { rise } else { fall };
        }
        heard[*ear] = follow.loud.min(1.0);
    }
    // A note's own turn from where it began.
    for (lfo, turn) in turning.iter_mut().zip(&moved.turns).filter(|_| voice.is_none()) {
        let hz = number(&plan.turns[*turn], heard, turns).clamp(0.0, MOST_TURNS);
        lfo.place(ctx, len, late as f64, Rate::Hz(hz));
        turns[*turn] = lfo.phase() as f64;
    }
    let turns = voice.map_or(&turns[..], |v| v.turns);
    let now = |value: &Value| number(value, heard, turns);
    // The `k`th sound it takes, once the latest of them is there.
    let mut take = |k: usize, from: usize, into: &mut Block| {
        into.clone_from(&before[from].out);
        lines[k].process(into, len);
    };
    let level = |by: f64, decibels: bool| if decibels { db_to_gain(by.min(LOUDEST)) } else { by.clamp(-MOST_TIMES, MOST_TIMES) };
    match node {
        Node::Input => out.clone_from(here.input),
        Node::Sidechain => match here.key {
            Some(key) => out.clone_from(key),
            None => out.clear(),
        },
        Node::Tone { pitch, shape } => {
            let State::Tone(phase) = state else { return };
            let [hz, ..] = numbers.aim([now(pitch).clamp(0.0, rate * 0.45)], len);
            on(out, len, |_| {
                let step = hz.next() / rate;
                *phase = (*phase + step).fract();
                [tone(*shape, *phase, step); 2]
            });
        }
        Node::Noise => {
            let State::Noise(seeds) = state else { return };
            // As loud where it is heard however much faster it runs, which has part of it out of hearing.
            let loud = voice.map_or(1.0, |v| (v.faster as f64).sqrt());
            on(out, len, |_| [white(&mut seeds[0]) * loud, white(&mut seeds[1]) * loud]);
        }
        Node::Gain { of, by, decibels } => {
            take(0, *of, out);
            let [gain, ..] = numbers.aim([level(now(by), *decibels)], len);
            on(out, len, |x| {
                let gain = gain.next();
                x.map(|x| x * gain)
            });
        }
        Node::Blend { of, with, amount } => {
            let mut other = Block::default();
            take(0, *of, out);
            take(1, *with, &mut other);
            let [amount, ..] = numbers.aim([now(amount).clamp(0.0, 1.0)], len);
            let mut i = 0;
            on(out, len, |x| {
                let (y, t) = (frame(&other, i), amount.next());
                i += 1;
                [0, 1].map(|side| x[side] + (y[side] - x[side]) * t)
            });
        }
        Node::Ring { of, with } => {
            let mut other = Block::default();
            take(0, *of, out);
            take(1, *with, &mut other);
            for i in 0..len {
                out.l[i] *= other.l[i];
                out.r[i] *= other.r[i];
            }
        }
        Node::Pan { of, to } => {
            take(0, *of, out);
            let [left, right, _] = numbers.aim(stereo::pan(now(to)), len);
            on(out, len, |x| [x[0] * left.next(), x[1] * right.next()]);
        }
        Node::Width { of, to } => {
            take(0, *of, out);
            let [width, ..] = numbers.aim([now(to).clamp(0.0, 4.0)], len);
            on(out, len, |x| stereo::widen(x, width.next()));
        }
        Node::Side { of, which } => {
            take(0, *of, out);
            on(out, len, |x| {
                let [mid, side] = stereo::mid_side(x);
                match which {
                    Side::Mid => [mid; 2],
                    // Turned over on the right, so that with the mid it is what it was.
                    Side::Side => [side, -side],
                    Side::Left => [x[0]; 2],
                    Side::Right => [x[1]; 2],
                }
            });
        }
        Node::Filter { of, filter: kind, cutoff, resonance } => {
            take(0, *of, out);
            let State::Filter(own) = state else { return };
            let (filter, sides) = &mut **own;
            filter.aim(*kind, now(cutoff), now(resonance).clamp(0.0, 1.0), rate, std::mem::replace(&mut numbers.begun, true).then_some(len));
            on(out, len, |x| {
                let tuned = filter.next();
                [sides[0].run(x[0], &tuned), sides[1].run(x[1], &tuned)]
            });
        }
        Node::Lift { of, shape, at, gain, q } => {
            take(0, *of, out);
            let State::Lift(sides) = state else { return };
            // The root of the gain, which a stage of the filter has it by.
            let amp = 10f64.powf(now(gain).clamp(-LOUDEST, LOUDEST) / 40.0);
            let [turn, amp, q] = numbers.aim([warped(now(at).clamp(10.0, rate * 0.45), rate), amp, now(q).clamp(0.1, 40.0)], len);
            on(out, len, |x| {
                let (turn, a, q) = (turn.next(), amp.next(), q.next());
                let (stage, [all, band, low]) = match shape {
                    Lift::Bell => {
                        let k = 1.0 / (q * a);
                        (Stage::new(turn, k), [1.0, k * (a * a - 1.0), 0.0])
                    }
                    Lift::Low => (Stage::new(turn / a.sqrt(), 1.0 / q), [1.0, (a - 1.0) / q, a * a - 1.0]),
                    Lift::High => (Stage::new(turn * a.sqrt(), 1.0 / q), [a * a, (1.0 - a) * a / q, 1.0 - a * a]),
                };
                [0, 1].map(|side| {
                    let [l, b, _] = sides[side].run(x[side], &stage);
                    all * x[side] + band * b + low * l
                })
            });
        }
        Node::Split { of, at } => {
            take(0, *of, out);
            let State::Split(own) = state else { return };
            let (splitter, above) = &mut **own;
            let mut freqs = [f64::INFINITY; split::MOST - 1];
            freqs[0] = now(at);
            splitter.set(freqs, SLOPE);
            for i in 0..len {
                let x = frame(out, i);
                let mut bands = [0.0; split::MOST];
                splitter.split(x[0], 0, 2, &mut bands);
                (out.l[i], above.l[i]) = (bands[0] as f32, bands[1] as f32);
                splitter.split(x[1], 1, 2, &mut bands);
                (out.r[i], above.r[i]) = (bands[0] as f32, bands[1] as f32);
            }
        }
        Node::Above { of } => {
            if let State::Split(own) = &before[*of].state {
                out.clone_from(&own.1);
            }
        }
        Node::Delay { time, .. } | Node::Round { time } => {
            let State::Line(line) = state else { return };
            // What it is late already is no part of the time.
            let (ready, least) = match node {
                Node::Delay { .. } => (stamps.gives[i] - stamps.takes[i], NEAREST),
                _ => (stamps.gives[i] - loop_stamp(plan, stamps, i), SLICE as f64 + NEAREST),
            };
            aim_line(line, time, &song, place, &now, ready as f64 / rate, least / rate);
            if let Node::Delay { of, .. } = node {
                take(0, *of, out);
                on(out, len, |x| {
                    line.run();
                    let heard = line.read([0.0; 2]);
                    line.write(x);
                    heard
                });
            } else {
                // What goes on it is known once this has been all the way round.
                on(out, len, |_| {
                    line.run();
                    let heard = line.read([0.0; 2]);
                    line.write([0.0; 2]);
                    heard
                });
            }
        }
        Node::Feedback { of, round, through, amount } => {
            let mut sent = Block::default();
            take(0, *of, &mut sent);
            take(1, *through, out);
            let [amount, ..] = numbers.aim([now(amount).clamp(0.0, 1.0)], len);
            if let State::Line(line) = &mut before[*round].state {
                for i in 0..len {
                    let (x, back, amount) = (frame(&sent, i), frame(out, i), amount.next());
                    // Bent only where it adds up past full scale, so it never runs away.
                    line.amend(len - i, [0, 1].map(|side| if back[side].is_finite() { x[side] + contain(back[side] * amount) } else { x[side] }));
                }
            }
        }
        Node::Effect(effect) => {
            take(0, effect.of, out);
            let mut key = Block::default();
            if let Some(from) = effect.key {
                take(1, from, &mut key);
            }
            let State::Effect(fx, params) = state else { return };
            for (param, value, times) in &effect.sets {
                let p = &effect.device.params[*param];
                params[*param] = ((now(value) * times) as f32).clamp(p.min, p.max);
            }
            fx.follow_bars(here.bars);
            fx.comes_late(late.max(0) as u32);
            fx.process_with(ctx, params, out, effect.key.map(|_| &key), &[]);
        }
        Node::Mix { of } => {
            let mut other = Block::default();
            take(0, of[0], out);
            for (k, from) in of.iter().enumerate().skip(1) {
                take(k, *from, &mut other);
                for i in 0..len {
                    out.l[i] += other.l[i];
                    out.r[i] += other.r[i];
                }
            }
        }
        Node::Osc { shape, table, pitch, unison, detune, spread, fm, depth, feedback, moved, .. } => {
            let State::Osc(osc) = state else { return };
            let mut by = Block::default();
            if let Some(from) = fm {
                take(0, *from, &mut by);
            }
            let to = sources::Aim { hz: now(pitch), detune: now(detune), spread: now(spread), depth: now(depth), feedback: now(feedback), moved: now(moved) };
            osc.run(*shape, *table, *unison, &to, fm.map(|_| &by), rate, voice.map_or(1, |v| v.faster), len, out);
        }
        Node::Sample { read, pitch, root, speed, from } => {
            let State::Sample(reading) = state else { return };
            let speed = now(speed) * tuned(pitch.as_ref().map(&now), root.as_ref().map(&now));
            reading.run(voice.and_then(|v| v.set), *read, now(from), speed, voice.is_some_and(|v| v.held), rate, len, out);
        }
        Node::Grains { read, pitch, root, speed, position, size, density, spray, jitter, unison, detune } => {
            let State::Grains(cloud) = state else { return };
            let settings = GrainSettings { size: now(size).clamp(1.0, 2000.0), density: now(density).clamp(0.1, 1000.0), spray: now(spray).clamp(0.0, 1.0), scan: 0.0, jitter: now(jitter), width: 0.7 };
            let speed = now(speed).clamp(-64.0, 64.0) * tuned(pitch.as_ref().map(&now), root.as_ref().map(&now));
            let to = sources::Drifting { settings, speed, position: now(position).clamp(0.0, 0.9999), unison: *unison, detune: now(detune) };
            cloud.run(voice.and_then(|v| v.set), *read, &to, rate, len, out);
        }
        Node::Struck { shape, pitch, decay, damping, position, hardness, bend } => {
            let State::Struck(struck) = state else { return };
            struck.run(&sources::strike(*shape, now(pitch), now(decay), now(damping), now(position), now(hardness), now(bend)), rate, len, out);
        }
        Node::Pluck { pitch, decay, damping, stiffness, position, hardness, driven } => {
            let State::Pluck(string) = state else { return };
            let mut by = Block::default();
            if let Some(from) = driven {
                take(0, *from, &mut by);
            }
            let to = sources::Strung { hz: now(pitch), decay: now(decay), damping: now(damping), stiffness: now(stiffness), position: now(position), hardness: now(hardness) };
            string.run(&to, driven.map(|_| &by), rate, len, out);
        }
        Node::Amp { of, envelope, by } => {
            take(0, *of, out);
            let level = played.envelopes.get(*envelope).copied().unwrap_or(0.0) * now(by).clamp(0.0, MOST_TIMES);
            // From nothing, however fast it rises.
            numbers.begun = true;
            let [gain, ..] = numbers.aim([level], len);
            on(out, len, |x| {
                let gain = gain.next();
                x.map(|x| x * gain)
            });
        }
        Node::Drive { of, amount } => {
            take(0, *of, out);
            let State::Drive(sides) = state else { return };
            let [amount, ..] = numbers.aim([now(amount).clamp(0.0, 1.0)], len);
            on(out, len, |x| {
                let amount = amount.next();
                [sides[0].run(x[0], amount), sides[1].run(x[1], amount)]
            });
        }
        Node::Fold { of, amount } => {
            take(0, *of, out);
            let State::Fold(before) = state else { return };
            let [gain, ..] = numbers.aim([1.0 + MOST_FOLDED * now(amount).clamp(0.0, 1.0)], len);
            on(out, len, |x| {
                let gain = gain.next();
                [0, 1].map(|side| fold_from(std::mem::replace(&mut before[side], x[side] * gain), x[side] * gain))
            });
        }
        Node::Stereo { left, right } => {
            let mut other = Block::default();
            take(0, *left, out);
            take(1, *right, &mut other);
            out.r = other.r;
        }
    }
    if out.l[..len].iter().chain(&out.r[..len]).any(|x| !x.is_finite()) {
        out.clear();
        // What a filter holds would stay broken.
        if let State::Filter(own) = state {
            own.1.iter_mut().for_each(FilterState::clear);
        } else if let State::Lift(sides) = state {
            *sides = Default::default();
        }
    }
}

/// When what comes round in part `i` is written on its line.
fn loop_stamp(plan: &Plan, stamps: &Stamps, i: usize) -> i64 {
    plan.nodes.iter().position(|n| matches!(n, Node::Feedback { round, .. } if *round == i)).map_or(0, |at| stamps.takes[at])
}

/// Sets how much later `line` is heard: `time`, and `ready` seconds more, but no less than `least`.
fn aim_line(line: &mut EchoLine, time: &Time, song: &Song, place: f64, now: &impl Fn(&Value) -> f64, ready: f64, least: f64) {
    match time {
        Time::Span(span) => {
            let beats = span.exactly(song, place);
            line.set(Some(beats), |beats| [(beats.unwrap_or(0.0) * seconds_per_beat(song.tempo)).min(LONGEST) + ready; 2].map(|s| s.max(least)));
        }
        Time::Milliseconds(ms) => {
            let most = if ms.still().is_some() { LONGEST } else { LONGEST_MOVING };
            let seconds = (now(ms) / 1000.0).clamp(0.0, most);
            line.set(None, |_| [(seconds + ready).max(least); 2]);
        }
    }
}

/// The device.
pub struct AudioScript {
    rate: f64,
    graph: Graph,
    /// Holds what comes out back where it would be sooner than it came in.
    line: DelayLine,
    /// The script there was before, for as many samples more as it rings out.
    leaving: Graph,
    leaves: usize,
    /// How many seconds it fades over at the end of that.
    falls: f64,
    /// How many samples of the fade over from it have gone by.
    faded: usize,
    bars: Bars,
    late: u32,
}

impl AudioScript {
    /// One that plays what came of a script, or lets the sound through where that is nothing.
    pub fn new(made: Arc<Made>, rate: f64) -> Self {
        let graph = Graph::new(made, rate);
        let line = plan(&graph.made).map_or(DelayLine::default(), |p| held(-graph.wiring.gives(p)));
        Self { rate, graph, line, leaving: Graph::empty(), leaves: 0, falls: FALLS, faded: usize::MAX, bars: Bars::with_room(SECTIONS), late: 0 }
    }
}

impl Effect for AudioScript {
    fn comes_late(&mut self, samples: u32) {
        self.late = samples;
    }

    fn follow_bars(&mut self, bars: &Bars) {
        self.bars.copy(bars);
    }

    fn rests(&self, _ctx: &Context, _params: &[f32], _samples: &[Option<Arc<crate::audio_data::AudioBuffer>>]) -> Option<super::rest::After> {
        let still = self.leaves == 0 && !self.graph.sounds() && self.faded >= (FADE * self.rate) as usize;
        still.then_some(super::rest::After { fed: RINGS + 2.0 * LONGEST, heard: LONGEST + 0.1 })
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        self.process_keyed(ctx, params, buf, None);
    }

    fn process_keyed(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, key: Option<&Block>) {
        let len = ctx.len;
        let knobs = &mut self.graph.wiring.knobs;
        let known = knobs.len().min(params.len());
        knobs[..known].copy_from_slice(&params[..known]);
        on(buf, len, |x| x.map(|x| if x.is_finite() { x } else { 0.0 }));
        let fade = (FADE * self.rate) as usize;
        let fading = self.faded < fade;
        // How much of the new one there is at each sample; the one before gets what is left of the sound.
        let part = |faded: usize, i: usize| ((faded + i) as f64 / fade as f64).min(1.0) as f32;
        let mut rest = Block::default();
        if self.leaves > 0 {
            let mut sent = buf.clone();
            for i in 0..len {
                let left = 1.0 - part(self.faded, i);
                sent.l[i] *= left;
                sent.r[i] *= left;
            }
            let here = Here { ctx, bars: &self.bars, late: self.late as i64, input: &sent, key, voice: None };
            if let Some(out) = self.leaving.run(&here) {
                rest.clone_from(out);
            }
            let falls = (self.falls * self.rate) as f32;
            for i in 0..len {
                let left = (self.leaves.saturating_sub(i) as f32 / falls).min(1.0);
                rest.l[i] *= left;
                rest.r[i] *= left;
            }
        }
        let here = Here { ctx, bars: &self.bars, late: self.late as i64, input: buf, key, voice: None };
        let out = self.graph.run(&here).cloned();
        if let Some(out) = out {
            *buf = out;
            self.line.process(buf, len);
        }
        if fading {
            for i in 0..len {
                let there = part(self.faded, i);
                buf.l[i] *= there;
                buf.r[i] *= there;
            }
        }
        if self.leaves > 0 {
            for i in 0..len {
                buf.l[i] += rest.l[i];
                buf.r[i] += rest.r[i];
            }
        }
        self.leaves = self.leaves.saturating_sub(len);
        self.faded = self.faded.saturating_add(len);
    }

    fn take_over(&mut self, before: &mut dyn Effect) {
        let Some(before) = before.audio_script().filter(|b| b.rate == self.rate) else { return };
        std::mem::swap(&mut self.leaving, &mut before.leaving);
        (self.leaves, self.falls, self.faded) = (before.leaves, before.falls, before.faded);
        if before.graph.same(&self.graph) {
            std::mem::swap(&mut self.graph.wiring.units, &mut before.graph.wiring.units);
            std::mem::swap(&mut self.line, &mut before.line);
        } else {
            // What sounds by itself would never have rung out.
            let rings = if before.graph.sounds() { (FADE, FADE) } else { (RINGS, FALLS) };
            (self.leaves, self.falls) = ((rings.0 * self.rate) as usize, rings.1);
            self.faded = 0;
            std::mem::swap(&mut self.leaving, &mut before.graph);
        }
    }

    fn audio_script(&mut self) -> Option<&mut AudioScript> {
        Some(self)
    }
}

/// The processor of an Audio Script that plays `script`.
pub fn processor(script: &Arc<str>, rate: f32) -> Processor {
    Processor::Effect(Box::new(AudioScript::new(Language::Sound.make(script), rate as f64)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Groove;

    const RATE: f64 = 48000.0;

    fn made(script: &str) -> Arc<Made> {
        let made = Language::Sound.make(&script.into());
        assert!(made.is_ok(), "{script}: {made:#?}");
        made
    }

    fn late(script: &str) -> usize {
        made(script).as_ref().as_ref().unwrap().sound().unwrap().latency(RATE as f32) as usize
    }

    /// `fx` on `input` from `from` samples into a song at 120 beats a minute, listening to `key`.
    fn play_on(fx: &mut AudioScript, input: &[[f32; 2]], key: Option<&[[f32; 2]]>, knobs: &[f32], from: usize) -> Vec<[f32; 2]> {
        let mut out = Vec::new();
        let beats = 2.0 / RATE;
        fx.follow_bars(&Bars::new(&[]));
        for (n, chunk) in input.chunks(SLICE).enumerate() {
            let at = from + n * SLICE;
            let block = |from: &[[f32; 2]]| {
                let mut block = Block::default();
                from.iter().enumerate().for_each(|(i, x)| (block.l[i], block.r[i]) = (x[0], x[1]));
                block
            };
            let ctx = Context { sample_rate: RATE as f32, beat: at as f64 * beats, position: at as f64 * beats, beats_per_sample: beats, behind: 0.0, len: chunk.len(), tempo: 120.0, playing: true, frame: at as u64, scale: 0, swing: Groove::default(), oversample: 4 };
            let mut buf = block(chunk);
            let key = key.map(|k| block(&k[n * SLICE..(n * SLICE + chunk.len()).min(k.len())]));
            fx.process_keyed(&ctx, knobs, &mut buf, key.as_ref());
            out.extend((0..chunk.len()).map(|i| [buf.l[i], buf.r[i]]));
        }
        out
    }

    fn play(script: &str, input: &[[f32; 2]]) -> Vec<[f32; 2]> {
        play_on(&mut AudioScript::new(made(script), RATE), input, None, &[], 0)
    }

    fn noise(len: usize, loud: f32) -> Vec<[f32; 2]> {
        let mut seed = 77;
        (0..len).map(|_| [white(&mut seed) as f32 * loud, white(&mut seed) as f32 * loud]).collect()
    }

    fn click(len: usize, at: usize) -> Vec<[f32; 2]> {
        (0..len).map(|i| [if i == at { 0.5 } else { 0.0 }; 2]).collect()
    }

    fn power(x: &[[f32; 2]]) -> f64 {
        x.iter().map(|x| (x[0] as f64).powi(2) + (x[1] as f64).powi(2)).sum::<f64>() / x.len() as f64
    }

    /// Where the loudest sample from `from` to `to` is.
    fn peak(x: &[[f32; 2]], from: usize, to: usize) -> usize {
        (from..to).max_by(|a, b| x[*a][0].abs().total_cmp(&x[*b][0].abs())).unwrap()
    }

    /// What is done in every way there is that takes time, each so gently that the sound stays what it
    /// was, or nearly.
    const LATE: [&str; 9] = [
        "input",
        "input:limit { gain = 0 }",
        "input:saturate { drive = -12, colour = Colour.Console }",
        "input:distort { drive = 0, tone = 20000 }",
        "input:shift(0)",
        "input:punch {}",
        "input:pitch { by = 0 }",
        "input:pitch { by = 0, mode = Pitching.Voice }",
        "input:pitch { by = 0, mode = Pitching.Grain }",
    ];

    #[test]
    fn each_is_as_late_as_it_says() {
        let input = noise(48000, 0.02);
        for way in LATE {
            let script = format!("return {way}");
            let (out, says) = (play(&script, &input), late(&script));
            let alike = |lag: usize| (24000..40000).map(|i| (out[i][0] * input[i - lag][0]) as f64).sum::<f64>();
            let is = (0..12000).max_by(|a, b| alike(*a).total_cmp(&alike(*b))).unwrap();
            // A shifter turns each frequency by another bit, as late as it is on the whole.
            let near = if way.contains("shift") { 2 } else { 1 };
            assert!(is.abs_diff(says) <= near, "{way} is {is} samples late and says {says}");
        }
        assert_eq!(late("return input:lowpass { cutoff = 500 }:gain(-6):pan(1)"), 0);
    }

    #[test]
    fn what_is_put_together_is_in_step_whatever_is_done_to_each() {
        // What takes time and changes nothing leaves nothing beside the sound turned over.
        let input = noise(24000, 0.02);
        let whole = power(&input[12000..20000]);
        for script in [
            "return mix { input:limit { gain = 0 }, input:invert() }",
            "return mix { input:invert(), input:limit { gain = 0 } }",
            "local late = input:limit { gain = 0 }\nreturn mix { late:limit { gain = 0 }, input:level(-0.5), late:level(-0.5) }",
            "return input:limit { gain = 0 }:limit { gain = 0 }:blend(input:invert(), 0.5)",
            "local both = input:limit { gain = 0 }\nreturn mix { stereo { left = both, right = input }, input:invert() }",
        ] {
            let left = power(&play(script, &input)[12000..20000]);
            assert!(left < whole * 1e-4, "{script}: {:.1} dB", 10.0 * (left / whole).log10());
        }
        // As late as the slowest way, not as all of them.
        let [one, pitch] = ["return input:limit {}", "return input:pitch { by = 0 }"].map(late);
        assert!(one > 0 && pitch > one);
        assert_eq!(late("return mix { input, input:limit {}, input:pitch { by = 0 }:limit {} }"), one + pitch);
        // And of what isn't heard nothing.
        assert_eq!(late("local unheard = input:pitch { by = 0 }\nreturn input"), 0);
    }

    #[test]
    fn echoes_fall_on_the_beat_whatever_is_done_on_the_way() {
        // An eighth is a quarter of a second at 120 beats a minute.
        let every = 12000;
        for (way, most) in [("loop", 1), ("loop:limit { gain = 0 }", 1), ("loop:saturate { drive = 0 }:limit {}", 2), ("mix { loop, input:level(0):pitch { by = 0 } }", 1), ("loop:pitch { by = 0, mode = Pitching.Grain }", 400)] {
            for first in ["input", "input:limit { gain = 0 }"] {
                let script = format!("local dry = {first}\nreturn dry:feedback {{ time = Length.Eighth, amount = 0.7, through = function(loop) return {way} end }}");
                let (says, out) = (late(&script), play(&script, &click(60000, 1000)));
                for echo in 1..4 {
                    let due = 1000 + says + echo * every;
                    let is = peak(&out, due - 3000, due + 3000);
                    assert!(is.abs_diff(due) <= most, "{first}, {way}: echo {echo} is {} samples off", is as i64 - due as i64);
                }
                assert!(power(&out[..12000]) < 1e-9, "{way}: the sound itself is not in it");
            }
        }
        // Put beside the sound it is an echo of, both are where they belong.
        let script = "return mix { input, input:feedback { time = milliseconds(100), amount = 0.5, through = function(loop) return loop:limit { gain = 0 } end } }";
        let out = play(script, &click(20000, 1000));
        let says = late(script);
        assert_eq!([peak(&out, 0, 3000), peak(&out, 4000, 7500)], [1000 + says, 5800 + says]);
        // A loop in a loop.
        let script = "return input:feedback { time = Length.Eighth, amount = 0.5, through = function(loop) return mix { loop, loop:limit {}:feedback { time = milliseconds(50), amount = 0.3 } } end }";
        let (out, says) = (play(script, &click(40000, 1000)), late(script));
        assert!([13000, 15400].into_iter().all(|due| peak(&out, due + says - 200, due + says + 200).abs_diff(due + says) <= 1));
    }

    #[test]
    fn a_delay_is_as_long_as_it_says() {
        for (time, samples) in [("milliseconds(100)", 4800), ("Length.Sixteenth", 6000), ("10", 480), ("0.1", 5), ("0", 0), ("knob('Time', { max = 20, default = 10, unit = Unit.Milliseconds })", 480)] {
            let script = format!("return input:delay {{ time = {time} }}");
            let out = play_on(&mut AudioScript::new(made(&script), RATE), &click(12000, 1000), None, &[10.0], 0);
            assert!(peak(&out, 0, 12000).abs_diff(1000 + samples + late(&script)) <= 1, "{time}: {}", peak(&out, 0, 12000));
        }
        // So one by nothing is nothing beside the sound.
        let input = noise(6000, 0.1);
        assert!(power(&play("return mix { input:delay { time = 0 }, input:invert() }", &input)[1000..]) < 1e-9);
    }

    #[test]
    fn what_follows_a_sound_and_the_song_is_in_step_too() {
        let mut input = vec![[0.0f32; 2]; 48000];
        input[20000..30000].fill([0.5; 2]);
        // Opened by the sound itself, a quick envelope is there with it, late as it is.
        let script = "return input:limit { gain = 0 }:pitch { by = 0 }:when(input:envelope { attack = 0, release = 1 }:above(0.2))";
        let (out, says) = (play(script, &input), late(script));
        let there = play("return input:limit { gain = 0 }:pitch { by = 0 }", &input);
        for i in 20000 + says + SLICE..30000 + says {
            assert!((out[i][0] - there[i][0]).abs() < 1e-3, "{i}");
        }
        assert!(power(&out[..20000 + says - SLICE]) < 1e-12);
        // One that hears what is later than what it moves has that wait for it.
        let slow = "return input:when(input:pitch { by = 0 }:envelope { attack = 0 }:above(0.2))";
        assert_eq!(late(slow), late("return input:pitch { by = 0 }"));
        // Steps of the song fall where the sound is that was played then: an eighth on, an eighth off.
        let steps = "return input:pitch { by = 0 }:limit {}:level(sequence { step = Length.Eighth, values = { 1, 0 } })";
        let (out, says) = (play(steps, &noise(48000, 0.1)), late(steps));
        for (from, loud) in [(12000, false), (24000, true)] {
            let heard = power(&out[from + says + SLICE..from + says + 11900]);
            assert_eq!(heard > 1e-6, loud, "{from}: {heard}");
        }
    }

    #[test]
    fn it_listens_to_another_sound() {
        let script = "return input:compress { key = sidechain, threshold = -30, ratio = 20, attack = 1 }";
        let input = noise(24000, 0.1);
        let mut fx = AudioScript::new(made(script), RATE);
        let quiet = power(&play_on(&mut fx, &input, Some(&vec![[0.0; 2]; 24000]), &[], 0)[12000..]);
        let loud = power(&play_on(&mut fx, &input, Some(&vec![[0.9; 2]; 24000]), &[], 0)[12000..]);
        assert!(loud < quiet * 0.05, "{loud} {quiet}");
        // None picked, it is silence.
        assert_eq!(power(&play("return sidechain", &input)), 0.0);
    }

    #[test]
    fn its_own_parts_do_what_they_say() {
        let hum = |hz: f64| (0..24000).map(|i| [(i as f64 / RATE * hz * std::f64::consts::TAU).sin() as f32 * 0.25; 2]).collect::<Vec<_>>();
        let gain = |script: &str, hz: f64| 10.0 * (power(&play(script, &hum(hz))[12000..]) / power(&hum(hz)[12000..])).log10();
        for (script, hz, db) in [
            ("return input:gain(-6)", 440.0, -6.0),
            ("return input:level(0.5)", 440.0, -6.0),
            ("return input:bell { at = 1000, gain = 9 }", 1000.0, 9.0),
            ("return input:bell { at = 1000, gain = 9 }", 50.0, 0.0),
            ("return input:lowShelf { at = 300, gain = -12 }", 30.0, -12.0),
            ("return input:lowShelf { at = 300, gain = -12 }", 8000.0, 0.0),
            ("return input:highShelf { at = 2000, gain = 6 }", 15000.0, 6.0),
            ("return input:highShelf { at = 2000, gain = 6 }", 100.0, 0.0),
            ("return input:lowpass { cutoff = 1000 }", 1000.0, -6.0),
            ("return input:lowpass { cutoff = 1000 }", 50.0, 0.0),
            ("local low, high = input:split(500)\nreturn mix { low, high }", 500.0, 0.0),
            ("local low = input:split(500)\nreturn low", 100.0, 0.0),
            ("local _, high = input:split(500)\nreturn high", 4000.0, 0.0),
            ("return mix { input:mid(), input:side() }", 300.0, 0.0),
            ("return tone { pitch = 440 }:gain(-12)", 440.0, 0.0),
        ] {
            let is = gain(script, hz);
            assert!((is - db).abs() < 0.35, "{script} at {hz} Hz: {is:.2} dB, not {db}");
        }
        assert!(gain("local low = input:split(500)\nreturn low", 4000.0) < -60.0);
        assert!(gain("return input:side()", 440.0) < -100.0);
    }

    #[test]
    fn a_loop_never_runs_away() {
        let script = "return input:feedback { time = milliseconds(20), amount = 1, through = function(loop) return loop:gain(12) end }";
        let mut input = noise(96000, 0.5);
        input[500] = [f32::NAN; 2];
        assert!(play(script, &input).iter().flatten().all(|x| x.is_finite() && x.abs() < 10.0));
    }

    #[test]
    fn another_script_takes_over_without_a_break() {
        let hum: Vec<[f32; 2]> = (0..48000).map(|i| [(i as f64 / RATE * 220.0 * std::f64::consts::TAU).sin() as f32 * 0.25; 2]).collect();
        let jump = |x: &[[f32; 2]]| x.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
        let usual = jump(&hum);
        let change = |from: &str, to: &str, first: &[[f32; 2]], then: &[[f32; 2]]| {
            let mut before = AudioScript::new(made(from), RATE);
            let mut out = play_on(&mut before, first, None, &[], 0);
            let mut after = AudioScript::new(made(to), RATE);
            after.take_over(&mut before);
            out.extend(play_on(&mut after, then, None, &[], first.len()));
            out
        };
        let [first, then] = [&hum[..24000], &hum[24000..]];
        for (from, to) in [("return input", "return input:gain(-6)"), ("return input:gain(-3)", "return input:gain(-20)"), ("return input:lowpass { cutoff = 300 }", "return input:highpass { cutoff = 300 }")] {
            let out = change(from, to, first, then);
            assert!(jump(&out[23900..]) < usual * 1.5, "{from} to {to}: {} {usual}", jump(&out[23900..]));
        }
        // Echoes ring on: with another number in the same loop, and out of the one that was there.
        let echo = |amount: f64, more: &str| format!("return input:feedback {{ time = milliseconds(200), amount = {amount} }}{more}");
        let silence = vec![[0.0; 2]; 24000];
        for to in [echo(0.6, ""), echo(0.5, ":gain(-1):pan(0.1)"), "return input".into()] {
            let out = change(&echo(0.5, ""), &to, &noise(24000, 0.2), &silence);
            assert!(power(&out[26000..32000]) > 1e-4, "{to}");
        }
    }

    /// Each preset, over a loop that goes on and stops: heard, no louder than it should be, and over
    /// some time after.
    #[test]
    fn every_built_in_one_plays() {
        let presets = crate::presets::built_in("Audio Script");
        assert!(presets.len() >= 10);
        // A chord struck on each beat for two seconds, then nothing.
        let chord: Vec<[f32; 2]> = (0..384000).map(|i| {
            let (t, since) = (i as f64 / RATE, (i % 24000) as f64 / RATE);
            let saw = |hz: f64| (t * hz).fract() * 2.0 - 1.0;
            let x = if i < 96000 { (saw(110.0) + saw(220.7) + saw(329.0)) * 0.1 * (-since * 4.0).exp() } else { 0.0 };
            [x as f32, (x * 0.8) as f32]
        }).collect();
        let started = std::time::Instant::now();
        for preset in &presets {
            let script = preset.script.as_ref().unwrap();
            assert_eq!(script.language, Language::Sound);
            let knobs: Vec<f32> = script.params().iter().map(|p| p.denormalize(p.value)).collect();
            let hears = script.text.contains("sidechain");
            let mut fx = AudioScript::new(made(&script.text), RATE);
            let out = play_on(&mut fx, &chord, hears.then_some(&chord[..]), &knobs, 0);
            let db = |x: f64| 10.0 * x.max(1e-20).log10();
            let (on, tail) = (db(power(&out[24000..96000]) / power(&chord[24000..96000])), db(power(&out[340000..])));
            let top = out.iter().flatten().fold(0.0f32, |m, x| m.max(x.abs()));
            println!("{:20} {on:6.1} dB, at most {top:.2}, {tail:6.1} dB after 5 s, {} late", preset.name, late(&script.text));
            assert!((-9.0..6.0).contains(&on) && top < 1.0, "{}: {on:.1} dB, {top}", preset.name);
            assert!(tail < if script.text.contains("noise") { -40.0 } else { -45.0 }, "{}: {tail:.1} dB left", preset.name);
        }
        println!("{:.1} % of the time each", started.elapsed().as_secs_f64() / presets.len() as f64 / 8.0 * 100.0);
    }

    /// How much of the time there is a block takes, for a script with a lot in it: run by hand.
    #[test]
    #[ignore]
    fn how_long_it_takes() {
        let script = "local wet = input:reverb {}\nlocal low, high = input:split(200)\nreturn mix { low:saturate {}, high:compress {}:chorus {}, wet, input:feedback { time = Length.Eighth, amount = 0.5, through = function(l) return l:lowpass { cutoff = 3000 }:saturate {} end } }";
        let input = noise(480000, 0.1);
        let mut fx = AudioScript::new(made(script), RATE);
        let start = std::time::Instant::now();
        play_on(&mut fx, &input, None, &[], 0);
        println!("{:.2} % of the time", start.elapsed().as_secs_f64() / 10.0 * 100.0);
    }
}
