//! The Transient Shaper: a hit's attack and its tail brought up or down, each by its own gain, in
//! each part of the spectrum on its own.
//!
//! After Thoshkahna, Nsabimana and Ramakrishnan, "A transient detection algorithm for audio using
//! iterative analysis of STFT" (ISMIR 2011): a transient is a vertical edge in the spectrogram, a
//! rise of the magnitude from one frame to the next, counted together with the neighbouring
//! frequencies so that one bin's flicker doesn't count; what rose is the transient's part of the
//! spectrum, and it is put back into sound with the phase the input had.
//!
//! The sound is cut into overlapping frames (`WINDOW` long, a quarter of that apart), each a
//! spectrum. It listens to each frame through a Blackman-Harris window, as the paper does, and to the
//! input made complex (a quadrature pair of allpass chains beside it), so that a low tone's level in
//! a frame shorter than its cycle doesn't rise and fall with its phase. Each bin's level is summed
//! over its neighbours, a third of an octave around it (the paper's ±3 bins, 75 Hz, at the least),
//! and held at its highest over `HOLD`, so a noise's flicker from frame to frame holds still. A bin's
//! attack is how far that stands above a follower rising slowly behind it, its tail how far it has
//! fallen below one falling slowly behind it; each, past a threshold (a steady sound's flicker) and
//! up to `FULL`, takes that much of the Attack or the Sustain, in dB. A bin far under the frame's
//! loudest is only that one's spill and shapes nothing. The gains multiply the frame's spectrum (both
//! sides by the same, so the picture doesn't move) and the frames are added back together. A hi-hat
//! over a bass is shaped where it is and the bass under it isn't moved; a steady tone, or Attack and
//! Sustain at 0, comes out as it went in.
//!
//! Each hit's tail is measured from that hit: an attack brings the follower behind the fall down to
//! it, so a soft hit after a loud one isn't taken for the loud one's tail. And only a tail is taken
//! for one: voices beating against each other, or a noise, fall and come back with nothing struck. So
//! what falls counts where an attack came before it, and hasn't been held since (a drum, a plucked
//! string), or where everything around it falls along (a pad let go).
//!
//! A frame is far longer than a hit's start, and a gain for the whole frame would lift what sounds
//! before the hit too. So where a hit starts is found within the frame, in what rose turned back
//! into sound, and up to there the frames that have it are given what rose at the gain it had before
//! the hit, from there on at the gain the hit gets once it is seen whole.
//!
//! That takes a frame: the device is `latency` samples late, which it says so the mix lines up.

use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

use super::dsp::{Block, Context, Effect, Glides, SLICE, db_to_gain, peak};
use crate::model::transient as t;

/// How long a frame is, in seconds: about this, a power of two of samples.
const WINDOW: f64 = 0.02;
/// Frames start this many times a frame.
const OVERLAP: usize = 4;
/// A bin's neighbours reach a sixth of an octave either side, and `REACH` Hz at least.
const SIXTH: f64 = 1.122_462_048_309_373;
const REACH: f64 = 75.0;
/// The slow followers: the one behind a rise catches up over `RISE` and comes down over
/// `RISE_FALL`; the one behind a fall comes down over `FALL`.
const RISE: f64 = 0.012;
const RISE_FALL: f64 = 0.01;
const FALL: f64 = 0.5;
/// A bin's rise (or fall) of this many dB counts for nothing, a steady sound's flicker; by `FULL` it
/// takes the whole Attack (or Sustain).
const RISEN: f64 = 3.0;
const FALLEN: f64 = 1.5;
const FULL: f64 = 9.0;
/// What falls counts for a hit's tail where it took more than half of an Attack before, all of it
/// where it took the whole, for as long as it falls; that wears off over `WEAR` while it holds. Or
/// where, of what is within `AROUND` times its frequency, more than `ALONG` falls with it.
const WEAR: f64 = 0.35;
const AROUND: f64 = 3.0;
const ALONG: f64 = 0.8;
/// Frequencies count for that as they are spaced in hearing: evenly up to about this (Hz), by octaves
/// above.
const EVEN: f64 = 229.0;
/// How long a level holds its highest.
const HOLD: f64 = 0.025;
/// Under this (against a full-scale sine) is silence.
const FLOOR: f64 = 1e-7;
/// A bin this many dB under the frame's loudest is only that one's spill.
const QUIET: f64 = 80.0;
/// Where the two chains' first-order allpasses turn (Hz): what comes out of the first is 90° ahead
/// of what comes out of the second, within 2° from 18 Hz to 1.2 kHz. Above, a tone's bins are far
/// enough from its mirror image below zero that its level holds still anyway.
const IN_PHASE: [f64; 3] = [38.91, 308.23, 3347.56];
const QUADRATURE: [f64; 3] = [9.41, 112.07, 856.98];

/// A hit is looked for in a frame where some bin's share of the Attack has risen by this much, in it
/// or the one before (where the hit was at the very end, too little of it to find its start). It
/// starts where what rose first comes `STANDS` dB over the loudest of the frame's first part, if it
/// gets `CLEAR` dB over that at all (what swells up has no start, and is shaped by whole frames); its
/// gain comes in over the `STEP` seconds before.
const STRUCK: f64 = 0.2;
const STANDS: f64 = 3.0;
const CLEAR: f64 = 12.0;
const STEP: f64 = 0.001;

/// How many samples late the shaper is at `sample_rate`.
pub fn latency(sample_rate: f32) -> usize {
    frame_len(sample_rate) - 1
}

fn frame_len(sample_rate: f32) -> usize {
    ((sample_rate as f64 * WINDOW).ceil() as usize).next_power_of_two().max(64)
}

/// A chain of first-order allpasses, one side's.
#[derive(Clone, Copy, Default)]
struct Allpass {
    coef: [f64; 3],
    x: [f64; 3],
    y: [f64; 3],
}

impl Allpass {
    fn new(turns: [f64; 3], sample_rate: f64) -> Self {
        let coef = turns.map(|hz| {
            let t = (std::f64::consts::PI * hz / sample_rate).tan();
            (t - 1.0) / (t + 1.0)
        });
        Self { coef, ..Default::default() }
    }

    fn run(&mut self, mut v: f64) -> f64 {
        for s in 0..3 {
            let y = self.coef[s] * (v - self.y[s]) + self.x[s];
            self.x[s] = v;
            self.y[s] = if y.abs() < 1e-30 { 0.0 } else { y };
            v = self.y[s];
        }
        v
    }
}

