//! Acoustic formant shaping, bell radiation, and close-mic stereo air diffusion for the Wind Synth.
//! Each wind instrument family projects through characteristic tone-hole/bell/vocal-tract formants
//! scaled with instrument size (`Tune`), plus a tight 24 ms close-mic micro-diffuser that gives
//! natural studio dimensionality without reverb wash. Zero latency at every sample rate.

use std::f64::consts::TAU;

use super::dsp::Biquad;
use crate::model::winds as w;

const AIR_BUF: usize = 1024;
const AIR_MS: [f64; 4] = [1.13, 1.79, 2.63, 3.71];

/// Sets a peaking EQ biquad via `Biquad::analog`.
fn peaking(biquad: &mut Biquad, freq: f64, db: f64, q: f64, sr: f64) {
    let a = 10f64.powf(db / 40.0);
    biquad.analog([1.0, a / q, 1.0], [1.0, 1.0 / (a * q), 1.0], freq, sr);
}

/// Per-voice acoustic formant and bell/tone-hole radiation filter bank.
#[derive(Clone, Copy, Default)]
pub(super) struct WindFormants {
    hp: Biquad,
    peaks: [Biquad; 3],
    lp: Biquad,
    makeup: f64,
    /// What it is set for, so as not to be worked out again until that changes.
    set: Option<[f64; 5]>,
}

impl WindFormants {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Configures formants for instrument `kind`, scaled by instrument `size` (`2^(tune/12)`),
    /// brightness `tone` (0..1), and playing intensity `force` (0..1).
    pub(super) fn configure(&mut self, kind: usize, size: f64, tone: f64, force: f64, rate: f64) {
        let asked = [kind as f64, size, tone, force, rate];
        if self.set == Some(asked) {
            return;
        }
        self.set = Some(asked);
        let top = rate * 0.43;
        let clamp_f = |f: f64| f.clamp(25.0, top);
        // Formants shift down with larger instrument size, roughly as sqrt(size) for most winds
        // and more strongly for double reeds (Oboe -> English Horn -> Bassoon).
        let scale = size.powf(0.55).clamp(0.4, 2.2);
        let dr_scale = size.powf(0.82).clamp(0.38, 2.0);
        let dyn_hi = 0.72 + 0.38 * force;

        match kind {
            w::CLARINET => {
                self.hp.highpass(clamp_f(62.0 * scale), rate);
                peaking(&mut self.peaks[0], clamp_f(420.0 * scale), 3.0, 1.1, rate);
                peaking(&mut self.peaks[1], clamp_f(1580.0 * scale), 4.2, 1.7, rate);
                peaking(&mut self.peaks[2], clamp_f(3100.0 * scale), 2.5 * (0.5 + 0.7 * force), 1.6, rate);
                self.lp.lowpass(clamp_f((2100.0 + 6800.0 * tone) * dyn_hi), rate);
                self.makeup = 0.88;
            }
            w::SAX => {
                self.hp.highpass(clamp_f(56.0 * scale), rate);
                peaking(&mut self.peaks[0], clamp_f(540.0 * scale), 3.6, 1.2, rate);
                peaking(&mut self.peaks[1], clamp_f(1420.0 * scale), 5.0, 1.6, rate);
                peaking(&mut self.peaks[2], clamp_f(2680.0 * scale), 3.8 * (0.35 + 0.85 * force), 1.7, rate);
                self.lp.lowpass(clamp_f((2200.0 + 6400.0 * tone) * dyn_hi), rate);
                self.makeup = 0.72;
            }
            w::DOUBLE_REED => {
                // Oboe (~1180 Hz / 2750 Hz), English Horn, Bassoon (~650 Hz / 1500 Hz at -12 st).
                self.hp.highpass(clamp_f(145.0 * dr_scale), rate);
                peaking(&mut self.peaks[0], clamp_f(520.0 * dr_scale), 2.4, 1.3, rate);
                peaking(&mut self.peaks[1], clamp_f(1180.0 * dr_scale), 7.2, 2.3, rate);
                peaking(&mut self.peaks[2], clamp_f(2720.0 * dr_scale), 5.2, 2.1, rate);
                self.lp.lowpass(clamp_f((2500.0 + 5800.0 * tone) * dr_scale.max(0.55) * dyn_hi), rate);
                self.makeup = 0.62;
            }
            w::FLUTE => {
                self.hp.highpass(clamp_f(120.0 * scale), rate);
                peaking(&mut self.peaks[0], clamp_f(760.0 * scale), 2.2, 1.1, rate);
                peaking(&mut self.peaks[1], clamp_f(2200.0 * scale), 2.2, 1.3, rate);
                peaking(&mut self.peaks[2], clamp_f(4800.0 * scale), 1.8, 1.0, rate);
                self.lp.lowpass(clamp_f((2800.0 + 7500.0 * tone) * dyn_hi), rate);
                self.makeup = 0.92;
            }
            w::WHISTLE => {
                // Focused wooden fipple / labium resonance (recorder, tin whistle, ocarina).
                self.hp.highpass(clamp_f(165.0 * scale), rate);
                peaking(&mut self.peaks[0], clamp_f(1080.0 * scale), 3.4, 1.5, rate);
                peaking(&mut self.peaks[1], clamp_f(2650.0 * scale), 2.8, 1.6, rate);
                peaking(&mut self.peaks[2], clamp_f(4800.0 * scale), -2.5, 1.0, rate);
                self.lp.lowpass(clamp_f((2000.0 + 6200.0 * tone) * dyn_hi), rate);
                self.makeup = 0.88;
            }
            w::TRUMPET => {
                // Bright flaring brass bell (trumpet, trombone, flugelhorn).
                self.hp.highpass(clamp_f(92.0 * scale), rate);
                peaking(&mut self.peaks[0], clamp_f(680.0 * scale), 2.8, 1.2, rate);
                peaking(&mut self.peaks[1], clamp_f(1520.0 * scale), 5.2, 1.6, rate);
                peaking(&mut self.peaks[2], clamp_f(2850.0 * scale), 4.6 * (0.25 + 0.95 * force), 1.8, rate);
                self.lp.lowpass(clamp_f((1900.0 + 6800.0 * tone) * (0.65 + 0.55 * force)), rate);
                self.makeup = 0.72;
            }
            _ => {
                // Deep velvety wide-bell brass (French horn, tuba, didgeridoo).
                self.hp.highpass(clamp_f(36.0 * scale), rate);
                peaking(&mut self.peaks[0], clamp_f(360.0 * scale), 4.8, 1.3, rate);
                peaking(&mut self.peaks[1], clamp_f(820.0 * scale), 3.2, 1.4, rate);
                peaking(&mut self.peaks[2], clamp_f(1750.0 * scale), 3.0 * (0.15 + 0.95 * force), 1.5, rate);
                self.lp.lowpass(clamp_f((1150.0 + 3800.0 * tone) * (0.65 + 0.55 * force)), rate);
                self.makeup = 0.78;
            }
        }
    }

