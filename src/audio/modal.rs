//! A struck membrane, plate or bar, as the modes it rings in: each a frequency, a decay, and how much
//! a strike at a place sets it going. The strike is a mallet's push (half a sine, shorter the harder
//! the mallet), worked into each mode exactly rather than sampled, so a model sounds the same at any
//! sample rate: no mode above 20 kHz plays at any of them.

use std::f64::consts::{PI, TAU};
use std::sync::OnceLock;

use rustfft::num_complex::Complex64;

/// The most modes a model rings in.
pub const MODES: usize = 96;
/// No mode plays above this, at any rate.
const TOP: f64 = 20000.0;
/// The longest and shortest a mallet touches: the softest and the hardest.
const SOFT: f64 = 0.003;
const HARD: f64 = 0.00005;
/// The most a strike is made up for what the mallet leaves still, in power (13 dB): so a mallet far
/// too soft for the pitch is quiet, as it would be, but its level doesn't hang on its hardness.
const MAKE_UP: f64 = 20.0;
/// A mode this quiet (120 dB under full scale) is over.
const STILL: f64 = 1e-6;
/// The plate's sides: the golden ratio, so no two of its modes ring at one frequency.
const PLATE: f64 = 1.618_034;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    /// A drum's head, held at its rim.
    Membrane,
    /// A rectangular plate held at its edges.
    Plate,
    /// A bar free at both ends, as a xylophone's or a glockenspiel's.
    Bar,
    /// A drum's shell and the air in it: an air column's odd harmonics with the wood's modes
    /// between.
    Shell,
    /// A church bell: hum, prime, tierce, quint, nominal and the partials over them.
    Bell,
    /// A singing bowl: a few widely spaced partials, ringing long.
    Bowl,
}

impl Shape {
    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Shape::Plate,
            2 => Shape::Bar,
            3 => Shape::Shell,
            4 => Shape::Bell,
            5 => Shape::Bowl,
            _ => Shape::Membrane,
        }
    }
}

/// The shapes given as tables: each mode's frequency over the lowest's, and how far it moves where
/// it is struck in the middle.
const SHELL: [(f64, f64); 8] = [(1.0, 1.0), (1.52, 0.6), (2.0, 0.5), (2.48, 0.35), (3.01, 0.3), (3.55, 0.2), (4.1, 0.15), (4.6, 0.1)];
const BELL: [(f64, f64); 8] = [(1.0, 0.7), (2.0, 1.0), (2.4, 0.8), (3.0, 0.6), (4.0, 0.9), (5.0, 0.4), (6.0, 0.3), (8.0, 0.3)];
const BOWL: [(f64, f64); 6] = [(1.0, 1.0), (2.71, 0.6), (4.96, 0.4), (7.7, 0.25), (10.9, 0.15), (14.5, 0.1)];
/// A bell's and a bowl's modes come in pairs, as no casting is quite round: the second of each this
/// much higher (as a share of its frequency) and quieter, so the two beat as they ring.
const BELL_PAIRS: (f64, f64) = (0.0022, 0.5);
const BOWL_PAIRS: (f64, f64) = (0.0045, 0.75);

/// How one mode moves.
#[derive(Clone, Copy)]
enum Form {
    /// Its order around the head, the zero of that Bessel function it has at the rim, and the
    /// furthest its shape moves (for a strike's weight).
    Membrane { order: i32, zero: f64, peak: f64 },
    /// Its half-waves across and along.
    Plate { across: f64, along: f64 },
    /// Its wavenumber.
    Bar { beta: f64 },
    /// From a table: how far it moves struck in the middle, and its number (the odd ones move
    /// less toward the edge).
    Fixed { peak: f64, index: usize },
}

/// A mode: its frequency as a multiple of the lowest mode's, and its form.
#[derive(Clone, Copy)]
struct Mode {
    ratio: f64,
    form: Form,
    /// Whether it is the one before it again, a little higher: the two start as one, then beat.
    pair: bool,
}

