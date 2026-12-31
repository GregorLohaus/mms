//! A bank of band-pass filters side by side over a range of frequencies: what takes a sound apart
//! into bands for a vocoder.
//!
//! The bands are as wide as each other in hearing, not in Hz or in octaves: their edges are evenly
//! apart on the ERB-rate scale (Glasberg and Moore, 1990), which is near even below a few hundred Hz,
//! where a voice's harmonics lie further apart than octave bands would, and near octaves above. Each
//! is a Butterworth band-pass of the 6th order (18 dB an octave and more either side, as third-octave
//! analysers use): neighbours meet at -3 dB a quarter turn apart in phase, so together they are as
//! loud there as either is in its middle.

use std::f64::consts::PI;

use super::filter::{Stage, warped};

/// The most bands a bank has.
pub const MOST: usize = 40;
/// The sections each band's filter is made of.
const SECTIONS: usize = 3;

/// Where a frequency is on the ERB-rate scale, and back.
fn erb(hz: f64) -> f64 {
    21.4 * (1.0 + 0.004_37 * hz).log10()
}

fn from_erb(erb: f64) -> f64 {
    (10f64.powf(erb / 21.4) - 1.0) / 0.004_37
}

/// `bands` side by side from `low` to `high`, each `width` times as wide as it takes to meet the next.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Layout {
    pub bands: usize,
    pub low: f64,
    pub high: f64,
    pub width: f64,
}

impl Layout {
    /// How far apart two bands' middles are, on the ERB-rate scale.
    fn step(&self) -> f64 {
        (erb(self.high) - erb(self.low)) / self.bands as f64
    }

    /// Where the bands meet, in Hz: `k` of them up from the lowest's bottom, or part of one.
    pub fn at(&self, k: f64) -> f64 {
        from_erb(erb(self.low) + k * self.step())
    }

    /// Band `k`'s middle, in Hz.
    pub fn middle(&self, k: usize) -> f64 {
        self.at(k as f64 + 0.5)
    }

    /// Which band `hz` is in the middle of: between two, a fraction; under 0 below the first's.
    pub fn place(&self, hz: f64) -> f64 {
        (erb(hz) - erb(self.low)) / self.step() - 0.5
    }

    /// Band `k`'s edges, in Hz: where it is 3 dB down.
    pub fn edges(&self, k: usize) -> [f64; 2] {
        [-0.5, 0.5].map(|side| self.at(k as f64 + 0.5 + side * self.width).max(10.0))
    }
}

/// The bands' filters as each section is set (`filter::Stage`s, which hold what passes through them
/// whatever they are set to, so the bands can move while they play).
#[derive(Clone)]
pub struct Design {
    bands: usize,
    /// For each section, each band's: what it weighs its states and input by.
    a: [[[f64; MOST]; 3]; SECTIONS],
    /// How much the last section, in the band's middle, is damped.
    damping: [f64; MOST],
    /// What goes into each section times, so each passes the band's middle as it is. One by one, not all
    /// at the first: what a section holds is then as loud as the sound, however narrow the band, and
    /// stays that when the bands move. Held at the level of a wide one, it rang on in a narrow one a
    /// thousand times as loud.
    gain: [[f64; MOST]; SECTIONS],
    /// Each band's root mean square of white noise of 1.
    pub noise: [f64; MOST],
}

impl Default for Design {
    fn default() -> Self {
        Self { bands: 0, a: [[[0.0; MOST]; 3]; SECTIONS], damping: [0.0; MOST], gain: [[0.0; MOST]; SECTIONS], noise: [0.0; MOST] }
    }
}

impl Design {
    pub fn bands(&self) -> usize {
        self.bands
    }

