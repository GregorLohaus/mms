//! The rotary speaker: what is above the crossover comes out of a horn, what is below it through a
//! drum, each turning on its own motor (`Rotors`) in a wooden cabinet (`Cabinet`) before two
//! microphones. Where a mouth is round its turn sets how far it is from a microphone, so how late the
//! microphone hears it (the pitch goes up as it comes nearer and down as it leaves), how loud, and,
//! facing away, how dull; the horn is heard off the cabinet's walls too. The Rotary effect is one with
//! a tube amplifier before it and a dry side; the Organ plays through one.
//!
//! Where the rotors are comes from the song: at a steady speed they are where that speed would have
//! brought them since it began, so a part sounds the same each time it is played and as it renders.
//! Changing speed, they run up or down as their motors and weights let them, and are where the song has
//! them again once they are there.

use std::f64::consts::{PI, TAU};

use super::dsp::{Biquad, Block, Context, Effect, Glides, SLICE, db_to_gain, param, peak};
use super::oversample::hermite;
use super::shaping::{self, Held, Shape, Shaper};
use super::split::Splitter;
use crate::model::rotary as r;
use crate::model::split::MOST;

/// How fast sound goes, in metres a second.
const SOUND: f64 = 343.0;
/// How long the rotors' speeds take to get most of the way to another, in seconds: the horn's and the
/// drum's, faster and slower. The horn is up in about a second; the drum, heavy and on a slack belt,
/// takes five.
const RUN_UP: [[f64; 2]; 2] = [[0.3, 0.33], [1.8, 1.6]];
/// How late the cabinet's sound is, in samples: how far each side of where it is a delay line's read
/// reaches.
pub const LATENCY: usize = 16;
/// How long the microphones and the balance take to settle where they are moved to, in seconds: moved
/// at once, they would bend the pitch.
const SETTLE: f64 = 0.03;
/// Quieter than this for this long, in seconds, the rotors go where the song has them without a run.
const SILENT: f64 = 1e-4;
const QUIET: f64 = 0.3;

/// A rotor on its way from one speed to another.
#[derive(Clone, Copy)]
struct Run {
    /// Where it was as it set off, in turns, the speed it had, in turns a second, and the one it is to
    /// have.
    start: f64,
    from: f64,
    to: f64,
    /// How long its speed takes to follow, and how long ago it set off, in seconds.
    follow: f64,
    gone: f64,
    /// How far it has to go besides, in turns, to end up where the song has it, and over how many
    /// seconds it goes there.
    besides: f64,
    over: f64,
}

impl Run {
    /// From `start` at speed `from` to speed `to`, `seconds` into the song.
    fn new(start: f64, from: f64, to: f64, follow: f64, seconds: f64) -> Self {
        let short = (to * seconds - start - (from - to) * follow).rem_euclid(1.0);
        // The nearer way round, unless it is to stop: a brake doesn't turn it back.
        let besides = if to > 0.0 && short > 0.5 { short - 1.0 } else { short };
        // Gently: never more than a third faster or slower for it.
        let over = (3.0 * follow).max(1.5 * besides.abs() / (0.33 * from.max(to).max(0.2)));
        Self { start, from, to, follow, gone: 0.0, besides, over }
    }

    fn turn(&self) -> f64 {
        let x = (self.gone / self.over).min(1.0);
        self.start + self.to * self.gone + (self.from - self.to) * self.follow * (1.0 - (-self.gone / self.follow).exp()) + self.besides * x * x * (3.0 - 2.0 * x)
    }

    fn speed(&self) -> f64 {
        let x = (self.gone / self.over).min(1.0);
        self.to + (self.from - self.to) * (-self.gone / self.follow).exp() + self.besides * 6.0 * x * (1.0 - x) / self.over
    }

    /// Whether it is where the song has it, as good as.
    fn over(&self) -> bool {
        self.gone > self.over && (self.from - self.to).abs() * self.follow * (-self.gone / self.follow).exp() < 1e-7
    }
}

/// One rotor: where it is round its turn, the speed it is asked for, and how it gets there while it
/// doesn't have it.
#[derive(Clone, Copy, Default)]
struct Rotor {
    turn: f64,
    speed: f64,
    run: Option<Run>,
}

/// Where in the song a block falls, for what turns with it all along: a rotor, an organ's wheels.
#[derive(Clone, Copy, Default)]
pub struct Clock {
    /// Where the next block should start, in seconds; none before the first.
    next: Option<f64>,
}