impl Mode {
    /// How far a strike at `position` (0 the middle, 1 near the edge or end) sets this mode going,
    /// against a strike where it moves most.
    fn weight(&self, position: f64) -> f64 {
        let position = position.clamp(0.0, 1.0);
        match self.form {
            Form::Membrane { order, zero, peak } => bessel(order, zero * 0.9 * position) / peak,
            // From the middle toward a corner, off the lines of symmetry so every mode sounds.
            Form::Plate { across, along } => (across * PI * (0.5 - 0.37 * position)).sin() * (along * PI * (0.5 - 0.29 * position)).sin(),
            Form::Bar { beta } => bar_shape(beta, 0.5 - 0.46 * position) / 2.0,
            Form::Fixed { peak, index } => peak * (1.0 - 0.6 * position * (index % 2) as f64) * (1.0 + 0.3 * position * ((index + 1) % 2) as f64),
        }
    }
}

/// The Bessel function of the first kind of order `m` at `x`, by its series (fine to the zeros used).
fn bessel(m: i32, x: f64) -> f64 {
    let half = x / 2.0;
    let mut term = half.powi(m) / (1..=m).map(f64::from).product::<f64>();
    let mut sum = term;
    for k in 1..80 {
        term *= -half * half / (k as f64 * (k + m) as f64);
        sum += term;
        if term.abs() < 1e-17 * sum.abs().max(1e-300) {
            break;
        }
    }
    sum
}

/// A free bar's mode of wavenumber `beta` at `x` along it (0 to 1), 2 at its ends: worked out from
/// the growing and falling exponentials apart, so it holds for high modes.
fn bar_shape(beta: f64, x: f64) -> f64 {
    let (s, c) = beta.sin_cos();
    let sigma = (beta.cosh() - c) / (beta.sinh() - s);
    // cosh βx − σ sinh βx, with 1 − σ found without taking two near-equal numbers apart.
    let less = (c - s - (-beta).exp()) / (beta.sinh() - s);
    let hyperbolic = 0.5 * (less * (beta * x).exp() + (1.0 + sigma) * (-beta * x).exp());
    (beta * x).cos() - sigma * (beta * x).sin() + hyperbolic
}

/// The first `MODES` modes of each shape, lowest first.
fn modes(shape: Shape) -> &'static [Mode] {
    static TABLES: OnceLock<[Vec<Mode>; 6]> = OnceLock::new();
    let tables = TABLES.get_or_init(|| [membrane_modes(), plate_modes(), bar_modes(), fixed_modes(&SHELL, None), fixed_modes(&BELL, Some(BELL_PAIRS)), fixed_modes(&BOWL, Some(BOWL_PAIRS))]);
    &tables[shape as usize]
}

/// A table's modes, each with its pair (how much higher, how loud) when they come in pairs.
fn fixed_modes(table: &[(f64, f64)], pairs: Option<(f64, f64)>) -> Vec<Mode> {
    let mode = |index: usize, ratio: f64, peak: f64, pair: bool| Mode { ratio, form: Form::Fixed { peak, index }, pair };
    table
        .iter()
        .enumerate()
        .flat_map(|(index, (ratio, peak))| std::iter::once(mode(index, *ratio, *peak, false)).chain(pairs.map(|(up, loud)| mode(index, ratio * (1.0 + up), peak * loud, true))))
        .collect()
}

/// Builds the tables, so the first note doesn't on the audio thread.
pub fn prepare() {
    modes(Shape::Membrane);
}

