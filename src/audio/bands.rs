//! The Multiband's three bands: how loud each hears its part of the sound (`Ears`), and how the sound
//! is turned up or down in each (`Shelves`).
//!
//! The sound isn't taken apart and added up again. Two shelves one after the other, each with its
//! poles at a crossover and its zeros where the gains either side of it put them, turn it as
//! a Linkwitz-Riley crossover of 24 dB an octave with those gains on its halves would, but in minimum
//! phase: such a crossover's halves add up to an allpass, which turns the phase right round at each
//! crossover whether anything is compressed or not. See docs/research/dynamics-and-crossovers.md.
//!
//! The De-esser hears one band against what is well under it (`Contrast`), and turns that alone (`Span`).

use std::f64::consts::{PI, SQRT_2};

/// A state-variable filter's two states for each side (Zavalishin's, trapezoidal), which hold what
/// passes through it whatever it is set to, so moving it leaves nothing in it that was meant for
/// another frequency.
#[derive(Clone, Copy, Default)]
struct Section {
    states: [[f64; 2]; 2],
}

/// What a section works with: its input is `high + damping · band + low`.
#[derive(Clone, Copy, Default)]
struct Tuning {
    a1: f64,
    a2: f64,
    a3: f64,
    damping: f64,
}

impl Tuning {
    /// At `g`, the tangent of half the angle of its frequency.
    fn new(g: f64, damping: f64) -> Self {
        let a1 = 1.0 / (1.0 + g * (g + damping));
        Self { a1, a2: g * a1, a3: g * g * a1, damping }
    }
}

impl Section {
    /// Side `side`'s `x`: its band and its low.
    fn pass(&mut self, x: f64, side: usize, tuning: &Tuning) -> (f64, f64) {
        let [s1, s2] = &mut self.states[side];
        let v = x - *s2;
        let band = tuning.a1 * *s1 + tuning.a2 * v;
        let low = *s2 + tuning.a2 * *s1 + tuning.a3 * v;
        *s1 = 2.0 * band - *s1;
        *s2 = 2.0 * low - *s2;
        (band, low)
    }

    fn below(&mut self, x: f64, side: usize, tuning: &Tuning) -> f64 {
        self.pass(x, side, tuning).1
    }

    fn above(&mut self, x: f64, side: usize, tuning: &Tuning) -> f64 {
        let (band, low) = self.pass(x, side, tuning);
        x - tuning.damping * band - low
    }

    /// `x` with its low, band and high each times its weight; as it was where those are 1.
    fn weigh(&mut self, x: f64, side: usize, tuning: &Tuning, weights: [f64; 3]) -> f64 {
        let (band, low) = self.pass(x, side, tuning);
        let [below, between, above] = weights;
        above * x + tuning.damping * (between - above) * band + (below - above) * low
    }
}

/// How long each of the two stages smoothing a crossover's moves takes, in seconds: it gets where it
/// is moved some 10 ms late, as the Band Split's do. A dragged knob moves in steps, sixty a second.
const FOLLOW: f64 = 0.005;

/// Where the two crossovers are, as tangents of half their angle, on their way to where they are
/// asked to be.
pub(super) struct Crossovers {
    rate: f64,
    follow: f64,
    freqs: [f64; 2],
    to: [f64; 2],
    lag: [f64; 2],
    at: [f64; 2],
    tunings: [Tuning; 2],
}

impl Crossovers {
    pub(super) fn new(rate: f64) -> Self {
        Self { rate, follow: 1.0 - (-1.0 / (FOLLOW * rate)).exp(), freqs: [f64::NAN; 2], to: [0.0; 2], lag: [0.0; 2], at: [0.0; 2], tunings: Default::default() }
    }

    /// Asks for them at `freqs`. They start where they are first asked for and from then on glide.
    pub(super) fn ask(&mut self, freqs: [f64; 2]) {
        if freqs == self.freqs {
            return;
        }
        self.to = freqs.map(|f| (PI * f.clamp(10.0, self.rate * 0.45) / self.rate).tan());
        if self.freqs[0].is_nan() {
            (self.lag, self.at) = (self.to, self.to);
            self.tunings = self.at.map(|g| Tuning::new(g, SQRT_2));
        }
        self.freqs = freqs;
    }

