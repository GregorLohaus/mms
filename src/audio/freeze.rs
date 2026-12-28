//! The Freeze's sound (see `model::freeze`).
//!
//! It keeps the last seconds of what it hears. When a moment is called for (switched on, a hit, a
//! note value) it waits until what it takes of the sound has come in, sets the seconds up to there
//! aside, and has one of its voices hold them: as a spectrum (`held`) or in grains (`grains`). A voice
//! fades over to the next at equal power, what they come to together evened out, as two moments of
//! one steady tone would add up to more than either.
//!
//! What passes isn't late: what is held is made of what was heard already, and comes in when it is
//! ready, a spectrum half a frame and a few milliseconds after the moment. Everything goes by samples
//! and by where in the song the moment is, and what is random by that place too, so a place in a song
//! freezes the same live and rendered, however its blocks fall.

use std::collections::VecDeque;
use std::f64::consts::FRAC_PI_2;

use super::draw::Draw;
use super::dsp::{Biquad, Block, Context, Eased, Effect, Glides, SLICE, STRETCH, db_to_gain, param, peak};
use super::dynamics::{HitPace, Hits};
use super::grains::{GrainView, Grains, Start, WAVE};
use super::held::{Held, How, Taker};
use super::stereo::widen;
use super::tape::{Aside, Clock, QUICK, Tape, faded};
use super::voices::{pan_gains, random};
use super::{stft, stretch};
use crate::model::freeze as f;
use crate::model::lfo::beats;

/// How many moments sound at once at the most, and how many of them the Blur keeps: the others are
/// on their way out, or being taken.
const VOICES: usize = 4;
const LAYERS: usize = 3;
/// The most grains of one moment at once, and how many of them may be asked for: the rest is room for
/// those that start early.
const GRAINS: usize = 32;
const OVERLAP: f64 = 24.0;
/// How much earlier or later than evenly spaced a grain starts, as a share of the way to the next:
/// evenly they would beat at their own rate.
const UNEVEN: f64 = 0.25;
/// How far a grain drifts at the most, in cents.
const GRAIN_CENTS: f64 = 25.0;
/// How many samples a grain keeps from the ends of what was kept, which reading between them reaches.
const MARGIN: f64 = 66.0;

/// The shortest fade, in seconds: any shorter clicks.
const LEAST: f64 = 0.005;
/// How long before a note value its moment may be taken, in seconds, to be there when it comes.
const LEAD: f64 = 0.06;
/// How often a step of taking a moment apart is done, in seconds.
const STEP: f64 = 0.001;
/// How fast it follows what fades over adds up to, in seconds.
const EVEN: f64 = 0.02;
/// Below this it hears nothing; and how long there has to be nothing for what comes to be a new sound.
const SILENT: f32 = 1e-3;
const GAP: f64 = 0.1;
/// How long each of two stages takes that let the input pass or not, in seconds.
const PASSED: f64 = 0.01;
/// The parts of a beat moments are told apart by, for what is random in them: coarse enough that one
/// switched on a slice later is the same.
const PARTS: f64 = 96.0;
/// The longest a moment's `f::SPAN` and how early its `f::CATCH` is, in seconds.
const LONGEST: f64 = 0.5;

/// How far along a fade is that has gone `t` of its way: level at both ends.
fn eased(t: f64) -> f64 {
    faded(1.0 - t.clamp(0.0, 1.0), 1.0)
}

/// What was heard lately, by the number of the sample, and what there was to hear in it.
struct Heard {
    tape: Tape,
    /// The last sample there was a sound at, where that sound began and where the one before it ended.
    loud: i64,
    since: i64,
    ended: i64,
    gap: i64,
    /// How loud each stretch was, for the picture (a ring), and how many samples one is.
    wave: Vec<f32>,
    stretch: i64,
}

impl Heard {
    fn new(rate: f64) -> Self {
        Self { tape: Tape::new(rate, f::REACH + 2.0 * LONGEST, 0), loud: i64::MIN / 2, since: i64::MIN / 2, ended: i64::MIN / 2, gap: (GAP * rate) as i64, wave: vec![0.0; WAVE * 5 / 4], stretch: ((f::REACH * rate) as i64 / WAVE as i64).max(1) }
    }

    fn written(&self) -> i64 {
        self.tape.written() as i64
    }

    /// Takes in a sample and gives its number.
    fn write(&mut self, x: [f32; 2]) -> i64 {
        let n = self.written();
        self.tape.write(x);
        let level = x[0].abs().max(x[1].abs());
        if level > SILENT {
            if n - self.loud > self.gap {
                (self.since, self.ended) = (n, self.loud);
            }
            self.loud = n;
        }
        let slots = self.wave.len() as i64;
        let slot = ((n / self.stretch) % slots) as usize;
        self.wave[slot] = if n % self.stretch == 0 { level } else { self.wave[slot].max(level) };
        n
    }

    /// The picture of what was heard for `f::REACH` up to sample `to`.
    fn wave(&self, to: i64) -> [f32; WAVE] {
        let (last, slots, newest) = (to.div_euclid(self.stretch), self.wave.len() as i64, (self.written() - 1).div_euclid(self.stretch));
        std::array::from_fn(|k| {
            let slot = last - (WAVE - 1 - k) as i64;
            if slot < 0 || slot > newest || slot <= newest - slots || (slot + 1) * self.stretch <= self.tape.first as i64 { 0.0 } else { self.wave[(slot % slots) as usize] }
        })
    }
}

/// A stretch of what was heard set aside, for as long as a moment of it is held.
struct Kept {
    aside: Aside,
    /// The first sample that counted then: from when the song started.
    first: u64,
    wave: [f32; WAVE],
}

impl Kept {
    /// Sets aside what is from `from` on, none of it from before `first`; its picture ends at `moment`.
    fn keep(&mut self, from: i64, first: u64, moment: i64, heard: &Heard) {
        self.aside.keep(from.max(heard.tape.oldest() as i64) as u64);
        (self.first, self.wave) = (first, heard.wave(moment));
    }

    fn at(&self, k: i64, heard: &Heard) -> [f64; 2] {
        self.aside.heard(&heard.tape, k, self.first)
    }
}

/// A moment called for.
#[derive(Clone, Copy)]
struct Moment {
    /// The sample it was called for at, and the one it is.
    at: i64,
    moment: i64,
    seed: u32,
    /// The first sample that may be heard of it, when that isn't the first there is.
    first: u64,
    /// Called for by the switch: where there is nothing to hold it waits for a sound.
    waits: bool,
    /// The voice that holds it already, to be held another way.
    again: Option<usize>,
}

/// A moment being taken apart for a voice.
struct Taking {
    voice: usize,
    began: i64,
    step: usize,
    steps: usize,
    /// The sample it is heard from.
    first: i64,
}

/// What it is set to, read once a block; lengths in samples.
struct Set {
    mode: usize,
    catch: i64,
    span: i64,
    how: How,
    crossfade: f64,
    blur: f64,
    position: f64,
    size: f64,
    density: f64,
    spray: f64,
    reverse: f64,
}

