//! The passive tone stack of a guitar amplifier: three pots and three capacitors between two tubes,
//! each pot moving what the others do. It is the circuit itself, by the transfer function D. Yeh and
//! J. Smith worked out for it ("Discretization of the '59 Fender Bassman tone stack", DAFx-06), one
//! filter of the third order whatever the parts are.

use rustfft::num_complex::Complex64;

use super::convolve::level;

/// What a tone stack is made of, in ohms and farads.
#[derive(Clone, Copy)]
pub(super) struct Parts {
    /// The pots, and the resistor that slopes the lows and the middle against the highs.
    pub treble: f64,
    pub bass: f64,
    pub middle: f64,
    pub slope: f64,
    /// The capacitors before each pot.
    pub treble_cap: f64,
    pub bass_cap: f64,
    pub middle_cap: f64,
}

/// b0 to b3 over a0 to a3, of s or of z^-1.
type Ratio = ([f64; 4], [f64; 4]);

impl Parts {
    /// What it passes with the pots turned to `bass`, `middle` and `treble` (0 to 1), as a ratio of
    /// polynomials in s.
    fn analog(&self, [bass, middle, treble]: [f64; 3]) -> Ratio {
        let Self { treble: r1, bass: r2, middle: r3, slope: r4, treble_cap: c1, bass_cap: c2, middle_cap: c3 } = *self;
        // The Bass is an audio pot, the ear's turning: a tenth of it in the middle.
        let (l, m, t) = (100f64.powf(bass - 1.0), middle, treble);
        let (c12, c13, c23, c123) = (c1 * c2, c1 * c3, c2 * c3, c1 * c2 * c3);
        // What the middle pot's wiper does, twice in each: m - m².
        let wiper = (m - m * m) * r3 * r3;
        let b1 = t * c1 * r1 + m * c3 * r3 + l * (c1 + c2) * r2 + (c1 + c2) * r3;
        let b2 = t * (c12 + c13) * r1 * r4 + wiper * (c13 + c23) + m * c13 * r1 * r3 + l * (c12 * r1 * r2 + (c12 + c13) * r2 * r4) + l * m * (c13 + c23) * r2 * r3 + c12 * r1 * r3 + (c12 + c13) * r3 * r4;
        let b3 = c123 * ((l * m * r2 * r3 + wiper) * (r1 + r4) + t * r1 * r4 * ((1.0 - m) * r3 + l * r2));
        let a1 = c1 * r1 + (c1 + c2) * r3 + (c2 + c3) * r4 + m * c3 * r3 + l * (c1 + c2) * r2;
        let a2 = m * (c13 * r1 * r3 - c23 * r3 * r4) + wiper * (c13 + c23) + l * m * (c13 + c23) * r2 * r3 + l * (c12 * r1 * r2 + (c12 + c13 + c23) * r2 * r4) + (c12 + c13) * r1 * r4 + (c12 + c13 + c23) * r3 * r4 + c12 * r1 * r3;
        let a3 = c123 * ((l * m * r2 * r3 + wiper) * (r1 + r4) + r1 * r4 * ((1.0 - m) * r3 + l * r2));
        ([0.0, b1, b2, b3], [1.0, a1, a2, a3])
    }
}

/// `p`(x) for a polynomial from its lowest coefficient up.
fn at(p: &[f64; 4], x: Complex64) -> Complex64 {
    p.iter().rev().fold(Complex64::new(0.0, 0.0), |sum, c| sum * x + c)
}

/// A stack with its pots turned.
#[derive(Clone, Copy)]
pub(super) struct ToneStack {
    parts: Parts,
    /// What makes up for what the stack takes, its pots in the middle: the tube after it does.
    level: f64,
    ratio: Ratio,
    /// What that moves by each sample, on its way to where the pots were turned.
    step: Ratio,
    moves: bool,
}

/// What a stack holds of what went through it.
#[derive(Clone, Copy, Default)]
pub(super) struct Charges([f64; 3]);

