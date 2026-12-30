//! The FM Synth: six operators a voice, each a wave whose phase the others move as far as the matrix
//! has them (J. Chowning, "The Synthesis of Complex Audio Spectra by Means of Frequency Modulation",
//! 1973; moving the phase and not the pitch, as Yamaha's chips do, keeps the note where it is), with
//! up to eight of each a little apart as a unison.
//!
//! A stretch of samples at a time, an operator after those that move it, so nothing is late and most
//! of them run many samples at once. Only where operators go round in a circle, or one moves itself,
//! does something have to come from before: as in a DX7, the mean of what it was the last two times it
//! was looked at. A strong feedback turns to noise by how far apart those times are, so they are as far
//! apart as a DX7's samples (or near it, each output sample at 44.1 or 48 kHz) at any rate the voices
//! run at, what is fed back going evenly from one to the next.

use std::f64::consts::TAU;
use std::sync::{Arc, OnceLock};

use super::dsp::{Biquad, Block, Context, Expression, Glides, Instrument, NoteOn, Route, Routes, SLICE, midi_hz, param};
use super::oversample::{self, Decimator};
use super::synth::{Level, Table, level_for, tables};
use super::voices::{self, Drift, EnvShape, Envelope, Keys, LEAST_RELEASE, Lfo, Note, Ramp, STEAL_FADE, STRETCH, Took, UNISON, Unison, lfo_rate, ms, pan_gains, random};
use crate::audio_data::AudioBuffer;
use crate::model::fm::{self, OPS};
use crate::model::{self, poly};

const VOICES: usize = 16;
/// Room for as many voices as can be fading out after being taken.
const SPARE: usize = VOICES;
/// The most parameters notes' expressions move.
const ROUTES: usize = 64;
/// The most samples of a stretch, at the rate the voices run at.
const MOST: usize = STRETCH * oversample::FASTEST;
/// How loud an operator at full is: so that a chord fits.
const LOUD: f64 = 0.24;
/// How many samples a second a DX7 makes.
const DX7: f64 = 49096.0;
/// How far apart in time a unison's voices start, at most, in seconds: each is the note started a
/// little sooner, so its operators stand to one another as the note's do.
const APART: f64 = 0.04;
/// How many points a level goes down at most with the LFO: 48 dB.
const LFO_POINTS: f64 = 64.0;
/// How many points a level goes by each time velocity doubles, at full sensitivity.
const VELOCITY_POINTS: f64 = 20.0;
/// How many points full brightness is.
const BRIGHTNESS_POINTS: f64 = 24.0;
/// How fast the note, then each operator, wanders round its drift, in Hz: none in step.
const WANDERS: [f64; 1 + OPS] = [0.3, 0.23, 0.37, 0.29, 0.41, 0.19, 0.33];
/// How many new values noise has a cycle.
const NOISE_STEPS: f64 = 16.0;
/// Below this what comes out is taken away: operators at one pitch, or a half sine, stand off the
/// middle, and a note would thump as it comes and goes.
const LOWEST: f64 = 8.0;

/// The samples of a stretch counted from 0, and how many a ramp has stepped by each: for a phase
/// going faster or slower along it.
const COUNT: [f64; MOST] = {
    let mut count = [0.0; MOST];
    let mut k = 1;
    while k < MOST {
        count[k] = k as f64;
        k += 1;
    }
    count
};

/// The sine of `x` cycles: brought within a quarter either side of none, where a polynomial is it to
/// 1e-9. With nothing in it to look up or decide, the processor works out several at once.
#[inline(always)]
pub(super) fn sine(x: f64) -> f64 {
    // Adding and taking away this rounds to a whole number.
    const ROUND: f64 = 6755399441055744.0;
    let r = x - ((x + ROUND) - ROUND);
    let u = (0.25 - (r.abs() - 0.25).abs()) * TAU;
    let u2 = u * u;
    let s = u * (1.0 + u2 * (-1.0 / 6.0 + u2 * (1.0 / 120.0 + u2 * (-1.0 / 5040.0 + u2 * (1.0 / 362880.0 + u2 * (-1.0 / 39916800.0 + u2 * (1.0 / 6227020800.0)))))));
    s.copysign(r)
}

/// The waves that are neither the sine nor the Polysynth's, band-limited as those are.
fn own_waves() -> &'static [Table; 3] {
    static WAVES: OnceLock<[Table; 3]> = OnceLock::new();
    WAVES.get_or_init(|| {
        let sine = |p: f64| (TAU * p).sin();
        [Table::build(1, |_, p| sine(p) * sine(p).abs()), Table::build(1, |_, p| sine(p).max(0.0)), Table::build(1, |_, p| if p < 0.5 { sine(2.0 * p) } else { 0.0 })]
    })
}

/// What an operator turns through, ready to be read.
#[derive(Clone, Copy)]
enum Wave {
    Sine,
    Table(&'static Table, Level),
    Noise(u32),
}

impl Wave {
    /// `fm::WAVES[index]` for an operator at `hz`, as `rate` holds it.
    fn new(index: usize, hz: f64, rate: f64, seed: u32) -> Self {
        let level = || level_for(hz, rate);
        match index {
            1..=3 => Wave::Table(&own_waves()[index - 1], level()),
            4..=6 => Wave::Table(&tables().classic[index - 3], level()),
            fm::NOISE => Wave::Noise(seed),
            _ => Wave::Sine,
        }
    }

