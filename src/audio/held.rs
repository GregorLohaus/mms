//! A moment of a sound, held: its spectrum taken once and laid down again and again, so it goes on
//! for as long as it is wanted, as loud and in tune as it was.
//!
//! A [`Taker`] takes the moment apart, from frames read where they are asked for rather than as a
//! running analysis has them, so the same place in a song gives the same spectrum whenever the device
//! was started. It works a step at a time ([`Taker::step`]), so no one block has all of it to do. What
//! it finds goes into a [`Held`], which then gives the sound sample by sample ([`Held::next`]), moved
//! in pitch, drifting and spread as it is asked to ([`How`]).
//!
//! The spectrum is told apart into partials, each a peak and the bins about it (as `shift` does). One
//! goes on turning as fast as it turned when it was taken, all its bins alike and both sides alike
//! (Laroche and Dolson's phase locking), so it stays one steady tone. Held just so a sound is a buzz or
//! an organ, so each drifts a little in pitch and level by itself, slowly. What is noise in the sound
//! isn't partials: held as tones it rings like metal. How much of each peak is noise shows in how far
//! the bins about it disagree on how fast it turns, and that much of it is laid down with its phases
//! drawn anew each time, which is noise of the same colour and as loud.

use std::f32::consts::{PI, TAU};

use rustfft::num_complex::Complex;

use super::dsp::scrambled;
use super::stft::{OVERLAP, Spectra, Synthesis, Transform, apart, find_peaks, princarg, spectra, turned};

/// The most frames a moment is the average of.
const MOST_FRAMES: usize = 8;
/// How many frames are laid down before the first sample heard, so it is as loud as those after it.
const BEFORE: usize = OVERLAP - 1;
/// How much louder what is laid down with its phases drawn anew has to be than what goes on from the
/// frame before: its frames don't add up, and are no longer shaped by the window they were seen
/// through.
const LOOSE: f32 = 2.0 * std::f32::consts::SQRT_2;
/// How far a partial drifts at the most, in cents and in dB, and how long it takes from one turn to
/// the next, in seconds.
const DRIFT_CENTS: f32 = 14.0;
const DRIFT_DB: f32 = 5.0;
const DRIFT_TIME: f64 = 0.9;
/// How many phases there are to draw from.
const PHASES: usize = 1024;

/// How a moment is held.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(super) struct How {
    /// How far it is moved, in semitones.
    pub(super) pitch: f64,
    /// How far each partial drifts and how far each is put to a side of its own, from 0 to 1.
    pub(super) drift: f64,
    pub(super) spread: f64,
}

/// A partial held: the bins from the last one's end to its own.
#[derive(Clone, Copy)]
struct Partial {
    from: usize,
    to: usize,
    /// How far it turns in a hop, and has turned since it was taken.
    turned: f32,
    turn: f32,
    /// Its own random number.
    seed: u32,
}

/// A slow random wave through `seed`'s values, from -1 to 1, at `at` (a value each whole number).
fn wander(seed: u32, at: f64) -> f32 {
    let from = at.floor();
    let value = |k: f64| scrambled(((seed as u64) << 32) ^ k as i64 as u64) as f32 / u32::MAX as f32 * 2.0 - 1.0;
    let (t, a, b) = ((at - from) as f32, value(from), value(from + 1.0));
    a + (b - a) * t * t * (3.0 - 2.0 * t)
}

pub(super) struct Held {
    size: usize,
    /// How many hops the drift takes from one turn to the next.
    slow: f64,
    partials: Vec<Partial>,
    /// What of the spectra is tones and what is noise.
    tones: Spectra,
    noise: Spectra,
    laid: Spectra,
    phases: Vec<Complex<f32>>,
    out: Synthesis,
    /// Frames laid down, and samples until the next is.
    frames: u64,
    until: usize,
    random: u32,
}

impl Held {
    /// One of frames `size` samples long at `rate`.
    pub(super) fn new(size: usize, rate: f64) -> Self {
        Self {
            size,
            slow: DRIFT_TIME * rate * OVERLAP as f64 / size as f64,
            partials: Vec::with_capacity(size / 2 + 1),
            tones: spectra(size),
            noise: spectra(size),
            laid: spectra(size),
            phases: (0..PHASES).map(|k| Complex::from_polar(LOOSE, TAU * k as f32 / PHASES as f32)).collect(),
            out: Synthesis::new(size),
            frames: 0,
            until: 0,
            random: 1,
        }
    }

    fn hop(&self) -> usize {
        self.size / OVERLAP
    }

    /// The next sample of it.
    pub(super) fn next(&mut self, how: &How) -> [f64; 2] {
        if self.until == 0 {
            self.lay(how);
            self.until = self.hop();
        }
        self.until -= 1;
        self.out.next()
    }