fn membrane_modes() -> Vec<Mode> {
    let mut all = Vec::new();
    // Up to where the series still holds to 1e-5 (the 96 lowest are under 29).
    for order in 0..28 {
        // The zeros of J_order: sign changes, narrowed down by halving.
        let mut found = 0;
        let (mut x, step) = (order as f64 + 0.5, 0.01);
        while found < 10 && x < 31.0 {
            let (a, b) = (bessel(order, x), bessel(order, x + step));
            if a == 0.0 || a.signum() != b.signum() {
                let (mut lo, mut hi) = (x, x + step);
                for _ in 0..60 {
                    let mid = 0.5 * (lo + hi);
                    if bessel(order, lo).signum() == bessel(order, mid).signum() { lo = mid } else { hi = mid }
                }
                let zero = 0.5 * (lo + hi);
                let peak = (0..=400).map(|i| bessel(order, zero * i as f64 / 400.0).abs()).fold(0.0, f64::max);
                all.push((zero, Form::Membrane { order, zero, peak }));
                found += 1;
            }
            x += step;
        }
    }
    lowest(all)
}

fn plate_modes() -> Vec<Mode> {
    let mut all = Vec::new();
    for across in 1..=16 {
        for along in 1..=24 {
            let (across, along) = (across as f64, along as f64);
            all.push((across * across + (along / PLATE).powi(2), Form::Plate { across, along }));
        }
    }
    lowest(all)
}

fn bar_modes() -> Vec<Mode> {
    // cos β cosh β = 1, each root near (2n + 1)π/2.
    let f = |b: f64| b.cos() - 1.0 / b.cosh();
    let all = (1..=MODES)
        .map(|n| {
            let guess = (2 * n + 1) as f64 * PI / 2.0;
            let (mut lo, mut hi) = (guess - 0.3, guess + 0.3);
            for _ in 0..80 {
                let mid = 0.5 * (lo + hi);
                if f(lo).signum() == f(mid).signum() { lo = mid } else { hi = mid }
            }
            let beta = 0.5 * (lo + hi);
            (beta * beta, Form::Bar { beta })
        })
        .collect();
    lowest(all)
}

/// The `MODES` lowest of `all` (each a value that goes as its frequency, and its form), as ratios
/// to the lowest.
fn lowest(mut all: Vec<(f64, Form)>) -> Vec<Mode> {
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    let first = all[0].0;
    all.into_iter().take(MODES).map(|(f, form)| Mode { ratio: f / first, form, pair: false }).collect()
}

/// The frequencies of a shape's modes, from its lowest, as multiples of it.
#[cfg(test)]
pub fn ratios(shape: Shape) -> Vec<f64> {
    modes(shape).iter().map(|m| m.ratio).collect()
}

/// How loud a mallet touching for `contact` seconds leaves a mode at `freq`, against an instant tap:
/// half a sine's spectrum, falling past about one over the contact.
fn mallet(freq: f64, contact: f64) -> f64 {
    let u = 2.0 * freq * contact;
    if (u - 1.0).abs() < 1e-6 { PI / 4.0 } else { ((PI * u / 2.0).cos() / (1.0 - u * u)).abs() }
}

/// What sets a model ringing, and how.
#[derive(Clone, Copy)]
pub struct Strike {
    pub shape: Shape,
    /// The lowest mode's frequency, in Hz.
    pub pitch: f64,
    /// How long the lowest mode takes to fall 60 dB, in seconds.
    pub decay: f64,
    /// 0 to 1: how much sooner the higher modes die away.
    pub damping: f64,
    /// 0 to 1: from the middle to near the edge.
    pub position: f64,
    /// 0 to 1: from the softest mallet to the hardest.
    pub hardness: f64,
    /// 0 to 1: how much softer than its hardness the hit is (a quieter hit touches longer).
    pub softer: f64,
    /// How far up the pitch is bent at the strike, in octaves, falling back as the model rings down.
    pub bend: f64,
}

impl Strike {
    fn contact(&self) -> f64 {
        SOFT * (HARD / SOFT).powf(self.hardness.clamp(0.0, 1.0)) * (1.0 + 1.5 * self.softer.clamp(0.0, 1.0))
    }

    /// How long a mode `ratio` times the lowest takes to fall by 1/e.
    fn tau(&self, ratio: f64) -> f64 {
        self.decay.max(1e-3) / 1000f64.ln() * ratio.powf(-1.5 * self.damping.clamp(0.0, 1.0))
    }
}

