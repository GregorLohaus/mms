//! A magnet that follows the field it is in: another way up than down, and still holding some of it
//! once the field is gone. Tape's, and a transformer core's.
//!
//! It is Jiles and Atherton's model ("Theory of ferromagnetic hysteresis", 1986), which Chowdhury runs
//! tape by ("Real-time physical modelling for analog tape machines", DAFx-19), without the share of its
//! own field a magnet adds to the one it is in: for tape that is α Ms, 560 A/m, against the 22 kA/m its
//! curve is wide. Without it the part of the magnet that is slow to turn, which is M' = (Man - M) / ±k as
//! the field rises or falls, comes nearer to where the curve has it by the same share over every stretch
//! of field, which is solved whole: there is nothing to iterate, it can't run away at any rate, and it
//! goes the same way, within a hundredth, however coarsely the field is sampled.

/// What a magnet is made of.
#[derive(Clone, Copy, Debug)]
pub struct Magnet {
    /// How far the field has to move for most of what is slow to turn to follow it, as the field its
    /// curve is given: how wide the loop is.
    pub width: f64,
    /// How much of it turns with the field at once and back again, from 0 to 1.
    pub free: f64,
}

/// How magnetised one is.
#[derive(Clone, Copy, Default)]
pub struct Magnetised(f64);

impl Magnetised {
    /// The field having moved by `way`, over which the curve alone would have it at `curve` on average:
    /// how magnetised it was over that, on average too.
    pub fn follow(&mut self, magnet: &Magnet, curve: f64, way: f64) -> f64 {
        // What is slow to turn stays put while it would have to go against the field.
        let (was, lags) = (self.0, curve - self.0);
        if lags * way > 0.0 {
            self.0 += lags * (1.0 - (-way.abs() / magnet.width).exp());
        }
        let slow = (was + self.0) * 0.5;
        slow + (curve - slow) * magnet.free
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    fn langevin(x: f64) -> f64 {
        if x.abs() < 1e-3 { x / 3.0 } else { 1.0 / x.tanh() - 1.0 / x }
    }

    /// The field at `t` cycles: a swing of `most` with a smaller, quicker one on it, so there are loops
    /// within the loop.
    fn field(t: f64, most: f64) -> f64 {
        most * ((TAU * t).sin() * 0.8 + (TAU * 5.0 * t).sin() * 0.2)
    }

    /// How magnetised tape is over its second cycle, on average over each of 400 stretches of it, sampled
    /// `steps` times in each.
    fn run(magnet: &Magnet, most: f64, steps: usize) -> Vec<f64> {
        let mut held = Magnetised::default();
        let mut from = 0.0;
        let (mut out, mut sum) = (Vec::new(), 0.0);
        for k in 1..=800 * steps {
            let to = field(k as f64 / (400 * steps) as f64, most);
            sum += held.follow(magnet, langevin((from + to) * 1.5), to - from);
            from = to;
            if k % steps == 0 {
                out.push(std::mem::take(&mut sum) / steps as f64);
            }
        }
        out.split_off(400)
    }

    /// The whole of Jiles and Atherton's equation (Chowdhury's eq. 18), stepped finely, over the same.
    fn jiles_atherton(most: f64) -> Vec<f64> {
        let (ms, a, alpha, k, c) = (3.5e5, 2.2e4, 1.6e-3, 2.7e4, 0.17);
        let (mut m, mut from) = (0.0f64, 0.0);
        let (mut out, mut sum) = (Vec::new(), 0.0);
        const FINE: usize = 400;
        for n in 1..=800 * FINE {
            let to = field(n as f64 / (400 * FINE) as f64, most) * 3.0 * a;
            let way = to - from;
            let q = (from + alpha * m) / a;
            let steep = if q.abs() < 1e-3 { 1.0 / 3.0 } else { 1.0 / (q * q) - 1.0 / (q.tanh() * q.tanh()) + 1.0 };
            let lags = ms * langevin(q) - m;
            let slow = if lags * way > 0.0 { (1.0 - c) * lags / ((1.0 - c) * k * way.signum() - alpha * lags) } else { 0.0 };
            m += way * (slow + c * ms / a * steep) / (1.0 - c * alpha * ms / a * steep);
            sum += m / ms;
            from = to;
            if n % FINE == 0 {
                out.push(std::mem::take(&mut sum) / FINE as f64);
            }
        }
        out.split_off(400)
    }

    #[test]
    fn it_goes_where_jiles_and_athertons_tape_goes() {
        // Their loop, as wide and as free as theirs is for tape, in fields of three times its curve's width.
        let magnet = Magnet { width: 27.0 / 66.0, free: 0.17 };
        for most in [0.3, 1.0, 3.0] {
            let (ours, theirs) = (run(&magnet, most, 1), jiles_atherton(most));
            let top = theirs.iter().fold(0f64, |m, v| m.max(v.abs()));
            let off = ours.iter().zip(&theirs).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
            assert!(off < 0.04 * top, "swinging {most}: {off:.4} off where it reaches {top:.3}");
        }
    }

    #[test]
    fn it_goes_the_same_way_however_finely_the_field_is_sampled() {
        let magnet = Magnet { width: 0.4, free: 0.5 };
        for most in [0.2, 1.0, 4.0] {
            let (coarse, fine) = (run(&magnet, most, 1), run(&magnet, most, 64));
            let off = coarse.iter().zip(&fine).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
            let top = fine.iter().fold(0f64, |m, v| m.max(v.abs()));
            assert!(off < 0.003 * top, "swinging {most}: {off:.5} off where it reaches {top:.3}");
        }
    }

    #[test]
    fn it_holds_some_of_the_field_and_lets_go_when_shaken() {
        let magnet = Magnet { width: 0.4, free: 0.5 };
        let mut held = Magnetised::default();
        let mut from = 0.0;
        let mut to = |held: &mut Magnetised, field: f64| {
            let mut m = 0.0;
            for k in 1..=100 {
                let at = from + (field - from) * k as f64 / 100.0;
                let last = from + (field - from) * (k - 1) as f64 / 100.0;
                m = held.follow(&magnet, langevin((at + last) * 1.5), at - last);
            }
            from = field;
            m
        };
        to(&mut held, 3.0);
        let left = to(&mut held, 0.0);
        assert!(left > 0.1, "a magnet once the field is gone: {left}");
        // Less and less either way, as tape is wiped.
        for k in 0..200 {
            let field = 3.0 * (-(k as f64) / 30.0).exp() * if k % 2 == 0 { -1.0 } else { 1.0 };
            to(&mut held, field);
        }
        let wiped = to(&mut held, 0.0);
        assert!(wiped.abs() < 0.02 * left.max(0.1) + 0.005, "wiped, {wiped} is left");
    }
}