impl Clock {
    /// Where the block starts, in seconds of the song, and whether that isn't where the last one ended:
    /// the song was jumped in, or its tempo changed, or this is the first.
    pub fn tick(&mut self, ctx: &Context) -> (f64, bool) {
        let song = crate::model::beats_to_seconds(ctx.beat, ctx.tempo);
        // Where the beat stands still, time goes on without it.
        let seconds = if ctx.beats_per_sample > 0.0 { song } else { self.next.unwrap_or(song) };
        let jumped = self.next.is_none_or(|next| (next - seconds).abs() > 1e-4);
        self.next = Some(seconds + ctx.len as f64 / ctx.sample_rate as f64);
        (seconds, jumped)
    }
}

/// The horn's motor and the drum's.
#[derive(Clone, Copy, Default)]
pub struct Rotors {
    each: [Rotor; 2],
    clock: Clock,
    begun: bool,
}

impl Rotors {
    /// Turns them through a block: where the horn and the drum are at its start and its end, in turns (a
    /// whole one facing the microphones), asked to turn at `speeds`, changing speed in `run_up` of the
    /// time a real cabinet's take. While it is `quiet` nobody hears where they are, so where the song
    /// jumps they are at once where it has them.
    pub fn turn(&mut self, ctx: &Context, speeds: [f64; 2], run_up: f64, quiet: bool) -> [[f64; 2]; 2] {
        let (seconds, jumped) = self.clock.tick(ctx);
        let length = ctx.len as f64 / ctx.sample_rate as f64;
        let first = !std::mem::replace(&mut self.begun, true);
        let mut turns = [[0.0; 2]; 2];
        for (k, (rotor, speed)) in self.each.iter_mut().zip(speeds).enumerate() {
            if first || (jumped && quiet) {
                *rotor = Rotor { speed, ..Rotor::default() };
            } else if jumped || speed != rotor.speed {
                let from = rotor.run.map_or(rotor.speed, |run| run.speed());
                let [faster, slower] = RUN_UP[k];
                let follow = (if speed > from { faster } else { slower } * run_up).max(0.01);
                rotor.run = Some(Run::new(rotor.turn.rem_euclid(1.0), from, speed, follow, seconds));
                rotor.speed = speed;
            }
            turns[k] = match &mut rotor.run {
                Some(run) => {
                    let start = run.turn();
                    run.gone += length;
                    [start, run.turn()]
                }
                None => [speed * seconds, speed * (seconds + length)],
            };
            rotor.turn = turns[k][1];
            if rotor.run.is_some_and(|run| run.over()) {
                rotor.run = None;
            }
        }
        turns
    }
}

/// A delay line read between its samples.
struct Line {
    samples: Vec<f64>,
    at: usize,
}

impl Line {
    /// One holding `reach` samples and what reading them takes.
    fn new(reach: f64) -> Self {
        // A power of two, so a place in it is found by masking.
        Self { samples: vec![0.0; (reach as usize + 2 * LATENCY + 8).next_power_of_two()], at: 0 }
    }

    fn write(&mut self, x: f64) {
        self.at = (self.at + 1) & (self.samples.len() - 1);
        self.samples[self.at] = x;
    }

    /// What went in `late` samples ago (at least `LATENCY`), read as clips are, its top end whole.
    fn read(&self, late: f64) -> f64 {
        let mask = self.samples.len() - 1;
        super::stretch::sinc((self.at + mask + 1) as f64 - late, 1.0, |k| [self.samples[k as usize & mask], 0.0])[0]
    }

    /// The same read quicker, for a sound with no top end.
    fn glance(&self, late: f64) -> f64 {
        let mask = self.samples.len() - 1;
        let place = (self.at + mask + 1) as f64 - late;
        let (whole, part) = (place as usize, place.fract());
        let back = |k: usize| self.samples[(whole + k) & mask];
        hermite(back(mask), back(0), back(1), back(2), part)
    }
}

/// Where a microphone stands, in metres in front of the axis (x) and to the left of it (y).
type Place = [f64; 2];