    /// Lays down the next frame.
    fn lay(&mut self, how: &How) {
        self.laid.iter_mut().for_each(|side| side.fill(Complex::default()));
        let bins = self.size as i64 / 2 + 1;
        let ratio = 2f32.powf(how.pitch as f32 / 12.0);
        let (drift, spread) = (how.drift as f32, how.spread as f32);
        let slow = self.frames as f64 / self.slow;
        for p in &mut self.partials {
            // Each has its own time to turn, so they don't all turn at once.
            let along = |k: u32| wander(p.seed.wrapping_add(k), slow + (p.seed >> k & 255) as f64 / 256.0);
            let bent = ratio * if drift > 0.0 { 2f32.powf(along(0) * drift * DRIFT_CENTS / 1200.0) } else { 1.0 };
            let level = if drift > 0.0 { 10f32.powf(along(1) * drift * DRIFT_DB / 20.0) } else { 1.0 };
            // How many bins further up it goes, whole ones; what is left it turns within the frame, and
            // is then seen through the window a little less loud than it is.
            let up = (bent - 1.0) * p.turned * OVERLAP as f32 / TAU;
            let by = up.round() as i64;
            let off = (up - by as f32).powi(2);
            let gain = level / (1.0 - 0.39494 * off + 0.0681 * off * off);
            // Turned about the middle of the frame, where its phase is meant.
            let turn = p.turn + if by % 2 == 0 { 0.0 } else { PI };
            let (left, right, turned_off) = if spread > 0.0 {
                let (l, r) = super::voices::pan_gains((along(2) * spread) as f64);
                (l as f32, r as f32, along(3) * spread * PI * 0.5)
            } else {
                (1.0, 1.0, 0.0)
            };
            let sides = [Complex::from_polar(gain * left, turn - turned_off), Complex::from_polar(gain * right, turn + turned_off)];
            for ((side, tones), by_side) in self.laid.iter_mut().zip(&self.tones).zip(sides) {
                for (s, tone) in (p.from..p.to).zip(&tones[p.from..p.to]) {
                    let m = s as i64 + by;
                    let v = tone * by_side;
                    // Under nothing it is as far over it, the other way around.
                    if m < 0 {
                        side[-m as usize] += v.conj();
                    } else if m < bins {
                        side[m as usize] += v;
                    }
                }
            }
            p.turn = princarg(p.turn + p.turned * bent);
        }
        // The noise, read from where it comes from, as loud altogether as it was there.
        let (back, thinner) = (1.0 / ratio, 1.0 / ratio.sqrt());
        for m in 1..bins as usize - 1 {
            let from = (m as f32 * back + 0.5) as usize;
            if from >= bins as usize {
                break;
            }
            self.random ^= self.random << 13;
            self.random ^= self.random >> 17;
            self.random ^= self.random << 5;
            let both = self.random as usize % PHASES;
            // Spread, each side draws its own, as far from the other's as it is spread.
            let other = (both + (((self.random >> 16) as f32 / 65536.0 - 0.5) * spread * PHASES as f32 + PHASES as f32) as usize) % PHASES;
            self.laid[0][m] += self.noise[0][from] * self.phases[both] * thinner;
            self.laid[1][m] += self.noise[1][from] * self.phases[other] * thinner;
        }
        for side in &mut self.laid {
            side[0].im = 0.0;
            side[bins as usize - 1].im = 0.0;
        }
        self.out.lay(&self.laid);
        self.frames += 1;
    }
}

/// A frame of the sound taken, and the one a hop before it.
struct Frame {
    now: Spectra,
    before: Spectra,
    /// The sample in its middle.
    at: i64,
}

/// Takes a moment of a sound apart.
pub(super) struct Taker {
    transform: Transform,
    size: usize,
    whole: Vec<Complex<f32>>,
    frames: Vec<Frame>,
    /// How many of them this moment has, and the step it is at.
    count: usize,
    step: usize,
    /// The sample the moment is heard from.
    first: i64,
    seed: u32,
    /// How strong each bin is, both sides together, on average.
    power: Vec<f32>,
    peaks: Vec<usize>,
}

impl Taker {
    pub(super) fn new(size: usize) -> Self {
        Self {
            transform: Transform::new(size),
            size,
            whole: vec![Complex::default(); size],
            frames: (0..MOST_FRAMES).map(|_| Frame { now: spectra(size), before: spectra(size), at: 0 }).collect(),
            count: 0,
            step: 0,
            first: 0,
            seed: 1,
            power: vec![0.0; size / 2 + 1],
            peaks: Vec::with_capacity(size / 2 + 1),
        }
    }

    /// How many samples past the middle of a moment `span` samples long it is taken from.
    pub(super) fn reach(size: usize, span: i64) -> i64 {
        size as i64 / 2 + span / 2
    }

    fn count(size: usize, span: i64) -> usize {
        // About a hop apart, as many as there may be.
        (span as usize * OVERLAP / size + 1).min(MOST_FRAMES)
    }

    /// How many steps such a moment takes.
    pub(super) fn steps(size: usize, span: i64) -> usize {
        2 * Self::count(size, span) + 1 + BEFORE
    }

