//! The Reverb: a hall, or a convolution with an impulse response.
//!
//! The hall is a feedback delay network (J.-M. Jot and A. Chaigne, "Digital delay networks for
//! designing artificial reverberators", 1991): sixteen delay lines, eight a side, about as long as
//! Freeverb's combs, whose ends are mixed and go back into all of them. Combs each feed only
//! themselves, so a click comes back as the same few echoes for as long as it rings, on as many rows of
//! notes; here every echo makes sixteen more, so the tail is dense within a twelfth of a second and
//! rings on no note in particular. A sound is spread out by allpasses before it goes in. Each line
//! takes as much off it as its length does of the Decay, more off its highs with the Damping, and is
//! swayed slowly by a wave of its own, so what notes are left don't stand. Each side hears its own
//! lines' ends, and the other's part of the way along. Beside them are early reflections: a few echoes
//! off the nearest walls, further apart the bigger the room, blurred a little. The sound goes in
//! through a pre-delay and a low cut, the wet comes out through a high cut and a width, the dry beside
//! it. Whatever is turned glides there; what rings while the Size grows falls in pitch, as in a room
//! that grew.
//!
//! The convolution plays an impulse response (a file: a room, a plate, a spring, as recorded) for
//! every sample that goes in, by uniformly partitioned FFT convolution: the response cut into
//! `PARTITION`-sample pieces, each a spectrum, and the input's last two pieces' spectrum multiplied
//! by each and summed. That is `PARTITION` samples late, which the device says so the mix lines up,
//! and the dry is held back as long. The response is resampled to the output's rate and scaled to
//! unit energy, so a sound through it comes out about as loud as it went in at full Mix.

use std::f64::consts::TAU;
use std::sync::{Arc, Mutex};

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

use super::dsp::{Biquad, Block, Context, Effect, Glides, SLICE, param, peak};
use super::oversample::hermite;
use super::stretch;
use crate::audio_data::AudioBuffer;
use crate::model::reverb as r;

/// How long a piece of the impulse response is, in samples: how late the convolution is.
pub const PARTITION: usize = 512;
/// The longest response played, in seconds.
const LONGEST: f64 = 8.0;
/// The longest pre-delay, in seconds, and how long moving it takes: a fade from where it was heard.
const PRE_DELAY: f64 = 0.25;
const MOVE: f64 = 0.03;

/// The hall's delay lines, the left side's half of them first.
const LINES: usize = 16;
/// How long each is, in samples at 44.1 kHz with the Size in the middle: primes, each some 6% longer
/// than the next shorter one, which is the other side's, so few of their echoes and of the notes they
/// ring on fall together.
const LENGTHS: [f64; LINES] = [907.0, 1031.0, 1163.0, 1319.0, 1493.0, 1697.0, 1901.0, 2143.0, 967.0, 1093.0, 1237.0, 1409.0, 1597.0, 1801.0, 2017.0, 2273.0];
/// How a side goes into each of its lines and hears its end, and how far along it the other side
/// hears it, turned over where that is negative. Of 150 such, drawn by lot, these leave the sides
/// least alike in the lows and the tail densest and least coloured.
const INTO: [f64; LINES] = [-1.0, -1.0, -1.0, -1.0, -1.0, -1.0, -1.0, 1.0, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, -1.0, -1.0];
const OUT_OF: [f64; LINES] = [-1.0, 1.0, 1.0, 1.0, 1.0, -1.0, 1.0, 1.0, 1.0, -1.0, 1.0, 1.0, -1.0, -1.0, -1.0, -1.0];
const ALONG: [f64; LINES] = [0.6, -0.74, 0.45, 0.52, 0.71, 0.63, 0.59, 0.55, -0.44, 0.58, -0.46, -0.54, 0.7, 0.52, -0.43, -0.5];
/// How loud a sound goes into the lines, so the hall of a click is about as loud as the click.
const LEVEL: f64 = 0.186;
/// How far the Modulation sways a line at full, in seconds.
const SWAY: f64 = 0.0003;
/// The allpasses a sound is spread out by before it goes in, each side's, in samples at 44.1 kHz.
const DIFFUSERS: [[f64; 4]; 2] = [[225.0, 341.0, 441.0, 556.0], [248.0, 364.0, 464.0, 579.0]];
/// The Damping at full, as the pole of a one-pole lowpass at 44.1 kHz that a sound passes each time
/// it goes through a line of `DAMPED` samples; and the frequency it takes as much of at any rate and
/// in as long in any line.
const DAMPING: f64 = 0.6;
const DAMPED: f64 = 1378.0;
const DAMPED_AT: f64 = 5000.0;
/// The early reflections, each side's: when each comes, in milliseconds in a middling room (half as
/// soon in the smallest, half again as late in the biggest), and how much of it. They come closer
/// together as they go; when and which way round was searched for, for each side to be as loud in every
/// octave and neither to cancel the other in mono.
const EARLY: [[(f64, f64); 14]; 2] = [
    [(11.0, 0.8), (18.2, -0.68), (25.1, -0.58), (29.8, 0.52), (36.8, 0.45), (42.1, 0.4), (46.8, 0.36), (52.2, 0.32), (58.5, 0.28), (63.1, 0.25), (66.6, -0.23), (71.2, 0.21), (75.7, 0.19), (80.6, 0.17)],
    [(13.0, 0.8), (19.8, 0.69), (26.5, -0.59), (31.5, 0.53), (39.1, -0.45), (44.2, 0.4), (51.8, 0.34), (56.6, 0.3), (62.0, -0.27), (66.7, 0.24), (71.5, 0.22), (75.1, 0.2), (78.5, -0.19), (83.3, 0.17)],
];
/// The allpasses they are blurred by, each side's, in samples at 44.1 kHz: no wall is a mirror.
const BLUR: [[f64; 3]; 2] = [[67.0, 113.0, 179.0], [61.0, 127.0, 191.0]];
/// How long the hall takes to get most of the way to another Size, and to what else is turned, in
/// seconds.
const RESIZE: f64 = 0.08;
const SETTLE: f64 = 0.03;

/// A delay line read between samples.
struct Line {
    /// A power of two long, so going round it is a mask.
    buffer: Vec<f64>,
    at: usize,
}

impl Line {
    /// One that can be read up to `delay` samples back.
    fn new(delay: f64) -> Self {
        Self { buffer: vec![0.0; (delay as usize + 4).next_power_of_two()], at: 0 }
    }

    /// Where what went in `delay` samples before what goes in next is (1 is what just went in): the
    /// sample before it, and how far past that.
    fn place(&self, delay: f64) -> (usize, f64) {
        let len = self.buffer.len();
        let back = self.at as f64 + len as f64 - delay.clamp(1.0, (len - 3) as f64);
        (back as usize, back.fract())
    }

    fn sample(&self, i: usize) -> f64 {
        self.buffer[i & (self.buffer.len() - 1)]
    }

    /// What went in `delay` samples ago, read between samples by a cubic (read by straight lines, a
    /// loop's feedback dulled its tail more at 44.1 kHz than at 96); within a sample of what just
    /// went in, by a straight line, as there is nothing newer to read round.
    fn read(&self, delay: f64) -> f64 {
        if delay < 2.0 {
            return self.glance(delay);
        }
        let (i, part) = self.place(delay);
        hermite(self.sample(i - 1), self.sample(i), self.sample(i + 1), self.sample(i + 2), part)
    }