/// A bin, and how it is followed.
#[derive(Clone, Copy, Default)]
struct Bin {
    /// Its neighbourhood's level, as held.
    level: f64,
    /// The follower behind a rise and the one behind a fall.
    rise: f64,
    fall: f64,
    /// How much of the Attack it takes, 0 to 1.
    attack: f64,
    /// How far it has fallen, 0 to 1, and how far that is the tail of a hit in it; and how much of the
    /// Sustain it takes.
    fallen: f64,
    struck: f64,
    tail: f64,
    /// Its gain.
    gain: f64,
    /// Its share of the Attack and its gain a frame ago and two ago, and before the last hit.
    past: [(f64, f64); 2],
    before: (f64, f64),
    /// How much of it is the last hit's.
    hit: f64,
}

impl Bin {
    /// Its share of the Attack and its gain before it began to rise in the last two frames.
    fn calm(&self) -> (f64, f64) {
        let [last, older] = self.past;
        if older.0 < last.0 { older } else { last }
    }

    /// How far its share of the Attack has risen from before the last hit, of how far it could.
    fn risen(&self) -> f64 {
        let calm = self.before.0;
        ((self.attack - calm) / (1.0 - calm).max(1e-9)).max(0.0)
    }
}

/// The last hit.
#[derive(Clone, Copy)]
struct Hit {
    /// Where it starts, in samples from the newest frame's first; not above 0 once it is past.
    at: isize,
    /// How many frames ago it was found.
    ago: usize,
}

impl Hit {
    /// How far sample `j` of the frame is into the hit: 0 before it, 1 from its start on.
    fn begun(&self, j: usize, step: usize) -> f64 {
        (1.0 - (self.at - j as isize) as f64 / step as f64).clamp(0.0, 1.0)
    }
}

pub struct TransientShaper {
    n: usize,
    hop: usize,
    fft: Arc<dyn Fft<f64>>,
    ifft: Arc<dyn Fft<f64>>,
    scratch: Vec<Complex<f64>>,
    /// The frame (left real, right imaginary) through `window`: what is shaped; and the two frames
    /// before it, the last first.
    spectrum: Vec<Complex<f64>>,
    past: [Vec<Complex<f64>>; 2],
    /// A frame as it is turned back into sound.
    work: Vec<Complex<f64>>,
    /// Each side's frame made complex, through `look`: what is listened to.
    heard: [Vec<Complex<f64>>; 2],
    /// The square root of a Hann window, for taking a frame and for putting it back; a
    /// Blackman-Harris one for listening.
    window: Vec<f64>,
    look: Vec<f64>,
    /// What the frames add up to where they overlap, times the transform's length.
    norm: f64,
    /// Each side's allpass chains: in phase and a quarter turn behind.
    chains: [[Allpass; 2]; 2],
    /// The last `n` samples in, each side, as they are and made complex; and what the shaped frames
    /// add up to, ahead of what comes out. All rings at `at`.
    input: [Vec<f64>; 2],
    complex: [Vec<Complex<f64>>; 2],
    output: [Vec<f64>; 2],
    at: usize,
    /// Samples since the last frame.
    count: usize,
    /// How many of the next samples out a shaped frame reaches; past it, what comes out is the input
    /// as it was, exactly.
    shaped: usize,
    bins: Vec<Bin>,
    /// How many bins either side each bin's neighbours reach.
    reach: Vec<usize>,
    /// The bins' levels summed up to each; then what falls, and all there is.
    sums: Vec<f64>,
    falling: Vec<(f64, f64)>,
    /// From and up to which bin it is asked whether what is around each falls with it, and how much
    /// each counts.
    around: Vec<(usize, usize)>,
    counts: Vec<f64>,
    /// Each bin's neighbourhood's level over the last `hold` frames, a ring for each.
    held: Vec<f64>,
    hold: usize,
    frame: usize,
    hit: Hit,
    /// What rose, its energy a quarter of `step` at a time.
    energy: Vec<f64>,
    /// How many samples a hit's gain comes in over.
    step: usize,
    /// How far the followers move each frame: (rise up, rise down, fall down), and how a hit wears off.
    rates: (f64, f64, f64),
    wear: f64,
    floor: f64,
    quiet: f64,
    /// The last frame's gain over its whole spectrum.
    overall: f64,
    glides: Glides,
    last: Option<super::Probe>,
}

impl TransientShaper {
    pub fn new(sample_rate: f64) -> Self {
        let n = frame_len(sample_rate as f32);
        let hop = n / OVERLAP;
        let mut planner = FftPlanner::new();
        let (fft, ifft) = (planner.plan_fft_forward(n), planner.plan_fft_inverse(n));
        let scratch = vec![Complex::new(0.0, 0.0); fft.get_inplace_scratch_len().max(ifft.get_inplace_scratch_len())];
        let turn = |j: usize| std::f64::consts::TAU * j as f64 / n as f64;
        let window: Vec<f64> = (0..n).map(|j| (0.5 - 0.5 * turn(j).cos()).sqrt()).collect();
        let look: Vec<f64> = (0..n).map(|j| 0.35875 - 0.48829 * turn(j).cos() + 0.14128 * (2.0 * turn(j)).cos() - 0.01168 * (3.0 * turn(j)).cos()).collect();
        let norm = (0..OVERLAP).map(|m| window[m * hop].powi(2)).sum::<f64>() * n as f64;
        // A full-scale sine made complex comes to the window's sum in its bin.
        let floor = FLOOR * look.iter().sum::<f64>();
        // A third of an octave around each bin, and the paper's three bins either side (75 Hz at its
        // 25 Hz bins) at least.
        let bin_hz = sample_rate / n as f64;
        let reach = (0..=n / 2).map(|k| ((k as f64 * (SIXTH - 1.0)).round() as usize).max((REACH / bin_hz).round().max(1.0) as usize)).collect();
        let hz = |k: usize| k as f64 * bin_hz + EVEN;
        let bin = |hz: f64| ((hz - EVEN) / bin_hz).round().clamp(0.0, (n / 2) as f64) as usize;
        let around = (0..=n / 2).map(|k| (bin(hz(k) / AROUND), bin(hz(k) * AROUND) + 1)).collect();
        let counts = (0..=n / 2).map(|k| 1.0 / hz(k)).collect();
        let step = ((STEP * sample_rate).round() as usize).max(4);
        let coef = |seconds: f64| (-(hop as f64 / sample_rate) / seconds).exp();
        let hold = (HOLD * sample_rate / hop as f64).round().max(1.0) as usize;
        let chain = [Allpass::new(IN_PHASE, sample_rate), Allpass::new(QUADRATURE, sample_rate)];
        let zero = Complex::new(0.0, 0.0);
        Self {
            n,
            hop,
            fft,
            ifft,
            scratch,
            spectrum: vec![zero; n],
            past: [vec![zero; n], vec![zero; n]],
            work: vec![zero; n],
            heard: [vec![zero; n], vec![zero; n]],
            window,
            look,
            norm,
            chains: [chain, chain],
            input: [vec![0.0; n], vec![0.0; n]],
            complex: [vec![zero; n], vec![zero; n]],
            output: [vec![0.0; n], vec![0.0; n]],
            at: 0,
            count: 0,
            shaped: 0,
            bins: vec![Bin { gain: 1.0, past: [(0.0, 1.0); 2], ..Default::default() }; n / 2 + 1],
            reach,
            sums: vec![0.0; n / 2 + 2],
            falling: vec![(0.0, 0.0); n / 2 + 2],
            around,
            counts,
            held: vec![0.0; hold * (n / 2 + 1)],
            hold,
            frame: 0,
            hit: Hit { at: 0, ago: 3 },
            energy: vec![0.0; n / (step / 4)],
            step,
            rates: (coef(RISE), coef(RISE_FALL), coef(FALL)),
            wear: coef(WEAR),
            floor,
            quiet: 10f64.powf(-QUIET / 20.0),
            overall: 1.0,
            glides: Glides::new(),
            last: None,
        }
    }