/// The modes a strike sets ringing, for drawing: each one's frequency in Hz, how loud it starts
/// against the loudest, and how long it rings against the lowest.
pub fn heard(strike: &Strike) -> Vec<(f64, f64, f64)> {
    let contact = strike.contact();
    let pitch = strike.pitch * 2f64.powf(strike.bend);
    let modes: Vec<(f64, f64, f64)> = modes(strike.shape)
        .iter()
        .map(|m| (pitch * m.ratio, (m.weight(strike.position) * mallet(pitch * m.ratio, contact)).abs(), strike.tau(m.ratio) / strike.tau(1.0)))
        .take_while(|(f, _, _)| *f < TOP)
        .collect();
    let loudest = modes.iter().map(|m| m.1).fold(1e-12, f64::max);
    modes.into_iter().map(|(f, a, ring)| (f, a / loudest, ring)).collect()
}

/// Where a strike at `position` lands on `shape`, as drawn: across and along a unit square (the
/// membrane's middle at (0.5, 0.5), the plate's corner at (0, 0), the bar along its length).
pub fn place(shape: Shape, position: f64) -> (f64, f64) {
    let position = position.clamp(0.0, 1.0);
    match shape {
        Shape::Membrane | Shape::Shell | Shape::Bell | Shape::Bowl => (0.5 + 0.45 * position, 0.5),
        Shape::Plate => (0.5 - 0.37 * position, 0.5 - 0.29 * position),
        Shape::Bar => (0.5 - 0.46 * position, 0.5),
    }
}

/// One ringing model: each mode's state, a turning complex number whose imaginary part is heard.
#[derive(Clone)]
pub struct Body {
    count: usize,
    shape: Shape,
    /// Each mode's state, its step each sample, its frequency as a multiple of the lowest, how loud
    /// it is heard, and how quickly it dies.
    z: [Complex64; MODES],
    step: [Complex64; MODES],
    ratio: [f64; MODES],
    weight: [f64; MODES],
    tau: [f64; MODES],
    /// While the mallet touches: 1 / (±iπ/contact − p) for each mode.
    plus: [Complex64; MODES],
    minus: [Complex64; MODES],
    contact: f64,
    /// What the steps were set from: the lowest mode's frequency (bend included), the decay and
    /// the damping.
    tuned: [f64; 3],
    bend: f64,
    /// How much the model moved as the mallet left it, which the bend falls back from.
    full: f64,
    /// The rate the steps are for.
    rate: f64,
}

impl Default for Body {
    fn default() -> Self {
        let zero = Complex64::new(0.0, 0.0);
        Self { count: 0, shape: Shape::Membrane, z: [zero; MODES], step: [zero; MODES], ratio: [0.0; MODES], weight: [0.0; MODES], tau: [0.0; MODES], plus: [zero; MODES], minus: [zero; MODES], contact: 0.0, tuned: [0.0; 3], bend: 0.0, full: 0.0, rate: 0.0 }
    }
}

