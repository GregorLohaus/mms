//! The EQ: eight bands, each a cascade of second-order sections designed from analog ones; and what
//! a band is, for the Dynamic EQ to play its bands with too.

use std::f64::consts::{FRAC_1_SQRT_2, PI, SQRT_2, TAU};

use super::dsp::{Block, Context, Effect, STRETCH, db_to_gain, param, peak};
use crate::model::eq;

/// The most sections an EQ band runs: a band-pass or a flat-topped bell at 48 dB an octave.
const SECTIONS: usize = 8;

/// How long a band takes to be switched on or off, or to become one of another type, slope or
/// place, in seconds: what it was fades into what it is.
pub(super) const SWITCH: f64 = 0.01;
/// The longest a setting takes to where it is put, in seconds: a little over a frame of the screen.
pub(super) const GLIDE: f64 = 0.02;

/// An analog section, (b2 s² + b1 s + b0) / (a2 s² + a1 s + a0) as `[b2, b1, b0]` and
/// `[a2, a1, a0]`, its frequencies as multiples of `freq`.
#[derive(Default, Clone, Copy, Debug)]
struct Analog {
    b: [f64; 3],
    a: [f64; 3],
    freq: f64,
}

impl Analog {
    /// Its power at `hz`.
    #[cfg(test)]
    fn power(&self, hz: f64) -> f64 {
        analog_power(self.b, hz / self.freq) / analog_power(self.a, hz / self.freq)
    }
}

/// The power of the analog polynomial c2 s² + c1 s + c0 at s = jw.
fn analog_power([c2, c1, c0]: [f64; 3], w: f64) -> f64 {
    (c0 - c2 * w * w).powi(2) + (c1 * w).powi(2)
}

/// Where along the unit circle a section is matched to its analog one besides 0 Hz and Nyquist:
/// at its own frequency, or here where that is higher. Matched at its own frequency close to
/// Nyquist, a section is forced through two close points and its skirt below bends to get there
/// (Välimäki & Reiss 2016, p. 24): a +12 dB bell at 18 kHz came out 2 dB high at 8.7 kHz at
/// 44.1 kHz matched at 0.9 π, within 0.7 dB everywhere matched here.
const MATCH_MAX: f64 = 0.6 * PI;
/// Where a pair of analog poles or zeros rings (in radians a sample) for its digital one to be put
/// where the analog's is, up to the first, or fitted to the analog's power, from the second: past
/// Nyquist it would fold back below it. Changing over at one point instead, a 48 dB bell swept
/// past 11.8 kHz jumped 3 dB at 20 kHz.
const PLACED: [f64; 2] = [PI, 1.05 * PI];
/// How damped the zeros are (the poles, where those are the more damped) that are put where the
/// analog's are, and that are fitted: three points say little of where a sharp pair lies. Always
/// fitted, a 48 dB high shelf at 14 kHz with a Q of 6 came out 13 dB off at 44.1 kHz and a 48 dB
/// bell at 18 kHz with a Q of 4 more than 20.
const SHARP: [f64; 2] = [0.05, 0.35];

/// The terms of a digital polynomial c0 + c1 z⁻¹ + c2 z⁻²'s power along the unit circle at ω,
/// P0 φ0 + P1 φ1 + P2 φ2 with φ1 = sin²(ω/2), φ0 = 1 − φ1 and φ2 = 4 φ0 φ1 (as Vicanek writes it).
fn power_terms([c0, c1, c2]: [f64; 3]) -> [f64; 3] {
    [(c0 + c1 + c2).powi(2), (c0 - c1 + c2).powi(2), -4.0 * c0 * c2]
}

/// φ0, φ1 and φ2 at ω.
fn phis(w: f64) -> [f64; 3] {
    let p1 = (0.5 * w).sin().powi(2);
    [1.0 - p1, p1, 4.0 * (1.0 - p1) * p1]
}

fn at([p0, p1, p2]: [f64; 3], [f0, f1, f2]: [f64; 3]) -> f64 {
    p0 * f0 + p1 * f1 + p2 * f2
}

/// The minimum-phase polynomial whose power has these terms. Terms that no real polynomial has
/// (the fit asking for less than nothing between its points) give the nearest that keeps 0 Hz
/// and Nyquist as they are.
fn from_power([p0, p1, p2]: [f64; 3]) -> [f64; 3] {
    let (r0, r1) = (p0.max(0.0).sqrt(), p1.max(0.0).sqrt());
    let w = 0.5 * (r0 + r1);
    let p2 = p2.max(-w * w);
    let c0 = 0.5 * (w + (w * w + p2).sqrt());
    let c2 = if c0 > 0.0 { -p2 / (4.0 * c0) } else { 0.0 };
    [c0, 0.5 * (r0 - r1), c2]
}

/// The digital polynomial with its roots where the analog c2 s² + c1 s + c0 (or c1 s + c0) has
/// them, z = e^sT.
fn placed([c2, c1, c0]: [f64; 3], w0: f64) -> [f64; 3] {
    if c2 == 0.0 {
        return [1.0, -(-c0 / c1 * w0).exp(), 0.0];
    }
    let half = 0.5 * c1 / c2;
    let apart = half * half - c0 / c2;
    if apart >= 0.0 {
        let (e1, e2) = (((-half + apart.sqrt()) * w0).exp(), ((-half - apart.sqrt()) * w0).exp());
        [1.0, -(e1 + e2), e1 * e2]
    } else {
        let r = (-half * w0).exp();
        [1.0, -2.0 * r * ((-apart).sqrt() * w0).cos(), r * r]
    }
}

/// The polynomial of degree two or less whose power is `p0` at 0 Hz, `p1` at Nyquist and `pm`
/// where φ is `m`; as far as `sure` (0 to 1) says, the one with its roots where `analog`'s are
/// and that power at 0 Hz.
fn fit([p0, p1, pm]: [f64; 3], m: [f64; 3], analog: [f64; 3], w0: f64, sure: f64) -> [f64; 3] {
    let fitted = [p0, p1, (pm - p0 * m[0] - p1 * m[1]) / m[2]];
    if sure == 0.0 {
        return from_power(fitted);
    }
    let own = power_terms(placed(analog, w0));
    from_power(std::array::from_fn(|i| fitted[i] + sure * (own[i] * p0 / own[0] - fitted[i])))
}