    /// Read by a straight line, for what is heard once and doesn't go round.
    fn glance(&self, delay: f64) -> f64 {
        let (i, part) = self.place(delay);
        self.sample(i) + (self.sample(i + 1) - self.sample(i)) * part
    }

    fn write(&mut self, x: f64) {
        self.buffer[self.at] = x;
        self.at = (self.at + 1) & (self.buffer.len() - 1);
    }

    fn clear(&mut self) {
        self.buffer.fill(0.0);
    }
}

/// An allpass: every frequency comes out as loud as it went in, spread out in time.
struct Allpass {
    buffer: Vec<f64>,
    at: usize,
    /// The most it may scatter.
    most: f64,
}

impl Allpass {
    fn new(delay: f64) -> Self {
        Self { buffer: vec![0.0; (delay.round() as usize).max(1)], at: 0, most: 1.0 }
    }

    /// `g` is how much it scatters; at 0.62 what comes straight through and its first echo are as
    /// loud.
    fn run(&mut self, x: f64, g: f64) -> f64 {
        let g = g.min(self.most);
        let echo = self.buffer[self.at];
        let held = x - echo * g;
        self.buffer[self.at] = held;
        self.at = if self.at + 1 == self.buffer.len() { 0 } else { self.at + 1 };
        echo + held * g
    }
}

/// How much is left of a sound after `samples`, of one that is 60 dB down after `decay` of them.
fn left_after(samples: f64, decay: f64) -> f64 {
    10f64.powf(-3.0 * samples / decay)
}

/// Mixes what comes out of the lines so that each goes back into all of them, none gained or lost: a
/// Hadamard matrix.
fn scatter(x: &mut [f64; LINES]) {
    for half in [1, 2, 4, 8] {
        for i in (0..LINES).filter(|i| i & half == 0) {
            (x[i], x[i + half]) = (x[i] + x[i + half], x[i] - x[i + half]);
        }
    }
    for x in x {
        *x *= 0.25;
    }
}

/// What the hall is like: as it is turned, or on the way there.
#[derive(Clone, Copy)]
struct Room {
    /// The Size, as a factor on every distance.
    size: f64,
    /// In samples.
    decay: f64,
    damping: f64,
    /// How far the lines sway, in samples.
    sway: f64,
    diffusion: f64,
    early: f64,
    /// How far it is open: closed, or frozen, nothing more goes in and the walls take nothing out.
    open: f64,
}

impl Room {
    /// `len` samples on the way from here to `to`.
    fn towards(&self, to: &Room, len: usize, rate: f64) -> Room {
        let left = |seconds: f64| (-(len as f64) / (seconds * rate)).exp();
        let (resizing, settling) = (left(RESIZE), left(SETTLE));
        let glide = |from: f64, to: f64, left: f64| to + (from - to) * left;
        Room {
            size: glide(self.size, to.size, resizing),
            decay: glide(self.decay, to.decay, settling),
            damping: glide(self.damping, to.damping, settling),
            sway: glide(self.sway, to.sway, settling),
            diffusion: glide(self.diffusion, to.diffusion, settling),
            early: glide(self.early, to.early, settling),
            open: glide(self.open, to.open, settling),
        }
    }

    /// The loops at `now` seconds, on the way to `to`.
    fn loops(&self, to: &Room, now: f64, rate: f64) -> Loops {
        let turn = |rate: f64| (TAU * DAMPED_AT / rate).cos();
        // How much of a sound's power at `DAMPED_AT` the Damping leaves over `DAMPED` samples.
        let pole = self.damping * DAMPING;
        let power = (1.0 - pole).powi(2) / (1.0 - 2.0 * pole * turn(44100.0) + pole * pole);
        let mut loops = Loops { delay: [0.0; LINES], along: [0.0; LINES], feedback: [0.0; LINES], damp: [0.0; LINES] };
        for (k, length) in LENGTHS.iter().enumerate() {
            let middling = length * rate / 44100.0;
            let delay = middling * self.size;
            let sway = self.sway * (TAU * (now * (0.07 + 0.055 * k as f64) + k as f64 * 0.37)).sin();
            // Frozen, a line comes to rest on whole samples: read between them it would lose some of
            // its highs each time round, for good. What is heard along it sways on.
            let rest = (middling * to.size).round() - middling * to.size;
            loops.delay[k] = delay + sway * self.open + rest * (1.0 - self.open);
            loops.along[k] = delay * ALONG[k].abs() + sway;
            loops.feedback[k] = 1.0 - self.open * (1.0 - left_after(delay, self.decay));
            // The pole that leaves the line's share of it.
            let power = power.powf(length / DAMPED).min(1.0 - 1e-9);
            let (a, b) = (1.0 - power * turn(rate), 1.0 - power);
            loops.damp[k] = self.open * (a - (a * a - b * b).sqrt()) / b;
        }
        loops
    }
}

/// What the lines do at one moment: how long each is, how far along it the other side hears it, how
/// much of what comes out of it goes round again, and the pole of the lowpass that damps it.
#[derive(Clone, Copy)]
struct Loops {
    delay: [f64; LINES],
    along: [f64; LINES],
    feedback: [f64; LINES],
    damp: [f64; LINES],
}

/// The hall: a feedback delay network. Each side's sound, spread out by allpasses, goes into eight
/// lines; what comes out of all sixteen, damped, is mixed and goes back into every one.
struct Hall {
    rate: f64,
    lines: Vec<Line>,
    damped: [f64; LINES],
    diffusers: [Vec<Allpass>; 2],
    early: [Line; 2],
    blur: [Vec<Allpass>; 2],
    /// Where the last block left it; None before there was one.
    last: Option<(Room, Loops)>,
}

impl Hall {
    fn new(rate: f64) -> Self {
        let scale = rate / 44100.0;
        let allpasses = |lengths: &[f64]| lengths.iter().map(|t| Allpass::new(t * scale)).collect();
        Self {
            rate,
            lines: LENGTHS.iter().map(|t| Line::new(t * scale * 1.5 + SWAY * rate)).collect(),
            damped: [0.0; LINES],
            diffusers: DIFFUSERS.map(|side| allpasses(&side)),
            early: std::array::from_fn(|_| Line::new(0.13 * rate)),
            blur: BLUR.map(|side| allpasses(&side)),
            last: None,
        }
    }

    /// Silences it.
    fn clear(&mut self) {
        for line in self.lines.iter_mut().chain(&mut self.early) {
            line.clear();
        }
        for allpass in self.diffusers.iter_mut().chain(&mut self.blur).flatten() {
            allpass.buffer.fill(0.0);
        }
        self.damped = [0.0; LINES];
        self.last = None;
    }