impl Body {
    /// Sets the model ringing from rest: its modes under 20 kHz (and the rate's Nyquist frequency)
    /// at the strike's bend, each as loud as the place and the mallet leave it, all of them as loud
    /// together whatever the place and mallet (up to `MAKE_UP`), so those change the sound, not its
    /// level.
    pub fn strike(&mut self, strike: &Strike, rate: f64) {
        let contact = strike.contact();
        let top = TOP.min(0.45 * rate);
        let pitch = strike.pitch * 2f64.powf(strike.bend);
        self.count = 0;
        self.shape = strike.shape;
        let (mut power, mut struck) = (0.0, 0.0);
        let mut before = [0.0; 2];
        for mode in modes(strike.shape) {
            if pitch * mode.ratio >= top || self.count == MODES {
                break;
            }
            let k = self.count;
            let heard = mode.weight(strike.position);
            let loud = [heard, heard * mallet(pitch * mode.ratio, contact)];
            // A pair is as loud as the two at once.
            let with = if mode.pair { before } else { [0.0; 2] };
            power += loud[0] * (loud[0] + 2.0 * with[0]);
            struck += loud[1] * (loud[1] + 2.0 * with[1]);
            before = loud;
            self.ratio[k] = mode.ratio;
            self.weight[k] = heard;
            self.z[k] = Complex64::new(0.0, 0.0);
            self.count += 1;
        }
        let norm = 1.0 / struck.max(power / MAKE_UP).sqrt().max(1e-9);
        for w in &mut self.weight[..self.count] {
            *w *= norm;
        }
        self.contact = contact;
        self.bend = strike.bend;
        self.full = 0.0;
        self.rate = rate;
        self.tuned = [0.0; 3];
        self.tune(strike, strike.pitch, strike.bend);
        let a = Complex64::new(0.0, PI / contact);
        for k in 0..self.count {
            let p = Complex64::new(-1.0 / self.tau[k], TAU * pitch * self.ratio[k]);
            self.plus[k] = 1.0 / (a - p);
            self.minus[k] = 1.0 / (-a - p);
        }
    }

    /// Sets each mode's step for the lowest at `pitch` bent up `bend` octaves; only when that,
    /// the decay or the damping has moved.
    fn tune(&mut self, strike: &Strike, pitch: f64, bend: f64) {
        let lowest = pitch * 2f64.powf(bend);
        let now = [lowest, strike.decay, strike.damping];
        if now == self.tuned {
            return;
        }
        let dt = 1.0 / self.rate;
        let top = 0.5 * self.rate;
        let decays = now[1..] != self.tuned[1..];
        self.tuned = now;
        for k in 0..self.count {
            let fall = if decays {
                self.tau[k] = strike.tau(self.ratio[k]);
                (-dt / self.tau[k]).exp()
            } else {
                self.step[k].norm()
            };
            let freq = lowest * self.ratio[k];
            // A mode a knob has taken past Nyquist stands still rather than folding back.
            let turn = if freq < top { TAU * freq * dt } else { 0.0 };
            self.step[k] = Complex64::from_polar(fall, turn);
        }
    }

    /// Follows the knobs between strikes (`strike` with their values now), and bends the pitch by
    /// how much the model is still moving: called every few samples.
    pub fn follow(&mut self, strike: &Strike, t: f64) {
        if t < self.contact {
            return;
        }
        let moving: f64 = (0..self.count).map(|k| (self.weight[k] * self.z[k].norm()).powi(2)).sum::<f64>().sqrt();
        if self.full == 0.0 {
            self.full = moving.max(1e-12);
        }
        let bend = strike.bend * (moving / self.full).min(1.0);
        self.tune(strike, strike.pitch, bend);
        // The highest die first, and play no more once they have.
        while self.count > 1 && (self.weight[self.count - 1] * self.z[self.count - 1].norm()).abs() < STILL {
            self.count -= 1;
        }
    }

    /// The sample `t` seconds after the strike began, moving the modes on to the next.
    pub fn next(&mut self, t: f64) -> f64 {
        let dt = 1.0 / self.rate;
        let out = (0..self.count).map(|k| self.weight[k] * self.z[k].im).sum();
        if t < self.contact {
            // The push over this sample, worked into each mode exactly: the integral of half a sine
            // of unit area times the mode's own ringing, from where the sample starts to where it
            // (or the push) ends.
            let alpha = PI / self.contact;
            let height = alpha / 2.0;
            let start = Complex64::from_polar(1.0, alpha * t);
            let end = t + dt;
            let over = end > self.contact;
            let finish = Complex64::from_polar(1.0, alpha * end);
            for k in 0..self.count {
                let p = self.step[k];
                let (rise, fall) = if over {
                    // The push ended within the sample: e^(iαT) = −1, then the mode rang on alone.
                    let rest = Complex64::new(-1.0 / self.tau[k], TAU * self.tuned[0] * self.ratio[k]) * (end - self.contact);
                    let alone = -rest.exp();
                    (alone, alone)
                } else {
                    (finish, finish.conj())
                };
                let pushed = ((rise - start * p) * self.plus[k] - (fall - start.conj() * p) * self.minus[k]) * height / Complex64::new(0.0, 2.0);
                self.z[k] = self.z[k] * p + pushed;
            }
            return out;
        }
        for k in 0..self.count {
            self.z[k] *= self.step[k];
        }
        out
    }