    #[inline]
    pub(super) fn run(&mut self, x: f64) -> f64 {
        let mut y = self.hp.run(x, 0);
        for f in &mut self.peaks {
            y = f.run(y, 0);
        }
        self.lp.run(y, 0) * self.makeup
    }
}

/// Tight close-mic acoustic air/bell radiation micro-diffuser (24 ms decay) and 24 Hz output DC
/// high-pass. Gives dry studio stereo dimensionality without sounding washed in reverb.
pub(super) struct WindAir {
    hp_in: Biquad,
    buf: [[f64; AIR_BUF]; 4],
    at: usize,
    delay: [usize; 4],
    gain: [f64; 4],
    lp: [f64; 4],
    damp_c: f64,
    dc: [Biquad; 2],
}

impl WindAir {
    pub(super) fn new(rate: f64) -> Self {
        let mut hp_in = Biquad::default();
        hp_in.highpass(280.0_f64.min(rate * 0.4), rate);
        let mut dc = [Biquad::default(); 2];
        for f in &mut dc {
            f.highpass(24.0, rate);
        }
        let t60 = 0.024;
        let mut delay = [32usize; 4];
        let mut gain = [0.0f64; 4];
        for k in 0..4 {
            let d = (AIR_MS[k] * 0.001 * rate).round().clamp(4.0, (AIR_BUF - 2) as f64) as usize;
            delay[k] = d;
            gain[k] = 10f64.powf(-3.0 * (d as f64 / rate) / t60).min(0.85);
        }
        let damp_c = 1.0 - (-TAU * 4800.0_f64.min(rate * 0.42) / rate).exp();
        Self { hp_in, buf: [[0.0; AIR_BUF]; 4], at: 0, delay, gain, lp: [0.0; 4], damp_c, dc }
    }

    #[inline]
    pub(super) fn run(&mut self, l: f64, r: f64) -> [f64; 2] {
        let mono = 0.5 * (l + r);
        let air_in = self.hp_in.run(mono, 0);
        let mut z = [0.0; 4];
        for k in 0..4 {
            let idx = (self.at + AIR_BUF - self.delay[k]) & (AIR_BUF - 1);
            let raw = self.buf[k][idx];
            self.lp[k] += (raw - self.lp[k]) * self.damp_c;
            z[k] = self.lp[k] * self.gain[k];
        }
        let a = 0.5 * (z[0] + z[1]);
        let b = 0.5 * (z[0] - z[1]);
        let c = 0.5 * (z[2] + z[3]);
        let d = 0.5 * (z[2] - z[3]);
        let mixed = [a + c, b + d, a - c, b - d];
        let signs = [0.5, -0.5, 0.5, -0.5];
        for k in 0..4 {
            self.buf[k][self.at] = mixed[k] + signs[k] * air_in;
        }
        self.at = (self.at + 1) & (AIR_BUF - 1);
        let mid_air = 0.5 * (z[0] - z[1] + z[2] - z[3]) * 0.14;
        let side_air = 0.5 * (z[0] + z[1] - z[2] - z[3]) * 0.14;
        [
            self.dc[0].run(l + mid_air + side_air, 0),
            self.dc[1].run(r + mid_air - side_air, 0),
        ]
    }
}