    /// Moves them a sample on.
    pub(super) fn step(&mut self) {
        if self.at == self.to {
            return;
        }
        for (((at, lag), to), tuning) in self.at.iter_mut().zip(&mut self.lag).zip(self.to).zip(&mut self.tunings) {
            *lag += (to - *lag) * self.follow;
            *at += (*lag - *at) * self.follow;
            if (to - *at).abs().max((to - *lag).abs()) < to * 1e-9 {
                (*lag, *at) = (to, to);
            }
            *tuning = Tuning::new(*at, SQRT_2);
        }
    }
}

/// Turns the three bands of a sound up or down, each by a gain of its own that may change every sample.
///
/// Gains `a` below a crossover and `b` above it, on a Linkwitz-Riley crossover's halves, give
/// `(a + b s⁴) / (s² + √2 s + 1)²`. The same size at every frequency, in minimum phase, is
/// `((√a + √2 ⁴√(ab) s + √b s²) / (s² + √2 s + 1))²`: two sections alike, whose poles stay at the
/// crossover while only what they are read with moves with the gains, so a gain may move as fast as
/// it likes. With the bands' gains alike the zeros lie on the poles and the sound passes as it was.
#[derive(Default)]
pub(super) struct Shelves {
    /// Two sections at each crossover.
    sections: [[Section; 2]; 2],
}

impl Shelves {
    /// The next frame with its low, mid and high bands times `gains` (each over 0).
    pub(super) fn turn(&mut self, frame: [f64; 2], [low, mid, high]: [f64; 3], crossovers: &Crossovers) -> [f64; 2] {
        // The lower crossover's shelf gives the low band its gain and all above it the mid's; the
        // upper one then gives the highs theirs over the mid's. The other way round the lows would be
        // given the mid's gain and have it taken off again a filter as slow as they are later.
        let weights = |below: f64, above: f64| [below, (below * above).sqrt(), above];
        let weights = [weights(low.sqrt(), mid.sqrt()), weights(1.0, (high / mid).sqrt())];
        let mut out = frame;
        for ((pair, tuning), weights) in self.sections.iter_mut().zip(&crossovers.tunings).zip(weights) {
            for section in pair {
                for (side, x) in out.iter_mut().enumerate() {
                    *x = section.weigh(*x, side, tuning, weights);
                }
            }
        }
        out
    }
}

/// How far past its crossovers each band hears, as a ratio: a sixth of an octave.
const REACH: f64 = 1.122_462_048_309_373;
/// A fourth-order Butterworth filter's two sections, each 1/Q.
const BUTTERWORTH: [f64; 2] = [0.765_366_864_730_179_9, 1.847_759_065_022_573_5];

/// One edge of what a band hears: a fourth-order Butterworth filter.
#[derive(Clone, Copy, Default)]
struct Edge {
    sections: [Section; 2],
    tunings: [Tuning; 2],
}

impl Edge {
    fn tune(&mut self, g: f64) {
        self.tunings = BUTTERWORTH.map(|damping| Tuning::new(g, damping));
    }

    fn below(&mut self, x: f64, side: usize) -> f64 {
        let first = self.sections[0].below(x, side, &self.tunings[0]);
        self.sections[1].below(first, side, &self.tunings[1])
    }

    fn above(&mut self, x: f64, side: usize) -> f64 {
        let first = self.sections[0].above(x, side, &self.tunings[0]);
        self.sections[1].above(first, side, &self.tunings[1])
    }
}

/// Hears each band through fourth-order Butterworth filters (24 dB an octave) a little past its
/// crossovers, so a note at a crossover is heard nearly at its level by both bands and turned down
/// as one in the middle of either would be. Heard as the crossover's halves pass it, 6 dB down in
/// each, it came out up to 5 dB over the notes either side.
#[derive(Default)]
pub(super) struct Ears {
    /// Where the crossovers were when the edges were last tuned.
    at: [f64; 2],
    low: Edge,
    mid: [Edge; 2],
    high: Edge,
    between: [[Between; 2]; 2],
}

