//! A magnet that follows the field it is in: another way up than down, and still holding some of it
//! once the field is gone. Tape's, and a transformer core's.
//!
//! It is Jiles and Atherton's model ("Theory of ferromagnetic hysteresis", 1986), which Chowdhury runs
//! tape by ("Real-time physical modelling for analog tape machines", DAFx-19), without the share of its
//! own field a magnet adds to the one it is in: for tape that is α Ms, 560 A/m, against the 22 kA/m its
//! curve is wide. Without it the part of the magnet that is slow to turn, which is M' = (Man - M) / ±k as
//! the field rises or falls, comes nearer to where the curve has it by the same share over every stretch
//! of field, which is solved whole: there is nothing to iterate, it can't run away at any rate, and it
//! goes the same way however finely the field is sampled.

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
    /// The field having moved by `way`, where the curve alone would have it at `curve`: how magnetised
    /// it is.
    pub fn follow(&mut self, magnet: &Magnet, curve: f64, way: f64) -> f64 {
        // What is slow to turn stays put while it would have to go against the field.
        let lags = curve - self.0;
        if lags * way > 0.0 {
            self.0 += lags * (1.0 - (-way.abs() / magnet.width).exp());
        }
        self.0 + (curve - self.0) * magnet.free
    }
}