    /// A block of `len` samples from the song's `frame`: each side `fed` in, the hall out.
    fn run(&mut self, to: Room, frame: u64, len: usize, fed: &[[f64; SLICE]; 2]) -> [[f64; SLICE]; 2] {
        let rate = self.rate;
        // The lines' sways are where the song's frames have them, so a copy of a track plays what it
        // does.
        let now = |frame: u64| frame as f64 / rate;
        let (from, mut loops) = self.last.unwrap_or_else(|| (to, to.loops(&to, now(frame), rate)));
        let room = from.towards(&to, len, rate);
        let next = room.loops(&to, now(frame + len as u64), rate);
        self.last = Some((room, next));
        let step = |from: &[f64; LINES], to: &[f64; LINES]| -> [f64; LINES] { std::array::from_fn(|k| (to[k] - from[k]) / len as f64) };
        let (delay, along) = (step(&loops.delay, &next.delay), step(&loops.along, &next.along));
        let (feedback, damp) = (step(&loops.feedback, &next.feedback), step(&loops.damp, &next.damp));
        // An allpass rings too: for no more than half the Decay.
        for allpass in self.diffusers.iter_mut().chain(&mut self.blur).flatten() {
            allpass.most = left_after(allpass.buffer.len() as f64, room.decay / 2.0);
        }
        let mut wet = [[0.0; SLICE]; 2];
        for i in 0..len {
            for k in 0..LINES {
                loops.delay[k] += delay[k];
                loops.along[k] += along[k];
                loops.feedback[k] += feedback[k];
                loops.damp[k] += damp[k];
            }
            let part = (i + 1) as f64 / len as f64;
            let glide = |from: f64, to: f64| from + (to - from) * part;
            let (size, diffusion) = (glide(from.size, room.size), glide(from.diffusion, room.diffusion));
            let (early, open) = (glide(from.early, room.early), glide(from.open, room.open));
            let mut spread = [0.0; 2];
            for side in 0..2 {
                // Each side hears a little of the other, so a sound on one side has its hall on both.
                let x = (fed[side][i] * 0.7 + fed[1 - side][i] * 0.3) * open * LEVEL;
                spread[side] = self.diffusers[side].iter_mut().fold(x, |x, allpass| allpass.run(x, diffusion));
                self.early[side].write(fed[side][i] * open);
                let reflections: f64 = EARLY[side].iter().map(|(ms, gain)| self.early[side].glance(ms / 1000.0 * rate * size) * gain).sum();
                wet[side][i] = self.blur[side].iter_mut().fold(reflections, |x, allpass| allpass.run(x, diffusion)) * early;
            }
            let mut x = [0.0; LINES];
            for (k, line) in self.lines.iter().enumerate() {
                let side = k / (LINES / 2);
                let end = line.read(loops.delay[k]);
                wet[side][i] += end * OUT_OF[k];
                wet[1 - side][i] += line.glance(loops.along[k]) * ALONG[k].signum();
                self.damped[k] = end + (self.damped[k] - end) * loops.damp[k];
                x[k] = self.damped[k] * loops.feedback[k];
            }
            scatter(&mut x);
            for (k, line) in self.lines.iter_mut().enumerate() {
                line.write(x[k] + spread[k / (LINES / 2)] * INTO[k]);
            }
        }
        wet
    }
}

/// Where a line is read from, moving to another place by fading over to it: sliding there would play
/// what lies between, sped up.
#[derive(Clone, Copy, Default)]
struct Tap {
    /// None before it was first read.
    at: Option<f64>,
    to: f64,
    /// How much of `to` is heard; none while it stays where it is.
    over: f64,
}

impl Tap {
    /// Reads `line` at `delay`, or `step` further on the way there.
    fn read(&mut self, line: &Line, delay: f64, step: f64) -> f64 {
        let at = *self.at.get_or_insert(delay);
        if self.over == 0.0 {
            if delay == at {
                return line.read(at);
            }
            self.to = delay;
        }
        self.over += step;
        if self.over >= 1.0 {
            (self.at, self.over) = (Some(self.to), 0.0);
            return line.read(self.to);
        }
        line.read(at) * (1.0 - self.over) + line.read(self.to) * self.over
    }
}

/// A low or high cut, off at the end of its range so a response plays as it is. Its frequency glides,
/// and it fades in and out where it is turned on and off.
struct Cut {
    filter: Biquad,
    /// Makes it a cut at a frequency, at a rate.
    set: fn(&mut Biquad, f64, f64),
    /// Its frequency and how much of it is heard; None before the first block.
    last: Option<(f64, f64)>,
}

impl Cut {
    fn new(set: fn(&mut Biquad, f64, f64)) -> Self {
        Self { filter: Biquad::default(), set, last: None }
    }

    /// Cuts `len` samples of both sides at `hz`, or lets them through where it isn't `on`.
    fn run(&mut self, x: &mut [[f64; SLICE]; 2], len: usize, hz: f64, on: bool, rate: f64) {
        let whole = if on { 1.0 } else { 0.0 };
        let (from, heard) = self.last.unwrap_or((hz, whole));
        // Unheard, it needn't glide from where it was.
        let from = if heard == 0.0 { hz } else { from };
        let hz = hz * (from / hz).powf((-(len as f64) / (SETTLE * rate)).exp());
        let step = (whole - 0.5) * 2.0 / (SETTLE * rate);
        let heard = |i: usize| (heard + step * i as f64).clamp(0.0, 1.0);
        self.last = Some((hz, heard(len)));
        if !on && heard(0) == 0.0 {
            self.filter = Biquad::default();
            return;
        }
        (self.set)(&mut self.filter, hz, rate);
        for (side, x) in x.iter_mut().enumerate() {
            for (i, x) in x[..len].iter_mut().enumerate() {
                *x += (self.filter.run(*x, side) - *x) * heard(i + 1);
            }
        }
    }
}

/// An impulse response ready to convolve with at one rate: each side cut into partitions, each a
/// spectrum of twice the partition's length, scaled so the whole has unit energy.
pub struct Impulse {
    partitions: usize,
    spectra: [Vec<Complex<f32>>; 2],
}

impl Impulse {
    fn build(buffer: &AudioBuffer, rate: f64) -> Self {
        let n = 2 * PARTITION;
        let ratio = buffer.rate as f64 / rate;
        let frames = ((buffer.len() as f64 / ratio) as usize).min((LONGEST * rate) as usize).max(1);
        let partitions = frames.div_ceil(PARTITION);
        // Resampled to `rate`.
        let (left, right) = (0..frames).map(|i| stretch::sinc(i as f64 * ratio, ratio, |k| stretch::frame(buffer, k)).into()).unzip();
        let sides: [Vec<f64>; 2] = [left, right];
        let energy: f64 = sides.iter().map(|s| s.iter().map(|v| v * v).sum::<f64>()).sum::<f64>() / 2.0;
        let gain = if energy > 1e-12 { 1.0 / energy.sqrt() } else { 0.0 };
        let fft = FftPlanner::<f32>::new().plan_fft_forward(n);
        let mut scratch = vec![Complex::new(0.0, 0.0); fft.get_inplace_scratch_len()];
        let spectra = sides.map(|side| {
            let mut out = Vec::with_capacity(partitions * n);
            for p in 0..partitions {
                let mut piece: Vec<Complex<f32>> = (0..n).map(|i| Complex::new(if i < PARTITION { side.get(p * PARTITION + i).copied().unwrap_or(0.0) as f32 * gain as f32 } else { 0.0 }, 0.0)).collect();
                fft.process_with_scratch(&mut piece, &mut scratch);
                out.extend_from_slice(&piece);
            }
            out
        });
        Self { partitions, spectra }
    }

    pub(super) fn partitions(&self) -> usize {
        self.partitions
    }
}

/// An impulse response built for a sample at a rate.
type Built = (Arc<AudioBuffer>, u32, Arc<Impulse>);

