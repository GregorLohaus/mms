//! The Reverb: a hall, or a convolution with an impulse response.
//!
//! The hall is after Freeverb: eight combs and four allpasses a side, each side's a little longer
//! than the other's. Before them, early reflections: a few echoes of the sound off the nearest
//! walls, further apart the bigger the room. The combs' delays are read between samples and swayed
//! slowly, each by its own wave, so the hall doesn't ring on one note as fixed combs do, and the
//! Size glides sample by sample rather than stepping. The sound goes in through a pre-delay and a
//! low cut, the wet comes out through a high cut and a width, the dry beside it.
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

use super::dsp::{Biquad, Block, Context, Effect, Glides, param, peak};
use super::oversample::hermite;
use crate::audio_data::AudioBuffer;
use crate::model::reverb as r;

/// How long a piece of the impulse response is, in samples: how late the convolution is.
pub const PARTITION: usize = 512;
/// The longest response played, in seconds.
const LONGEST: f64 = 8.0;
/// The combs' and allpasses' delays, in samples at 44.1 kHz (Freeverb's), the right side's this
/// much longer, and how far the Modulation sways a comb at full, in seconds.
const COMB_TUNING: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASS_TUNING: [usize; 4] = [556, 441, 341, 225];
const SPREAD: usize = 23;
const SWAY: f64 = 0.0003;
/// The early reflections: when each reaches each side, in milliseconds in a middling room (half as
/// soon in the smallest, half again as late in the biggest), and how much of each.
const EARLY: [[f64; 8]; 2] = [[11.0, 17.0, 23.0, 31.0, 41.0, 53.0, 67.0, 79.0], [13.0, 19.0, 29.0, 37.0, 43.0, 59.0, 71.0, 83.0]];
const EARLY_GAINS: [f64; 8] = [0.9, -0.75, 0.65, -0.55, 0.45, -0.38, 0.3, -0.25];
/// The longest pre-delay, in seconds.
const PRE_DELAY: f64 = 0.25;

/// A delay line read between samples.
struct Line {
    buffer: Vec<f64>,
    at: usize,
}

impl Line {
    fn new(len: usize) -> Self {
        Self { buffer: vec![0.0; len.max(4)], at: 0 }
    }

    /// What went in `delay` samples before what goes in next (1 is what just went in), read
    /// between samples by a cubic (read by straight lines, a comb's feedback dulled its tail more
    /// at 44.1 kHz than at 96); within a sample of what just went in, by a straight line, as there
    /// is nothing newer to read round.
    fn read(&self, delay: f64) -> f64 {
        let len = self.buffer.len();
        let delay = delay.clamp(1.0, (len - 3) as f64);
        let back = self.at as f64 + len as f64 - delay;
        let i = back as usize;
        let frac = back - i as f64;
        let at = |k: usize| self.buffer[(i + len + k - 1) % len];
        if delay < 2.0 { at(1) + (at(2) - at(1)) * frac } else { hermite(at(0), at(1), at(2), at(3), frac) }
    }

    fn write(&mut self, x: f64) {
        self.buffer[self.at] = x;
        self.at = (self.at + 1) % self.buffer.len();
    }
}

/// A comb with its feedback through a one-pole damping, read between samples.
struct Comb {
    line: Line,
    store: f64,
}

impl Comb {
    fn run(&mut self, x: f64, delay: f64, feedback: f64, damp: f64) -> f64 {
        let out = self.line.read(delay);
        self.store = out * (1.0 - damp) + self.store * damp;
        self.line.write(x + self.store * feedback);
        out
    }
}

struct Allpass {
    buffer: Vec<f64>,
    index: usize,
}

impl Allpass {
    /// `g` is how much it scatters: Freeverb's 0.5 in the middle.
    fn run(&mut self, x: f64, g: f64) -> f64 {
        let delayed = self.buffer[self.index];
        let out = delayed - x;
        self.buffer[self.index] = x + delayed * g;
        self.index = (self.index + 1) % self.buffer.len();
        out
    }
}