    /// Starts on the moment about sample `at`, `span` samples of it: the average of the frames whose
    /// middles are in it. What is random in it is `seed`'s, and it is to be heard from sample `first` on.
    pub(super) fn begin(&mut self, at: i64, span: i64, first: i64, seed: u32) {
        (self.count, self.step, self.first, self.seed) = (Self::count(self.size, span), 0, first, seed);
        let last = (self.count as i64 - 1).max(1);
        for (k, frame) in self.frames[..self.count].iter_mut().enumerate() {
            frame.at = if self.count == 1 { at } else { at - span / 2 + span * k as i64 / last };
        }
    }

    /// Does the next step, `sample` giving both sides of the sound at any place in it, and says whether
    /// it was the last: `held` then has the moment.
    pub(super) fn step(&mut self, sample: impl Fn(i64) -> [f64; 2], held: &mut Held, how: &How) -> bool {
        let step = self.step;
        self.step += 1;
        if step < 2 * self.count {
            self.see(step / 2, step % 2 == 1, sample);
        } else if step == 2 * self.count {
            self.tell_apart(held);
        } else {
            held.lay(how);
            (0..held.hop()).for_each(|_| {
                held.out.next();
            });
        }
        self.step == 2 * self.count + 1 + BEFORE
    }

    /// Takes the spectra of frame `k`, or of the one a hop before it.
    fn see(&mut self, k: usize, before: bool, sample: impl Fn(i64) -> [f64; 2]) {
        let n = self.size;
        let frame = &mut self.frames[k];
        let from = frame.at - n as i64 / 2 - if before { (n / OVERLAP) as i64 } else { 0 };
        for (i, (c, w)) in self.whole.iter_mut().zip(&self.transform.window).enumerate() {
            let [l, r] = sample(from + i as i64);
            *c = Complex::new(l as f32, r as f32) * *w;
        }
        self.transform.forward(&mut self.whole);
        apart(&self.whole, if before { &mut frame.before } else { &mut frame.now });
    }

    /// Tells the partials of the frames apart, and how much of each is noise.
    fn tell_apart(&mut self, held: &mut Held) {
        let (size, hop) = (self.size, self.size / OVERLAP);
        let frames = &self.frames[..self.count];
        let share = 1.0 / self.count as f32;
        for (m, p) in self.power.iter_mut().enumerate() {
            *p = share * frames.iter().map(|f| f.now[0][m].norm_sqr() + f.now[1][m].norm_sqr()).sum::<f32>();
        }
        find_peaks(&self.power, 1, &mut self.peaks);
        held.partials.clear();
        held.out.clear();
        (held.frames, held.until, held.random) = (0, 0, self.seed | 1);
        held.tones.iter_mut().chain(&mut held.noise).for_each(|s| s.fill(Complex::default()));
        let start = (self.first - (BEFORE * hop) as i64 + size as i64 / 2) as f64;
        let mut from = 0;
        for (k, &at) in self.peaks.iter().enumerate() {
            // Its bins go as far as the quietest between it and the next.
            let to = self.peaks.get(k + 1).map_or(self.power.len(), |&next| (at..next).min_by(|a, b| self.power[*a].total_cmp(&self.power[*b])).unwrap_or(next));
            let turn_of = |m: usize| -> (f32, f32) {
                let across: Complex<f32> = frames.iter().flat_map(|f| (0..2).map(move |side| f.now[side][m] * f.before[side][m].conj())).sum();
                (turned(m, Complex::new(1.0, 0.0), across, size, hop), across.norm())
            };
            let (turned, _) = turn_of(at);
            let noise = noisy(at, turned, turn_of);
            // From the frame it is strongest in, as strong as it is on average.
            let strong = |f: &Frame| (from..to).map(|m| f.now[0][m].norm_sqr() + f.now[1][m].norm_sqr()).sum::<f32>();
            let Some((frame, most)) = frames.iter().map(|f| (f, strong(f))).max_by(|a, b| a.1.total_cmp(&b.1)) else { continue };
            let level = (self.power[from..to].iter().sum::<f32>() / most.max(1e-30)).sqrt();
            let (tone, loose) = (level * (1.0 - noise).sqrt(), level * noise.sqrt());
            for side in 0..2 {
                for m in from..to {
                    held.tones[side][m] = frame.now[side][m] * tone;
                    held.noise[side][m] = frame.now[side][m] * loose;
                }
            }
            let turn = ((start - frame.at as f64) / hop as f64 * turned as f64).rem_euclid(std::f64::consts::TAU) as f32;
            held.partials.push(Partial { from, to, turned, turn, seed: scrambled(((self.seed as u64) << 32) | at as u64) });
            from = to;
        }
    }
}

/// How much of the peak in bin `at`, which turns by `turned` a hop, is noise, from 0 to 1: how far
/// those either side of it are from turning as fast (`turn_of` a bin, and how strong it is).
fn noisy(at: usize, turned: f32, turn_of: impl Fn(usize) -> (f32, f32)) -> f32 {
    let (mut off, mut all) = (0.0, 0.0);
    for m in [at - 1, at + 1] {
        let (turn, strong) = turn_of(m);
        // In bins.
        off += strong * ((turn - turned) * OVERLAP as f32 / TAU).powi(2);
        all += strong;
    }
    if all <= 0.0 { 0.0 } else { ((off / all).sqrt() / 0.3).min(1.0) }
}
