//! A sound as the spectra of frames of it, a few at any moment, and put together from them again:
//! what stretching a clip (`stretch`), moving pitch (`shift`) and holding a moment of a sound are
//! done on.
//!
//! [`Analysis`] takes a sound in sample by sample and has both sides' spectra ready every hop;
//! [`Synthesis`] lays spectra down over one another and gives the sound sample by sample. Given each
//! of the analysis' frames as it is, it gives the sound back as it was, `Analysis::latency` samples
//! late. In between a frame can be changed, or kept and laid down again and again with its phases
//! turned on by [`turned`] each hop, which holds the sound there.

use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

/// `x` as an angle from −π to π.
pub fn princarg(x: f32) -> f32 {
    x - TAU * ((x + PI) / TAU).floor()
}

/// How far the partial in bin `m` turned over a hop of `hop` samples between two spectra of frames
/// `size` long: as many whole turns as the bin's own frequency makes, and what the phases say.
pub fn turned(m: usize, before: Complex<f32>, now: Complex<f32>, size: usize, hop: usize) -> f32 {
    let hs = hop as f32;
    let omega = TAU * m as f32 / size as f32;
    let delta = princarg(now.arg() - before.arg() - omega * hs);
    hs * (omega + delta / hs)
}

/// The bins `mags` peaks in, louder than the `reach` either side: where its partials are.
pub fn find_peaks(mags: &[f32], reach: usize, peaks: &mut Vec<usize>) {
    peaks.clear();
    peaks.extend((reach..mags.len() - reach).filter(|&m| (1..=reach).all(|k| mags[m] > mags[m - k] && mags[m] >= mags[m + k])));
}

/// The transforms from a frame to its spectrum and back, and the window (a Hann) it is seen through
/// both ways.
pub struct Transform {
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    scratch: Vec<Complex<f32>>,
    pub window: Vec<f32>,
}

impl Transform {
    pub fn new(size: usize) -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let (forward, inverse) = (planner.plan_fft_forward(size), planner.plan_fft_inverse(size));
        let scratch = vec![Complex::default(); forward.get_inplace_scratch_len().max(inverse.get_inplace_scratch_len())];
        Self { forward, inverse, scratch, window: (0..size).map(|i| 0.5 - 0.5 * (TAU * i as f32 / size as f32).cos()).collect() }
    }

    pub fn forward(&mut self, frame: &mut [Complex<f32>]) {
        self.forward.process_with_scratch(frame, &mut self.scratch);
    }

    /// Back again, `size` times as loud.
    pub fn inverse(&mut self, spectrum: &mut [Complex<f32>]) {
        self.inverse.process_with_scratch(spectrum, &mut self.scratch);
    }
}

/// Frames laid down over one another, by sample (a ring).
pub struct Overlap {
    l: Vec<f32>,
    r: Vec<f32>,
}

impl Overlap {
    pub fn new(size: usize) -> Self {
        Self { l: vec![0.0; size], r: vec![0.0; size] }
    }

    pub fn clear(&mut self) {
        self.l.fill(0.0);
        self.r.fill(0.0);
    }

    fn index(&self, n: i64) -> usize {
        n.rem_euclid(self.l.len() as i64) as usize
    }

    pub fn add(&mut self, n: i64, l: f32, r: f32) {
        let i = self.index(n);
        self.l[i] += l;
        self.r[i] += r;
    }

    /// Sample `n`, all of it laid down, making room for the one a ring later.
    pub fn take(&mut self, n: i64) -> (f32, f32) {
        let i = self.index(n);
        (std::mem::take(&mut self.l[i]), std::mem::take(&mut self.r[i]))
    }
}

/// Both sides' spectra, each from bin 0 to half the rate.
pub type Spectra = [Vec<Complex<f32>>; 2];

/// Those of silence, of frames `size` samples long.
pub fn spectra(size: usize) -> Spectra {
    [vec![Complex::default(); size / 2 + 1], vec![Complex::default(); size / 2 + 1]]
}