    pub fn set(&mut self, layout: &Layout, rate: f64) {
        self.bands = layout.bands.min(MOST);
        for k in 0..self.bands {
            let [low, high] = layout.edges(k).map(|hz| hz.min(rate * 0.46));
            // A band over what the rate holds is silent (its noise is weighed against 1, not nothing).
            let there = layout.middle(k) < rate * 0.46;
            let [from, to] = [low.min(high * 0.98), high].map(|hz| warped(hz, rate));
            let (middle, width) = ((from * to).sqrt(), to - from);
            // The low-pass's poles turned into the band's: s becomes (s² + middle²) / (width s). The
            // real one gives a section in the middle; the pair (its poles 60° off the axis) one either
            // side of it, both as sharp: q from q² with ratio + 1/ratio = r.
            let b = width / middle;
            let half = 0.5 * b;
            // p = -1/2 + i√3/2: the roots of s² - p b s + 1 (in middles).
            let (pr, pi) = (-0.5 * half, 0.5 * 3f64.sqrt() * half);
            // √((p b/2)² - 1)
            let (dr, di) = (pr * pr - pi * pi - 1.0, 2.0 * pr * pi);
            let size = (dr * dr + di * di).sqrt();
            let (rr, ri) = (((size + dr) * 0.5).max(0.0).sqrt(), ((size - dr) * 0.5).max(0.0).sqrt() * if di < 0.0 { -1.0 } else { 1.0 });
            let above = (pr + rr, pi + ri);
            let far = (above.0 * above.0 + above.1 * above.1).sqrt();
            let damping = -2.0 * above.0 / far;
            // The one in the middle last, so what is over and under its band comes out a quarter turn from
            // it either way and as loud.
            for (section, (place, damping)) in [(far, damping), (1.0 / far, damping), (1.0, b)].into_iter().enumerate() {
                let stage = Stage::new(middle * place, damping);
                for (a, v) in self.a[section].iter_mut().zip([stage.a1, stage.a2, stage.a3]) {
                    a[k] = v;
                }
                self.damping[k] = stage.k;
                // How much the section passes of the middle (in the last, 1 over its damping).
                let x = 1.0 / place;
                self.gain[section][k] = if there { ((1.0 - x * x).powi(2) + (damping * x).powi(2)).sqrt() / x } else { 0.0 };
            }
            // A Butterworth filter of the 3rd order lets as much noise by as a square one π/3 as wide.
            self.noise[k] = if there { (2.0 * (high - low) / rate * PI / 3.0).sqrt() } else { 1.0 };
        }
    }
}

/// What a sound left in a bank's filters.
#[derive(Clone)]
pub struct FilterBank {
    held: [[[f64; MOST]; 2]; SECTIONS],
    /// Each band now, and the same a quarter turn on: together they are as far out as the band's
    /// wave reaches, whatever moment of it this is.
    pub out: [f64; MOST],
    pub turned: [f64; MOST],
}

impl Default for FilterBank {
    fn default() -> Self {
        Self { held: [[[0.0; MOST]; 2]; SECTIONS], out: [0.0; MOST], turned: [0.0; MOST] }
    }
}

