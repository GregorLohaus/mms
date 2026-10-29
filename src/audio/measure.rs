//! Measures of a sound for the devices' tests.

use rustfft::FftPlanner;
use rustfft::num_complex::Complex;

/// The share of the energy below 20 kHz in `x`'s last 8192 samples (at `rate`) that is away from
/// `f0`'s harmonics, counting what is below half of `f0` (an offset, a hum) as away: what folded
/// back, or anything else that isn't the note.
pub fn folded(x: &[f32], f0: f32, rate: f32) -> f64 {
    let n = 8192;
    let window = |i: usize| {
        let t = std::f64::consts::TAU * i as f64 / n as f64;
        0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
    };
    let mut spectrum: Vec<Complex<f64>> = x[x.len() - n..].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * window(i), 0.0)).collect();
    FftPlanner::new().plan_fft_forward(n).process(&mut spectrum);
    let bin = rate / n as f32;
    let (mut on, mut off) = (0.0, 0.0);
    for (k, c) in spectrum[..n / 2].iter().enumerate() {
        let hz = k as f32 * bin;
        if hz > f0 * 0.5 && ((hz / f0).round() * f0 - hz).abs() < 6.0 * bin {
            on += c.norm_sqr();
        } else if hz < 20000.0 {
            off += c.norm_sqr();
        }
    }
    off / (on + off)
}

pub fn db(share: f64) -> f64 {
    10.0 * share.max(1e-20).log10()
}

/// The highest `x` reaches between its samples too: its spectrum zero-padded to eight times the
/// rate, so `x` should be a whole number of its periods (its length a power of two).
pub fn true_peak(x: &[f32]) -> f32 {
    let n = x.len();
    let mut s: Vec<Complex<f64>> = x.iter().map(|v| Complex::new(*v as f64, 0.0)).collect();
    FftPlanner::new().plan_fft_forward(n).process(&mut s);
    let m = n * 8;
    let mut up = vec![Complex::new(0.0, 0.0); m];
    up[..n / 2].copy_from_slice(&s[..n / 2]);
    up[m - n / 2..].copy_from_slice(&s[n / 2..]);
    FftPlanner::new().plan_fft_inverse(m).process(&mut up);
    up.iter().fold(0f64, |a, c| a.max(c.re.abs() / n as f64)) as f32
}