/// Impulse responses built off the audio thread, by the sample they came from and the rate.
static IMPULSES: Mutex<Vec<Built>> = Mutex::new(Vec::new());

/// Builds (or finds) the impulse response for `buffer` at `rate`. Call from the UI or when
/// preparing a render, never from the audio thread.
pub fn ensure_impulse(buffer: &Arc<AudioBuffer>, rate: u32) -> Arc<Impulse> {
    if let Some(impulse) = impulse(buffer, rate) {
        return impulse;
    }
    let impulse = Arc::new(Impulse::build(buffer, rate as f64));
    let mut cache = IMPULSES.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|(b, _, _)| Arc::strong_count(b) > 1);
    cache.push((buffer.clone(), rate, impulse.clone()));
    impulse
}

/// The impulse response a device last found for its sample, so a block doesn't go without one
/// while another thread holds the cache (building one for another device, a dropout).
#[derive(Default)]
pub(super) struct Found {
    buffer: Option<Arc<AudioBuffer>>,
    impulse: Option<Arc<Impulse>>,
}

impl Found {
    pub(super) fn find(&mut self, buffer: &Arc<AudioBuffer>, rate: u32) -> Option<Arc<Impulse>> {
        if self.buffer.as_ref().is_some_and(|b| Arc::ptr_eq(b, buffer)) && self.impulse.is_some() {
            return self.impulse.clone();
        }
        let found = impulse(buffer, rate);
        if found.is_some() {
            (self.buffer, self.impulse) = (Some(buffer.clone()), found.clone());
        }
        found
    }
}

/// The ready impulse response for `buffer` at `rate`, without waiting: the audio thread gets None
/// while it is being built.
pub fn impulse(buffer: &Arc<AudioBuffer>, rate: u32) -> Option<Arc<Impulse>> {
    let cache = IMPULSES.try_lock().ok()?;
    cache.iter().find(|(b, r, _)| Arc::ptr_eq(b, buffer) && *r == rate).map(|(_, _, i)| i.clone())
}

/// The convolution's running state: the input gathered a partition at a time, the spectra of its
/// last partitions (as many as the response has), and the output ready to give out.
pub(super) struct Convolver {
    fft: Arc<dyn Fft<f32>>,
    ifft: Arc<dyn Fft<f32>>,
    scratch: Vec<Complex<f32>>,
    frame: Vec<Complex<f32>>,
    sum: Vec<Complex<f32>>,
    /// The partition before the one gathering, each side, and the one gathering.
    last: [Vec<f32>; 2],
    pending: [Vec<f32>; 2],
    filled: usize,
    /// The input's spectra, newest at `head`, each side; sized for the response.
    history: [Vec<Complex<f32>>; 2],
    head: usize,
    ready: [Vec<f32>; 2],
    read: usize,
    /// The dry, held back as long as the convolution is late.
    dry: [Vec<f32>; 2],
    dry_at: usize,
    /// Which response the history is sized for.
    for_impulse: Option<Arc<Impulse>>,
}

impl Convolver {
    pub(super) fn new() -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let n = 2 * PARTITION;
        let (fft, ifft) = (planner.plan_fft_forward(n), planner.plan_fft_inverse(n));
        let scratch = vec![Complex::new(0.0, 0.0); fft.get_inplace_scratch_len().max(ifft.get_inplace_scratch_len())];
        Self {
            fft,
            ifft,
            scratch,
            frame: vec![Complex::new(0.0, 0.0); n],
            sum: vec![Complex::new(0.0, 0.0); n],
            last: [vec![0.0; PARTITION], vec![0.0; PARTITION]],
            pending: [vec![0.0; PARTITION], vec![0.0; PARTITION]],
            filled: 0,
            history: [Vec::new(), Vec::new()],
            head: 0,
            ready: [vec![0.0; PARTITION], vec![0.0; PARTITION]],
            read: 0,
            dry: [vec![0.0; PARTITION], vec![0.0; PARTITION]],
            dry_at: 0,
            for_impulse: None,
        }
    }

    /// Makes ready for `impulse`, starting over when it is another than before.
    pub(super) fn prepare(&mut self, impulse: &Arc<Impulse>) {
        if self.for_impulse.as_ref().is_some_and(|i| Arc::ptr_eq(i, impulse)) {
            return;
        }
        // Room for the response's partitions of input: taken here, on the audio thread, once
        // for each response loaded.
        let n = 2 * PARTITION * impulse.partitions;
        for side in &mut self.history {
            side.clear();
            side.resize(n, Complex::new(0.0, 0.0));
        }
        for side in self.last.iter_mut().chain(&mut self.pending).chain(&mut self.ready) {
            side.fill(0.0);
        }
        (self.filled, self.head, self.read) = (0, 0, 0);
        self.for_impulse = Some(impulse.clone());
    }

    /// Has it start over with the next `prepare`.
    fn forget(&mut self) {
        self.for_impulse = None;
    }

    /// One sample in each side, one out, `used` of the response's partitions played: the sound
    /// `PARTITION` samples late.
    pub(super) fn next(&mut self, impulse: &Impulse, x: [f32; 2], used: usize) -> [f32; 2] {
        let out = [self.ready[0][self.read], self.ready[1][self.read]];
        self.pending[0][self.filled] = x[0];
        self.pending[1][self.filled] = x[1];
        self.filled += 1;
        self.read += 1;
        if self.filled == PARTITION {
            self.convolve(impulse, used);
            (self.filled, self.read) = (0, 0);
        }
        out
    }

    fn convolve(&mut self, impulse: &Impulse, used: usize) {
        let n = 2 * PARTITION;
        let parts = impulse.partitions;
        self.head = (self.head + 1) % parts;
        for side in 0..2 {
            for i in 0..PARTITION {
                self.frame[i] = Complex::new(self.last[side][i], 0.0);
                self.frame[PARTITION + i] = Complex::new(self.pending[side][i], 0.0);
            }
            self.fft.process_with_scratch(&mut self.frame, &mut self.scratch);
            self.history[side][self.head * n..(self.head + 1) * n].copy_from_slice(&self.frame);
            self.sum.fill(Complex::new(0.0, 0.0));
            for k in 0..used.min(parts) {
                // The last few partitions played fade out, so a Length that moves doesn't step.
                let weight = ((used - k) as f32 / 4.0).min(1.0);
                let at = (self.head + parts - k) % parts;
                let (x, h) = (&self.history[side][at * n..(at + 1) * n], &impulse.spectra[side][k * n..(k + 1) * n]);
                for ((s, x), h) in self.sum.iter_mut().zip(x).zip(h) {
                    *s += x * h * weight;
                }
            }
            self.ifft.process_with_scratch(&mut self.sum, &mut self.scratch);
            for i in 0..PARTITION {
                self.ready[side][i] = self.sum[PARTITION + i].re / n as f32;
            }
            self.last[side].copy_from_slice(&self.pending[side]);
        }
    }

    /// The dry, `PARTITION` samples late.
    pub(super) fn delay_dry(&mut self, x: [f32; 2]) -> [f32; 2] {
        let out = [self.dry[0][self.dry_at], self.dry[1][self.dry_at]];
        self.dry[0][self.dry_at] = x[0];
        self.dry[1][self.dry_at] = x[1];
        self.dry_at = (self.dry_at + 1) % PARTITION;
        out
    }
}

