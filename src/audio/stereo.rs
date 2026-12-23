//! The two sides of a sound: what they share and what sets them apart (the mid and the side), how far
//! apart they are heard, where between the speakers a sound is panned, and the lows kept in the
//! middle. Every device that does any of these does it here.

use std::f64::consts::FRAC_PI_4;

use super::dsp::Eased;
use super::split::Splitter;
use crate::model::split;

/// What the two sides of `frame` share, heard in the middle, and what sets them apart: half of them
/// added up and half of what the left has over the right.
#[inline]
pub(super) fn mid_side([left, right]: [f64; 2]) -> [f64; 2] {
    [(left + right) * 0.5, (left - right) * 0.5]
}

/// The left and the right of a mid and a side.
#[inline]
pub(super) fn left_right([mid, side]: [f64; 2]) -> [f64; 2] {
    [mid + side, mid - side]
}

/// `frame` with its sides `width` times as far apart: at 0 both are what they share, at 1 it is as
/// it was. Mixed to one it is the same at any width.
#[inline]
pub(super) fn widen(frame: [f64; 2], width: f64) -> [f64; 2] {
    let [mid, side] = mid_side(frame);
    left_right([mid, side * width])
}

/// Each side's gain for a sound panned to `at`, from -1 (left) through 0 to 1 (right): exactly 1 in
/// the middle, and as much power in all wherever it is, so all the way over that side is 3 dB up.
pub fn pan(at: f64) -> [f64; 2] {
    let (sin, cos) = (at.clamp(-1.0, 1.0) * FRAC_PI_4).sin_cos();
    [cos - sin, cos + sin]
}

/// The slope the lows are parted at, a choice of `split::SLOPES`: 24 dB an octave.
const SLOPE: usize = 1;

/// How long each of the two stages takes that fade the crossover in and out, in seconds.
const FADE: f64 = 0.004;

/// Plays what is below a frequency in the middle and leaves what is above as far apart as it was.
///
/// What the sides share goes through the crossover whole (its halves added up, which only turns its
/// phase) and what sets them apart through its high half alone. The two are turned alike at every
/// frequency, so a sound on one side comes nearer the middle the lower it is without the sides
/// falling out of step, and mixed to one it is as loud at every frequency as it was. Cutting the
/// lows of the side alone, the mid left as it is, would turn the one against the other: a tone on
/// the left at the frequency would come out on the right.
pub(super) struct LowMono {
    sample_rate: f64,
    splitter: Splitter,
    /// How much of what comes out has gone through the crossover: all or nothing, but on the way.
    amount: Eased<1>,
}

impl LowMono {
    pub(super) fn new(sample_rate: f64) -> Self {
        Self { sample_rate, splitter: Splitter::new(sample_rate), amount: Eased::new(FADE, sample_rate) }
    }

    /// Asks for the lows below `freq` in the middle, or for none of them. Asked for another
    /// frequency it glides there; switched on or off it fades.
    pub(super) fn set(&mut self, freq: Option<f64>) {
        if let Some(freq) = freq {
            let mut freqs = [f64::INFINITY; split::MOST - 1];
            freqs[0] = freq;
            self.splitter.set(freqs, SLOPE);
        }
        self.amount.ask([freq.is_some() as u8 as f64]);
    }

    /// Whether it passes what it is given as it is.
    pub(super) fn idle(&self) -> bool {
        self.amount.rests_at([0.0])
    }