struct Voice {
    used: bool,
    sounding: bool,
    mode: usize,
    span: i64,
    kept: usize,
    moment: i64,
    seed: u32,
    /// Which came after which.
    born: u64,
    held: Held,
    grains: Grains<GRAINS>,
    random: u32,
    /// Its share of the power of all, from where to where it is going.
    from: f64,
    to: f64,
    /// How much of it is left as it makes room for another.
    left: f64,
    leaving: bool,
}

impl Voice {
    fn new(size: usize, rate: f64) -> Self {
        Self { used: false, sounding: false, mode: f::SPECTRAL, span: 0, kept: 0, moment: 0, seed: 1, born: 0, held: Held::new(size, rate), grains: Grains::default(), random: 1, from: 0.0, to: 0.0, left: 1.0, leaving: false }
    }

    /// How loud it is, with the voices `over` of the way to their shares.
    fn gain(&self, over: f64) -> f64 {
        let far = (FRAC_PI_2 * over).sin().powi(2);
        (self.from + (self.to - self.from) * far).max(0.0).sqrt() * eased(self.left)
    }

    /// The next sample of the moment.
    fn next(&mut self, set: &Set, kept: &Kept, heard: &Heard, rate: f64) -> [f64; 2] {
        if self.mode == f::SPECTRAL {
            return self.held.next(&set.how);
        }
        let (seed, moment) = (&mut self.random, self.moment);
        let read = |at: f64, step: f64, _: f64| {
            let [l, r] = stretch::near(at, step.abs(), |k| kept.at(k, heard));
            Some((l, r))
        };
        let (l, r) = self.grains.next(set.size, || grain(set, moment, kept.first as i64, seed, rate), read);
        [l, r]
    }

    /// Starts its grains as if they had been going for a while, so it is as loud from the start.
    fn under_way(&mut self, set: &Set, kept: &Kept, rate: f64) {
        self.grains = Grains::default();
        self.random = self.seed | 1;
        let mut age = 0.0;
        loop {
            let start = grain(set, self.moment, kept.first as i64, &mut self.random, rate);
            age += start.next;
            if age >= set.size {
                break;
            }
            self.grains.start(start, set.size, age.floor());
        }
    }
}

/// A grain of the seconds up to `moment`, none of them before `first`.
fn grain(set: &Set, moment: i64, first: i64, seed: &mut u32, rate: f64) -> Start {
    let mut either = || random(seed) * 2.0 - 1.0;
    let back = set.position + either() * set.spray;
    let pace = 2f64.powf((set.how.pitch + either() * set.how.drift * GRAIN_CENTS / 100.0) / 12.0);
    let (left, right) = pan_gains(either() * set.how.spread);
    let backwards = random(seed) < set.reverse;
    // All of it out of what there is.
    let (reads, end) = (set.size * pace, moment as f64 - MARGIN);
    let start = (moment as f64 - f::REACH * rate + MARGIN).max(first as f64);
    let from = (moment as f64 - back - reads / 2.0).max(start).min(end - reads);
    let at = if backwards { from + reads } else { from };
    // Of sounds that don't fit one another as many add up as overlap, each through its window, which
    // lets three eighths of its power by.
    let every = Grains::<GRAINS>::every(set.size * GRAINS as f64 / OVERLAP, set.density, rate);
    let gain = (8.0 / 3.0 * every / set.size).sqrt().min(1.0);
    let next = every * (1.0 + (random(seed) * 2.0 - 1.0) * UNEVEN);
    Start { at: if pace == 1.0 { at.round() } else { at }, step: if backwards { -pace } else { pace }, left: left * gain, right: right * gain, next }
}

/// Keeps what fades over one another as loud together as it is apart: two of the same tone in step
/// would come to 3 dB more than either half way, and out of step to less.
#[derive(Default)]
struct Even {
    apart: f64,
    together: f64,
}

impl Even {
    fn gain(&mut self, apart: f64, together: f64, pace: f64) -> f64 {
        self.apart += (apart - self.apart) * pace;
        self.together += (together - self.together) * pace;
        ((self.apart + 1e-12) / (self.together + 1e-12)).sqrt().clamp(0.5, 1.5)
    }
}

/// Keeps two sounds that fade over as loud together as they are apart, by how alike they are.
#[derive(Default)]
struct Alike {
    powers: [f64; 2],
    both: f64,
}

impl Alike {
    /// What `x` and `y` are to be turned up by together, at `gains`.
    fn gain(&mut self, x: [f64; 2], y: [f64; 2], gains: [f64; 2], pace: f64) -> f64 {
        for (was, now) in self.powers.iter_mut().chain([&mut self.both]).zip([power(x), power(y), x[0] * y[0] + x[1] * y[1]]) {
            *was += (now - *was) * pace;
        }
        let apart = gains[0] * gains[0] * self.powers[0] + gains[1] * gains[1] * self.powers[1] + 1e-12;
        (apart / (apart + 2.0 * gains[0] * gains[1] * self.both).max(apart * 0.25)).sqrt().max(0.5)
    }
}

fn power(x: [f64; 2]) -> f64 {
    x[0] * x[0] + x[1] * x[1]
}

/// The cuts and the tilt what is held goes through.
#[derive(Default)]
struct Tone {
    low: Biquad,
    high: Biquad,
    tilt: Biquad,
}

impl Tone {
    fn set(&mut self, low: f64, high: f64, tilt: f64, rate: f64) {
        self.low.highpass(low, rate);
        self.high.lowpass(high, rate);
        self.tilt.tilt(tilt, f::TILTS_AT, rate);
    }

    fn run(&mut self, x: [f64; 2]) -> [f64; 2] {
        [0, 1].map(|side| [&mut self.low, &mut self.high, &mut self.tilt].into_iter().fold(x[side], |v, b| b.run(v, side)))
    }
}

/// What `params` turn each of `freqs` up by in what is held, in dB, its Level aside.
pub fn tone(params: &[f32], freqs: &[f32], rate: f32) -> Vec<f32> {
    let mut tone = Tone::default();
    tone.set(param(params, f::LOW_CUT, 20.0), param(params, f::HIGH_CUT, 20000.0), param(params, f::TILT, 0.0), rate as f64);
    let passed = |hz: f32| [&tone.low, &tone.high, &tone.tilt].iter().map(|b| b.at(hz as f64, rate as f64).0).product::<f64>();
    freqs.iter().map(|hz| 20.0 * passed(*hz).max(1e-6).log10() as f32).collect()
}

/// How long after the switch, hit or note value what `params` have caught then is there, in ms.
pub fn ready(params: &[f32], rate: f32) -> f32 {
    let picked = |index: usize| param(params, index, 0.0).round() as usize;
    let (catch, span) = (param(params, f::CATCH, 100.0), param(params, f::SPAN, 60.0));
    let (size, spectral) = (stft::frame(rate as f64), picked(f::MODE) == f::SPECTRAL);
    let samples = (span / 1000.0 * rate as f64) as i64;
    let (reach, steps) = if spectral { (Taker::reach(size, samples), Taker::steps(size, samples)) } else { (0, 0) };
    let after = catch + reach as f64 / rate as f64 * 1000.0;
    // A note value is known to come.
    let soonest = if picked(f::WHEN) == f::TIME { -LEAD * 1000.0 } else { 0.0 };
    (after.max(soonest) + steps as f64 * STEP * 1000.0).max(0.0) as f32
}

