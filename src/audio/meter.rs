//! What the Meters panel measures of a stereo sound, fed to it a stretch at a time as the engine
//! sends it: the level of each side (peak and RMS), the loudness of the whole as ITU-R BS.1770-4
//! and EBU R 128 have it (momentary, short-term and integrated, and the loudness range of EBU Tech
//! 3342), the true peak (between the samples, four times oversampled), how alike the two sides
//! are, and what its spectrum, waveform and goniometer are drawn from. Everything is worked out
//! from the samples as they come in, so a frame never goes over what came before.

use std::collections::VecDeque;

use super::dsp::Biquad;
use super::oversample::Interpolator;

/// How many of the latest samples (both sides added up) are kept for the spectrum.
pub const SPECTRUM: usize = 4096;
/// How many of the latest stereo samples are kept for the goniometer.
pub const GONIOMETER: usize = 2048;
/// How many columns of the waveform are kept, and how many a second each is.
pub const COLUMNS: usize = 4096;
const COLUMNS_A_SECOND: f32 = 200.0;
/// Where the waveform's bands meet, in Hz: the bass below the first, the highs above the second.
pub const CROSSOVERS: [f32; 2] = [250.0, 4000.0];
/// How many of the momentary and short-term loudness's steps of 100 ms are kept, for a graph.
pub const HISTORY: usize = 1200;
/// How long the RMS level and the correlation average over, in seconds.
const AVERAGE: f32 = 0.3;

/// Loudness under this, in LUFS, never counts: BS.1770's absolute gate.
pub const ABSOLUTE_GATE: f64 = -70.0;
/// Blocks this far under the loudness of those over the absolute gate don't count toward the
/// integrated loudness (BS.1770), nor short-term values toward the range (Tech 3342), in LU.
const RELATIVE_GATE: f64 = -10.0;
const RANGE_GATE: f64 = -20.0;
/// The histograms the gated loudness is kept in: bins of a tenth of an LU from the absolute gate
/// up to +30 LUFS.
const BIN: f64 = 0.1;
const BINS: usize = 1000;

/// The loudness of a mean power summed over the channels, in LUFS.
pub fn lufs(power: f64) -> f64 {
    -0.691 + 10.0 * power.max(1e-30).log10()
}

/// How many blocks there were at each loudness, and their powers added up, so the gated loudness
/// is found from a thousand bins however long it has measured.
#[derive(Clone)]
struct Histogram {
    count: Vec<u64>,
    sum: Vec<f64>,
}

impl Default for Histogram {
    fn default() -> Self {
        Self { count: vec![0; BINS], sum: vec![0.0; BINS] }
    }
}

impl Histogram {
    fn bin(loudness: f64) -> usize {
        (((loudness - ABSOLUTE_GATE) / BIN).floor().max(0.0) as usize).min(BINS - 1)
    }

    /// The bin's loudness: its middle.
    fn loudness(bin: usize) -> f64 {
        ABSOLUTE_GATE + (bin as f64 + 0.5) * BIN
    }

    /// Counts a block of this mean power, unless it is under the absolute gate.
    fn add(&mut self, power: f64) {
        let loudness = lufs(power);
        if loudness > ABSOLUTE_GATE {
            let bin = Self::bin(loudness);
            self.count[bin] += 1;
            self.sum[bin] += power;
        }
    }

    /// The loudness of the mean power of the blocks from `gate` up, if there are any.
    fn mean_from(&self, gate: f64) -> Option<f64> {
        let from = Self::bin(gate);
        let count: u64 = self.count[from..].iter().sum();
        (count > 0).then(|| lufs(self.sum[from..].iter().sum::<f64>() / count as f64))
    }

    /// The loudness `share` (0 to 1) of the blocks from `gate` up are under.
    fn percentile(&self, gate: f64, share: f64) -> Option<f64> {
        let from = Self::bin(gate);
        let count: u64 = self.count[from..].iter().sum();
        if count == 0 {
            return None;
        }
        let target = (share * count as f64).ceil().max(1.0) as u64;
        let mut seen = 0;
        for bin in from..BINS {
            seen += self.count[bin];
            if seen >= target {
                return Some(Self::loudness(bin));
            }
        }
        None
    }
}

