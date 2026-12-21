//! Reading a delay line between its samples through a first-order Thiran allpass, for the delays
//! inside a waveguide's loop (J. O. Smith, "Physical Modeling using Digital Waveguides", 1992: a
//! loop's losses belong in its loss filter alone, its gain never over 1; and *Physical Audio Signal
//! Processing*, "Thiran Allpass Interpolators"). A cubic read between samples dulls the highs a
//! little each time round, so at the top of the keys, where the wave goes round thousands of times a
//! second, it took them down faster than the loss filter did, and by how far between samples the
//! note's delay happened to fall: from one semitone to the next a C7's second partial rang 1 to 2
//! seconds. An allpass passes every frequency whole, so only the loss filter damps the loop. It
//! holds each frequency back a little more or less than its delay at DC, which `error` gives, for
//! the delay to be tuned by.

use super::strings::Line;

/// The share of a sample the allpass's fraction may stray outside 0.5 to 1.5 before the whole
/// samples read move, so a delay swaying round a whole sample doesn't move them back and forth.
const STRAY: f64 = 0.1;

/// One read of a delay line through a first-order allpass: the whole samples back it reads and its
/// last output.
#[derive(Clone, Copy, Default)]
pub struct Thiran {
    whole: usize,
    y1: f64,
}

impl Thiran {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// The whole samples it reads `delay` back at, moved only once the fraction left over strays
    /// outside 0.5 to 1.5 (by more than `STRAY`), and that fraction.
    fn split(&self, delay: f64) -> (usize, f64) {
        let fraction = delay - self.whole as f64;
        if self.whole > 0 && (0.5 - STRAY..1.5 + STRAY).contains(&fraction) {
            return (self.whole, fraction);
        }
        let whole = ((delay - 0.5).floor() as usize).max(1);
        (whole, delay - whole as f64)
    }

    /// What went into `line` `delay` samples before what goes in next (at least 1.5), read as the
    /// allpass passes it. When the whole samples read move, its input moves on with them and its
    /// last output carries on, so the wave doesn't step.
    pub fn read(&mut self, line: &Line, delay: f64) -> f64 {
        let delay = if delay.is_finite() { delay.clamp(1.5, line.len() as f64 - 3.0) } else { 1.5 };
        let (whole, fraction) = self.split(delay);
        self.whole = whole;
        let eta = (1.0 - fraction) / (1.0 + fraction);
        let y = eta * (line.back(whole) - self.y1) + line.back(whole + 1);
        self.y1 = y;
        y
    }

    /// How many samples more than `delay` it holds back `w` radians a sample: its phase delay there
    /// less its delay at DC, for the loop to be shortened by so the note is in tune.
    pub fn error(&self, delay: f64, w: f64) -> f64 {
        let (_, fraction) = self.split(delay.max(1.5));
        let eta = (1.0 - fraction) / (1.0 + fraction);
        let (sin, cos) = w.sin_cos();
        1.0 - 2.0 / w * (eta * sin).atan2(1.0 + eta * cos) - fraction
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    /// A sine at `w` through a line read `delay` back: its level and how far behind it comes out.
    fn through(delay: f64, w: f64) -> (f64, f64) {
        let mut line = Line::new(64);
        let mut tap = Thiran::default();
        let (mut re, mut im, mut power) = (0.0, 0.0, 0.0);
        for n in 0..20000 {
            let y = tap.read(&line, delay);
            line.write((w * n as f64).sin());
            if n >= 10000 {
                // Against the sine that went in at this step.
                re += y * (w * n as f64).sin();
                im += y * (w * n as f64).cos();
                power += y * y;
            }
        }
        let level = (2.0 * power / 10000.0).sqrt();
        // y = sin(w n − w D): its lag in samples.
        (level, -im.atan2(re) / w)
    }

    #[test]
    fn it_passes_every_frequency_whole_and_holds_it_back_as_long_as_it_says() {
        for delay in [1.5, 2.0, 7.25, 7.5, 7.9, 30.6] {
            for hz in [100.0, 2000.0, 8000.0, 16000.0] {
                // A whole number of cycles over the 10000 samples measured.
                let w = TAU * (hz * 10000.0 / 48000.0f64).round() / 10000.0;
                let (level, lag) = through(delay, w);
                assert!((level - 1.0).abs() < 1e-3, "{delay} at {hz} Hz: level {level}");
                let tap = Thiran { whole: 0, y1: 0.0 };
                let want = delay + tap.error(delay, w);
                // The lag is known only to within a period of the sine.
                let period = TAU / w;
                let off = (lag - want).rem_euclid(period);
                let off = off.min(period - off);
                assert!(off < 1e-3, "{delay} at {hz} Hz: {lag} samples late, said {want}");
            }
        }
    }

    #[test]
    fn a_delay_gliding_across_whole_samples_doesnt_step() {
        // A slow sine read through a delay gliding from 4 to 12 samples: the output moves as
        // smoothly as the sine, however many whole samples the read crosses.
        let mut line = Line::new(64);
        let mut tap = Thiran::default();
        let w = TAU * 200.0 / 48000.0;
        let mut last = f64::NAN;
        let mut worst = 0.0f64;
        for n in 0..4800 {
            let delay = 4.0 + 8.0 * n as f64 / 4800.0;
            let y = tap.read(&line, delay);
            line.write((w * n as f64).sin());
            if n > 100 {
                worst = worst.max((y - last).abs());
            }
            last = y;
        }
        assert!(worst < 1.2 * w, "the largest step {worst}, the sine's {w}");
    }
}