/// How a rotor's mouth is heard at a microphone: how far off it is, and how much it faces it, from 1
/// straight at it to 0 away.
fn heard(mic: Place, radius: f64, [cos, sin]: [f64; 2]) -> (f64, f64) {
    let along = mic[0] * cos + mic[1] * sin;
    let far = (mic[0] * mic[0] + mic[1] * mic[1] + radius * (radius - 2.0 * along)).max(1e-6).sqrt();
    (far, 0.5 + 0.5 * (along - radius) / far)
}

/// How much louder the horn and the drum are made for a sound to come out of the cabinet about as loud
/// as it goes in: what they lose facing away.
const LOUD: [f64; 2] = [1.4, 1.15];
/// Where the horn starts to beam rather than fill the room, and the drum, in Hz.
const BEAMS: [f64; 2] = [2200.0, 220.0];
/// The back wall and the side wall nearest each microphone, in metres from the axis; how loud each
/// gives back the horn, and where the wood starts to swallow it, in Hz.
const WALLS: [f64; 2] = [0.24, 0.36];
const GIVES: [f64; 2] = [0.42, 0.3];
const WOOD: f64 = 3000.0;

/// How the cabinet is set: how loud the horn and the drum are, and where the left microphone stands.
#[derive(Clone, Copy)]
struct Setting {
    loud: [f64; 2],
    mic: Place,
    /// How far from the axis it is.
    far: f64,
}

/// The cabinet: a mono sound in, what the two microphones hear of it out, `LATENCY` samples late.
pub struct Cabinet {
    rotors: Rotors,
    splitter: Splitter,
    /// The horn's top end, for each half of its filter, and what it is set for.
    tone: [Biquad; 2],
    tuned: f64,
    horn: Line,
    /// What the walls give back of the horn.
    walls: Line,
    wood: f64,
    drum: Line,
    /// What each microphone hears of the horn and of the drum below where they beam.
    round: [[f64; 2]; 2],
    /// How it is set, as it settles; none before the first block.
    set: Option<Setting>,
    /// Where the rotors are at the last block's end, in turns.
    turns: [f64; 2],
    /// How long nothing loud enough to hear has come in, in seconds.
    quiet: f64,
}

impl Cabinet {
    pub fn new(rate: f64) -> Self {
        let farthest = 2.0 * (WALLS[1].max(WALLS[0]) + r::HORN_RADIUS) + 0.1;
        let reach = farthest / SOUND * rate;
        Self {
            rotors: Rotors::default(),
            splitter: Splitter::new(rate),
            tone: [Biquad::default(); 2],
            tuned: f64::NAN,
            horn: Line::new(reach),
            walls: Line::new(reach),
            wood: 0.0,
            drum: Line::new(reach),
            round: [[0.0; 2]; 2],
            set: None,
            turns: [0.0; 2],
            quiet: f64::INFINITY,
        }
    }

    /// Where the horn and the drum are round their turns, from 0 (facing the microphones) to 1.
    pub fn turns(&self) -> [f32; 2] {
        self.turns.map(|t| t.rem_euclid(1.0) as f32)
    }

    /// Turns the rotors through a block, which is all there is to do in one with nothing to hear
    /// (`sounds` says whether there is): where they are at its start and its end.
    pub fn turn(&mut self, ctx: &Context, params: &[f32], sounds: bool) -> [[f64; 2]; 2] {
        let speeds = r::rates(param(params, r::SPEED, 1.0).round() as usize, param(params, r::SLOW, 0.8), param(params, r::FAST, 6.67));
        let turns = self.rotors.turn(ctx, speeds, param(params, r::RUN_UP, 100.0) / 100.0, self.quiet > QUIET);
        self.turns = turns.map(|[_, end]| end);
        self.quiet = if sounds { 0.0 } else { self.quiet + ctx.len as f64 / ctx.sample_rate as f64 };
        turns
    }