impl Ears {
    /// Tunes the edges to where the crossovers are now.
    pub(super) fn follow(&mut self, crossovers: &Crossovers) {
        if self.at == crossovers.at {
            return;
        }
        self.at = crossovers.at;
        let [lower, upper] = self.at;
        self.low.tune(lower * REACH);
        self.mid[0].tune(lower / REACH);
        self.mid[1].tune(upper * REACH);
        self.high.tune(upper / REACH);
    }

    /// Takes a frame in; gives how far each band's louder side is from zero.
    pub(super) fn hear(&mut self, frame: [f64; 2]) -> [f64; 3] {
        let mut heard = [0f64; 3];
        for (side, x) in frame.into_iter().enumerate() {
            let low = self.low.below(x, side);
            let above = self.mid[0].above(x, side);
            let mid = self.mid[1].below(above, side);
            let high = self.high.above(x, side);
            let peaks = [low.abs(), self.between[0][side].peak(mid), self.between[1][side].peak(high)];
            for (heard, peak) in heard.iter_mut().zip(peaks) {
                *heard = heard.max(peak);
            }
        }
        heard
    }
}

/// Hears what is between the two crossovers, as far past them as `Ears`, and what is more than an octave
/// under it. The octave between is left out: what lies in the band spreads into it, and heard as what
/// is under it, it would never let the band stand out by more than 6 to 15 dB.
#[derive(Default)]
pub(super) struct Contrast {
    /// Where the crossovers were when the edges were last tuned.
    at: [f64; 2],
    under: Edge,
    within: [Edge; 2],
}

impl Contrast {
    /// Tunes the edges to where the crossovers are now.
    pub(super) fn follow(&mut self, crossovers: &Crossovers) {
        if self.at == crossovers.at {
            return;
        }
        self.at = crossovers.at;
        let [lower, upper] = self.at;
        self.under.tune(lower / 2.0);
        self.within[0].tune(lower / REACH);
        self.within[1].tune(upper * REACH);
    }

    /// Side `side`'s `x`: what is under the band, and what is in it.
    pub(super) fn hear(&mut self, x: f64, side: usize) -> [f64; 2] {
        let above = self.within[0].above(x, side);
        [self.under.below(x, side), self.within[1].below(above, side)]
    }
}

/// Turns what is between the two crossovers up or down, each side by a gain of its own that may change
/// every sample, and passes the rest as it was.
///
/// `Shelves` would do it with a gain on its mid band alone, but in a band narrower than a few octaves
/// a crossover's halves overlap: one an octave wide, asked down 12 dB, came down by 6 in its middle. This
/// is a fourth-order Butterworth shelf (24 dB an octave) wrapped around the band's middle, as the EQ's
/// steep bells are, so the middle has all of the gain however narrow the band. As in `Shelves` the
/// poles stay where they are and the gain moves only the zeros, onto the poles at a gain of 1, where
/// the sound passes to the bit. It reaches as far past the crossovers as `Ears` hear, so what is heard at
/// an edge is turned nearly as far as the rest.
#[derive(Default)]
pub(super) struct Span {
    /// Where the crossovers were when it was last tuned, and how wide that is against its middle.
    at: [f64; 2],
    width: f64,
    /// For each pair of the shelf's: how far above and below the middle its two pairs of poles lie and
    /// how damped they are, and the sections there, the lower first.
    poles: [(f64, f64); 2],
    tunings: [[Tuning; 2]; 2],
    sections: [[Section; 2]; 2],
    /// Each side's gain, and what its sections are read with for it.
    gains: [f64; 2],
    weights: [[[[f64; 3]; 2]; 2]; 2],
}

impl Span {
    /// Tunes it to where the crossovers are now.
    pub(super) fn follow(&mut self, crossovers: &Crossovers) {
        if self.at == crossovers.at {
            return;
        }
        self.at = crossovers.at;
        let (middle, width) = span(self.at);
        self.width = width;
        for ((pole, tunings), damping) in self.poles.iter_mut().zip(&mut self.tunings).zip(BUTTERWORTH) {
            *pole = super::eq::wrapped(width, damping / 2.0);
            *tunings = [middle / pole.0, middle * pole.0].map(|g| Tuning::new(g, 2.0 * pole.1));
        }
        self.gains = [f64::NAN; 2];
    }