    fn at(&self, x: f64) -> f64 {
        match self {
            Wave::Sine => sine(x),
            Wave::Table(table, level) => table.level(0, *level, x),
            Wave::Noise(seed) => {
                let step = x * NOISE_STEPS;
                let from = step.floor();
                let value = |k: i64| {
                    let mut h = (k as u32 ^ seed).wrapping_mul(0x9E37_79B9);
                    h = (h ^ (h >> 15)).wrapping_mul(0x85EB_CA6B);
                    h ^= h >> 13;
                    h = h.wrapping_mul(0xC2B2_AE35);
                    (h ^ (h >> 16)) as f64 / u32::MAX as f64 * 2.0 - 1.0
                };
                let (a, b) = (value(from as i64), value(from as i64 + 1));
                a + (b - a) * (step - from)
            }
        }
    }
}

/// An operator's settings.
#[derive(Clone, Copy)]
struct Op {
    on: bool,
    /// Its pitch: how many semitones over the note, or how many Hz.
    over: f64,
    hz: Option<f64>,
    wave: usize,
    start: f64,
    level: f64,
    velocity: f64,
    follow: f64,
    pan: f64,
    key_point: f64,
    /// How far the keys below and above take it, and by which curve.
    keys: [(f64, usize); 2],
    key_rate: f64,
    env: EnvShape,
}

/// What a note plays with: the parameters as they are for it.
struct Settings {
    gain: f64,
    /// How many times as far everything moves everything else.
    brightness: f64,
    tune: f64,
    glide: f64,
    unison: Unison,
    detune: f64,
    width: f64,
    drift: f64,
    lfo_wave: model::lfo::Wave,
    lfo_rate: f64,
    lfo_sync: usize,
    lfo_delay: f64,
    lfo_pitch: f64,
    lfo_level: f64,
    pitch_reach: f64,
    pitch_env: EnvShape,
    out: [f64; OPS],
    amounts: [[f64; OPS]; OPS],
    ops: [Op; OPS],
    pans: [[(f64, f64); OPS]; UNISON],
}

impl Settings {
    /// From each parameter's `value`, its times in samples at `sr`.
    fn read(value: &dyn Fn(usize) -> f64, sr: f64) -> Self {
        let pick = |i: usize| value(i).round().max(0.0) as usize;
        let share = |i: usize| value(i) / 100.0;
        let times = |base: usize| std::array::from_fn(|k| ms(value(base + k), sr));
        let levels = |base: usize| std::array::from_fn(|k| share(base + k));
        let mut settings = Self {
            gain: LOUD * 10f64.powf(value(fm::VOLUME) / 20.0),
            brightness: 2f64.powf(share(fm::BRIGHTNESS) * BRIGHTNESS_POINTS / 8.0) * fm::FURTHEST,
            tune: value(fm::TUNE),
            glide: value(fm::GLIDE),
            unison: Unison::new(pick(fm::UNISON).clamp(1, UNISON), share(fm::BLEND)),
            detune: share(fm::DETUNE),
            width: share(fm::WIDTH),
            drift: share(fm::DRIFT) * std::f64::consts::FRAC_1_SQRT_2,
            lfo_wave: fm::LFO_WAVES[pick(fm::LFO_SHAPE).min(fm::LFO_WAVES.len() - 1)],
            lfo_rate: value(fm::LFO_RATE),
            lfo_sync: pick(fm::LFO_SYNC),
            lfo_delay: value(fm::LFO_DELAY) / 1000.0,
            lfo_pitch: share(fm::LFO_PITCH),
            lfo_level: share(fm::LFO_LEVEL),
            pitch_reach: value(fm::PITCH_ENV),
            pitch_env: EnvShape::even(times(fm::PITCH_TIMES), levels(fm::PITCH_LEVELS)),
            out: std::array::from_fn(|o| fm::gain(value(fm::OUT_BASE + o))),
            amounts: std::array::from_fn(|from| std::array::from_fn(|to| fm::gain(value(fm::amount(from, to))))),
            ops: std::array::from_fn(|o| {
                let at = |field: usize| fm::op(o, field);
                let detune = share(at(fm::OP_DETUNE));
                let mut times: [f64; 4] = times(at(fm::TIMES));
                times[3] = times[3].max(ms(LEAST_RELEASE, sr));
                Op {
                    on: value(at(fm::ON)) >= 0.5,
                    over: 12.0 * (fm::ratio(pick(at(fm::RATIO))) * (1.0 + share(at(fm::FINE)))).log2() + detune,
                    hz: (value(at(fm::FIXED)) >= 0.5).then(|| value(at(fm::FREQ)) * 2f64.powf(detune / 12.0)),
                    wave: pick(at(fm::WAVE)),
                    start: share(at(fm::START)),
                    level: value(at(fm::LEVEL)),
                    velocity: share(at(fm::VELOCITY)),
                    follow: share(at(fm::FOLLOW)),
                    pan: share(at(fm::PAN)),
                    key_point: value(at(fm::KEY_POINT)),
                    keys: [(share(at(fm::KEY_LEFT)), pick(at(fm::LEFT_CURVE))), (share(at(fm::KEY_RIGHT)), pick(at(fm::RIGHT_CURVE)))],
                    key_rate: share(at(fm::KEY_RATE)),
                    env: EnvShape::points(times, levels(at(fm::LEVELS))),
                }
            }),
            pans: [[(0.0, 0.0); OPS]; UNISON],
        };
        for (u, (_, place)) in settings.unison.places.iter().enumerate() {
            for (o, op) in settings.ops.iter().enumerate() {
                settings.pans[u][o] = pan_gains(op.pan + place * settings.width);
            }
        }
        settings
    }
}

impl Op {
    /// How loud it is for the key `pitch` played at `velocity`, apart from its envelope and the LFO.
    fn loud(&self, pitch: f64, velocity: f64) -> f64 {
        let octaves = (pitch - self.key_point) / 12.0;
        let (depth, curve) = self.keys[(octaves >= 0.0) as usize];
        let level = (self.level + depth * fm::key_points(octaves.abs(), curve)).min(100.0);
        fm::gain(level) * 2f64.powf(self.velocity * VELOCITY_POINTS / 8.0 * (velocity.max(1e-3) / fm::NOMINAL_VELOCITY).log2())
    }
}

/// The operators that sound or move one that does, in the order they are worked out: those that move
/// others first, ones that go round in a circle together.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Plan {
    /// Which operators move each (by bits), and which are heard: what it was made for.
    into: [u8; OPS],
    heard: u8,
    groups: [Group; OPS],
    count: usize,
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Group {
    ops: [u8; OPS],
    count: u8,
    /// Whether it goes round: several operators in a circle, or one moving itself.
    round: bool,
}

/// The bits set in `mask`, lowest first.
fn bits(mask: u8) -> impl Iterator<Item = usize> {
    (0..OPS).filter(move |o| mask & (1 << o) != 0)
}

impl Plan {
    fn new(into: [u8; OPS], heard: u8) -> Self {
        // Everything that gets to each, however many steps on.
        let mut from = into;
        for via in 0..OPS {
            for o in 0..OPS {
                if from[o] & (1 << via) != 0 {
                    from[o] |= from[via];
                }
            }
        }
        let mut left = bits(heard).fold(heard, |all, o| all | from[o]);
        let mut plan = Self { into, heard, ..Self::default() };
        while left != 0 {
            // The highest operator nothing outside its own circle still has to come before.
            let circle = |o: usize| bits(from[o] & left).filter(|p| from[*p] & (1 << o) != 0).fold(1u8 << o, |all, p| all | 1 << p);
            let Some(next) = (0..OPS).rev().filter(|o| left & (1 << o) != 0).find(|o| from[*o] & left & !circle(*o) == 0) else { break };
            let ring = circle(next);
            let group = &mut plan.groups[plan.count];
            for o in (0..OPS).rev().filter(|o| ring & (1 << o) != 0) {
                group.ops[group.count as usize] = o as u8;
                group.count += 1;
            }
            group.round = from[next] & (1 << next) != 0;
            plan.count += 1;
            left &= !ring;
        }
        plan
    }

    fn groups(&self) -> &[Group] {
        &self.groups[..self.count]
    }
}

impl Group {
    fn ops(&self) -> impl Iterator<Item = usize> + '_ {
        self.ops[..self.count as usize].iter().map(|o| *o as usize)
    }
}

/// One of a unison's voices: where each operator is in its cycle and how far it turns each sample, how
/// loud it is on each side, and what it last was where it goes round.
#[derive(Clone)]
struct Strand {
    phases: [f64; OPS],
    turns: [Ramp; OPS],
    sides: [[Ramp; 2]; OPS],
    /// What each feeds back: what it was when last looked at, and what goes round from then, as it was
    /// and as it will be the next time.
    seen: [f64; OPS],
    fed: [[f64; 2]; OPS],
    /// How many samples ago that was.
    since: usize,
}

impl Default for Strand {
    fn default() -> Self {
        Self { phases: [0.0; OPS], turns: Default::default(), sides: Default::default(), seen: [0.0; OPS], fed: [[0.0; 2]; OPS], since: 0 }
    }
}

struct Voice {
    note: Note,
    strands: Vec<Strand>,
    envs: [Envelope; OPS],
    pitch_env: Envelope,
    lfo: Lfo,
    /// Each operator's level, and how far each moves each.
    gains: [Ramp; OPS],
    amounts: [[Ramp; OPS]; OPS],
    /// The last way the operators were joined, and the order that gave.
    plan: Plan,
    /// What its luck goes by: the note's own, and where drawing from it has got to.
    seed: u32,
    luck: u32,
    drifts: [Drift; 1 + OPS],
}

impl voices::Voice for Voice {
    fn note(&self) -> &Note {
        &self.note
    }

    fn note_mut(&mut self) -> &mut Note {
        &mut self.note
    }
}

impl Voice {
    fn new() -> Self {
        Self { note: Note::default(), strands: vec![Strand::default(); UNISON], envs: Default::default(), pitch_env: Envelope::default(), lfo: Lfo::default(), gains: Default::default(), amounts: Default::default(), plan: Plan::default(), seed: 1, luck: 1, drifts: Default::default() }
    }

    /// Starts its envelopes and LFO, from where they are.
    fn start(&mut self) {
        self.envs.iter_mut().for_each(Envelope::start);
        self.pitch_env.start();
        self.lfo = Lfo::default();
    }