pub struct Freeze {
    rate: f64,
    size: usize,
    heard: Heard,
    kept: Vec<Kept>,
    voices: Vec<Voice>,
    taker: Taker,
    waiting: VecDeque<Moment>,
    taking: Option<Taking>,
    born: u64,
    /// How far the voices are on the way to their shares, and how far they get in a sample.
    over: f64,
    pace: f64,
    /// Whether a moment is held, how far it is in (0 to 1), and whether the switch called for one
    /// since it was put on.
    holding: bool,
    hold: f64,
    called: bool,
    hits: Hits,
    /// The note value called for last, and how many beats they are apart.
    line: Option<i64>,
    length: f64,
    clock: Clock,
    /// How much of the input passes by what is held.
    passes: Eased<1>,
    tone: Tone,
    among: Even,
    over_input: Alike,
    glides: Glides,
    /// What is held of the last block, for the picture of its spectrum; and where in what they are
    /// taken from grains are, for theirs.
    shown: Block,
    scan: f32,
    last: Option<super::Probe>,
}

impl Freeze {
    pub fn new(sample_rate: f64) -> Self {
        let size = stft::frame(sample_rate);
        let kept = ((f::REACH + LONGEST / 2.0) * sample_rate) as usize + size / 2;
        // Its table is made the first time it is read through, which is not to be while it plays.
        stretch::near(0.0, 1.0, |_| [0.0; 2]);
        Self {
            rate: sample_rate,
            size,
            heard: Heard::new(sample_rate),
            kept: (0..VOICES).map(|_| Kept { aside: Aside::new(kept), first: 0, wave: [0.0; WAVE] }).collect(),
            voices: (0..VOICES).map(|_| Voice::new(size, sample_rate)).collect(),
            taker: Taker::new(size),
            waiting: VecDeque::with_capacity(64),
            taking: None,
            born: 0,
            over: 1.0,
            pace: 1.0,
            holding: false,
            hold: 0.0,
            called: false,
            hits: Hits::default(),
            line: None,
            length: 0.0,
            clock: Clock::new(0, 0),
            passes: Eased::new(PASSED, sample_rate),
            tone: Tone::default(),
            among: Even::default(),
            over_input: Alike::default(),
            glides: Glides::new(),
            shown: Block::default(),
            scan: 1.0,
            last: None,
        }
    }

    fn read(&self, params: &[f32]) -> Set {
        let p = |index: usize, fallback: f64| param(params, index, fallback);
        let samples = |index: usize, fallback: f64| p(index, fallback) / 1000.0 * self.rate;
        let share = |index: usize, fallback: f64| (p(index, fallback) / 100.0).clamp(0.0, 1.0);
        Set {
            mode: p(f::MODE, 0.0).round() as usize,
            catch: samples(f::CATCH, 100.0).round() as i64,
            span: samples(f::SPAN, 60.0).round() as i64,
            how: How { pitch: p(f::PITCH, 0.0), drift: share(f::DRIFT, 30.0), spread: share(f::SPREAD, 30.0) },
            crossfade: samples(f::CROSSFADE, 150.0).max(LEAST * self.rate),
            blur: share(f::BLUR, 0.0),
            position: samples(f::POSITION, 150.0),
            size: samples(f::SIZE, 200.0).max(16.0),
            density: p(f::DENSITY, 30.0),
            spray: samples(f::SPRAY, 120.0),
            reverse: share(f::REVERSE, 0.0),
        }
    }

    /// Calls for the moment at sample `at`, which is at `beat` of the song.
    fn call(&mut self, at: i64, beat: f64, waits: bool, set: &Set) {
        if self.waiting.len() < self.waiting.capacity() {
            let seed = Draw::new(0).at((beat * PARTS).round() / PARTS).seed();
            self.waiting.push_back(Moment { at, moment: at + set.catch, first: 0, seed, waits, again: None });
        }
    }

    /// Calls for the note values up to `until` samples from the block's start, where what is heard is
    /// at `beat` of the song.
    fn call_lines(&mut self, beat: f64, until: f64, set: &Set) {
        let (swing, pace, n) = (self.clock.swing, self.clock.pace, self.heard.written());
        while let Some(line) = self.line {
            let next = (line + 1) as f64 * self.length;
            let ahead = (swing.heard(next) - beat) / pace;
            if ahead >= until {
                break;
            }
            self.line = Some(line + 1);
            self.call(n + ahead.round() as i64, next, false, set);
        }
    }

    /// Lets go of what is held.
    fn let_go(&mut self) {
        self.holding = false;
        self.waiting.clear();
        if let Some(taking) = self.taking.take() {
            self.voices[taking.voice].used = false;
        }
    }

    /// Calls for the moments of the block that are known at its start: the switch's, and those of the
    /// note values it or what comes soon after has.
    fn listen(&mut self, ctx: &Context, params: &[f32], set: &Set) {
        let n = self.heard.written();
        let (on, when) = (param(params, f::FREEZE, 0.0) >= 0.5, param(params, f::WHEN, 0.0).round() as usize);
        let news = self.clock.follow(ctx);
        let (late, pace) = (self.clock.late() as f64, self.clock.pace);
        let started = news.started && ctx.playing;
        if started || news.woke {
            // What was heard before is none of the song's, or not what came before.
            self.heard.tape.first = n as u64;
            self.waiting.clear();
            self.called &= self.holding;
        }
        if news.started && !ctx.playing || !on {
            self.let_go();
        }
        if !on {
            (self.called, self.line) = (false, None);
            return;
        }
        if when == f::ONCE && !self.called {
            self.called = true;
            let (mut at, mut beat) = (n as f64, ctx.beat);
            if ctx.playing {
                // Automation switches where the song has it, which the block starts a little after.
                let line = (ctx.beat * PARTS + 1e-6).floor() / PARTS;
                if !started && ctx.beat - line < SLICE as f64 * pace {
                    (at, beat) = (at - (ctx.beat - line) / pace, line);
                }
                // What is heard there is only on its way here.
                at += late;
            }
            self.call(at.round() as i64, beat, true, set);
        }
        if when != f::TIME || ctx.beats_per_sample <= 0.0 {
            self.line = None;
            return;
        }
        let length = beats(param(params, f::DIVISION, 4.0).round() as usize, param(params, f::FEEL, 0.0).round() as usize);
        // Where what comes in is in the song now: after a jump what was heard before it comes first.
        let beat = ctx.beat - late * pace;
        let mut from = 0.0;
        if news.jumped {
            self.waiting.retain(|m| m.at < n + late as i64);
            self.call_lines(self.clock.beat(0), late, set);
            from = late;
        }
        if news.jumped || news.started || news.woke || length != self.length {
            self.line = None;
        }
        self.length = length;
        if self.line.is_none() {
            self.line = Some((self.clock.swing.written(beat + from * pace) / length - 1e-9).ceil() as i64 - 1);
        }
        self.call_lines(beat, ctx.len as f64 + LEAD * self.rate, set);
    }