/// The K-weighting of BS.1770 at `rate`: a shelf up by 4 dB over the highs (the head's effect),
/// then a high-pass under about 40 Hz. From the standard's analog prototypes, so it holds at any
/// rate (at 48 kHz these are its table's coefficients).
fn k_weighting(rate: f64) -> [Biquad; 2] {
    use std::f64::consts::PI;
    let (f0, gain, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
    let k = (PI * f0 / rate).tan();
    let vh = 10f64.powf(gain / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let shelf = Biquad::with([vh + vb * k / q + k * k, 2.0 * (k * k - vh), vh - vb * k / q + k * k], [1.0 + k / q + k * k, 2.0 * (k * k - 1.0), 1.0 - k / q + k * k]);
    let (f0, q) = (38.13547087602444, 0.5003270373238773);
    let k = (PI * f0 / rate).tan();
    let a0 = 1.0 + k / q + k * k;
    let highpass = Biquad::with([1.0, -2.0, 1.0], [1.0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0]);
    [shelf, highpass]
}

/// The K-weighted power of a stereo sound in BS.1770's steps of 100 ms, both channels added up:
/// what the loudness meter is built on, and what the Compressor and Multiband measure going in and
/// coming out for their loudness-matched makeup (`super::makeup`).
#[derive(Clone)]
pub struct KPower {
    weighting: [Biquad; 2],
    /// Samples in a step, and how many of the current one are in.
    step: usize,
    filled: usize,
    /// The K-weighted power of the current step so far.
    power: f64,
}

impl KPower {
    pub fn new(rate: f64) -> Self {
        Self { weighting: k_weighting(rate), step: ((rate * 0.1).round() as usize).max(1), filled: 0, power: 0.0 }
    }

    /// Takes a frame in; gives the mean power of the step it ends, if it ends one.
    pub fn feed(&mut self, frame: [f64; 2]) -> Option<f64> {
        for (ch, x) in frame.into_iter().enumerate() {
            let shelved = self.weighting[0].run(x, ch);
            let y = self.weighting[1].run(shelved, ch);
            self.power += y * y;
        }
        self.filled += 1;
        (self.filled == self.step).then(|| {
            let mean = self.power / self.step as f64;
            self.power = 0.0;
            self.filled = 0;
            mean
        })
    }

    /// Starts a step afresh from the next sample.
    pub fn restart(&mut self) {
        self.power = 0.0;
        self.filled = 0;
    }

    /// Goes on by `samples` of silence, giving none of the steps they end: how many those are.
    pub fn skip(&mut self, samples: usize) -> usize {
        let filled = self.filled + samples;
        if filled >= self.step {
            self.power = 0.0;
        }
        self.filled = filled % self.step;
        filled / self.step
    }
}

/// Loudness as BS.1770-4 measures it, in steps of 100 ms: the momentary loudness over the last
/// four of them, the short-term over the last thirty, and the integrated over every 400 ms block
/// (one each step) since it was reset, gated.
#[derive(Clone)]
pub struct Loudness {
    power: KPower,
    /// The mean power of each of the last thirty steps, newest last.
    steps: VecDeque<f64>,
    /// The 400 ms blocks since the reset, for the integrated loudness.
    blocks: Histogram,
    /// The short-term values since the reset, for the loudness range.
    shorts: Histogram,
    /// The momentary and short-term loudness at each of the last `HISTORY` steps, oldest first
    /// (none before there were enough steps for them).
    history: VecDeque<[Option<f64>; 2]>,
}

impl Loudness {
    pub fn new(rate: f32) -> Self {
        Self {
            power: KPower::new(rate as f64),
            steps: VecDeque::with_capacity(31),
            blocks: Histogram::default(),
            shorts: Histogram::default(),
            history: VecDeque::with_capacity(HISTORY),
        }
    }

    pub fn feed(&mut self, [l, r]: [f32; 2]) {
        let Some(step) = self.power.feed([l as f64, r as f64]) else { return };
        self.steps.push_back(step);
        if self.steps.len() > 30 {
            self.steps.pop_front();
        }
        if let Some(block) = self.mean(4) {
            self.blocks.add(block);
        }
        if let Some(short) = self.mean(30) {
            self.shorts.add(short);
        }
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back([self.momentary(), self.short_term()]);
    }

    /// The mean power of the last `steps` steps, once there are that many.
    fn mean(&self, steps: usize) -> Option<f64> {
        (self.steps.len() >= steps).then(|| self.steps.iter().rev().take(steps).sum::<f64>() / steps as f64)
    }

    /// Over the last 400 ms, in LUFS.
    pub fn momentary(&self) -> Option<f64> {
        self.mean(4).map(lufs)
    }

    /// Over the last 3 s, in LUFS.
    pub fn short_term(&self) -> Option<f64> {
        self.mean(30).map(lufs)
    }

    /// Over everything since the reset, gated: blocks under -70 LUFS and then those 10 LU under
    /// the rest's loudness left out.
    pub fn integrated(&self) -> Option<f64> {
        let ungated = self.blocks.mean_from(ABSOLUTE_GATE)?;
        self.blocks.mean_from(ungated + RELATIVE_GATE)
    }

    /// How far the short-term loudness ranged since the reset, in LU: from the 10th to the 95th
    /// percentile of its values, those under -70 LUFS and 20 LU under the rest's loudness left out.
    pub fn range(&self) -> Option<f64> {
        let gate = self.shorts.mean_from(ABSOLUTE_GATE)? + RANGE_GATE;
        Some(self.shorts.percentile(gate, 0.95)? - self.shorts.percentile(gate, 0.10)?)
    }

    /// Starts afresh, from the next sample: what came before counts toward nothing.
    pub fn reset(&mut self) {
        self.steps.clear();
        self.power.restart();
        self.blocks = Histogram::default();
        self.shorts = Histogram::default();
    }
}

/// The true peak: the highest level the sound reaches between its samples as well as on them,
/// found four times oversampled as BS.1770-4's annex has it.
#[derive(Clone)]
struct TruePeak {
    up: Interpolator,
    input: [Vec<f64>; 2],
    output: [Vec<f64>; 2],
}

const FACTOR: usize = 4;
const CHUNK: usize = 256;

impl Default for TruePeak {
    fn default() -> Self {
        let mut up = Interpolator::default();
        up.set(FACTOR);
        Self { up, input: [vec![0.0; CHUNK], vec![0.0; CHUNK]], output: [vec![0.0; CHUNK * FACTOR], vec![0.0; CHUNK * FACTOR]] }
    }
}

impl TruePeak {
    /// The highest level in `samples`, between them too.
    fn feed(&mut self, samples: &[[f32; 2]]) -> f32 {
        let mut most = 0f64;
        for chunk in samples.chunks(CHUNK) {
            let n = chunk.len();
            for (i, s) in chunk.iter().enumerate() {
                self.input[0][i] = s[0] as f64;
                self.input[1][i] = s[1] as f64;
            }
            let [a, b] = &mut self.output;
            self.up.run([&self.input[0][..n], &self.input[1][..n]], [&mut a[..n * FACTOR], &mut b[..n * FACTOR]]);
            most = self.output.iter().flat_map(|o| &o[..n * FACTOR]).fold(most, |m, x| m.max(x.abs()));
        }
        most as f32
    }
}

/// A stretch of the waveform: how high each side reached in it, and how strong the bass, mids
/// and highs were (their mean power, both sides together).
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Column {
    pub peak: [f32; 2],
    pub bands: [f32; 3],
}

#[derive(Clone)]
struct Waveform {
    /// The bass under the first crossover and the highs over the second; the mids are what's left.
    low: Biquad,
    high: Biquad,
    per: usize,
    filled: usize,
    current: Column,
    power: [f64; 3],
    columns: VecDeque<Column>,
}

impl Waveform {
    fn new(rate: f32) -> Self {
        let (mut low, mut high) = (Biquad::default(), Biquad::default());
        low.lowpass(CROSSOVERS[0] as f64, rate as f64);
        high.highpass(CROSSOVERS[1] as f64, rate as f64);
        Self { low, high, per: ((rate / COLUMNS_A_SECOND).round() as usize).max(1), filled: 0, current: Column::default(), power: [0.0; 3], columns: VecDeque::with_capacity(COLUMNS) }
    }

    fn feed(&mut self, [l, r]: [f32; 2]) {
        let mid = (l as f64 + r as f64) * 0.5;
        let low = self.low.run(mid, 0);
        let high = self.high.run(mid, 0);
        let rest = mid - low - high;
        for (p, x) in self.power.iter_mut().zip([low, rest, high]) {
            *p += x * x;
        }
        self.current.peak[0] = self.current.peak[0].max(l.abs());
        self.current.peak[1] = self.current.peak[1].max(r.abs());
        self.filled += 1;
        if self.filled == self.per {
            self.current.bands = self.power.map(|p| (p / self.per as f64) as f32);
            if self.columns.len() == COLUMNS {
                self.columns.pop_front();
            }
            self.columns.push_back(self.current);
            self.current = Column::default();
            self.power = [0.0; 3];
            self.filled = 0;
        }
    }
}

/// What the Meters panel reads off a sound: levels as amplitudes (1 is full scale), loudness in
/// LUFS and LU.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Reading {
    /// Each side's RMS level over the last 300 ms.
    pub rms: [f32; 2],
    pub momentary: Option<f64>,
    pub short_term: Option<f64>,
    pub integrated: Option<f64>,
    pub range: Option<f64>,
    /// The highest true peak and sample peak since the reset.
    pub true_peak: f32,
    pub sample_peak: f32,
    /// How alike the sides were over the last 300 ms: 1 the same, 0 unrelated, -1 opposite; none
    /// in silence.
    pub correlation: Option<f32>,
}

/// Everything the Meters panel measures of one sound.
#[derive(Clone)]
pub struct Analyzer {
    pub rate: f32,
    loudness: Loudness,
    true_peak: TruePeak,
    waveform: Waveform,
    /// The highest level of each side since `take_peak` last asked.
    peak: [f32; 2],
    true_peak_max: f32,
    sample_peak_max: f32,
    /// Running means of each side's square and of their product, over `AVERAGE`.
    squares: [f64; 3],
    smoothing: f64,
    goniometer: VecDeque<[f32; 2]>,
    spectrum: VecDeque<f32>,
}

impl Analyzer {
    pub fn new(rate: f32) -> Self {
        Self {
            rate,
            loudness: Loudness::new(rate),
            true_peak: TruePeak::default(),
            waveform: Waveform::new(rate),
            peak: [0.0; 2],
            true_peak_max: 0.0,
            sample_peak_max: 0.0,
            squares: [0.0; 3],
            smoothing: 1.0 - (-1.0 / (AVERAGE as f64 * rate as f64)).exp(),
            goniometer: VecDeque::with_capacity(GONIOMETER),
            spectrum: VecDeque::with_capacity(SPECTRUM),
        }
    }

    pub fn feed(&mut self, samples: &[[f32; 2]]) {
        let k = self.smoothing;
        for &[l, r] in samples {
            self.loudness.feed([l, r]);
            self.waveform.feed([l, r]);
            self.peak[0] = self.peak[0].max(l.abs());
            self.peak[1] = self.peak[1].max(r.abs());
            let (l64, r64) = (l as f64, r as f64);
            for (m, x) in self.squares.iter_mut().zip([l64 * l64, r64 * r64, l64 * r64]) {
                *m += (x - *m) * k;
            }
        }
        self.sample_peak_max = self.sample_peak_max.max(self.peak[0]).max(self.peak[1]);
        self.true_peak_max = self.true_peak_max.max(self.true_peak.feed(samples));
        let from = samples.len().saturating_sub(GONIOMETER);
        self.goniometer.extend(&samples[from..]);
        let extra = self.goniometer.len().saturating_sub(GONIOMETER);
        self.goniometer.drain(..extra);
        let from = samples.len().saturating_sub(SPECTRUM);
        self.spectrum.extend(samples[from..].iter().map(|[l, r]| (l + r) * 0.5));
        let extra = self.spectrum.len().saturating_sub(SPECTRUM);
        self.spectrum.drain(..extra);
    }

    /// The highest level of each side since this was last asked.
    pub fn take_peak(&mut self) -> [f32; 2] {
        std::mem::take(&mut self.peak)
    }

    pub fn reading(&self) -> Reading {
        let [ll, rr, lr] = self.squares;
        let energy = (ll * rr).sqrt();
        Reading {
            rms: [ll.sqrt() as f32, rr.sqrt() as f32],
            momentary: self.loudness.momentary(),
            short_term: self.loudness.short_term(),
            integrated: self.loudness.integrated(),
            range: self.loudness.range(),
            true_peak: self.true_peak_max,
            sample_peak: self.sample_peak_max,
            correlation: (energy > 1e-10).then(|| (lr / energy).clamp(-1.0, 1.0) as f32),
        }
    }

    /// Starts the loudness and the highest peaks afresh.
    pub fn reset(&mut self) {
        self.loudness.reset();
        self.true_peak_max = 0.0;
        self.sample_peak_max = 0.0;
    }

    /// The latest stereo samples, oldest first.
    pub fn goniometer(&self) -> &VecDeque<[f32; 2]> {
        &self.goniometer
    }

    /// The latest samples of both sides added up (halved), oldest first.
    pub fn spectrum(&self) -> &VecDeque<f32> {
        &self.spectrum
    }

    /// The momentary and short-term loudness every 100 ms, oldest first.
    pub fn loudness_history(&self) -> &VecDeque<[Option<f64>; 2]> {
        &self.loudness.history
    }

    /// The waveform's columns, oldest first.
    pub fn waveform(&self) -> &VecDeque<Column> {
        &self.waveform.columns
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48000.0;

    fn dbfs(level: f32) -> f32 {
        20.0 * level.max(1e-10).log10()
    }

    /// `seconds` of a sine of `hz` at `dbfs` (its peak) on both sides.
    fn sine(hz: f32, dbfs: f32, seconds: f32) -> Vec<[f32; 2]> {
        let a = 10f32.powf(dbfs / 20.0);
        (0..(seconds * RATE) as usize).map(|i| (std::f32::consts::TAU * hz * i as f32 / RATE).sin() * a).map(|x| [x, x]).collect()
    }

    fn silence(seconds: f32) -> Vec<[f32; 2]> {
        vec![[0.0; 2]; (seconds * RATE) as usize]
    }

    fn measured(parts: &[Vec<[f32; 2]>]) -> Analyzer {
        let mut analyzer = Analyzer::new(RATE);
        for part in parts {
            for chunk in part.chunks(512) {
                analyzer.feed(chunk);
            }
        }
        analyzer
    }

    fn near(value: Option<f64>, expected: f64, within: f64) -> bool {
        value.is_some_and(|v| (v - expected).abs() <= within)
    }

    #[test]
    fn k_weighting_at_48k_is_the_standards_table() {
        // BS.1770-4, tables 1 and 2.
        let [shelf, highpass] = k_weighting(48000.0);
        let shelf_gain = shelf.at(20000.0, 48000.0).0;
        assert!((20.0 * shelf_gain.log10() - 4.0).abs() < 0.1, "the shelf lifts the highs by 4 dB: {}", 20.0 * shelf_gain.log10());
        let mut probe = Biquad::with([1.53512485958697, -2.69169618940638, 1.19839281085285], [1.0, -1.69065929318241, 0.73248077421585]);
        let ours = shelf.at(1000.0, 48000.0).0;
        assert!((probe.at(1000.0, 48000.0).0 - ours).abs() < 1e-9, "the shelf's coefficients");
        probe = Biquad::with([1.0, -2.0, 1.0], [1.0, -1.99004745483398, 0.99007225036621]);
        assert!((probe.at(30.0, 48000.0).0 - highpass.at(30.0, 48000.0).0).abs() < 1e-6, "the high-pass's");
    }

    #[test]
    fn a_sine_at_1k_reads_its_level_in_lufs() {
        // EBU Tech 3341, cases 1 and 2: a 1 kHz sine at -23 dBFS (-33 dBFS) on both sides reads
        // -23.0 (-33.0) LUFS, momentary, short-term and integrated alike. At -20 dBFS: -20.0.
        for level in [-23.0f32, -33.0, -20.0] {
            let analyzer = measured(&[sine(1000.0, level, 20.0)]);
            let r = analyzer.reading();
            for (name, value) in [("momentary", r.momentary), ("short-term", r.short_term), ("integrated", r.integrated)] {
                assert!(near(value, level as f64, 0.1), "{name} at {level} dBFS: {value:?}");
            }
            assert!(near(r.range, 0.0, 0.1), "a steady tone has no range: {:?}", r.range);
            assert!((dbfs(r.true_peak) - level).abs() < 0.1 && (dbfs(r.sample_peak) - level).abs() < 0.1, "{r:?}");
            let rms = level - 3.0103;
            assert!((dbfs(r.rms[0]) - rms).abs() < 0.05, "a sine's RMS is 3 dB under its peak: {}", dbfs(r.rms[0]));
        }
    }

    #[test]
    fn integrated_loudness_is_gated() {
        // Silence between tones is under the absolute gate: the integrated loudness is the tone's.
        let analyzer = measured(&[sine(1000.0, -23.0, 20.0), silence(20.0), sine(1000.0, -23.0, 10.0)]);
        assert!(near(analyzer.reading().integrated, -23.0, 0.1), "{:?}", analyzer.reading());
        // Tech 3341 case 3: 10 s at -36, 60 s at -23, 10 s at -36 dBFS: the quiet parts are more
        // than 10 LU under, so the relative gate leaves them out.
        let analyzer = measured(&[sine(1000.0, -36.0, 10.0), sine(1000.0, -23.0, 60.0), sine(1000.0, -36.0, 10.0)]);
        assert!(near(analyzer.reading().integrated, -23.0, 0.1), "{:?}", analyzer.reading());
        // Case 5: 20 s at -26, 20.1 s at -20, 20 s at -26 dBFS: all of them count.
        let analyzer = measured(&[sine(1000.0, -26.0, 20.0), sine(1000.0, -20.0, 20.1), sine(1000.0, -26.0, 20.0)]);
        assert!(near(analyzer.reading().integrated, -23.0, 0.1), "{:?}", analyzer.reading());
        // Nothing but silence has no loudness to show.
        let mut analyzer = measured(&[silence(5.0)]);
        assert_eq!(analyzer.reading().integrated, None);
        assert!(analyzer.reading().momentary.is_some_and(|m| m < -100.0));
        // A reset forgets what came before.
        analyzer.feed(&sine(1000.0, -10.0, 5.0));
        analyzer.reset();
        analyzer.feed(&sine(1000.0, -30.0, 5.0));
        assert!(near(analyzer.reading().integrated, -30.0, 0.5), "{:?}", analyzer.reading());
    }

    #[test]
    fn loudness_range_spans_the_quiet_and_loud_parts() {
        // Tech 3342 case 1: 20 s at -20 and 20 s at -30 LUFS reads 10 LU (±1).
        let analyzer = measured(&[sine(1000.0, -20.0, 20.0), sine(1000.0, -30.0, 20.0)]);
        assert!(near(analyzer.reading().range, 10.0, 1.0), "{:?}", analyzer.reading());
    }

    #[test]
    fn the_true_peak_is_found_between_samples() {
        // A sine at a quarter of the rate, a sixteenth of a cycle off: its samples fall at ±0.707
        // of its peak, which lies between them, 3 dB over the highest sample.
        let samples: Vec<[f32; 2]> = (0..48000).map(|i| ((std::f64::consts::TAU * 0.25 * (i % 4) as f64 + std::f64::consts::FRAC_PI_4).sin() * 0.5) as f32).map(|x| [x, x]).collect();
        let analyzer = measured(&[samples]);
        let r = analyzer.reading();
        assert!((dbfs(r.sample_peak) - (-9.03)).abs() < 0.05, "the samples peak at -9.03 dBFS: {}", dbfs(r.sample_peak));
        assert!((dbfs(r.true_peak) - (-6.02)).abs() < 0.2, "the sound at -6.02 dBTP: {}", dbfs(r.true_peak));
    }

    #[test]
    fn correlation_says_how_alike_the_sides_are() {
        let tone = sine(440.0, -6.0, 1.0);
        let inverted: Vec<[f32; 2]> = tone.iter().map(|[l, r]| [*l, -r]).collect();
        let mut seed = 1u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
        };
        let apart: Vec<[f32; 2]> = (0..48000).map(|_| [noise(), noise()]).collect();
        let one_side: Vec<[f32; 2]> = tone.iter().map(|[l, _]| [*l, 0.0]).collect();
        let correlation = |samples: &Vec<[f32; 2]>| measured(std::slice::from_ref(samples)).reading().correlation;
        assert!(correlation(&tone).is_some_and(|k| k > 0.999), "{:?}", correlation(&tone));
        assert!(correlation(&inverted).is_some_and(|k| k < -0.999), "{:?}", correlation(&inverted));
        assert!(correlation(&apart).is_some_and(|k| k.abs() < 0.1), "{:?}", correlation(&apart));
        assert_eq!(correlation(&one_side), None, "one silent side has nothing to compare");
        assert_eq!(correlation(&silence(1.0)), None);
    }

    #[test]
    fn the_waveform_splits_its_bands() {
        let analyzer = measured(&[sine(60.0, -6.0, 1.0), sine(1000.0, -6.0, 1.0), sine(10000.0, -6.0, 1.0)]);
        let columns = analyzer.waveform();
        assert_eq!(columns.len(), 600, "200 columns a second");
        let strongest = |c: &Column| (0..3).max_by(|a, b| c.bands[*a].total_cmp(&c.bands[*b])).unwrap();
        assert_eq!([strongest(&columns[100]), strongest(&columns[300]), strongest(&columns[500])], [0, 1, 2], "bass, mids, highs");
        assert!((dbfs(columns[300].peak[0]) - (-6.0)).abs() < 0.1);
        assert_eq!(analyzer.spectrum().len(), SPECTRUM);
        assert_eq!(analyzer.goniometer().len(), GONIOMETER);
    }
}