    /// Plays the block's `sound` through it into `out`, set by `params`, which start with the
    /// cabinet's own (`model::rotary`).
    pub fn run(&mut self, ctx: &Context, params: &[f32], sound: &[f64], out: &mut [[f64; SLICE]; 2]) {
        let rate = ctx.sample_rate as f64;
        let n = ctx.len;
        let turns = self.turn(ctx, params, sound[..n].iter().any(|x| x.abs() > SILENT));
        self.splitter.set(std::array::from_fn(|k| if k == 0 { param(params, r::CROSSOVER, 800.0) } else { f64::INFINITY }), 0);
        let tone = param(params, r::TONE, 9000.0);
        if tone != self.tuned {
            self.tuned = tone;
            // A fourth-order Butterworth's two halves.
            for (half, q) in self.tone.iter_mut().zip([0.541_196_1, 1.306_563]) {
                half.lowpass_q(tone, q, rate);
            }
        }
        let balance = param(params, r::BALANCE, 0.0) / 100.0;
        let far = r::CABINET + param(params, r::DISTANCE, 30.0) / 100.0;
        let (sin, cos) = (param(params, r::SPREAD, 120.0) * PI / 360.0).sin_cos();
        // The nearer it is, the more the horn's coming close stands out over its average: held to that.
        let near = |radius: f64| (1.0 - (radius / far) * (radius / far)).sqrt();
        let to = Setting {
            loud: [LOUD[0] * (1.0 + balance).min(1.0) * near(r::HORN_RADIUS), LOUD[1] * (1.0 - balance).min(1.0) * near(r::DRUM_RADIUS)],
            mic: [far * cos, far * sin],
            far,
        };
        let from = self.set.unwrap_or(to);
        let settled = 1.0 - (-(n as f64) / (SETTLE * rate)).exp();
        let toward = |from: f64, to: f64, part: f64| from + (to - from) * part;
        let place = |part: f64| Setting {
            loud: std::array::from_fn(|k| toward(from.loud[k], to.loud[k], part)),
            mic: std::array::from_fn(|k| toward(from.mic[k], to.mic[k], part)),
            far: toward(from.far, to.far, part),
        };
        self.set = Some(place(settled));
        let samples = rate / SOUND;
        let follow = BEAMS.map(|hz| 1.0 - (-TAU * hz / rate).exp());
        let wood = 1.0 - (-TAU * WOOD / rate).exp();
        // Each rotor's direction, turned on a step a sample; the drum turns the other way.
        let mut facing: [[f64; 2]; 2] = std::array::from_fn(|k| {
            let (sin, cos) = (TAU * turns[k][0] * if k == 0 { 1.0 } else { -1.0 }).sin_cos();
            [cos, sin]
        });
        let step: [[f64; 2]; 2] = std::array::from_fn(|k| {
            let (sin, cos) = (TAU * (turns[k][1] - turns[k][0]) / n as f64 * if k == 0 { 1.0 } else { -1.0 }).sin_cos();
            [cos, sin]
        });
        for i in 0..n {
            let mut bands = [0.0; MOST];
            self.splitter.split(sound[i], 0, 2, &mut bands);
            let high = self.tone.iter_mut().fold(bands[1], |x, half| half.run(x, 0));
            self.wood += (high - self.wood) * wood;
            self.horn.write(high);
            self.walls.write(self.wood);
            self.drum.write(bands[0]);
            let set = place(settled * (i + 1) as f64 / n as f64);
            let [horn, drum] = facing;
            for (side, out) in out.iter_mut().enumerate() {
                let y = if side == 0 { set.mic[1] } else { -set.mic[1] };
                let mic = [set.mic[0], y];
                // As late as the way to it, less the way at the horn's nearest.
                let late = |far: f64| LATENCY as f64 + ((far - set.far + r::HORN_RADIUS) * samples).max(0.0);
                let (far, faces) = heard(mic, r::HORN_RADIUS, horn);
                let x = self.horn.read(late(far));
                let round = &mut self.round[side];
                round[0] += (x - round[0]) * follow[0];
                let direct = (round[0] * (0.5 + 0.5 * faces) + (x - round[0]) * (0.06 + 0.94 * faces * faces)) * set.far / far;
                // Off a wall it is heard as another horn as far behind it, turning the other way.
                let behind = heard([-2.0 * WALLS[0] - mic[0], mic[1]], r::HORN_RADIUS, horn);
                let beside = heard([mic[0], (2.0 * WALLS[1]).copysign(if side == 0 { 1.0 } else { -1.0 }) - mic[1]], r::HORN_RADIUS, horn);
                let given: f64 = [behind, beside].into_iter().zip(GIVES).map(|((far, faces), gives)| self.walls.glance(late(far)) * (0.25 + 0.75 * faces) * gives * set.far / far).sum();
                let (far, faces) = heard(mic, r::DRUM_RADIUS, drum);
                let x = self.drum.glance(late(far));
                round[1] += (x - round[1]) * follow[1];
                // The lowest fill the box and come out of all of it, wherever the drum is.
                let low = round[1] + (x - round[1]) * (0.3 + 0.7 * faces) * set.far / far;
                out[i] = (direct + given) * set.loud[0] + low * set.loud[1];
            }
            for (facing, step) in facing.iter_mut().zip(step) {
                *facing = [facing[0] * step[0] - facing[1] * step[1], facing[1] * step[0] + facing[0] * step[1]];
            }
        }
    }
}

