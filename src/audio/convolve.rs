//! Convolution with an impulse response, a recording of what a space, a body or a loudspeaker answers
//! to a click: every sample that goes in plays it. The Reverb's spaces, the String Synth's sampled
//! bodies and the Amp's loaded cabinets are played with it.
//!
//! It is uniformly partitioned FFT convolution: the response cut into pieces, each a spectrum, and the
//! input's last two pieces' spectrum multiplied by each and summed. That is a piece late. An `Impulse`
//! is cut into pieces of `PARTITION` samples; a `Prompt` isn't late at all, as its first samples are
//! played one by one and those up to `PARTITION` in short pieces, each ready by when it is due (W.
//! Gardner, "Efficient convolution without input-output delay", JAES 1995).
//!
//! Both are made off the audio thread, which finds them ready:
//!
//! ```ignore
//! Prompt::ensure(&buffer, rate); // from the UI, or when preparing a render
//! if let Some(response) = found.find(&buffer, rate) {
//!     convolver.prepare(&response);
//!     let y = convolver.next(&response, x);
//! }
//! ```

use std::sync::{Arc, Mutex};

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

use super::stretch;
use crate::audio_data::AudioBuffer;

/// How long a piece of an `Impulse` is, in samples: how late a convolution with it is.
pub const PARTITION: usize = 512;
/// The longest `Impulse` played, in seconds.
const LONGEST: f64 = 8.0;
/// How many samples of a `Prompt` are played one by one, and how long its first pieces are.
const FIRST: usize = 64;
/// The longest `Prompt` played, in seconds: a loudspeaker has long stopped by then.
const LONGEST_PROMPT: f64 = 0.5;
/// How finely a `Prompt`'s response is known, for its loudness and its picture: the samples its
/// spectrum is of.
const FINE: usize = 1 << 14;

/// Both sides of `buffer` at `rate`, up to `longest` seconds of it.
fn resampled(buffer: &AudioBuffer, rate: f64, longest: f64) -> [Vec<f64>; 2] {
    let ratio = buffer.rate as f64 / rate;
    let frames = ((buffer.len() as f64 / ratio) as usize).min((longest * rate) as usize).max(1);
    let (left, right) = (0..frames).map(|i| stretch::sinc(i as f64 * ratio, ratio, |k| stretch::frame(buffer, k)).into()).unzip();
    [left, right]
}

/// Something made from a sample's sound at a rate, off the audio thread, and kept for as long as the
/// sample is.
pub trait Response: Sized + 'static {
    fn kept() -> &'static Kept<Self>;
    fn build(buffer: &AudioBuffer, rate: f64) -> Self;

    /// Builds (or finds) the one for `buffer` at `rate`. Call from the UI or when preparing a render,
    /// never from the audio thread.
    fn ensure(buffer: &Arc<AudioBuffer>, rate: u32) -> Arc<Self> {
        let kept = || Self::kept().0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(found) = among(&kept(), buffer, rate) {
            return found;
        }
        let built = Arc::new(Self::build(buffer, rate as f64));
        let mut kept = kept();
        kept.retain(|(b, _, _)| Arc::strong_count(b) > 1);
        kept.push((buffer.clone(), rate, built.clone()));
        built
    }

    /// The ready one for `buffer` at `rate`, without waiting: the audio thread gets None while it is
    /// being built.
    fn find(buffer: &Arc<AudioBuffer>, rate: u32) -> Option<Arc<Self>> {
        among(&Self::kept().0.try_lock().ok()?, buffer, rate)
    }
}

/// A response built for a sample at a rate.
type Built<T> = (Arc<AudioBuffer>, u32, Arc<T>);

/// Those built, by the sample they came from and the rate.
pub struct Kept<T>(Mutex<Vec<Built<T>>>);

fn among<T>(kept: &[Built<T>], buffer: &Arc<AudioBuffer>, rate: u32) -> Option<Arc<T>> {
    kept.iter().find(|(b, r, _)| Arc::ptr_eq(b, buffer) && *r == rate).map(|(_, _, found)| found.clone())
}

/// The response a device last found for its sample, so a block doesn't go without one while another
/// thread holds what is kept (building one for another device, a dropout).
pub(super) struct Found<T> {
    buffer: Option<Arc<AudioBuffer>>,
    response: Option<Arc<T>>,
}

impl<T> Default for Found<T> {
    fn default() -> Self {
        Self { buffer: None, response: None }
    }
}