    /// What the sections are read with at `gain`. The lower one gives all that is above it the band's
    /// gain and the upper one takes it off again above the band, so what is below passes both as it is.
    fn weights(&self, gain: f64) -> [[[f64; 3]; 2]; 2] {
        let root = gain.sqrt().sqrt();
        std::array::from_fn(|k| {
            let (pole, zero) = (self.poles[k], super::eq::wrapped(root * self.width, BUTTERWORTH[k] / 2.0));
            let (damped, nearer) = (zero.1 / pole.1, zero.0 / pole.0);
            [[1.0, damped * nearer, nearer * nearer], [1.0, damped / nearer, 1.0 / (nearer * nearer)]]
        })
    }

    /// The next frame with the band of each side times its gain (over 0).
    pub(super) fn turn(&mut self, frame: [f64; 2], gains: [f64; 2]) -> [f64; 2] {
        if gains != self.gains {
            let left = self.weights(gains[0]);
            self.weights = [left, if gains[1] == gains[0] { left } else { self.weights(gains[1]) }];
            self.gains = gains;
        }
        let mut out = frame;
        for (k, (sections, tunings)) in self.sections.iter_mut().zip(&self.tunings).enumerate() {
            for (n, (section, tuning)) in sections.iter_mut().zip(tunings).enumerate() {
                for (side, x) in out.iter_mut().enumerate() {
                    *x = section.weigh(*x, side, tuning, self.weights[side][k][n]);
                }
            }
        }
        out
    }
}

/// The middle of the band `Span` turns between crossovers at `at`, and how wide it is against that.
fn span([lower, upper]: [f64; 2]) -> (f64, f64) {
    let (lower, upper) = (lower / REACH, upper * REACH);
    let middle = (lower * upper).sqrt();
    (middle, (upper - lower) / middle)
}

/// How many dB a `Span` between crossovers at `freqs` turns `hz` by at `gain` dB, at a rate of `rate`.
pub fn span_db(hz: f64, freqs: [f64; 2], gain: f64, rate: f64) -> f64 {
    let warped = |hz: f64| (PI * hz.clamp(10.0, rate * 0.4999) / rate).tan();
    let (middle, width) = span(freqs.map(|f| warped(f.min(rate * 0.45))));
    let from = warped(hz) / middle;
    let off = ((from - 1.0 / from) / width).powi(8);
    10.0 * ((10f64.powf(gain / 10.0) + off) / (1.0 + off)).log10()
}

/// The last samples of a band, to find what it reaches between them: a tone near a simple fraction
/// of the rate has its peaks fall on samples and between them in turns, which heard at the samples
/// alone is a beat of up to 3 dB.
#[derive(Clone, Copy, Default)]
struct Between {
    recent: [f64; 6],
}