    /// Has the newest voice's moment held another way when its settings ask for that.
    fn hold_anew(&mut self, set: &Set) {
        if !self.holding || self.taking.is_some() || !self.waiting.is_empty() {
            return;
        }
        let Some((k, v)) = self.voices.iter().enumerate().filter(|(_, v)| v.sounding && !v.leaving).max_by_key(|(_, v)| v.born) else { return };
        if v.mode != set.mode || v.mode == f::SPECTRAL && v.span != set.span {
            self.waiting.push_back(Moment { at: self.heard.written(), moment: v.moment, first: 0, seed: v.seed, waits: false, again: Some(k) });
        }
    }

    /// Goes on with the moments called for, sample `n` having come in.
    fn work(&mut self, n: i64, set: &Set) {
        if let Some(taking) = &mut self.taking {
            let voice = &mut self.voices[taking.voice];
            if taking.step < taking.steps && n == taking.began + (taking.step as f64 * STEP * self.rate) as i64 {
                let (kept, heard) = (&self.kept[voice.kept], &self.heard);
                self.taker.step(|k| kept.at(k, heard), &mut voice.held, &set.how);
                taking.step += 1;
            }
            if n >= taking.first {
                let voice = taking.voice;
                self.taking = None;
                self.sound(voice, set);
            }
            return;
        }
        let spectral = set.mode == f::SPECTRAL;
        let reach = if spectral { Taker::reach(self.size, set.span) } else { 0 };
        let Some(m) = self.waiting.front_mut() else { return };
        if n < m.moment + reach || n < m.at - (LEAD * self.rate) as i64 {
            return;
        }
        // How far before the moment there has to be a sound: all a spectrum is taken from, or where
        // grains are about.
        let back = if spectral { reach } else { (set.position + set.size / 2.0) as i64 };
        let (since, ended) = (self.heard.since, self.heard.ended);
        if m.waits {
            if self.heard.loud < m.moment - back {
                return;
            }
            // It started since: caught once it is under way.
            if since > m.moment - back && (spectral || ended < m.moment - back) {
                (m.moment, m.first) = (since + set.catch.max(back), since as u64);
                if n < m.moment + reach {
                    return;
                }
            }
        } else if m.again.is_none() && m.moment - if spectral { 0 } else { set.size as i64 } < self.heard.tape.first as i64 {
            // From before the song started: there is nothing to it.
            self.waiting.pop_front();
            return;
        }
        let m = *m;
        let Some(k) = self.voices.iter().position(|v| !v.used) else {
            // The one heard least of makes room.
            if !self.voices.iter().any(|v| v.leaving) {
                let over = self.over;
                let newest = self.born;
                if let Some(v) = self.voices.iter_mut().filter(|v| v.born != newest).min_by(|a, b| a.gain(over).total_cmp(&b.gain(over))) {
                    v.leaving = true;
                }
            }
            return;
        };
        self.waiting.pop_front();
        let kept = match m.again.filter(|v| self.voices[*v].used) {
            Some(v) => self.voices[v].kept,
            None => {
                let Some(free) = (0..self.kept.len()).find(|i| self.voices.iter().all(|v| !v.used || v.kept != *i)) else { return };
                self.kept[free].keep(m.moment - (f::REACH * self.rate) as i64, m.first.max(self.heard.tape.first), m.moment, &self.heard);
                free
            }
        };
        let voice = &mut self.voices[k];
        (voice.used, voice.sounding, voice.leaving, voice.left) = (true, false, false, 1.0);
        (voice.mode, voice.span, voice.kept, voice.moment, voice.seed) = (set.mode, set.span, kept, m.moment, m.seed);
        let steps = if spectral { Taker::steps(self.size, set.span) } else { 0 };
        let first = (n + 1 + (steps as f64 * STEP * self.rate) as i64).max(m.at);
        if spectral {
            self.taker.begin(m.moment, set.span, first, m.seed);
        }
        self.taking = Some(Taking { voice: k, began: n + 1, step: 0, steps, first });
    }

    /// Has voice `k` heard from now on, the others going down to what the Blur leaves of them.
    fn sound(&mut self, k: usize, set: &Set) {
        let over = self.over;
        let all: f64 = self.voices.iter().filter(|v| v.sounding).map(|v| v.gain(over).powi(2)).sum();
        for v in self.voices.iter_mut().filter(|v| v.sounding) {
            v.from = v.gain(over).powi(2) / all.max(1e-12) / eased(v.left).powi(2).max(1e-12);
            v.to = 0.0;
        }
        self.born += 1;
        let voice = &mut self.voices[k];
        (voice.sounding, voice.born, voice.from, voice.to) = (true, self.born, 0.0, 0.0);
        if voice.mode == f::GRAIN {
            voice.under_way(set, &self.kept[voice.kept], self.rate);
        }
        let mut share = 1.0;
        let mut whole = 0.0;
        for _ in 0..LAYERS {
            // The next newest.
            let Some(v) = self.voices.iter_mut().filter(|v| v.sounding && !v.leaving && v.to == 0.0).max_by_key(|v| v.born) else { break };
            v.to = share;
            whole += share;
            share *= set.blur;
            if share <= 0.0 {
                break;
            }
        }
        self.voices.iter_mut().for_each(|v| v.to /= whole);
        if self.hold <= 0.0 {
            // Nothing to fade over from.
            (self.voices[k].from, self.over) = (self.voices[k].to, 1.0);
            (self.tone, self.among, self.over_input) = Default::default();
        } else {
            (self.over, self.pace) = (0.0, 1.0 / set.crossfade);
        }
        self.holding = true;
    }

    /// The next sample of what is held.
    fn held(&mut self, set: &Set) -> [f64; 2] {
        self.over = (self.over + self.pace).min(1.0);
        let (mut sum, mut apart, mut all) = ([0.0; 2], 0.0, 0.0);
        for v in self.voices.iter_mut().filter(|v| v.sounding) {
            if v.leaving {
                v.left -= 1.0 / (2.0 * QUICK * self.rate);
            }
            if v.left <= 0.0 || self.over >= 1.0 && v.to <= 0.0 {
                (v.used, v.sounding) = (false, false);
                continue;
            }
            let gain = v.gain(self.over);
            let x = v.next(set, &self.kept[v.kept], &self.heard, self.rate).map(|x| x * gain);
            sum = [sum[0] + x[0], sum[1] + x[1]];
            apart += power(x);
            all += gain * gain;
        }
        let gain = self.among.gain(apart, power(sum), 1.0 / (EVEN * self.rate)) / all.max(1e-12).sqrt();
        sum.map(|x| x * gain)
    }

    fn newest(&self) -> Option<&Voice> {
        self.voices.iter().filter(|v| v.sounding).max_by_key(|v| v.born)
    }
}

impl Effect for Freeze {
    fn comes_late(&mut self, samples: u32) {
        self.clock.set_late(samples as usize);
    }