impl ToneStack {
    pub(super) fn new(parts: Parts) -> Self {
        let (b, a) = parts.analog([0.5; 3]);
        let level = 1.0 / level(|hz| {
            let s = Complex64::new(0.0, std::f64::consts::TAU * hz);
            (at(&b, s) / at(&a, s)).norm_sqr()
        });
        Self { parts, level, ratio: ([1.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]), step: ([0.0; 4], [0.0; 4]), moves: false }
    }

    /// Turns the pots (`[bass, middle, treble]`, 0 to 1), for a sound at `rate`.
    pub(super) fn turn(&mut self, pots: [f64; 3], rate: f64) {
        let (b, a) = self.parts.analog(pots);
        // The bilinear transform: s is `c` (1 - z^-1) / (1 + z^-1).
        let c = 2.0 * rate;
        let z = |p: [f64; 4]| {
            let [p0, p1, p2, p3] = [p[0], p[1] * c, p[2] * c * c, p[3] * c * c * c];
            [p0 + p1 + p2 + p3, 3.0 * p0 + p1 - p2 - 3.0 * p3, 3.0 * p0 - p1 - p2 + 3.0 * p3, p0 - p1 + p2 - p3]
        };
        let (b, a) = (z(b), z(a));
        self.ratio = (b.map(|b| b / a[0] * self.level), a.map(|a0| a0 / a[0]));
    }

    /// The way there over `samples` (or all at once), for a stretch to be run by; it is there itself
    /// then. Turned a step a stretch the highs would be heard to.
    pub(super) fn stretch(&mut self, pots: [f64; 3], rate: f64, samples: Option<usize>) -> Self {
        let from = self.ratio;
        self.turn(pots, rate);
        let Some(n) = samples else { return *self };
        let step = |to: [f64; 4], from: [f64; 4]| std::array::from_fn(|i| (to[i] - from[i]) / n as f64);
        Self { ratio: from, step: (step(self.ratio.0, from.0), step(self.ratio.1, from.1)), moves: true, ..*self }
    }

    #[inline]
    pub(super) fn run(&mut self, x: f64, charges: &mut Charges) -> f64 {
        if self.moves {
            self.ratio.0.iter_mut().zip(self.step.0).for_each(|(b, step)| *b += step);
            self.ratio.1.iter_mut().zip(self.step.1).for_each(|(a, step)| *a += step);
        }
        let ((b, a), z) = (&self.ratio, &mut charges.0);
        let y = b[0] * x + z[0];
        z[0] = b[1] * x - a[1] * y + z[1];
        z[1] = b[2] * x - a[2] * y + z[2];
        z[2] = b[3] * x - a[3] * y;
        y
    }

    /// What it makes of a tone at `hz`.
    pub(super) fn passes(&self, hz: f64, rate: f64) -> Complex64 {
        let back = Complex64::from_polar(1.0, -std::f64::consts::TAU * hz / rate);
        at(&self.ratio.0, back) / at(&self.ratio.1, back)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARTS: Parts = Parts { treble: 250e3, bass: 1e6, middle: 25e3, slope: 56e3, treble_cap: 250e-12, bass_cap: 20e-9, middle_cap: 20e-9 };

    #[test]
    fn each_pot_moves_its_own_part() {
        // How much 100 Hz, 500 Hz and 4 kHz move, in dB, as a pot goes from 2 to 8.
        let moves = |pot: usize| {
            let of = |to: f64| {
                let mut pots = [0.5; 3];
                pots[pot] = to;
                let mut stack = ToneStack::new(PARTS);
                stack.turn(pots, 192000.0);
                [100.0, 500.0, 4000.0].map(|hz| 20.0 * stack.passes(hz, 192000.0).norm().log10())
            };
            let (low, high) = (of(0.2), of(0.8));
            std::array::from_fn::<f64, 3, _>(|i| high[i] - low[i])
        };
        let [bass, middle, treble] = [0, 1, 2].map(moves);
        assert!(bass[0] > 5.0 && bass[2].abs() < 1.0, "the Bass moves {bass:.1?} dB");
        assert!(middle[1] > 3.0 && middle[2] > 0.3, "the Middle moves {middle:.1?} dB");
        assert!(treble[2] > 5.0 && treble[0].abs() < 1.0, "the Treble moves {treble:.1?} dB");
    }
}
