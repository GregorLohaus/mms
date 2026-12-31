//! A sound as two, a quarter of a cycle apart at every frequency: what a frequency shifter turns
//! round to move every partial by the same number of Hz, and what tells how far a sound swings
//! without riding its waves (the length of the two). Two chains of allpasses do it, each passing
//! every frequency whole and turning it further the higher it is, one keeping a quarter turn behind
//! the other. That costs no latency, where a linear-phase Hilbert transformer that reaches down to
//! 20 Hz is a thousand samples late, but turns both from the sound itself, by a few cycles along the
//! spectrum: mixed with it they notch it there.
//!
//! The chains are the ones nearest a quarter turn for how many sections they have, as far off at
//! their worst all the way from the lowest frequency asked for to the highest: the tangent of half
//! the angle between them is Zolotarev's best rational approximation of the sign function, whose
//! poles Jacobi's elliptic functions give (the 90° networks of Bode's and Moog's frequency shifters;
//! S. D. Bedrosian, "Normalized design of 90° phase-difference networks", 1960), taken to samples by
//! the bilinear transform, the frequencies bent to meet it.

use std::f64::consts::{FRAC_PI_2, PI};

/// Two chains of `N` first-order allpasses each, a quarter turn apart over a band. Each section more
/// in both takes off about 10 dB of what is left of the other sideband over a band of ten octaves.
#[derive(Clone, Copy)]
pub struct Quarter<const N: usize> {
    /// Each section's coefficient, the first chain's and the second's side by side.
    turns: [[f64; 2]; N],
}

impl<const N: usize> Quarter<N> {
    /// For what lies between `low` and `high` Hz at `rate`.
    pub fn new(low: f64, high: f64, rate: f64) -> Self {
        let bent = |hz: f64| (PI * hz.clamp(1.0, rate * 0.49) / rate).tan();
        let (low, high) = (bent(low), bent(high));
        let ratio = low / high;
        // Where the 2N poles are, low to high, the chains taking turns.
        let period = quarter_period(ratio);
        let pole = |k: usize| low * tangent((2 * k + 1) as f64 * period / (4 * N) as f64, ratio);
        let turn = |k: usize| (pole(k) - 1.0) / (pole(k) + 1.0);
        // The chain with the lowest is the one behind.
        Self { turns: std::array::from_fn(|s| [turn(2 * s + 1), turn(2 * s)]) }
    }
}

/// What the chains of a [`Quarter`] hold of one sound.
#[derive(Clone, Copy)]
pub struct Pair<const N: usize> {
    /// The last that went into each section, and in `out` what came out of the last.
    held: [[f64; 2]; N],
    out: [f64; 2],
}

impl<const N: usize> Default for Pair<N> {
    fn default() -> Self {
        Self { held: [[0.0; 2]; N], out: [0.0; 2] }
    }
}

impl<const N: usize> Pair<N> {
    /// `x` turned by the chains, and the same a quarter of a cycle behind it: a cosine becomes a
    /// cosine and a sine.
    pub fn run(&mut self, quarter: &Quarter<N>, x: f64) -> [f64; 2] {
        let mut x = [x; 2];
        for s in 0..N {
            // What came out of this section last went into the next.
            let after = if s + 1 < N { self.held[s + 1] } else { self.out };
            let was = std::mem::replace(&mut self.held[s], x);
            let a = quarter.turns[s];
            x = [a[0] * (x[0] - after[0]) + was[0], a[1] * (x[1] - after[1]) + was[1]];
        }
        self.out = x;
        x
    }
}

/// The complete elliptic integral K of the modulus whose complement is `complement`.
fn quarter_period(complement: f64) -> f64 {
    let (mut a, mut b) = (1.0, complement);
    while (a - b).abs() > 1e-15 * a {
        (a, b) = ((a + b) * 0.5, (a * b).sqrt());
    }
    FRAC_PI_2 / a
}

/// Jacobi's sc(u), the tangent of the amplitude of `u`, for the modulus whose complement is
/// `complement`, by the arithmetic-geometric mean.
fn tangent(u: f64, complement: f64) -> f64 {
    const MOST: usize = 16;
    let (mut a, mut b) = (1.0, complement);
    let mut shares = [0.0; MOST];
    let mut n = 0;
    while n < MOST && (a - b).abs() > 1e-15 * a {
        let (mean, half) = ((a + b) * 0.5, (a - b) * 0.5);
        shares[n] = half / mean;
        b = (a * b).sqrt();
        a = mean;
        n += 1;
    }
    let mut angle = a * u * (1u64 << n) as f64;
    for share in shares[..n].iter().rev() {
        angle = (angle + (share * angle.sin()).asin()) * 0.5;
    }
    angle.tan()
}