    fn rests(&self, _ctx: &Context, params: &[f32], _samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>]) -> Option<super::rest::After> {
        // Switched on, it waits for a moment to hold, or holds one.
        let off = param(params, f::FREEZE, 0.0) < 0.5 && self.hold <= 0.0 && !self.holding;
        off.then(|| super::rest::After::fed(f::REACH + 2.0 * LONGEST))
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn shown(&self) -> Option<&Block> {
        Some(&self.shown)
    }

    fn grains(&self) -> Option<GrainView> {
        let reach = f::REACH * self.rate;
        let Some(v) = self.newest().filter(|v| v.mode == f::GRAIN) else {
            // What there is to be caught.
            return Some(GrainView { wave: Some(self.heard.wave(self.heard.written() - 1)), ..GrainView::of(std::iter::empty(), self.scan) });
        };
        Some(GrainView { wave: Some(self.kept[v.kept].wave), ..GrainView::of(v.grains.shown(v.moment as f64 - reach, reach), self.scan) })
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        self.process_keyed(ctx, params, buf, None);
    }

    fn process_keyed(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, key: Option<&Block>) {
        let (input, heard) = (peak(buf, ctx.len), peak(key.unwrap_or(buf), ctx.len));
        let rate = self.rate;
        let mut set = self.read(params);
        self.scan = (1.0 - set.position / (f::REACH * rate)) as f32;
        self.listen(ctx, params, &set);
        self.hold_anew(&set);
        let when = param(params, f::WHEN, 0.0).round() as usize;
        let on = param(params, f::FREEZE, 0.0) >= 0.5;
        if when == f::TIME && self.length > 0.0 {
            // There before the next one comes.
            let apart = self.length / self.clock.pace - (Taker::steps(self.size, set.span) + 2) as f64 * STEP * rate;
            set.crossfade = set.crossfade.min(apart).max(LEAST * rate);
        }
        let threshold = db_to_gain(param(params, f::THRESHOLD, -30.0));
        let pace = HitPace::new(rate);
        let fade = |index: usize, fallback: f64| 1.0 / (param(params, index, fallback) / 1000.0).max(LEAST) / rate;
        let (rises, falls) = (fade(f::FADE_IN, 60.0), fade(f::FADE_OUT, 600.0));
        self.passes.ask([(param(params, f::INPUT, 0.0).round() as usize == f::PASSES) as usize as f64]);
        let glide = self.glides.begin(params, ctx.len);
        let level = |i: usize| db_to_gain(glide.at(f::LEVEL, i, 0.0));
        let (louder, steady) = (glide.moved([f::LEVEL]), level(ctx.len.saturating_sub(1)));
        let tuned = |tone: &mut Tone, i: usize| tone.set(glide.at(f::LOW_CUT, i, 20.0), glide.at(f::HIGH_CUT, i, 20000.0), glide.at(f::TILT, i, 0.0), rate);
        let turning = glide.moved([f::LOW_CUT, f::HIGH_CUT, f::TILT]);
        tuned(&mut self.tone, ctx.len.saturating_sub(1));
        self.shown.clear();
        for i in 0..ctx.len {
            let n = self.heard.write([buf.l[i], buf.r[i]]);
            for kept in &mut self.kept {
                kept.aside.copy(&self.heard.tape);
            }
            if when == f::HITS {
                let from = key.unwrap_or(&*buf);
                let hit = self.hits.next([from.l[i] as f64, from.r[i] as f64], threshold, &pace);
                if hit && on {
                    self.call(n, self.clock.beat(i), false, &set);
                }
            }
            let rested = self.hold <= 0.0;
            self.work(n, &set);
            if self.holding {
                self.hold = (self.hold + rises).min(1.0);
            } else {
                self.hold = (self.hold - falls).max(0.0);
                if self.hold <= 0.0 && !rested {
                    self.voices.iter_mut().filter(|v| v.sounding).for_each(|v| (v.used, v.sounding) = (false, false));
                }
            }
            self.clock.pass();
            self.passes.step();
            if self.hold <= 0.0 {
                continue;
            }
            if turning && i.is_multiple_of(STRETCH) || rested {
                tuned(&mut self.tone, (i + STRETCH - 1).min(ctx.len - 1));
            }
            let held = self.held(&set);
            let [passes] = self.passes.at();
            let angle = FRAC_PI_2 * eased(self.hold);
            let level = if louder { level(i) } else { steady };
            let held = widen(self.tone.run(held), glide.at(f::WIDTH, i, 100.0) / 100.0).map(|v| v * level);
            let x = [buf.l[i] as f64, buf.r[i] as f64];
            // What gives way to it fades over to it; what passes is by itself.
            let way = if self.hold >= 1.0 { 0.0 } else { angle.cos() } * (1.0 - passes);
            let even = self.over_input.gain(x, held, [way, angle.sin()], 1.0 / (EVEN * rate));
            let (way, held) = (x.map(|v| v * way), held.map(|v| v * angle.sin()));
            let mix = (glide.at(f::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let out: [f64; 2] = std::array::from_fn(|c| x[c] * (1.0 - mix) + (x[c] * passes + (way[c] + held[c]) * even) * mix);
            (buf.l[i], buf.r[i]) = (out[0] as f32, out[1] as f32);
            (self.shown.l[i], self.shown.r[i]) = (held[0] as f32, held[1] as f32);
        }
        self.last = Some(super::Probe { key: heard, input, output: peak(buf, ctx.len), gain: 1.0, held: eased(self.hold) as f32, ..Default::default() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::{SLICE, white};
    use std::f64::consts::TAU;

    const TEMPO: f64 = 120.0;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut device = crate::model::Device::create("Freeze", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            device.params[*i].value = device.params[*i].normalize(*v);
        }
        device.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// The Freeze on, with `edits`, and nothing in what it holds but the moment itself.
    fn plain(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut all = vec![(f::FREEZE, 1.0), (f::DRIFT, 0.0), (f::SPREAD, 0.0)];
        all.extend(edits);
        values(&all)
    }

    /// Plays `input` (both sides at a time in the song, in seconds) from beat `from` for `seconds`
    /// through a new Freeze set as `params` says at each block's beat, in blocks as long as `len` says
    /// of each.
    fn play(rate: f64, from: f64, seconds: f64, params: &dyn Fn(f64) -> Vec<f32>, len: &dyn Fn(u64) -> usize, input: &dyn Fn(f64) -> [f64; 2]) -> [Vec<f32>; 2] {
        let mut freeze = Freeze::new(rate);
        let mut out = [Vec::new(), Vec::new()];
        let (all, bps, first) = ((seconds * rate) as usize, TEMPO / 60.0 / rate, from * 60.0 / TEMPO);
        let mut block = 0;
        while out[0].len() < all {
            let (n, len) = (out[0].len(), len(block).min(SLICE));
            block += 1;
            let mut buf = Block::default();
            for i in 0..len {
                let [l, r] = input(first + (n + i) as f64 / rate);
                (buf.l[i], buf.r[i]) = (l as f32, r as f32);
            }
            let beat = from + n as f64 * bps;
            let ctx = Context { sample_rate: rate as f32, beat, position: beat, beats_per_sample: bps, len, tempo: TEMPO, playing: true, frame: n as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            freeze.process(&ctx, &params(beat), &mut buf);
            out[0].extend_from_slice(&buf.l[..len]);
            out[1].extend_from_slice(&buf.r[..len]);
        }
        out.iter_mut().for_each(|side| side.truncate(all));
        out
    }

    fn whole(_: u64) -> usize {
        SLICE
    }

    const CHORD: [f64; 4] = [130.813, 261.626, 329.628, 391.995];

    fn tones(hz: &[f64], t: f64) -> [f64; 2] {
        [hz.iter().map(|hz| (TAU * hz * t).sin() * 0.15).sum(); 2]
    }

    /// The chord, for as long as it is played: `to` seconds.
    fn chord(to: f64) -> impl Fn(f64) -> [f64; 2] {
        move |t| if (0.0..to).contains(&t) { tones(&CHORD, t) } else { [0.0; 2] }
    }

    fn db(x: f64) -> f64 {
        20.0 * x.max(1e-9).log10()
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    /// The level of `hz` in `x` and its phase in the middle of it.
    fn tone_at(x: &[f32], hz: f64, rate: f64) -> (f64, f64) {
        let n = x.len();
        let (re, im) = x.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, v)| {
            let w = (1.0 - (TAU * i as f64 / n as f64).cos()) * *v as f64 * 2.0 / n as f64;
            let a = TAU * hz * (i as f64 - n as f64 / 2.0) / rate;
            (re + w * a.cos(), im - w * a.sin())
        });
        (re.hypot(im), im.atan2(re))
    }

    /// How many cents from `hz` the tone near it is, from how its phase goes on over a second of `x`.
    fn cents_off(x: &[f32], hz: f64, rate: f64) -> f64 {
        let (n, step) = ((rate * 0.5) as usize, (rate * 0.1) as usize);
        let phases: Vec<f64> = (0..=5).map(|k| tone_at(&x[k * step..k * step + n], hz, rate).1).collect();
        let turned: f64 = phases.windows(2).enumerate().map(|(k, w)| {
            let expected = TAU * hz * step as f64 / rate;
            let _ = k;
            let off = w[1] - w[0] - expected;
            off - TAU * (off / TAU).round()
        }).sum();
        1200.0 * (1.0 + turned / TAU / (5.0 * step as f64 / rate) / hz).log2()
    }

    /// The loudest of what is over 6 kHz in `x`, in dB: what a click has and a low tone hasn't.
    fn clicks(x: &[f32], rate: f64) -> f64 {
        let mut high = [Biquad::default(); 3];
        high.iter_mut().for_each(|b| b.highpass(6000.0, rate));
        // From when the filter has got over where it starts.
        db(x.iter().map(|v| high.iter_mut().fold(*v as f64, |v, b| b.run(v, 0)).abs()).skip(4800).fold(0.0, f64::max))
    }

    #[test]
    fn off_and_at_no_mix_it_passes_the_sound_untouched() {
        let mut seed = 9;
        let noise: Vec<f64> = (0..48000).map(|_| white(&mut seed) * 0.5).collect();
        let input = |t: f64| [noise[(t * 48000.0).round() as usize % 48000], noise[(t * 48000.0).round() as usize * 7 % 48000]];
        let came: [Vec<f32>; 2] = std::array::from_fn(|c| (0..48000).map(|n| input(n as f64 / 48000.0)[c] as f32).collect());
        for params in [values(&[]), values(&[(f::FREEZE, 1.0), (f::MIX, 0.0)]), values(&[(f::FREEZE, 1.0), (f::MODE, 1.0), (f::MIX, 0.0)])] {
            assert!(play(48000.0, 0.0, 1.0, &|_| params.clone(), &whole, &input) == came);
        }
    }

    #[test]
    fn a_held_chord_keeps_its_level_and_tuning_for_minutes() {
        for rate in [44100.0, 48000.0, 96000.0] {
            let params = plain(&[]);
            let minutes = if rate == 48000.0 { 2.0 } else { 0.25 };
            let [out, _] = play(rate, 0.0, minutes * 60.0, &|_| params.clone(), &whole, &chord(0.6));
            for at in [1.0, minutes * 60.0 - 1.5] {
                let part = &out[(at * rate) as usize..][..(1.1 * rate) as usize];
                for hz in CHORD {
                    let (level, cents) = (db(tone_at(part, hz, rate).0 / 0.15), cents_off(part, hz, rate));
                    assert!(level.abs() < 0.7 && cents.abs() < 1.0, "{hz} Hz after {at} s at {rate}: {level:+.2} dB, {cents:+.2} cents");
                }
            }
        }
    }

    #[test]
    fn drifting_it_is_alive_and_as_loud_on_average() {
        let params = values(&[(f::FREEZE, 1.0), (f::DRIFT, 100.0)]);
        let [l, r] = play(48000.0, 0.0, 41.0, &|_| params.clone(), &whole, &chord(0.6));
        let levels: Vec<f64> = (0..40).map(|s| db(tone_at(&l[48000 + s * 48000..][..24000], CHORD[1], 48000.0).0 / 0.15)).collect();
        let (least, most) = levels.iter().fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
        let level = |x: &[f32]| db(rms(&x[48000..]) / (2f64.sqrt() * 0.15));
        assert!(most - least > 2.0, "one partial goes from {least:.1} to {most:.1} dB");
        assert!(((level(&l) + level(&r)) / 2.0).abs() < 1.5, "{:.2} and {:.2} dB of what it was", level(&l), level(&r));
    }

    #[test]
    fn held_noise_stays_noise_and_doesnt_go_round() {
        let mut seed = 21;
        let noise: Vec<f64> = (0..48000).map(|_| white(&mut seed) * 0.2).collect();
        let input = |t: f64| [noise[(t * 48000.0).round() as usize % 48000]; 2];
        for mode in [0.0, 1.0] {
            let params = plain(&[(f::MODE, mode), (f::SPRAY, 1000.0), (f::POSITION, 1500.0), (f::FADE_IN, 0.0)]);
            let on = |beat: f64| if beat < 6.0 { values(&[]) } else { params.clone() };
            let [l, _] = play(48000.0, 0.0, 9.0, &on, &whole, &input);
            let part = &l[4 * 48000..];
            // The High Cut takes off what is over 20 kHz: 0.8 dB.
            let level = db(rms(part) / rms(&noise.iter().map(|v| *v as f32).collect::<Vec<_>>()));
            assert!((-1.8..0.5).contains(&level), "mode {mode}: {level:.2} dB");
            // Held as tones, a hop or a frame later it would be the same again.
            let power: f32 = part[..96000].iter().map(|v| v * v).sum();
            let alike = (48..12000).step_by(7).chain([768, 1536, 3072, 6144]).map(|lag| (lag, part[..96000].iter().zip(&part[lag..]).map(|(a, b)| a * b).sum::<f32>() / power)).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
            assert!(alike.1 < 0.2, "mode {mode}: {:.2} alike after {} samples", alike.1, alike.0);
        }
    }

    #[test]
    fn the_same_place_freezes_the_same_however_the_blocks_fall_and_wherever_it_starts() {
        let mut seed = 5;
        let noise: Vec<f64> = (0..480000).map(|_| white(&mut seed) * 0.05).collect();
        // Another chord every beat, some noise with it.
        let input = |t: f64| {
            let up = [1.0, 1.2, 0.9, 1.5][(t / 0.5) as usize % 4];
            let [l, r] = tones(&CHORD.map(|hz| hz * up), t);
            [l + noise[(t * 48000.0).round() as usize], r]
        };
        for mode in [0.0, 1.0] {
            for when in [f::ONCE as f32, f::TIME as f32] {
                // Switched on at beat 9 by automation.
                let params = move |beat: f64| values(&[(f::MODE, mode), (f::WHEN, when), (f::FREEZE, (beat >= 9.0 - 1e-9) as usize as f32), (f::BLUR, 40.0), (f::SPRAY, 60.0), (f::POSITION, 100.0)]);
                let whole_song = play(48000.0, 0.0, 8.0, &params, &whole, &input);
                let from = play(48000.0, 6.0, 5.0, &params, &whole, &input);
                let off = (0..2).flat_map(|c| whole_song[c][144000..].iter().zip(&from[c])).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
                assert!(off < 1e-4, "mode {mode}, when {when}: from beat 6 on it is up to {off} off");
                let fixed = move |_: f64| values(&[(f::MODE, mode), (f::WHEN, when), (f::FREEZE, 1.0), (f::BLUR, 40.0)]);
                let odd = |k: u64| [64, 17, 1, 50, 33][k as usize % 5];
                assert!(play(48000.0, 0.0, 4.0, &fixed, &whole, &input) == play(48000.0, 0.0, 4.0, &fixed, &odd, &input), "mode {mode}, when {when}: in blocks of other lengths");
            }
        }
    }

    #[test]
    fn switching_and_going_from_moment_to_moment_never_clicks() {
        // Two low tones taking turns, frozen, let go and frozen again: nothing over 6 kHz.
        let input = |t: f64| tones(&[110.0, 164.8], t);
        let moves: [(&str, Vec<(usize, f32)>); 5] = [
            ("spectral", vec![]),
            ("spectral, quick", vec![(f::FADE_IN, 0.0), (f::FADE_OUT, 0.0)]),
            ("in time", vec![(f::WHEN, 2.0), (f::DIVISION, 7.0), (f::CROSSFADE, 20.0)]),
            ("grains", vec![(f::MODE, 1.0)]),
            ("grains in time", vec![(f::MODE, 1.0), (f::WHEN, 2.0), (f::DIVISION, 7.0), (f::CROSSFADE, 20.0), (f::PITCH, 7.0)]),
        ];
        for (name, edits) in moves {
            let params = |beat: f64| {
                let mut all = edits.clone();
                all.push((f::FREEZE, ((beat * 0.8) as usize % 2) as f32));
                values(&all)
            };
            let [l, _] = play(48000.0, 0.0, 8.0, &params, &whole, &input);
            let loudest = clicks(&l, 48000.0);
            assert!(loudest < -70.0, "{name}: {loudest:.1} dB over 6 kHz");
        }
    }

    #[test]
    fn a_steady_tone_frozen_again_and_again_stays_as_loud() {
        for mode in [0.0, 1.0] {
            let params = values(&[(f::MODE, mode), (f::FREEZE, 1.0), (f::WHEN, 2.0), (f::DIVISION, 6.0), (f::DRIFT, 0.0), (f::SPREAD, 0.0)]);
            let [l, _] = play(48000.0, 0.0, 8.0, &|_| params.clone(), &whole, &|t| tones(&CHORD, t));
            let levels: Vec<f64> = l[48000..].chunks_exact(4800).map(|x| db(rms(x) / (2f64.sqrt() * 0.15))).collect();
            let mean = levels.iter().sum::<f64>() / levels.len() as f64;
            let (least, most) = levels.iter().fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
            // Grains of a chord don't line up, so it swells and sinks as any cloud of them does.
            let sway = if mode == 0.0 { 1.0 } else { 5.0 };
            assert!(mean.abs() < 1.0 && most - mean < sway && mean - least < sway * 1.5, "mode {mode}: {mean:.2} dB on average, from {least:.2} to {most:.2}");
        }
    }

    #[test]
    fn in_time_the_moment_changes_on_the_note() {
        // A tone each half note, caught before each: what is held changes on the line itself.
        let input = |t: f64| tones(&[if (t as usize).is_multiple_of(2) { 440.0 } else { 660.0 }], t);
        let params = plain(&[(f::WHEN, 2.0), (f::DIVISION, 4.0), (f::CATCH, -150.0), (f::SPAN, 0.0), (f::CROSSFADE, 5.0)]);
        let [l, _] = play(48000.0, 0.0, 6.0, &|_| params.clone(), &whole, &input);
        let which = |t: f64| {
            let part = &l[(t * 48000.0) as usize..][..1440];
            tone_at(part, 440.0, 48000.0).0 > tone_at(part, 660.0, 48000.0).0
        };
        for bar in 2..5 {
            let (before, after) = (which(bar as f64 - 0.031), which(bar as f64 + 0.006));
            // At second 2 what sounded in the one before it: 660.
            assert_eq!((before, after), (bar % 2 == 0, bar % 2 == 1), "at {bar} s");
        }
    }

    #[test]
    fn each_hit_is_a_new_moment() {
        // A plucked tone every 400 ms, each another.
        let notes = [220.0, 330.0, 440.0, 550.0];
        let input = |t: f64| tones(&[notes[(t / 0.4) as usize % 4]], t).map(|v| v * 4.0 * (-(t % 0.4) / 0.05).exp());
        for mode in [0.0, 1.0] {
            let params = plain(&[(f::MODE, mode), (f::WHEN, 1.0), (f::CROSSFADE, 40.0), (f::CATCH, 90.0), (f::POSITION, 50.0), (f::SPRAY, 20.0), (f::SIZE, 60.0), (f::SPAN, 0.0)]);
            let [l, _] = play(48000.0, 0.0, 4.0, &|_| params.clone(), &whole, &input);
            for k in 1..9 {
                // Late in each it hangs on, where the note itself is 35 dB down.
                let part = &l[((k as f64 * 0.4 + 0.25) * 48000.0) as usize..][..6000];
                let (own, others) = (tone_at(part, notes[k % 4], 48000.0).0, notes.iter().enumerate().filter(|(i, _)| *i != k % 4).map(|(_, hz)| tone_at(part, *hz, 48000.0).0).fold(0.0, f64::max));
                assert!(db(own) > -26.0 && db(own / others) > 20.0, "mode {mode}, hit {k}: {:.1} dB, the others' {:.1}", db(own), db(others));
            }
        }
    }

    #[test]
    fn it_moves_in_pitch_and_the_blur_keeps_the_moment_before() {
        for (mode, most) in [(0.0, 3.0), (1.0, 8.0)] {
            for semitones in [-12.0, -5.0, 7.0, 12.0] {
                let params = plain(&[(f::MODE, mode), (f::PITCH, semitones), (f::SPRAY, 150.0)]);
                let [l, _] = play(48000.0, 0.0, 6.0, &|_| params.clone(), &whole, &chord(0.6));
                let part = &l[48000..];
                let ratio = 2f64.powf(semitones as f64 / 12.0);
                let level = db(rms(part) / (2f64.sqrt() * 0.15));
                assert!(level.abs() < 1.5, "mode {mode}, {semitones} st: {level:.2} dB");
                if mode == 0.0 {
                    let off = cents_off(part, 261.626 * ratio, 48000.0);
                    assert!(off.abs() < most, "{semitones} st: {off:.2} cents off");
                } else {
                    // A cloud has no one phase: most of it is at its new pitch.
                    let near = |hz: f64| db(tone_at(&part[..96000], hz, 48000.0).0);
                    assert!(near(261.626 * ratio) > near(261.626 * ratio * 1.06) + 12.0, "{semitones} st in grains");
                }
            }
        }
        let input = |t: f64| tones(&[if t < 1.0 { 300.0 } else { 500.0 }], t);
        let blurred = |blur: f32| {
            let params = plain(&[(f::WHEN, 2.0), (f::DIVISION, 4.0), (f::BLUR, blur)]);
            let [l, _] = play(48000.0, 0.0, 1.95, &|_| params.clone(), &whole, &input);
            let part = &l[(1.5 * 48000.0) as usize..];
            db(tone_at(part, 300.0, 48000.0).0 / tone_at(part, 500.0, 48000.0).0)
        };
        assert!(blurred(0.0) < -50.0 && (blurred(50.0) + 3.0).abs() < 0.5, "{:.1} dB, and at half {:.1}", blurred(0.0), blurred(50.0));
    }

    #[test]
    fn the_input_passes_or_gives_way_and_the_width_goes_from_the_middle_out() {
        let input = |t: f64| if t < 1.0 { tones(&[300.0], t) } else { tones(&[700.0], t) };
        let level = |passes: f32, hz: f64| {
            let params = plain(&[(f::INPUT, passes)]);
            let [l, _] = play(48000.0, 0.0, 3.0, &|_| params.clone(), &whole, &input);
            db(tone_at(&l[72000..], hz, 48000.0).0 / 0.15)
        };
        assert!(level(0.0, 300.0).abs() < 0.5 && level(0.0, 700.0) < -80.0, "it gives way: {:.1} dB", level(0.0, 700.0));
        assert!(level(1.0, 300.0).abs() < 0.5 && level(1.0, 700.0).abs() < 0.1, "it passes: {:.1} dB", level(1.0, 700.0));
        for mode in [0.0, 1.0] {
            let sides = |edits: &[(usize, f32)]| {
                let mut all = vec![(f::MODE, mode)];
                all.extend(edits);
                let params = plain(&all);
                let [l, r] = play(48000.0, 0.0, 5.0, &|_| params.clone(), &whole, &chord(0.6));
                let (mid, side): (Vec<f32>, Vec<f32>) = l[48000..].iter().zip(&r[48000..]).map(|(l, r)| ((l + r) * 0.5, (l - r) * 0.5)).unzip();
                db(rms(&side) / rms(&mid))
            };
            assert!(sides(&[]) < -100.0, "what is in the middle stays there");
            assert!(sides(&[(f::SPREAD, 100.0)]) > -9.0, "spread: {:.1} dB", sides(&[(f::SPREAD, 100.0)]));
            assert!(sides(&[(f::SPREAD, 100.0), (f::WIDTH, 0.0)]) < -100.0);
        }
    }

    #[test]
    fn it_waits_for_a_sound_and_lets_go_when_the_song_stops() {
        // Switched on in silence, the chord comes 1.2 s later.
        let params = plain(&[]);
        let [l, _] = play(48000.0, 0.0, 6.0, &|_| params.clone(), &whole, &|t| if (1.2..2.0).contains(&t) { tones(&CHORD, t) } else { [0.0; 2] });
        assert!(db(rms(&l[192000..]) / (2f64.sqrt() * 0.15)).abs() < 1.0, "{:.1} dB", db(rms(&l[192000..])));
        // Playing, then stopped.
        let mut freeze = Freeze::new(48000.0);
        let mut levels = Vec::new();
        for block in 0..3000u64 {
            let mut buf = Block::default();
            for i in 0..SLICE {
                let t = (block * SLICE as u64 + i as u64) as f64 / 48000.0;
                let [l, r] = if t < 1.0 { tones(&CHORD, t) } else { [0.0; 2] };
                (buf.l[i], buf.r[i]) = (l as f32, r as f32);
            }
            let beat = (block * SLICE as u64) as f64 * 2.0 / 48000.0;
            let ctx = Context { sample_rate: 48000.0, beat, position: beat, beats_per_sample: 2.0 / 48000.0, len: SLICE, tempo: TEMPO, playing: block < 1500, frame: block * SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            freeze.process(&ctx, &params, &mut buf);
            levels.push(rms(&buf.l));
        }
        assert!(db(levels[1480]) > -20.0 && levels[2500..].iter().all(|v| *v == 0.0), "{:.1} dB, then {:.1}", db(levels[1480]), db(levels[2500]));
    }

    #[test]
    fn every_preset_holds_what_is_played_and_none_is_too_loud() {
        // A chord struck every half second.
        let input = |t: f64| tones(&CHORD, t).map(|v| v * (-(t % 0.5) / 0.3).exp());
        let presets = crate::presets::built_in("Freeze");
        assert!(presets.len() >= 4);
        for preset in presets {
            let mut device = crate::model::Device::create("Freeze", crate::model::Uid(1)).unwrap();
            preset.apply(&mut device);
            device.params[f::FREEZE].value = 1.0;
            let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            let mut freeze = Freeze::new(48000.0);
            let (mut came, mut held, mut loudest) = (Vec::new(), Vec::new(), 0f32);
            for block in 0..6000u64 {
                let mut buf = Block::default();
                for i in 0..SLICE {
                    let [l, r] = input((block * SLICE as u64 + i as u64) as f64 / 48000.0);
                    (buf.l[i], buf.r[i]) = (l as f32, r as f32);
                }
                let beat = (block * SLICE as u64) as f64 * 2.0 / 48000.0;
                let ctx = Context { sample_rate: 48000.0, beat, position: beat, beats_per_sample: 2.0 / 48000.0, len: SLICE, tempo: TEMPO, playing: true, frame: block * SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                came.extend_from_slice(&buf.l);
                freeze.process(&ctx, &params, &mut buf);
                loudest = loudest.max(peak(&buf, SLICE));
                held.extend(freeze.shown.l.iter().zip(&freeze.shown.r).map(|(l, r)| ((l * l + r * r) / 2.0).sqrt()));
            }
            let level = db(rms(&held[240000..]) / rms(&came[240000..]));
            assert!((-14.0..6.0).contains(&level) && loudest < 1.0, "{}: what it holds is {level:.1} dB of what came, {loudest:.2} at the loudest", preset.name);
        }
    }
}