/// From 1 at `from` or less down to 0 at `to` or more, smoothly.
fn fading([from, to]: [f64; 2], x: f64) -> f64 {
    let t = ((to - x) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Whether a pair rings low enough for its digital one to be put where it is (see `PLACED`), 0 to 1.
fn rings_below([c2, c1, c0]: [f64; 3], w0: f64) -> f64 {
    if c2 == 0.0 {
        return 1.0;
    }
    let half = 0.5 * c1 / c2;
    fading(PLACED, (c0 / c2 - half * half).max(0.0).sqrt() * w0)
}

fn times([a0, a1, a2]: [f64; 3], [b0, b1, b2]: [f64; 3]) -> [f64; 3] {
    [a0 * b0, a0 * b1 + a1 * b0, a0 * b2 + a1 * b1 + a2 * b0]
}

/// How damped the roots of c2 s² + c1 s + c0 (or c1 s + c0) are and how high they lie: ζ (1 or
/// more for real ones) and ω. None where it has none, or one on the frequency axis.
fn shape([c2, c1, c0]: [f64; 3]) -> Option<(f64, f64)> {
    if c0 <= 0.0 || c1 <= 0.0 {
        return None;
    }
    if c2 == 0.0 {
        return Some((1.0, c0 / c1));
    }
    Some((c1 / (2.0 * (c0 * c2).sqrt()), (c0 / c2).sqrt()))
}

/// Whether 1 + a1 z⁻¹ + a2 z⁻² (over a0) has its roots inside the unit circle.
fn stable([a0, a1, a2]: [f64; 3]) -> bool {
    let (a1, a2) = (a1 / a0, a2 / a0);
    a0 > 0.0 && a2.abs() < 1.0 - 1e-12 && a1.abs() < 1.0 + a2 - 1e-12
}

/// The analog section b(s)/a(s), its frequencies as multiples of `w0` (in radians a sample),
/// as digital numerator and denominator: the poles where the analog's are (z = e^sT, as long
/// as they ring below Nyquist), zeros the analog has at 0 Hz, on the frequency axis or close to it
/// where its are, and the rest of the zeros so the power is the analog's at 0 Hz, at Nyquist and at
/// `w0` (Vicanek, "Matched Second Order Digital Filters", 2016).
fn matched(b: [f64; 3], a: [f64; 3], w0: f64) -> ([f64; 3], [f64; 3]) {
    // 0 Hz, Nyquist and the third point, and φ at each.
    let wm = w0.min(MATCH_MAX);
    let points = [(0.0, [1.0, 0.0, 0.0]), (PI, [0.0, 1.0, 0.0]), (wm, phis(wm))];
    let m = points[2].1;
    let analog_at = |c: [f64; 3]| points.map(|(w, _)| analog_power(c, w / w0));
    let (num_at, den_at) = (analog_at(b), analog_at(a));
    let below = rings_below(a, w0);
    let den = if below == 1.0 { placed(a, w0) } else { fit(den_at, m, a, w0, below) };
    let den_terms = power_terms(den);
    // The power the numerator is to have at each point.
    let target: [f64; 3] = std::array::from_fn(|i| num_at[i] / den_at[i] * at(den_terms, points[i].1));
    let [b2, b1, b0] = b;
    // Zeros at 0 Hz, or on the frequency axis below Nyquist, stay exactly where they are: the
    // fit alone would leave a cut's second zero off 0 Hz or a notch's off its frequency.
    let wz = (b0 / b2).sqrt() * w0;
    let num = if b0 == 0.0 && b1 == 0.0 {
        // (1 − z⁻¹)² has a power of 16 at Nyquist.
        times([1.0, -2.0, 1.0], [(target[1] / 16.0).sqrt(), 0.0, 0.0])
    } else if b0 == 0.0 {
        // One zero at 0 Hz, whose power is 4 φ1, and a free one: rising from 0 Hz as the analog's
        // does and matched at `wm`. Matched at Nyquist instead, a 48 dB band-pass at 15 kHz
        // (eight such sections) came out 7.3 dB high on its skirt at 5.4 kHz.
        let p0 = (b1 / (a[2] * w0)).powi(2) * den_terms[0];
        let p1 = (target[2] / (4.0 * m[1]) - p0 * m[0]) / m[1];
        times([1.0, -1.0, 0.0], from_power([p0, p1, 0.0]))
    } else if b1 == 0.0 && b2 > 0.0 && wz < PI {
        let pair = [1.0, -2.0 * wz.cos(), 1.0];
        times(pair, [(target[0] / power_terms(pair)[0]).sqrt(), 0.0, 0.0])
    } else {
        let sure = shape(b).map_or(0.0, |(zeta, _)| fading(SHARP, zeta) * rings_below(b, w0));
        fit(target, m, b, w0, sure)
    };
    (num, den)
}

/// `analog` made digital by the bilinear transform with its frequency where it belongs: for a
/// section whose fitted poles would not be stable.
fn bilinear(analog: &Analog, sr: f64) -> ([f64; 3], [f64; 2]) {
    let k = (PI * analog.freq.min(sr * 0.49) / sr).tan();
    let z = |[c2, c1, c0]: [f64; 3]| [c2 + c1 * k + c0 * k * k, 2.0 * (c0 * k * k - c2), c2 - c1 * k + c0 * k * k];
    let (b, a) = (z(analog.b), z(analog.a));
    (b.map(|c| c / a[0]), [a[1] / a[0], a[2] / a[0]])
}

/// One digital section, normalised so a0 is 1, and what it holds for each side.
#[derive(Default, Clone, Copy)]
struct Section {
    /// Its coefficients as they are, stepping towards `to` while a band glides.
    b: [f64; 3],
    a: [f64; 2],
    to: ([f64; 3], [f64; 2]),
    step: ([f64; 3], [f64; 2]),
    /// The last two inputs and outputs of each side: direct form I, which carries a change of
    /// coefficients more quietly than the transposed second form did (a bell swept 60 Hz–12 kHz
    /// left 13 dB less above 12 kHz, its Q jumping 13 dB less).
    z: [[f64; 4]; 2],
}

impl Section {
    /// `analog` made digital so its power follows the analog's up to Nyquist, rather than being
    /// squeezed into it as the bilinear transform does (Välimäki & Reiss 2016, section 5.2).
    /// The sharper of its pairs (the less damped, or of two damped alike the lower), the poles or
    /// the zeros, goes where the analog's is, the other is fitted unless it is sharp too: a cut's
    /// zeros, a boost's poles, a shelf's lower pair.
    fn design(&mut self, analog: &Analog, sr: f64) {
        let w0 = TAU * analog.freq / sr;
        let sharper = |(zeta, w): (f64, f64), (than_zeta, than_w): (f64, f64)| zeta < than_zeta - 1e-9 || (zeta < than_zeta + 1e-9 && w < than_w);
        let (b, a) = match (shape(analog.b), shape(analog.a)) {
            (Some(zeros), Some(poles)) if sharper(zeros, poles) => {
                let (a, b) = matched(analog.a, analog.b, w0);
                (b, a)
            }
            _ => matched(analog.b, analog.a, w0),
        };
        self.to = if stable(a) { (b.map(|c| c / a[0]), [a[1] / a[0], a[2] / a[0]]) } else { bilinear(analog, sr) };
    }

    /// Starts towards its new coefficients, there in `len` samples (at once for none).
    fn ramp(&mut self, len: usize) {
        if len == 0 {
            (self.b, self.a) = self.to;
            return;
        }
        let n = len as f64;
        self.step = (std::array::from_fn(|i| (self.to.0[i] - self.b[i]) / n), std::array::from_fn(|i| (self.to.1[i] - self.a[i]) / n));
    }

    /// A sample nearer its new coefficients, at them on the `last`.
    fn tick(&mut self, last: bool) {
        if last {
            (self.b, self.a) = self.to;
        } else {
            for i in 0..3 {
                self.b[i] += self.step.0[i];
            }
            for i in 0..2 {
                self.a[i] += self.step.1[i];
            }
        }
    }

    /// Its power at `hz`.
    fn power(&self, hz: f64, sr: f64) -> f64 {
        let w = TAU * hz / sr;
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let [b0, b1, b2] = self.b;
        let [a1, a2] = self.a;
        let (nr, ni) = (b0 + b1 * c1 + b2 * c2, b1 * s1 + b2 * s2);
        let (dr, di) = (1.0 + a1 * c1 + a2 * c2, a1 * s1 + a2 * s2);
        (nr * nr + ni * ni) / (dr * dr + di * di)
    }

    fn run(&mut self, x: f64, ch: usize) -> f64 {
        let [b0, b1, b2] = self.b;
        let [a1, a2] = self.a;
        let z = &mut self.z[ch];
        // What the input adds last, so a cascade's sections wait on each other no longer than
        // they must.
        let y = (b1 * z[0] + b2 * z[1] - a1 * z[2] - a2 * z[3]) + b0 * x;
        *z = [x, z[0], y, z[2]];
        y
    }
}

/// An EQ band as sections one after another, each designed from an analog one.
#[derive(Default, Clone, Copy)]
struct Cascade {
    analog: [Analog; SECTIONS],
    sections: [Section; SECTIONS],
    count: usize,
    /// How many samples its sections still step towards their new coefficients.
    left: usize,
}

impl Cascade {
    fn push(&mut self, b: [f64; 3], a: [f64; 3], freq: f64, sr: f64) {
        if self.count < SECTIONS {
            self.analog[self.count] = Analog { b, a, freq };
            self.sections[self.count].design(&self.analog[self.count], sr);
            self.count += 1;
        }
    }

    /// A Butterworth shelf of `order` at `freq` (its step halfway there, in dB), `gain` dB below
    /// it for a low shelf, above it for a high one: its poles and zeros on circles either side of
    /// `freq`, the gain's `order`-th root apart, so the step is as steep as a filter of that order.
    /// The sharpest section's damping goes as `q` has it (Butterworth at 0.707); at order 2 it is
    /// the textbook shelf.
    fn shelf(&mut self, high: bool, freq: f64, gain: f64, q: f64, order: usize, sr: f64) {
        let g = 10f64.powf(gain / 20.0);
        let g = if high { 1.0 / g } else { g };
        let (rz, rp) = (g.powf(0.5 / order as f64), g.powf(-0.5 / order as f64));
        // A high shelf is a low one of the inverse gain, lifted by the gain.
        let mut lift = if high { 1.0 / g } else { 1.0 };
        for (zeta, second) in butterworth(order, q) {
            if second {
                self.push([lift, 2.0 * zeta * rz * lift, rz * rz * lift], [1.0, 2.0 * zeta * rp, rp * rp], freq, sr);
            } else {
                self.push([0.0, lift, rz * lift], [0.0, 1.0, rp], freq, sr);
            }
            lift = 1.0;
        }
    }

    /// Sets the band, keeping what its sections hold.
    fn set(&mut self, band: &EqBand, sr: f64) {
        let freq = (band.freq as f64).clamp(10.0, sr * 0.49);
        let (gain, q) = (band.gain as f64, (band.q as f64).max(0.05));
        let order = ((band.slope / 6.0).round() as usize).clamp(1, SECTIONS);
        self.count = 0;
        match band.kind {
            eq::LOW_SHELF | eq::HIGH_SHELF => self.shelf(band.kind == eq::HIGH_SHELF, freq, gain, q, order, sr),
            eq::LOW_CUT | eq::HIGH_CUT => {
                let low = band.kind == eq::HIGH_CUT;
                for (zeta, second) in butterworth(order, q) {
                    match (second, low) {
                        (true, true) => self.push([0.0, 0.0, 1.0], [1.0, 2.0 * zeta, 1.0], freq, sr),
                        (true, false) => self.push([1.0, 0.0, 0.0], [1.0, 2.0 * zeta, 1.0], freq, sr),
                        (false, true) => self.push([0.0, 0.0, 1.0], [0.0, 1.0, 1.0], freq, sr),
                        (false, false) => self.push([0.0, 1.0, 0.0], [0.0, 1.0, 1.0], freq, sr),
                    }
                }
            }
            eq::BAND_PASS => {
                // A section falls 6 dB an octave each side; as many as the slope takes, each wider so
                // they still pass half the power a Q's width apart.
                let q = q * (2f64.powf(1.0 / order as f64) - 1.0).sqrt();
                for _ in 0..order {
                    self.push([0.0, 1.0 / q, 0.0], [1.0, 1.0 / q, 1.0], freq, sr);
                }
            }
            eq::NOTCH => {
                // Deeper and squarer the steeper: a notch for each 12 dB an octave, each narrower so
                // they still let through half the power a Q's width apart.
                let n = order.div_ceil(2);
                let half = 2f64.powf(-1.0 / n as f64);
                let q = q * (half / (1.0 - half)).sqrt();
                for _ in 0..n {
                    self.push([1.0, 0.0, 1.0], [1.0, 1.0 / q, 1.0], freq, sr);
                }
            }
            // Two bells of half the gain, one as much wider as the other is narrower: together they
            // still have half the gain a Q's width apart, whatever the gain, and at this much
            // (k with 4k² = ½(k² + 1)²) their sides are half as steep there as one bell's.
            _ if order == 1 => {
                for q in [q * (1.0 + SQRT_2), q / (1.0 + SQRT_2)] {
                    self.bell(freq, 0.5 * gain, q, sr);
                }
            }
            _ if order == 2 => self.bell(freq, gain, q, sr),
            _ => self.band_shelf(freq, gain, q, order, sr),
        }
    }

    /// The textbook bell: `gain` dB at `freq` and half of it a Q's width apart.
    fn bell(&mut self, freq: f64, gain: f64, q: f64, sr: f64) {
        let a = 10f64.powf(gain / 40.0);
        self.push([1.0, a / q, 1.0], [1.0, 1.0 / (a * q), 1.0], freq, sr);
    }

    /// A bell steeper than 12: the band a Q's width about `freq` lifted or cut flat across
    /// by a Butterworth shelf of `order` wrapped around `freq` (its p = q (s + 1/s); Orfanidis 2005,
    /// Holters & Zölzer 2006), so `freq` has all of `gain` and the band's edges half of it, however
    /// narrow. Each pair of the shelf's becomes one above `freq` and one below, an odd order's
    /// single one a bell.
    fn band_shelf(&mut self, freq: f64, gain: f64, q: f64, order: usize, sr: f64) {
        let g = 10f64.powf(gain / 20.0);
        let (rz, rp) = (g.powf(0.5 / order as f64), g.powf(-0.5 / order as f64));
        // A pair p² + 2ζ r p + r² wrapped: how far above and below `freq` its two lie, and how
        // damped both are.
        let wrap = |r: f64, zeta: f64| {
            let m = (r / q).powi(2);
            let apart = (0.5 * (4.0 + m + ((4.0 + m).powi(2) - 16.0 * zeta * zeta * m).sqrt())).sqrt();
            (0.5 * (apart + (apart * apart - 4.0).max(0.0).sqrt()), zeta * r / q / apart)
        };
        for (zeta, second) in butterworth(order, FRAC_1_SQRT_2) {
            if !second {
                self.push([1.0, rz / q, 1.0], [1.0, rp / q, 1.0], freq, sr);
                continue;
            }
            let ((up_z, zeta_z), (up_p, zeta_p)) = (wrap(rz, zeta), wrap(rp, zeta));
            for (z, p) in [(up_z, up_p), (1.0 / up_z, 1.0 / up_p)] {
                // As multiples of the frequency between the two, where the section is matched:
                // matched at `freq`, a wide 48 dB bell at 15 kHz came out 6 dB off.
                let own = (z * p).sqrt();
                let (z, p) = (z / own, p / own);
                self.push([1.0, 2.0 * zeta_z * z, z * z], [1.0, 2.0 * zeta_p * p, p * p], freq * own, sr);
            }
        }
    }

    /// Its gain in dB at `hz`.
    fn response(&self, hz: f64, sr: f64) -> f64 {
        to_db(self.sections[..self.count].iter().map(|s| s.power(hz, sr)).product())
    }

    /// The analog band's gain in dB at `hz`, which the sections are made to follow.
    #[cfg(test)]
    fn analog_response(&self, hz: f64) -> f64 {
        to_db(self.analog[..self.count].iter().map(|s| s.power(hz)).product())
    }

    /// Starts its sections towards what `set` made them, there in `len` samples.
    fn ramp(&mut self, len: usize) {
        for s in &mut self.sections[..self.count] {
            s.ramp(len);
        }
        self.left = len;
    }

    /// Has its sections hold what they would if side `ch` had been at `x` all along, so that a
    /// filter starting in the middle of a sound isn't hit by that sound's beginning.
    fn settle(&mut self, mut x: f64, ch: usize) {
        for s in &mut self.sections[..self.count] {
            let y = x * s.b.iter().sum::<f64>() / (1.0 + s.a[0] + s.a[1]);
            s.z[ch] = [x, x, y, y];
            x = y;
        }
    }

    /// Steps its sections a sample nearer what they are going to.
    fn tick(&mut self) {
        if self.left > 0 {
            self.left -= 1;
            for s in &mut self.sections[..self.count] {
                s.tick(self.left == 0);
            }
        }
    }

    fn run(&mut self, x: f64, ch: usize) -> f64 {
        self.sections[..self.count].iter_mut().fold(x, |x, s| s.run(x, ch))
    }
}

/// A power in dB, floored at −300.
fn to_db(power: f64) -> f64 {
    10.0 * power.max(1e-30).log10()
}

/// A Butterworth filter of `order` as its sections: each one's damping and whether it is of the
/// second order (the first-order one, for an odd order, last). The sharpest, nearest the cutoff,
/// is damped as `q` has it, Butterworth at 0.707.
fn butterworth(order: usize, q: f64) -> impl Iterator<Item = (f64, bool)> {
    let pairs = (1..=order / 2).map(move |k| {
        let zeta = ((2 * k - 1) as f64 * PI / (2 * order) as f64).sin();
        (if k == 1 { zeta * FRAC_1_SQRT_2 / q } else { zeta }, true)
    });
    pairs.chain((order % 2 == 1).then_some((1.0, false)))
}

/// One EQ band's settings, as the effect and its editor read them from the parameters.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct EqBand {
    pub kind: usize,
    pub freq: f32,
    pub gain: f32,
    pub q: f32,
    /// How steep its sides are, in dB an octave.
    pub slope: f32,
    /// Where it works: both sides, the middle, the sides, the left or the right.
    pub place: usize,
}

impl EqBand {
    /// Each slot's band, when it is switched on, from an EQ's parameter values.
    pub fn read(params: &[f32]) -> [Option<EqBand>; eq::BANDS] {
        std::array::from_fn(|i| EqBand::at(params, eq::band(i, 0)))
    }

    /// The band whose parameters start at `first`, when it is switched on.
    pub fn at(params: &[f32], first: usize) -> Option<EqBand> {
        let p = |field: usize, fallback: f64| param(params, first + field, fallback) as f32;
        (p(eq::ON, 0.0) >= 0.5).then(|| EqBand { kind: p(eq::TYPE, 0.0).round() as usize, freq: p(eq::FREQ, 1000.0), gain: p(eq::GAIN, 0.0), q: p(eq::Q, 0.7), slope: slope_db(p(eq::SLOPE, eq::SLOPE_12 as f64)), place: (p(eq::PLACE, 0.0).round() as usize).min(eq::RIGHT) })
    }

    /// It with its gain moved `by` dB.
    pub fn moved(self, by: f32) -> EqBand {
        EqBand { gain: self.gain + by, ..self }
    }

    /// This band's response in dB at each frequency.
    pub fn curve(&self, freqs: &[f32], sample_rate: f32) -> Vec<f32> {
        let mut filter = Cascade::default();
        filter.set(self, sample_rate as f64);
        filter.ramp(0);
        freqs.iter().map(|f| filter.response(*f as f64, sample_rate as f64) as f32).collect()
    }
}

/// A slope's dB an octave from its choice.
fn slope_db(choice: f32) -> f32 {
    eq::SLOPE_DB[(choice.round().max(0.0) as usize).min(eq::SLOPE_DB.len() - 1)]
}

/// The middle and the sides of a pair of samples.
fn to_mid_side(l: f64, r: f64) -> (f64, f64) {
    ((l + r) * 0.5, (l - r) * 0.5)
}

/// The left and the right of the middle and the sides.
fn from_mid_side(mid: f64, side: f64) -> (f64, f64) {
    (mid + side, mid - side)
}

/// The EQ's response in dB at each frequency for each place it is drawn for, as the editor
/// draws them: Stereo alone while every band works on both sides; the middle and the sides
/// where a band works on one of them, the left and the right where one works on one side, each
/// what its Stereo bands and its own do. With bands on the middle or the sides and on one side
/// too, what goes in one comes out a little in the other, which these leave out.
pub fn eq_curves(bands: &[EqBand], freqs: &[f32], sample_rate: f32) -> Vec<(usize, Vec<f32>)> {
    let used = |a: usize, b: usize| bands.iter().any(|band| band.place == a || band.place == b);
    let mut places = Vec::new();
    if used(eq::MID, eq::SIDE) {
        places.extend([eq::MID, eq::SIDE]);
    }
    if used(eq::LEFT, eq::RIGHT) {
        places.extend([eq::LEFT, eq::RIGHT]);
    }
    if places.is_empty() {
        places.push(eq::STEREO);
    }
    places
        .into_iter()
        .map(|place| {
            let on: Vec<EqBand> = bands.iter().filter(|b| b.place == eq::STEREO || b.place == place).copied().collect();
            (place, eq_curve(&on, freqs, sample_rate))
        })
        .collect()
}

/// The combined response in dB at each frequency of bands on the same signal.
pub fn eq_curve(bands: &[EqBand], freqs: &[f32], sample_rate: f32) -> Vec<f32> {
    let mut total = vec![0.0; freqs.len()];
    for band in bands {
        for (t, db) in total.iter_mut().zip(band.curve(freqs, sample_rate)) {
            *t += db;
        }
    }
    total
}

/// A setting on its way to where it is put. Automated or modulated, it is put somewhere new every
/// block and is there by the block's end. Dragged, it moves once a frame of the screen, and typed
/// or loaded it jumps: it then takes as long as it had stood still, up to `GLIDE`, so a drag's
/// steps join up rather than being heard one by one.
#[derive(Default, Clone, Copy)]
pub(super) struct Ease {
    at: f64,
    to: f64,
    /// How many samples it still takes, and how many ago it was last put somewhere new.
    left: usize,
    still: usize,
}

impl Ease {
    /// Already where it is put, having stood there.
    pub(super) fn at(to: f64) -> Self {
        Self { at: to, to, left: 0, still: usize::MAX }
    }

    /// Puts it at `to` for a block of `len` samples, there in `most` at the latest.
    pub(super) fn aim(&mut self, to: f64, len: usize, most: usize) {
        if to != self.to {
            self.left = self.still.min(most).max(len).max(1);
            self.to = to;
            self.still = 0;
        }
        self.still = self.still.saturating_add(len);
    }

    /// Where it is `len` samples on.
    pub(super) fn step(&mut self, len: usize) -> f64 {
        if self.left <= len {
            (self.at, self.left) = (self.to, 0);
        } else {
            self.at += (self.to - self.at) * len as f64 / self.left as f64;
            self.left -= len;
        }
        self.at
    }
}

/// What comes out of the bands, turned up or down: a gain set in dB that glides there.
#[derive(Clone, Copy)]
pub(super) struct Output {
    db: Ease,
    /// The gain a stretch started from, what it changes by a sample, how many samples in it is, and
    /// the gain it gets to.
    from: f64,
    step: f64,
    into: usize,
    to: f64,
}

impl Output {
    pub(super) fn new(db: f64) -> Self {
        let gain = db_to_gain(db);
        Self { db: Ease::at(db), from: gain, step: 0.0, into: 0, to: gain }
    }

    /// Puts it at `db` for a block of `len` samples.
    pub(super) fn aim(&mut self, db: f64, len: usize, sr: f64) {
        self.db.aim(db, len, (GLIDE * sr) as usize);
    }

    /// Starts the next stretch of `len` samples.
    pub(super) fn move_on(&mut self, len: usize) {
        self.from = self.to;
        if self.db.left > 0 {
            self.to = db_to_gain(self.db.step(len));
        }
        (self.step, self.into) = ((self.to - self.from) / len as f64, 0);
    }

    /// The next sample's gain.
    pub(super) fn next(&mut self) -> f64 {
        self.into += 1;
        self.from + self.step * self.into as f64
    }
}

/// From what was to what is, `left` of `whole` samples still to go: no corner at either end.
pub(super) fn crossed(was: (f64, f64), now: (f64, f64), left: usize, whole: usize) -> (f64, f64) {
    let t = left as f64 / whole as f64;
    let old = t * t * (3.0 - 2.0 * t);
    (now.0 + (was.0 - now.0) * old, now.1 + (was.1 - now.1) * old)
}

/// A band as it plays: what it is set to (nothing while it is off) and its filter.
#[derive(Default, Clone, Copy)]
struct Playing {
    band: Option<EqBand>,
    filter: Cascade,
}

impl Playing {
    fn new(band: Option<EqBand>, sr: f64) -> Self {
        let mut playing = Self { band, ..Default::default() };
        if let Some(band) = &band {
            playing.filter.set(band, sr);
            playing.filter.ramp(0);
        }
        playing
    }

    /// Whether it becomes `band` by its filter's coefficients moving there: the same type, slope
    /// and place, or off as it is.
    fn glides_to(&self, band: &Option<EqBand>) -> bool {
        let shape = |b: &EqBand| (b.kind, b.slope, b.place);
        self.band.as_ref().map(shape) == band.as_ref().map(shape)
    }

    /// Has its filter start as if it had heard `l` and `r` all along.
    fn settle(&mut self, l: f64, r: f64) {
        let (a, b) = if self.band.is_some_and(|b| matches!(b.place, eq::MID | eq::SIDE)) { to_mid_side(l, r) } else { (l, r) };
        self.filter.settle(a, 0);
        self.filter.settle(b, 1);
    }

    fn run(&mut self, l: f64, r: f64) -> (f64, f64) {
        let Some(band) = &self.band else { return (l, r) };
        let filter = &mut self.filter;
        filter.tick();
        match band.place {
            // The middle or the sides alone: the two taken apart, one filtered, put back. A Stereo
            // band takes nothing apart.
            eq::MID | eq::SIDE => {
                let (mid, side) = to_mid_side(l, r);
                if band.place == eq::MID { from_mid_side(filter.run(mid, 0), side) } else { from_mid_side(mid, filter.run(side, 1)) }
            }
            eq::LEFT => (filter.run(l, 0), r),
            eq::RIGHT => (l, filter.run(r, 1)),
            _ => (filter.run(l, 0), filter.run(r, 1)),
        }
    }

    /// What its filter lets through of its place alone: of the middle of a sound, say, and nothing of
    /// its sides. Nothing while it is off.
    fn pick(&mut self, l: f64, r: f64) -> (f64, f64) {
        let Some(band) = &self.band else { return (0.0, 0.0) };
        let filter = &mut self.filter;
        filter.tick();
        match band.place {
            eq::MID => from_mid_side(filter.run(to_mid_side(l, r).0, 0), 0.0),
            eq::SIDE => from_mid_side(0.0, filter.run(to_mid_side(l, r).1, 1)),
            eq::LEFT => (filter.run(l, 0), 0.0),
            eq::RIGHT => (0.0, filter.run(r, 1)),
            _ => (filter.run(l, 0), filter.run(r, 1)),
        }
    }
}

/// How far a band's gain has to be moved for its filter to follow, in dB: less can't be heard, and a
/// gain dying away would have it designed again for as long as it takes.
const BARELY: f64 = 1e-4;

/// One of an EQ's bands: as it is and, for a while after a switch, as it was before.
#[derive(Default, Clone, Copy)]
pub(super) struct Slot {
    now: Playing,
    was: Playing,
    /// How many samples what it was still fades for.
    fading: usize,
    /// Its frequency and Q in octaves and its gain in dB, on their way.
    freq: Ease,
    gain: Ease,
    q: Ease,
    /// How far its gain is moved from where it is set, in dB: a Dynamic EQ's.
    by: f64,
}

impl Slot {
    /// Has it become `band` over a block of `len` samples and what follows; at once with nothing
    /// played yet (`first`). A switch while another still fades waits for it.
    pub(super) fn aim(&mut self, band: Option<EqBand>, len: usize, first: bool, sr: f64) {
        if self.now.glides_to(&band) {
            if let Some(band) = band {
                let most = (GLIDE * sr) as usize;
                self.freq.aim((band.freq as f64).log2(), len, most);
                self.gain.aim(band.gain as f64, len, most);
                self.q.aim((band.q as f64).log2(), len, most);
            }
        } else if self.fading == 0 {
            self.was = self.now;
            self.now = Playing::new(band.map(|b| b.moved(self.by as f32)), sr);
            self.fading = if first { 0 } else { (SWITCH * sr) as usize };
            if let Some(band) = band {
                (self.freq, self.gain, self.q) = (Ease::at((band.freq as f64).log2()), Ease::at(band.gain as f64), Ease::at((band.q as f64).log2()));
            }
        }
    }

    /// Has its filter step to where its settings are `len` samples on, its gain moved `by` dB from
    /// where it is set: coefficients changed a stretch at a time buzzed at the stretch rate as a band
    /// was swept.
    pub(super) fn move_on(&mut self, by: f64, len: usize, sr: f64) {
        let moved = (by - self.by).abs() > BARELY || by == 0.0 && self.by != 0.0;
        if self.freq.left == 0 && self.gain.left == 0 && self.q.left == 0 && !moved {
            return;
        }
        self.by = by;
        let (freq, gain, q) = (self.freq.step(len).exp2(), self.gain.step(len), self.q.step(len).exp2());
        if let Some(band) = &mut self.now.band {
            (band.freq, band.gain, band.q) = (freq as f32, (gain + by) as f32, q as f32);
            self.now.filter.set(band, sr);
            self.now.filter.ramp(len);
        }
    }

    pub(super) fn run(&mut self, l: f64, r: f64, sr: f64) -> (f64, f64) {
        self.play(l, r, sr, Playing::run)
    }

    /// What it lets through of its place alone (see `Playing::pick`).
    pub(super) fn pick(&mut self, l: f64, r: f64, sr: f64) -> (f64, f64) {
        self.play(l, r, sr, Playing::pick)
    }

    fn play(&mut self, l: f64, r: f64, sr: f64, how: impl Fn(&mut Playing, f64, f64) -> (f64, f64)) -> (f64, f64) {
        if self.fading == 0 {
            return how(&mut self.now, l, r);
        }
        let whole = (SWITCH * sr) as usize;
        if self.fading == whole {
            self.now.settle(l, r);
        }
        let (was, now) = (how(&mut self.was, l, r), how(&mut self.now, l, r));
        self.fading -= 1;
        crossed(was, now, self.fading + 1, whole)
    }
}

pub struct Eq {
    sample_rate: f64,
    slots: [Slot; eq::BANDS],
    /// Nothing before there was a block.
    output: Option<Output>,
    last: Option<super::Probe>,
}

impl Eq {
    pub(super) fn new(sample_rate: f64) -> Self {
        Self { sample_rate, slots: [Slot::default(); eq::BANDS], output: None, last: None }
    }
}

impl Effect for Eq {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let input = peak(buf, ctx.len);
        let sr = self.sample_rate;
        for (slot, band) in self.slots.iter_mut().zip(EqBand::read(params)) {
            slot.aim(band, ctx.len, self.output.is_none(), sr);
        }
        let db = param(params, eq::OUTPUT, 0.0);
        let output = self.output.get_or_insert_with(|| Output::new(db));
        output.aim(db, ctx.len, sr);
        for start in (0..ctx.len).step_by(STRETCH) {
            let end = (start + STRETCH).min(ctx.len);
            for slot in &mut self.slots {
                slot.move_on(0.0, end - start, sr);
            }
            output.move_on(end - start);
            for i in start..end {
                let (l, r) = self.slots.iter_mut().fold((buf.l[i] as f64, buf.r[i] as f64), |(l, r), slot| slot.run(l, r, sr));
                let out = output.next();
                buf.l[i] = (l * out) as f32;
                buf.r[i] = (r * out) as f32;
            }
        }
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: 1.0, ..Default::default() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::dsp::SLICE;

    fn ctx(len: usize) -> Context {
        Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len, tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 }
    }

    fn band(kind: usize, freq: f32, gain: f32) -> EqBand {
        EqBand { kind, freq, gain, q: 0.7, slope: 12.0, place: 0 }
    }

    #[test]
    fn a_gain_moved_every_block_glides_rather_than_buzzing() {
        // The EQ's output swung ±6 dB at 6 Hz, as a modulator would, its value given once a block:
        // stepping every 64 samples, it buzzed at 750 Hz each side of a 1 kHz tone, 46 dB under it.
        let mut eq = Eq::new(48000.0);
        let mut params: Vec<f32> = crate::model::Device::create("EQ", crate::model::Uid(1)).unwrap().params.iter().map(|p| p.denormalize(p.value)).collect();
        let mut out = Vec::new();
        for block in 0..1500 {
            params[eq::OUTPUT] = (6.0 * (std::f64::consts::TAU * 6.0 * (block * SLICE) as f64 / 48000.0).sin()) as f32;
            let mut buf = Block::default();
            for i in 0..SLICE {
                let t = (block * SLICE + i) as f64 / 48000.0;
                let v = (0.1 * (std::f64::consts::TAU * 1000.0 * t).sin()) as f32;
                (buf.l[i], buf.r[i]) = (v, v);
            }
            eq.process(&ctx(SLICE), &params, &mut buf);
            out.extend_from_slice(&buf.l);
        }
        // The buzz lies around 1 kHz ± 750 Hz, spread by the swing; the tone and its swing, within 60 Hz of it.
        use rustfft::num_complex::Complex;
        let n = 65536;
        let mut spectrum: Vec<Complex<f64>> = out[out.len() - n..].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        rustfft::FftPlanner::new().plan_fft_forward(n).process(&mut spectrum);
        let energy = |from: f64, to: f64| spectrum[(from * n as f64 / 48000.0) as usize..(to * n as f64 / 48000.0) as usize].iter().map(|c| c.norm_sqr()).sum::<f64>();
        let buzz = 10.0 * ((energy(200.0, 300.0) + energy(1700.0, 1800.0)) / energy(940.0, 1060.0)).log10();
        assert!(buzz < -80.0, "the block rate {buzz:.1} dB under the tone");
    }

    #[test]
    fn eq_curves_match_their_settings() {
        let shelves = [band(eq::LOW_SHELF, 150.0, 6.0), band(eq::HIGH_SHELF, 6000.0, -6.0)];
        let curve = eq_curve(&shelves, &[40.0, 1000.0, 15000.0], 48000.0);
        assert!((curve[0] - 6.0).abs() < 0.7 && curve[1].abs() < 1.0 && (curve[2] + 6.0).abs() < 0.7, "{curve:?}");
        let bell = eq_curve(&[EqBand { q: 4.0, ..band(eq::BELL, 1000.0, 9.0) }], &[1000.0, 600.0], 48000.0);
        assert!((bell[0] - 9.0).abs() < 0.1 && bell[1] < 2.0, "a narrow bell boosts its frequency and little beside it: {bell:?}");
        let cut = eq_curve(&[band(eq::LOW_CUT, 200.0, 0.0), EqBand { q: 4.0, ..band(eq::NOTCH, 3000.0, 0.0) }], &[50.0, 1000.0, 3000.0], 48000.0);
        assert!(cut[0] < -18.0 && cut[1].abs() < 1.0 && cut[2] < -30.0, "a low cut and a notch take out their frequencies: {cut:?}");
    }

    /// A band's response in dB at each frequency, at 48 kHz.
    fn band_db(kind: usize, freq: f32, gain: f32, q: f32, slope: f32, at: &[f32]) -> Vec<f64> {
        EqBand { kind, freq, gain, q, slope, place: 0 }.curve(at, 48000.0).into_iter().map(f64::from).collect()
    }

    #[test]
    fn a_bands_slope_sets_how_steep_its_sides_are() {
        for slope in eq::SLOPE_DB {
            let (s, order) = (slope as f64, slope as f64 / 6.0);
            // A cut: 3 dB down at its frequency, then falling as a Butterworth filter of its order.
            let cut = band_db(eq::LOW_CUT, 1000.0, 0.0, FRAC_1_SQRT_2 as f32, slope, &[1000.0, 125.0, 62.5]);
            assert!((cut[0] + 3.01).abs() < 0.05, "{slope} dB: {:.2} dB at the cutoff", cut[0]);
            assert!((cut[1] - cut[2] - s).abs() < 0.5, "{slope} dB: {:.1} dB an octave far below", cut[1] - cut[2]);
            assert!((cut[1] + 10.0 * (1.0 + 8f64.powf(2.0 * order)).log10()).abs() < 0.5, "{slope} dB: {:.1} dB three octaves down", cut[1]);
            let high = band_db(eq::HIGH_CUT, 1000.0, 0.0, FRAC_1_SQRT_2 as f32, slope, &[1000.0, 8000.0]);
            assert!((high[0] + 3.01).abs() < 0.05 && high[1] < -15.0 * order + 3.0, "{slope} dB high cut: {high:?}");
            // A band-pass: all of its frequency, half the power a Q's width apart, then each side falling
            // as steeply as the slope.
            let q = 2.0f32;
            let edge = |up: bool| 1000.0 * ((1.0 + 0.25 / (q * q)).sqrt() + if up { 0.5 / q } else { -0.5 / q });
            let pass = band_db(eq::BAND_PASS, 1000.0, 0.0, q, slope, &[1000.0, edge(false), edge(true), 1000.0 / 32.0, 1000.0 / 64.0]);
            assert!(pass[0].abs() < 0.01 && (pass[1] + 3.01).abs() < 0.05 && (pass[2] + 3.01).abs() < 0.05, "{slope} dB band-pass: {pass:?}");
            assert!((pass[3] - pass[4] - s).abs() < 0.5, "{slope} dB: the band-pass's side falls {:.1} dB an octave", pass[3] - pass[4]);
            // A notch: nothing at its frequency, half the power at the same edges.
            let notch = band_db(eq::NOTCH, 1000.0, 0.0, q, slope, &[1000.0, edge(false), edge(true)]);
            assert!(notch[0] < -60.0 && (notch[1] + 3.01).abs() < 0.05 && (notch[2] + 3.01).abs() < 0.05, "{slope} dB notch: {notch:?}");
            // A shelf: half its step at its frequency, steeper the higher the slope.
            let shelf = band_db(eq::LOW_SHELF, 1000.0, 24.0, FRAC_1_SQRT_2 as f32, slope, &[1000.0, 20.0, 20000.0, 840.0, 1190.0]);
            assert!((shelf[0] - 12.0).abs() < 0.05 && (shelf[1] - 24.0).abs() < 0.5 && shelf[2].abs() < 0.5, "{slope} dB shelf: {shelf:?}");
            assert!(shelf[3] - shelf[4] > 0.9 * s * 0.5 * 0.5, "{slope} dB: the shelf's step falls {:.1} dB in the half-octave around it", shelf[3] - shelf[4]);
            // A bell: all its gain at its frequency; at any slope but 12, flat across its band.
            let bell = band_db(eq::BELL, 1000.0, 12.0, 0.5, slope, &[1000.0, 600.0, 1660.0, 20.0, 20000.0]);
            assert!((bell[0] - 12.0).abs() < 0.05 && bell[3].abs() < 1.0 && bell[4].abs() < 1.0, "{slope} dB bell: {bell:?}");
            if slope >= 24.0 {
                assert!(bell[1] > 10.5 && bell[2] > 10.5, "{slope} dB: flat across its band: {bell:?}");
            }
        }
    }

    /// An EQ's parameters with only these bands on, each (kind, freq, gain, q, slope choice).
    fn only(bands: &[(usize, f32, f32, f32, usize)]) -> Vec<f32> {
        let mut params: Vec<f32> = crate::model::Device::create("EQ", crate::model::Uid(1)).unwrap().params.iter().map(|p| p.denormalize(p.value)).collect();
        for b in 0..eq::BANDS {
            params[eq::band(b, eq::ON)] = 0.0;
        }
        for (b, (kind, freq, gain, q, slope)) in bands.iter().enumerate() {
            for (field, v) in [(eq::ON, 1.0), (eq::TYPE, *kind as f32), (eq::FREQ, *freq), (eq::GAIN, *gain), (eq::Q, *q), (eq::SLOPE, *slope as f32), (eq::PLACE, 0.0)] {
                params[eq::band(b, field)] = v;
            }
        }
        params
    }

    /// The left side of `input` through an EQ at `rate`, `edit` changing its parameters before each block.
    fn through(rate: f64, mut edit: impl FnMut(usize, &mut Vec<f32>), input: &[f32]) -> Vec<f32> {
        let mut fx = Eq::new(rate);
        let mut params = Vec::new();
        let ctx = Context { sample_rate: rate as f32, ..ctx(SLICE) };
        input
            .chunks(SLICE)
            .enumerate()
            .flat_map(|(k, chunk)| {
                edit(k, &mut params);
                let mut buf = Block::default();
                buf.l[..chunk.len()].copy_from_slice(chunk);
                buf.r[..chunk.len()].copy_from_slice(chunk);
                fx.process(&Context { len: chunk.len(), ..ctx }, &params, &mut buf);
                buf.l[..chunk.len()].to_vec()
            })
            .collect()
    }

    /// Hann-windowed power spectrum of the last power of two of `x`.
    fn spectrum(x: &[f32]) -> Vec<f64> {
        use rustfft::num_complex::Complex;
        let n = x.len().next_power_of_two() / 2;
        let x = &x[x.len() - n..];
        let mut spec: Vec<Complex<f64>> = x.iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        rustfft::FftPlanner::new().plan_fft_forward(n).process(&mut spec);
        spec[..n / 2].iter().map(|c| c.norm_sqr()).collect()
    }

    /// The worst gap in dB between a band and its analog prototype from `from` to `top` Hz, where
    /// the prototype is above `floor` dB.
    fn worst(band: &EqBand, sr: f64, from: f64, top: f64, floor: f64) -> (f64, f64) {
        let mut c = Cascade::default();
        c.set(band, sr);
        c.ramp(0);
        let mut worst = (0.0f64, 0.0);
        let mut f = from;
        while f <= top {
            let (digital, analog) = (c.response(f, sr), c.analog_response(f));
            if analog > floor && (digital - analog).abs() > worst.0.abs() {
                worst = (digital - analog, f);
            }
            f *= 1.01;
        }
        worst
    }

    #[test]
    fn bands_follow_their_analog_prototypes_up_to_nyquist() {
        // Made digital by the bilinear transform, a band was squeezed into the frequencies below
        // Nyquist: at 44.1 kHz a +12 dB bell at 15 kHz (Q 0.7) was 7.9 dB under its analog self at
        // 20 kHz, a −12 dB one at 18 kHz (Q 2) 8.4 dB over it, a +12 dB high shelf at 15 kHz 3.3 dB
        // over, a 12 dB high cut at 15 kHz 16.7 dB under, a 12 dB band-pass there 22.5 dB under, a
        // Q 2 notch at 15 kHz 8.1 dB too narrow. Matched to the prototype, bells and shelves of every
        // slope from 30 Hz to 20 kHz at 44.1, 48 and 96 kHz are within 2 dB of it up to 20 kHz and
        // 1.2 dB up to 16 kHz (2.2 and 1.4 dB with only one pair of a sharp section where the
        // analog's is); cuts, band-passes and notches within 3 dB up to 16 kHz, 8.5 dB (a 48 dB
        // band-pass at 10 kHz, at 19.96 kHz) above. A band at a sixteenth of the rate or lower is
        // within 0.5 dB of it up to an eighth.
        let f = |kind, freq, gain, q, slope| EqBand { kind, freq, gain, q, slope, place: 0 };
        let mut off = Vec::new();
        for sr in [44100.0, 48000.0, 96000.0] {
            for freq in [30.0, 200.0, 1000.0, 5000.0, 10000.0, 15000.0, 18000.0, 20000.0] {
                for slope in eq::SLOPE_DB {
                    let mut bands = vec![f(eq::LOW_CUT, freq, 0.0, 0.707, slope), f(eq::HIGH_CUT, freq, 0.0, 0.707, slope), f(eq::BAND_PASS, freq, 0.0, 2.0, slope), f(eq::NOTCH, freq, 0.0, 2.0, slope)];
                    for gain in [-15.0, -6.0, 6.0, 15.0] {
                        bands.push(f(eq::LOW_SHELF, freq, gain, 0.707, slope));
                        bands.push(f(eq::HIGH_SHELF, freq, gain, 0.707, slope));
                        for q in [0.5, 2.0, 7.0] {
                            bands.push(f(eq::BELL, freq, gain, q, slope));
                        }
                    }
                    for band in bands {
                        let cut = matches!(band.kind, eq::LOW_CUT | eq::HIGH_CUT | eq::BAND_PASS | eq::NOTCH) as usize;
                        let checks = [(20000.0f64.min(sr * 0.499), -40.0, if cut == 1 { 8.5 } else { 2.0 }), (16000.0f64.min(sr * 0.499), -40.0, if cut == 1 { 3.0 } else { 1.2 }), (sr / 8.0, -20.0, 0.5)];
                        for (c, (top, floor, most)) in checks.into_iter().enumerate() {
                            if c == 2 && freq as f64 > sr / 16.0 {
                                continue;
                            }
                            let (e, at) = worst(&band, sr, 20.0, top, floor);
                            if e.abs() >= most {
                                off.push(format!("{band:?} at {sr}: {e:+.2} dB at {at:.0} Hz, below {top:.0} Hz"));
                            }
                        }
                    }
                }
            }
        }
        assert!(off.is_empty(), "{} bands off their prototypes:\n{}", off.len(), off.join("\n"));
    }

    #[test]
    fn sharp_shelves_and_narrow_bells_follow_their_prototypes_too() {
        // With only the sharper pair of each section where the analog's is and the other fitted at
        // three points, a high shelf with a Q of 6 fell short at its upper peak or dip: 8 dB off at
        // 8 kHz, up to 12.9 dB at 14 kHz. A Q 18 bell at 20 kHz was 2.2 dB off.
        for sr in [44100.0, 48000.0] {
            for freq in [2000.0, 5000.0, 8000.0, 10000.0, 12000.0, 14000.0] {
                for gain in [-15.0, -6.0, 6.0, 15.0] {
                    let shelves = eq::SLOPE_DB.map(|slope| (EqBand { q: 6.0, slope, ..band(eq::HIGH_SHELF, freq, gain) }, if freq > 8000.0 { [7.0, 3.5] } else { [1.5, 1.0] }));
                    let bell = (EqBand { q: 18.0, ..band(eq::BELL, freq + 6000.0, gain) }, [0.6, 0.2]);
                    for (band, most) in shelves.into_iter().chain([bell]) {
                        for (top, most) in [20000.0, 16000.0].into_iter().zip(most) {
                            let (e, at) = worst(&band, sr, 200.0, top, -40.0);
                            assert!(e.abs() < most, "{band:?} at {sr}: {e:+.2} dB at {at:.0} Hz, below {top:.0} Hz");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_swept_band_changes_smoothly_near_nyquist() {
        // A pair passing Nyquist is put where the analog's is below it and fitted above: changed
        // over at one point, a 48 dB bell swept past 11.8 kHz jumped 3.2 dB at 20 kHz.
        for slope in eq::SLOPE_DB {
            for q in [0.7f32, 1.5] {
                for gain in [6.0, 18.0] {
                    let mut last: Option<[f64; 8]> = None;
                    let mut freq = 6000.0f32;
                    while freq < 20000.0 {
                        let mut c = Cascade::default();
                        c.set(&EqBand { q, slope, ..band(eq::BELL, freq, gain) }, 44100.0);
                        c.ramp(0);
                        let off: [f64; 8] = std::array::from_fn(|i| c.response(6000.0 + 2000.0 * i as f64, 44100.0) - c.analog_response(6000.0 + 2000.0 * i as f64));
                        if let Some(last) = last {
                            let jump = off.iter().zip(&last).fold(0f64, |m, (a, b)| m.max((a - b).abs()));
                            assert!(jump < 1.0, "{slope} dB, Q {q}, {gain:+} dB: jumps {jump:.2} dB at {freq:.0} Hz");
                        }
                        last = Some(off);
                        freq *= 1.002;
                    }
                }
            }
        }
    }

    #[test]
    fn a_bell_has_its_gain_and_width_at_any_slope_and_q() {
        // Made of two shelves, one either side, a bell at another slope than 12 couldn't be narrow:
        // at 24 dB an octave and a Q of 5 +12 dB gave 6.9 dB over 3.3 octaves, at 6 dB and a Q of 0.7
        // 11.5 dB over the whole range.
        for slope in eq::SLOPE_DB {
            for q in [0.3f32, 0.7, 2.0, 5.0, 18.0] {
                for gain in [-24.0f32, 3.0, 12.0] {
                    let edge = |up: f32| 1000.0 * ((1.0 + 0.25 / (q * q)).sqrt() + up * 0.5 / q);
                    let db = band_db(eq::BELL, 1000.0, gain, q, slope, &[1000.0, edge(-1.0), edge(1.0)]);
                    let gain = gain as f64;
                    assert!((db[0] - gain).abs() < 0.05 && (db[1] - 0.5 * gain).abs() < 0.2 && (db[2] - 0.5 * gain).abs() < 0.2, "{slope} dB, Q {q}, {gain:+} dB: {db:?}");
                }
            }
        }
        // How far it falls between 3% inside and 3% outside its edge: at 6 dB half as much as at 12,
        // and the more the steeper.
        let falls = |slope| {
            let db = band_db(eq::BELL, 1000.0, 3.0, 1.0, slope, &[1618.0 / 1.03, 1618.0 * 1.03]);
            db[0] - db[1]
        };
        let (gentle, bell) = (falls(6.0), falls(12.0));
        assert!((gentle / bell - 0.5).abs() < 0.03, "at 6 dB it falls {gentle:.3} dB, at 12 {bell:.3}");
        assert!(eq::SLOPE_DB.windows(2).all(|s| falls(s[1]) > 1.2 * falls(s[0])));
    }

    /// The loudest of `x` from sample `from` on above 4 kHz, in dBFS.
    fn click(x: &[f32], from: usize) -> f64 {
        let mut high = Cascade::default();
        high.set(&EqBand { slope: 48.0, ..band(eq::LOW_CUT, 4000.0, 0.0) }, 48000.0);
        high.ramp(0);
        20.0 * x.iter().enumerate().map(|(i, v)| (i, high.run(*v as f64, 0).abs())).filter(|(i, _)| *i >= from).fold(1e-15, |m, (_, v)| v.max(m)).log10()
    }

    #[test]
    fn a_band_switched_doesnt_click() {
        // A 1 kHz tone at −6 dBFS, a band switched at 0.5 s: jumping from one filter to the other, a
        // bell switched off clicked at −14 dBFS above 4 kHz, a 48 dB low cut's switching on at −23 and
        // overshot the tone by 15 dB, its going to 12 dB clicked at −15, a bell's going to the
        // sides at −22.
        let tone: Vec<f32> = (0..48000).map(|i| 0.5 * (TAU * 1000.0 * i as f64 / 48000.0).sin() as f32).collect();
        type Bands<'a> = &'a [(usize, f32, f32, f32, usize, usize)];
        let bell = (eq::BELL, 1000.0, 6.0, 0.7, 1, eq::STEREO);
        let cut = (eq::LOW_CUT, 100.0, 0.0, 0.7, 5, eq::STEREO);
        let cases: [(&str, Bands, Bands); 7] = [
            ("bell on", &[], &[bell]),
            ("bell off", &[bell], &[]),
            ("cut on", &[], &[cut]),
            ("cut off", &[cut], &[]),
            ("cut to 12 dB", &[(eq::LOW_CUT, 200.0, 0.0, 0.7, 5, eq::STEREO)], &[(eq::LOW_CUT, 200.0, 0.0, 0.7, 1, eq::STEREO)]),
            ("bell to shelf", &[bell], &[(eq::LOW_SHELF, 1000.0, 6.0, 0.7, 1, eq::STEREO)]),
            ("bell to the sides", &[bell], &[(eq::BELL, 1000.0, 6.0, 0.7, 1, eq::SIDE)]),
        ];
        for (name, from, to) in cases {
            let (from, to) = (placed(from), placed(to));
            let out = through(48000.0, |k, p| *p = if k * SLICE < 24000 { from.clone() } else { to.clone() }, &tone);
            let clicks = click(&out, 20000);
            assert!(clicks < -85.0, "{name}: {clicks:.1} dBFS above 4 kHz");
            let (loudest, before) = (out[24000..].iter().fold(0f32, |m, v| m.max(v.abs())), out[12000..24000].iter().chain(&out[36000..]).fold(0f32, |m, v| m.max(v.abs())));
            assert!(loudest < 1.15 * before, "{name}: {loudest:.2} over {before:.2}");
        }
        // Off while the sound stops and on again: what it held rang on at −14 dBFS.
        let mut stops = tone.clone();
        stops[12000..].fill(0.0);
        let on = placed(&[(eq::BELL, 100.0, 12.0, 4.0, 1, eq::STEREO)]);
        let out = through(48000.0, |k, p| *p = if (9600..30000).contains(&(k * SLICE)) { placed(&[]) } else { on.clone() }, &stops);
        assert!(out[24000..].iter().all(|v| *v == 0.0), "a band switched on in silence stays silent");
    }

    #[test]
    fn a_dragged_band_moves_as_one() {
        // A 1 kHz tone through a band dragged for two seconds, its values given 60 times a second as
        // the screen gives them: there within a block each time, a bell's gain moved 12 dB a second
        // left the steps 48 dB under the tone (more than 150 Hz from it), a low cut swept two octaves
        // a second 35 dB.
        let tone: Vec<f32> = (0..96000).map(|i| 0.5 * (TAU * 1000.0 * i as f64 / 48000.0).sin() as f32).collect();
        let secs = |k: usize| ((k * SLICE) as f32 / 48000.0 * 60.0).floor() / 60.0;
        type Dragged<'a> = Box<dyn Fn(usize) -> Vec<f32> + 'a>;
        let cases: [(&str, Dragged<'_>, f64); 2] = [
            ("gain", Box::new(|k| only(&[(eq::BELL, 1000.0, -12.0 + 12.0 * secs(k), 0.7, 1)])), -65.0),
            ("low cut", Box::new(|k| only(&[(eq::LOW_CUT, 250.0 * 4f32.powf(secs(k)), 0.0, 0.7, 3)])), -52.0),
        ];
        for (name, params, most) in cases {
            let spec = spectrum(&through(48000.0, |k, p| *p = params(k), &tone));
            let bin = |hz: usize| hz * spec.len() * 2 / 48000;
            let beside = 10.0 * ((spec[1..bin(850)].iter().sum::<f64>() + spec[bin(1150)..].iter().sum::<f64>()) / spec[1..].iter().sum::<f64>()).log10();
            assert!(beside < most, "{name} dragged: {beside:.1} dB beside the tone");
        }
    }

    #[test]
    fn bands_off_or_flat_pass_the_signal_as_it_is() {
        let input: Vec<f32> = (0..48000).map(|i| ((i as f32 * 0.031).sin() * 0.5 + (i as f32 * 0.7).sin() * 0.3) * if i % 977 == 0 { 1.5 } else { 1.0 }).collect();
        let off = through(48000.0, |_, p| *p = only(&[]), &input);
        assert_eq!(off, input, "with every band off the EQ leaves the samples alone");
        let flat = through(48000.0, |_, p| *p = only(&[(eq::BELL, 200.0, 0.0, 4.0, 1), (eq::LOW_SHELF, 90.0, 0.0, 0.7, 5), (eq::HIGH_SHELF, 9000.0, 0.0, 0.7, 3), (eq::BELL, 15000.0, 0.0, 0.5, 5), (eq::BELL, 3000.0, 0.0, 1.0, 3)]), &input);
        let gap = flat.iter().zip(&input).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(gap < 1e-5, "bells and shelves at 0 dB pass it within {gap}");
    }

    /// Both sides of an input through an EQ at `rate` set to `params`.
    fn pair(rate: f64, params: &[f32], l: &[f32], r: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let mut fx = Eq::new(rate);
        let ctx = Context { sample_rate: rate as f32, ..ctx(SLICE) };
        let (mut out_l, mut out_r) = (Vec::new(), Vec::new());
        for (l, r) in l.chunks(SLICE).zip(r.chunks(SLICE)) {
            let mut buf = Block::default();
            buf.l[..l.len()].copy_from_slice(l);
            buf.r[..r.len()].copy_from_slice(r);
            fx.process(&Context { len: l.len(), ..ctx }, params, &mut buf);
            out_l.extend_from_slice(&buf.l[..l.len()]);
            out_r.extend_from_slice(&buf.r[..r.len()]);
        }
        (out_l, out_r)
    }

    /// Asserts an impulse's response at `sr` is `drawn` within 0.1 dB from 20 Hz to 20 kHz, where
    /// that is above −60 dB, and says at how many bins it looked.
    fn plays_as_drawn(response: &[f32], sr: f64, drawn: &[(usize, Vec<f32>)], place: usize, said: &str) -> usize {
        let n = response.len();
        let mut played: Vec<rustfft::num_complex::Complex<f64>> = response.iter().map(|v| rustfft::num_complex::Complex::new(*v as f64, 0.0)).collect();
        rustfft::FftPlanner::new().plan_fft_forward(n).process(&mut played);
        let curve = &drawn.iter().find(|(p, _)| *p == place).unwrap_or_else(|| panic!("{said}: no {} curve", eq::PLACES[place])).1;
        let mut checked = 0;
        for (k, c) in played[..n / 2].iter().enumerate().skip(1) {
            let hz = k as f64 * sr / n as f64;
            if !(20.0..=20000.0).contains(&hz) {
                continue;
            }
            let (heard, drawn) = (10.0 * c.norm_sqr().log10(), curve[k] as f64);
            if drawn > -60.0 {
                assert!((heard - drawn).abs() < 0.1, "{said} at {sr}, {hz:.0} Hz: plays {heard:.2} dB, drawn {drawn:.2}");
                checked += 1;
            }
        }
        checked
    }

    /// Bands at their places (`only`'s, then each one's place).
    fn placed(bands: &[(usize, f32, f32, f32, usize, usize)]) -> Vec<f32> {
        let mut params = only(&bands.iter().map(|b| (b.0, b.1, b.2, b.3, b.4)).collect::<Vec<_>>());
        for (b, band) in bands.iter().enumerate() {
            params[eq::band(b, eq::PLACE)] = band.5 as f32;
        }
        params
    }

    fn bins(n: usize, sr: f64) -> Vec<f32> {
        (0..n / 2).map(|k| (k as f64 * sr / n as f64) as f32).collect()
    }

    #[test]
    fn the_drawn_curve_is_what_plays() {
        // An impulse through the EQ, its spectrum against the curve the editor draws, at 44.1 and
        // 48 kHz: the curve comes from the very coefficients the bands run.
        for sr in [44100.0, 48000.0] {
            let bands = [(eq::LOW_CUT, 40.0, 0.0, 0.707, 3), (eq::BELL, 180.0, -6.0, 3.0, 1), (eq::BELL, 2500.0, 9.0, 0.7, 4), (eq::HIGH_SHELF, 12000.0, 6.0, 0.707, 2), (eq::NOTCH, 7000.0, 0.0, 4.0, 1), (eq::BELL, 17000.0, -9.0, 2.0, 1)];
            let n = 1 << 16;
            let mut input = vec![0.0f32; n];
            input[0] = 1.0;
            let response = through(sr, |_, p| *p = only(&bands), &input);
            let on: Vec<EqBand> = EqBand::read(&only(&bands)).into_iter().flatten().collect();
            let drawn = eq_curves(&on, &bins(n, sr), sr as f32);
            assert_eq!(drawn.len(), 1, "Stereo bands draw one curve");
            let checked = plays_as_drawn(&response, sr, &drawn, eq::STEREO, "stereo");
            assert!(checked > 20000, "{checked} bins compared");
        }
    }

    #[test]
    fn each_places_drawn_curve_is_what_plays_there() {
        // The middle's and the sides' curves (an impulse in the middle alone, then in the sides
        // alone), the left's and the right's (an impulse in one side), each against what comes
        // out there; and nothing comes out of the other.
        let n = 1 << 15;
        let impulse: Vec<f32> = (0..n).map(|i| (i == 0) as u8 as f32).collect();
        let silent = vec![0.0f32; n];
        let minus: Vec<f32> = impulse.iter().map(|v| -v).collect();
        for sr in [44100.0, 48000.0] {
            let mid_side = placed(&[(eq::LOW_CUT, 40.0, 0.0, 0.707, 3, eq::STEREO), (eq::BELL, 2500.0, 9.0, 0.7, 1, eq::MID), (eq::HIGH_SHELF, 8000.0, 6.0, 0.707, 2, eq::SIDE), (eq::LOW_CUT, 150.0, 0.0, 0.707, 2, eq::SIDE)]);
            let drawn = eq_curves(&EqBand::read(&mid_side).into_iter().flatten().collect::<Vec<_>>(), &bins(n, sr), sr as f32);
            assert_eq!(drawn.iter().map(|(p, _)| *p).collect::<Vec<_>>(), [eq::MID, eq::SIDE]);
            let (l, r) = pair(sr, &mid_side, &impulse, &impulse);
            let (mid, side): (Vec<f32>, Vec<f32>) = l.iter().zip(&r).map(|(l, r)| (0.5 * (l + r), 0.5 * (l - r))).unzip();
            assert!(side.iter().all(|s| *s == 0.0), "the middle alone leaves no sides");
            assert!(plays_as_drawn(&mid, sr, &drawn, eq::MID, "mid") > 10000);
            let (l, r) = pair(sr, &mid_side, &impulse, &minus);
            let (mid, side): (Vec<f32>, Vec<f32>) = l.iter().zip(&r).map(|(l, r)| (0.5 * (l + r), 0.5 * (l - r))).unzip();
            assert!(mid.iter().all(|m| *m == 0.0), "the sides alone leave no middle");
            assert!(plays_as_drawn(&side, sr, &drawn, eq::SIDE, "side") > 10000);

            let sides = placed(&[(eq::BELL, 1000.0, -6.0, 1.5, 1, eq::LEFT), (eq::HIGH_CUT, 6000.0, 0.0, 0.707, 3, eq::RIGHT), (eq::NOTCH, 7000.0, 0.0, 4.0, 1, eq::STEREO)]);
            let drawn = eq_curves(&EqBand::read(&sides).into_iter().flatten().collect::<Vec<_>>(), &bins(n, sr), sr as f32);
            assert_eq!(drawn.iter().map(|(p, _)| *p).collect::<Vec<_>>(), [eq::LEFT, eq::RIGHT]);
            let (l, r) = pair(sr, &sides, &impulse, &silent);
            assert!(r.iter().all(|v| *v == 0.0), "the left alone leaves the right silent");
            assert!(plays_as_drawn(&l, sr, &drawn, eq::LEFT, "left") > 10000);
            let (l, r) = pair(sr, &sides, &silent, &impulse);
            assert!(l.iter().all(|v| *v == 0.0), "the right alone leaves the left silent");
            assert!(plays_as_drawn(&r, sr, &drawn, eq::RIGHT, "right") > 10000);
        }
    }

    #[test]
    fn stereo_bands_filter_each_side_as_it_is() {
        // Every band Stereo, the sides are never taken apart into the middle and the sides: each
        // comes out exactly as it does through the same EQ on both sides.
        let n = 48000;
        let mut seed = 7u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        let (l, r): (Vec<f32>, Vec<f32>) = (0..n).map(|_| (noise(), noise())).unzip();
        let params = only(&[(eq::LOW_CUT, 60.0, 0.0, 0.707, 3), (eq::BELL, 900.0, -7.0, 2.0, 1), (eq::HIGH_SHELF, 9000.0, 4.0, 0.707, 2)]);
        let (out_l, out_r) = pair(48000.0, &params, &l, &r);
        assert_eq!(out_l, pair(48000.0, &params, &l, &l).0);
        assert_eq!(out_r, pair(48000.0, &params, &r, &r).1);
    }

    #[test]
    fn a_side_band_leaves_the_middle_and_a_mid_band_the_sides() {
        // A side cut and lift leave a mono signal (left the same as right) bit for bit as it was;
        // a middle cut and lift leave one all sides (left the opposite of right) so too.
        let n = 48000;
        let tone: Vec<f32> = (0..n).map(|i| [80.0, 700.0, 5000.0].iter().map(|f| 0.3 * (TAU * f * i as f64 / 48000.0).sin()).sum::<f64>() as f32).collect();
        let opposite: Vec<f32> = tone.iter().map(|v| -v).collect();
        let bands = |place| placed(&[(eq::LOW_CUT, 300.0, 0.0, 0.707, 5, place), (eq::BELL, 2000.0, 12.0, 0.7, 1, place), (eq::HIGH_SHELF, 4000.0, -12.0, 0.707, 2, place)]);
        assert_eq!(pair(48000.0, &bands(eq::SIDE), &tone, &tone), (tone.clone(), tone.clone()));
        assert_eq!(pair(48000.0, &bands(eq::MID), &tone, &opposite), (tone.clone(), opposite.clone()));
        // And they do work on what is theirs.
        let (l, _) = pair(48000.0, &bands(eq::MID), &tone, &tone);
        assert!(l.iter().zip(&tone).any(|(a, b)| (a - b).abs() > 0.01));
    }

    #[test]
    fn mid_side_round_trip_is_exact() {
        let mut seed = 11u64;
        for _ in 0..100000 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let (l, r) = ((seed >> 11) as f64 / (1u64 << 53) as f64 * 4.0 - 2.0, (seed as u32) as f64 / u32::MAX as f64 * 4.0 - 2.0);
            let (mid, side) = to_mid_side(l, r);
            let (back_l, back_r) = from_mid_side(mid, side);
            assert!((back_l - l).abs() <= 4.0 * f64::EPSILON && (back_r - r).abs() <= 4.0 * f64::EPSILON, "{l} {r} came back {back_l} {back_r}");
        }
    }

    #[test]
    fn low_bands_are_exact_at_high_rates() {
        // Coefficients and what the sections hold are f64: a 20 Hz bell at 192 kHz, its poles
        // a hair from 1, still lifts 20 Hz by what it says.
        for sr in [96000.0, 192000.0] {
            for q in [0.7, 18.0] {
                let n = sr as usize * 6;
                let input: Vec<f32> = (0..n).map(|i| (TAU * 20.0 * i as f64 / sr).sin() as f32 * 0.25).collect();
                let out = through(sr, |_, p| *p = only(&[(eq::BELL, 20.0, 12.0, q, 1)]), &input);
                let rms = |x: &[f32]| (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt();
                let tail = n - sr as usize * 2;
                let lift = 20.0 * (rms(&out[tail..]) / rms(&input[tail..])).log10();
                assert!((lift - 12.0).abs() < 0.02, "Q {q} at {sr}: 20 Hz lifted {lift:.3} dB");
                let drawn = EqBand { kind: eq::BELL, freq: 20.0, gain: 12.0, q, slope: 12.0, place: 0 }.curve(&[20.0, 2000.0], sr as f32);
                assert!((drawn[0] - 12.0).abs() < 1e-3 && drawn[1].abs() < 0.01, "{drawn:?}");
            }
        }
    }

    #[test]
    fn bands_moved_fast_stay_stable_and_quiet() {
        // Tones below 2.5 kHz through a band moved hard: whatever the moving adds above 12 kHz,
        // against all that comes out. Coefficients changed every 16 samples in transposed direct
        // form II, a bell swept 60 Hz–12 kHz twice a second added −82 dB there, its Q jumping
        // between 0.5 and 18 −75 dB, its gain jumping 0/+24 dB at 100 Hz −98 dB, a 48 dB low
        // cut swept 20 Hz–2 kHz −83 dB, a 24 dB shelf's gain ramping −24..+24 dB −82 dB. Stepped
        // every sample in direct form I: −135, −112, −146, −145, −137 dB; a jump gliding over 20 ms
        // too: −137, −139, −154, −146, −137 dB.
        let n = 48000 * 4;
        let input: Vec<f32> = (0..n).map(|i| [110.0, 440.0, 1250.0, 2500.0].iter().map(|f| 0.2 * (TAU * f * i as f64 / 48000.0).sin()).sum::<f64>() as f32).collect();
        let secs = |k: usize| (k * SLICE) as f32 / 48000.0;
        let tri = |k: usize, rate: f32| {
            let ph = (secs(k) * rate).fract();
            if ph < 0.5 { ph * 2.0 } else { 2.0 - ph * 2.0 }
        };
        type Moving<'a> = Box<dyn Fn(usize) -> Vec<f32> + 'a>;
        let cases: [(&str, Moving<'_>, f64); 5] = [
            ("bell swept", Box::new(|k| only(&[(eq::BELL, 60.0 * 200f32.powf(tri(k, 2.0)), 12.0, 4.0, 1)])), -120.0),
            ("Q jumping", Box::new(|k| only(&[(eq::BELL, 1000.0, 12.0, if (k / 200) % 2 == 0 { 0.5 } else { 18.0 }, 1)])), -130.0),
            ("gain jumping", Box::new(|k| only(&[(eq::BELL, 100.0, if (k / 200) % 2 == 0 { 0.0 } else { 24.0 }, 1.0, 1)])), -130.0),
            ("low cut swept", Box::new(|k| only(&[(eq::LOW_CUT, 20.0 * 100f32.powf(tri(k, 2.0)), 0.0, 0.707, 5)])), -130.0),
            ("shelf ramping", Box::new(|k| only(&[(eq::LOW_SHELF, 200.0, -24.0 + 48.0 * (secs(k) * 4.0).fract(), 0.707, 3)])), -120.0),
        ];
        for (name, params, most) in cases {
            let out = through(48000.0, |k, p| *p = params(k), &input);
            assert!(out.iter().all(|v| v.is_finite() && v.abs() < 8.0), "{name}: stays bounded");
            let spec = spectrum(&out);
            let k = 12000 * spec.len() * 2 / 48000;
            let above = 10.0 * (spec[k..].iter().sum::<f64>() / spec[1..].iter().sum::<f64>()).log10();
            assert!(above < most, "{name}: {above:.1} dB above 12 kHz");
        }
    }
}
