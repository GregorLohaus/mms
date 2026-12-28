//! Moving the pitch of a sound as it plays, sample by sample, in one of three ways ([`Way`]), and its
//! formants with it or by themselves ([`Shift`]). A [`Shifter`] makes as many moved voices of a sound
//! as it is asked for, each side of each moved its own way: what the sound is taken apart into is
//! shared by them all. How late each way is stands fixed ([`Way::latency`]), whatever it is asked
//! for; moved by nothing, a voice is the sound as it came in, that late.
//!
//! *Tonal* is for chords. It shifts the spectrum itself (Laroche and Dolson, "New phase-vocoder
//! techniques for pitch-shifting, harmonizing and other exotic effects", WASPAA 1999): each peak in
//! it is a partial, and moves with the bins about it to where its pitch goes, whole, so it stays as
//! narrow as it was; its phase runs on as much faster or slower as it is moved, all the bins about it
//! turned alike and both sides alike, so a partial stays whole and where it was between the sides.
//! What starts anew (an attack) has all its partials turned from the moment it starts, as if they had
//! been moved from there (after Röbel, "A new approach to transient processing in the phase
//! vocoder", DAFx 2003), so it starts as sharply. The formants are the spectrum's envelope (Röbel and
//! Rodet's true envelope, DAFx 2005), which can stay as the partials move under it, or be moved.
//!
//! *Voice* is for one line: `psola`'s grains, one for each pulse of the voice.
//!
//! *Grain* is the sound of the first harmonizers: the sound is read faster or slower than it comes
//! in, and as the reading runs ahead or falls behind it is taken up anew where it fits best what was
//! read before (`stretch::fit`, as clips are stretched), one fading over to the other. A hit is heard
//! once and when it is due: the reading goes over to it just before, and isn't taken up from before it
//! again. Its formants go along with the pitch.

use super::psola::{self, Grains, Voice};
use super::stft::{self, Analysis, OVERLAP, Spectra, Synthesis, find_peaks, princarg, turned};
use super::stretch;
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

/// How far a sound is moved, in semitones: its pitch, and its formants from where they were in it
/// (0 leaves a voice's throat and mouth the size they are, as much as the pitch is what reading it
/// faster or slower moves them by).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Shift {
    pub pitch: f64,
    pub formant: f64,
}

