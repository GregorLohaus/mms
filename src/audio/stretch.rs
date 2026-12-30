use std::f32::consts::TAU;
use std::sync::OnceLock;

use rustfft::num_complex::Complex;

use super::dsp::{Block, SLICE};
use super::stft::{Overlap, Transform, find_peaks, turned};
use crate::audio_data::AudioBuffer;
use crate::model::StretchMode;

pub type Map<'a> = &'a dyn Fn(f64) -> f64;

pub type Slices<'a> = &'a [(f64, f64, f64)];

pub trait Stretcher: Send {
    fn reset(&mut self);
    #[allow(clippy::too_many_arguments)]
    fn render(&mut self, buf: &AudioBuffer, n0: i64, len: usize, map: Map, slices: Slices, gain: f32, out: &mut Block);

    /// Whether another sound given to it is gone into by itself, what it lays down lying over what
    /// it did before.
    fn blends(&self) -> bool;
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

fn kernel64(table: &[f64], x: f64) -> f64 {
    let p = x.abs() * TABLE_RES as f64;
    let i = p as usize;
    if i + 1 >= table.len() {
        return 0.0;
    }
    table[i] + (table[i + 1] - table[i]) * (p - i as f64)
}

fn rows(table: &[f64], zeros: usize) -> Vec<f64> {
    (0..=TABLE_RES)
        .flat_map(|p| {
            (0..2 * zeros).map(move |j| {
                let at = ((j as i64 + 1 - zeros as i64) * TABLE_RES as i64 - p as i64).unsigned_abs() as usize;
                if at + 1 < table.len() { table[at] } else { 0.0 }
            })
        })
        .collect()
}

/// How far `near` reaches to either side, in zero crossings.
const NEAR: usize = 8;

/// What a sound holds at `pos` (in its samples), between them, read as clips are read but in 64 bit,
/// for devices: `at` gives both sides of sample `i`, or as many channels as there are. Moving `step` of its samples a sample, faster
/// than its own rate, it is lowpassed below the new Nyquist frequency, so nothing folds back.
pub fn sinc<const N: usize>(pos: f64, step: f64, at: impl Fn(i64) -> [f64; N]) -> [f64; N] {
    between(kernel_table(), kernel_rows(), ZEROS, pos, step, at)
}

fn kernel_rows() -> &'static [f64] {
    static ROWS: OnceLock<Vec<f64>> = OnceLock::new();
    ROWS.get_or_init(|| rows(kernel_table(), ZEROS))
}

pub const WINDOW: usize = 2 * ZEROS;

pub fn sinc_window(window: &[f64; WINDOW], frac: f64) -> f64 {
    let rows = kernel_rows();
    let q = frac * TABLE_RES as f64;
    let p = (q as usize).min(TABLE_RES - 1);
    let t = q - p as f64;
    let a: &[f64; WINDOW] = rows[p * WINDOW..][..WINDOW].try_into().unwrap();
    let b: &[f64; WINDOW] = rows[(p + 1) * WINDOW..][..WINDOW].try_into().unwrap();
    let mut sum = [0.0; 4];
    for j in (0..WINDOW).step_by(4) {
        for l in 0..4 {
            sum[l] += window[j + l] * (a[j + l] + (b[j + l] - a[j + l]) * t);
        }
    }
    (sum[0] + sum[1]) + (sum[2] + sum[3])
}

/// `sinc`, reaching half as far to either side, in half the time: for grains, whose fading over one
/// another is louder than what that lets by.
pub fn near(pos: f64, step: f64, at: impl Fn(i64) -> [f64; 2]) -> [f64; 2] {
    static TABLE: OnceLock<(Vec<f64>, Vec<f64>)> = OnceLock::new();
    let (table, rows) = TABLE.get_or_init(|| {
        let window = |t: f64| 0.42 + 0.5 * (std::f64::consts::PI * t).cos() + 0.08 * (2.0 * std::f64::consts::PI * t).cos();
        let sinc = |x: f64| if x == 0.0 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) };
        let table: Vec<f64> = (0..NEAR * TABLE_RES + 2).map(|i| i as f64 / TABLE_RES as f64).map(|x| if x < NEAR as f64 { sinc(x) * window(x / NEAR as f64) } else { 0.0 }).collect();
        let rows = rows(&table, NEAR);
        (table, rows)
    });
    between(table, rows, NEAR, pos, step, at)
}