    pub(super) fn run(&mut self, frame: [f64; 2]) -> [f64; 2] {
        let moving = self.amount.step();
        let [amount] = self.amount.at();
        if amount == 0.0 {
            // Off, it forgets what it held, so it comes back from rest.
            if moving {
                self.splitter = Splitter::new(self.sample_rate);
            }
            return frame;
        }
        let ([mid, side], mut mids, mut sides) = (mid_side(frame), [0.0; split::MOST], [0.0; split::MOST]);
        self.splitter.split(mid, 0, 2, &mut mids);
        self.splitter.split(side, 1, 2, &mut sides);
        let kept = left_right([mids[0] + mids[1], sides[1]]);
        [0, 1].map(|ch| frame[ch] + (kept[ch] - frame[ch]) * amount)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{SQRT_2, TAU};

    const RATE: f64 = 48000.0;

    #[test]
    fn mid_and_side_go_back_to_left_and_right_exactly() {
        let mut seed = 11u32;
        for _ in 0..100000 {
            let frame = [super::super::dsp::white(&mut seed) * 2.0, super::super::dsp::white(&mut seed) * 2.0];
            for back in [left_right(mid_side(frame)), widen(frame, 1.0)] {
                assert!(back.iter().zip(frame).all(|(b, x)| (b - x).abs() <= 4.0 * f64::EPSILON), "{frame:?} came back {back:?}");
            }
        }
        assert_eq!(widen([0.75, -0.25], 0.0), [0.25; 2], "no width: what they share");
        assert_eq!(widen([0.75, -0.25], 2.0), [1.25, -0.75], "twice as far apart, adding up to as much");
    }

    #[test]
    fn a_pan_is_as_loud_wherever_it_is_and_exactly_one_in_the_middle() {
        assert_eq!(pan(0.0), [1.0; 2]);
        for k in -100..=100 {
            let [l, r] = pan(k as f64 / 100.0);
            assert!((l * l + r * r - 2.0).abs() < 1e-12 && l > -1e-12 && r > -1e-12, "at {k}%: {l} {r}");
        }
        let [l, r] = pan(1.0);
        assert!(l.abs() < 1e-12 && (r - SQRT_2).abs() < 1e-12, "all the way over it is 3 dB up there and silent here: {l} {r}");
        assert_eq!(pan(-7.0), pan(-1.0));
    }

    /// A tone of `hz` at `gains` on each side through the lows' crossover at `below`, once settled:
    /// how each side comes out, as the sine and cosine of the tone.
    fn heard(below: f64, hz: f64, gains: [f64; 2], rate: f64) -> [[f64; 2]; 2] {
        let mut low = LowMono::new(rate);
        low.set(Some(below));
        let (n, skip) = ((0.6 * rate) as usize, (0.3 * rate) as usize);
        let mut sums = [[0.0; 2]; 2];
        for i in 0..n {
            let (sin, cos) = (TAU * hz * i as f64 / rate).sin_cos();
            let out = low.run(gains.map(|g| g * sin));
            // Over whole cycles, so the two don't leak into each other.
            let whole = ((n - skip) as f64 * hz / rate).floor() * rate / hz;
            if i >= skip && ((i - skip) as f64) < whole {
                for (sum, y) in sums.iter_mut().zip(out) {
                    sum[0] += y * sin * 2.0 / whole;
                    sum[1] += y * cos * 2.0 / whole;
                }
            }
        }
        sums
    }

    fn size([a, b]: [f64; 2]) -> f64 {
        a.hypot(b)
    }

    #[test]
    fn the_lows_go_to_the_middle_in_step_and_mixed_to_one_stay_as_loud() {
        for rate in [44100.0, 48000.0, 96000.0] {
            for hz in [30.0, 60.0, 90.0, 120.0, 160.0, 240.0, 480.0, 2000.0, 9000.0] {
                // Only on the left.
                let [l, r] = heard(120.0, hz, [1.0, 0.0], rate);
                let mono = size([l[0] + r[0], l[1] + r[1]]);
                assert!((20.0 * mono.log10()).abs() < 0.02, "{hz} Hz at {rate}: {:.3} dB mixed to one", 20.0 * mono.log10());
                // How far apart the sides still are: the high half of a 24 dB crossover.
                let steep = (hz / 120.0f64).powi(4);
                let apart = size([l[0] - r[0], l[1] - r[1]]);
                let want = steep / (1.0 + steep);
                assert!((apart - want).abs() < 0.01, "{hz} Hz at {rate}: {apart:.4} apart, against {want:.4}");
                // In step: the left never quieter than the right, and what is on the right not turned
                // against it (the side cut alone, a tone at the crossover came out on the right).
                let turned = (l[0] * r[0] + l[1] * r[1]) / (size(l) * size(r)).max(1e-9);
                assert!(size(l) >= size(r) - 1e-6 && (size(r) < 1e-2 || turned > 0.99), "{hz} Hz at {rate}: {:.3} left, {:.3} right, {turned:.3} alike", size(l), size(r));
            }
        }
    }

    #[test]
    fn the_lows_crossover_off_leaves_the_sound_alone_and_fades_in_and_out() {
        let mut low = LowMono::new(RATE);
        low.set(None);
        assert!(low.idle());
        assert_eq!(low.run([0.3, -0.7]), [0.3, -0.7]);
        // On and off every 0.2 s under a 100 Hz tone, the sides opposite: the steepest step
        // against the tone's own.
        let (mut last, mut steepest) = ([0.0; 2], 0.0f64);
        for i in 0..96000 {
            if i % 9600 == 0 {
                low.set((i / 9600 % 2 == 1).then_some(120.0));
            }
            let x = (TAU * 100.0 * i as f64 / RATE).sin();
            let out = low.run([x, -x]);
            steepest = steepest.max((out[0] - last[0]).abs());
            last = out;
        }
        assert!(steepest < 2.5 * TAU * 100.0 / RATE, "{:.1} times as steep as the tone", steepest / (TAU * 100.0 / RATE));
        low.set(None);
        let mut took = 0;
        while !low.idle() && took < 48000 {
            low.run([0.0; 2]);
            took += 1;
        }
        assert!(took < 7200, "{took} samples to fade out");
        assert_eq!(low.run([0.3, -0.7]), [0.3, -0.7], "off again it is out of the way, holding nothing");
    }
}