    /// Hears the frame of the last `n` samples (the oldest at `start` in the rings): each bin's level,
    /// its neighbours' with it, as held.
    fn listen(&mut self, start: usize) {
        let n = self.n;
        for (side, heard) in self.heard.iter_mut().enumerate() {
            for (j, h) in heard.iter_mut().enumerate() {
                *h = self.complex[side][(start + j) % n] * self.look[j];
            }
            self.fft.process_with_scratch(heard, &mut self.scratch);
        }
        let bins = n / 2 + 1;
        // Each bin's level summed over its neighbours (eq. 5 of the paper sums the rises so), so a
        // bin counts by how much of what is around it rose or fell: one bin's flicker counts for
        // little, and a steady tone's bins aren't moved by a hit's spill beside them.
        let mut sum = 0.0;
        self.sums[0] = 0.0;
        for k in 0..bins {
            sum += self.heard[0][k].norm().max(self.heard[1][k].norm());
            self.sums[k + 1] = sum;
        }
        let slot = self.frame % self.hold;
        self.frame += 1;
        for k in 0..bins {
            let (from, to) = (k.saturating_sub(self.reach[k]), (k + self.reach[k] + 1).min(bins));
            let ring = &mut self.held[k * self.hold..(k + 1) * self.hold];
            ring[slot] = self.sums[to] - self.sums[from];
            // The highest over the last `HOLD`: a noise's level, which flickers frame by frame, held
            // steady, and up at once when a hit comes.
            self.bins[k].level = ring.iter().fold(0f64, |m, v| m.max(*v)) / (to - from) as f64;
        }
    }

    /// How much of the Attack and of the Sustain each bin takes, by how its level moves.
    fn follow(&mut self) {
        let loudest = self.bins.iter().fold(0f64, |m, bin| m.max(bin.level));
        let floor = (loudest * self.quiet).max(self.floor);
        let share = |by: f64, from: f64| ((by - from) / (FULL - from)).clamp(0.0, 1.0);
        let db = |x: f64| 20.0 * x.max(floor * 1e-3).log10();
        let (up, rise_down, down) = self.rates;
        for (k, bin) in self.bins.iter_mut().enumerate() {
            let level = bin.level;
            let heard = level > floor;
            bin.past = [(bin.attack, bin.gain), bin.past[0]];
            bin.attack = if heard { share(db(level) - db(bin.rise), RISEN) } else { 0.0 };
            // A tail is measured from its own hit: an attack takes the follower behind the fall down
            // to it, or a soft hit after a loud one would be taken for the loud one's tail.
            if bin.attack > 0.0 && bin.fall > level {
                bin.fall = level * (bin.fall / level).powf(1.0 - bin.attack);
            }
            let fallen = if heard { share(db(bin.fall) - db(level), FALLEN) } else { 0.0 };
            let wear = if fallen > 0.0 { 1.0 } else { self.wear };
            bin.struck = (bin.struck * wear).max(2.0 * bin.attack - 1.0);
            bin.fallen = fallen;
            bin.rise = if level > bin.rise { level + up * (bin.rise - level) } else { level + rise_down * (bin.rise - level) };
            bin.fall = if level > bin.fall { level } else { level + down * (bin.fall - level) };
            for f in [&mut bin.rise, &mut bin.fall] {
                if *f < self.floor * 1e-3 {
                    *f = 0.0;
                }
            }
            let (falling, all) = self.falling[k];
            let counts = if heard { self.counts[k] } else { 0.0 };
            self.falling[k + 1] = (falling + counts * fallen, all + counts);
        }
        for (bin, (from, to)) in self.bins.iter_mut().zip(&self.around) {
            let ((a, b), (c, d)) = (self.falling[*from], self.falling[*to]);
            let along = if d > b { ((c - a) / (d - b) - ALONG) / (1.0 - ALONG) } else { 0.0 };
            bin.tail = bin.fallen * bin.struck.max(along);
        }
    }