    /// Puts every operator of every strand where it starts, at `hz` each: at their Start or, at
    /// random, anywhere; the strands past the first as if the note had begun a little sooner.
    fn place(&mut self, s: &Settings, hz: &[f64; OPS], anywhere: bool) {
        // Every note alike, its strands are as far apart in each.
        let mut lags = if anywhere { self.seed ^ 0x5bd1_e995 | 1 } else { 0x2545_f491 };
        let off: [f64; OPS] = std::array::from_fn(|_| if anywhere { random(&mut self.luck) } else { 0.0 });
        for (u, strand) in self.strands.iter_mut().enumerate() {
            let sooner = if u == 0 { 0.0 } else { APART * random(&mut lags) };
            strand.phases = std::array::from_fn(|o| s.ops[o].start + off[o] + (hz[o] * sooner).fract());
            (strand.seen, strand.fed, strand.since) = ([0.0; OPS], [[0.0; 2]; OPS], 0);
        }
    }
}

/// What a stretch of a voice is worked out with that is the same for every voice.
struct Stretch<'a> {
    /// Output samples in it, and at the rate the voices run at.
    n: usize,
    m: usize,
    sr: f64,
    fast: f64,
    tempo: f64,
    tuning: usize,
    root: f64,
    scale: Option<&'a [f64]>,
    anywhere: bool,
}

pub struct FmSynth {
    voices: Vec<Voice>,
    keys: Keys,
    glides: Glides,
    routes: Vec<Route>,
    /// Which parameters go from one value to the next with nothing between.
    stepped: Vec<bool>,
    tuning: Option<Arc<Vec<f64>>>,
    /// Where the voices sound, faster than the output, and what brings them down from it.
    fast: [[f64; SLICE * oversample::FASTEST]; 2],
    decimator: Decimator,
    middle: Biquad,
    /// How many samples no voice has sounded.
    quiet: usize,
    held: Option<(Vec<f32>, Settings)>,
    scratch: Box<[[[f64; MOST]; OPS]; 2]>,
}

impl FmSynth {
    pub fn new(sample_rate: f64) -> Self {
        // Made here, not while playing.
        tables();
        own_waves();
        let stepped = crate::model::Device::create("FM Synth", crate::model::Uid(0)).map_or_else(Vec::new, |d| d.params.iter().map(|p| p.stepped()).collect());
        let mut middle = Biquad::default();
        middle.highpass(LOWEST, sample_rate);
        Self {
            voices: (0..VOICES + SPARE).map(|_| Voice::new()).collect(),
            keys: Keys::default(),
            glides: Glides::new(),
            routes: Vec::with_capacity(ROUTES),
            stepped,
            tuning: None,
            fast: [[0.0; SLICE * oversample::FASTEST]; 2],
            decimator: Decimator::default(),
            middle,
            quiet: usize::MAX,
            held: None,
            scratch: Box::new([[[0.0; MOST]; OPS]; 2]),
        }
    }
}

/// The key `preview` plays.
pub const NOTE: u8 = 60;

/// One note, held, for `seconds` at `rate`, both sides together: for the editor to draw.
pub fn preview(params: &[f32], seconds: f32, rate: f32) -> Vec<f32> {
    let mut synth = FmSynth::new(rate as f64);
    synth.note_on(NoteOn::held(NOTE, fm::NOMINAL_VELOCITY as f32), params);
    let mut out = Vec::new();
    for frame in 0..(seconds * rate / SLICE as f32).ceil() as u64 {
        let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: frame * SLICE as u64, scale: 0, swing: Default::default(), oversample: 2, behind: 0.0 };
        let mut block = Block::default();
        synth.render(&ctx, params, &[], &mut block);
        out.extend(block.l.iter().zip(&block.r).map(|(l, r)| (l + r) / 2.0));
    }
    out
}

impl Instrument for FmSynth {
    fn note_on(&mut self, note: NoteOn, params: &[f32]) {
        let mode = param(params, fm::VOICES, 0.0).round() as usize;
        if note.is_off() {
            self.keys.release(&mut self.voices, note, mode, false);
            return;
        }
        match self.keys.start(&mut self.voices, VOICES, mode, param(params, fm::GLIDE, 0.0) > 0.5, note.pitch, note.pitch, note, false) {
            Took::Slid(_) => {}
            Took::Again(i) => self.voices[i].start(),
            Took::Free(i) => {
                let v = &mut self.voices[i];
                v.seed = super::dsp::note_seed(&note);
                v.luck = v.seed;
                v.drifts = Drift::several(&mut v.luck);
                v.gains = Default::default();
                // An envelope starts from where it ends, as it would had the note been let go before.
                for (o, env) in v.envs.iter_mut().enumerate() {
                    *env = Envelope::at(param(params, fm::op(o, fm::LEVELS + 3), 0.0) / 100.0);
                }
                v.pitch_env = Envelope::at(param(params, fm::PITCH_LEVELS + 3, 0.0) / 100.0);
                v.start();
            }
        }
    }

    fn express(&mut self, routes: &[Route]) {
        self.routes.clear();
        self.routes.extend(routes.iter().take(ROUTES));
    }

    fn follow_tuning(&mut self, cents: Option<&Arc<Vec<f64>>>) {
        if self.tuning.as_ref().map(Arc::as_ptr) != cents.map(Arc::as_ptr) {
            self.tuning = cents.cloned();
        }
    }

    fn expression(&mut self, e: Expression) {
        self.keys.express(&mut self.voices, e);
    }

    fn release_all(&mut self) {
        self.keys.release_all(&mut self.voices);
    }

    fn release_timed(&mut self) {
        self.keys.release_timed(&mut self.voices);
    }

    fn kill_all(&mut self) {
        self.keys.kill_all(&mut self.voices);
    }

    fn rests(&self, _ctx: &Context, _params: &[f32]) -> Option<super::rest::After> {
        (!self.voices.iter().any(|v| v.note.active)).then(|| super::rest::After::fed(0.5))
    }

    fn render(&mut self, ctx: &Context, params: &[f32], _samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let sr = ctx.sample_rate as f64;
        let knobs = self.glides.begin(params, ctx.len);
        let os = ctx.oversample.clamp(1, oversample::FASTEST);
        self.decimator.set(os);
        let sounding = self.voices.iter().any(|v| v.note.active);
        self.quiet = if sounding { 0 } else { self.quiet.saturating_add(ctx.len) };
        // For as long after the last as the lowpass and what holds the middle ring.
        if self.quiet as f64 > sr {
            return;
        }
        for side in &mut self.fast {
            side[..ctx.len * os].fill(0.0);
        }
        let routes = Routes::new(&self.routes);
        let scale = self.tuning.clone();
        let everywhere = self.keys.everywhere();
        let steady = !knobs.moved(0..params.len());
        if steady && self.held.as_ref().is_none_or(|(held, _)| held.as_slice() != params) {
            let stepped = &self.stepped;
            let settings = Settings::read(&|k| if stepped.get(k).copied().unwrap_or(true) { param(params, k, 0.0) } else { knobs.at(k, ctx.len - 1, 0.0) }, sr);
            match &mut self.held {
                Some((held, at)) => {
                    held.clear();
                    held.extend_from_slice(params);
                    *at = settings;
                }
                None => self.held = Some((params.to_vec(), settings)),
            }
        }
        let (stepped, fast, held, scratch) = (&self.stepped, &mut self.fast, &self.held, &mut self.scratch);
        let mut i = 0;
        while sounding && i < ctx.len {
            let n = (ctx.len - i).min(STRETCH);
            // Where the knobs are by the end of this stretch.
            let knob = |k: usize| if stepped.get(k).copied().unwrap_or(true) { param(params, k, 0.0) } else { knobs.at(k, i + n - 1, 0.0) };
            let fresh;
            let shared = match held.as_ref().filter(|_| steady) {
                Some((_, settings)) => settings,
                None => {
                    fresh = Settings::read(&knob, sr);
                    &fresh
                }
            };
            let stretch = Stretch {
                n,
                m: n * os,
                sr,
                fast: sr * os as f64,
                tempo: ctx.tempo.max(1.0),
                tuning: (param(params, fm::TUNING, 0.0).round() as usize).min(poly::TUNINGS.len() - 1),
                root: param(params, fm::TUNING_ROOT, 0.0).round(),
                scale: scale.as_deref().map(|s| s.as_slice()),
                anywhere: param(params, fm::PHASE, 1.0) < 0.5,
            };
            for v in self.voices.iter_mut().filter(|v| v.note.active) {
                // The note's expression comes a block at a time: evenly over it, to where it is now.
                let near = if v.note.begun { n as f64 / (ctx.len - i) as f64 } else { 1.0 };
                v.note.follow(&everywhere, near);
                if ctx.beat + i as f64 * ctx.beats_per_sample >= v.note.end {
                    v.note.releasing = true;
                }
                let (pressure, timbre, bend) = (v.note.expressed[1].clamp(0.0, 1.0), v.note.expressed[2].clamp(-0.5, 0.5), v.note.expressed[0]);
                let shift = routes.note(pressure, timbre * 2.0, bend);
                let own = shift.moved().then(|| Settings::read(&|k| shift.value(k, knob(k)), sr));
                let [left, right] = &mut *fast;
                let span = i * os..(i + n) * os;
                v.play(own.as_ref().unwrap_or(&shared), &stretch, [&mut left[span.clone()], &mut right[span]], scratch);
            }
            i += n;
        }
        let mut mix = [[0f64; SLICE]; 2];
        let [left, right] = &mut mix;
        let n = ctx.len * os;
        self.decimator.run([&self.fast[0][..n], &self.fast[1][..n]], [&mut left[..ctx.len], &mut right[..ctx.len]]);
        for (channel, (out, mix)) in [&mut out.l, &mut out.r].into_iter().zip(&mix).enumerate() {
            for (out, x) in out.iter_mut().zip(&mix[..ctx.len]) {
                *out += self.middle.run(*x, channel) as f32;
            }
        }
    }
}