/// A tube amplifier's shape driven by `db`, and what brings a sound of an ordinary level (some 20 dB
/// under full scale on average) back to it.
pub fn amplifier(db: f64) -> (Shape, f64) {
    let drive = db_to_gain(db);
    let level = drive * 0.1;
    (Shape::along(&shaping::TRIODE, drive, -0.12), (1.0 + level * level).sqrt() / drive)
}

/// How late the Rotary's sound is: through its amplifier and its cabinet.
pub const EFFECT_LATENCY: usize = shaping::LATENCY + LATENCY;

pub struct Rotary {
    amplifier: Shaper,
    cabinet: Cabinet,
    dry: Held<EFFECT_LATENCY>,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Rotary {
    pub fn new(rate: f64) -> Self {
        Self { amplifier: Shaper::default(), cabinet: Cabinet::new(rate), dry: Held::default(), glides: Glides::new(), last: None }
    }
}

impl Effect for Rotary {
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let n = ctx.len;
        let input = peak(buf, n);
        let glide = self.glides.begin(params, n);
        let amplifiers: [(Shape, f64); SLICE] = if glide.moved([r::DRIVE]) { std::array::from_fn(|i| amplifier(glide.at(r::DRIVE, i, 6.0))) } else { [amplifier(param(params, r::DRIVE, 6.0)); SLICE] };
        let mut sound = [std::array::from_fn(|i| if i < n { (buf.l[i] as f64 + buf.r[i] as f64) * 0.5 } else { 0.0 })];
        self.amplifier.run(&amplifiers.map(|(shape, _)| shape), &mut sound, n, ctx.sample_rate as f64, ctx.oversample);
        for (x, (_, level)) in sound[0].iter_mut().zip(amplifiers) {
            *x *= level;
        }
        let mut heard = [[0.0; SLICE]; 2];
        self.cabinet.run(ctx, params.get(r::BASE..).unwrap_or(&[]), &sound[0], &mut heard);
        for i in 0..n {
            let dry = self.dry.pass([buf.l[i] as f64, buf.r[i] as f64]);
            let (mix, output) = (glide.at(r::MIX, i, 100.0) / 100.0, db_to_gain(glide.at(r::OUTPUT, i, 0.0)));
            let [l, r] = std::array::from_fn(|side| (dry[side] + (heard[side][i] - dry[side]) * mix) * output);
            (buf.l[i], buf.r[i]) = (l as f32, r as f32);
        }
        self.last = Some(super::Probe { input, output: peak(buf, n), gain: 1.0, turns: self.cabinet.turns(), ..Default::default() });
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::measure::{context, db, level, rms, values};

    const RATE: f32 = 48000.0;

    fn sine(hz: f64) -> impl Fn(f64) -> [f64; 2] {
        move |t| [(TAU * hz * t).sin() * 0.25; 2]
    }

    /// `seconds` of `input` through a Rotary at `rate` from `from` seconds into the song, set by `params`
    /// at each time in it, in blocks of the lengths `lens` goes round.
    fn play(rate: f32, from: f64, seconds: f64, lens: &[usize], params: impl Fn(f64) -> Vec<f32>, input: impl Fn(f64) -> [f64; 2]) -> [Vec<f32>; 2] {
        let mut fx = Rotary::new(rate as f64);
        let mut out = [Vec::new(), Vec::new()];
        let (mut at, end) = ((from * rate as f64) as usize, ((from + seconds) * rate as f64) as usize);
        for len in lens.iter().cycle() {
            if at >= end {
                break;
            }
            let mut block = Block::default();
            for i in 0..*len {
                let [l, r] = input((at + i) as f64 / rate as f64);
                (block.l[i], block.r[i]) = (l as f32, r as f32);
            }
            fx.process(&context(rate, at, *len), &params(at as f64 / rate as f64), &mut block);
            out[0].extend_from_slice(&block.l[..*len]);
            out[1].extend_from_slice(&block.r[..*len]);
            at += len;
        }
        out
    }