pub struct Reverb {
    rate: f64,
    /// The Mode of the last block.
    mode: usize,
    pre: [Line; 2],
    taps: [Tap; 2],
    low_cut: Cut,
    hall: Hall,
    convolver: Convolver,
    found: Found,
    high_cut: Cut,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Reverb {
    pub fn new(sample_rate: f64) -> Self {
        Self {
            rate: sample_rate,
            mode: r::HALL,
            pre: std::array::from_fn(|_| Line::new(PRE_DELAY * sample_rate)),
            taps: [Tap::default(); 2],
            low_cut: Cut::new(Biquad::highpass),
            hall: Hall::new(sample_rate),
            convolver: Convolver::new(),
            found: Found::default(),
            high_cut: Cut::new(Biquad::lowpass),
            glides: Glides::new(),
            last: None,
        }
    }

    fn run(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, samples: &[Option<Arc<AudioBuffer>>]) {
        let (rate, len) = (self.rate, ctx.len);
        let glide = self.glides.begin(params, len);
        let share = |index: usize, fallback: f64| (param(params, index, fallback) / 100.0).clamp(0.0, 1.0);
        let mode = param(params, r::MODE, 0.0).round() as usize;
        if mode != self.mode {
            // What rang when it was last in this Mode is long over.
            self.hall.clear();
            self.convolver.forget();
            self.mode = mode;
        }
        // In through the pre-delay and the low cut.
        let pre_delay = (param(params, r::PRE_DELAY, 0.0) / 1000.0 * rate).max(1.0);
        let mut fed = [[0.0; SLICE]; 2];
        for (side, dry) in [&buf.l, &buf.r].into_iter().enumerate() {
            for i in 0..len {
                self.pre[side].write(dry[i] as f64);
                fed[side][i] = self.taps[side].read(&self.pre[side], pre_delay, 1.0 / (MOVE * rate));
            }
        }
        let (low, high) = (param(params, r::LOW_CUT, 60.0), param(params, r::HIGH_CUT, 12000.0));
        self.low_cut.run(&mut fed, len, low, low > 20.5, rate);
        let mut wet = [[0.0; SLICE]; 2];
        if mode == r::CONVOLUTION {
            if let Some(impulse) = samples.first().and_then(|s| s.as_ref()).and_then(|b| self.found.find(b, rate as u32)) {
                self.convolver.prepare(&impulse);
                let used = (share(r::LENGTH, 100.0) * impulse.partitions as f64).ceil() as usize;
                for i in 0..len {
                    let y = self.convolver.next(&impulse, [fed[0][i] as f32, fed[1][i] as f32], used);
                    (wet[0][i], wet[1][i]) = (y[0] as f64, y[1] as f64);
                }
            }
            for i in 0..len {
                [buf.l[i], buf.r[i]] = self.convolver.delay_dry([buf.l[i], buf.r[i]]);
            }
        } else {
            let room = Room {
                size: 0.5 + share(r::SIZE, 50.0),
                decay: param(params, r::DECAY, 2.5).max(0.05) * rate,
                damping: share(r::DAMPING, 40.0),
                sway: share(r::MODULATION, 30.0) * SWAY * rate,
                diffusion: 0.33 + 0.45 * share(r::DIFFUSION, 60.0),
                early: share(r::EARLY, 30.0) * 0.5,
                open: if param(params, r::FREEZE, 0.0) >= 0.5 { 0.0 } else { 1.0 },
            };
            wet = self.hall.run(room, ctx.frame, len, &fed);
        }
        self.high_cut.run(&mut wet, len, high, high < 19999.0, rate);
        for (i, (left, right)) in buf.l.iter_mut().zip(&mut buf.r).enumerate().take(len) {
            let (mix, width) = ((glide.at(r::MIX, i, 20.0) / 100.0).clamp(0.0, 1.0), (glide.at(r::WIDTH, i, 100.0) / 100.0).clamp(0.0, 1.0));
            // The width: the sides' difference scaled.
            let (mid, diff) = ((wet[0][i] + wet[1][i]) * 0.5, (wet[0][i] - wet[1][i]) * 0.5 * width);
            *left = (*left as f64 * (1.0 - mix) + (mid + diff) * mix) as f32;
            *right = (*right as f64 * (1.0 - mix) + (mid - diff) * mix) as f32;
        }
    }
}

impl Effect for Reverb {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        self.process_with(ctx, params, buf, None, &[]);
    }