impl Voice {
    /// A stretch of the note into `mix`.
    fn play(&mut self, s: &Settings, stretch: &Stretch, mix: [&mut [f64]; 2], scratch: &mut [[[f64; MOST]; OPS]; 2]) {
        let Stretch { n, m, sr, fast, .. } = *stretch;
        // How long what moves has to get there: a voice starts where it is.
        let glide = self.note.begun.then_some(m);
        if self.note.releasing {
            self.envs.iter_mut().for_each(Envelope::release);
            self.pitch_env.release();
        }
        let lfo = self.lfo.advance(lfo_rate(s.lfo_sync, s.lfo_rate, 0.0, 60.0, stretch.tempo), s.lfo_delay, s.lfo_wave, n, sr, &mut self.luck);
        self.note.slide(s.glide, n, sr);
        let pitch = self.note.pitch;
        let mut drifts = [0.0; 1 + OPS];
        for ((drift, own), hz) in drifts.iter_mut().zip(&mut self.drifts).zip(WANDERS) {
            *drift = s.drift * own.advance(hz * n as f64 / sr);
        }
        let key = poly::tuned(pitch + s.tune, stretch.tuning, stretch.root, stretch.scale) + self.note.expressed[0] + s.pitch_reach * self.pitch_env.advance(&s.pitch_env, n as f64) + s.lfo_pitch * lfo + drifts[0];
        // Each operator's pitch, its envelope (sooner up the keys) and its level.
        let hz: [f64; OPS] = std::array::from_fn(|o| s.ops[o].hz.unwrap_or_else(|| midi_hz(key + s.ops[o].over + drifts[1 + o])));
        let mut gains = [Ramp::default(); OPS];
        for (o, op) in s.ops.iter().enumerate() {
            // Twice as soon each octave up, at full.
            let sooner = if op.key_rate == 0.0 { 1.0 } else { 2f64.powf(op.key_rate * (pitch - 60.0) / 12.0) };
            let level = self.envs[o].advance(&op.env, n as f64 * sooner);
            let mut loud = 0.0;
            if op.on && level > 0.0 {
                // Quieter the lower the LFO, and out where the rate can't hold it.
                let lfo = if s.lfo_level * op.follow == 0.0 { 1.0 } else { 2f64.powf(-LFO_POINTS / 8.0 * s.lfo_level * op.follow * (0.5 - 0.5 * lfo)) };
                loud = op.loud(pitch, self.note.velocity) * fm::gain(level * 100.0) * lfo * ((0.45 - hz[o] / fast) / 0.05).clamp(0.0, 1.0);
            }
            // From nothing, however fast its attack: one that starts at its Start is no step.
            gains[o] = self.gains[o].stretch(loud, Some(m));
        }
        // Who moves whom, at any time in the stretch.
        let mut amounts = [[Ramp::default(); OPS]; OPS];
        let mut into = [0u8; OPS];
        let sounds = |g: &Ramp| g.at != 0.0 || g.step != 0.0;
        for from in 0..OPS {
            for to in 0..OPS {
                let ramp = self.amounts[from][to].stretch(s.amounts[from][to] * s.brightness, glide);
                if sounds(&ramp) && sounds(&gains[from]) && sounds(&gains[to]) {
                    into[to] |= 1 << from;
                }
                amounts[from][to] = ramp;
            }
        }
        let heard = (0..OPS).filter(|o| s.out[*o] > 0.0 && sounds(&gains[*o])).fold(0u8, |all, o| all | 1 << o);
        if (self.plan.into, self.plan.heard) != (into, heard) {
            self.plan = Plan::new(into, heard);
        }
        let plan = self.plan;
        if !self.note.begun {
            self.place(s, &hz, stretch.anywhere);
        }
        if self.note.stolen {
            self.note.fade = (self.note.fade - n as f64 / (STEAL_FADE * sr)).max(0.0);
        }
        let level = s.gain * if self.note.stolen { self.note.fade } else { 1.0 };
        let across = pan_gains(self.note.expressed[3]);
        let waves: [Wave; OPS] = std::array::from_fn(|o| Wave::new(s.ops[o].wave, hz[o], sr, self.seed.rotate_left(o as u32 * 5)));
        // How often what goes round is looked at, in samples.
        let every = m / n * (sr / DX7).round().max(1.0) as usize;
        let [left, right] = mix;
        for (u, (cents, _)) in s.unison.places.iter().enumerate() {
            let strand = &mut self.strands[u];
            let apart = 2f64.powf(cents * s.detune / 12.0);
            let turns: [Ramp; OPS] = std::array::from_fn(|o| strand.turns[o].stretch(hz[o] / fast * if s.ops[o].hz.is_some() { 1.0 } else { apart }, glide));
            let [out, phases] = &mut *scratch;
            for row in out.iter_mut().chain(phases.iter_mut()) {
                row[..m].fill(0.0);
            }
            strand.run(&plan, m, &turns, &gains, &amounts, &waves, every, out, phases);
            for o in 0..OPS {
                let (l, r) = s.pans[u][o];
                let loud = s.unison.level(u, s.out[o] * level);
                let sides = [strand.sides[o][0].stretch(l * across.0 * loud, glide), strand.sides[o][1].stretch(r * across.1 * loud, glide)];
                if plan.heard & (1 << o) == 0 {
                    continue;
                }
                for (side, mix) in sides.iter().zip([&mut *left, &mut *right]) {
                    for ((mix, x), k) in mix.iter_mut().zip(&out[o]).zip(&COUNT) {
                        *mix += x * (side.at + (k + 1.0) * side.step);
                    }
                }
            }
        }
        self.note.begun = true;
        // Over once nothing heard comes any more; one whose End is no silence fades out.
        let mut heard = (0..OPS).filter(|o| s.ops[*o].on && s.out[*o] > 0.0).map(|o| &self.envs[o]);
        if self.note.stolen {
            self.note.active = self.note.fade > 0.0;
        } else if heard.all(Envelope::over) {
            let silent = self.gains.iter().zip(&s.out).all(|(g, out)| g.at * out == 0.0);
            (self.note.active, self.note.stolen, self.note.fade) = (!silent, true, 1.0);
        }
    }
}