    fn set(edits: &[(usize, f32)]) -> impl Fn(f64) -> Vec<f32> {
        let values = values("Rotary", edits);
        move |_| values.clone()
    }

    /// How much `x`'s loudness goes up and down `hz` times a second, as a share of it.
    fn swell(x: &[f32], hz: f64, rate: f32) -> f64 {
        let power: Vec<f32> = x.iter().map(|v| v * v).collect();
        level(&power, hz, rate) / (power.iter().map(|v| *v as f64).sum::<f64>() / power.len() as f64)
    }

    /// With nothing mixed in, what comes out is what went in, both its sides, as late as it says.
    #[test]
    fn dry_it_is_untouched() {
        let input = |t: f64| [(TAU * 220.0 * t).sin() * 0.7, (TAU * 1330.0 * t).cos() * 0.4];
        let [l, r] = play(RATE, 0.0, 1.0, &[SLICE], set(&[(r::MIX, 0.0), (r::DRIVE, 24.0)]), input);
        let late = crate::model::Device::create("Rotary", crate::model::Uid(1)).unwrap().builtin_latency(RATE) as usize;
        for i in late..l.len() {
            let [a, b] = input((i - late) as f64 / RATE as f64);
            assert!((l[i] as f64 - a).abs() < 1e-6 && (r[i] as f64 - b).abs() < 1e-6, "sample {i}: {} and {} for {a} and {b}", l[i], r[i]);
        }
    }

    /// Standing still and facing the microphones, a click comes out as late as it says.
    #[test]
    fn what_faces_the_microphones_is_on_time() {
        for rate in [44100.0f32, 48000.0, 96000.0] {
            let click = |t: f64| [if (t * rate as f64).round() == 4800.0 { 0.25 } else { 0.0 }; 2];
            let [l, _] = play(rate, 0.0, 0.5, &[SLICE], set(&[(r::SPEED, 0.0), (r::SPREAD, 0.0), (r::DRIVE, 0.0), (r::TONE, 20000.0)]), click);
            let peak = (0..l.len()).max_by(|a, b| l[*a].abs().total_cmp(&l[*b].abs())).unwrap();
            assert!((peak as i64 - 4800 - EFFECT_LATENCY as i64).abs() <= 2, "at {rate} the click comes {} samples late", peak as i64 - 4800);
        }
    }

    /// The horn's highs and the drum's lows go up and down at speeds of their own, slow and fast.
    #[test]
    fn the_horn_and_the_drum_turn_apart() {
        for (speed, [horn, drum]) in [(2.0, [6.67, 5.70]), (1.0, [0.8, 0.667])] {
            let [high, _] = play(RATE, 0.0, 12.0, &[SLICE], set(&[(r::SPEED, speed)]), sine(4000.0));
            let [low, _] = play(RATE, 0.0, 12.0, &[SLICE], set(&[(r::SPEED, speed)]), sine(420.0));
            let (high, low) = (&high[48000..], &low[48000..]);
            assert!(swell(high, horn, RATE) > 0.5, "the horn swells by {:.2}", swell(high, horn, RATE));
            assert!(swell(low, drum, RATE) > 0.25, "the drum swells by {:.2}", swell(low, drum, RATE));
            if speed == 2.0 {
                assert!(swell(high, drum, RATE) < 0.1 * swell(high, horn, RATE), "the horn at the drum's speed: {:.3}", swell(high, drum, RATE));
            }
        }
        // The lowest notes stand still.
        let [low, _] = play(RATE, 0.0, 6.0, &[SLICE], set(&[]), sine(50.0));
        assert!(swell(&low[48000..], 5.70, RATE) < 0.12, "50 Hz swells by {:.3}", swell(&low[48000..], 5.70, RATE));
    }