/// What a sound holds at `pos` through the kernel in `table`, `zeros` zero crossings to either side.
fn between<const N: usize>(table: &[f64], rows: &[f64], zeros: usize, pos: f64, step: f64, at: impl Fn(i64) -> [f64; N]) -> [f64; N] {
    let base = pos.floor();
    let frac = pos - base;
    let i = base as i64;
    let cutoff = (1.0 / step.max(1e-6)).min(1.0);
    if cutoff == 1.0 {
        if frac < 1e-9 {
            return at(i);
        }
        let q = frac * TABLE_RES as f64;
        let p = (q as usize).min(TABLE_RES - 1);
        let t = q - p as f64;
        let width = 2 * zeros;
        let (a, b) = (&rows[p * width..][..width], &rows[(p + 1) * width..][..width]);
        let mut out = [0.0; N];
        for (j, (a, b)) in a.iter().zip(b).enumerate() {
            let w = a + (b - a) * t;
            for (out, x) in out.iter_mut().zip(at(i + j as i64 + 1 - zeros as i64)) {
                *out += x * w;
            }
        }
        return out;
    }
    let half = ((zeros as f64 / cutoff).ceil() as i64).min(64);
    let mut out = [0.0; N];
    for k in -half + 1..=half {
        let w = kernel64(table, (k as f64 - frac) * cutoff) * cutoff;
        if w != 0.0 {
            for (out, x) in out.iter_mut().zip(at(i + k)) {
                *out += x * w;
            }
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

/// The map a clip is stretched by, held to the pace it was recorded at around each of its onsets.
/// `anchors` are the onsets, each where it is heard and (in its second place) where it is in the
/// file, as `Beats` slices are given. Within `reach` either side of an onset as heard, the file is
/// read at its own pace, so every frame or grain that takes in the onset takes it from the same
/// place and it comes out whole, once, where it belongs; between onsets the map makes up for it,
/// stretching the steady part between them more (or squeezing it more) and meeting the clip's own
/// map again at the next onset. The map stays rising everywhere: an onset holds less than `reach`
/// when they are close or the stretch is strong.
struct Locked<'a> {
    map: Map<'a>,
    anchors: Slices<'a>,
    reach: f64,
}

impl Locked<'_> {
    /// How far either side of anchor `i` the file is read at its own pace.
    fn hold(&self, i: usize) -> f64 {
        let o = self.anchors[i].0;
        let before = if i > 0 { o - self.anchors[i - 1].0 } else { f64::INFINITY };
        let after = self.anchors.get(i + 1).map_or(f64::INFINITY, |a| a.0 - o);
        let reach = self.reach;
        // Below the file's own pace the steady parts are stretched further, so the hold is kept to
        // well under what lies between onsets at that pace.
        reach.min(0.4 * before.min(after) * self.pace(o).min(1.0)).max(0.0)
    }

    /// The clip's own pace about `o`: file samples a sample.
    fn pace(&self, o: f64) -> f64 {
        (((self.map)(o + self.reach) - (self.map)(o - self.reach)) / (2.0 * self.reach)).max(1e-3)
    }

    /// Where anchor `i` reads at `o`, as heard, while it holds: at the file's own pace from it.
    fn held(&self, i: usize, o: f64) -> f64 {
        let at = self.anchors[i].0;
        (self.map)(at) + (o - at)
    }

    fn at(&self, o: f64) -> f64 {
        if self.anchors.is_empty() {
            return (self.map)(o);
        }
        let i = self.anchors.partition_point(|a| a.0 <= o);
        let prev = i.checked_sub(1).map(|p| (p, self.hold(p)));
        let next = (i < self.anchors.len()).then(|| (i, self.hold(i)));
        if let Some((p, w)) = prev
            && o <= self.anchors[p].0 + w
        {
            return self.held(p, o);
        }
        if let Some((n, w)) = next
            && o >= self.anchors[n].0 - w
        {
            return self.held(n, o);
        }
        // Between holds, how far off the clip's map the read is moves evenly from where the last
        // hold left it to where the next takes it up; before the first and after the last it goes
        // back to nothing, slowly enough to take at most half the pace.
        let off = |x: f64, k: usize| self.held(k, x) - (self.map)(x);
        let a = prev.map(|(p, w)| (self.anchors[p].0 + w, off(self.anchors[p].0 + w, p)));
        let b = next.map(|(n, w)| (self.anchors[n].0 - w, off(self.anchors[n].0 - w, n)));
        let ramp = |(x, off): (f64, f64)| (2.0 * self.reach).max(2.0 * off.abs() / self.pace(x));
        let (a, b) = match (a, b) {
            (Some(a), Some(b)) => (a, b),
            (Some(a), None) => (a, (a.0 + ramp(a), 0.0)),
            (None, Some(b)) => ((b.0 - ramp(b), 0.0), b),
            (None, None) => return (self.map)(o),
        };
        let t = ((o - a.0) / (b.0 - a.0).max(1e-9)).clamp(0.0, 1.0);
        (self.map)(o) + a.1 + (b.1 - a.1) * t
    }
}

pub struct Resampler;

impl Stretcher for Resampler {
    fn blends(&self) -> bool {
        false
    }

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
    fn blends(&self) -> bool {
        false
    }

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

const WS_N: usize = 1024;
const WS_HS: i64 = 512;
const WS_TOL: i64 = 384;
/// How far either side of an onset a grain is read at the file's own pace: every grain that takes
/// the onset in, wherever its search lands it.
const WS_REACH: f64 = (WS_N / 2) as f64 + WS_TOL as f64;

pub struct Wsola {
    window: Vec<f32>,
    ola: Overlap,
    next_center: i64,
    expected: i64,
    previous: Option<i64>,
}

impl Wsola {
    fn new() -> Self {
        Self {
            window: (0..WS_N).map(|i| 0.5 - 0.5 * (TAU * i as f32 / WS_N as f32).cos()).collect(),
            ola: Overlap::new(WS_N * 4 + SLICE),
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
        fit(prev + WS_HS, target, WS_TOL, &self.window, false, |i| Self::mono(buf, i)) as i64
    }
}

/// Where within `reach` of `target` a sound goes on most as it does at `natural`, for a grain taken
/// there to follow one that would have gone on at `natural` without a seam: the two are compared
/// over `window`, weighted by it, about their middles. The louder of two as like is taken, and a
/// whole sample, unless they are compared `even`ly: then only how like they are counts, the nearer
/// to `target` of two as like, and between samples too.
pub fn fit(natural: i64, target: i64, reach: i64, window: &[f32], even: bool, at: impl Fn(i64) -> f32) -> f64 {
    let half = window.len() as i64 / 2;
    let score = |delta: i64, step: usize| -> f32 {
        let cand = target + delta;
        let (mut acc, mut all) = (0f32, 1e-9f32);
        let mut i = 0;
        while i < window.len() {
            let a = at(natural - half + i as i64);
            let b = at(cand - half + i as i64);
            acc += a * b * window[i];
            if even {
                all += b * b * window[i];
            }
            i += step;
        }
        if even { acc / all.sqrt() } else { acc }
    };
    let mut best = 0i64;
    let mut best_score = f32::MIN;
    let mut delta = -reach;
    while delta <= reach {
        let s = score(delta, 4) * if even { 1.0 - 0.1 * (delta as f32 / reach.max(1) as f32).powi(2) } else { 1.0 };
        if s > best_score {
            best_score = s;
            best = delta;
        }
        delta += 4;
    }
    let coarse = best;
    if even {
        best_score = f32::MIN;
    }
    for d in coarse - 3..=coarse + 3 {
        let s = score(d, 2);
        if s > best_score {
            best_score = s;
            best = d;
        }
    }
    let part = if even {
        let (p, c, q) = (score(best - 1, 1), score(best, 1), score(best + 1, 1));
        let bend = p - 2.0 * c + q;
        if bend < 0.0 { (0.5 * (p - q) / bend).clamp(-0.5, 0.5) } else { 0.0 }
    } else {
        0.0
    };
    (target + best) as f64 + part as f64
}

impl Stretcher for Wsola {
    fn blends(&self) -> bool {
        true
    }

    fn reset(&mut self) {
        self.expected = i64::MIN;
    }

    fn render(&mut self, buf: &AudioBuffer, n0: i64, len: usize, map: Map, slices: Slices, gain: f32, out: &mut Block) {
        let half = WS_N as i64 / 2;
        if n0 != self.expected {
            self.ola.clear();
            self.previous = None;
            self.next_center = (n0 - half).div_euclid(WS_HS) * WS_HS + WS_HS;
        }
        let locked = Locked { map, anchors: slices, reach: WS_REACH };
        let end = n0 + len as i64;
        while self.next_center - half < end {
            let c = self.next_center;
            let at = locked.at(c as f64);
            let target = at.round() as i64;
            // Held around an onset, the grains are the file as it is, so the onset is where it was.
            let held = !slices.is_empty() && (at - locked.at((c - WS_HS) as f64) - WS_HS as f64).abs() < 1e-6;
            let chosen = if held { target } else { self.choose(buf, target) };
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
/// How far either side of an onset frames are read at the file's own pace: every frame that takes
/// the onset in.
const PV_REACH: f64 = (PV_N / 2) as f64;

pub struct Vocoder {
    transform: Transform,
    cur: Vec<Complex<f32>>,
    prev: Vec<Complex<f32>>,
    phase: [Vec<f32>; 2],
    energy: [f32; 2],
    mags: Vec<f32>,
    peaks: Vec<usize>,
    ola: Overlap,
    next_center: i64,
    expected: i64,
    fresh: bool,
}

impl Vocoder {
    fn new() -> Self {
        Self {
            transform: Transform::new(PV_N),
            cur: vec![Complex::new(0.0, 0.0); PV_N],
            prev: vec![Complex::new(0.0, 0.0); PV_N],
            phase: [vec![0.0; PV_N / 2 + 1], vec![0.0; PV_N / 2 + 1]],
            energy: [0.0; 2],
            mags: vec![0.0; PV_N / 2 + 1],
            peaks: Vec::with_capacity(PV_N / 2),
            ola: Overlap::new(PV_N * 3 + SLICE),
            next_center: 0,
            expected: i64::MIN,
            fresh: true,
        }
    }

    fn analyse(&mut self, buf: &AudioBuffer, ch: usize, center: i64, into_prev: bool) {
        let half = PV_N as i64 / 2;
        let target = if into_prev { &mut self.prev } else { &mut self.cur };
        for (i, c) in target.iter_mut().enumerate() {
            *c = Complex::new(read(buf, ch, center - half + i as i64) * self.transform.window[i], 0.0);
        }
        self.transform.forward(target);
    }

    /// One frame of `ch`, read around `source` and written around `out_center`; `held` where the
    /// file plays at its own pace there, so the frame is the file as it is, phases and all.
    fn frame(&mut self, buf: &AudioBuffer, ch: usize, source: i64, out_center: i64, held: bool) {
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
        find_peaks(&self.mags, 2, &mut self.peaks);
        let phase = &mut self.phase[ch];
        if reset {
            for (p, c) in phase.iter_mut().zip(&self.cur[..bins]) {
                *p = c.arg();
            }
        } else {
            // Held at the file's own pace around an onset, what the onset brings (a bin at least
            // twice as strong as a hop before) takes the file's own phase, so it adds up to the
            // onset where it was; what was sounding already goes on as it went.
            let advance = |m: usize, cur: &[Complex<f32>], prev: &[Complex<f32>], phase: &mut [f32]| {
                if held && cur[m].norm_sqr() > 4.0 * prev[m].norm_sqr() {
                    phase[m] = cur[m].arg();
                    return;
                }
                phase[m] += turned(m, prev[m], cur[m], PV_N, PV_HS as usize);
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
        self.transform.inverse(&mut self.cur);
        let norm = 1.0 / (PV_N as f32 * 1.5);
        let half = PV_N as i64 / 2;
        for i in 0..PV_N {
            let v = self.cur[i].re * self.transform.window[i] * norm;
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
    fn blends(&self) -> bool {
        true
    }

    fn reset(&mut self) {
        self.expected = i64::MIN;
    }

    fn render(&mut self, buf: &AudioBuffer, n0: i64, len: usize, map: Map, slices: Slices, gain: f32, out: &mut Block) {
        let half = PV_N as i64 / 2;
        if n0 != self.expected {
            self.ola.clear();
            self.fresh = true;
            self.energy = [0.0; 2];
            self.next_center = (n0 - half).div_euclid(PV_HS) * PV_HS + PV_HS;
        }
        let locked = Locked { map, anchors: slices, reach: PV_REACH };
        let end = n0 + len as i64;
        while self.next_center - half < end {
            let c = self.next_center;
            let at = locked.at(c as f64);
            let source = at.round() as i64;
            let held = !slices.is_empty() && (at - locked.at((c - PV_HS) as f64) - PV_HS as f64).abs() < 1e-6;
            self.frame(buf, 0, source, c, held);
            self.frame(buf, 1, source, c, held);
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
    use rustfft::FftPlanner;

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

    /// A 5 ms burst of noise every `every` samples, and where each starts.
    fn hits(seconds: f64, every: usize) -> (Vec<f32>, Vec<usize>) {
        let n = (RATE as f64 * seconds) as usize;
        let (mut x, mut at, mut state) = (vec![0f32; n], Vec::new(), 12345u32);
        let mut t = every / 2;
        while t + 2000 < n {
            at.push(t);
            for k in 0..480 {
                x[t + k] += 0.8 * crate::audio::dsp::white(&mut state) as f32 * (-(k as f32) / 48.0).exp();
            }
            t += every;
        }
        (x, at)
    }

    /// Twenty partials on 220 Hz, each as loud as a saw's.
    fn tone(seconds: f64) -> Vec<f32> {
        (0..(RATE as f64 * seconds) as usize)
            .map(|i| ((1..=20).map(|k| (std::f64::consts::TAU * 220.0 * k as f64 * i as f64 / RATE as f64).sin() / k as f64).sum::<f64>() * 0.4) as f32)
            .collect()
    }

    /// Onsets at `at` in the file, each where a stretch at `speed` plays it.
    fn onsets(at: &[usize], speed: f64) -> Vec<(f64, f64, f64)> {
        at.iter().map(|&t| (t as f64 / speed, t as f64, t as f64)).collect()
    }

    /// How each hit comes out: the mean span holding the middle 90% of its energy in ms, and the
    /// share of its energy arriving more than a millisecond before it should.
    fn spread(out: &[f32], at: &[usize], speed: f64) -> (f64, f64) {
        let (mut span, mut early, mut count) = (0.0, 0.0, 0.0);
        for &t in at {
            let pos = (t as f64 / speed) as i64;
            if pos < 4096 || pos as usize + 6000 >= out.len() {
                continue;
            }
            let e: Vec<f64> = (pos - 4096..pos + 6000).map(|i| (out[i as usize] as f64).powi(2)).collect();
            let total: f64 = e.iter().sum();
            let (mut acc, mut lo, mut hi) = (0.0, 0, 0);
            for (i, v) in e.iter().enumerate() {
                acc += v;
                if acc < 0.05 * total {
                    lo = i;
                }
                if acc < 0.95 * total {
                    hi = i;
                }
            }
            span += (hi - lo) as f64 / RATE as f64 * 1000.0;
            early += e[..4096 - 48].iter().sum::<f64>() / total;
            count += 1.0;
        }
        (span / count, early / count)
    }

    /// Hits stretched by Stretch and Tonal come out whole, once and where they belong, because the
    /// file is read at its own pace around each onset. Read at the clip's pace throughout (before),
    /// a 5 ms hit spread over 8.8 ms (Stretch) and 30 ms (Tonal) at half speed, 6.8 ms (Tonal) at
    /// 1.5, with 40 to 66% of its energy arriving early (Tonal at 1.25: 21%, a pre-echo 6.7 dB down);
    /// now 1.5 ms, the hit's own length, with nothing early, at every speed.
    #[test]
    fn hits_stay_whole_when_stretched() {
        let (x, at) = hits(6.0, 12000);
        let buf = AudioBuffer::new(RATE, x.clone(), x);
        for (name, make) in [("stretch", StretchMode::Stretch), ("tonal", StretchMode::Tonal)] {
            for speed in [0.5f64, 0.8, 1.25, 1.5] {
                let samples = (4.0 * RATE as f64 / speed.max(1.0)) as usize;
                let out = run_with(create(make).as_mut(), &buf, speed, samples, &onsets(&at, speed));
                let (span, early) = spread(&out, &at, speed);
                assert!(span < 2.0, "{name} @ {speed}: hits spread over {span:.2} ms");
                assert!(early < 1e-6, "{name} @ {speed}: {:.1}% of a hit arrives early", early * 100.0);
            }
        }
    }

    /// Over a steady tone, Tonal takes from an onset only what it brings: the tone goes on as it
    /// went, as pure (its partials 80 dB over anything else, as without onsets) and in tune.
    #[test]
    fn a_steady_tone_goes_on_through_onsets() {
        let x = tone(8.0);
        let buf = AudioBuffer::new(RATE, x.clone(), x);
        let at: Vec<usize> = (1..40).map(|k| k * 12000).collect();
        for speed in [0.5f64, 0.8, 1.25, 1.5] {
            let samples = (6.0 * RATE as f64 / speed.max(1.0)) as usize;
            let out = run_with(&mut Vocoder::new(), &buf, speed, samples, &onsets(&at, speed));
            let off = crate::audio::measure::db(crate::audio::measure::folded(&out[16384..], 220.0, RATE as f32));
            assert!(off < -75.0, "@ {speed}: {off:.1} dB beside the partials");
            let cents = 1200.0 * (peak(&out[16384..], 220.0) / 220.0).log2();
            assert!(cents.abs() < 1.0, "@ {speed}: {cents:+.2} ct");
        }
    }

    /// Hits over a tone keep their place too: heard above the tone (over 8 kHz), Tonal's spread over
    /// 30 ms at half speed and 8.8 ms at 0.8 (a quarter to 40% of each early), Stretch's over 20 and
    /// 7.7 ms (half early); now 1.6 ms with 0.5% early (Tonal), 2.2 and 4 ms with 4 and 10% (Stretch),
    /// and the tone between the hits is as clean as it was.
    #[test]
    fn hits_over_a_tone_stay_whole() {
        let (h, at) = hits(8.0, 24000);
        let x: Vec<f32> = tone(8.0).iter().zip(&h).map(|(a, b)| a + b).collect();
        let buf = AudioBuffer::new(RATE, x.clone(), x);
        for (name, make, most, most_early) in [("stretch", StretchMode::Stretch, 5.0, 0.2), ("tonal", StretchMode::Tonal, 2.0, 0.02)] {
            for speed in [0.5, 0.8] {
                let out = run_with(create(make).as_mut(), &buf, speed, 7 * RATE as usize, &onsets(&at, speed));
                let (span, early) = spread(&highpass(&out, 8000.0), &at, speed);
                assert!(span < most, "{name} @ {speed}: hits spread over {span:.2} ms");
                assert!(early < most_early, "{name} @ {speed}: {:.1}% of a hit arrives early", early * 100.0);
            }
        }
    }

    /// The map held around onsets keeps rising however close they are and however far it stretches,
    /// and plays each onset where the clip's own map does.
    #[test]
    fn the_held_map_keeps_rising() {
        for speed in [0.25, 0.5, 1.0, 2.0, 4.0] {
            for every in [600.0, 3000.0, 12000.0] {
                let map = move |n: f64| n * speed;
                let anchors: Vec<(f64, f64, f64)> = (1..30).map(|k| k as f64 * every / speed).map(|o| (o, o * speed, o * speed)).collect();
                let locked = Locked { map: &map, anchors: &anchors, reach: PV_REACH };
                let mut last = f64::NEG_INFINITY;
                for o in (0..(32.0 * every / speed) as i64).step_by(7) {
                    let at = locked.at(o as f64);
                    assert!(at > last, "speed {speed}, every {every}: falls at {o}");
                    last = at;
                }
                for a in &anchors {
                    assert!((locked.at(a.0) - a.1).abs() < 1e-6);
                }
            }
        }
    }

    /// The frequency of the strongest partial near `near` in the middle of `x`: a long FFT's peak,
    /// between bins by a parabola through the log magnitudes.
    fn peak(x: &[f32], near: f64) -> f64 {
        let n = 32768;
        let mid = x.len() / 2 - n / 2;
        let mut s: Vec<Complex<f32>> = (0..n).map(|i| Complex::new(x[mid + i] * (0.5 - 0.5 * (TAU * i as f32 / n as f32).cos()), 0.0)).collect();
        FftPlanner::<f32>::new().plan_fft_forward(n).process(&mut s);
        let c = (near * n as f64 / RATE as f64) as usize;
        let k = (c - 20..c + 20).max_by(|a, b| s[*a].norm().total_cmp(&s[*b].norm())).unwrap();
        let (a, b, g) = (s[k - 1].norm().ln() as f64, s[k].norm().ln() as f64, s[k + 1].norm().ln() as f64);
        (k as f64 + 0.5 * (a - g) / (a - 2.0 * b + g)) * RATE as f64 / n as f64
    }

    /// Above `hz` only: two 2nd-order Butterworth high-passes.
    fn highpass(x: &[f32], hz: f64) -> Vec<f32> {
        let w = std::f64::consts::TAU * hz / RATE as f64;
        let (c, a) = (w.cos(), w.sin() / std::f64::consts::SQRT_2);
        let a0 = 1.0 + a;
        let (b0, b1, a1, a2) = ((1.0 + c) / 2.0 / a0, -(1.0 + c) / a0, -2.0 * c / a0, (1.0 - a) / a0);
        let mut y: Vec<f64> = x.iter().map(|v| *v as f64).collect();
        for _ in 0..2 {
            let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
            for v in y.iter_mut() {
                let x0 = *v;
                let out = b0 * x0 + b1 * x1 + b0 * x2 - a1 * y1 - a2 * y2;
                (x2, x1, y2, y1) = (x1, x0, y1, out);
                *v = out;
            }
        }
        y.iter().map(|v| *v as f32).collect()
    }
}