/// Tells both sides' spectra apart in the one of a frame that has them as one complex number.
pub fn apart(whole: &[Complex<f32>], [l, r]: &mut Spectra) {
    // The left is what a real sound's spectrum has of it, the right what an imaginary one's.
    let size = whole.len();
    for m in 0..=size / 2 {
        let (a, b) = (whole[m], whole[(size - m) % size].conj());
        l[m] = (a + b) * 0.5;
        r[m] = (a - b) * Complex::new(0.0, -0.5);
    }
}

/// How many frames take in each sample.
pub const OVERLAP: usize = 8;

/// How long a frame for chords is at `rate`: 6144 samples at 48 kHz, 128 ms (partials 31 Hz apart,
/// those of a triad from the C below middle C up, are apart in it), and about as long at any other
/// rate.
pub fn frame(rate: f64) -> usize {
    3 << (rate * 2048.0 / 48000.0).log2().round() as u32
}

/// Takes a sound in and takes it apart, a frame every `hop` samples.
pub struct Analysis {
    transform: Transform,
    size: usize,
    /// The last samples (a ring, a frame long or more), both sides as one complex number: one
    /// transform does both.
    input: Vec<Complex<f32>>,
    /// Samples taken in.
    taken: usize,
    whole: Vec<Complex<f32>>,
    now: Spectra,
    before: Spectra,
}

impl Analysis {
    /// Frames of `size` samples, as many as a whole number of hops.
    pub fn new(size: usize) -> Self {
        Self { transform: Transform::new(size), size, input: vec![Complex::default(); size.next_power_of_two()], taken: 0, whole: vec![Complex::default(); size], now: spectra(size), before: spectra(size) }
    }

    pub fn hop(&self) -> usize {
        self.size / OVERLAP
    }

    /// How late what `Synthesis` makes of the frames is: the first sample of a frame is heard as its
    /// last comes in.
    pub fn latency(size: usize) -> usize {
        size - 1
    }

    /// Forgets all it took in.
    pub fn clear(&mut self) {
        self.input.fill(Complex::default());
        self.taken = 0;
        self.now.iter_mut().chain(&mut self.before).for_each(|s| s.fill(Complex::default()));
    }

    /// Takes in a sample of each side; says whether that made a frame, which `now` then has.
    pub fn feed(&mut self, x: [f64; 2]) -> bool {
        let ring = self.input.len();
        self.input[self.taken % ring] = Complex::new(x[0] as f32, x[1] as f32);
        self.taken += 1;
        if !self.taken.is_multiple_of(self.hop()) {
            return false;
        }
        for (i, (c, w)) in self.whole.iter_mut().zip(&self.transform.window).enumerate() {
            *c = self.input[(self.taken + ring - self.size + i) % ring] * *w;
        }
        self.transform.forward(&mut self.whole);
        std::mem::swap(&mut self.now, &mut self.before);
        apart(&self.whole, &mut self.now);
        true
    }

    /// The last frame's spectra, its first sample the one heard next, and those of the frame a hop
    /// before it.
    pub fn now(&self) -> &Spectra {
        &self.now
    }

    pub fn before(&self) -> &Spectra {
        &self.before
    }
}

/// Puts a sound together from spectra: one laid down (`lay`) each time the analysis has a frame,
/// then a sample (`next`) for each taken in.
pub struct Synthesis {
    transform: Transform,
    size: usize,
    whole: Vec<Complex<f32>>,
    laid: Overlap,
    given: i64,
}

impl Synthesis {
    pub fn new(size: usize) -> Self {
        Self { transform: Transform::new(size), size, whole: vec![Complex::default(); size], laid: Overlap::new(size), given: 0 }
    }

    pub fn clear(&mut self) {
        self.laid.clear();
    }