    /// The horn's mouth goes round at 8 m/s, so its pitch goes up and down by a fortieth; slowly it stays
    /// within a third of a percent, and still it is the pitch that went in.
    #[test]
    fn it_bends_the_pitch_as_it_comes_and_goes() {
        let away = |speed: f32, from: f64, to: f64| {
            let [x, _] = play(RATE, 0.0, 5.0, &[SLICE], set(&[(r::SPEED, speed)]), sine(3000.0));
            let x = &x[48000..];
            let share: f64 = (0..=((to - from) * 4.0) as usize).flat_map(|k| [3000.0 - from - k as f64 * 0.25, 3000.0 + from + k as f64 * 0.25]).map(|hz| level(x, hz, RATE).powi(2) / 2.0).sum::<f64>() / 1.5;
            db(share / rms(x).powi(2))
        };
        assert!(away(2.0, 45.0, 75.0) > -16.0, "fast, {:.1} dB is over 1.5% off", away(2.0, 45.0, 75.0));
        assert!(away(2.0, 110.0, 200.0) < -30.0, "fast, {:.1} dB is over 3.7% off", away(2.0, 110.0, 200.0));
        assert!(away(1.0, 20.0, 60.0) < -40.0, "slow, {:.1} dB is over 0.7% off", away(1.0, 20.0, 60.0));
        assert!(away(0.0, 2.0, 60.0) < -60.0, "still, {:.1} dB is off the pitch", away(0.0, 2.0, 60.0));
    }

    /// Where the rotors are over `seconds` with the switch at what `speed` says at each time, asked every
    /// block.
    fn turns(from: f64, seconds: f64, speed: impl Fn(f64) -> usize) -> Vec<[f64; 2]> {
        let mut rotors = Rotors::default();
        (0..(seconds * RATE as f64) as usize / SLICE)
            .map(|k| {
                let at = (from * RATE as f64) as usize + k * SLICE;
                rotors.turn(&context(RATE, at, SLICE), r::rates(speed(at as f64 / RATE as f64), 0.8, 6.67), 1.0, false).map(|[_, end]| end)
            })
            .collect()
    }

    /// The horn is up to speed within a second and the drum takes several; braked, neither turns back,
    /// and both end facing the front.
    #[test]
    fn they_take_their_time_to_change_speed() {
        let block = SLICE as f64 / RATE as f64;
        let way = turns(0.0, 30.0, |t| if t < 2.0 { 1 } else if t < 14.0 { 2 } else { 0 });
        // Each one's speed at `t`, over a quarter of a second.
        let speed = |t: f64, k: usize| {
            let (a, b) = ((t / block) as usize, ((t + 0.25) / block) as usize);
            (a..b).map(|i| (way[i + 1][k] - way[i][k] + 0.5).rem_euclid(1.0) - 0.5).sum::<f64>() / ((b - a) as f64 * block)
        };
        assert!(speed(2.9, 0) > 0.88 * 6.67 && speed(2.1, 0) < 0.75 * 6.67, "the horn: {:.2} and then {:.2} Hz", speed(2.1, 0), speed(2.9, 0));
        assert!(speed(3.0, 1) < 0.6 * 5.70 && speed(7.5, 1) > 0.93 * 5.70, "the drum: {:.2} and then {:.2} Hz", speed(3.0, 1), speed(7.5, 1));
        for (i, pair) in way.windows(2).enumerate().skip((14.0 / block) as usize) {
            for k in 0..2 {
                let moved = (pair[1][k] - pair[0][k] + 0.5).rem_euclid(1.0) - 0.5;
                assert!(moved > -1e-9, "rotor {k} turns back at {:.2} s", i as f64 * block);
            }
        }
        let last = way.last().unwrap();
        assert!(last.iter().all(|t| (t + 0.5).rem_euclid(1.0) - 0.5 < 1e-3), "they stop at {last:?}");
    }

    /// Once they run steadily, they are where the song has them, whatever happened before: from its
    /// start, after a change of speed, or started in the middle.
    #[test]
    fn where_they_are_comes_from_the_song() {
        let whole = turns(0.0, 40.0, |_| 2);
        let changed = turns(0.0, 40.0, |t| if t < 6.0 { 1 } else { 2 });
        let middle = turns(20.0, 20.0, |_| 2);
        let near = |a: f64, b: f64| ((a - b + 0.5).rem_euclid(1.0) - 0.5).abs();
        for k in 0..2 {
            for i in 0..middle.len() {
                assert!(near(middle[i][k], whole[whole.len() - middle.len() + i][k]) < 1e-6, "rotor {k} from the middle, block {i}");
            }
            let (a, b) = (changed.last().unwrap()[k], whole.last().unwrap()[k]);
            assert!(near(a, b) < 1e-4, "rotor {k} after a change: {a} for {b}");
        }
    }