    /// How long a model struck so rings, down 80 dB.
    /// Pushes every mode by `x` where the model was struck, as noise driving it does: a wash.
    pub fn excite(&mut self, x: f64) {
        for k in 0..self.count {
            self.z[k].im += x * self.weight[k];
        }
    }

    pub fn length(strike: &Strike) -> f64 {
        strike.tau(1.0) * 10000f64.ln() + strike.contact()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shapes_ring_at_their_known_modes() {
        // The ideal membrane's: zeros of the Bessel functions over the first.
        let membrane = ratios(Shape::Membrane);
        for (got, want) in membrane.iter().zip([1.0, 1.5933, 2.1355, 2.2954, 2.6531, 2.9173, 3.1555, 3.5001, 3.5985]) {
            assert!((got - want).abs() < 2e-4, "membrane {got} against {want}");
        }
        // A free bar's: 1, 2.756, 5.404, 8.933.
        let bar = ratios(Shape::Bar);
        for (got, want) in bar.iter().zip([1.0, 2.7565, 5.4039, 8.9330, 13.3443]) {
            assert!((got - want).abs() < 2e-3, "bar {got} against {want}");
        }
        assert!(bessel(0, 2.404_825_557_695_773).abs() < 1e-12);
        // A free bar's ends move most, twice as far as a mode's middle; its first mode doesn't at 0.224.
        assert!((bar_shape(4.730_040_745, 0.0) - 2.0).abs() < 1e-9);
        assert!(bar_shape(4.730_040_745, 0.2242).abs() < 1e-3);
        assert!((bar_shape(97.4, 0.0) - 2.0).abs() < 1e-6, "a high mode, still at 2: {}", bar_shape(97.4, 0.0));
        // The highest of the membrane's, within where the series holds.
        assert!(membrane[MODES - 1] * 2.404_825_557_695_773 < 29.0, "{}", membrane[MODES - 1] * 2.404_825_557_695_773);
        let plate = ratios(Shape::Plate);
        assert!(plate.windows(2).all(|w| w[1] > w[0]), "no two plate modes at one frequency");
    }

    /// A model alone struck at `rate`.
    fn ring(strike: &Strike, rate: f64, seconds: f64) -> Vec<f64> {
        let mut body = Body::default();
        body.strike(strike, rate);
        let n = (seconds * rate) as usize;
        (0..n)
            .map(|i| {
                let t = i as f64 / rate;
                if i % 16 == 0 {
                    body.follow(strike, t);
                }
                body.next(t)
            })
            .collect()
    }

    fn strike() -> Strike {
        Strike { shape: Shape::Membrane, pitch: 180.0, decay: 0.8, damping: 0.3, position: 0.6, hardness: 0.6, softer: 0.0, bend: 0.0 }
    }

    #[test]
    fn a_model_sounds_the_same_at_any_rate() {
        for shape in [Shape::Membrane, Shape::Plate, Shape::Bar] {
            for hardness in [0.0, 0.5, 1.0] {
                let s = Strike { shape, hardness, ..strike() };
                let low = ring(&s, 48000.0, 0.2);
                let high = ring(&s, 96000.0, 0.2);
                let peak = low.iter().fold(0.0f64, |m, v| m.max(v.abs()));
                let apart = low.iter().zip(high.iter().step_by(2)).fold(0.0f64, |m, (a, b)| m.max((a - b).abs()));
                // Exactly, but for when a mode that has died stops.
                assert!(apart < 5.0 * STILL * peak.max(1.0), "{shape:?} at hardness {hardness}: {apart} apart, of {peak}");
            }
        }
    }

    #[test]
    fn a_hit_in_the_middle_of_a_drum_leaves_its_off_centre_modes_still() {
        use rustfft::FftPlanner;
        let rate = 48000.0;
        let level_at = |x: &[f64], hz: f64| {
            let n = 16384;
            let mut s: Vec<Complex64> = x[..n].iter().enumerate().map(|(i, v)| Complex64::new(v * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
            FftPlanner::new().plan_fft_forward(n).process(&mut s);
            let bin = (hz / rate * n as f64).round() as usize;
            s[bin - 2..=bin + 2].iter().map(|c| c.norm()).fold(0.0, f64::max)
        };
        let s = Strike { damping: 0.0, decay: 3.0, ..strike() };
        let middle = ring(&Strike { position: 0.0, ..s }, rate, 0.4);
        let edge = ring(&Strike { position: 0.7, ..s }, rate, 0.4);
        let first = 180.0 * 1.5933;
        assert!(level_at(&middle, first) < 1e-3 * level_at(&middle, 180.0), "the (1,1) mode in the middle");
        assert!(level_at(&edge, first) > 0.2 * level_at(&edge, 180.0), "and off it");
    }

    /// Where the power of `x` sits, in Hz.
    fn centroid(x: &[f64], rate: f64) -> f64 {
        use rustfft::FftPlanner;
        let n = x.len().next_power_of_two() / 2;
        let mut s: Vec<Complex64> = x[..n].iter().map(|v| Complex64::new(*v, 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let (w, t) = s[1..n / 2].iter().enumerate().fold((0.0, 0.0), |(w, t), (k, c)| (w + c.norm_sqr() * (k + 1) as f64, t + c.norm_sqr()));
        w / t * rate / n as f64
    }

    #[test]
    fn a_harder_mallet_is_brighter_and_damping_dulls_the_tail() {
        let rate = 48000.0;
        let soft = centroid(&ring(&Strike { hardness: 0.1, ..strike() }, rate, 0.1), rate);
        let hard = centroid(&ring(&Strike { hardness: 0.9, ..strike() }, rate, 0.1), rate);
        assert!(hard > 2.0 * soft, "hard {hard} Hz against soft {soft} Hz");
        let tail = |damping: f64| {
            let x = ring(&Strike { damping, hardness: 0.9, ..strike() }, rate, 0.6);
            centroid(&x[(0.3 * rate) as usize..], rate)
        };
        assert!(tail(0.0) > 1.5 * tail(0.8), "undamped {} Hz against damped {} Hz", tail(0.0), tail(0.8));
    }

    #[test]
    fn its_level_falls_60_db_over_the_decay_and_a_bend_falls_back() {
        let rate = 48000.0;
        let s = Strike { position: 0.0, damping: 0.0, hardness: 0.2, ..strike() };
        let x = ring(&s, rate, 1.0);
        let rms = |a: f64, b: f64| (x[(a * rate) as usize..(b * rate) as usize].iter().map(|v| v * v).sum::<f64>() / ((b - a) * rate)).sqrt();
        let fall = 20.0 * (rms(0.05, 0.15) / rms(0.85, 0.95)).log10();
        // 0.8 s apart of a 0.8 s decay.
        assert!((fall - 60.0).abs() < 1.5, "{fall:.1} dB");
        // A soft mallet leaves the lowest mode loudest, so the crossings count its frequency.
        let bent = ring(&Strike { bend: 0.5, hardness: 0.0, ..s }, rate, 1.0);
        let crossings = |a: f64, b: f64| bent[(a * rate) as usize..(b * rate) as usize].windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f64 / (b - a);
        let (early, late) = (crossings(0.005, 0.03), crossings(0.8, 1.0));
        assert!(early > 180.0 * 1.25 && (late - 180.0).abs() < 6.0, "{early} Hz falling to {late} Hz");
    }
}
