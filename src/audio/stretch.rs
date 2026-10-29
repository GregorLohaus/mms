use std::f32::consts::{PI, TAU};
use std::sync::{Arc, OnceLock};

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

use super::dsp::{Block, SLICE};
use crate::audio_data::AudioBuffer;
use crate::model::StretchMode;

pub type Map<'a> = &'a dyn Fn(f64) -> f64;

pub type Slices<'a> = &'a [(f64, f64, f64)];

pub trait Stretcher: Send {
    fn reset(&mut self);
    #[allow(clippy::too_many_arguments)]
    fn render(&mut self, buf: &AudioBuffer, n0: i64, len: usize, map: Map, slices: Slices, gain: f32, out: &mut Block);
}

pub fn create(mode: StretchMode) -> Box<dyn Stretcher> {
    match mode {
        StretchMode::Off | StretchMode::Repitch => Box::new(Resampler),
        StretchMode::Beats => Box::new(Beats),
        StretchMode::Stretch => Box::new(Wsola::new()),
        StretchMode::Tonal => Box::new(Vocoder::new()),
    }
}

/// `frames` frames of `source` at `rate`, played `speed` times as fast as it is in `mode`, faded
/// in and out over a few milliseconds so it loops without a click: a file previewed at the song's
/// tempo.
pub fn render_loop(source: &AudioBuffer, rate: u32, speed: f64, frames: usize, mode: StretchMode) -> AudioBuffer {
    let mut stretcher = create(mode);
    let step = speed * source.rate as f64 / rate as f64;
    let map = |n: f64| n * step;
    let (mut left, mut right) = (vec![0.0; frames], vec![0.0; frames]);
    let mut block = Block::default();
    let mut n0 = 0;
    while n0 < frames {
        let len = SLICE.min(frames - n0);
        block.clear();
        stretcher.render(source, n0 as i64, len, &map, &[], 1.0, &mut block);
        left[n0..n0 + len].copy_from_slice(&block.l[..len]);
        right[n0..n0 + len].copy_from_slice(&block.r[..len]);
        n0 += len;
    }
    let fade = (rate as usize / 300).min(frames / 2);
    for i in 0..fade {
        let g = i as f32 / fade as f32;
        for v in [&mut left, &mut right] {
            v[i] *= g;
            v[frames - 1 - i] *= g;
        }
    }
    AudioBuffer::new(rate, left, right)
}

fn read(buf: &AudioBuffer, ch: usize, i: i64) -> f32 {
    if i < 0 || i as usize >= buf.len() {
        return 0.0;
    }
    if ch == 0 { buf.left[i as usize] } else { buf.right[i as usize] }
}

const ZEROS: usize = 16;
const TABLE_RES: usize = 512;

fn kernel_table() -> &'static Vec<f64> {
    static TABLE: OnceLock<Vec<f64>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let n = ZEROS * TABLE_RES + 2;
        (0..n)
            .map(|i| {
                let x = i as f64 / TABLE_RES as f64;
                if x >= ZEROS as f64 {
                    return 0.0;
                }
                let sinc = if x == 0.0 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) };
                let t = x / ZEROS as f64;
                let a = 0.35875 + 0.48829 * (std::f64::consts::PI * t).cos() + 0.14128 * (2.0 * std::f64::consts::PI * t).cos()
                    + 0.01168 * (3.0 * std::f64::consts::PI * t).cos();
                // Kept as clips have always read it, 32 bit.
                (sinc * a) as f32 as f64
            })
            .collect()
    })
}

fn kernel(x: f32) -> f32 {
    let table = kernel_table();
    let p = x.abs() * TABLE_RES as f32;
    let i = p as usize;
    if i + 1 >= table.len() {
        return 0.0;
    }
    let f = p - i as f32;
    table[i] as f32 + (table[i + 1] as f32 - table[i] as f32) * f
}

fn kernel64(x: f64) -> f64 {
    let table = kernel_table();
    let p = x.abs() * TABLE_RES as f64;
    let i = p as usize;
    if i + 1 >= table.len() {
        return 0.0;
    }
    table[i] + (table[i + 1] - table[i]) * (p - i as f64)
}

