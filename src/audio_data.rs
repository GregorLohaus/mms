use std::io::Read;
use std::path::Path;
use std::process::Stdio;

use rustfft::FftPlanner;
use rustfft::num_complex::Complex;

const BUCKETS: [usize; 6] = [16, 64, 256, 1024, 4096, 16384];

pub struct Level {
    pub bucket: usize,
    pub min: Vec<f32>,
    pub max: Vec<f32>,
}

pub struct AudioBuffer {
    pub rate: u32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    pub levels: Vec<Level>,
    /// Running energy totals of the bass, mids and highs, one entry per BAND_BLOCK samples.
    bands: Vec<[f64; 3]>,
}

const BAND_BLOCK: usize = 64;

/// Splits the mix at 250 Hz and 2.5 kHz with one-pole filters and sums each band's energy per block.
fn band_energy(rate: u32, left: &[f32], right: &[f32]) -> Vec<[f64; 3]> {
    let pole = |hz: f32| 1.0 - (-std::f32::consts::TAU * hz / rate.max(1) as f32).exp();
    let (a_low, a_high) = (pole(250.0), pole(2500.0));
    let (mut low, mut below_high) = (0f32, 0f32);
    let mut totals = Vec::with_capacity(left.len() / BAND_BLOCK + 2);
    let mut sum = [0f64; 3];
    totals.push(sum);
    for (i, (l, r)) in left.iter().zip(right).enumerate() {
        let x = (l + r) * 0.5;
        low += a_low * (x - low);
        below_high += a_high * (x - below_high);
        let (mid, high) = (below_high - low, x - below_high);
        sum[0] += (low * low) as f64;
        sum[1] += (mid * mid) as f64;
        sum[2] += (high * high) as f64;
        if (i + 1) % BAND_BLOCK == 0 || i + 1 == left.len() {
            totals.push(sum);
        }
    }
    totals
}

impl AudioBuffer {
    pub fn new(rate: u32, left: Vec<f32>, right: Vec<f32>) -> Self {
        let mut levels: Vec<Level> = Vec::new();
        for &bucket in &BUCKETS {
            let level = match levels.last() {
                None => {
                    let n = left.len().div_ceil(bucket);
                    let mut min = vec![0f32; n];
                    let mut max = vec![0f32; n];
                    for i in 0..n {
                        let a = i * bucket;
                        let b = (a + bucket).min(left.len());
                        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
                        for s in a..b {
                            lo = lo.min(left[s]).min(right[s]);
                            hi = hi.max(left[s]).max(right[s]);
                        }
                        min[i] = lo;
                        max[i] = hi;
                    }
                    Level { bucket, min, max }
                }
                Some(prev) => {
                    let factor = bucket / prev.bucket;
                    let n = prev.min.len().div_ceil(factor);
                    let min = (0..n).map(|i| prev.min[i * factor..((i + 1) * factor).min(prev.min.len())].iter().copied().fold(f32::MAX, f32::min)).collect();
                    let max = (0..n).map(|i| prev.max[i * factor..((i + 1) * factor).min(prev.max.len())].iter().copied().fold(f32::MIN, f32::max)).collect();
                    Level { bucket, min, max }
                }
            };
            levels.push(level);
        }
        let bands = band_energy(rate, &left, &right);
        Self { rate, left, right, levels, bands }
    }

    /// Sound that is only heard, never drawn: without the outlines and energies for that.
    pub fn bare(rate: u32, left: Vec<f32>, right: Vec<f32>) -> Self {
        Self { rate, left, right, levels: Vec::new(), bands: Vec::new() }
    }

    /// Mean energy of the bass, mids and highs between two sample positions; of two blocks at least,
    /// so that it changes evenly from one sample to the next.
    pub fn bands(&self, from: f64, to: f64) -> Option<[f32; 3]> {
        let last = self.bands.len().checked_sub(1)?;
        let len = self.len() as f64;
        if from >= len || to < 0.0 {
            return None;
        }
        let wider = ((2 * BAND_BLOCK) as f64 - (to - from)).max(0.0) * 0.5;
        let (a, b) = ((from - wider).max(0.0), (to + wider).min(len));
        // The totals up to a sample, evenly through its block.
        let total = |at: f64| {
            let i = (at as usize / BAND_BLOCK).min(last);
            let (next, start) = ((i + 1).min(last), i * BAND_BLOCK);
            let share = (at - start as f64) / (len - start as f64).clamp(1.0, BAND_BLOCK as f64);
            [0, 1, 2].map(|k| self.bands[i][k] + (self.bands[next][k] - self.bands[i][k]) * share)
        };
        let (before, after) = (total(a), total(b));
        (b > a).then(|| [0, 1, 2].map(|k| ((after[k] - before[k]) / (b - a)) as f32))
    }

    pub fn len(&self) -> usize {
        self.left.len()
    }

    pub fn duration(&self) -> f64 {
        self.len() as f64 / self.rate as f64
    }

    pub fn range(&self, from: f64, to: f64) -> Option<[f32; 2]> {
        let a = from.floor().max(0.0) as usize;
        let b = (to.ceil().max(0.0) as usize).min(self.len());
        if a >= b {
            return None;
        }
        let span = b - a;
        let level = self.levels.iter().rev().find(|l| l.bucket * 4 <= span);
        match level {
            None => {
                let (mut lo, mut hi) = (f32::MAX, f32::MIN);
                for s in a..b {
                    lo = lo.min(self.left[s]).min(self.right[s]);
                    hi = hi.max(self.left[s]).max(self.right[s]);
                }
                Some([lo, hi])
            }
            Some(l) => {
                let i0 = a / l.bucket;
                let i1 = b.div_ceil(l.bucket).min(l.min.len());
                let lo = l.min[i0..i1].iter().copied().fold(f32::MAX, f32::min);
                let hi = l.max[i0..i1].iter().copied().fold(f32::MIN, f32::max);
                Some([lo, hi])
            }
        }
    }