impl<T: Response> Found<T> {
    pub(super) fn find(&mut self, buffer: &Arc<AudioBuffer>, rate: u32) -> Option<Arc<T>> {
        if self.buffer.as_ref().is_some_and(|b| Arc::ptr_eq(b, buffer)) && self.response.is_some() {
            return self.response.clone();
        }
        let found = T::find(buffer, rate);
        if found.is_some() {
            (self.buffer, self.response) = (Some(buffer.clone()), found.clone());
        }
        found
    }
}

/// An impulse response ready to convolve with at one rate: each side cut into partitions, each a
/// spectrum of twice the partition's length, scaled so the whole has unit energy.
pub struct Impulse {
    partitions: usize,
    spectra: [Vec<Complex<f32>>; 2],
}

impl Response for Impulse {
    fn kept() -> &'static Kept<Self> {
        static KEPT: Kept<Impulse> = Kept(Mutex::new(Vec::new()));
        &KEPT
    }

    fn build(buffer: &AudioBuffer, rate: f64) -> Self {
        let sides = resampled(buffer, rate, LONGEST);
        let energy: f64 = sides.iter().map(|s| s.iter().map(|v| v * v).sum::<f64>()).sum::<f64>() / 2.0;
        let gain = if energy > 1e-12 { 1.0 / energy.sqrt() } else { 0.0 };
        Self::cut(sides.each_ref().map(|s| &s[..]), gain, PARTITION)
    }
}