/// What a sound holds at `pos` (in its samples), between them, read as clips are read but in 64 bit,
/// for devices: `at` gives both sides of sample `i`. Moving `step` of its samples a sample, faster
/// than its own rate, it is lowpassed below the new Nyquist frequency, so nothing folds back.
pub fn sinc(pos: f64, step: f64, at: impl Fn(i64) -> [f64; 2]) -> [f64; 2] {
    let base = pos.floor();
    let frac = pos - base;
    let i = base as i64;
    let cutoff = (1.0 / step.max(1e-6)).min(1.0);
    if frac < 1e-9 && cutoff == 1.0 {
        return at(i);
    }
    let half = ((ZEROS as f64 / cutoff).ceil() as i64).min(64);
    let mut out = [0.0; 2];
    for k in -half + 1..=half {
        let w = kernel64((k as f64 - frac) * cutoff) * cutoff;
        if w != 0.0 {
            let [l, r] = at(i + k);
            out = [out[0] + l * w, out[1] + r * w];
        }
    }
    out
}

/// Both sides of `buf`'s frame `i`, silence where it has none.
pub fn frame(buf: &AudioBuffer, i: i64) -> [f64; 2] {
    [read(buf, 0, i) as f64, read(buf, 1, i) as f64]
}

pub fn interpolate(buf: &AudioBuffer, pos: f64, rate: f64) -> (f32, f32) {
    let base = pos.floor();
    let frac = (pos - base) as f32;
    let i = base as i64;
    if frac.abs() < 1e-6 && (rate - 1.0).abs() < 1e-9 {
        return (read(buf, 0, i), read(buf, 1, i));
    }
    let cutoff = (1.0 / rate.max(1e-6)).min(1.0) as f32;
    let half = ((ZEROS as f32 / cutoff).ceil() as i64).min(64);
    let (mut l, mut r) = (0f32, 0f32);
    for k in -half + 1..=half {
        let w = kernel((k as f32 - frac) * cutoff) * cutoff;
        if w != 0.0 {
            l += read(buf, 0, i + k) * w;
            r += read(buf, 1, i + k) * w;
        }
    }
    (l, r)
}

pub struct Resampler;

impl Stretcher for Resampler {
    fn reset(&mut self) {}

    fn render(&mut self, buf: &AudioBuffer, n0: i64, len: usize, map: Map, _slices: Slices, gain: f32, out: &mut Block) {
        let start = map(n0 as f64);
        let end = map((n0 + len as i64) as f64);
        let rate = ((end - start) / len.max(1) as f64).abs();
        for j in 0..len {
            let (l, r) = interpolate(buf, map((n0 + j as i64) as f64), rate);
            out.l[j] += l * gain;
            out.r[j] += r * gain;
        }
    }
}

pub struct Beats;

impl Stretcher for Beats {
    fn reset(&mut self) {}

    fn render(&mut self, buf: &AudioBuffer, n0: i64, len: usize, _map: Map, slices: Slices, gain: f32, out: &mut Block) {
        let fade_in = (buf.rate as f64 * 0.002).max(1.0);
        let fade_out = (buf.rate as f64 * 0.004).max(1.0);
        for j in 0..len {
            let n = (n0 + j as i64) as f64;
            let k = slices.partition_point(|s| s.0 <= n);
            if k == 0 {
                continue;
            }
            let (out_start, src_start, src_end) = slices[k - 1];
            let into = n - out_start;
            let src = src_start + into;
            if src >= src_end {
                continue;
            }
            let env = (into / fade_in).min(1.0).min((src_end - src) / fade_out).max(0.0) as f32;
            let i = src.round() as i64;
            out.l[j] += read(buf, 0, i) * gain * env;
            out.r[j] += read(buf, 1, i) * gain * env;
        }
    }
}

struct Ola {
    l: Vec<f32>,
    r: Vec<f32>,
}

impl Ola {
    fn new(size: usize) -> Self {
        Self {
            l: vec![0.0; size],
            r: vec![0.0; size],
        }
    }

    fn clear(&mut self) {
        self.l.fill(0.0);
        self.r.fill(0.0);
    }

    fn index(&self, n: i64) -> usize {
        n.rem_euclid(self.l.len() as i64) as usize
    }

    fn add(&mut self, n: i64, l: f32, r: f32) {
        let i = self.index(n);
        self.l[i] += l;
        self.r[i] += r;
    }