    pub fn sample(&self, index: usize) -> f32 {
        if index < self.len() { (self.left[index] + self.right[index]) * 0.5 } else { 0.0 }
    }
}

pub fn decode(path: &Path, rate: u32) -> Result<AudioBuffer, String> {
    // soxr resamples best, but not every ffmpeg build ships it (Homebrew's doesn't), so fall back to ffmpeg's own.
    match decode_with(path, rate, &format!("aresample={rate}:resampler=soxr:precision=33:dither_method=none")) {
        Err(e) if e.contains("resampling engine is unavailable") => decode_with(path, rate, &format!("aresample={rate}:filter_size=64:phase_shift=10:cutoff=0.97:dither_method=none")),
        decoded => decoded,
    }
}

fn decode_with(path: &Path, rate: u32, resample: &str) -> Result<AudioBuffer, String> {
    let mut command = crate::platform::command("ffmpeg");
    command.args(["-v", "error", "-nostdin"]);
    crate::ffmpeg::input(&mut command, path)?;
    let mut child = command
        .args(["-vn", "-ac", "2", "-af", resample, "-f", "f32le", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()
        .ok_or("no ffmpeg output")?
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if bytes.is_empty() {
        let err = String::from_utf8_lossy(&output.stderr);
        if err.contains("resampling engine is unavailable") {
            return Err(err.into_owned());
        }
        return Err(err.lines().last().unwrap_or("no audio stream").to_string());
    }
    let frames = bytes.len() / 8;
    let mut left = Vec::with_capacity(frames);
    let mut right = Vec::with_capacity(frames);
    for frame in bytes.chunks_exact(8) {
        left.push(f32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]));
        right.push(f32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]));
    }
    Ok(AudioBuffer::new(rate, left, right))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Band {
    #[default]
    Full,
    Low,
    Mid,
    High,
}

impl Band {
    pub const ALL: [Band; 4] = [Band::Full, Band::Low, Band::Mid, Band::High];

    pub fn label(self) -> &'static str {
        match self {
            Band::Full => "Full",
            Band::Low => "Low (kick)",
            Band::Mid => "Mid (snare)",
            Band::High => "High (hats)",
        }
    }

    /// Its name alone.
    pub fn name(self) -> &'static str {
        match self {
            Band::Full => "Full",
            Band::Low => "Low",
            Band::Mid => "Mid",
            Band::High => "High",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Band::Full => "full",
            Band::Low => "low",
            Band::Mid => "mid",
            Band::High => "high",
        }
    }

    /// From where to where it goes, in Hz.
    pub fn range(self) -> (f32, f32) {
        match self {
            Band::Full => (0.0, f32::MAX),
            Band::Low => (30.0, 150.0),
            Band::Mid => (150.0, 2000.0),
            Band::High => (2000.0, f32::MAX),
        }
    }
}

pub struct OnsetCurves {
    rate: u32,
    flux: [Vec<f32>; 4],
}

const ONSET_N: usize = 1024;
const ONSET_HOP: usize = 256;

pub fn onset_curves(buffer: &AudioBuffer) -> OnsetCurves {
    let len = buffer.len();
    let mut flux: [Vec<f32>; 4] = Default::default();
    if len < ONSET_N * 2 {
        return OnsetCurves { rate: buffer.rate, flux };
    }
    let fft = FftPlanner::<f32>::new().plan_fft_forward(ONSET_N);
    let window: Vec<f32> = (0..ONSET_N).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / ONSET_N as f32).cos()).collect();
    let hz = buffer.rate as f32 / ONSET_N as f32;
    let bands: Vec<(usize, usize)> = Band::ALL
        .iter()
        .map(|b| {
            let (lo, hi) = b.range();
            ((lo / hz).floor() as usize, ((hi / hz).ceil() as usize).min(ONSET_N / 2))
        })
        .collect();
    let mut prev = vec![0f32; ONSET_N / 2];
    let mut energies = Vec::new();
    let mut frame = vec![Complex::new(0f32, 0f32); ONSET_N];
    let mut start = 0;
    while start + ONSET_N <= len {
        let mut energy = 0f32;
        for (i, c) in frame.iter_mut().enumerate() {
            let x = buffer.sample(start + i);
            energy += x * x;
            *c = Complex::new(x * window[i], 0.0);
        }
        fft.process(&mut frame);
        let mut rise = vec![0f32; ONSET_N / 2];
        for (bin, p) in prev.iter_mut().enumerate() {
            let mag = (1.0 + 10.0 * frame[bin].norm()).ln();
            rise[bin] = (mag - *p).max(0.0);
            *p = mag;
        }
        for (k, (lo, hi)) in bands.iter().enumerate() {
            flux[k].push(rise[*lo..(*hi).max(*lo)].iter().sum());
        }
        energies.push(energy);
        start += ONSET_HOP;
    }
    let loudest = energies.iter().copied().fold(0f32, f32::max);
    for curve in &mut flux {
        for (f, e) in curve.iter_mut().zip(&energies) {
            if *e < loudest * 1e-4 {
                *f = 0.0;
            }
        }
        let peak = curve.iter().copied().fold(0f32, f32::max);
        if peak > 0.0 {
            for f in curve.iter_mut() {
                *f /= peak;
            }
        }
    }
    OnsetCurves { rate: buffer.rate, flux }
}