impl Impulse {
    /// `sides`, `gain` times as loud, in pieces of `partition` samples.
    fn cut(sides: [&[f64]; 2], gain: f64, partition: usize) -> Self {
        let n = 2 * partition;
        let partitions = sides[0].len().div_ceil(partition);
        let fft = FftPlanner::<f32>::new().plan_fft_forward(n);
        let mut scratch = vec![Complex::new(0.0, 0.0); fft.get_inplace_scratch_len()];
        let spectra = sides.map(|side| {
            let mut out = Vec::with_capacity(partitions * n);
            for p in 0..partitions {
                let mut piece: Vec<Complex<f32>> = (0..n).map(|i| Complex::new(if i < partition { side.get(p * partition + i).copied().unwrap_or(0.0) as f32 * gain as f32 } else { 0.0 }, 0.0)).collect();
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

/// The convolution's running state: the input gathered a partition at a time, the spectra of its
/// last partitions (as many as the response has), and the output ready to give out.
pub(super) struct Convolver {
    partition: usize,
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
        Self::of(PARTITION, 0)
    }

    /// One for responses in pieces of `partition` samples, with room for `partitions` of them.
    fn of(partition: usize, partitions: usize) -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let n = 2 * partition;
        let (fft, ifft) = (planner.plan_fft_forward(n), planner.plan_fft_inverse(n));
        let scratch = vec![Complex::new(0.0, 0.0); fft.get_inplace_scratch_len().max(ifft.get_inplace_scratch_len())];
        let silent = || [vec![0.0; partition], vec![0.0; partition]];
        Self {
            partition,
            fft,
            ifft,
            scratch,
            frame: vec![Complex::new(0.0, 0.0); n],
            sum: vec![Complex::new(0.0, 0.0); n],
            last: silent(),
            pending: silent(),
            filled: 0,
            history: [Vec::with_capacity(n * partitions), Vec::with_capacity(n * partitions)],
            head: 0,
            ready: silent(),
            read: 0,
            dry: silent(),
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
        // for each response loaded, where there isn't enough.
        let n = 2 * self.partition * impulse.partitions;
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
    pub(super) fn forget(&mut self) {
        self.for_impulse = None;
    }

    /// One sample in each side, one out, `used` of the response's partitions played: the sound
    /// a partition late.
    pub(super) fn next(&mut self, impulse: &Impulse, x: [f32; 2], used: usize) -> [f32; 2] {
        let out = [self.ready[0][self.read], self.ready[1][self.read]];
        self.pending[0][self.filled] = x[0];
        self.pending[1][self.filled] = x[1];
        self.filled += 1;
        self.read += 1;
        if self.filled == self.partition {
            self.convolve(impulse, used);
            (self.filled, self.read) = (0, 0);
        }
        out
    }

    fn convolve(&mut self, impulse: &Impulse, used: usize) {
        let n = 2 * self.partition;
        let parts = impulse.partitions;
        self.head = (self.head + 1) % parts;
        for side in 0..2 {
            for i in 0..self.partition {
                self.frame[i] = Complex::new(self.last[side][i], 0.0);
                self.frame[self.partition + i] = Complex::new(self.pending[side][i], 0.0);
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
            for i in 0..self.partition {
                self.ready[side][i] = self.sum[self.partition + i].re / n as f32;
            }
            self.last[side].copy_from_slice(&self.pending[side]);
        }
    }

    /// The dry, a partition late.
    pub(super) fn delay_dry(&mut self, x: [f32; 2]) -> [f32; 2] {
        let out = [self.dry[0][self.dry_at], self.dry[1][self.dry_at]];
        self.dry[0][self.dry_at] = x[0];
        self.dry[1][self.dry_at] = x[1];
        self.dry_at = (self.dry_at + 1) % self.partition;
        out
    }
}

/// How the last partitions a `Convolver` plays fade out: a `Prompt`'s are played whole, with this many
/// more asked for than there are.
const WHOLE: usize = 4;

/// An impulse response played as soon as the sound that asks for it comes, scaled so that music through
/// it comes out about as loud as it went in, whatever the rate.
pub struct Prompt {
    first: [[f32; FIRST]; 2],
    near: Arc<Impulse>,
    far: Option<Arc<Impulse>>,
    /// How loud each of `FINE / 2` frequencies up to half the rate comes out, both sides together, in dB.
    passes: Vec<f32>,
    rate: f64,
}

impl Response for Prompt {
    fn kept() -> &'static Kept<Self> {
        static KEPT: Kept<Prompt> = Kept(Mutex::new(Vec::new()));
        &KEPT
    }

    fn build(buffer: &AudioBuffer, rate: f64) -> Self {
        let sides = resampled(buffer, rate, LONGEST_PROMPT);
        let fft = FftPlanner::<f64>::new().plan_fft_forward(FINE);
        let mut power = vec![0f64; FINE / 2];
        for side in &sides {
            // What is longer than the spectrum is folded over it, each frequency as loud as it was.
            let mut spectrum = vec![Complex::new(0.0, 0.0); FINE];
            side.iter().enumerate().for_each(|(i, v)| spectrum[i % FINE].re += v);
            fft.process(&mut spectrum);
            power.iter_mut().zip(&spectrum).for_each(|(p, c)| *p += c.norm_sqr() * 0.5);
        }
        let loud = level(|hz| power[((hz / rate * FINE as f64) as usize).min(FINE / 2 - 1)]);
        let gain = if loud > 1e-9 { 1.0 / loud } else { 0.0 };
        let part = |from: usize, to: usize| sides.each_ref().map(|s| &s[from.min(s.len())..to.min(s.len())]);
        Self {
            first: part(0, FIRST).map(|s| std::array::from_fn(|i| s.get(i).map_or(0.0, |v| (v * gain) as f32))),
            near: Arc::new(Impulse::cut(padded(part(FIRST, PARTITION)), gain, FIRST)),
            far: (sides[0].len() > PARTITION).then(|| Arc::new(Impulse::cut(part(PARTITION, usize::MAX), gain, PARTITION))),
            passes: power.iter().map(|p| (10.0 * (p * gain * gain).max(1e-12).log10()) as f32).collect(),
            rate,
        }
    }
}

/// A piece at the least, for a response shorter than its first samples.
fn padded(sides: [&[f64]; 2]) -> [&[f64]; 2] {
    if sides[0].is_empty() { [&[0.0]; 2] } else { sides }
}

/// How loud music comes out of what passes `power` of each frequency, as a gain: evenly from 100 Hz to
/// 5 kHz in octaves, where an instrument's sound is.
pub(super) fn level(power: impl Fn(f64) -> f64) -> f64 {
    const STEPS: usize = 40;
    let sum: f64 = (0..STEPS).map(|k| power(100.0 * 50f64.powf((k as f64 + 0.5) / STEPS as f64))).sum();
    (sum / STEPS as f64).sqrt()
}

impl Prompt {
    /// How loud `hz` comes out, in dB.
    pub fn passes(&self, hz: f32) -> f32 {
        let at = (hz as f64 / self.rate * FINE as f64).min((FINE / 2 - 2) as f64);
        let (i, part) = (at as usize, at.fract() as f32);
        self.passes[i] + (self.passes[i + 1] - self.passes[i]) * part
    }
}

/// Convolves with a `Prompt`, no later than what goes in.
pub(super) struct PromptConvolver {
    /// What went in last, newest at `at`, each side, twice over so that it can be read without going
    /// round.
    past: [[f32; 2 * FIRST]; 2],
    at: usize,
    near: Convolver,
    far: Convolver,
}

impl PromptConvolver {
    pub(super) fn new(rate: f64) -> Self {
        Self { past: [[0.0; 2 * FIRST]; 2], at: 0, near: Convolver::of(FIRST, PARTITION / FIRST), far: Convolver::of(PARTITION, (LONGEST_PROMPT * rate) as usize / PARTITION + 1) }
    }

    /// Makes ready for `response`, starting over when it is another than before.
    pub(super) fn prepare(&mut self, response: &Prompt) {
        self.near.prepare(&response.near);
        if let Some(far) = &response.far {
            self.far.prepare(far);
        }
    }

    /// Has it start over with the next `prepare`.
    pub(super) fn forget(&mut self) {
        self.past = [[0.0; 2 * FIRST]; 2];
        self.near.forget();
        self.far.forget();
    }

    /// One sample in each side, one out.
    pub(super) fn next(&mut self, response: &Prompt, x: [f32; 2]) -> [f32; 2] {
        self.at = if self.at == 0 { FIRST - 1 } else { self.at - 1 };
        let near = self.near.next(&response.near, x, response.near.partitions + WHOLE);
        let far = response.far.as_ref().map_or([0.0; 2], |far| self.far.next(far, x, far.partitions + WHOLE));
        std::array::from_fn(|side| {
            let past = &mut self.past[side];
            (past[self.at], past[self.at + FIRST]) = (x[side], x[side]);
            let first: f32 = response.first[side].iter().zip(&past[self.at..]).map(|(h, x)| h * x).sum();
            first + near[side] + far[side]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::white;

    /// A response of `seconds` of noise dying away, at `rate`.
    fn noise(seconds: f64, rate: u32) -> Arc<AudioBuffer> {
        let n = (seconds * rate as f64) as usize;
        let mut seed = 12345u32;
        let mut side = || (0..n).map(|i| (white(&mut seed) * (-5.0 * i as f64 / n as f64).exp()) as f32).collect::<Vec<f32>>();
        Arc::new(AudioBuffer::new(rate, side(), side()))
    }

    #[test]
    fn a_prompt_response_plays_whole_and_at_once() {
        for seconds in [0.001, 0.005, 0.02, 0.3] {
            let buffer = noise(seconds, 48000);
            let response = Prompt::ensure(&buffer, 48000);
            assert!(Arc::ptr_eq(&response, &Prompt::find(&buffer, 48000).unwrap()), "built once, then found");
            let mut convolver = PromptConvolver::new(48000.0);
            convolver.prepare(&response);
            // A click, late enough into a piece that each has to wait for its own.
            const LATE: usize = 777;
            let out: Vec<[f32; 2]> = (0..LATE + buffer.len() + 2000).map(|i| convolver.next(&response, [if i == LATE { 1.0 } else { 0.0 }; 2])).collect();
            assert!(out[..LATE].iter().flatten().all(|v| v.abs() < 1e-7), "nothing before the click");
            let gain = out[LATE][0] / buffer.left[0];
            for (side, want) in [&buffer.left, &buffer.right].into_iter().enumerate() {
                for i in 0..buffer.len() + 2000 {
                    let want = want.get(i).map_or(0.0, |v| v * gain);
                    assert!((out[LATE + i][side] - want).abs() < 2e-6 * gain.max(1.0), "{seconds} s, side {side}, sample {i}: {} for {want}", out[LATE + i][side]);
                }
            }
        }
    }

    #[test]
    fn a_prompt_response_is_as_loud_at_any_rate() {
        // A click passes everything as it came, so it comes out at 0 dB wherever it is played.
        let mut click = vec![0.0f32; 2000];
        click[100] = 0.3;
        let click = Arc::new(AudioBuffer::new(44100, click.clone(), click));
        for rate in [44100, 48000, 96000] {
            let response = Prompt::ensure(&click, rate);
            for hz in [50.0, 1000.0, 10000.0] {
                assert!(response.passes(hz).abs() < 0.1, "{hz} Hz at {rate}: {:.2} dB", response.passes(hz));
            }
        }
    }
}