    /// Where in the newest frame the hit starts, found in what rose in it turned back into sound.
    fn find_hit(&mut self) -> Option<usize> {
        if !self.bins.iter().any(|bin| bin.attack - bin.calm().0 > STRUCK) {
            return None;
        }
        self.turn_back(0, |bin| (bin.attack - bin.calm().0).max(0.0));
        let piece = self.step / 4;
        let mut most = 0f64;
        for (i, energy) in self.energy.iter_mut().enumerate() {
            // The window evened out, as far as what is at its very ends can be told.
            *energy = (i * piece..(i + 1) * piece).map(|j| self.work[j].norm_sqr() / self.window[j].powi(2).max(0.02)).sum();
            most = most.max(*energy);
        }
        // The frame before didn't have the hit, or hardly, so it is past the first part.
        let first = self.energy.len() * 2 / 5;
        let before = self.energy[..first].windows(4).map(|e| e.iter().sum::<f64>() / 4.0).fold(0.0, f64::max);
        let over = |db: f64| before * 10f64.powf(db / 10.0);
        if most <= over(CLEAR) {
            return None;
        }
        // Out of silence, what is turned back into sound rings a little before the hit.
        let stands = over(STANDS).max(most * 0.003);
        let loud = (first..self.energy.len() - 3).find(|i| self.energy[*i..*i + 4].iter().sum::<f64>() / 4.0 > stands)?;
        (loud..loud + 4).find(|i| self.energy[*i] > stands).map(|i| i * piece)
    }

    /// The frame of `back` frames ago turned back into sound in `work`, each bin times its `gain`.
    fn turn_back(&mut self, back: usize, gain: impl Fn(&Bin) -> f64) {
        let n = self.n;
        let frame = if back == 0 { &self.spectrum } else { &self.past[back - 1] };
        for (k, bin) in self.bins.iter().enumerate() {
            let (g, mirror) = (gain(bin), (n - k) % n);
            self.work[k] = frame[k] * g;
            self.work[mirror] = frame[mirror] * g;
        }
        self.ifft.process_with_scratch(&mut self.work, &mut self.scratch);
    }

    /// Adds the frame of `back` frames ago to what comes out, each bin times its `gain`, as much of it
    /// as `fade` gives for each sample of the newest frame (the oldest at `start` in the rings).
    fn put(&mut self, start: usize, back: usize, gain: impl Fn(&Bin) -> f64, fade: impl Fn(usize) -> f64) {
        self.turn_back(back, gain);
        let (n, gone) = (self.n, back * self.hop);
        for j in 0..n - gone {
            let y = self.work[j + gone] * (fade(j) * self.window[j + gone] / self.norm);
            let i = (start + j) % n;
            self.output[0][i] += y.re;
            self.output[1][i] += y.im;
        }
    }

    /// Follows the frame of the last `n` samples (the oldest at `start` in the rings), shapes it by
    /// `attack` and `sustain` in dB at `mix`, and adds it to what comes out.
    fn frame(&mut self, start: usize, attack: f64, sustain: f64, mix: f64) {
        let n = self.n;
        self.listen(start);
        self.follow();
        let gain = |rise: f64, tail: f64| 1.0 + mix * (db_to_gain((attack * rise + sustain * tail).clamp(-24.0, 24.0)) - 1.0);
        for bin in &mut self.bins {
            bin.gain = gain(bin.attack, bin.tail);
        }
        self.hit.at -= self.hop as isize;
        self.hit.ago += 1;
        let [last, older] = &mut self.past;
        std::mem::swap(last, older);
        std::mem::swap(&mut self.spectrum, last);
        if (attack == 0.0 && sustain == 0.0) || mix == 0.0 {
            // Nothing to shape: the frame goes back as it came.
            for (output, input) in self.output.iter_mut().zip(&self.input) {
                for j in 0..n {
                    let i = (start + j) % n;
                    output[i] += input[i] * self.window[j] * self.window[j] * n as f64 / self.norm;
                }
            }
            self.spectrum.fill(Complex::new(0.0, 0.0));
            self.overall = 1.0;
            return;
        }
        // Both sides in one transform: the left real, the right imaginary.
        for j in 0..n {
            let i = (start + j) % n;
            self.spectrum[j] = Complex::new(self.input[0][i], self.input[1][i]) * self.window[j];
        }
        self.fft.process_with_scratch(&mut self.spectrum, &mut self.scratch);
        let (mut before, mut after) = (0.0, 0.0);
        for (k, bin) in self.bins.iter().enumerate() {
            let energy = self.spectrum[k].norm_sqr() + self.spectrum[(n - k) % n].norm_sqr();
            before += energy;
            after += bin.gain * bin.gain * energy;
        }
        self.overall = if before > 0.0 { (after / before).sqrt() } else { 1.0 };
        let step = self.step;
        // A hit goes on rising in the frames after the one it was found in: that isn't another.
        if self.hit.ago > 2
            && let Some(at) = self.find_hit()
        {
            let hit = Hit { at: at as isize, ago: 0 };
            self.hit = hit;
            let mut late = false;
            for bin in &mut self.bins {
                bin.before = bin.calm();
                bin.hit = bin.risen();
                late |= bin.before != bin.past[0] && bin.hit > 0.0;
            }
            if late {
                // The frame before had begun to give the hit its gain.
                self.put(start, 1, |bin| bin.hit * (bin.before.1 - bin.past[0].1), |j| 1.0 - hit.begun(j, step));
            }
        }
        let hit = self.hit;
        if hit.at > 0 {
            for bin in &mut self.bins {
                bin.hit = bin.hit.max(bin.risen());
            }
            if hit.ago == 1 {
                // The hit is seen whole now. The two frames before had only its start, in their end,
                // and there they get the gain it takes.
                let whole = |bin: &Bin| gain(bin.attack.max(bin.past[0].0), bin.tail);
                for back in [1, 2] {
                    self.put(start, back, |bin| bin.hit * (whole(bin) - bin.past[back - 1].1), |j| hit.begun(j, step));
                }
            }
            // What is the hit's has the gain from before it up to its start.
            self.put(start, 0, |bin| bin.hit * (bin.before.1 - bin.gain), |j| 1.0 - hit.begun(j, step));
        }
        self.put(start, 0, |bin| bin.gain, |_| 1.0);
        self.shaped = n;
    }
}