pub fn pick_onsets(curves: &OnsetCurves, buffer: &AudioBuffer, band: Band, sensitivity: f32, min_gap: f64) -> Vec<f64> {
    let flux = &curves.flux[Band::ALL.iter().position(|b| *b == band).unwrap_or(0)];
    let len = buffer.len();
    let strictness = 1.0 - sensitivity.clamp(0.0, 1.0);
    let min_gap = (min_gap * curves.rate as f64 / ONSET_HOP as f64).ceil().max(1.0) as usize;
    let mut onsets: Vec<usize> = Vec::new();
    for i in 1..flux.len().saturating_sub(1) {
        let lo = i.saturating_sub(10);
        let hi = (i + 10).min(flux.len());
        let mut local: Vec<f32> = flux[lo..hi].to_vec();
        local.sort_by(f32::total_cmp);
        let median = local[local.len() / 2];
        let mean = flux[lo..hi].iter().sum::<f32>() / (hi - lo) as f32;
        let threshold = median + 1.2 * strictness * mean + 0.1 * strictness;
        let is_peak = flux[i] >= flux[i - 1] && flux[i] > flux[i + 1] && flux[i] > threshold && flux[i] > 0.0;
        if is_peak && onsets.last().is_none_or(|&last| i - last >= min_gap) {
            onsets.push(i);
        }
    }
    let energy = |a: usize, b: usize| -> f32 { (a..b.min(len)).map(|s| buffer.sample(s).powi(2)).sum() };
    onsets
        .into_iter()
        .map(|i| {
            let center = i * ONSET_HOP + ONSET_N / 2;
            let from = center.saturating_sub(ONSET_N);
            let to = (center + ONSET_N / 2).min(len);
            let step = 32;
            let mut best = center;
            let mut best_rise = f32::MIN;
            let mut s = from + step;
            while s + step <= to {
                let rise = energy(s, s + step) - energy(s - step, s);
                if rise > best_rise {
                    best_rise = rise;
                    best = s;
                }
                s += step;
            }
            best as f64 / buffer.rate as f64
        })
        .collect()
}

/// Where to cut before the hit at `at` seconds so all of it comes after: the last moment in the three
/// milliseconds before it about as quiet as any there.
pub fn before_onset(buffer: &AudioBuffer, at: f64) -> f64 {
    const STEP: usize = 16;
    let hit = (at * buffer.rate as f64).round() as usize;
    let steps = (buffer.rate as usize * 3 / 1000 / STEP).min(hit / STEP);
    let level = |k: usize| (hit - k * STEP..hit - (k - 1) * STEP).filter(|s| *s < buffer.len()).map(|s| buffer.sample(s).powi(2)).sum::<f32>();
    let quietest = (1..=steps).map(level).fold(f32::MAX, f32::min);
    let back = (1..=steps).find(|k| level(*k) <= quietest * 2.0 + 1e-9).map_or(0, |k| k - 1);
    (hit - back * STEP) as f64 / buffer.rate as f64
}

pub fn transients(buffer: &AudioBuffer) -> Vec<f64> {
    pick_onsets(&onset_curves(buffer), buffer, Band::Full, 0.5, 0.05)
}


pub fn write_wav(path: &Path, rate: u32, left: &[f32], right: &[f32]) -> std::io::Result<()> {
    let frames = left.len().min(right.len()) as u32;
    let data = frames * 8;
    let mut out = Vec::with_capacity(data as usize + 44);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&3u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 8).to_le_bytes());
    out.extend_from_slice(&8u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for (l, r) in left.iter().zip(right) {
        out.extend_from_slice(&l.to_le_bytes());
        out.extend_from_slice(&r.to_le_bytes());
    }
    let tmp = path.with_extension("tmp.wav");
    std::fs::write(&tmp, out)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clicks(rate: u32, times: &[f64], seconds: f64) -> AudioBuffer {
        let n = (rate as f64 * seconds) as usize;
        let mut left = vec![0f32; n];
        for &t in times {
            let start = (t * rate as f64) as usize;
            for i in 0..(rate as usize / 20) {
                if start + i < n {
                    let env = (-(i as f32) / (rate as f32 * 0.01)).exp();
                    left[start + i] += env * (i as f32 * 0.3).sin();
                }
            }
        }
        AudioBuffer::new(rate, left.clone(), left)
    }

    #[test]
    fn band_energy_separates_bass_from_highs() {
        let tone = |hz: f32| -> AudioBuffer {
            let s: Vec<f32> = (0..48000).map(|i| (i as f32 * std::f32::consts::TAU * hz / 48000.0).sin() * 0.5).collect();
            AudioBuffer::new(48000, s.clone(), s)
        };
        let [low, mid, high] = tone(60.0).bands(4800.0, 9600.0).unwrap();
        assert!(low > mid * 4.0 && low > high * 20.0, "60 Hz is bass: {low} {mid} {high}");
        let [low, mid, high] = tone(8000.0).bands(4800.0, 9600.0).unwrap();
        assert!(high > mid && high > low * 20.0, "8 kHz is highs: {low} {mid} {high}");
        assert!(tone(60.0).bands(47990.0, 60000.0).is_some() && tone(60.0).bands(60000.0, 70000.0).is_none());
    }

    #[test]
    fn detects_onsets_within_two_milliseconds() {
        let times = [0.25, 0.75, 1.1, 1.6, 2.4];
        let found = transients(&clicks(48000, &times, 3.0));
        assert_eq!(found.len(), times.len(), "{found:?}");
        for (a, b) in times.iter().zip(&found) {
            assert!((a - b).abs() < 0.002, "{a} vs {b}");
        }
    }

    #[test]
    fn a_cut_before_a_hit_has_all_of_it_after() {
        let times = [0.25, 0.75, 1.1, 1.6, 2.4];
        let sound = clicks(48000, &times, 3.0);
        for (time, hit) in times.iter().zip(transients(&sound)) {
            let cut = before_onset(&sound, hit);
            assert!(cut <= *time + 1e-4 && cut > time - 0.004, "the hit at {time}, found at {hit}, is cut at {cut}");
        }
        // Nothing before it, and nothing quieter before it.
        assert_eq!(before_onset(&sound, 0.0), 0.0);
        let steady = AudioBuffer::bare(48000, vec![0.5; 48000], vec![0.5; 48000]);
        assert_eq!(before_onset(&steady, 0.5), 0.5);
    }

    #[test]
    fn pyramid_matches_raw_samples() {
        let b = clicks(48000, &[0.5], 1.0);
        let raw = b.range(24000.0, 26400.0).unwrap();
        let mut lo = f32::MAX;
        let mut hi = f32::MIN;
        for s in 24000..26400 {
            lo = lo.min(b.left[s]);
            hi = hi.max(b.left[s]);
        }
        assert!((raw[0] - lo).abs() < 1e-6 && (raw[1] - hi).abs() < 1e-6);
        let coarse = b.range(0.0, 48000.0).unwrap();
        assert!(coarse[1] >= hi && coarse[0] <= lo);
    }
}

