//! The envelope follower: how loud a sound is, moment by moment, with an attack and a release. An
//! effect feeds it its own input or its key, whichever is to move it.

use super::dynamics::{HOLD, PeakHold, Smooth, Times};

/// Follows the level given it, up over the attack and down over the release, each most of the way
/// (1 − 1/e) in its time.
///
/// It holds each peak for as long as half a turn of the lowest tone lasts (`dynamics::HOLD`), so it
/// stands still under a steady tone, however short the times, where following each half wave would
/// have what it moves buzz at the tone's pitch.
pub(super) struct Follower {
    hold: PeakHold,
    window: u64,
    /// The longest it can hold a peak, in seconds.
    most: f64,
    smooth: Smooth,
    times: Times,
    rate: f64,
    /// The attack and release the times are for, in milliseconds.
    set: [f64; 2],
}

impl Follower {
    pub(super) fn new(rate: f64) -> Self {
        Self::holding(rate, 0.0)
    }

    /// One that can be told to hold its peaks for up to `most` seconds more.
    pub(super) fn holding(rate: f64, most: f64) -> Self {
        let set = [10.0, 100.0];
        Self { hold: PeakHold::with_room(rate, most), window: (HOLD * rate).round() as u64, most: HOLD + most, smooth: Smooth::default(), times: Times::new(set[0], set[1], false, rate), rate, set }
    }

    /// Its attack and release, in milliseconds.
    pub(super) fn set(&mut self, attack: f64, release: f64) {
        if self.set != [attack, release] {
            self.set = [attack, release];
            self.times = Times::new(attack, release, false, self.rate);
        }
    }

    /// How much longer than a low tone needs it holds each peak before it lets go, in seconds.
    pub(super) fn hold(&mut self, seconds: f64) {
        self.window = ((HOLD + seconds).min(self.most) * self.rate).round().max(1.0) as u64;
    }

    /// Takes a sample's level (0 or more, in whatever it is to follow) and gives where it has come to.
    pub(super) fn next(&mut self, level: f64) -> f64 {
        self.smooth.next(self.hold.next(level, self.window), &self.times)
    }

    /// The same for a stereo sample: by the louder of its sides.
    pub(super) fn hear(&mut self, [l, r]: [f64; 2]) -> f64 {
        self.next(l.abs().max(r.abs()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where a follower at `rate` comes to at each millisecond of `level` (by the time in seconds).
    fn follow(rate: f64, attack: f64, release: f64, seconds: f64, level: impl Fn(f64) -> f64) -> Vec<f64> {
        let mut follower = Follower::new(rate);
        follower.set(attack, release);
        let out: Vec<f64> = (0..(seconds * rate) as usize).map(|i| level(i as f64 / rate)).map(|x| follower.hear([x, 0.0])).collect();
        out.into_iter().step_by(rate as usize / 1000).collect()
    }

    #[test]
    fn it_comes_up_over_the_attack_and_down_over_the_release_at_any_rate() {
        for rate in [44100.0, 48000.0, 96000.0] {
            let way = follow(rate, 20.0, 200.0, 1.5, |t| if t < 0.5 { 0.5 } else { 0.0 });
            assert!((way[20] - 0.5 * 0.632).abs() < 0.02 && (way[499] - 0.5).abs() < 1e-3, "{rate}: {:.3} after 20 ms, {:.3} held", way[20], way[499]);
            // Down from where the hold of 25 ms ends; the attack's stage follows the release's.
            assert!((way[725] - 0.5 * 0.368).abs() < 0.02, "{rate}: {:.3} 200 ms after the hold", way[725]);
        }
    }

    #[test]
    fn it_holds_a_peak_as_long_as_it_is_told() {
        let mut follower = Follower::holding(1000.0, 0.5);
        follower.set(0.0, 10.0);
        follower.hold(0.3);
        let way: Vec<f64> = (0..600).map(|i| follower.next(if i == 0 { 1.0 } else { 0.0 })).collect();
        assert!((way[320] - 1.0).abs() < 1e-9 && way[400] < 0.01, "{:.3} at 320 ms, {:.3} at 400", way[320], way[400]);
    }

    #[test]
    fn it_stands_still_under_a_low_tone_however_fast_it_is() {
        let way = follow(48000.0, 1.0, 10.0, 1.0, |t| (std::f64::consts::TAU * 41.0 * t).sin() * 0.7);
        let (least, most) = way[200..].iter().fold((f64::INFINITY, 0f64), |(a, b), v| (a.min(*v), b.max(*v)));
        assert!(most - least < 0.002 && (most - 0.7).abs() < 0.005, "between {least:.3} and {most:.3}");
    }
}