    fn take(&mut self, n: i64) -> (f32, f32) {
        let i = self.index(n);
        let v = (self.l[i], self.r[i]);
        self.l[i] = 0.0;
        self.r[i] = 0.0;
        v
    }
}

const WS_N: usize = 1024;
const WS_HS: i64 = 512;
const WS_TOL: i64 = 384;

pub struct Wsola {
    window: Vec<f32>,
    ola: Ola,
    next_center: i64,
    expected: i64,
    previous: Option<i64>,
}

impl Wsola {
    fn new() -> Self {
        Self {
            window: (0..WS_N).map(|i| 0.5 - 0.5 * (TAU * i as f32 / WS_N as f32).cos()).collect(),
            ola: Ola::new(WS_N * 4 + SLICE),
            next_center: 0,
            expected: i64::MIN,
            previous: None,
        }
    }

    fn mono(buf: &AudioBuffer, i: i64) -> f32 {
        read(buf, 0, i) + read(buf, 1, i)
    }

    fn choose(&self, buf: &AudioBuffer, target: i64) -> i64 {
        let Some(prev) = self.previous else { return target };
        let natural = prev + WS_HS;
        let half = WS_N as i64 / 2;
        let score = |delta: i64, step: usize| -> f32 {
            let cand = target + delta;
            let mut acc = 0f32;
            let mut i = 0;
            while i < WS_N {
                let a = Self::mono(buf, natural - half + i as i64);
                let b = Self::mono(buf, cand - half + i as i64);
                acc += a * b * self.window[i];
                i += step;
            }
            acc
        };
        let mut best = 0i64;
        let mut best_score = f32::MIN;
        let mut delta = -WS_TOL;
        while delta <= WS_TOL {
            let s = score(delta, 4);
            if s > best_score {
                best_score = s;
                best = delta;
            }
            delta += 4;
        }
        let coarse = best;
        for d in coarse - 3..=coarse + 3 {
            let s = score(d, 2);
            if s > best_score {
                best_score = s;
                best = d;
            }
        }
        target + best
    }
}

impl Stretcher for Wsola {
    fn reset(&mut self) {
        self.expected = i64::MIN;
    }

    fn render(&mut self, buf: &AudioBuffer, n0: i64, len: usize, map: Map, _slices: Slices, gain: f32, out: &mut Block) {
        let half = WS_N as i64 / 2;
        if n0 != self.expected {
            self.ola.clear();
            self.previous = None;
            self.next_center = (n0 - half).div_euclid(WS_HS) * WS_HS + WS_HS;
        }
        let end = n0 + len as i64;
        while self.next_center - half < end {
            let c = self.next_center;
            let target = map(c as f64).round() as i64;
            let chosen = self.choose(buf, target);
            for i in 0..WS_N {
                let w = self.window[i];
                let s = chosen - half + i as i64;
                self.ola.add(c - half + i as i64, read(buf, 0, s) * w, read(buf, 1, s) * w);
            }
            self.previous = Some(chosen);
            self.next_center += WS_HS;
        }
        for j in 0..len {
            let (l, r) = self.ola.take(n0 + j as i64);
            out.l[j] += l * gain;
            out.r[j] += r * gain;
        }
        self.expected = end;
    }
}

const PV_N: usize = 4096;
const PV_HS: i64 = 1024;

pub struct Vocoder {
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    scratch: Vec<Complex<f32>>,
    cur: Vec<Complex<f32>>,
    prev: Vec<Complex<f32>>,
    phase: [Vec<f32>; 2],
    energy: [f32; 2],
    mags: Vec<f32>,
    peaks: Vec<usize>,
    ola: Ola,
    next_center: i64,
    expected: i64,
    fresh: bool,
}

fn princarg(x: f32) -> f32 {
    x - TAU * ((x + PI) / TAU).floor()
}