impl FilterBank {
    /// Takes the next sample: its bands into `out`, and turned into `turned`.
    pub fn run(&mut self, x: f64, design: &Design) {
        let n = design.bands.min(MOST);
        let mut band = [x; MOST];
        let mut turned = [0.0; MOST];
        for ((held, a), gain) in self.held.iter_mut().zip(&design.a).zip(&design.gain) {
            let [s1, s2] = held;
            let [a1, a2, a3] = a;
            for k in 0..n {
                let x = band[k] * gain[k];
                let v = x - s2[k];
                let b = a1[k] * s1[k] + a2[k] * v;
                let l = s2[k] + a2[k] * s1[k] + a3[k] * v;
                s1[k] = 2.0 * b - s1[k];
                s2[k] = 2.0 * l - s2[k];
                // Half its low less half its high, the input less the damped band and the low: as loud as
                // the band in its middle, and next to that all over it.
                turned[k] = l - 0.5 * (x - design.damping[k] * b);
                band[k] = b;
            }
        }
        self.out[..n].copy_from_slice(&band[..n]);
        self.turned[..n].copy_from_slice(&turned[..n]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How loud each band passes a sine at `hz`, once it has settled.
    fn passes(layout: &Layout, rate: f64, hz: f64) -> Vec<f64> {
        let mut design = Design::default();
        design.set(layout, rate);
        let mut bank = FilterBank::default();
        let (n, mut sums) = ((rate * 0.5) as usize, [0.0; MOST]);
        for i in 0..2 * n {
            bank.run((2.0 * PI * hz * i as f64 / rate).sin(), &design);
            if i >= n {
                sums.iter_mut().zip(&bank.out).for_each(|(sum, out)| *sum += out * out);
            }
        }
        sums[..layout.bands].iter().map(|sum| 10.0 * (2.0 * sum / n as f64).max(1e-30).log10()).collect()
    }

    /// Each band passes its middle as it is, is 3 dB down where it meets the next, and an octave past
    /// that is well out of the way, at every rate.
    #[test]
    fn bands_meet_at_their_edges() {
        for rate in [44100.0, 48000.0, 96000.0] {
            for bands in [8, 20, 40] {
                let layout = Layout { bands, low: 100.0, high: 12000.0, width: 1.0 };
                for k in [0, bands / 2, bands - 1] {
                    let at = |hz: f64| passes(&layout, rate, hz)[k];
                    let [low, high] = layout.edges(k);
                    assert!(at((low * high).sqrt()).abs() < 0.3, "{rate}, {bands} bands, {k}: {:.2} dB in the middle", at((low * high).sqrt()));
                    for edge in [low, high] {
                        assert!((at(edge) + 3.0).abs() < 0.5, "{rate}, {bands} bands, {k}: {:.2} dB at {edge:.0} Hz", at(edge));
                    }
                    assert!(at(low / 2.0) < -20.0 && (high * 2.0 > rate * 0.45 || at(high * 2.0) < -20.0));
                }
            }
        }
    }

    /// A steady sine has a steady level from the band and itself a quarter turn on, in the band's middle
    /// and at its edges, and is as loud over all of them wherever it is.
    #[test]
    fn a_steady_sound_has_a_steady_level() {
        let layout = Layout { bands: 20, low: 100.0, high: 12000.0, width: 1.0 };
        let mut design = Design::default();
        design.set(&layout, 48000.0);
        for k in [1, 6, 15] {
            let [low, high] = layout.edges(k);
            for hz in [low, layout.middle(k), high] {
                let (mut bank, mut least, mut most) = (FilterBank::default(), f64::MAX, 0f64);
                for i in 0..24000 {
                    bank.run((2.0 * PI * hz * i as f64 / 48000.0).sin(), &design);
                    if i > 12000 {
                        let level = bank.out[k].powi(2) + bank.turned[k].powi(2);
                        (least, most) = (least.min(level), most.max(level));
                    }
                }
                assert!(10.0 * (most / least).log10() < 0.5, "{hz:.0} Hz in band {k}: {:.2} dB of ripple", 10.0 * (most / least).log10());
            }
        }
        for hz in [150.0, 440.0, 1000.0, 3333.0, 8000.0] {
            let all: f64 = passes(&layout, 48000.0, hz).iter().map(|l| 10f64.powf(l / 10.0)).sum();
            assert!((10.0 * all.log10()).abs() < 1.0, "{hz} Hz: {:.2} dB over all bands", 10.0 * all.log10());
        }
    }

    /// At a rate that doesn't hold the whole range the bands over it are silent, the others as they were.
    #[test]
    fn bands_over_the_rate_are_silent() {
        let layout = Layout { bands: 20, low: 100.0, high: 12000.0, width: 1.0 };
        let loud = passes(&layout, 16000.0, 7000.0);
        for (k, level) in loud.iter().enumerate() {
            assert!(level.is_finite() && *level < 1.0, "band {k}: {level:.1} dB");
            assert!(layout.middle(k) < 7360.0 || *level < -200.0, "band {k}, over the rate, has {level:.1} dB");
        }
        assert!(passes(&layout, 16000.0, layout.middle(5))[5].abs() < 0.3);
    }

    /// Bands that move while a sound plays are no louder than it: from wide ones to narrow ones they were
    /// a thousand times as loud.
    #[test]
    fn bands_that_move_ring_no_louder_than_the_sound() {
        let layout = |bands, low, high, width| Layout { bands, low, high, width };
        let layouts = [layout(8, 50.0, 18000.0, 2.0), layout(8, 1000.0, 2000.0, 0.5), layout(40, 50.0, 18000.0, 0.5), layout(40, 1000.0, 2000.0, 0.5)];
        for (before, after) in layouts.iter().flat_map(|a| layouts.iter().map(move |b| (a, b))) {
            let (mut design, mut bank, mut most) = (Design::default(), FilterBank::default(), 0f64);
            for i in 0..9600 {
                if i % 4800 == 0 {
                    design.set(if i == 0 { before } else { after }, 48000.0);
                }
                bank.run((2.0 * PI * 1000.0 * i as f64 / 48000.0).sin(), &design);
                most = bank.out[..design.bands].iter().fold(most, |most, x| most.max(x.abs()));
            }
            assert!(most < 4.0, "{most:.1} from {before:?} to {after:?}");
        }
    }

    /// White noise is as loud in each band as `noise` says.
    #[test]
    fn noise_is_as_loud_as_worked_out() {
        let layout = Layout { bands: 20, low: 100.0, high: 12000.0, width: 1.0 };
        let mut design = Design::default();
        design.set(&layout, 48000.0);
        let (mut bank, mut state, mut sums) = (FilterBank::default(), 1u32, [0.0; MOST]);
        let n = 480_000;
        for _ in 0..n {
            bank.run(crate::audio::dsp::white(&mut state) * 3f64.sqrt(), &design);
            sums.iter_mut().zip(&bank.out).for_each(|(s, o)| *s += o * o);
        }
        for (k, (sum, noise)) in sums.iter().zip(&design.noise).enumerate().take(20) {
            let off = 10.0 * (sum / n as f64).log10() - 20.0 * noise.log10();
            assert!(off.abs() < 1.0, "band {k}: {off:.2} dB");
        }
    }
}