    /// Lays down a frame of these spectra from the next sample on.
    pub fn lay(&mut self, spectra: &Spectra) {
        let (n, half) = (self.size, self.size / 2);
        let [l, r] = spectra;
        let i = Complex::new(0.0, 1.0);
        for m in 1..half {
            self.whole[m] = l[m] + r[m] * i;
            self.whole[n - m] = l[m].conj() + r[m].conj() * i;
        }
        for m in [0, half] {
            self.whole[m] = Complex::new(l[m].re, r[m].re);
        }
        self.transform.inverse(&mut self.whole);
        // Seen through the window twice, the frames over a sample weigh three eighths each on average.
        let norm = 1.0 / (n as f32 * OVERLAP as f32 * 0.375);
        for (k, (c, w)) in self.whole.iter().zip(&self.transform.window).enumerate() {
            let v = *c * (*w * norm);
            self.laid.add(self.given + k as i64, v.re, v.im);
        }
    }

    pub fn next(&mut self) -> [f64; 2] {
        let (l, r) = self.laid.take(self.given);
        self.given += 1;
        [l as f64, r as f64]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::white;

    /// What goes in comes out as it was, both sides, exactly as late as it says, at any rate.
    #[test]
    fn a_sound_comes_back_as_it_was() {
        for rate in [44100.0, 48000.0, 96000.0] {
            let size = frame(rate);
            assert!((0.115..0.14).contains(&(size as f64 / rate)), "a frame of {size} at {rate}");
            let (mut analysis, mut synthesis) = (Analysis::new(size), Synthesis::new(size));
            let (mut s, late) = (3, Analysis::latency(size));
            let x: Vec<[f64; 2]> = (0..4 * size).map(|_| [white(&mut s) * 0.5, white(&mut s) * 0.3]).collect();
            let mut worst = 0.0f64;
            for (n, v) in x.iter().enumerate() {
                if analysis.feed(*v) {
                    synthesis.lay(analysis.now());
                }
                let y = synthesis.next();
                if n >= late + size {
                    worst = (0..2).fold(worst, |m, side| m.max((y[side] - x[n - late][side]).abs()));
                }
            }
            assert!(worst < 2e-6, "off by {worst} at {rate}");
        }
    }

    /// A frame laid down again each hop, the phases about each peak turned on as far as its partial
    /// turned in one, goes on as the chord it was, as loud and in tune.
    #[test]
    fn a_held_frame_goes_on() {
        let size = frame(48000.0);
        let (mut analysis, mut synthesis) = (Analysis::new(size), Synthesis::new(size));
        let partials = [220.5, 277.3, 1330.0];
        let sound = |n: usize| partials.iter().map(|hz| (std::f64::consts::TAU * hz * n as f64 / 48000.0).sin() * 0.2).sum::<f64>();
        (0..2 * size).for_each(|n| {
            analysis.feed([sound(n); 2]);
        });
        let (now, before) = (analysis.now(), analysis.before());
        let mags: Vec<f32> = now[0].iter().map(|c| c.norm()).collect();
        let mut peaks = Vec::new();
        find_peaks(&mags, 1, &mut peaks);
        // Each bin turns with the peak nearest it.
        let on: Vec<f32> = (0..mags.len()).map(|m| {
            let peak = *peaks.iter().min_by_key(|p| p.abs_diff(m)).unwrap();
            turned(peak, before[0][peak], now[0][peak], size, analysis.hop())
        }).collect();
        let mut held = now.clone();
        let mut out = Vec::new();
        for _ in 0..80 {
            synthesis.lay(&held);
            (0..analysis.hop()).for_each(|_| out.push(synthesis.next()[0]));
            held.iter_mut().for_each(|side| side.iter_mut().zip(&on).for_each(|(c, on)| *c *= Complex::from_polar(1.0, *on)));
        }
        // Each partial's level near the end, seen exactly where it was.
        for hz in partials {
            let (from, n) = (out.len() - 3 * size, 2 * size);
            let sum: Complex<f64> = (0..n).map(|i| {
                let w = 1.0 - (std::f64::consts::TAU * i as f64 / n as f64).cos();
                Complex::from_polar(w * out[from + i] * 2.0 / n as f64, -std::f64::consts::TAU * hz * i as f64 / 48000.0)
            }).sum();
            let level = 20.0 * (sum.norm() / 0.2).log10();
            assert!(level.abs() < 0.5, "{hz} Hz is {level:+.2} dB off a second on");
        }
    }
}