impl Vocoder {
    fn new() -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let forward = planner.plan_fft_forward(PV_N);
        let inverse = planner.plan_fft_inverse(PV_N);
        let scratch_len = forward.get_inplace_scratch_len().max(inverse.get_inplace_scratch_len());
        Self {
            forward,
            inverse,
            window: (0..PV_N).map(|i| 0.5 - 0.5 * (TAU * i as f32 / PV_N as f32).cos()).collect(),
            scratch: vec![Complex::new(0.0, 0.0); scratch_len],
            cur: vec![Complex::new(0.0, 0.0); PV_N],
            prev: vec![Complex::new(0.0, 0.0); PV_N],
            phase: [vec![0.0; PV_N / 2 + 1], vec![0.0; PV_N / 2 + 1]],
            energy: [0.0; 2],
            mags: vec![0.0; PV_N / 2 + 1],
            peaks: Vec::with_capacity(PV_N / 2),
            ola: Ola::new(PV_N * 3 + SLICE),
            next_center: 0,
            expected: i64::MIN,
            fresh: true,
        }
    }

    fn analyse(&mut self, buf: &AudioBuffer, ch: usize, center: i64, into_prev: bool) {
        let half = PV_N as i64 / 2;
        let target = if into_prev { &mut self.prev } else { &mut self.cur };
        for (i, c) in target.iter_mut().enumerate() {
            *c = Complex::new(read(buf, ch, center - half + i as i64) * self.window[i], 0.0);
        }
        self.forward.process_with_scratch(target, &mut self.scratch);
    }

    fn frame(&mut self, buf: &AudioBuffer, ch: usize, source: i64, out_center: i64) {
        self.analyse(buf, ch, source, false);
        self.analyse(buf, ch, source - PV_HS, true);
        let bins = PV_N / 2 + 1;
        let mut energy = 0f32;
        for m in 0..bins {
            self.mags[m] = self.cur[m].norm();
            energy += self.mags[m] * self.mags[m];
        }
        let onset = energy > self.energy[ch] * 4.0 + 1e-9;
        self.energy[ch] = energy;
        let reset = self.fresh || onset;
        self.peaks.clear();
        for m in 2..bins - 2 {
            let v = self.mags[m];
            if v > self.mags[m - 1] && v >= self.mags[m + 1] && v > self.mags[m - 2] && v >= self.mags[m + 2] {
                self.peaks.push(m);
            }
        }
        let hs = PV_HS as f32;
        let phase = &mut self.phase[ch];
        if reset {
            for (p, c) in phase.iter_mut().zip(&self.cur[..bins]) {
                *p = c.arg();
            }
        } else {
            let advance = |m: usize, cur: &[Complex<f32>], prev: &[Complex<f32>], phase: &mut [f32]| {
                let omega = TAU * m as f32 / PV_N as f32;
                let delta = princarg(cur[m].arg() - prev[m].arg() - omega * hs);
                phase[m] += hs * (omega + delta / hs);
            };
            if self.peaks.is_empty() {
                for m in 0..bins {
                    advance(m, &self.cur, &self.prev, phase);
                }
            } else {
                for &p in &self.peaks {
                    advance(p, &self.cur, &self.prev, phase);
                }
                let mut k = 0;
                for m in 0..bins {
                    while k + 1 < self.peaks.len() && (self.peaks[k + 1] as i64 - m as i64).abs() < (self.peaks[k] as i64 - m as i64).abs() {
                        k += 1;
                    }
                    let p = self.peaks[k];
                    if m != p {
                        phase[m] = phase[p] + self.cur[m].arg() - self.cur[p].arg();
                    }
                }
            }
        }
        for ((c, mag), p) in self.cur[..bins].iter_mut().zip(&self.mags).zip(phase.iter()) {
            *c = Complex::from_polar(*mag, *p);
        }
        for m in 1..PV_N / 2 {
            self.cur[PV_N - m] = self.cur[m].conj();
        }
        self.inverse.process_with_scratch(&mut self.cur, &mut self.scratch);
        let norm = 1.0 / (PV_N as f32 * 1.5);
        let half = PV_N as i64 / 2;
        for i in 0..PV_N {
            let v = self.cur[i].re * self.window[i] * norm;
            let n = out_center - half + i as i64;
            if ch == 0 {
                self.ola.add(n, v, 0.0);
            } else {
                self.ola.add(n, 0.0, v);
            }
        }
    }
}

impl Stretcher for Vocoder {
    fn reset(&mut self) {
        self.expected = i64::MIN;
    }