pub struct BeatGrid {
    pub bpm: f64,
    pub beats: Vec<f64>,
    pub strength: Vec<f32>,
    pub steady: bool,
}

impl BeatGrid {
    pub fn downbeat(&self, beats_per_bar: usize) -> usize {
        let bpb = beats_per_bar.max(1);
        (0..bpb)
            .max_by(|a, b| {
                let sum = |p: usize| self.strength.iter().enumerate().filter(|(k, _)| k % bpb == p).map(|(_, s)| *s).sum::<f32>();
                sum(*a).total_cmp(&sum(*b))
            })
            .unwrap_or(0)
    }
}

const AN_RATE: f64 = 12000.0;
const AN_N: usize = 1024;
const AN_HOP: usize = 120;

fn analysis_signal(buffer: &AudioBuffer) -> Vec<f32> {
    let factor = (buffer.rate as f64 / AN_RATE).round().max(1.0) as usize;
    (0..buffer.len() / factor)
        .map(|i| (0..factor).map(|k| buffer.sample(i * factor + k)).sum::<f32>() / factor as f32)
        .collect()
}

fn envelopes(signal: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let fft = FftPlanner::<f32>::new().plan_fft_forward(AN_N);
    let window: Vec<f32> = (0..AN_N).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / AN_N as f32).cos()).collect();
    let bin_hz = AN_RATE as f32 / AN_N as f32;
    let (lo_a, lo_b) = ((40.0 / bin_hz).floor() as usize, (150.0 / bin_hz).ceil() as usize);
    let mut prev = vec![0f32; AN_N / 2];
    let mut frame = vec![Complex::new(0f32, 0f32); AN_N];
    let (mut low, mut full) = (Vec::new(), Vec::new());
    let mut start = 0;
    while start + AN_N <= signal.len() {
        for (i, c) in frame.iter_mut().enumerate() {
            *c = Complex::new(signal[start + i] * window[i], 0.0);
        }
        fft.process(&mut frame);
        let (mut l, mut f) = (0f32, 0f32);
        for (bin, p) in prev.iter_mut().enumerate().skip(1) {
            let mag = (1.0 + 100.0 * frame[bin].norm()).ln();
            let rise = (mag - *p).max(0.0);
            f += rise;
            if (lo_a..=lo_b).contains(&bin) {
                l += rise;
            }
            *p = mag;
        }
        low.push(l);
        full.push(f);
        start += AN_HOP;
    }
    let norm = |v: &mut Vec<f32>| {
        let m = v.iter().copied().fold(0f32, f32::max);
        if m > 0.0 {
            v.iter_mut().for_each(|x| *x /= m);
        }
    };
    norm(&mut low);
    norm(&mut full);
    (low, full)
}

fn tempo_lag(env: &[f32], fps: f64) -> Option<f64> {
    let mean = env.iter().sum::<f32>() / env.len().max(1) as f32;
    let centered: Vec<f32> = env.iter().map(|x| x - mean).collect();
    let (min_lag, max_lag) = ((fps * 60.0 / 200.0).floor() as usize, (fps * 60.0 / 60.0).ceil() as usize);
    if centered.len() < max_lag * 4 {
        return None;
    }
    let acf = |lag: usize| -> f32 { centered.iter().zip(&centered[lag..]).map(|(a, b)| a * b).sum::<f32>() };
    let raw: Vec<f32> = (0..=max_lag + 1).map(|lag| if lag >= min_lag.saturating_sub(1) { acf(lag) } else { 0.0 }).collect();
    let weighted = |lag: usize| -> f32 {
        let bpm = fps * 60.0 / lag as f64;
        let prior = (-0.5 * ((bpm / 120.0).log2() / 0.9).powi(2)).exp() as f32;
        raw[lag] * prior
    };
    let best = (min_lag..=max_lag).max_by(|a, b| weighted(*a).total_cmp(&weighted(*b)))?;
    let (a, b, c) = (raw[best - 1], raw[best], raw[best + 1]);
    let denom = a - 2.0 * b + c;
    let shift = if denom.abs() > 1e-9 { (0.5 * (a - c) / denom).clamp(-0.5, 0.5) } else { 0.0 };
    Some(best as f64 + shift as f64)
}