    fn process_with(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, _key: Option<&Block>, samples: &[Option<Arc<AudioBuffer>>]) {
        let input = peak(buf, ctx.len);
        self.run(ctx, params, buf, samples);
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: 1.0, ..Default::default() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = crate::model::Device::create("Reverb", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// An impulse through the reverb for `seconds` at `rate`, with `samples`: both sides.
    fn ring(params: &[f32], rate: f32, seconds: f32, samples: &[Option<Arc<AudioBuffer>>]) -> (Vec<f32>, Vec<f32>) {
        play(|_| params, |i| if i == 0 { 1.0 } else { 0.0 }, rate, seconds, samples)
    }

    /// `input`, by the sample, on both sides through the reverb for `seconds` at `rate`, set as
    /// `params` has it at each time.
    fn play<'a>(params: impl Fn(f32) -> &'a [f32], input: impl Fn(usize) -> f32, rate: f32, seconds: f32, samples: &[Option<Arc<AudioBuffer>>]) -> (Vec<f32>, Vec<f32>) {
        let mut reverb = Reverb::new(rate as f64);
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for frame in 0..(seconds * rate / SLICE as f32) as u64 {
            let mut buf = Block::default();
            for i in 0..SLICE {
                buf.l[i] = input(frame as usize * SLICE + i);
                buf.r[i] = buf.l[i];
            }
            let params = params(frame as f32 * SLICE as f32 / rate);
            let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: frame * SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            reverb.process_with(&ctx, params, &mut buf, None, samples);
            l.extend_from_slice(&buf.l);
            r.extend_from_slice(&buf.r);
        }
        (l, r)
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    fn db(x: f64) -> f64 {
        20.0 * x.max(1e-12).log10()
    }

    /// The hall alone, wide open, with `edits`.
    fn hall(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut all = vec![(r::MIX, 100.0), (r::EARLY, 0.0), (r::LOW_CUT, 20.0), (r::HIGH_CUT, 20000.0)];
        all.extend_from_slice(edits);
        values(&all)
    }

    fn noise(i: usize) -> f32 {
        let mut x = (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 27;
        (x >> 40) as f32 / (1 << 23) as f32 - 1.0
    }

    /// Leaves what of `x` is above `hz`, 24 dB an octave.
    fn above(hz: f64, x: &mut [f32], rate: f32) {
        let pole = (-TAU * hz / rate as f64).exp() as f32;
        for _ in 0..4 {
            let (mut last, mut high) = (0.0, 0.0);
            for v in &mut *x {
                high = pole * (high + *v - last);
                last = std::mem::replace(v, high);
            }
        }
    }

    /// The spectrum of `x`, `size` long, each frequency's value.
    fn spectrum(x: &[f32], size: usize) -> Vec<Complex<f32>> {
        let mut out: Vec<Complex<f32>> = x.iter().map(|v| Complex::new(*v, 0.0)).collect();
        out.resize(size, Complex::new(0.0, 0.0));
        FftPlanner::new().plan_fft_forward(size).process(&mut out);
        out
    }

    #[test]
    fn the_tail_is_dense_soon_and_rings_on_no_note() {
        // How dense the echoes are 20 ms round `t` (J. Abel and P. Huang, 2006): the share of samples
        // further out than their level, against noise's, 1.
        let rate = 48000.0;
        let dense = |x: &[f32], t: f32| {
            let x = &x[((t - 0.01) * rate) as usize..((t + 0.01) * rate) as usize];
            let level = rms(x);
            x.iter().filter(|v| (**v as f64).abs() > level).count() as f64 / x.len() as f64 / 0.3173
        };
        // Freeverb's combs were at 0.80 and 0.79, and in the biggest room at 0.66 and 0.62.
        for size in [50.0, 100.0] {
            let (l, _) = ring(&hall(&[(r::SIZE, size)]), rate, 0.2, &[]);
            let (soon, then) = (dense(&l, 0.08), dense(&l, 0.12));
            assert!(soon > 0.84 && then > 0.92, "Size {size}: {soon:.2} at 80 ms, {then:.2} at 120");
        }
        // How far its levels spread from one frequency to the next, against their mean round there:
        // noise's 5.6 dB, the combs' 9.4 with their notes standing out.
        let (l, _) = ring(&hall(&[]), rate, 1.7, &[]);
        let size = 1 << 18;
        let tail: Vec<f32> = l[4800..].iter().take(72000).enumerate().map(|(i, v)| v * (std::f32::consts::PI * i as f32 / 72000.0).sin().powi(2)).collect();
        let power: Vec<f64> = spectrum(&tail, size).iter().map(|c| c.norm_sqr() as f64).collect();
        let bin = |hz: f64| (hz * size as f64 / rate as f64) as usize;
        let levels: Vec<f64> = (bin(200.0)..bin(6000.0)).step_by(3).map(|k| {
            let round = &power[k * 8 / 9..k * 9 / 8];
            10.0 * (power[k] / (round.iter().sum::<f64>() / round.len() as f64)).max(1e-6).log10()
        }).collect();
        let mean = levels.iter().sum::<f64>() / levels.len() as f64;
        let spread = (levels.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / levels.len() as f64).sqrt();
        assert!(spread < 7.8, "{spread:.1} dB");
    }

    #[test]
    fn the_hall_rings_as_long_as_its_decay_says_in_any_room() {
        // Its lows and middle, as its highs die sooner by the way they are read between samples. The
        // combs' feedback stopped at 0.98: 20 s rang 5.7 in the smallest room and 11 in a middling one.
        let rate = 48000.0;
        for (size, decay) in [(0.0, 20.0), (50.0, 20.0), (0.0, 1.0), (100.0, 7.0)] {
            let params = hall(&[(r::SIZE, size), (r::DECAY, decay), (r::DAMPING, 0.0), (r::HIGH_CUT, 1000.0)]);
            let (l, _) = ring(&params, rate, 0.2 + decay * 0.35, &[]);
            let at = |t: f32| rms(&l[(t * rate) as usize..((t + decay * 0.05) * rate) as usize]);
            let rings = 60.0 * decay as f64 * 0.25 / db(at(0.2) / at(0.2 + decay * 0.25));
            assert!((rings / decay as f64 - 1.0).abs() < 0.1, "Size {size}: {decay} s rings {rings:.1}");
        }
    }

    #[test]
    fn the_hall_is_as_loud_however_it_scatters_and_holds_when_frozen() {
        // Freeverb's allpasses, which aren't quite, were 6 dB louder at a full Diffusion than at none.
        let rate = 48000.0;
        let loud = |diffusion: f32| {
            let params = hall(&[(r::DIFFUSION, diffusion)]);
            db(rms(&play(|_| &params, |i| noise(i) * 0.3, rate, 3.0, &[]).0[96000..]))
        };
        let apart = loud(100.0) - loud(0.0);
        assert!(apart.abs() < 0.5, "{apart:.1} dB");
        // Frozen, it is as loud as it was, and ten seconds later too, also above 8 kHz, where reading
        // between samples took 16 dB off it and more.
        let (open, frozen) = (hall(&[]), hall(&[(r::FREEZE, 1.0)]));
        let (mut l, _) = play(|t| if t < 2.0 { &open } else { &frozen }, |i| noise(i) * 0.3, rate, 13.0, &[]);
        let at = |l: &[f32], t: f32| db(rms(&l[(t * rate) as usize..((t + 1.0) * rate) as usize]));
        let (before, held) = (at(&l, 2.0) - at(&l, 1.0), at(&l, 12.0) - at(&l, 2.0));
        above(8000.0, &mut l, rate);
        let highs = at(&l, 12.0) - at(&l, 2.5);
        assert!(before.abs() < 2.0 && held.abs() < 1.0 && highs.abs() < 1.5, "{before:.1} dB as it freezes, {held:.1} in ten seconds, {highs:.1} of its highs");
    }

    #[test]
    fn the_sides_are_as_loud_in_mono_from_the_lows_up() {
        // How alike the sides are, octave by octave: a short tail's were at 0.9 round 63 Hz, so it was
        // hardly wide there, and at -0.5 round 125, thin in mono. Unlike, they lose 3 dB in mono in
        // every octave. The early reflections are over too soon to be so in the lowest.
        let rate = 48000.0;
        let size = 1 << 17;
        for (early, room, decay) in [(0.0, 0.0, 1.0), (0.0, 30.0, 0.6), (0.0, 50.0, 0.3), (0.0, 50.0, 2.5), (0.0, 100.0, 3.0), (100.0, 50.0, 0.1), (100.0, 30.0, 0.1)] {
            let (l, rr) = ring(&hall(&[(r::EARLY, early), (r::SIZE, room), (r::DECAY, decay)]), rate, 1.3, &[]);
            let (l, rr) = (spectrum(&l, size), spectrum(&rr, size));
            for octave in if early > 0.0 { 1 } else { 0 }..5 {
                let from = (44.0 * 2f32.powi(octave) * size as f32 / rate) as usize;
                let (mut ll, mut lr, mut r2) = (0.0, 0.0, 0.0);
                for (a, b) in l[from..2 * from].iter().zip(&rr[from..2 * from]) {
                    (ll, lr, r2) = (ll + a.norm_sqr(), lr + (a * b.conj()).re, r2 + b.norm_sqr());
                }
                let alike = lr / (ll * r2).sqrt();
                assert!(alike.abs() < 0.4, "Early {early}, Size {room}, {decay} s: {alike:.2} in octave {octave}");
            }
        }
    }

    #[test]
    fn nothing_clicks_that_is_turned_while_it_sounds() {
        // A low note through the hall, and what is above 3 kHz as a parameter jumps, against the
        // note: Size was at -33 dB, Diffusion at -22, Freeze at -50, Decay at -45, Pre-delay at -20,
        // the Low Cut at -59 and the High Cut, switched on, at -19.
        let rate = 48000.0;
        for (index, from, to) in [(r::SIZE, 80.0, 30.0), (r::SIZE, 30.0, 80.0), (r::DIFFUSION, 0.0, 100.0), (r::FREEZE, 0.0, 1.0), (r::DECAY, 10.0, 1.0), (r::DECAY, 1.0, 10.0), (r::PRE_DELAY, 0.0, 100.0), (r::EARLY, 0.0, 100.0), (r::LOW_CUT, 60.0, 500.0), (r::HIGH_CUT, 20000.0, 2000.0), (r::MODULATION, 0.0, 100.0)] {
            let (before, after) = (hall(&[(index, from)]), hall(&[(index, to)]));
            let note = |i: usize| ((TAU * 150.0 * i as f64 / rate as f64).sin() * 0.3 * (i as f64 / 4800.0).min(1.0)) as f32;
            let (mut l, _) = play(|t| if t < 1.0 { &before } else { &after }, note, rate, 1.4, &[]);
            let level = rms(&l[36000..48000]);
            above(3000.0, &mut l, rate);
            let click = db(l[47900..].iter().fold(0.0f32, |m, v| m.max(v.abs())) as f64 / level);
            assert!(click < -54.0, "parameter {index} from {from} to {to}: {click:.0} dB");
        }
    }

    #[test]
    fn another_mode_starts_silent() {
        // The hall's tail, stopped by a turn to Convolution, went on where it was when turned back.
        let (hall, convolution) = (hall(&[(r::DECAY, 10.0)]), hall(&[(r::MODE, r::CONVOLUTION as f32)]));
        let (l, _) = play(|t| if (0.5..1.5).contains(&t) { &convolution } else { &hall }, |i| if i < 12000 { noise(i) } else { 0.0 }, 48000.0, 2.0, &[]);
        assert!(rms(&l[14400..24000]) > 0.05 && rms(&l[72064..]) < 1e-6, "{} and {}", rms(&l[14400..24000]), rms(&l[72064..]));
    }

    #[test]
    fn a_response_at_another_rate_keeps_its_highs() {
        // 44.1 kHz played at 48: a click's highs at 15 kHz were 0.9 dB down, read by a cubic.
        let mut click = vec![0.0f32; 4410];
        click[2205] = 1.0;
        let response = Arc::new(AudioBuffer::new(44100, click.clone(), click));
        ensure_impulse(&response, 48000);
        let params = values(&[(r::MODE, r::CONVOLUTION as f32), (r::MIX, 100.0), (r::LOW_CUT, 20.0), (r::HIGH_CUT, 20000.0)]);
        let (l, _) = ring(&params, 48000.0, 0.2, &[Some(response)]);
        let x = spectrum(&l, 1 << 14);
        let at = |hz: usize| db(x[(hz << 14) / 48000].norm() as f64);
        assert!((at(15000) - at(1000)).abs() < 0.3, "{:.2} dB", at(15000) - at(1000));
    }

    #[test]
    fn the_steel_plate_answers_high_before_low() {
        // Bending waves run faster the higher they are: a tenth of its lows' energy is there after
        // 20.7 ms, of its highs' after 7.7. Noise dying away, as it was, had them at 12.3 and 9.1.
        let mut device = crate::model::Device::create("Reverb", crate::model::Uid(1)).unwrap();
        crate::presets::built_in_named("Reverb", "IR · Steel Plate").unwrap().apply(&mut device);
        let path = device.samples[0].as_ref().and_then(|m| m.path.clone()).unwrap();
        let plate = crate::audio_data::decode(&path, 48000).unwrap();
        // When a band of it has got to a tenth of the energy of its first 100 ms.
        let comes = |low: f32, high: f32| {
            let mut x = spectrum(&plate.left[..9600], 1 << 15);
            for (k, c) in x.iter_mut().enumerate() {
                let hz = k as f32 * 48000.0 / 32768.0;
                *c *= if hz > low && hz < high { 2.0 } else { 0.0 };
            }
            FftPlanner::new().plan_fft_inverse(1 << 15).process(&mut x);
            let whole: f32 = x[..4800].iter().map(|c| c.norm_sqr()).sum();
            let mut sum = 0.0;
            x.iter().position(|c| { sum += c.norm_sqr(); sum > whole / 10.0 }).unwrap() as f32 / 48.0
        };
        let (low, high) = (comes(80.0, 250.0), comes(5000.0, 12000.0));
        assert!(low > high + 8.0, "its lows come after {low:.1} ms, its highs after {high:.1}");
    }

    #[test]
    fn the_hall_is_as_bright_at_any_sample_rate() {
        // The share of a clap's tail above 4 kHz: its damping, taken a sample at a time, let 96 kHz
        // ring 7.5 dB brighter than 44.1 kHz.
        let bright = |rate: f32| {
            let params = values(&[(r::MIX, 100.0), (r::EARLY, 0.0), (r::HIGH_CUT, 20000.0), (r::LOW_CUT, 20.0)]);
            let (tail, _) = ring(&params, rate, 0.7, &[]);
            let tail = &tail[(0.3 * rate) as usize..];
            let pole = (-std::f64::consts::TAU * 4000.0 / rate as f64).exp();
            let (mut low, mut all, mut y) = (0.0, 0.0, 0.0);
            for x in tail {
                y = *x as f64 * (1.0 - pole) + y * pole;
                low += y * y;
                all += (*x as f64).powi(2);
            }
            10.0 * ((all - low) / all).log10()
        };
        let apart = bright(96000.0) - bright(44100.0);
        assert!(apart.abs() < 0.6, "96 kHz against 44.1 kHz: {apart:.2} dB");
    }

    #[test]
    fn the_hall_rings_down_over_its_decay_and_the_pre_delay_holds_it_back() {
        let rate = 48000.0;
        let params = values(&[(r::MIX, 100.0), (r::DECAY, 1.0), (r::DAMPING, 0.0), (r::MODULATION, 0.0), (r::EARLY, 0.0), (r::HIGH_CUT, 20000.0), (r::LOW_CUT, 20.0)]);
        let (l, _) = ring(&params, rate, 1.0, &[]);
        let at = |t: f32| rms(&l[(t * rate) as usize..((t + 0.05) * rate) as usize]);
        let fall = 20.0 * (at(0.2) / at(0.7)).log10();
        assert!((fall - 30.0).abs() < 6.0, "a 1 s decay falls {fall:.1} dB over half a second");
        // Nothing comes out for the pre-delay (the combs' shortest, 25 ms, after it); the dry
        // isn't held back.
        let first = |params: &[f32]| ring(params, rate, 0.3, &[]).0.iter().position(|v| v.abs() > 1e-6).unwrap() as f32 / rate;
        let late = values(&[(r::MIX, 100.0), (r::PRE_DELAY, 100.0), (r::EARLY, 0.0)]);
        assert!(first(&late) > 0.1 && first(&late) < 0.14, "{} s", first(&late));
        assert!(first(&params) < 0.03, "{} s", first(&params));
        let half = values(&[(r::MIX, 50.0), (r::PRE_DELAY, 100.0)]);
        assert_eq!(first(&half), 0.0, "the dry comes straight through");
    }

    #[test]
    fn the_width_closes_the_sides_together_and_the_early_reflections_come_first() {
        let rate = 48000.0;
        let correlation = |(l, r): (Vec<f32>, Vec<f32>)| {
            let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (*x * *y) as f64).sum::<f64>();
            dot(&l, &r) / (dot(&l, &l) * dot(&r, &r)).sqrt()
        };
        let wide = correlation(ring(&values(&[(r::MIX, 100.0), (r::WIDTH, 100.0)]), rate, 0.5, &[]));
        let narrow = correlation(ring(&values(&[(r::MIX, 100.0), (r::WIDTH, 0.0)]), rate, 0.5, &[]));
        assert!(wide < 0.9 && narrow > 0.999, "wide {wide:.3}, narrow {narrow:.4}");
        // With the early reflections alone, a small room's first comes within 10 ms and all are
        // over before the late reverb's first comb would have spoken.
        let only_early = values(&[(r::MIX, 100.0), (r::EARLY, 100.0), (r::DECAY, 0.1), (r::SIZE, 0.0)]);
        let (l, _) = ring(&only_early, rate, 0.2, &[]);
        let first = l.iter().position(|v| v.abs() > 1e-4).unwrap() as f32 / rate;
        assert!(first < 0.01, "{first} s");
    }

    /// A response of `seconds` of noise dying away, at `rate`.
    fn noise_response(seconds: f32, rate: u32) -> Arc<AudioBuffer> {
        let n = (seconds * rate as f32) as usize;
        let mut seed = 12345u32;
        let mut side = |offset: u32| -> Vec<f32> {
            seed ^= offset;
            (0..n)
                .map(|i| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    (seed as f64 / u32::MAX as f64 * 2.0 - 1.0) as f32 * (-3.0 * i as f32 / n as f32).exp()
                })
                .collect()
        };
        let (l, r) = (side(0), side(0x9E3779B9));
        Arc::new(AudioBuffer::new(rate, l, r))
    }

    #[test]
    fn the_convolution_plays_the_response_for_an_impulse_a_partition_late() {
        let rate = 48000.0f32;
        let response = noise_response(1.3, 48000);
        let impulse = ensure_impulse(&response, 48000);
        assert!(Arc::ptr_eq(&impulse, &super::impulse(&response, 48000).unwrap()), "built once, then found");
        let params = values(&[(r::MODE, r::CONVOLUTION as f32), (r::MIX, 100.0), (r::LOW_CUT, 20.0), (r::HIGH_CUT, 20000.0)]);
        let (l, rr) = ring(&params, rate, 2.0, &[Some(response.clone())]);
        assert!(l[..PARTITION].iter().all(|v| *v == 0.0), "nothing before the latency");
        // Each side is its own side of the response, scaled to unit energy.
        let energy: f64 = response.left.iter().chain(&response.right).map(|v| (*v as f64).powi(2)).sum::<f64>() / 2.0;
        let gain = 1.0 / energy.sqrt();
        for (out, want) in [(&l, &response.left), (&rr, &response.right)] {
            let worst = want.iter().enumerate().map(|(i, v)| (out[PARTITION + i] as f64 - *v as f64 * gain).abs()).fold(0.0, f64::max);
            assert!(worst < 1e-3, "the response comes out as it is: off by {worst}");
        }
        assert!(rms(&l[PARTITION + response.len() + 100..]) < 1e-5, "and nothing after it");
        // Half its Length plays half of it, fading at the end.
        let half = values(&[(r::MODE, r::CONVOLUTION as f32), (r::MIX, 100.0), (r::LENGTH, 50.0)]);
        let (l, _) = ring(&half, rate, 2.0, &[Some(response.clone())]);
        assert!(rms(&l[PARTITION + response.len() * 3 / 4..]) < 1e-5);
        assert!(rms(&l[PARTITION..PARTITION + response.len() / 4]) > 0.003);
        // At the session's rate twice the file's, a click half a second into the response comes
        // half a second late.
        let mut click = vec![0.0f32; 24000];
        click[12000] = 1.0;
        let late = Arc::new(AudioBuffer::new(24000, click.clone(), click));
        ensure_impulse(&late, 48000);
        let (l, _) = ring(&params, rate, 1.0, &[Some(late)]);
        let at = l.iter().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).unwrap().0;
        assert_eq!(at, PARTITION + 24000, "{at}");
        // Without a response (or before it is built) the dry comes through, held back as the
        // response would be.
        let (l, _) = ring(&values(&[(r::MODE, r::CONVOLUTION as f32), (r::MIX, 50.0)]), rate, 0.1, &[None]);
        assert_eq!(l.iter().position(|v| *v != 0.0), Some(PARTITION));
    }