    fn render(&mut self, buf: &AudioBuffer, n0: i64, len: usize, map: Map, _slices: Slices, gain: f32, out: &mut Block) {
        let half = PV_N as i64 / 2;
        if n0 != self.expected {
            self.ola.clear();
            self.fresh = true;
            self.energy = [0.0; 2];
            self.next_center = (n0 - half).div_euclid(PV_HS) * PV_HS + PV_HS;
        }
        let end = n0 + len as i64;
        while self.next_center - half < end {
            let c = self.next_center;
            let source = map(c as f64).round() as i64;
            self.frame(buf, 0, source, c);
            self.frame(buf, 1, source, c);
            self.fresh = false;
            self.next_center += PV_HS;
        }
        for j in 0..len {
            let (l, r) = self.ola.take(n0 + j as i64);
            out.l[j] += l * gain;
            out.r[j] += r * gain;
        }
        self.expected = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48000;

    fn sine(freq: f32, seconds: f32) -> AudioBuffer {
        let n = (RATE as f32 * seconds) as usize;
        let s: Vec<f32> = (0..n).map(|i| (TAU * freq * i as f32 / RATE as f32).sin() * 0.5).collect();
        AudioBuffer::new(RATE, s.clone(), s)
    }

    fn run_with(stretcher: &mut dyn Stretcher, buf: &AudioBuffer, speed: f64, samples: usize, slices: Slices) -> Vec<f32> {
        let map = move |n: f64| n * speed;
        let mut out = Vec::with_capacity(samples);
        let mut n = 0i64;
        while out.len() < samples {
            let mut block = Block::default();
            stretcher.render(buf, n, SLICE, &map, slices, 1.0, &mut block);
            out.extend_from_slice(&block.l[..SLICE]);
            n += SLICE as i64;
        }
        out
    }

    fn run(stretcher: &mut dyn Stretcher, buf: &AudioBuffer, speed: f64, samples: usize) -> Vec<f32> {
        run_with(stretcher, buf, speed, samples, &[])
    }

    fn frequency(signal: &[f32]) -> f32 {
        let crossings = signal.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        crossings as f32 * RATE as f32 / signal.len() as f32
    }

    fn rms(signal: &[f32]) -> f32 {
        (signal.iter().map(|x| x * x).sum::<f32>() / signal.len() as f32).sqrt()
    }

    #[test]
    fn off_mode_is_bit_exact() {
        let buf = sine(440.0, 1.0);
        let out = run(&mut Resampler, &buf, 1.0, 24000);
        assert!(out.iter().zip(&buf.left).all(|(a, b)| a == b));
    }

    #[test]
    fn repitch_changes_pitch() {
        let buf = sine(440.0, 3.0);
        let out = run(&mut Resampler, &buf, 0.5, 96000);
        let f = frequency(&out[9600..86400]);
        assert!((f - 220.0).abs() < 2.0, "{f}");
    }

    #[test]
    fn stretch_modes_keep_pitch_and_level() {
        let buf = sine(440.0, 4.0);
        for (name, mut s) in [("wsola", Box::new(Wsola::new()) as Box<dyn Stretcher>), ("tonal", Box::new(Vocoder::new()))] {
            for speed in [0.5f64, 1.5] {
                let samples = (2.0 * RATE as f64 / speed.max(1.0)) as usize;
                let out = run(s.as_mut(), &buf, speed, samples);
                let body = &out[8192..samples - 8192];
                let f = frequency(body);
                let level = rms(body);
                assert!((f - 440.0).abs() < 4.0, "{name} @ {speed}: {f} Hz");
                assert!((level - 0.3535).abs() < 0.06, "{name} @ {speed}: rms {level}");
                s.reset();
            }
        }
    }

    #[test]
    fn beats_mode_plays_slices_at_native_speed() {
        let buf = sine(440.0, 2.0);
        let slices = [(0.0, 0.0, 24000.0), (48000.0, 24000.0, 48000.0)];
        let out = run_with(&mut Beats, &buf, 0.5, 96000, &slices);
        assert!((frequency(&out[1000..23000]) - 440.0).abs() < 2.0);
        assert!(rms(&out[25000..47000]) < 1e-6);
        assert!((frequency(&out[49000..71000]) - 440.0).abs() < 2.0);
    }
}