impl Strand {
    /// `m` samples of every operator in `plan` into `out`, each times its gain.
    #[allow(clippy::too_many_arguments)]
    fn run(&mut self, plan: &Plan, m: usize, turns: &[Ramp; OPS], gains: &[Ramp; OPS], amounts: &[[Ramp; OPS]; OPS], waves: &[Wave; OPS], every: usize, out: &mut [[f64; MOST]; OPS], phases: &mut [[f64; MOST]; OPS]) {
        for group in plan.groups() {
            let together = group.ops().fold(0u8, |all, o| all | 1 << o);
            for o in group.ops() {
                let (at, Ramp { at: turn, step }) = (self.phases[o], turns[o]);
                let x = &mut phases[o][..m];
                for (x, k) in x.iter_mut().zip(&COUNT) {
                    *x = at + k * turn + 0.5 * k * (k + 1.0) * step;
                }
                for from in bits(plan.into[o] & !together) {
                    let by = amounts[from][o];
                    for ((x, y), k) in x.iter_mut().zip(&out[from]).zip(&COUNT) {
                        *x += y * (by.at + (k + 1.0) * by.step);
                    }
                }
                if group.round {
                    continue;
                }
                let gain = gains[o];
                let level = |k: &f64| gain.at + (k + 1.0) * gain.step;
                let out = out[o][..m].iter_mut().zip(&*x).zip(&COUNT);
                match waves[o] {
                    Wave::Sine => out.for_each(|((y, x), k)| *y = sine(*x) * level(k)),
                    wave => out.for_each(|((y, x), k)| *y = wave.at(*x) * level(k)),
                }
            }
            if group.round {
                self.go_round(group, plan, m, gains, amounts, waves, every, phases, out);
            }
        }
        self.since = (self.since + m) % every;
        // Those not worked out turn on all the same.
        for (o, phase) in self.phases.iter_mut().enumerate() {
            let k = m as f64;
            *phase += k * turns[o].at + 0.5 * k * (k + 1.0) * turns[o].step;
        }
    }