impl Effect for TransientShaper {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let glide = self.glides.begin(params, ctx.len);
        let n = self.n;
        let (mut input, mut least) = (0f32, f64::MAX);
        for i in 0..ctx.len {
            let at = self.at;
            for (side, x) in [buf.l[i], buf.r[i]].into_iter().enumerate() {
                let x = x as f64;
                self.input[side][at] = x;
                let [real, imaginary] = &mut self.chains[side];
                self.complex[side][at] = Complex::new(real.run(x), imaginary.run(x));
            }
            let next = (at + 1) % n;
            self.count += 1;
            if self.count == self.hop {
                self.count = 0;
                let mix = (glide.at(t::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
                self.frame(next, glide.at(t::ATTACK, i, 0.0), glide.at(t::SUSTAIN, i, 0.0), mix);
            }
            // What comes out is what went in a frame ago: as it was, unless a shaped frame reaches it.
            let dry = [self.input[0][next], self.input[1][next]];
            let out = if self.shaped > 0 {
                self.shaped -= 1;
                [self.output[0][next], self.output[1][next]]
            } else {
                dry
            };
            self.output[0][next] = 0.0;
            self.output[1][next] = 0.0;
            self.at = next;
            let level = db_to_gain(glide.at(t::OUTPUT, i, 0.0));
            input = input.max(dry[0].abs().max(dry[1].abs()) as f32);
            least = least.min(self.overall);
            buf.l[i] = (out[0] * level) as f32;
            buf.r[i] = (out[1] * level) as f32;
        }
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: least.min(1.0) as f32, ..Default::default() });
    }
}

