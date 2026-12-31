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
    use std::f64::consts::TAU;

    const RATE: f64 = 48000.0;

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