    /// The operators of a group that goes round, a sample at a time: each moved by those before it as
    /// they are, by itself and those after it as they were a moment ago.
    #[allow(clippy::too_many_arguments)]
    fn go_round(&mut self, group: &Group, plan: &Plan, m: usize, gains: &[Ramp; OPS], amounts: &[[Ramp; OPS]; OPS], waves: &[Wave; OPS], every: usize, phases: &[[f64; MOST]; OPS], out: &mut [[f64; MOST]; OPS]) {
        for k in 0..m {
            let along = (k + 1) as f64;
            let since = (self.since + k) % every;
            if since == 0 {
                group.ops().for_each(|o| self.fed[o][0] = self.fed[o][1]);
            }
            let part = since as f64 / every as f64;
            let mut done = 0u8;
            for o in group.ops() {
                let mut x = phases[o][k];
                for from in group.ops().filter(|from| plan.into[o] & (1 << from) != 0) {
                    let by = amounts[from][o].at + along * amounts[from][o].step;
                    x += by * if done & (1 << from) != 0 {
                        out[from][k]
                    } else {
                        let [was, next] = self.fed[from];
                        was + (next - was) * part
                    };
                }
                out[o][k] = waves[o].at(x) * (gains[o].at + along * gains[o].step);
                done |= 1 << o;
            }
            if since == 0 {
                for o in group.ops() {
                    self.fed[o][1] = (out[o][k] + self.seen[o]) / 2.0;
                    self.seen[o] = out[o][k];
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::ExpressionKind;
    use crate::audio::measure::{db, folded};
    use crate::model::{Device, ModSource, Uid};
    use rustfft::FftPlanner;
    use rustfft::num_complex::Complex;

    const RATE: f32 = 48000.0;
    const NOMINAL: f32 = 100.0 / 127.0;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = Device::create("FM Synth", Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// The first operator heard, the second not yet joined to it (at twice its pitch), both at full and
    /// held there, and nothing else; then `edits`.
    fn plain(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut all = vec![(fm::amount(1, 0), 0.0), (fm::amount(3, 2), 0.0), (fm::amount(5, 4), 0.0), (fm::amount(5, 5), 0.0), (fm::OUT_BASE, 100.0), (fm::OUT_BASE + 2, 0.0), (fm::OUT_BASE + 4, 0.0)];
        for o in 0..OPS {
            let at = |field: usize| fm::op(o, field);
            all.extend([(at(fm::ON), if o < 2 { 1.0 } else { 0.0 }), (at(fm::LEVEL), 100.0), (at(fm::VELOCITY), 0.0), (at(fm::KEY_RIGHT), 0.0), (at(fm::KEY_RATE), 0.0), (at(fm::OP_DETUNE), 0.0), (at(fm::RATIO), 2.0)]);
            all.extend([100.0, 100.0, 100.0, 0.0].iter().enumerate().map(|(k, l)| (at(fm::LEVELS + k), *l)));
        }
        all.push((fm::op(1, fm::RATIO), 3.0));
        all.extend_from_slice(edits);
        values(&all)
    }

    struct Player {
        synth: FmSynth,
        frame: u64,
        rate: f32,
        oversample: usize,
        len: usize,
    }

    impl Player {
        fn new(rate: f32) -> Self {
            Self { synth: FmSynth::new(rate as f64), frame: 0, rate, oversample: 4, len: SLICE }
        }

        /// `seconds` more, both sides.
        fn run(&mut self, params: &[f32], seconds: f32) -> [Vec<f32>; 2] {
            let mut out = [Vec::new(), Vec::new()];
            for _ in 0..(seconds * self.rate / self.len as f32).round() as u64 {
                let beat = self.frame as f64 / self.rate as f64 * 2.0;
                let ctx = Context { sample_rate: self.rate, beat, position: beat, beats_per_sample: 2.0 / self.rate as f64, len: self.len, tempo: 120.0, playing: true, frame: self.frame, scale: 0, swing: Default::default(), oversample: self.oversample, behind: 0.0 };
                let mut block = Block::default();
                self.synth.render(&ctx, params, &[], &mut block);
                out[0].extend_from_slice(&block.l[..self.len]);
                out[1].extend_from_slice(&block.r[..self.len]);
                self.frame += self.len as u64;
            }
            out
        }
    }

    /// `pitch` held for `seconds`, the left side.
    fn note(params: &[f32], pitch: u8, velocity: f32, seconds: f32) -> Vec<f32> {
        note_at(params, pitch, velocity, seconds, RATE, 4)
    }

    fn note_at(params: &[f32], pitch: u8, velocity: f32, seconds: f32, rate: f32, oversample: usize) -> Vec<f32> {
        let mut player = Player { oversample, ..Player::new(rate) };
        player.synth.note_on(NoteOn::held(pitch, velocity), params);
        let [l, _] = player.run(params, seconds);
        l
    }

    /// How loud `hz` is in `x` (at `rate`), in dB: what a sine there would have to be, wherever between
    /// two bins it falls.
    fn loud(x: &[f32], hz: f64, rate: f32) -> f64 {
        let n = x.len();
        let (mut sum, mut weight) = (Complex::new(0.0, 0.0), 0.0);
        for (i, v) in x.iter().enumerate() {
            let t = TAU * i as f64 / n as f64;
            let w = 0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos();
            sum += Complex::from_polar(*v as f64 * w, -TAU * hz * i as f64 / rate as f64);
            weight += w;
        }
        20.0 * (2.0 * sum.norm() / weight).max(1e-12).log10()
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }

    fn rms_db(x: &[f32]) -> f64 {
        20.0 * rms(x).max(1e-12).log10()
    }

    /// The strongest frequency in `x`, between bins by the parabola through the three round it.
    fn pitch_of(x: &[f32], rate: f32) -> f64 {
        let n = x.len().next_power_of_two() / 2;
        let mut s: Vec<Complex<f64>> = x[x.len() - n..].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let level = |k: usize| s[k].norm().max(1e-12).ln();
        let k = (2..n / 2 - 1).max_by(|a, b| level(*a).total_cmp(&level(*b))).unwrap();
        let (a, b, c) = (level(k - 1), level(k), level(k + 1));
        (k as f64 + 0.5 * (a - c) / (a - 2.0 * b + c)) * rate as f64 / n as f64
    }

    fn cents(a: f64, b: f64) -> f64 {
        1200.0 * (a / b).log2()
    }

    #[test]
    fn the_sine_is_one() {
        let most = (0..100000).map(|i| (i as f64 - 50000.0) * 0.000317).map(|x| (sine(x) - (TAU * x).sin()).abs()).fold(0.0, f64::max);
        assert!(most < 1e-8, "{most}");
    }

    #[test]
    fn an_operator_on_its_own_is_a_sine_on_the_note() {
        for rate in [44100.0, 48000.0, 96000.0] {
            let x = note_at(&plain(&[]), 69, NOMINAL, 1.0, rate, 4);
            assert!((loud(&x[x.len() - 16384..], 440.0, rate) - 20.0 * LOUD.log10()).abs() < 0.02, "at {rate}");
            assert!(db(folded(&x, 440.0, rate)) < -80.0, "at {rate}: {}", db(folded(&x, 440.0, rate)));
            assert!(cents(pitch_of(&x, rate), 440.0).abs() < 0.2);
        }
        // A ratio and as much as Fine more; and one in Hz, whatever the key.
        let x = note(&plain(&[(fm::op(0, fm::RATIO), 4.0), (fm::op(0, fm::FINE), 50.0)]), 57, NOMINAL, 0.7);
        assert!(cents(pitch_of(&x, RATE), 220.0 * 3.0 * 1.5).abs() < 0.2);
        for key in [40, 80] {
            let x = note(&plain(&[(fm::op(0, fm::FIXED), 1.0), (fm::op(0, fm::FREQ), 1234.0)]), key, NOMINAL, 0.7);
            assert!(cents(pitch_of(&x, RATE), 1234.0).abs() < 0.2);
        }
    }

    #[test]
    fn one_moves_another_as_far_as_its_points_say() {
        // The sidebands of a sine moved by another are Bessel functions of how far: at 76 points, three
        // halvings of 4 pi, J0 to J3 of pi / 2.
        let x = note(&plain(&[(fm::amount(1, 0), 76.0), (fm::op(1, fm::RATIO), 5.0)]), 57, NOMINAL, 1.0);
        let part = &x[x.len() - 32768..];
        for (hz, bessel) in [(220.0, 0.4720), (1100.0, 0.5668), (660.0, 0.5668), (1980.0, 0.2497), (1540.0, 0.2497), (2860.0, 0.0690)] {
            let (is, want) = (loud(part, hz, RATE), 20.0 * (LOUD * bessel).log10());
            assert!((is - want).abs() < 0.1, "{hz}: {is} for {want}");
        }
    }

    #[test]
    fn it_sounds_the_same_at_any_rate_and_oversampling_and_however_blocks_fall() {
        let bright = plain(&[(fm::amount(1, 0), 84.0), (fm::amount(1, 1), 72.0), (fm::op(0, fm::LEVELS + 2), 80.0)]);
        let reference: Vec<f64> = {
            let x = note(&bright, 57, NOMINAL, 0.8);
            (1..=20).map(|k| loud(&x[x.len() - 16384..], 220.0 * k as f64, RATE)).collect()
        };
        for (rate, oversample) in [(44100.0, 4), (96000.0, 4), (48000.0, 2), (48000.0, 1)] {
            let x = note_at(&bright, 57, NOMINAL, 0.8, rate, oversample);
            // As long a stretch of it, at the same time.
            let part = &x[x.len() - (16384.0 * rate / RATE) as usize..];
            for (k, want) in reference.iter().enumerate() {
                let is = loud(part, 220.0 * (k + 1) as f64, rate);
                assert!((is - want).abs() < 0.5 || is.max(*want) < -60.0, "harmonic {} at {rate} x{oversample}: {is} for {want}", k + 1);
            }
        }
        let whole = note(&bright, 57, NOMINAL, 0.5);
        for len in [16, 32, 48] {
            let mut player = Player { len, ..Player::new(RATE) };
            player.synth.note_on(NoteOn::held(57, NOMINAL), &bright);
            let [parts, _] = player.run(&bright, 0.5);
            let apart = whole.iter().zip(&parts).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
            assert!(apart < 1e-6, "in blocks of {len}: {apart}");
        }
    }

    #[test]
    fn its_feedback_is_a_dx7s() {
        // Its own recurrence, at its own rate, at its feedback of 3, 5 and, as it turns to noise with the
        // note still in it, 7.
        const WINDOW: usize = 16384;
        const WINDOWS: usize = 8;
        // How loud a harmonic is in the last windows. As noise it is up to 2 dB louder in one than in the
        // next, and which depends on the last bit of every sine: only their mean is the same everywhere.
        let mean = |x: &[f32], hz: f64, rate: f32| {
            let windows = x[x.len() - WINDOW * WINDOWS..].chunks(WINDOW);
            10.0 * (windows.map(|w| 10f64.powf(loud(w, hz, rate) / 10.0)).sum::<f64>() / WINDOWS as f64).log10()
        };
        for points in [60.0, 76.0, 92.0] {
            let reach = TAU * fm::FURTHEST * fm::gain(points as f64);
            let (mut a, mut b) = (0.0, 0.0);
            let theirs: Vec<f32> = (0..WINDOW * (WINDOWS + 1))
                .map(|i| {
                    (a, b) = ((TAU * 220.0 / 49096.0 * i as f64 + reach * (a + b) / 2.0).sin(), a);
                    (a * LOUD) as f32
                })
                .collect();
            for rate in [44100.0, 48000.0, 96000.0] {
                let ours = note_at(&plain(&[(fm::amount(0, 0), points)]), 57, NOMINAL, 3.2, rate, 4);
                let (partials, near) = if points > 80.0 { (2, 1.5) } else { (8, 1.0) };
                for k in 1..=partials {
                    let (is, want) = (mean(&ours, 220.0 * k as f64, rate), mean(&theirs, 220.0 * k as f64, 49096.0));
                    assert!((is - want).abs() < near || want < -80.0, "{points} at {rate}, harmonic {k}: {is} for {want}");
                }
            }
        }
    }

    #[test]
    fn two_that_go_round_apart_dont_touch_each_other() {
        for oversample in [1, 2, 4] {
            let play = |first: f32, second: f32| note_at(&plain(&[(fm::OUT_BASE, first), (fm::OUT_BASE + 1, second), (fm::amount(0, 0), 76.0), (fm::amount(1, 1), 70.0)]), 57, NOMINAL, 0.3, RATE, oversample);
            let (both, one, other) = (play(100.0, 100.0), play(100.0, 0.0), play(0.0, 100.0));
            let apart = both.iter().zip(&one).zip(&other).map(|((b, x), y)| (b - x - y).abs()).fold(0f32, f32::max);
            assert!(apart < 1e-6, "x{oversample}: {apart}");
        }
    }

    #[test]
    fn what_goes_past_the_output_doesnt_fold_back() {
        // Six radians at eight times a C5, which reaches past 60 kHz.
        let edits = [(fm::amount(1, 0), 92.0), (fm::op(1, fm::RATIO), 9.0)];
        let (os, without) = (note(&plain(&edits), 84, NOMINAL, 0.5), note_at(&plain(&edits), 84, NOMINAL, 0.5, RATE, 1));
        let f0 = midi_hz(84.0) as f32;
        assert!(db(folded(&os, f0, RATE)) < -80.0 && db(folded(&without, f0, RATE)) > -40.0, "{} and {}", db(folded(&os, f0, RATE)), db(folded(&without, f0, RATE)));
        // The other waves moved, too.
        for wave in 1..fm::NOISE {
            let x = note(&plain(&[(fm::amount(1, 0), 76.0), (fm::op(0, fm::WAVE), wave as f32)]), 84, NOMINAL, 0.5);
            assert!(db(folded(&x, f0, RATE)) < -60.0, "{}: {}", fm::WAVES[wave], db(folded(&x, f0, RATE)));
        }
    }

    #[test]
    fn an_envelope_goes_where_it_says_in_as_long_as_it_says() {
        // To 76 points in half a second, 18 dB down, as many each moment; then 100 ms to 60 and there.
        let params = plain(&[(fm::op(0, fm::TIMES + 1), 500.0), (fm::op(0, fm::LEVELS + 1), 76.0), (fm::op(0, fm::TIMES + 2), 100.0), (fm::op(0, fm::LEVELS + 2), 60.0), (fm::op(0, fm::TIMES + 3), 1000.0)]);
        let mut player = Player::new(RATE);
        player.synth.note_on(NoteOn::held(69, NOMINAL), &params);
        let [x, _] = player.run(&params, 1.0);
        let at = |x: &[f32], t: f32| rms_db(&x[(t * RATE) as usize - 240..(t * RATE) as usize + 240]);
        let top = at(&x, 0.01);
        for (t, down) in [(0.251, 9.03), (0.501, 18.06), (0.7, 30.1), (0.9, 30.1)] {
            assert!((top - at(&x, t) - down).abs() < 0.4, "{t}: {} for {down}", top - at(&x, t));
        }
        // All the way would take a second: from 60 points, 15 dB more in a third of the six tenths.
        player.synth.note_on(NoteOn::off(69), &params);
        let [x, _] = player.run(&params, 0.7);
        assert!((top - at(&x, 0.2) - 45.15).abs() < 0.8, "{}", top - at(&x, 0.2));
        assert!(x[(0.65 * RATE) as usize..].iter().all(|v| v.abs() < 1e-5), "it ends");
        assert!(player.synth.voices.iter().all(|v| !v.note.active));
    }

    #[test]
    fn a_note_starts_and_ends_without_a_click() {
        let steepest = |x: &[f32]| x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
        // An operator starting at the top of its cycle, as fast as it can; ended as fast; one whose End
        // isn't silence; and a voice taken for another.
        let params = plain(&[(fm::op(0, fm::START), 25.0), (fm::op(0, fm::TIMES), 1.0), (fm::op(0, fm::TIMES + 3), 1.0)]);
        let stays = plain(&[(fm::op(0, fm::LEVELS + 3), 90.0), (fm::op(0, fm::TIMES + 3), 1.0)]);
        for params in [params, stays] {
            let mut player = Player::new(RATE);
            player.synth.note_on(NoteOn::held(45, NOMINAL), &params);
            let [held, _] = player.run(&params, 0.2);
            player.synth.note_on(NoteOn::off(45), &params);
            let [ended, _] = player.run(&params, 0.2);
            // A sine of 110 Hz as loud goes 0.0035 a sample.
            assert!(steepest(&held) < 0.02 && steepest(&ended) < 0.02, "{} {}", steepest(&held), steepest(&ended));
            assert!(ended[ended.len() - 480..].iter().all(|v| v.abs() < 1e-5));
        }
        let params = plain(&[]);
        let mut player = Player::new(RATE);
        for k in 0..VOICES + 4 {
            player.synth.note_on(NoteOn::held(40 + k as u8, NOMINAL), &params);
            player.run(&params, 0.01);
        }
        assert_eq!(player.synth.voices.iter().filter(|v| v.note.active && !v.note.stolen).count(), VOICES);
        assert!(player.synth.voices.iter().filter(|v| v.note.active).count() <= VOICES + 1, "those taken are gone");
    }

    #[test]
    fn velocity_and_the_keys_set_an_operators_level() {
        let level = |edits: &[(usize, f32)], key: u8, velocity: f32| {
            let x = note(&plain(edits), key, velocity, 0.3);
            rms_db(&x[x.len() - 9600..])
        };
        let full = level(&[], 60, NOMINAL);
        assert!((level(&[], 60, 0.1) - full).abs() < 0.05, "no velocity, no change");
        // At full, 15 dB for each halving; and none where velocity plays it as it is set.
        let touch = [(fm::op(0, fm::VELOCITY), 100.0)];
        assert!((level(&touch, 60, NOMINAL) - full).abs() < 0.05);
        assert!((level(&touch, 60, NOMINAL / 2.0) - full + 15.05).abs() < 0.1);
        // Down in a line from middle C: 31.8 points an octave at full, 4 dB for each at half.
        let keys = [(fm::op(0, fm::KEY_RIGHT), -50.0), (fm::op(0, fm::RIGHT_CURVE), fm::LINEAR as f32), (fm::op(0, fm::KEY_LEFT), -100.0)];
        assert!((level(&keys, 60, NOMINAL) - full).abs() < 0.05);
        assert!((level(&keys, 72, NOMINAL) - full + 15.9 * 6.02 / 8.0).abs() < 0.2, "{}", level(&keys, 72, NOMINAL) - full);
        // Bent, 4 points in the first octave and 16 by the third.
        assert!((level(&keys, 48, NOMINAL) - full + 3.0).abs() < 0.2 && (level(&keys, 24, NOMINAL) - full + 12.0).abs() < 0.4);
        // And its envelope goes twice as fast an octave up.
        let fall = |key: u8| {
            let x = note(&plain(&[(fm::op(0, fm::LEVELS + 1), 0.0), (fm::op(0, fm::LEVELS + 2), 0.0), (fm::op(0, fm::TIMES + 1), 2000.0), (fm::op(0, fm::KEY_RATE), 100.0)]), key, NOMINAL, 0.45);
            rms_db(&x[4800..7200]) - rms_db(&x[16800..19200])
        };
        assert!((fall(72) / fall(60) - 2.0).abs() < 0.05, "{} and {}", fall(72), fall(60));
    }

    #[test]
    fn operators_are_worked_out_after_those_that_move_them() {
        let mut device = Device::create("FM Synth", Uid(1)).unwrap();
        for index in 0..fm::ALGORITHMS.len() {
            fm::set_algorithm(&mut device.params, index, None);
            assert_eq!(fm::algorithm_of(&device.params), Some(index));
            let on = |i: usize| device.params[i].value > 0.0;
            let into: [u8; OPS] = std::array::from_fn(|to| (0..OPS).filter(|from| on(fm::amount(*from, to))).fold(0, |all, from| all | 1 << from));
            let heard = (0..OPS).filter(|o| on(fm::OUT_BASE + o)).fold(0, |all, o| all | 1 << o);
            let plan = Plan::new(into, heard);
            let mut done = 0u8;
            for group in plan.groups() {
                let own = group.ops().fold(0u8, |all, o| all | 1 << o);
                for o in group.ops() {
                    assert_eq!(into[o] & !own & !done, 0, "algorithm {}: {plan:?}", index + 1);
                }
                assert_eq!(group.round, group.ops().any(|o| into[o] & own != 0));
                done |= own;
            }
            assert_eq!(done, 0b11_1111, "all of them are in algorithm {}", index + 1);
            assert_eq!(plan.groups().iter().filter(|g| g.round).count(), 1, "one goes round in {}", index + 1);
        }
        // Nothing heard, nothing worked out; and one that moves none that is heard is left out.
        assert_eq!(Plan::new([0b10, 0, 0, 0b1_0000, 0, 0], 0).count, 0);
        assert_eq!(Plan::new([0b10, 0, 0, 0b1_0000, 0, 0], 1).count, 2);
    }

    #[test]
    fn one_note_at_a_time_slides_into_the_next() {
        let params = plain(&[(fm::VOICES, poly::LEGATO as f32), (fm::GLIDE, 200.0)]);
        let mut player = Player::new(RATE);
        player.synth.note_on(NoteOn::held(57, NOMINAL), &params);
        player.run(&params, 0.3);
        player.synth.note_on(NoteOn::held(69, NOMINAL), &params);
        let [on_the_way, _] = player.run(&params, 0.02);
        let [there, _] = player.run(&params, 0.6);
        assert!(cents(pitch_of(&there, RATE), 440.0).abs() < 1.0);
        assert!(on_the_way.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() < 8, "it is not there at once");
        assert_eq!(player.synth.voices.iter().filter(|v| v.note.active).count(), 1);
        // Let go, it goes back to the key still held.
        player.synth.note_on(NoteOn::off(69), &params);
        player.run(&params, 0.4);
        let [back, _] = player.run(&params, 0.4);
        assert!(cents(pitch_of(&back, RATE), 220.0).abs() < 1.0);
    }

    #[test]
    fn a_notes_expression_moves_that_note_alone() {
        let params = plain(&[(fm::amount(1, 0), 76.0)]);
        let mut device = Device::create("FM Synth", Uid(1)).unwrap();
        assert!(device.takes_expression() && device.moves_per_note(fm::BRIGHTNESS) && !device.moves_per_note(fm::op(0, fm::RATIO)));
        let scale = device.params.swap_remove(fm::BRIGHTNESS).scale();
        // Pressed, its brightness goes to full: its operators move each other eight times as far.
        let route = Route { param: fm::BRIGHTNESS, source: ModSource::Pressure, amount: 0.5, scale };
        let play = |channel: u8, kind: ExpressionKind, value: f32| {
            let mut player = Player::new(RATE);
            player.synth.express(&[route]);
            player.synth.note_on(NoteOn { channel: 2, ..NoteOn::held(57, NOMINAL) }, &params);
            player.synth.expression(Expression { channel, kind, value });
            let [l, r] = player.run(&params, 0.6);
            [l, r].map(|x| x[x.len() - 16384..].to_vec())
        };
        let high = |x: &[f32]| (9..30).map(|k| 10f64.powf(loud(x, 220.0 * k as f64, RATE) / 10.0)).sum::<f64>();
        let (still, pressed, other) = (play(2, ExpressionKind::Pressure, 0.0), play(2, ExpressionKind::Pressure, 1.0), play(3, ExpressionKind::Pressure, 1.0));
        assert!(high(&pressed[0]) > 100.0 * high(&still[0]), "{} {}", high(&pressed[0]), high(&still[0]));
        assert_eq!(still, other, "another note's does nothing");
        // Bent an octave, and to the right.
        let bent = play(2, ExpressionKind::Pitch, 12.0);
        assert!((loud(&bent[0], 440.0, RATE) - loud(&still[0], 220.0, RATE)).abs() < 0.1);
        let panned = play(2, ExpressionKind::Pan, 1.0);
        assert!(rms(&panned[1]) > 1.3 * rms(&still[1]) && rms(&panned[0]) < 1e-3 * rms(&still[0]));
    }

    #[test]
    fn a_knob_turned_doesnt_buzz() {
        // Each over 0.4 s, a value a block: its steps would be heard 750 Hz either side of the partials.
        for (index, from, to) in [(fm::VOLUME, -24.0, 6.0), (fm::op(0, fm::LEVEL), 60.0, 100.0), (fm::OUT_BASE, 60.0, 100.0), (fm::amount(1, 0), 40.0, 90.0), (fm::BRIGHTNESS, -100.0, 50.0)] {
            let turned = |v: f32| plain(&[(fm::amount(1, 0), 70.0), (index, v)]);
            let mut player = Player::new(RATE);
            player.synth.note_on(NoteOn::held(81, NOMINAL), &turned(from));
            let mut x = Vec::new();
            for k in 0..300 {
                let [l, _] = player.run(&turned(from + (to - from) * k as f32 / 299.0), SLICE as f32 / RATE);
                x.extend(l);
            }
            let off = db(folded(&x, 880.0, RATE));
            assert!(off < -60.0, "{index}: {off}");
        }
    }

    #[test]
    fn it_plays_in_a_tuning_or_a_scale_file() {
        let pitch = |edits: &[(usize, f32)], key: u8, scale: Option<Vec<f64>>| {
            let params = plain(edits);
            let mut player = Player::new(RATE);
            player.synth.follow_tuning(scale.map(Arc::new).as_ref());
            player.synth.note_on(NoteOn::held(key, NOMINAL), &params);
            let [l, _] = player.run(&params, 0.7);
            cents(pitch_of(&l, RATE), midi_hz(60.0))
        };
        // A pure fifth and third over C; those over D from D.
        assert!((pitch(&[(fm::TUNING, 1.0)], 67, None) - 701.96).abs() < 0.3);
        assert!((pitch(&[(fm::TUNING, 1.0)], 64, None) - 386.31).abs() < 0.3);
        assert!((pitch(&[(fm::TUNING, 1.0), (fm::TUNING_ROOT, 2.0)], 69, None) - 901.96).abs() < 0.3);
        // Five even steps an octave, from the lowest key: seven keys up is two over the octave.
        let five = |key: u8| pitch(&[(fm::TUNING, poly::SCALE_FILE as f32)], key, Some((1..=5).map(|k| k as f64 * 240.0).collect()));
        assert!((five(31) - five(24) - 1680.0).abs() < 0.3, "{} over {}", five(31), five(24));
    }

    #[test]
    fn a_unison_is_as_loud_as_one_and_wide() {
        let one = note(&plain(&[]), 57, NOMINAL, 2.0);
        let mut player = Player::new(RATE);
        let params = plain(&[(fm::UNISON, 8.0), (fm::DETUNE, 30.0), (fm::WIDTH, 100.0)]);
        player.synth.note_on(NoteOn::held(57, NOMINAL), &params);
        let [l, r] = player.run(&params, 2.0);
        let part = |x: &[f32]| x[24000..].to_vec();
        let (l, r) = (part(&l), part(&r));
        assert!((rms_db(&l) - rms_db(&part(&one))).abs() < 1.5, "{} and {}", rms_db(&l), rms_db(&part(&one)));
        let together = l.iter().zip(&r).map(|(a, b)| (a * b) as f64).sum::<f64>() / l.len() as f64 / (rms(&l) * rms(&r));
        assert!(together < 0.75, "{together}");
    }

    #[test]
    fn its_lfo_and_pitch_envelope_bend_as_far_as_they_say() {
        // Its pitch over time, by how long each cycle takes.
        let bends = |edits: &[(usize, f32)]| {
            let x = note(&plain(edits), 81, NOMINAL, 1.0);
            let crossings: Vec<f64> = x.windows(2).enumerate().skip(480).filter(|(_, w)| w[0] <= 0.0 && w[1] > 0.0).map(|(i, w)| i as f64 + (w[0] / (w[0] - w[1])) as f64).collect();
            crossings.windows(5).map(|w| (w[0] / RATE as f64, cents(4.0 * RATE as f64 / (w[4] - w[0]), 880.0))).collect::<Vec<_>>()
        };
        let vibrato = bends(&[(fm::LFO_PITCH, 50.0), (fm::LFO_RATE, 5.0)]);
        let (low, high) = vibrato.iter().fold((0f64, 0f64), |(l, h), (_, c)| (l.min(*c), h.max(*c)));
        assert!((high - 50.0).abs() < 1.5 && (low + 50.0).abs() < 1.5, "{low} to {high}");
        // An octave over at first, and down in a fifth of a second.
        let falls = bends(&[(fm::PITCH_ENV, 12.0), (fm::PITCH_TIMES, 1.0), (fm::PITCH_LEVELS, 100.0), (fm::PITCH_TIMES + 1, 200.0)]);
        let at = |t: f64| falls.iter().min_by(|a, b| (a.0 - t).abs().total_cmp(&(b.0 - t).abs())).unwrap().1;
        assert!((at(0.1) - 600.0).abs() < 30.0 && at(0.4).abs() < 1.0, "{} then {}", at(0.1), at(0.4));
        // Turned down 48 dB at full, by those that follow it alone.
        let trembles = |follow: f32| {
            let x = note(&plain(&[(fm::LFO_LEVEL, 100.0), (fm::LFO_RATE, 2.0), (fm::op(0, fm::FOLLOW), follow)]), 69, NOMINAL, 1.0);
            let levels: Vec<f64> = x[4800..].chunks_exact(480).map(rms_db).collect();
            levels.iter().fold(f64::MIN, |m, v| m.max(*v)) - levels.iter().fold(f64::MAX, |m, v| m.min(*v))
        };
        assert!((trembles(100.0) - 48.0).abs() < 2.0 && trembles(0.0) < 0.3, "{} {}", trembles(100.0), trembles(0.0));
    }

    #[test]
    fn a_note_is_the_same_each_time_it_is_played() {
        let params = plain(&[(fm::op(0, fm::WAVE), fm::NOISE as f32), (fm::PHASE, 0.0), (fm::DRIFT, 20.0), (fm::UNISON, 3.0)]);
        let at = |beat: f64| {
            let mut player = Player::new(RATE);
            player.synth.note_on(NoteOn { beat, ..NoteOn::held(60, NOMINAL) }, &params);
            player.run(&params, 0.2)
        };
        assert_eq!(at(1.0), at(1.0));
        assert_ne!(at(1.0), at(2.0));
    }
}