/// A hit (a low sine dying away) and what a Transient Shaper set to `params` makes of it, each as its
/// level over `points` steps of `seconds`, for the editor to draw; what comes out is moved back by
/// the shaper's latency, to line up with what went in.
pub fn preview(params: &[f32], seconds: f32, points: usize) -> (Vec<f32>, Vec<f32>) {
    let rate = 48000.0;
    let late = latency(rate);
    let total = (seconds * rate) as usize;
    let mut shaper = TransientShaper::new(rate as f64);
    let hit: Vec<f32> = (0..total)
        .map(|i| {
            let t = i as f32 / rate;
            (std::f32::consts::TAU * 90.0 * t).sin() * (-t / 0.09).exp() * (t / 0.002).min(1.0)
        })
        .collect();
    let (mut before, mut after) = (vec![0f32; points], vec![0f32; points]);
    let mut n = 0;
    while n < total + late {
        let len = SLICE.min(total + late - n);
        let mut block = Block::default();
        for i in 0..len {
            let x = hit.get(n + i).copied().unwrap_or(0.0);
            (block.l[i], block.r[i]) = (x, x);
        }
        let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len, tempo: 120.0, playing: true, frame: n as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
        shaper.process(&ctx, params, &mut block);
        for i in 0..len {
            if let Some(at) = (n + i).checked_sub(late).filter(|at| *at < total) {
                let p = at * points / total;
                before[p] = before[p].max(hit[at].abs());
                after[p] = after[p].max(block.l[i].abs());
            }
        }
        n += len;
    }
    (before, after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustfft::FftPlanner;

    const RATE: f32 = 48000.0;

    fn at(seconds: f64) -> usize {
        (seconds * RATE as f64) as usize
    }

    fn params(attack: f32, sustain: f32) -> Vec<f32> {
        vec![attack, sustain, 0.0, 100.0]
    }

    /// `l` and `r` through a shaper set to `params`, what comes out moved back by its latency.
    fn run(params: &[f32], l: &[f32], r: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let mut shaper = TransientShaper::new(RATE as f64);
        let late = latency(RATE);
        let (mut ol, mut or) = (Vec::new(), Vec::new());
        let total = l.len() + late;
        let mut n = 0;
        while n < total {
            let len = SLICE.min(total - n);
            let mut b = Block::default();
            for i in 0..len {
                (b.l[i], b.r[i]) = (l.get(n + i).copied().unwrap_or(0.0), r.get(n + i).copied().unwrap_or(0.0));
            }
            let ctx = Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len, tempo: 120.0, playing: true, frame: n as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            shaper.process(&ctx, params, &mut b);
            ol.extend_from_slice(&b.l[..len]);
            or.extend_from_slice(&b.r[..len]);
            n += len;
        }
        (ol.split_off(late), or.split_off(late))
    }

    fn mono(params: &[f32], x: &[f32]) -> Vec<f32> {
        run(params, x, x).0
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| (v * v) as f64).sum::<f64>() / x.len().max(1) as f64).sqrt() as f32
    }

    fn db(x: f32) -> f32 {
        20.0 * x.max(1e-12).log10()
    }

    /// How much louder `y` is than `x` from `a` to `b` seconds, in dB.
    fn gain(x: &[f32], y: &[f32], a: f64, b: f64) -> f32 {
        db(rms(&y[at(a)..at(b)])) - db(rms(&x[at(a)..at(b)]))
    }

    fn sine(seconds: f64, hz: f64, amplitude: f64) -> Vec<f32> {
        (0..at(seconds)).map(|i| ((std::f64::consts::TAU * hz * i as f64 / RATE as f64).sin() * amplitude) as f32).collect()
    }

    fn noise(len: usize, seed: u32) -> Vec<f32> {
        let mut s = seed.max(1);
        (0..len)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                s as f32 / u32::MAX as f32 * 2.0 - 1.0
            })
            .collect()
    }

    /// What of `x` is between `low` and `high` Hz, cut by its spectrum.
    fn band(x: &[f32], low: f32, high: f32) -> Vec<f32> {
        let n = x.len().next_power_of_two() * 2;
        let mut s: Vec<Complex<f64>> = (0..n).map(|i| Complex::new(x.get(i).copied().unwrap_or(0.0) as f64, 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        for (k, c) in s.iter_mut().enumerate() {
            let hz = k.min(n - k) as f32 * RATE / n as f32;
            if hz < low || hz > high {
                *c = Complex::new(0.0, 0.0);
            }
        }
        FftPlanner::new().plan_fft_inverse(n).process(&mut s);
        s[..x.len()].iter().map(|c| (c.re / n as f64) as f32).collect()
    }

    /// The editor's hit, starting at 50 ms: 90 Hz dying over 90 ms.
    fn hit() -> Vec<f32> {
        (0..at(0.5))
            .map(|i| {
                let t = i as f32 / RATE - 0.05;
                if t < 0.0 { 0.0 } else { (std::f32::consts::TAU * 90.0 * t).sin() * (-t / 0.09).exp() * (t / 0.002).min(1.0) }
            })
            .collect()
    }

    /// Hi-hats: noise above 5 kHz dying over 20 ms, every 250 ms from 100 ms.
    fn hats(len: usize, amplitude: f32) -> Vec<f32> {
        let high = band(&noise(len, 7), 5000.0, 20000.0);
        let peak = high.iter().fold(0f32, |m, v| m.max(v.abs()));
        (0..len)
            .map(|i| {
                let t = i as f32 / RATE - 0.1;
                if t < 0.0 { 0.0 } else { high[i] / peak * amplitude * (-(t % 0.25) / 0.02).exp() }
            })
            .collect()
    }

    /// A snare: noise from 300 Hz to 9 kHz over 190 Hz, dying over 60 ms, from `start`.
    fn snare(len: usize, start: usize) -> Vec<f32> {
        let high = band(&noise(len, 99), 300.0, 9000.0);
        (0..len)
            .map(|i| {
                let t = i as f32 / RATE - start as f32 / RATE;
                if t < 0.0 { 0.0 } else { (high[i] * 1.4 + 0.4 * (std::f32::consts::TAU * 190.0 * t).sin()) * (-t / 0.06).exp() }
            })
            .collect()
    }

    /// The least and the most of `gain` over where a hit falls against the frames.
    fn wherever_it_falls(gain: impl Fn(usize) -> f32) -> (f32, f32) {
        (0..8).map(|k| gain(k * 32)).fold((f32::MAX, f32::MIN), |(least, most), g| (least.min(g), most.max(g)))
    }

    #[test]
    fn a_steady_tone_passes_as_it_came() {
        // It shapes a frame at a time; a tone's level in a frame shorter than its cycle rises and
        // falls with its phase, which listening to the input made complex leaves out.
        for hz in [20.0, 30.0, 40.0, 60.0, 100.0, 220.0, 1000.0, 3000.0, 10000.0] {
            for (attack, sustain) in [(24.0, 24.0), (-24.0, -24.0)] {
                let tone: Vec<f32> = sine(1.5, hz, 0.5).iter().enumerate().map(|(i, v)| v * (i as f32 / at(0.02) as f32).min(1.0)).collect();
                let out = mono(&params(attack, sustain), &tone);
                let step = at(1.0 / hz).max(at(0.01));
                let mut i = at(0.6);
                while i + step < at(1.4) {
                    let apart = gain(&tone[i..i + step], &out[i..i + step], 0.0, step as f64 / RATE as f64);
                    assert!(apart.abs() < 0.05, "{hz} Hz at {attack:+}/{sustain:+}: {apart:+.3} dB at {:.2} s", i as f32 / RATE);
                    i += step;
                }
            }
        }
    }

    #[test]
    fn the_attack_and_the_sustain_take_their_gain() {
        let x = hit();
        // The hit starts at 50 ms: its first 5 ms take the Attack, its tail from 100 ms after it on
        // the Sustain, each by as much as it is set to.
        for set in [12.0, -12.0, 24.0] {
            let up = mono(&params(set, 0.0), &x);
            let onset = gain(&x, &up, 0.05, 0.055);
            assert!((onset - set).abs() < 0.2 * set.abs(), "attack {set}: the onset {onset:+.2} dB");
            assert!(gain(&x, &up, 0.15, 0.35).abs() < 0.05, "attack {set}: the tail as it was");
            let tail = mono(&params(0.0, set), &x);
            let late = gain(&x, &tail, 0.2, 0.35);
            assert!((late - set).abs() < 0.05 * set.abs(), "sustain {set}: the tail {late:+.2} dB");
            assert!(gain(&x, &tail, 0.05, 0.06).abs() < 0.05, "sustain {set}: the onset as it was");
        }
        // Nothing comes before the hit.
        assert!(rms(&mono(&params(12.0, 0.0), &x)[..at(0.05)]) < 2e-3);
    }

    #[test]
    fn a_steady_noise_is_left_nearly_alone() {
        // Each bin's level is summed over its neighbours and held over 25 ms: one bin's level from
        // frame to frame flickers by several dB, which with Attack and Sustain at +12 took white
        // noise up 5 dB. Low in it, where the neighbours are few, that wasn't enough: its dips took
        // the Sustain, its level between 200 and 400 Hz moving by 1.5 dB (rms).
        let x: Vec<f32> = noise(at(3.0), 11).iter().map(|v| v * 0.2).collect();
        let y = mono(&params(12.0, 12.0), &x);
        let mut i = at(1.0);
        while i + at(0.02) < at(2.9) {
            let moved = gain(&x[i..], &y[i..], 0.0, 0.02);
            assert!(moved.abs() < 0.6, "{moved:+.2} dB at {:.2} s", i as f32 / RATE);
            i += at(0.02);
        }
        let moves = moves(&x, &mono(&params(0.0, 12.0), &x), 200.0, 400.0);
        assert!(moves < 0.6, "200 to 400 Hz moves by {moves:.2} dB");
    }

    /// How much the gain from `x` to `y` between `low` and `high` Hz moves about its mean, from 1.2 s
    /// on, in dB.
    fn moves(x: &[f32], y: &[f32], low: f32, high: f32) -> f32 {
        let (x, y) = (band(x, low, high), band(y, low, high));
        let step = at(0.01);
        let gains: Vec<f32> = x[at(1.2)..].chunks_exact(step).zip(y[at(1.2)..].chunks_exact(step)).map(|(x, y)| db(rms(y)) - db(rms(x))).collect();
        let mean = gains.iter().sum::<f32>() / gains.len() as f32;
        (gains.iter().map(|g| (g - mean).powi(2)).sum::<f32>() / gains.len() as f32).sqrt()
    }

    #[test]
    fn voices_beating_against_each_other_are_no_tail() {
        // Two saws a few Hz apart fall and come back with nothing struck. Before, every dip took the
        // Sustain, their level moving by 4 dB (rms) more than it does.
        let x: Vec<f32> = (0..at(3.0))
            .map(|i| {
                let t = i as f64 / RATE as f64;
                (1..20).map(|h| h as f64).map(|h| ((std::f64::consts::TAU * 220.0 * h * t).sin() + 0.7 * (std::f64::consts::TAU * 221.5 * h * t).sin()) / h).sum::<f64>() as f32 * 0.15
            })
            .collect();
        for sustain in [12.0, -12.0] {
            let moves = moves(&x, &mono(&params(0.0, sustain), &x), 200.0, 400.0);
            assert!(moves < 1.0, "Sustain {sustain:+}: moves by {moves:.2} dB");
        }
    }

    #[test]
    fn a_long_tail_takes_the_sustain_too() {
        // An 808 dying over 0.7 s. The follower behind it came down nearly as fast as it does: it
        // never took more than 3.8 of 12 dB.
        let x: Vec<f32> = (0..at(2.5))
            .map(|i| {
                let t = i as f32 / RATE;
                (std::f32::consts::TAU * 45.0 * t).sin() * (-t / 0.7).exp() * 0.7
            })
            .collect();
        for sustain in [12.0, -12.0] {
            let late = gain(&x, &mono(&params(0.0, sustain), &x), 1.6, 2.4);
            assert!(late.abs() > 9.0 && late.signum() == sustain.signum(), "Sustain {sustain:+}: {late:+.2} dB");
        }
    }

    #[test]
    fn a_hit_lifts_nothing_before_it() {
        // The pad on the right gets the gains of the snare over it on the left. A gain is a whole
        // frame's, 21 ms: before, the pad came up by 4.7 to 7.1 dB from 10 to 2 ms before the snare.
        let len = at(0.6);
        let pad: Vec<f32> = band(&noise(len, 31), 100.0, 14000.0).iter().map(|v| v * 0.06).collect();
        for attack in [12.0, -12.0] {
            let (least, most) = wherever_it_falls(|later| {
                let start = at(0.4) + later;
                let l: Vec<f32> = snare(len, start).iter().zip(&pad).map(|(a, b)| a + b).collect();
                let (_, r) = run(&params(attack, 0.0), &l, &pad);
                let before = start - at(0.01)..start - at(0.002);
                db(rms(&r[before.clone()])) - db(rms(&pad[before]))
            });
            assert!(least > -1.0 && most < 1.0, "Attack {attack:+}: {least:+.2} to {most:+.2} dB");
        }
    }

    #[test]
    fn a_hit_in_anothers_tail_keeps_its_start() {
        // Hits 200 ms apart in a room. Before, the second still had the first one's Sustain in the
        // frames its start fell in: 4.4 dB at +12 in its first millisecond, over 2 dB as it fell
        // against the frames; and its Attack came to anything from 9.2 to 10.6. Where its start is
        // found a little late it still has up to 1.4 dB of that Sustain.
        let len = at(0.6);
        let room = band(&noise(len, 5), 100.0, 12000.0);
        let both = |later: usize| -> (Vec<f32>, usize) {
            let (first, second) = (at(0.2), at(0.4) + later);
            let (a, b) = (snare(len, first), snare(len, second));
            let tail = |i: usize| if i < first { 0.0 } else { room[i] * 0.1 * (-((i - first) as f32 / RATE) / 0.116).exp() };
            ((0..len).map(|i| a[i] + b[i] + tail(i)).collect(), second)
        };
        for (attack, sustain) in [(12.0, 0.0), (0.0, 12.0), (0.0, -12.0)] {
            let (least, most) = wherever_it_falls(|later| {
                let (x, second) = both(later);
                let start = second..second + at(0.001);
                let y = mono(&params(attack, sustain), &x);
                db(rms(&y[start.clone()])) - db(rms(&x[start]))
            });
            assert!(least > attack - 1.0 && most < attack + 2.0, "{attack:+}/{sustain:+}: {least:+.2} to {most:+.2} dB");
        }
    }

    #[test]
    fn a_soft_hit_after_a_loud_one_is_a_hit() {
        // A hi-hat 15 dB softer, 125 ms after a loud one and far over what is left of it. Before, it
        // was taken for the loud one's tail: nothing of the Attack, and all of the Sustain.
        let len = at(0.5);
        let high = band(&noise(len, 7), 5000.0, 16000.0);
        let (first, second) = (at(0.2), at(0.325) + 77);
        let hit = |i: usize, start: usize| if i < start { 0.0 } else { high[i] * (-((i - start) as f32 / RATE) / 0.025).exp() };
        let x: Vec<f32> = (0..len).map(|i| hit(i, first) + 0.178 * hit(i, second)).collect();
        let start = second as f64 / RATE as f64;
        let own = |attack: f32, sustain: f32| gain(&x, &mono(&params(attack, sustain), &x), start, start + 0.01);
        assert!(own(12.0, 0.0) > 8.0, "Attack: {:+.2} dB", own(12.0, 0.0));
        for sustain in [12.0, -12.0] {
            assert!(own(0.0, sustain).abs() < 1.0, "Sustain {sustain:+}: {:+.2} dB", own(0.0, sustain));
        }
    }

    #[test]
    fn it_shapes_the_same_at_every_rate() {
        // A frame is 1024 samples at 44.1 and 48 kHz and 2048 at 96.
        for rate in [44100.0, 96000.0] {
            let mut shaper = TransientShaper::new(rate as f64);
            let (late, start) = (latency(rate), (0.1 * rate) as usize);
            let x: Vec<f32> = (0..(0.5 * rate) as usize)
                .map(|i| {
                    let t = (i as f32 - start as f32) / rate;
                    if t < 0.0 { 0.0 } else { (std::f32::consts::TAU * 200.0 * t).sin() * (-t / 0.05).exp() }
                })
                .collect();
            let mut y = Vec::new();
            for (k, chunk) in x.as_chunks::<SLICE>().0.iter().enumerate() {
                let mut b = Block::default();
                b.l.copy_from_slice(chunk);
                b.r.copy_from_slice(chunk);
                let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: (k * SLICE) as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                shaper.process(&ctx, &params(12.0, -12.0), &mut b);
                y.extend_from_slice(&b.l);
            }
            let part = |a: f32, b: f32| {
                let r = start + (a * rate) as usize..start + (b * rate) as usize;
                db(rms(&y[r.start + late..r.end + late])) - db(rms(&x[r]))
            };
            let (attack, tail) = (part(0.0, 0.005), part(0.2, 0.3));
            assert!((attack - 12.0).abs() < 1.0 && (tail + 12.0).abs() < 0.5, "at {rate}: {attack:+.2} and {tail:+.2} dB");
        }
    }

    #[test]
    fn a_hi_hat_over_a_bass_is_shaped_and_the_bass_is_not() {
        // Before, the level was the whole sound's: hats at 0.15 under a 0.5 bass weren't heard as
        // hits at all (+0.5 dB at +100%, alone +19 dB), and louder ones (0.6) pumped the bass by
        // 2.5 dB.
        let len = at(1.6);
        for amplitude in [0.15, 0.6] {
            let bass = sine(1.6, 50.0, 0.5);
            let hats = hats(len, amplitude);
            let x: Vec<f32> = bass.iter().zip(&hats).map(|(a, b)| a + b).collect();
            let y = mono(&params(12.0, 0.0), &x);
            let alone = mono(&params(12.0, 0.0), &hats);
            let (low_in, low_out) = (band(&x, 0.0, 400.0), band(&y, 0.0, 400.0));
            let mut i = at(0.3);
            while i + at(0.02) < at(1.5) {
                let moved = gain(&low_in[i..], &low_out[i..], 0.0, 0.02);
                assert!(moved.abs() < 0.1, "hats at {amplitude}: the bass moved {moved:+.2} dB at {:.2} s", i as f32 / RATE);
                i += at(0.02);
            }
            let onsets = |v: &[f32]| (0..5).map(|k| rms(&v[at(0.35 + 0.25 * k as f64)..at(0.36 + 0.25 * k as f64)])).sum::<f32>();
            let (high_in, high_out) = (band(&x, 3000.0, 24000.0), band(&y, 3000.0, 24000.0));
            let over = db(onsets(&high_out)) - db(onsets(&high_in));
            let own = db(onsets(&band(&alone, 3000.0, 24000.0))) - db(onsets(&band(&hats, 3000.0, 24000.0)));
            assert!(over > 8.0 && (over - own).abs() < 0.5, "hats at {amplitude}: {over:+.2} dB over the bass, {own:+.2} dB alone");
        }
    }

    #[test]
    fn a_low_tone_with_hits_over_it_stays_clean() {
        // Before, its gain followed the whole sound, the 40 Hz with the rest: what that made of the
        // tone between 55 and 600 Hz was 26 dB under it.
        let tone = sine(1.6, 40.0, 0.5);
        let hats = hats(at(1.6), 0.8);
        let x: Vec<f32> = tone.iter().zip(&hats).map(|(a, b)| a + b).collect();
        for (attack, sustain) in [(12.0, 0.0), (0.0, 12.0), (-12.0, -12.0)] {
            let y = mono(&params(attack, sustain), &x);
            let made: Vec<f32> = band(&y[at(0.3)..], 55.0, 600.0).iter().zip(band(&x[at(0.3)..], 55.0, 600.0)).map(|(a, b)| a - b).collect();
            let under = db(rms(&tone)) - db(rms(&made));
            assert!(under > 45.0, "{attack:+}/{sustain:+}: made {under:.1} dB under the tone");
        }
    }

    #[test]
    fn it_is_as_late_as_it_says_and_exact_at_rest() {
        let late = latency(RATE);
        let device = crate::model::Device::create("Transient Shaper", crate::model::Uid(1)).unwrap();
        assert_eq!(device.builtin_latency(RATE) as usize, late);
        assert_eq!(late, 1023);
        let mut x = vec![0f32; at(0.2)];
        x[1000] = 1.0;
        for p in [params(0.0, 0.0), params(12.0, 12.0)] {
            let mut shaper = TransientShaper::new(RATE as f64);
            let mut out = Vec::new();
            for (k, chunk) in x.chunks(SLICE).enumerate() {
                let mut b = Block::default();
                b.l.copy_from_slice(chunk);
                b.r.copy_from_slice(chunk);
                let ctx = Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: (k * SLICE) as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                shaper.process(&ctx, &p, &mut b);
                out.extend_from_slice(&b.l);
            }
            let top = out.iter().enumerate().fold((0, 0f32), |m, (i, v)| if v.abs() > m.1 { (i, v.abs()) } else { m }).0;
            assert_eq!(top, 1000 + late, "{p:?}");
        }
        // At rest, or at no Mix, what comes out is what went in, sample for sample; and the output
        // level is its own.
        let x = hit();
        assert_eq!(mono(&params(0.0, 0.0), &x), x);
        assert_eq!(mono(&[24.0, 24.0, 0.0, 0.0], &x), x);
        let quieter = mono(&[0.0, 0.0, -6.0, 100.0], &x);
        assert!(x.iter().zip(&quieter).all(|(a, b)| (a * db_to_gain(-6.0) as f32 - b).abs() < 1e-6));
        // Half the Mix is half the hit's gain, in amplitude.
        let full = gain(&x, &mono(&params(12.0, 0.0), &x), 0.05, 0.055);
        let half = gain(&x, &mono(&[12.0, 0.0, 0.0, 50.0], &x), 0.05, 0.055);
        assert!((db_to_gain(half as f64) - (1.0 + db_to_gain(full as f64)) / 2.0).abs() < 0.1, "{half:+.2} dB at half against {full:+.2} at full");
    }

    #[test]
    fn a_hit_on_one_side_leaves_a_tone_on_the_other() {
        // Before, its level was both sides' together: a hit on the left took a steady 1 kHz on the
        // right up 7.4 dB.
        let l = hit();
        let r = sine(0.5, 1000.0, 0.3);
        let (_, out) = run(&params(12.0, 12.0), &l, &r);
        let mut i = at(0.02);
        while i + at(0.005) < at(0.45) {
            let moved = gain(&r[i..], &out[i..], 0.0, 0.005);
            assert!(moved.abs() < 2.5, "the right moved {moved:+.2} dB at {:.3} s", i as f32 / RATE);
            i += at(0.005);
        }
    }

    #[test]
    fn silence_and_extremes_stay_finite() {
        let mut x = vec![0f32; at(0.3)];
        x.extend(noise(at(0.3), 3).iter().map(|v| v * 1e4));
        x.extend(vec![1e-30f32; at(0.3)]);
        x.extend(vec![0f32; at(1.0)]);
        for p in [params(24.0, 24.0), params(-24.0, -24.0), vec![24.0, 24.0, 24.0, 100.0]] {
            let y = mono(&p, &x);
            assert!(y.iter().all(|v| v.is_finite()), "{p:?}");
            // Silence comes out as silence, and nothing it keeps has gone below the normal floats.
            assert!(y[y.len() - at(0.5)..].iter().all(|v| *v == 0.0 || v.is_normal()), "{p:?}");
            assert!(y[y.len() - at(0.1)..].iter().all(|v| v.abs() < 1e-20), "{p:?}");
        }
    }

    #[test]
    fn the_editor_draws_the_hit_lined_up() {
        let (before, after) = preview(&params(0.0, 0.0), 0.4, 400);
        assert_eq!(before, after);
        let (before, after) = preview(&params(12.0, -12.0), 0.4, 400);
        assert!(after[2] > before[2] * 2.0 && after[300] < before[300] * 0.5, "{} against {}, {} against {}", after[2], before[2], after[300], before[300]);
    }
}