impl Between {
    /// Takes `x` in; how far it is from zero, or, if that is further, the point halfway between two
    /// samples a little before it (a windowed sinc of six samples).
    fn peak(&mut self, x: f64) -> f64 {
        let [_, a, b, c, d, e] = self.recent;
        let f = x;
        self.recent = [a, b, c, d, e, f];
        let half = (150.0 * (c + d) - 25.0 * (b + e) + 3.0 * (a + f)) / 256.0;
        x.abs().max(half.abs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48000.0;

    /// The level of a tone at `hz` (its peak at 1) through `turn`, in dB, once it has settled, by least
    /// squares on a sine and a cosine; on the left, the right silent.
    fn level(hz: f64, mut turn: impl FnMut([f64; 2]) -> [f64; 2]) -> f64 {
        let (n, from) = (36000, 24000);
        let (mut s, mut c, mut ss, mut cc, mut sc) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for i in 0..n {
            let (sin, cos) = (std::f64::consts::TAU * hz * i as f64 / RATE).sin_cos();
            let [v, right] = turn([sin, 0.0]);
            assert_eq!(right, 0.0, "each side by itself");
            if i >= from {
                (s, c, ss, cc, sc) = (s + v * sin, c + v * cos, ss + sin * sin, cc + cos * cos, sc + sin * cos);
            }
        }
        let det = ss * cc - sc * sc;
        20.0 * ((s * cc - c * sc) / det).hypot((c * ss - s * sc) / det).log10()
    }

    #[test]
    fn the_shelves_turn_each_band_as_a_linkwitz_riley_crossover_would() {
        // Against the Band Split's own bands at 24 dB an octave, each times its gain and added up:
        // within 0.05 dB from 30 Hz to 16 kHz, whatever the gains (measured: 0.027 at most).
        let freqs = [200.0, 2500.0];
        for gains in [[0.1, 1.0, 1.0], [1.0, 0.1, 1.0], [1.0, 1.0, 0.1], [2.0, 0.5, 4.0], [0.02, 3.0, 0.3]] {
            for k in 0..=18 {
                let hz = 30.0 * 2f64.powf(k as f64 / 2.0);
                let mut shelves = Shelves::default();
                let mut at = Crossovers::new(RATE);
                at.ask(freqs);
                let turned = level(hz, |frame| shelves.turn(frame, gains, &at));
                let mut splitter = crate::audio::split::Splitter::new(RATE);
                let mut crossovers = [f64::INFINITY; crate::model::split::MOST - 1];
                crossovers[..2].copy_from_slice(&freqs);
                splitter.set(crossovers, 1);
                let mut bands = [0.0; crate::model::split::MOST];
                let split = level(hz, |[l, _]| {
                    splitter.split(l, 0, 3, &mut bands);
                    [bands.iter().zip(gains).map(|(band, gain)| band * gain).sum(), 0.0]
                });
                assert!((turned - split).abs() < 0.05, "{gains:?} at {hz:.0} Hz: {turned:.3} dB against {split:.3}");
            }
        }
    }

    #[test]
    fn with_its_gains_alike_a_sound_passes_as_it_was_wherever_the_crossovers_go() {
        let mut shelves = Shelves::default();
        let mut crossovers = Crossovers::new(RATE);
        let mut state = 5u32;
        for i in 0..48000 {
            if i % 16 == 0 {
                let sway = (std::f64::consts::TAU * 8.0 * i as f64 / RATE).sin();
                crossovers.ask([200.0 * 2f64.powf(sway), 3000.0 * 2f64.powf(-sway)]);
            }
            crossovers.step();
            let frame = [super::super::dsp::white(&mut state), super::super::dsp::white(&mut state)];
            assert_eq!(shelves.turn(frame, [1.0; 3], &crossovers), frame, "sample {i}");
        }
    }

    #[test]
    fn a_span_turns_its_middle_by_all_of_its_gain_however_narrow_and_as_it_is_drawn() {
        // A band an octave wide asked down 12 dB came down 5.7 in its middle from a crossover's halves.
        for (freqs, rate) in [([5000.0, 6250.0], 48000.0), ([4000.0, 8000.0], 44100.0), ([4000.0, 14000.0], 48000.0), ([2000.0, 20000.0], 96000.0)] {
            for gain in [-24.0, -12.0, -3.0, 6.0] {
                let turned = |hz: f64| {
                    let (mut span, mut at) = (Span::default(), Crossovers::new(rate));
                    at.ask(freqs);
                    span.follow(&at);
                    // `level` counts the tone at `RATE`.
                    level(hz * RATE / rate, |frame| span.turn(frame, [10f64.powf(gain / 20.0); 2]))
                };
                let drawn = |hz: f64| span_db(hz, freqs, gain, rate);
                assert!((drawn((freqs[0] * freqs[1]).sqrt()) - gain).abs() < 0.3, "{freqs:?} at {gain} dB: {:.2} in its middle", drawn((freqs[0] * freqs[1]).sqrt()));
                for hz in [300.0, 1000.0, freqs[0], (freqs[0] * freqs[1]).sqrt(), freqs[1], 18000.0] {
                    assert!((turned(hz) - drawn(hz)).abs() < 0.02, "{freqs:?} at {gain} dB: {hz:.0} Hz by {:.3} dB, drawn {:.3}", turned(hz), drawn(hz));
                }
                assert!(drawn(freqs[0] / 2.0).abs() < 0.25, "and little an octave under it: {:.2} dB", drawn(freqs[0] / 2.0));
            }
        }
    }

    #[test]
    fn a_span_leaves_a_side_it_does_not_turn_as_it_was_and_what_is_under_it_without_a_tick() {
        // The left's gain going down 20 dB and back up at random, over a millisecond, the right's at 1,
        // the band moving: the right to the bit, and on the left what a full-scale 100 Hz sine has over
        // 2 kHz.
        let mut span = Span::default();
        let mut crossovers = Crossovers::new(RATE);
        let mut over = [Edge::default(); 2];
        over.iter_mut().for_each(|edge| edge.tune((PI * 2000.0 / RATE).tan()));
        let (mut state, mut to, mut gain, mut power) = (3u32, 1.0, 1.0, 0f64);
        for i in 0..96000 {
            if i % 64 == 0 {
                to = if super::super::dsp::white(&mut state) > 0.0 { 0.1 } else { 1.0 };
                crossovers.ask([4000.0 * 2f64.powf(super::super::dsp::white(&mut state)), 14000.0]);
            }
            crossovers.step();
            span.follow(&crossovers);
            gain += (to - gain) / (0.001 * RATE);
            let noise = super::super::dsp::white(&mut state);
            let [left, right] = span.turn([(std::f64::consts::TAU * 100.0 * i as f64 / RATE).sin(), noise], [gain, 1.0]);
            assert_eq!(right, noise, "sample {i}");
            let left = over.iter_mut().fold(left, |x, edge| edge.above(x, 0));
            if i >= 48000 {
                power += left * left / 48000.0;
            }
        }
        let under = 10.0 * (2.0 * power).log10();
        assert!(under < -75.0, "{under:.1} dB");
    }

    #[test]
    fn crossovers_thrown_about_do_not_tick() {
        // A full-scale 100 Hz sine, the bands' gains at −12, 0 and +6 dB, the crossovers somewhere
        // else every 64 samples: what comes out over 2 kHz. From biquads set every 16 samples it was
        // 30 dB under the sine, and 17 dB with the gains alike.
        let mut shelves = Shelves::default();
        let mut crossovers = Crossovers::new(RATE);
        let mut over = [Edge::default(); 2];
        over.iter_mut().for_each(|edge| edge.tune((PI * 2000.0 / RATE).tan()));
        let mut state = 9u32;
        let mut power = 0f64;
        for i in 0..96000 {
            if i % 64 == 0 {
                let far = super::super::dsp::white(&mut state) > 0.0;
                crossovers.ask(if far { [1000.0, 1500.0] } else { [100.0, 500.0] });
            }
            crossovers.step();
            let x = (std::f64::consts::TAU * 100.0 * i as f64 / RATE).sin();
            let [out, _] = shelves.turn([x, 0.0], [0.25, 1.0, 2.0], &crossovers);
            let left = over.iter_mut().fold(out, |x, edge| edge.above(x, 0));
            if i >= 48000 {
                power += left * left / 48000.0;
            }
        }
        let under = 10.0 * (2.0 * power).log10();
        assert!(under < -100.0, "{under:.1} dB");
    }

    #[test]
    fn each_band_hears_a_note_at_its_crossover_and_little_an_octave_past_it() {
        // Passed by the crossover's halves a note there was 6 dB down in both. An octave past, 20 dB
        // down (24.6 by the crossover's).
        let heard = |hz: f64, band: usize| {
            let mut crossovers = Crossovers::new(RATE);
            crossovers.ask([200.0, 2500.0]);
            let mut ears = Ears::default();
            ears.follow(&crossovers);
            let mut most = 0f64;
            for i in 0..24000 {
                let x = (std::f64::consts::TAU * hz * i as f64 / RATE).sin();
                let level = ears.hear([0.5 * x, x])[band];
                most = if i < 12000 { 0.0 } else { most.max(level) };
            }
            20.0 * most.log10()
        };
        for (hz, bands) in [(200.0, [0, 1]), (2500.0, [1, 2])] {
            for band in bands {
                assert!((heard(hz, band) + 1.5).abs() < 0.2, "band {band} at {hz} Hz: {:.2} dB", heard(hz, band));
            }
        }
        for (hz, band) in [(400.0, 0), (100.0, 1), (5000.0, 1), (1250.0, 2)] {
            assert!(heard(hz, band) < -19.5, "band {band} at {hz} Hz: {:.2} dB", heard(hz, band));
        }
    }
}