/// One side of the hall.
struct Side {
    combs: Vec<Comb>,
    allpasses: Vec<Allpass>,
    early: Line,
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
        // Each side resampled to `rate`.
        let resampled = |side: &[f32]| -> Vec<f64> {
            let at = |k: isize| if k < 0 { 0.0 } else { side.get(k as usize).map_or(0.0, |v| *v as f64) };
            (0..frames)
                .map(|i| {
                    let x = i as f64 * ratio;
                    let k = x.floor() as isize;
                    hermite(at(k - 1), at(k), at(k + 1), at(k + 2), x - k as f64)
                })
                .collect()
        };
        let sides = [resampled(&buffer.left), resampled(&buffer.right)];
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

/// The ready impulse response for `buffer` at `rate`, without waiting: the audio thread gets None
/// while it is being built.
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
    sides: [Side; 2],
    pre: [Line; 2],
    low_cut: [Biquad; 2],
    high_cut: [Biquad; 2],
    convolver: Convolver,
    found: Found,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Reverb {
    pub fn new(sample_rate: f64) -> Self {
        let scale = sample_rate / 44100.0;
        let side = |spread: usize| Side {
            combs: COMB_TUNING.iter().map(|t| Comb { line: Line::new((((t + spread) as f64) * scale * 1.5 + SWAY * sample_rate + 4.0) as usize), store: 0.0 }).collect(),
            allpasses: ALLPASS_TUNING.iter().map(|t| Allpass { buffer: vec![0.0; (((t + spread) as f64) * scale) as usize + 1], index: 0 }).collect(),
            early: Line::new((0.13 * sample_rate) as usize + 4),
        };
        Self {
            rate: sample_rate,
            sides: [side(0), side(SPREAD)],
            pre: [Line::new((PRE_DELAY * sample_rate) as usize + 4), Line::new((PRE_DELAY * sample_rate) as usize + 4)],
            low_cut: [Biquad::default(); 2],
            high_cut: [Biquad::default(); 2],
            convolver: Convolver::new(),
            found: Found::default(),
            glides: Glides::new(),
            last: None,
        }
    }

    fn run(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, samples: &[Option<Arc<AudioBuffer>>]) {
        let (rate, len) = (self.rate, ctx.len);
        let glide = self.glides.begin(params, len);
        let mode = param(params, r::MODE, 0.0).round() as usize;
        let decay = param(params, r::DECAY, 2.5).max(0.05);
        // The damping's pole as tuned at 44.1 kHz (as the combs' lengths are), moved so its cutoff
        // stays where it is in Hz: the same Damping is as bright at any sample rate.
        let damp = |i: usize| (glide.at(r::DAMPING, i, 40.0) / 100.0 * 0.6).powf(44100.0 / rate);
        let mix = |i: usize| (glide.at(r::MIX, i, 20.0) / 100.0).clamp(0.0, 1.0);
        let width = |i: usize| (glide.at(r::WIDTH, i, 100.0) / 100.0).clamp(0.0, 1.0);
        let early_level = |i: usize| glide.at(r::EARLY, i, 30.0) / 100.0 * 0.5;
        let pre_delay = |i: usize| (glide.at(r::PRE_DELAY, i, 0.0) / 1000.0 * rate).max(1.0);
        let sway = param(params, r::MODULATION, 30.0) / 100.0 * SWAY * rate;
        let (low, high) = (param(params, r::LOW_CUT, 60.0), param(params, r::HIGH_CUT, 12000.0));
        // At their ends the cuts are off, so a response plays as it is.
        let (cut_low, cut_high) = (low > 20.5, high < 19999.0);
        for side in 0..2 {
            self.low_cut[side].highpass(low, rate);
            self.high_cut[side].lowpass(high, rate);
        }
        let scale = rate / 44100.0;
        // Each comb's feedback for the Decay, at its length in this block.
        let size0 = 0.5 + glide.at(r::SIZE, 0, 50.0) / 100.0;
        let frozen = param(params, r::FREEZE, 0.0) >= 0.5;
        let diffusion = 0.2 + 0.5 * (param(params, r::DIFFUSION, 60.0) / 100.0).clamp(0.0, 1.0);
        let feedbacks: [[f64; 8]; 2] = std::array::from_fn(|side| {
            let spread = if side == 0 { 0 } else { SPREAD };
            std::array::from_fn(|k| {
                let delay = (COMB_TUNING[k] + spread) as f64 * scale * size0;
                if frozen { 1.0 } else { 10f64.powf(-3.0 * delay / (decay * rate)).min(0.98) }
            })
        });
        let impulse = (mode == r::CONVOLUTION).then(|| samples.first().and_then(|s| s.as_ref()).and_then(|b| self.found.find(b, rate as u32))).flatten();
        if let Some(impulse) = &impulse {
            self.convolver.prepare(impulse);
        }
        let used = impulse.as_ref().map_or(0, |i| ((param(params, r::LENGTH, 100.0) / 100.0).clamp(0.0, 1.0) * i.partitions as f64).ceil() as usize);
        for i in 0..len {
            let dry = [buf.l[i] as f64, buf.r[i] as f64];
            // The combs' sways are where the song's frames have them, so a copy of a track
            // plays what it does.
            let now = (ctx.frame + i as u64) as f64 / rate;
            // In through the pre-delay and the low cut.
            let mut fed = [0.0; 2];
            for side in 0..2 {
                self.pre[side].write(dry[side]);
                let x = self.pre[side].read(pre_delay(i));
                fed[side] = if cut_low { self.low_cut[side].run(x, 0) } else { x };
            }
            let mut wet = [0.0; 2];
            let mut out_dry = dry;
            if mode == r::CONVOLUTION {
                out_dry = self.convolver.delay_dry([dry[0] as f32, dry[1] as f32]).map(f64::from);
                if let Some(impulse) = &impulse {
                    let y = self.convolver.next(impulse, [fed[0] as f32, fed[1] as f32], used);
                    wet = [y[0] as f64, y[1] as f64];
                }
            } else {
                let size = 0.5 + glide.at(r::SIZE, i, 50.0) / 100.0;
                let damp = damp(i);
                let early = early_level(i);
                for side in 0..2 {
                    let s = &mut self.sides[side];
                    // The late reverb hears a little of the other side too, so it is diffuse.
                    // Frozen, nothing more goes in and the walls take nothing out.
                    let input = if frozen { 0.0 } else { (fed[side] * 0.7 + fed[1 - side] * 0.3) * 0.015 };
                    let damp = if frozen { 0.0 } else { damp };
                    let spread = if side == 0 { 0 } else { SPREAD };
                    let mut late = 0.0;
                    for (k, comb) in s.combs.iter_mut().enumerate() {
                        let phase = now * (0.07 + 0.11 * k as f64) + k as f64 * 0.37 + spread as f64 * 0.01;
                        let delay = (COMB_TUNING[k] + spread) as f64 * scale * size + sway * (TAU * phase).sin();
                        late += comb.run(input, delay, feedbacks[side][k], damp);
                    }
                    for ap in s.allpasses.iter_mut() {
                        late = ap.run(late, diffusion);
                    }
                    s.early.write(if frozen { 0.0 } else { fed[side] });
                    let mut reflections = 0.0;
                    for (t, g) in EARLY[side].iter().zip(&EARLY_GAINS) {
                        reflections += s.early.read(t / 1000.0 * rate * size) * g;
                    }
                    wet[side] = late * 3.0 + reflections * early;
                }
            }
            if cut_high {
                for (w, cut) in wet.iter_mut().zip(&mut self.high_cut) {
                    *w = cut.run(*w, 0);
                }
            }
            // The width: the sides' difference scaled.
            let (mid, diff) = ((wet[0] + wet[1]) * 0.5, (wet[0] - wet[1]) * 0.5 * width(i));
            let mix = mix(i);
            buf.l[i] = (out_dry[0] * (1.0 - mix) + (mid + diff) * mix) as f32;
            buf.r[i] = (out_dry[1] * (1.0 - mix) + (mid - diff) * mix) as f32;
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
    use super::super::dsp::SLICE;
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
        let mut reverb = Reverb::new(rate as f64);
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for frame in 0..(seconds * rate / SLICE as f32) as u64 {
            let mut buf = Block::default();
            if frame == 0 {
                (buf.l[0], buf.r[0]) = (1.0, 1.0);
            }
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
        // Measured when they were made: Wooden Room 0.52 s, Steel Plate 1.80, Concert Hall 1.92,
        // Stone Church 3.24, each with its sides apart (correlation under 0.07).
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