    /// However the blocks fall it sounds the same, and at any rate as loud.
    #[test]
    fn blocks_and_rates_make_no_difference() {
        let input = |t: f64| [(TAU * 330.0 * t).sin() * 0.2 + (TAU * 1870.0 * t).sin() * 0.1; 2];
        let speed = |t: f64| values("Rotary", &[(r::SPEED, if t < 0.5 { 1.0 } else { 2.0 })]);
        let [a, _] = play(RATE, 0.0, 2.0, &[SLICE], speed, input);
        let [b, _] = play(RATE, 0.0, 2.0, &[24, 8, 32], speed, input);
        let off: Vec<f32> = a.iter().zip(&b).map(|(a, b)| a - b).collect();
        assert!(rms(&off) < rms(&a) * 3e-3, "other blocks are {:.1} dB off", 2.0 * db(rms(&off) / rms(&a)));
        let [loud, slow, fast] = [48000.0, 44100.0, 96000.0].map(|rate| rms(&play(rate, 0.0, 3.0, &[SLICE], set(&[]), input)[0]));
        assert!((slow / loud - 1.0).abs() < 0.02 && (fast / loud - 1.0).abs() < 0.02, "{slow} at 44.1 and {fast} at 96 for {loud}");
    }

    /// A noise with as much in each octave.
    fn pink() -> impl Fn(f64) -> [f64; 2] {
        let (mut seed, mut held) = (1u32, [0f64; 3]);
        let noise: Vec<f64> = (0..RATE as usize * 6)
            .map(|_| {
                let white = crate::audio::dsp::white(&mut seed);
                held = [0.99765 * held[0] + white * 0.099, 0.963 * held[1] + white * 0.2965, 0.57 * held[2] + white * 1.0527];
                (held.iter().sum::<f64>() + white * 0.1848) * 0.05
            })
            .collect();
        move |t| [noise[(t * RATE as f64).round() as usize % noise.len()]; 2]
    }

    /// It comes out about as loud as it goes in however it is set.
    #[test]
    fn it_is_as_loud_as_it_was() {
        let input = pink();
        let before = rms(&(0..RATE as usize * 6).map(|i| input(i as f64 / RATE as f64)[0] as f32).collect::<Vec<_>>());
        for edits in [&[][..], &[(r::SPEED, 1.0)], &[(r::DISTANCE, 5.0)], &[(r::DISTANCE, 300.0)], &[(r::SPREAD, 0.0)], &[(r::SPREAD, 180.0)], &[(r::DRIVE, 0.0)], &[(r::DRIVE, 24.0)]] {
            let [l, r] = play(RATE, 0.0, 6.0, &[SLICE], set(edits), &input);
            let after = ((rms(&l).powi(2) + rms(&r).powi(2)) / 2.0).sqrt();
            assert!((2.0 * db(after / before)).abs() < 2.5, "{edits:?}: {:.1} dB louder", 2.0 * db(after / before));
        }
    }

    /// Nothing clicks where its switch and its knobs are moved in one go.
    #[test]
    fn moving_anything_doesnt_click() {
        let steady = play(RATE, 0.0, 2.0, &[SLICE], set(&[]), sine(300.0));
        // What a 300 Hz tone has above 6 kHz is what moving things made.
        let edge = |x: &[f32]| {
            let mut high = Biquad::default();
            high.highpass(6000.0, RATE as f64);
            let first: Vec<f64> = x.iter().map(|v| high.run(*v as f64, 0)).collect();
            first[4800..].iter().fold(0.0, |m: f64, v| m.max(high.run(*v, 1).abs()))
        };
        for (index, to) in [(r::SPEED, 0.0), (r::DISTANCE, 300.0), (r::SPREAD, 0.0), (r::BALANCE, -100.0), (r::CROSSOVER, 250.0), (r::DRIVE, 30.0), (r::MIX, 0.0), (r::TONE, 2500.0)] {
            let moved = play(RATE, 0.0, 2.0, &[SLICE], |t| if t < 1.0 { values("Rotary", &[]) } else { values("Rotary", &[(index, to)]) }, sine(300.0));
            let after = play(RATE, 0.0, 2.0, &[SLICE], set(&[(index, to)]), sine(300.0));
            let click = edge(&moved[0]).max(edge(&moved[1])) - steady.iter().chain(&after).map(|side| edge(side)).fold(0.0, f64::max);
            assert!(click < 0.003, "moving {index} clicks by {click}");
        }
    }
}