impl Shift {
    /// Whether the formants go elsewhere than along with the pitch.
    fn keeps_apart(&self) -> bool {
        (self.formant - self.pitch).abs() > 1e-3
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Way {
    Tonal,
    Voice,
    Grain,
}

/// How late the Grain way is, in seconds: what a grain an octave up of 55 ms needs, and what lets
/// it look around for where it fits best.
const LATE: f64 = 0.04;

impl Way {
    /// How late it is at `rate`, in samples.
    pub fn latency(self, rate: f64) -> usize {
        match self {
            Way::Tonal => Analysis::latency(stft::frame(rate)),
            Way::Voice => psola::latency(rate),
            Way::Grain => (LATE * rate).round() as usize,
        }
    }
}

enum Engine {
    Tonal(Box<Tonal>),
    Voice(Voice, Vec<Sides>),
    Grain(Heads),
}

/// The grains of both sides of a voice of the Voice way: one lot while both are moved alike, and from
/// when they aren't one for each.
struct Sides {
    grains: [Grains; 2],
    apart: bool,
}

impl Sides {
    fn clear(&mut self) {
        self.grains.iter_mut().for_each(Grains::clear);
        self.grains[0].sides = 0..2;
        self.apart = false;
    }

    fn next(&mut self, voice: &Voice, shifts: &[Shift; 2]) -> [f64; 2] {
        let [left, right] = &mut self.grains;
        if !self.apart && shifts[0] != shifts[1] {
            right.go_on_from(left);
            left.sides = 0..1;
            self.apart = true;
        }
        let out = left.next(voice, |_, _| shifts[0]);
        if self.apart { [out[0], right.next(voice, |_, _| shifts[1])[1]] } else { out }
    }
}

/// Makes moved voices of a sound.
pub struct Shifter {
    engine: Engine,
    /// How many of its voices it is asked for.
    voices: usize,
}

impl Shifter {
    /// One that makes up to `voices` of a sound at `rate`.
    pub fn new(way: Way, rate: f64, voices: usize) -> Self {
        let engine = match way {
            Way::Tonal => Engine::Tonal(Box::new(Tonal::new(rate, voices))),
            Way::Voice => Engine::Voice(Voice::new(rate), (0..voices).map(|_| Sides { grains: [0..2, 1..2].map(|sides| Grains::new(rate, sides, false)), apart: false }).collect()),
            Way::Grain => Engine::Grain(Heads::new(rate, voices)),
        };
        Self { engine, voices: 0 }
    }

    /// Forgets all it heard.
    pub fn clear(&mut self) {
        match &mut self.engine {
            Engine::Tonal(tonal) => tonal.clear(),
            Engine::Voice(voice, grains) => {
                voice.clear();
                grains.iter_mut().for_each(Sides::clear);
            }
            Engine::Grain(heads) => heads.clear(),
        }
    }

    /// How long the Grain way's grains are, in seconds; no longer than fits how far they are moved
    /// and how late it is. The others go by the sound.
    pub fn set_grain(&mut self, seconds: f64) {
        if let Engine::Grain(heads) = &mut self.engine {
            heads.size = seconds * heads.rate;
        }
    }

    /// Takes in a sample of both sides and gives one of each voice, moved as `shifts` says for each
    /// side of it. Voices past those it is given are silent, and cost nothing.
    pub fn tick(&mut self, x: [f64; 2], shifts: &[[Shift; 2]], out: &mut [[f64; 2]]) {
        for k in shifts.len()..self.voices {
            // Asked for again, it starts from silence.
            match &mut self.engine {
                Engine::Tonal(tonal) => tonal.voices[k].clear(),
                Engine::Voice(_, grains) => grains[k].clear(),
                Engine::Grain(heads) => heads.voices[k] = Default::default(),
            }
        }
        self.voices = shifts.len();
        match &mut self.engine {
            Engine::Tonal(tonal) => tonal.tick(x, shifts, out),
            Engine::Voice(voice, grains) => {
                voice.take(x, |_, _| [0.0; 2]);
                for ((sides, shifts), out) in grains.iter_mut().zip(shifts).zip(out) {
                    *out = sides.next(voice, shifts);
                }
            }
            Engine::Grain(heads) => heads.tick(x, shifts, out),
        }
    }

    /// The pitch the Voice way hears now, as a MIDI note number; none for no pitch, or another way.
    pub fn pitch(&self) -> Option<f64> {
        let Engine::Voice(voice, _) = &self.engine else { return None };
        voice.pitch()
    }

    /// What the Voice way found of the pitch last, a little before it is heard: for what is to be made
    /// of it to be known by then.
    pub fn found(&self) -> Option<&psola::Found> {
        let Engine::Voice(voice, _) = &self.engine else { return None };
        voice.last()
    }
}

/// How long the sound takes to give way to another mode's, and that one to come in, in seconds.
const SWITCH: f64 = 0.005;

/// A shifter for each of an effect's modes, one of them at work, and the sound as late as what comes
/// of it. Asked for another, what the one made ends before the other starts from nothing: one isn't
/// as late as the other, so they can't fade over.
pub struct Modes<const N: usize> {
    shifters: [Shifter; N],
    /// Which is at work, none before the first was asked for.
    at_work: Option<usize>,
    /// How much of it is heard, less and less until another starts, and how much of what comes in it
    /// takes, from nothing as it starts.
    heard: f64,
    takes: f64,
    step: f64,
    /// How late each is, with what is done to it after, what came in by sample (a ring), and how many
    /// did.
    late: [usize; N],
    dry: Vec<[f64; 2]>,
    taken: usize,
}

impl<const N: usize> Modes<N> {
    /// One for each of `ways` that makes up to `voices` of a sound at `rate`, which are heard `after`
    /// samples more.
    pub fn new(ways: [Way; N], rate: f64, voices: usize, after: usize) -> Self {
        let late = ways.map(|way| way.latency(rate) + after);
        let most = late.iter().max().map_or(0, |late| late + 1);
        Self {
            shifters: ways.map(|way| Shifter::new(way, rate, voices)),
            at_work: None,
            heard: 1.0,
            takes: 1.0,
            step: 1.0 / (SWITCH * rate),
            late,
            dry: vec![[0.0; 2]; most.next_power_of_two()],
            taken: 0,
        }
    }

    /// Which is at work: `asked` the first time.
    pub fn at_work(&mut self, asked: usize) -> usize {
        *self.at_work.get_or_insert(asked)
    }

    /// Goes on by a sample, `x` coming in and mode `asked` for: how much of `x` the one at work now is
    /// to take, and the sound as late as what comes of it.
    pub fn run(&mut self, asked: usize, x: [f64; 2]) -> [[f64; 2]; 2] {
        let mut mode = self.at_work(asked);
        if asked == mode {
            self.heard = (self.heard + self.step).min(1.0);
        } else {
            self.heard -= self.step;
            if self.heard <= 0.0 {
                mode = asked;
                (self.at_work, self.heard, self.takes) = (Some(mode), 0.0, 0.0);
                self.shifters[mode].clear();
            }
        }
        self.takes = (self.takes + self.step).min(1.0);
        let mask = self.dry.len() - 1;
        self.dry[self.taken & mask] = x;
        let held = self.dry[self.taken.wrapping_sub(self.late[mode]) & mask];
        self.taken += 1;
        [x.map(|v| v * eased(self.takes)), held]
    }

    /// How much of what comes of it is to be heard now.
    pub fn heard(&self) -> f64 {
        eased(self.heard)
    }

    /// The one at work.
    pub fn shifter(&mut self) -> &mut Shifter {
        &mut self.shifters[self.at_work.unwrap_or(0)]
    }

    /// How long the Grain way's grains are, in seconds (see `Shifter::set_grain`).
    pub fn set_grain(&mut self, seconds: f64) {
        self.shifters.iter_mut().for_each(|shifter| shifter.set_grain(seconds));
    }
}

/// `x` from 0 to 1 without a corner at either end.
pub(super) fn eased(x: f64) -> f64 {
    x * x * (3.0 - 2.0 * x)
}

/// How many times as strong as a hop before a partial must be to have started anew.
const RISE: f32 = 4.0;
/// How long the stretches are that a start is looked for in, in seconds at least, and how many times
/// as strong as the ones before it one must be; how much of each goes into what is before the next.
const LOOK: f64 = 0.0007;
const START: f32 = 8.0;
const BEFORE: f32 = 0.12;
/// How many times as strong as all there was lately a start must be to be a hit, a drum's and not a
/// low voice's next pulse, how long what there was is remembered, and how soon another may come, in
/// seconds.
const HIT: f32 = 3.0;
const LATELY: f64 = 0.05;
const AGAIN: f64 = 0.01;
/// How far past the middle of a frame, as a share of it, a start still says how its partials are
/// turned: until then more of what the frame has of them is from before their phases can be told.
const HOLDS: f32 = 0.125;
/// How much of its turn a partial that is moved no more keeps from hop to hop, until it is as it
/// came in.
const SETTLE: f32 = 0.9;

/// Where a sound last started anew, from how strong each stretch of it is against those before it.
struct Starts {
    /// How many samples a stretch is.
    look: usize,
    last: [f64; 2],
    energy: f32,
    before: f32,
    /// The strongest there was lately, sinking by this each stretch.
    lately: f32,
    sinks: f32,
    /// How many samples after a hit there is no other.
    again: i64,
    /// The sample a start was at last, and a hit; none before there was one.
    at: Option<i64>,
    hit: Option<i64>,
}

impl Starts {
    fn new(rate: f64) -> Self {
        let look = (rate * LOOK).ceil() as usize;
        Self { look, last: [0.0; 2], energy: 0.0, before: 0.0, lately: 0.0, sinks: (-(look as f64) / (LATELY * rate)).exp() as f32, again: (AGAIN * rate) as i64, at: None, hit: None }
    }

    fn clear(&mut self) {
        (self.last, self.energy, self.before, self.lately, self.at, self.hit) = ([0.0; 2], 0.0, 0.0, 0.0, None, None);
    }

    /// Takes in sample `n`.
    fn feed(&mut self, n: usize, x: [f64; 2]) {
        // Its steps, not itself: a start is in the highs, and over a held bass.
        self.energy += ((x[0] - self.last[0]).powi(2) + (x[1] - self.last[1]).powi(2)) as f32;
        self.last = x;
        if (n + 1).is_multiple_of(self.look) {
            let from = (n + 1 - self.look) as i64;
            if self.energy > START * self.before + 1e-10 {
                self.at = Some(from);
            }
            if self.energy > HIT * self.lately + 1e-7 && self.hit.is_none_or(|hit| from - hit > self.again) {
                self.hit = Some(from);
            }
            self.lately = self.energy.max(self.lately * self.sinks);
            self.before += (self.energy - self.before) * BEFORE;
            self.energy = 0.0;
        }
    }
}

/// One voice of the Tonal way: how far each bin of each side is turned from how it came in.
struct Turned {
    turn: [Vec<f32>; 2],
    spectra: Spectra,
    out: Synthesis,
}

impl Turned {
    fn clear(&mut self) {
        self.turn.iter_mut().for_each(|t| t.fill(0.0));
        self.out.clear();
    }
}

struct Tonal {
    analysis: Analysis,
    size: usize,
    starts: Starts,
    taken: usize,
    /// How strong each bin is, both sides together, now and a hop before; and as it peaks.
    power: Vec<f32>,
    was: Vec<f32>,
    peaks: Vec<usize>,
    partials: Vec<Partial>,
    /// The sample the partial in each bin started at.
    since: Vec<i64>,
    envelope: Envelope,
    voices: Vec<Turned>,
}

/// A partial of the sound: the bin it peaks in, and those from the last one's end to its own.
#[derive(Clone, Copy)]
struct Partial {
    at: usize,
    from: usize,
    to: usize,
    /// How far it turned over the last hop.
    turned: f32,
    /// How many hops before the middle of the frame it started, if it is to be turned from there.
    started: Option<f32>,
    /// Whether it started within the frame.
    fresh: bool,
}

impl Tonal {
    fn new(rate: f64, voices: usize) -> Self {
        let size = stft::frame(rate);
        let bins = size / 2 + 1;
        let spectra = || [vec![Complex::default(); bins], vec![Complex::default(); bins]];
        Self {
            analysis: Analysis::new(size),
            size,
            starts: Starts::new(rate),
            taken: 0,
            power: vec![0.0; bins],
            was: vec![0.0; bins],
            peaks: Vec::with_capacity(bins),
            partials: Vec::with_capacity(bins),
            since: vec![i64::MIN; bins],
            envelope: Envelope::new(rate, size),
            voices: (0..voices).map(|_| Turned { turn: [vec![0.0; bins], vec![0.0; bins]], spectra: spectra(), out: Synthesis::new(size) }).collect(),
        }
    }

    fn clear(&mut self) {
        self.analysis.clear();
        self.taken = 0;
        self.starts.clear();
        self.was.fill(0.0);
        self.since.fill(i64::MIN);
        self.voices.iter_mut().for_each(Turned::clear);
    }

    fn tick(&mut self, x: [f64; 2], shifts: &[[Shift; 2]], out: &mut [[f64; 2]]) {
        self.starts.feed(self.taken, x);
        self.taken += 1;
        if self.analysis.feed(x) {
            self.hear();
            if shifts.iter().flatten().any(Shift::keeps_apart) {
                self.envelope.follow(&self.power);
            }
            for (voice, shifts) in self.voices.iter_mut().zip(shifts) {
                for (side, shift) in shifts.iter().enumerate() {
                    let spectrum = &self.analysis.now()[side];
                    let (turn, into) = (&mut voice.turn[side], &mut voice.spectra[side]);
                    turn_partials(&self.partials, turn, shift.pitch);
                    lay(&self.partials, spectrum, &self.power, turn, *shift, &self.envelope, into);
                }
                voice.out.lay(&voice.spectra);
            }
        }
        for (voice, out) in self.voices.iter_mut().zip(out).take(shifts.len()) {
            *out = voice.out.next();
        }
    }

    /// Finds the partials of the frame there is now.
    fn hear(&mut self) {
        let (now, before) = (self.analysis.now(), self.analysis.before());
        let hop = self.analysis.hop();
        std::mem::swap(&mut self.power, &mut self.was);
        for (m, p) in self.power.iter_mut().enumerate() {
            *p = now[0][m].norm_sqr() + now[1][m].norm_sqr();
        }
        find_peaks(&self.power, 1, &mut self.peaks);
        self.partials.clear();
        let middle = self.taken as i64 - self.size as i64 / 2;
        let first = self.taken as i64 - self.size as i64;
        let start = self.starts.at.filter(|at| *at >= first);
        let mut from = 0;
        for (k, &at) in self.peaks.iter().enumerate() {
            // Its bins go as far as the quietest between it and the next.
            let to = self.peaks.get(k + 1).map_or(self.power.len(), |&next| (at..next).min_by(|a, b| self.power[*a].total_cmp(&self.power[*b])).unwrap_or(next));
            let across: Complex<f32> = (0..2).map(|side| now[side][at] * before[side][at].conj()).sum();
            let turned = turned(at, Complex::new(1.0, 0.0), across, self.size, hop);
            let risen = self.power[at] > RISE * self.was[at] + 1e-12;
            let since = match start {
                Some(start) if risen => start,
                _ => self.since[at],
            };
            self.since[from..to].fill(since);
            let ago = middle.saturating_sub(since) as f32;
            let started = (risen && start.is_some() || ago < HOLDS * self.size as f32).then_some(ago / hop as f32);
            self.partials.push(Partial { at, from, to, turned, started, fresh: since >= first });
            from = to;
        }
    }
}

/// Turns each partial on as much further than it came in as it is moved `pitch` semitones.
fn turn_partials(partials: &[Partial], turn: &mut [f32], pitch: f64) {
    let more = (2f64.powf(pitch / 12.0) - 1.0) as f32;
    for p in partials {
        let on = if let Some(hops) = p.started {
            princarg(more * p.turned * hops)
        } else if pitch == 0.0 {
            let left = turn[p.at] * SETTLE;
            if left.abs() < 1e-4 { 0.0 } else { left }
        } else {
            princarg(turn[p.at] + more * p.turned)
        };
        turn[p.from..p.to].fill(on);
    }
}

/// Lays each partial's bins of `spectrum` where it is moved to into `into`, `turn`ed.
fn lay(partials: &[Partial], spectrum: &[Complex<f32>], power: &[f32], turn: &[f32], shift: Shift, envelope: &Envelope, into: &mut [Complex<f32>]) {
    into.fill(Complex::default());
    let bins = into.len() as i64;
    let more = 2f64.powf(shift.pitch / 12.0) as f32 - 1.0;
    // How many bins further up it goes, by how far it turns a hop.
    let up = |p: &Partial| more * p.turned * OVERLAP as f32 / TAU;
    let whole = |p: &Partial| up(p).round() as i64;
    let shaped = shift.keeps_apart();
    let formant = 2f64.powf(-shift.formant / 12.0) as f32;
    // Moved apart under formants that stay, there are fewer partials to make them as loud.
    let fewer = if shaped { 2f64.powf((shift.pitch - shift.formant) / 24.0) as f32 } else { 1.0 };
    for (k, p) in partials.iter().enumerate() {
        let by = whole(p);
        // Moved up, partials leave gaps between them. An attack has none: each of its partials takes
        // half of the gap to the next, with what lies past its bins but no louder than where they
        // end. A held chord's stay empty, as what is there is from its other partials.
        let below = match k.checked_sub(1) {
            Some(k) if p.fresh => ((by - whole(&partials[k])).max(0) + 1) / 2,
            _ => 0,
        };
        let above = match partials.get(k + 1) {
            Some(next) if p.fresh => (whole(next) - by).max(0) / 2,
            _ => 0,
        };
        let (from, to) = (p.from as i64, p.to as i64);
        let limit = |s: i64| {
            let edge = if s < from { power[p.from] } else if s >= to { power[p.to.min(power.len() - 1)] } else { return 1.0 };
            let v = power[s as usize];
            if v > edge { (edge / v).sqrt() } else { 1.0 }
        };
        let range = (from - below).max(0)..(to + above).min(bins);
        let gain = if below + above > 0 {
            // As loud together as its own bins were.
            let own: f32 = power[p.from..p.to].iter().sum();
            let all: f32 = range.clone().map(|s| power[s as usize] * limit(s).powi(2)).sum();
            (own / all.max(1e-30)).sqrt().min(1.0)
        } else {
            1.0
        };
        // Moved whole bins, it runs up to half of one apart from its phases within a frame, which are
        // then seen through the window together a little less than they are.
        let off = (up(p) - by as f32).powi(2);
        let gain = gain / (1.0 - 0.39494 * off + 0.0681 * off * off);
        // Turned about the middle of the frame, where its phase is meant.
        let turned = Complex::from_polar(gain, turn[p.at] + if by % 2 == 0 { 0.0 } else { PI });
        for s in range {
            let m = s + by;
            let shape = if shaped { envelope.gain(s as f32, m.unsigned_abs() as f32 * formant) * fewer } else { 1.0 };
            let v = spectrum[s as usize] * turned * (limit(s) * shape);
            // Under nothing it is as far over it, the other way around.
            if m < 0 {
                into[-m as usize] += v.conj();
            } else if m < bins {
                into[m as usize] += v;
            }
        }
    }
    into[0].im = 0.0;
    into[bins as usize - 1].im = 0.0;
}

/// How many bins the envelope takes the loudest of for each of its points.
const POOL: usize = 4;
/// How long a voice's formants ring at the most, in seconds: what comes back later is its pitch.
const RING: f64 = 0.004;
/// How often it is brought closer to the peaks at the most.
const ROUNDS: usize = 12;

/// A spectrum's envelope: the smoothest curve over its peaks.
struct Envelope {
    forward: Arc<dyn Fft<f32>>,
    scratch: Vec<Complex<f32>>,
    /// How much of each part of the curve (a cepstrum) stays: the slow ones.
    keep: Vec<f32>,
    /// The levels as they peak, as nepers, and the curve over them.
    peaks: Vec<f32>,
    curve: Vec<f32>,
    work: Vec<Complex<f32>>,
}

impl Envelope {
    fn new(rate: f64, size: usize) -> Self {
        let n = size / POOL;
        let forward = FftPlanner::<f32>::new().plan_fft_forward(n);
        let scratch = vec![Complex::default(); forward.get_inplace_scratch_len()];
        let last = RING * rate;
        let keep = (0..n)
            .map(|i| {
                let t = i.min(n - i) as f64 / last;
                (if t < 1.0 { 0.5 + 0.5 * (std::f64::consts::PI * t).cos() } else { 0.0 }) as f32 / n as f32
            })
            .collect();
        Self { forward, scratch, keep, peaks: vec![0.0; n / 2 + 1], curve: vec![0.0; n / 2 + 1], work: vec![Complex::default(); n] }
    }

    /// Follows the peaks of a spectrum `power` strong in each bin.
    fn follow(&mut self, power: &[f32]) {
        let half = self.peaks.len() - 1;
        for (k, p) in self.peaks.iter_mut().enumerate() {
            let (from, to) = ((k * POOL).saturating_sub(POOL / 2), (k * POOL + POOL / 2 + 1).min(power.len()));
            *p = 0.5 * (power[from..to].iter().fold(0.0, |m: f32, v| m.max(*v)) + 1e-9).ln();
        }
        self.curve.copy_from_slice(&self.peaks);
        let n = self.work.len();
        for _ in 0..ROUNDS {
            for k in 0..=half {
                let v = Complex::new(self.curve[k].max(self.peaks[k]), 0.0);
                (self.work[k], self.work[(n - k) % n]) = (v, v);
            }
            self.forward.process_with_scratch(&mut self.work, &mut self.scratch);
            for (c, keep) in self.work.iter_mut().zip(&self.keep) {
                *c *= *keep;
            }
            // Even both ways, so forward again is back.
            self.forward.process_with_scratch(&mut self.work, &mut self.scratch);
            for (c, w) in self.curve.iter_mut().zip(&self.work) {
                *c = w.re;
            }
        }
    }

    fn at(&self, bin: f32) -> f32 {
        let x = (bin / POOL as f32).min((self.curve.len() - 1) as f32);
        let i = (x as usize).min(self.curve.len() - 2);
        self.curve[i] + (self.curve[i + 1] - self.curve[i]) * (x - i as f32)
    }

    /// How much louder it is at bin `to` than at `from`, 60 dB either way at the most.
    fn gain(&self, from: f32, to: f32) -> f32 {
        (self.at(to) - self.at(from)).clamp(-6.9, 6.9).exp()
    }
}

/// How far to either side of where a grain would be taken it is looked for where it fits best, and
/// how long a stretch is compared, in seconds.
const SEARCH: f64 = 0.009;
const COMPARED: f64 = 0.012;
/// How many samples past where it is a read reaches at the most.
const FARTHEST: i64 = 64;
/// How far under what still fits the new rate a read moved up is cut, for what lies past it not to
/// fold back: a grain's reads are short, and so not steep.
pub const UNDER: f64 = 1.12;
/// How quickly it goes over to where a hit is to be heard from, in seconds.
const QUICK: f64 = 0.002;

/// The Grain way: the sound read at the pace its pitch asks for, taken up anew twice a grain.
struct Heads {
    rate: f64,
    late: i64,
    size: f64,
    /// What came in, and both sides as one, by sample (a ring).
    input: Vec<[f64; 2]>,
    both: Vec<f32>,
    taken: i64,
    starts: Starts,
    /// The last few hits, by sample: each is heard once, when it is due.
    hits: [i64; 4],
    search: i64,
    quick: i64,
    /// The weights of what is compared, a Hann.
    window: Vec<f32>,
    voices: Vec<[Reading; 2]>,
}

/// One side of a voice being read: where, and where it was read before that, which fades out.
#[derive(Clone, Copy, PartialEq, Default)]
struct Reading {
    at: f64,
    old: f64,
    /// How far it has faded over, from 0 to 1, whether quickly, and how many samples it is still
    /// read for after that before it is taken up anew.
    over: f64,
    quickly: bool,
    left: f64,
    begun: bool,
    /// How far it has come in, from 0 to 1.
    come: f64,
}

impl Heads {
    fn new(rate: f64, voices: usize) -> Self {
        let ring = ((rate * 0.25) as usize).next_power_of_two();
        let compared = (rate * COMPARED) as usize;
        Self {
            rate,
            late: Way::Grain.latency(rate) as i64,
            size: 0.04 * rate,
            input: vec![[0.0; 2]; ring],
            both: vec![0.0; ring],
            taken: 0,
            starts: Starts::new(rate),
            hits: [i64::MIN / 2; 4],
            search: (rate * SEARCH) as i64,
            quick: (rate * QUICK) as i64,
            window: (0..compared).map(|i| 0.5 - 0.5 * (TAU * (i as f32 + 0.5) / compared as f32).cos()).collect(),
            voices: vec![Default::default(); voices],
        }
    }

    fn clear(&mut self) {
        self.input.fill([0.0; 2]);
        self.both.fill(0.0);
        self.taken = 0;
        self.starts.clear();
        self.hits = [i64::MIN / 2; 4];
        self.voices.fill(Default::default());
    }

    fn tick(&mut self, x: [f64; 2], shifts: &[[Shift; 2]], out: &mut [[f64; 2]]) {
        let mask = self.input.len() as i64 - 1;
        self.input[(self.taken & mask) as usize] = x;
        self.both[(self.taken & mask) as usize] = (x[0] + x[1]) as f32;
        let newest = self.taken;
        self.starts.feed(newest as usize, x);
        if let Some(hit) = self.starts.hit.filter(|hit| *hit != self.hits[0]) {
            self.hits.rotate_right(1);
            self.hits[0] = hit;
        }
        self.taken += 1;
        // The sample due now, the last hit there was by then, and the next, with how long until it is
        // gone over to.
        let due = newest - self.late;
        let hit = self.hits.into_iter().find(|hit| *hit <= due);
        let next = self.hits.into_iter().rev().find(|hit| *hit - self.quick >= due).map(|hit| (hit, hit - self.quick - due));
        let (input, both) = (&self.input, &self.both);
        let read = |at: f64, pace: f64| stretch::near(at, if pace > 1.0 { pace * UNDER } else { pace }, |i| if i > newest { [0.0; 2] } else { input[(i & mask) as usize] });
        for (voice, (shifts, out)) in self.voices.iter_mut().zip(shifts.iter().zip(out)) {
            // Both sides alike are read at once.
            let alike = shifts[0] == shifts[1] && voice[0] == voice[1];
            for (side, (reading, shift)) in voice.iter_mut().zip(shifts).enumerate().take(if alike { 1 } else { 2 }) {
                let pace = 2f64.powf(shift.pitch / 12.0);
                if !reading.begun {
                    // From silence, unless that is where the sound itself starts.
                    *reading = Reading { at: due as f64, old: due as f64, begun: true, come: if due > 0 { 0.0 } else { 1.0 }, ..Default::default() };
                }
                // How long it is read before it is taken up anew: half a grain, or as long as it
                // neither catches up with the sound nor falls so far back that there is none to compare.
                let room = (self.late - self.search - if pace > 1.0 { FARTHEST } else { self.window.len() as i64 / 2 }) as f64;
                let half = (0.5 * self.size).min(room / (pace - 1.0).abs().max(1e-9) - self.quick as f64).max(16.0);
                if next.is_some_and(|(_, until)| until == 0) {
                    // From here on the hit comes when it is due.
                    *reading = Reading { at: due as f64, old: reading.at, over: 0.0, quickly: true, left: half, ..*reading };
                } else if reading.over >= 1.0 && reading.left <= 0.0 && next.is_none_or(|(_, until)| until > self.quick) {
                    // Half way through it, it will be as late as it should be.
                    let target = due as f64 + half * (1.0 - pace);
                    let at = if pace == 1.0 {
                        target
                    } else {
                        // It neither gets to the next hit before that is due nor plays the last again.
                        let least = hit.map_or(f64::MIN, |hit| hit as f64 + self.quick as f64);
                        let most = next.map_or(f64::MAX, |(hit, _)| hit as f64 - (hit - due) as f64 * pace);
                        let reach = self.search as f64;
                        let to = (target + reach).max(least).min(most);
                        let from = (target - reach).max(least).min(to);
                        let natural = reading.at.round();
                        let fit = stretch::fit(natural as i64, (0.5 * (from + to)).round() as i64, (0.5 * (to - from)) as i64, &self.window, true, |i| if i > newest { 0.0 } else { both[(i & mask) as usize] });
                        fit + (reading.at - natural)
                    };
                    *reading = Reading { at, old: reading.at, over: 0.0, quickly: false, left: 0.0, ..*reading };
                }
                let mut heard = read(reading.at, pace);
                if reading.at != reading.old && reading.over < 1.0 {
                    let fade = 0.5 - 0.5 * (std::f64::consts::PI * reading.over).cos();
                    let old = read(reading.old, pace);
                    heard = [0, 1].map(|c| heard[c] * fade + old[c] * (1.0 - fade));
                }
                if reading.come < 1.0 {
                    let come = 0.5 - 0.5 * (std::f64::consts::PI * reading.come).cos();
                    heard = heard.map(|v| v * come);
                    reading.come = (reading.come + 0.5 / self.quick as f64).min(1.0);
                }
                if alike { *out = heard } else { out[side] = heard[side] }
                reading.at += pace;
                reading.old += pace;
                if reading.over < 1.0 {
                    // Over by the time there is a hit to go to.
                    let soon = next.map_or(0.0, |(_, until)| (1.0 - reading.over) / until.max(1) as f64);
                    reading.over += if reading.quickly { 1.0 / self.quick as f64 } else { (1.0 / half).max(soon) };
                } else {
                    reading.left -= 1.0;
                }
            }
            if alike {
                voice[1] = voice[0];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::dsp::{Biquad, white};
    use super::super::pitch_correct::tests::{off, shape, source, vowel};
    use super::*;
    use std::f64::consts::TAU;

    const WAYS: [Way; 3] = [Way::Tonal, Way::Voice, Way::Grain];

    /// `x` moved as `shift` says at each second, what is late taken off.
    fn moved(way: Way, rate: f64, x: &[f64], shift: impl Fn(f64) -> [Shift; 2]) -> Vec<[f64; 2]> {
        let mut shifter = Shifter::new(way, rate, 1);
        let late = way.latency(rate);
        let mut out = Vec::with_capacity(x.len() + late);
        for i in 0..x.len() + late {
            let mut o = [[0.0; 2]];
            shifter.tick([x.get(i).copied().unwrap_or(0.0); 2], &[shift(i as f64 / rate)], &mut o);
            out.push(o[0]);
        }
        out.split_off(late)
    }

    /// The left of it moved the same all through.
    fn by(way: Way, x: &[f64], pitch: f64, formant: f64) -> Vec<f64> {
        moved(way, 48000.0, x, |_| [Shift { pitch, formant }; 2]).iter().map(|v| v[0]).collect()
    }

    fn db(x: f64) -> f64 {
        20.0 * x.max(1e-12).log10()
    }

    /// How many cents the first of `partials` is off in the middle of `x` (at 48 kHz), how strong
    /// they are together, and how strong what there is beside them all is against them, both in dB.
    fn heard(x: &[f64], partials: &[f64]) -> [f64; 3] {
        let n = 32768;
        let mid = x.len() / 2 - n / 2;
        let window = |i: usize| {
            let t = TAU * i as f64 / n as f64;
            0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
        };
        let mut s: Vec<Complex<f64>> = (0..n).map(|i| Complex::new(x[mid + i] * window(i), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let level: Vec<f64> = s[..n / 2].iter().map(|c| c.norm()).collect();
        let bin = 48000.0 / n as f64;
        let (mut on, mut beside) = (0.0, 0.0);
        for (k, v) in level.iter().enumerate().skip((20.0 / bin) as usize) {
            let near = partials.iter().any(|p| (p - k as f64 * bin).abs() < 6.0 * bin);
            *if near { &mut on } else { &mut beside } += v * v;
        }
        let c = (partials[0] / bin).round() as usize;
        let k = (c.saturating_sub(3).max(1)..c + 4).max_by(|a, b| level[*a].total_cmp(&level[*b])).unwrap();
        let (a, b, d) = (db(level[k - 1]), db(level[k]), db(level[k + 1]));
        let hz = (k as f64 + 0.5 * (a - d) / (a - 2.0 * b + d)) * bin;
        [1200.0 * (hz / partials[0]).log2(), 10.0 * on.log10(), 10.0 * (beside / on).max(1e-20).log10()]
    }

    /// Saws on `notes`, and all their partials moved `pitch`.
    fn saws(notes: &[f64]) -> Vec<f64> {
        (0..96000).map(|i| notes.iter().map(|hz| (1..=60).take_while(|k| hz * *k as f64 <= 21600.0).map(|k| (TAU * hz * k as f64 * i as f64 / 48000.0 + 0.3 * (k * k) as f64).sin() / k as f64).sum::<f64>()).sum::<f64>() * 0.25 / notes.len() as f64).collect()
    }

    fn partials(notes: &[f64], pitch: f64) -> Vec<f64> {
        notes.iter().flat_map(|hz| (1..=60).map(move |k| hz * k as f64)).filter(|hz| *hz <= 21600.0).map(|hz| hz * 2f64.powf(pitch / 12.0)).filter(|hz| *hz < 24000.0).collect()
    }

    /// Moved by nothing, a sound comes back as it was, exactly as late as each way says, and so it
    /// does once it is moved no more.
    #[test]
    fn at_rest_it_is_the_sound_as_late_as_it_says() {
        let mut s = 7;
        for way in WAYS {
            for rate in [44100.0, 48000.0, 96000.0] {
                let x: Vec<f64> = (0..rate as usize * 2).map(|i| {
                    let t = i as f64 / rate;
                    (1..9).map(|k| (TAU * 147.3 * k as f64 * t).sin() / k as f64).sum::<f64>() * 0.2 + white(&mut s) * 0.2 * (-(t % 0.25) * 60.0).exp()
                }).collect();
                let worst = |y: &[[f64; 2]], from: f64| y.iter().zip(&x).skip((from * rate) as usize).take((0.2 * rate) as usize).fold(0.0f64, |m, (y, x)| m.max((y[0] - x).abs()).max((y[1] - x).abs()));
                let still = worst(&moved(way, rate, &x, |_| [Shift::default(); 2]), 0.3);
                assert!(still < 2e-6, "{way:?} at {rate}: off by {still}");
                let back = worst(&moved(way, rate, &x, |t| if t < 0.5 { [Shift { pitch: 5.0, formant: 2.0 }; 2] } else { [Shift::default(); 2] }), 1.7);
                assert!(back < 3e-3, "{way:?} at {rate}: off by {back} after a move");
            }
        }
        assert_eq!(WAYS.map(|w| w.latency(48000.0)), [6143, 1548, 1920]);
    }

    /// What is moved is in tune within half a cent, as loud, and clean: a sine and a saw in every
    /// way, a triad in the Tonal one.
    #[test]
    fn what_is_moved_is_in_tune_and_clean() {
        // What is beside the partials at the most for a sine, and for a saw, by how far it is moved.
        for (way, sine, saw) in [(Way::Tonal, -75.0, -70.0), (Way::Voice, -75.0, -45.0), (Way::Grain, -75.0, -45.0)] {
            for pitch in [-12.0, -5.0, 0.3, 7.0, 12.0] {
                let ratio = 2f64.powf(pitch / 12.0);
                let x: Vec<f64> = (0..96000).map(|i| (TAU * 440.0 * i as f64 / 48000.0).sin() * 0.5).collect();
                let ([_, was, _], [cents, is, beside]) = (heard(&x, &[440.0]), heard(&by(way, &x, pitch, pitch), &[440.0 * ratio]));
                assert!(cents.abs() < 0.5 && (is - was).abs() < 0.5 && beside < sine, "{way:?} {pitch:+} st, a sine: {cents:+.2} ct, {:+.2} dB, {beside:.1} dB beside it", is - was);
                let x = saws(&[220.0]);
                let ([_, was, _], [cents, is, beside]) = (heard(&x, &partials(&[220.0], 0.0)), heard(&by(way, &x, pitch, pitch), &partials(&[220.0], pitch)));
                assert!(cents.abs() < 0.5 && (is - was).abs() < 0.5 && beside < saw, "{way:?} {pitch:+} st, a saw: {cents:+.2} ct, {:+.2} dB, {beside:.1} dB beside it", is - was);
            }
        }
        let triad = [130.81, 155.56, 196.0];
        let x = saws(&triad);
        for (pitch, most) in [(-12.0, -22.0), (-5.0, -28.0), (3.0, -35.0), (7.0, -25.0), (12.0, -20.0)] {
            let [cents, _, beside] = heard(&by(Way::Tonal, &x, pitch, pitch), &partials(&triad, pitch));
            assert!(cents.abs() < 1.0 && beside < most, "a triad {pitch:+} st: {cents:+.2} ct, {beside:.1} dB beside it");
        }
    }

    /// Kept, the formants of a vowel stay where they were as its pitch moves, and moved by
    /// themselves they go as far as they are asked to and the note stays.
    #[test]
    fn formants_stay_or_move_by_themselves() {
        for way in [Way::Tonal, Way::Voice] {
            for hz in [130.0, 220.0] {
                let x = vowel(&source(hz, 2.0, 0.0, 5.5).0);
                for (pitch, formant) in [(-5.0, 0.0), (5.0, 0.0), (0.0, -4.0), (0.0, 4.0), (7.0, 3.0)] {
                    let y = by(way, &x, pitch, formant);
                    let to = hz * 2f64.powf(pitch / 12.0);
                    let far = off(&y, to, |f| shape(f / 2f64.powf(formant / 12.0)));
                    assert!(far < 3.0, "{way:?}, {hz} Hz moved {pitch:+} and its formants {formant:+}: {far:.2} dB off them");
                    let [cents, ..] = heard(&y, &[to]);
                    assert!(cents.abs() < 1.0, "{way:?}, {hz} Hz moved {pitch:+} and its formants {formant:+}: {cents:+.2} ct");
                }
            }
        }
    }

    /// A pitch that glides, steps or wobbles leaves nothing up where the tone it moves has nothing.
    #[test]
    fn moving_pitch_makes_no_clicks() {
        let x: Vec<f64> = (0..96000).map(|i| (TAU * 150.0 * i as f64 / 48000.0).sin() * 0.7).collect();
        let moves: [(&str, fn(f64) -> f64); 3] = [("a glide", |t| -12.0 + 12.0 * t), ("steps", |t| ((t * 8.0) as i64 % 5) as f64 * 3.0 - 5.0), ("a wobble", |t| 2.0 * (30.0 * t).sin())];
        for (way, most) in [(Way::Tonal, -100.0), (Way::Voice, -65.0), (Way::Grain, -45.0)] {
            for (name, pitch) in moves {
                let y = moved(way, 48000.0, &x, |t| [Shift { pitch: pitch(t), formant: pitch(t) }; 2]);
                let mut high = [Biquad::default(); 3];
                high.iter_mut().for_each(|b| b.highpass(5000.0, 48000.0));
                let worst = y.iter().map(|v| high.iter_mut().fold(v[0], |v, b| b.run(v, 0))).skip(12000).take(78000).fold(0.0f64, |m, v| m.max(v.abs()));
                assert!(db(worst) < most, "{way:?}, {name}: {:.1} dB above 5 kHz", db(worst));
            }
        }
    }

    /// A voice comes in without a step wherever in its period it starts, however late its pitch is
    /// known: it bends hardly more there than further on, where its pulses may have silence between
    /// them, or than what came in does, moved as far. The steps there were are 0.08 to 1.27 by this.
    #[test]
    fn a_voice_starts_without_a_step() {
        let bend = |x: &[f64]| x.windows(3).map(|w| (w[2] - 2.0 * w[1] + w[0]).abs()).fold(0.0, f64::max);
        let ease = |x: f64| x * x * (3.0 - 2.0 * x);
        for hz in [75.0, 110.0, 200.0, 310.0, 640.0] {
            for silence in [0.0, 4000.0, 4037.0, 4111.0, 4190.0] {
                // Eased in over 5 ms.
                let x: Vec<f64> = (0..24000).map(|i| i as f64).map(|i| ease(((i - silence) / 240.0).clamp(0.0, 1.0)) * (TAU * hz * i / 48000.0).sin()).collect();
                for (pitch, formant) in [(3.0, 0.0), (-8.0, 0.0), (5.0, 5.0), (0.0, -5.0), (0.0, 7.0), (12.0, 0.0), (12.0, 12.0), (-12.0, -12.0)] {
                    let y = by(Way::Voice, &x, pitch, formant);
                    // Not to where it is cut off.
                    let (start, later) = (bend(&y[..12000]), bend(&y[12000..20000]));
                    let own = bend(&x) * 2f64.powf(f64::max(pitch, formant) / 6.0);
                    // Grains read so much faster leave gaps between the pulses of a voice this low, and the
                    // first two may lie differently about them than the rest. The rest is what rounding makes of
                    // it, which isn't the same on every processor.
                    let more = if hz == 75.0 && (pitch, formant) == (0.0, 7.0) { 0.006 } else { 0.002 };
                    assert!(start < 2.0 * later.max(own) + more, "{hz} Hz from {silence} moved {pitch}, its formants {formant}: bent by {start:.5} as it starts, by {later:.5} further on");
                }
            }
        }
    }

    /// A voice asked for again, however long after, comes in from silence and at once, and is what
    /// it would be.
    #[test]
    fn a_voice_asked_for_again_comes_in() {
        let bend = |x: &[f64]| x.windows(3).map(|w| (w[2] - 2.0 * w[1] + w[0]).abs()).fold(0.0, f64::max);
        for way in WAYS {
            for (pitch, formant) in [(0.0, 0.0), (4.0, 4.0), (-5.0, 0.0)] {
                let shifts = [[Shift::default(); 2], [Shift { pitch, formant }; 2]];
                let mut shifter = Shifter::new(way, 48000.0, 2);
                let y: Vec<f64> = (0..120000).map(|i| {
                    let mut out = [[0.0; 2]; 2];
                    let voices = if (30000..60011).contains(&i) { 1 } else { 2 };
                    shifter.tick([(TAU * 200.0 * i as f64 / 48000.0).sin() * 0.5; 2], &shifts[..voices], &mut out[..voices]);
                    out[1][0]
                }).collect();
                let level = |v: &[f64]| (v.iter().map(|v| v * v).sum::<f64>() / v.len() as f64).sqrt();
                let (again, later) = (bend(&y[60000..80000]), bend(&y[90000..110000]));
                assert!(again < 2.0 * later + 0.0005, "{way:?}, {pitch:+} st: bent by {again:.5} as it comes in again, by {later:.5} further on");
                let (again, later) = (level(&y[72000..80000]), level(&y[90000..110000]));
                assert!((again / later - 1.0).abs() < 0.02 && later > 0.1, "{way:?}, {pitch:+} st: {again:.3} loud as it comes in again, {later:.3} further on");
            }
        }
    }

    /// A hit still starts where it did: what is before it is far under it, though a frame of the
    /// Tonal way is longer than the hit.
    #[test]
    fn hits_stay_sharp() {
        let every = 12000;
        let mut s = 9;
        let x: Vec<f64> = (0..96000).map(|i| {
            let t = (i % every) as f64 / 48000.0;
            if i < every { 0.0 } else { (white(&mut s) * (-t / 0.04).exp() + (TAU * 190.0 * t).sin() * (-t / 0.06).exp()) * 0.4 }
        }).collect();
        let energy = |v: &[f64]| v.iter().map(|v| v * v).sum::<f64>();
        for (way, most) in [(Way::Tonal, -18.0), (Way::Voice, -20.0), (Way::Grain, -24.0)] {
            for pitch in [-12.0, -5.0, 5.0, 12.0] {
                let y = by(way, &x, pitch, pitch);
                let (before, hit) = (every..96000 - every).step_by(every).fold((0.0, 0.0), |(b, h), at| (b + energy(&y[at - 2400..at - 72]), h + energy(&y[at - 72..at + 6000])));
                let level = 10.0 * (before / hit).log10();
                assert!(level < most, "{way:?} {pitch:+} st: {level:.1} dB in the 50 ms before the hits");
            }
        }
    }

    /// Moved apart, each side is its own voice, and in tune; and several voices of one sound are
    /// each what one alone is.
    #[test]
    fn sides_and_voices_go_their_own_ways() {
        let x = saws(&[220.0]);
        for way in WAYS {
            let apart = moved(way, 48000.0, &x, |_| [-0.1, 0.1].map(|pitch| Shift { pitch, formant: pitch }));
            for (side, pitch) in [-0.1, 0.1].into_iter().enumerate() {
                let y: Vec<f64> = apart.iter().map(|v| v[side]).collect();
                let [cents, _, beside] = heard(&y, &partials(&[220.0], pitch));
                assert!(cents.abs() < 0.5 && beside < -40.0, "{way:?}, side {side}: {cents:+.2} ct, {beside:.1} dB beside it");
            }
            // A low voice whose pitch goes up and down, then hits.
            let sung = vowel(&source(82.0, 1.0, 100.0, 5.0).0);
            let mut s = 9;
            let hits = (0..48000).map(|i| (i % 12000) as f64 / 48000.0).map(|t| white(&mut s) * (-t / 0.04).exp() * 0.4 + (TAU * 190.0 * t).sin() * (-t / 0.06).exp() * 0.4);
            let shifts = [4.0, 7.0].map(|pitch| [Shift { pitch, formant: 0.0 }; 2]);
            let (mut both, mut alone) = (Shifter::new(way, 48000.0, 2), Shifter::new(way, 48000.0, 1));
            let worst = sung.iter().copied().chain(hits).fold(0.0f64, |m, v| {
                let (mut two, mut one) = ([[0.0; 2]; 2], [[0.0; 2]]);
                both.tick([v; 2], &shifts, &mut two);
                alone.tick([v; 2], &shifts[..1], &mut one);
                m.max((two[0][0] - one[0][0]).abs())
            });
            assert!(worst < 1e-9, "{way:?}: {worst} apart from it alone");
        }
    }
}