    /// How long a ringing takes to fall 60 dB, by the energy it has still to come: three times as
    /// long as that takes to fall from 5 dB down to 25 (its T20).
    fn t60(x: &[f32], rate: f32) -> f32 {
        let mut left: Vec<f64> = x.iter().rev().scan(0.0, |sum, v| {
            *sum += (*v as f64).powi(2);
            Some(*sum)
        }).collect();
        left.reverse();
        let below = |db: f64| left.iter().position(|e| 10.0 * (e / left[0]).log10() < db).unwrap() as f32 / rate;
        (below(-25.0) - below(-5.0)) * 3.0
    }

    #[test]
    fn the_impulse_response_presets_bring_their_space() {
        // Measured when they were made: Wooden Room 0.52 s, Steel Plate 1.71, Concert Hall 1.92,
        // Stone Church 3.24, each with its sides apart (correlation under 0.12).
        let rate = 48000.0f32;
        let expected = [("IR · Wooden Room", 0.4..0.65), ("IR · Steel Plate", 1.55..2.05), ("IR · Concert Hall", 1.65..2.2), ("IR · Stone Church", 2.9..3.6)];
        for (name, range) in expected {
            let preset = crate::presets::built_in_named("Reverb", name).unwrap_or_else(|| panic!("no {name}"));
            let mut device = crate::model::Device::create("Reverb", crate::model::Uid(1)).unwrap();
            preset.apply(&mut device);
            let mode = &device.params[r::MODE];
            assert_eq!(mode.denormalize(mode.value).round() as usize, r::CONVOLUTION, "{name} convolves");
            let path = device.samples[0].as_ref().and_then(|m| m.path.clone()).unwrap_or_else(|| panic!("{name} brings its response"));
            let response = Arc::new(crate::audio_data::decode(&path, rate as u32).unwrap());
            ensure_impulse(&response, rate as u32);
            let params = values(&[(r::MODE, r::CONVOLUTION as f32), (r::MIX, 100.0), (r::LOW_CUT, 20.0), (r::HIGH_CUT, 20000.0)]);
            let (l, rr) = ring(&params, rate, response.duration() as f32 + 0.2, &[Some(response.clone())]);
            let wet: Vec<f32> = l[PARTITION..].iter().zip(&rr[PARTITION..]).map(|(a, b)| (a + b) / 2.0).collect();
            let t = t60(&wet, rate);
            assert!(range.contains(&t), "{name} rings {t:.2} s");
            let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (*x * *y) as f64).sum::<f64>();
            let correlation = dot(&l, &rr) / (dot(&l, &l) * dot(&rr, &rr)).sqrt();
            assert!(correlation.abs() < 0.15, "{name}'s sides: {correlation:.2}");
        }
    }

    #[test]
    fn it_is_late_only_when_convolving() {
        use crate::model::{Device, Uid};
        let mut d = Device::create("Reverb", Uid(1)).unwrap();
        assert_eq!(d.builtin_latency(48000.0), 0);
        d.params[r::MODE].value = d.params[r::MODE].normalize(r::CONVOLUTION as f32);
        assert_eq!(d.builtin_latency(48000.0), PARTITION as u32);
        assert_eq!(d.latency_param(), Some(r::MODE), "the mode isn't automated: its latency is planned");
        assert_eq!(d.samples.len(), 1, "a slot for the response");
    }
}
