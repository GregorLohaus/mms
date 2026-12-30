//! A delay line, for what is heard later than it came and moves meanwhile: the Reverb's hall, a rotary
//! speaker's horn.

use super::oversample::hermite;

/// How many samples before and after a place in a line `Line::whole` hears.
pub(super) const WHOLE: usize = 16;

/// A delay line read between samples.
pub(super) struct Line {
    /// A power of two long, so going round it is a mask.
    buffer: Vec<f64>,
    at: usize,
}

impl Line {
    /// One that can be read up to `delay` samples back.
    pub(super) fn new(delay: f64) -> Self {
        Self { buffer: vec![0.0; (delay as usize + 4).next_power_of_two()], at: 0 }
    }

    /// Where what went in `delay` samples before what goes in next is (1 is what just went in): the
    /// sample before it, and how far past that.
    #[inline(always)]
    fn place(&self, delay: f64) -> (usize, f64) {
        let len = self.buffer.len() as i64;
        let back = (self.at as i64 + len) as f64 - delay.clamp(1.0, (len - 3) as f64);
        let i = back as i64;
        (i as usize, back - i as f64)
    }

    #[inline(always)]
    pub(super) fn fixed(&self, delay: f64) -> (usize, f64) {
        let len = self.buffer.len() as i64;
        let back = len as f64 - delay.clamp(1.0, (len - 3) as f64);
        let i = back as i64;
        (i as usize, back - i as f64)
    }

    #[inline(always)]
    pub(super) fn glance_fixed(&self, (back, part): (usize, f64)) -> f64 {
        let i = self.at + back;
        self.sample(i) + (self.sample(i + 1) - self.sample(i)) * part
    }

    #[inline(always)]
    pub(super) fn read_fixed(&self, (back, part): (usize, f64)) -> f64 {
        let i = self.at + back;
        hermite(self.sample(i - 1), self.sample(i), self.sample(i + 1), self.sample(i + 2), part)
    }

    pub(super) fn reaches(&self, delay: f64) -> bool {
        (2.0..(self.buffer.len() - 3) as f64).contains(&delay)
    }

    #[inline(always)]
    fn sample(&self, i: usize) -> f64 {
        self.buffer[i & (self.buffer.len() - 1)]
    }

    /// What went in `delay` samples ago, read between samples by a cubic (read by straight lines, a
    /// loop's feedback dulled its tail more at 44.1 kHz than at 96); within a sample of what just
    /// went in, by a straight line, as there is nothing newer to read round.
    #[inline(always)]
    pub(super) fn read(&self, delay: f64) -> f64 {
        if delay < 2.0 {
            return self.glance(delay);
        }
        let (i, part) = self.place(delay);
        hermite(self.sample(i - 1), self.sample(i), self.sample(i + 1), self.sample(i + 2), part)
    }

    /// Read by a straight line, for what is heard once and doesn't go round.
    #[inline(always)]
    pub(super) fn glance(&self, delay: f64) -> f64 {
        let (i, part) = self.place(delay);
        self.sample(i) + (self.sample(i + 1) - self.sample(i)) * part
    }

    /// Read as clips are, its top end whole, however it moves: for a sound heard as it is. It reaches
    /// `WHOLE` samples to either side, so no nearer than that.
    pub(super) fn whole(&self, delay: f64) -> f64 {
        let (i, part) = self.place(delay);
        super::stretch::sinc(i as f64 + part, 1.0, |k| [self.sample(k as usize), 0.0])[0]
    }

    #[inline(always)]
    pub(super) fn write(&mut self, x: f64) {
        self.buffer[self.at] = x;
        self.at = (self.at + 1) & (self.buffer.len() - 1);
    }

    pub(super) fn clear(&mut self) {
        self.buffer.fill(0.0);
    }
}