fn track(env: &[f32], period: f64) -> Vec<usize> {
    let n = env.len();
    let mut score = vec![0f32; n];
    let mut back = vec![usize::MAX; n];
    let tightness = 100f32;
    for t in 0..n {
        let lo = (t as f64 - 2.0 * period).max(0.0) as usize;
        let hi = (t as f64 - period / 2.0).floor();
        let mut best = 0f32;
        if hi >= 0.0 {
            let top = (hi as usize).min(t.saturating_sub(1));
            for (prev, &prior) in score.iter().enumerate().take(top + 1).skip(lo) {
                let ratio = ((t - prev) as f64 / period).ln() as f32;
                let s = prior - tightness * ratio * ratio;
                if back[t] == usize::MAX || s > best {
                    best = s;
                    back[t] = prev;
                }
            }
        }
        score[t] = env[t] + best.max(0.0);
        if best <= 0.0 {
            back[t] = usize::MAX;
        }
    }
    let tail = (n as f64 - period).max(0.0) as usize;
    let Some(mut t) = (tail..n).max_by(|a, b| score[*a].total_cmp(&score[*b])) else { return Vec::new() };
    let mut beats = vec![t];
    while back[t] != usize::MAX {
        t = back[t];
        beats.push(t);
    }
    beats.reverse();
    beats
}

struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Biquad {
    fn new(kind: char, hz: f64, rate: f64) -> Self {
        let w = std::f64::consts::TAU * hz / rate;
        let alpha = w.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let cos = w.cos();
        let (b0, b1) = if kind == 'l' { ((1.0 - cos) / 2.0, 1.0 - cos) } else { ((1.0 + cos) / 2.0, -(1.0 + cos)) };
        let a0 = 1.0 + alpha;
        Self {
            b: [(b0 / a0) as f32, (b1 / a0) as f32, (b0 / a0) as f32],
            a: [(-2.0 * cos / a0) as f32, ((1.0 - alpha) / a0) as f32],
            z: [0.0; 2],
        }
    }

    fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

const ODF_RATE: f64 = 1000.0;

fn onset_curve(signal: &[f32], filters: &mut [Biquad], window_ms: f64, span: usize) -> Vec<f32> {
    let band: Vec<f32> = signal.iter().map(|&x| filters.iter_mut().fold(x, |v, f| f.run(v))).collect();
    let step = (AN_RATE / ODF_RATE) as usize;
    let half = (window_ms / 2000.0 * AN_RATE) as usize;
    let mut sum = vec![0f64; band.len() + 1];
    for (i, x) in band.iter().enumerate() {
        sum[i + 1] = sum[i] + (*x as f64) * (*x as f64);
    }
    let frames = band.len() / step;
    let env: Vec<f32> = (0..frames)
        .map(|f| {
            let c = f * step;
            let (lo, hi) = (c.saturating_sub(half), (c + half).min(band.len()));
            ((sum[hi] - sum[lo]) / (hi - lo).max(1) as f64).sqrt() as f32
        })
        .collect();
    let mean = env.iter().sum::<f32>() / env.len().max(1) as f32;
    let floor = mean * 0.05 + 1e-7;
    let mut odf: Vec<f32> = (0..env.len()).map(|i| if i < span { 0.0 } else { ((env[i] + floor) / (env[i - span] + floor)).ln().max(0.0) * env[i] }).collect();
    let mut sorted: Vec<f32> = odf.iter().copied().filter(|x| *x > 0.0).collect();
    sorted.sort_by(f32::total_cmp);
    let scale = sorted.get(sorted.len() * 99 / 100).copied().unwrap_or(1.0).max(1e-9);
    odf.iter_mut().for_each(|x| *x = (*x / scale).min(1.5));
    odf
}

fn blur(curve: &[f32], sigma: f64) -> Vec<f32> {
    let r = (sigma * 3.0).ceil() as i64;
    let kernel: Vec<f32> = (-r..=r).map(|i| (-0.5 * (i as f64 / sigma).powi(2)).exp() as f32).collect();
    let total: f32 = kernel.iter().sum();
    (0..curve.len() as i64)
        .map(|i| {
            kernel.iter().enumerate().map(|(k, w)| curve.get((i + k as i64 - r).max(0) as usize).copied().unwrap_or(0.0) * w).sum::<f32>() / total
        })
        .collect()
}

fn at(curve: &[f32], ms: f64) -> f32 {
    if ms < 0.0 {
        return 0.0;
    }
    let i = ms.floor() as usize;
    let f = (ms - i as f64) as f32;
    match (curve.get(i), curve.get(i + 1)) {
        (Some(a), Some(b)) => a + (b - a) * f,
        (Some(a), None) => *a,
        _ => 0.0,
    }
}

fn fold_hist(curve: &[f32], period: f64) -> Vec<f32> {
    let bins = (period / 0.5).ceil() as usize;
    let mut hist = vec![0f32; bins];
    for (t, v) in curve.iter().enumerate() {
        let b = ((t as f64 % period) / period * bins as f64) as usize;
        hist[b.min(bins - 1)] += v;
    }
    (0..bins).map(|i| hist[(i + bins - 1) % bins] + 2.0 * hist[i] + hist[(i + 1) % bins]).collect()
}

fn fold(curve: &[f32], period: f64) -> (f32, f64) {
    let hist = fold_hist(curve, period);
    let best = (0..hist.len()).max_by(|a, b| hist[*a].total_cmp(&hist[*b])).unwrap_or(0);
    (hist[best], (best as f64 + 0.5) * period / hist.len() as f64)
}

fn global_fit(curve: &[f32], guess: f64) -> (f64, f64) {
    let mut period = guess;
    for (range, step) in [(0.012f64, 0.0002), (0.0004, 0.00001), (0.00002, 0.000001)] {
        let steps = (range / step).round() as i64;
        let center = period;
        period = (-steps..=steps)
            .map(|i| center * (1.0 + i as f64 * step))
            .max_by(|a, b| fold(curve, *a).0.total_cmp(&fold(curve, *b).0))
            .unwrap_or(center);
    }
    let hist = fold_hist(curve, period);
    let bins = hist.len() as i64;
    let smooth = |i: i64| -> f32 { (-24..=24).map(|d| hist[(i + d).rem_euclid(bins) as usize] * (-0.5 * (d as f32 / 8.0).powi(2)).exp()).sum() };
    let best = (0..bins).max_by(|a, b| smooth(*a).total_cmp(&smooth(*b))).unwrap_or(0);
    let sharp = fold(curve, period).1;
    let wide = (best as f64 + 0.5) * period / bins as f64;
    let gap = (sharp - wide + period / 2.0).rem_euclid(period) - period / 2.0;
    (period, if gap.abs() <= 8.0 { wide } else { sharp })
}

const WINDOW: i64 = 4;

fn window_score(curve: &[f32], t: f64, period: f64) -> f32 {
    (-WINDOW..=WINDOW).map(|j| at(curve, t + j as f64 * period)).sum()
}

fn window_fit(curve: &[f32], t: f64, period: f64, radius: f64, p_range: f64) -> (f64, f64, f32) {
    let mut best = (t, period, f32::MIN);
    for (p_range, p_step, d_range, d_step) in [(p_range, 0.005, radius, 1.0), (0.005, 0.001, 1.5, 0.25)] {
        let (t0, p0) = (best.0, best.1);
        let (pn, dn) = ((p_range / p_step).round() as i64, (d_range / d_step).round() as i64);
        for pi in -pn..=pn {
            let p = p0 * (1.0 + pi as f64 * p_step);
            for di in -dn..=dn {
                let c = t0 + di as f64 * d_step;
                let score = window_score(curve, c, p);
                if score > best.2 {
                    best = (c, p, score);
                }
            }
        }
    }
    best
}

fn follow(curve: &[f32], global: &[f64], period: f64, confident: f32, anchor: usize) -> Vec<f64> {
    let radius = period / 8.0;
    let n = global.len();
    let mut offsets = vec![0f64; n];
    let start = window_fit(curve, global[anchor], period, radius, 0.08);
    offsets[anchor] = start.0 - global[anchor];
    let mut step = |k: usize, prev: usize| {
        let fit = window_fit(curve, global[k] + offsets[prev], period, radius, 0.08);
        offsets[k] = if fit.2 >= confident { fit.0 - global[k] } else { offsets[prev] };
    };
    for k in anchor + 1..n {
        step(k, k - 1);
    }
    for k in (0..anchor).rev() {
        step(k, k + 1);
    }
    (0..n)
        .map(|k| {
            let mut near: Vec<f64> = offsets[k.saturating_sub(2)..(k + 3).min(n)].to_vec();
            near.sort_by(f64::total_cmp);
            global[k] + near[near.len() / 2]
        })
        .collect()
}

fn snap(curve: &[f32], beats: &mut [f64], radius: f64) {
    let steps = (radius * 10.0) as i64;
    let peaks: Vec<(f64, f32)> = beats
        .iter()
        .map(|t| {
            (-steps..=steps)
                .map(|i| t + i as f64 * 0.1)
                .map(|c| (c, at(curve, c)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap_or((*t, 0.0))
        })
        .collect();
    let mut values: Vec<f32> = peaks.iter().map(|p| p.1).collect();
    values.sort_by(f32::total_cmp);
    let floor = values[values.len() / 2] * 0.5;
    for (t, (c, v)) in beats.iter_mut().zip(peaks) {
        if v >= floor && (c - *t).abs() < radius - 0.1 {
            *t = c;
        }
    }
}

fn slope(times: &[f64]) -> Option<f64> {
    let n = times.len() as f64;
    let mean_k = (n - 1.0) / 2.0;
    let mean_t = times.iter().sum::<f64>() / n;
    let cov: f64 = times.iter().enumerate().map(|(k, t)| (k as f64 - mean_k) * (t - mean_t)).sum();
    let var: f64 = (0..times.len()).map(|k| (k as f64 - mean_k).powi(2)).sum();
    (var > 0.0 && cov > 0.0).then(|| cov / var)
}

pub fn beat_grid(buffer: &AudioBuffer) -> Option<BeatGrid> {
    let signal = analysis_signal(buffer);
    let (low, full) = envelopes(&signal);
    let fps = AN_RATE / AN_HOP as f64;
    let kick_heavy = low.iter().sum::<f32>() > 0.05 * full.iter().sum::<f32>();
    let low_weight = if kick_heavy { 0.7 } else { 0.0 };
    let combined: Vec<f32> = low.iter().zip(&full).map(|(l, f)| low_weight * l + (1.0 - low_weight) * f).collect();
    let lag = tempo_lag(&combined, fps)?;
    let frames = track(&combined, lag);
    if frames.len() < 4 {
        return None;
    }
    let coarse: Vec<f64> = frames.iter().map(|&f| (f as f64 * AN_HOP as f64 + (AN_N / 2) as f64) / AN_RATE * 1000.0).collect();
    let guess = slope(&coarse).unwrap_or(lag / fps * 1000.0);

    let kick = onset_curve(
        &signal,
        &mut [Biquad::new('h', 30.0, AN_RATE), Biquad::new('l', 150.0, AN_RATE), Biquad::new('l', 150.0, AN_RATE)],
        10.0,
        5,
    );
    let high = onset_curve(&signal, &mut [Biquad::new('h', 1000.0, AN_RATE), Biquad::new('h', 1000.0, AN_RATE)], 3.0, 2);
    let kick_weight = if kick_heavy { 0.75 } else { 0.0 };
    let raw: Vec<f32> = kick.iter().zip(&high).map(|(k, h)| kick_weight * k + (1.0 - kick_weight) * h).collect();
    let curve = blur(&raw, 1.5);
    let wide = blur(&raw, 6.0);
    let duration = buffer.duration() * 1000.0;

    let (period, phase) = global_fit(&curve, guess);
    let global: Vec<f64> = (0..).map(|k| phase + k as f64 * period).take_while(|t| *t <= duration).collect();
    if global.len() < 4 {
        return None;
    }
    let scores: Vec<f32> = global.iter().map(|t| window_score(&wide, *t, period)).collect();
    let mut sorted = scores.clone();
    sorted.sort_by(f32::total_cmp);
    let confident = sorted[sorted.len() / 2] * 0.35;
    let hist = fold_hist(&curve, period);
    let bins = hist.len();
    let seg = (period * 16.0) as usize;
    let parts: Vec<(f32, i64)> = (0..curve.len() / seg.max(1))
        .map(|i| {
            let mut part = vec![0f32; bins];
            for (t, v) in curve.iter().enumerate().skip(i * seg).take(seg) {
                let b = ((t as f64 % period) / period * bins as f64) as usize;
                part[b.min(bins - 1)] += v;
            }
            let reach = (bins / 4) as i64;
            let corr = |lag: i64| -> f32 { part.iter().enumerate().map(|(b, v)| v * hist[(b as i64 + lag).rem_euclid(bins as i64) as usize]).sum() };
            let lag = (-reach..=reach).max_by(|a, b| corr(*a).total_cmp(&corr(*b))).unwrap_or(0);
            (part.iter().sum::<f32>(), lag)
        })
        .collect();
    let mut energy: Vec<f32> = parts.iter().map(|p| p.0).collect();
    energy.sort_by(f32::total_cmp);
    let floor = energy.get(energy.len() / 2).copied().unwrap_or(0.0) * 0.3;
    let active: Vec<i64> = parts.iter().filter(|p| p.0 > floor).map(|p| p.1).collect();
    let locked = active.iter().filter(|l| l.abs() <= 6).count() as f64 / active.len().max(1) as f64;
    let steady = locked >= 0.6;
    let mut beats = if steady {
        let mut snapped = global.clone();
        snap(&curve, &mut snapped, (period / 16.0).min(15.0));
        let mut moved: Vec<f64> = snapped.iter().zip(&global).map(|(a, b)| a - b).filter(|d| *d != 0.0).collect();
        moved.sort_by(f64::total_cmp);
        let center = if moved.len() * 2 >= global.len() { moved[moved.len() / 2] } else { 0.0 };
        global.iter().map(|t| t + center).collect()
    } else {
        let anchor = (0..global.len()).max_by(|a, b| scores[*a].total_cmp(&scores[*b])).unwrap_or(0);
        let mut beats = follow(&wide, &global, period, confident, anchor);
        snap(&curve, &mut beats, (period / 8.0).min(30.0));
        beats
    };

    let (before, after) = ((period / 8.0) as i64, (period / 16.0) as i64);
    let mut profile = vec![0f32; (before + after + 1) as usize];
    for t in &beats {
        if window_score(&wide, *t, period) >= confident {
            for (i, v) in profile.iter_mut().enumerate() {
                *v += at(&high, t + (i as i64 - before) as f64);
            }
        }
    }
    let profile = blur(&profile, 3.0);
    let top = profile.iter().copied().fold(0f32, f32::max);
    let mean = profile.iter().sum::<f32>() / profile.len().max(1) as f32;
    if top > mean * 2.0
        && let Some(rise) = profile.iter().position(|v| *v >= top * 0.5)
    {
        let mut end = rise;
        while end + 1 < profile.len() && profile[end + 1] >= top * 0.5 {
            end += 1;
        }
        let weight: f32 = profile[rise..=end].iter().sum();
        let centroid = profile[rise..=end].iter().enumerate().map(|(i, v)| (rise + i) as f64 * *v as f64).sum::<f64>() / weight as f64;
        let shift = centroid - before as f64;
        beats.iter_mut().for_each(|t| *t += shift);
    }
    beats.retain(|t| *t >= 0.0 && *t <= duration);
    if beats.len() < 4 {
        return None;
    }

    let bpm = 60000.0 / if steady { period } else { slope(&beats).unwrap_or(period) };
    let strength = beats
        .iter()
        .map(|t| {
            let last = (t / 1000.0 * fps) as i64;
            let first = last - (AN_N as f64 / AN_RATE * fps) as i64;
            (first..=last).filter_map(|i| usize::try_from(i).ok().and_then(|i| low.get(i))).copied().fold(0f32, f32::max)
        })
        .collect();
    Some(BeatGrid {
        bpm,
        beats: beats.iter().map(|t| t / 1000.0).collect(),
        strength,
        steady,
    })
}

#[cfg(test)]
mod beat_tests {
    use super::*;

    struct Song {
        buffer: AudioBuffer,
        beats: Vec<f64>,
    }

    fn song(bpm: f64, end_bpm: f64, bars: usize, intro: f64, jitter: f64) -> Song {
        let rate = 48000u32;
        let count = bars * 4;
        let spbs: Vec<f64> = (0..count).map(|k| crate::model::seconds_per_beat(bpm + (end_bpm - bpm) * k as f64 / (count - 1) as f64)).collect();
        let total = intro + spbs.iter().sum::<f64>() + 1.0;
        let n = (total * rate as f64) as usize;
        let mut out = vec![0f32; n];
        let mut seed = 12345u32;
        let mut noise = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed as f32 / u32::MAX as f32) * 2.0 - 1.0
        };
        let mut beats = Vec::new();
        for x in out.iter_mut().take((intro * rate as f64) as usize) {
            *x += noise() * 0.02;
        }
        let mut grid = intro;
        for (k, &spb) in spbs.iter().enumerate() {
            let wobble = if jitter > 0.0 { ((k * 7919) % 11) as f64 / 10.0 * 2.0 - 1.0 } else { 0.0 };
            let t = grid + wobble * jitter;
            grid += spb;
            beats.push(t);
            let s = (t * rate as f64) as usize;
            let accent = if k % 4 == 0 { 1.0 } else if k % 4 == 2 { 0.7 } else { 0.0 };
            if accent > 0.0 {
                let mut phase = 0f32;
                for i in 0..(rate as usize / 4) {
                    let tt = i as f32 / rate as f32;
                    let f = 50.0 + 120.0 * (-tt * 30.0).exp();
                    phase += f / rate as f32;
                    if s + i < n {
                        out[s + i] += accent * (std::f32::consts::TAU * phase).sin() * (-tt * 9.0).exp();
                    }
                }
            }
            if k % 2 == 1 {
                for i in 0..(rate as usize / 8) {
                    if s + i < n {
                        out[s + i] += noise() * 0.35 * (-(i as f32) / (rate as f32 * 0.04)).exp();
                    }
                }
            }
            for half in 0..2 {
                let h = s + (half as f64 * spb / 2.0 * rate as f64) as usize;
                for i in 0..(rate as usize / 40) {
                    if h + i < n {
                        out[h + i] += noise() * 0.08 * (-(i as f32) / (rate as f32 * 0.008)).exp();
                    }
                }
            }
            let note = [55.0f32, 55.0, 65.4, 49.0][k / 4 % 4];
            for i in 0..((spb * 0.8) * rate as f64) as usize {
                if s + i < n {
                    out[s + i] += 0.15 * (std::f32::consts::TAU * note * i as f32 / rate as f32).sin();
                }
            }
        }
        Song {
            buffer: AudioBuffer::new(rate, out.clone(), out),
            beats,
        }
    }

    fn check(bpm: f64, end_bpm: f64, jitter: f64, tolerance: f64) {
        let s = song(bpm, end_bpm, 16, 1.3, jitter);
        let grid = beat_grid(&s.buffer).expect("grid");
        let (lo, hi) = (bpm.min(end_bpm) - 0.3, bpm.max(end_bpm) + 0.3);
        assert!(grid.bpm > lo && grid.bpm < hi, "tempo {} vs {bpm}-{end_bpm}", grid.bpm);
        let mut errors: Vec<f64> = s
            .beats
            .iter()
            .map(|t| grid.beats.iter().map(|b| (b - t).abs()).fold(f64::MAX, f64::min))
            .collect();
        errors.sort_by(f64::total_cmp);
        let p95 = errors[errors.len() * 95 / 100];
        assert!(p95 < tolerance, "{bpm}-{end_bpm} bpm jitter {jitter}: 95% error {p95}");
        let first = grid.beats.iter().position(|b| (b - s.beats[0]).abs() < 0.02).expect("first beat found");
        let downbeat = grid.downbeat(4);
        assert_eq!((first + 4 - downbeat % 4) % 4, 0, "downbeat {downbeat}");
    }

    #[test]
    fn tracks_steady_songs() {
        for bpm in [97.0, 124.0, 140.0] {
            check(bpm, bpm, 0.0, 0.003);
        }
    }

    #[test]
    fn keeps_a_steady_grid_under_human_timing() {
        check(110.0, 110.0, 0.012, 0.015);
    }

    #[test]
    fn follows_tempo_changes() {
        check(100.0, 112.0, 0.0, 0.004);
        check(132.0, 124.0, 0.0, 0.004);
    }

    #[test]
    #[ignore]
    fn real_songs() {
        let Ok(list) = std::env::var("MMS_SONGS") else { return };
        for path in list.lines().filter(|l| !l.is_empty()) {
            let buffer = decode(Path::new(path), 48000).expect("decode");
            let started = std::time::Instant::now();
            match beat_grid(&buffer) {
                Some(grid) => println!(
                    "{:7.2} bpm {:4} beats downbeat={} steady={} first={:.3}s {:.2}s  {path}",
                    grid.bpm,
                    grid.beats.len(),
                    grid.downbeat(4),
                    grid.steady,
                    grid.beats[0],
                    started.elapsed().as_secs_f64()
                ),
                None => println!("none  {path}"),
            }
        }
    }
}

