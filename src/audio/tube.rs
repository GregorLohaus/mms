//! The tubes of an amplifier, each bending the sound along its curve (`shaping`) with what is round it
//! in the circuit, which makes one after another more than the same curve twice:
//!
//! - A `Triode` stage hears the last through a capacitor, which cuts the lows. Driven until its grid
//!   draws current, the capacitor charges through it: the note's peaks are held at the grid, and it is
//!   left closer to where the tube runs out of current until the charge has leaked away. Its cathode
//!   gives back less of the lows, and moves with how lopsided what it plays comes out. Each tube turns
//!   the wave over, so what one rounds the next cuts.
//! - The `PushPull` stage is two tubes playing half of the wave each into a loudspeaker, whose own
//!   resonance and coil change how loud they play; what comes out is fed back to even that out, all but
//!   what the Presence and the Depth leave out. The loop is solved for each sample, so there is no delay
//!   in it. Driven, it draws its supply down, which takes loudness and room from everything until it has
//!   come back up; and its grids charge too, which moves the halves apart where they meet.
//!
//! Both run at the shaping's rate, several to one going up and coming down again (`oversample`), and at
//! rest they give out nothing.

use std::f64::consts::TAU;

use rustfft::num_complex::Complex64;

use super::filter::{Pole, Stage, Svf, warped};
use super::shaping::{Sweep, TRIODE};

/// How far under its middle a triode's grid starts to draw current, as its curve is given it.
const GRID: f64 = 0.6;
/// How far the power tubes' are driven until they do.
const POWER_GRID: f64 = 1.3;

/// How much of the way there a value goes in a sample that has 1/e of it left after `seconds`.
fn follow(seconds: f64, rate: f64) -> f64 {
    1.0 - (-1.0 / (seconds * rate)).exp()
}

/// A triode and what is round it.
#[derive(Clone, Copy)]
pub(super) struct Triode {
    /// Where the capacitor before it cuts the lows, in Hz.
    pub low: f64,
    /// How much louder a quiet sound gets on its way to it.
    pub gain: f64,
    /// Where silence sits on its curve: over 0 nearer to where it runs out of current, under 0 nearer to
    /// its grid.
    pub rest: f64,
    /// How much of its gain the cathode takes from the lows, and up to where.
    pub cathode: f64,
    pub cathode_hz: f64,
    /// How quickly its grid charges the capacitor once it draws current, in seconds; none for one that
    /// is driven from so near that it doesn't.
    pub charge: Option<f64>,
    /// Where what comes after it loses its highs, in Hz.
    pub high: f64,
}

/// A triode's numbers at a rate.
#[derive(Clone, Copy)]
pub(super) struct Tuned {
    gain: f64,
    leak: f64,
    charge: f64,
    rest: f64,
    quiet: f64,
    cathode: f64,
    cathode_part: f64,
    high: f64,
}

impl Triode {
    pub(super) fn at(&self, rate: f64) -> Tuned {
        // Following its curve from one sample to the next dulls the sound as much as a pole at a quarter
        // of the rate, so the stage's own is as much higher.
        let averages = rate / 4.0;
        let high = if self.high < averages { self.high / (1.0 - (self.high / averages).powi(2)).sqrt() } else { f64::INFINITY };
        Tuned {
            gain: self.gain,
            leak: follow(1.0 / (TAU * self.low), rate),
            charge: self.charge.map_or(0.0, |seconds| follow(seconds, rate)),
            rest: self.rest,
            quiet: (TRIODE.value)(self.rest),
            cathode: self.cathode,
            cathode_part: follow(1.0 / (TAU * self.cathode_hz), rate),
            high: if high < rate * 0.45 { Pole::part(high, rate) } else { 1.0 },
        }
    }

    /// What it makes of a quiet tone at `hz`.
    pub(super) fn passes(&self, hz: f64) -> Complex64 {
        let to = |corner: f64| Complex64::new(1.0, hz / corner).inv();
        // How steep its curve is at its rest.
        let steep = ((TRIODE.value)(self.rest + 1e-4) - (TRIODE.value)(self.rest - 1e-4)) / 2e-4;
        let coupled = 1.0 - to(self.low);
        let fed = steep / (1.0 + to(self.cathode_hz) * self.cathode * steep);
        -coupled * fed * to(self.high) * self.gain
    }
}

/// What a triode stage holds of what it has played.
#[derive(Clone, Copy, Default)]
pub(super) struct Valve {
    capacitor: f64,
    cathode: f64,
    curve: Sweep,
    high: Pole,
}

impl Valve {
    /// `x` through it; `driven` is raised to how far that pushed it up its curve.
    #[inline]
    pub(super) fn run(&mut self, x: f64, t: &Tuned, driven: &mut f64) -> f64 {
        let grid = x * t.gain - self.capacitor;
        *driven = driven.max(grid.abs());
        self.capacitor += grid * t.leak - (-grid - GRID).max(0.0) * t.charge;
        let bent = self.curve.run(&TRIODE, grid + t.rest - self.cathode) - t.quiet;
        self.cathode += (bent * t.cathode - self.cathode) * t.cathode_part;
        -self.high.run(bent, t.high)
    }
}

/// What the loudspeaker does to the tubes that drive it, which push a current rather than hold a level:
/// louder where it resonates, and ever louder up where its coil takes over.
#[derive(Clone, Copy)]
pub(super) struct Load {
    pub resonance: f64,
    /// How wide that is, as its Q, and how much louder it is there.
    pub q: f64,
    pub peak: f64,
    /// From where up the coil counts, and how much.
    pub coil_hz: f64,
    pub coil: f64,
}

/// A push-pull stage and what is round it.
#[derive(Clone, Copy)]
pub(super) struct PushPull {
    /// How much of its gain it feeds back.
    pub feedback: f64,
    /// How far from their middle its halves meet at rest: with none each plays the whole wave.
    pub apart: f64,
    /// How much further its grids, charged, move them.
    pub blocks: f64,
    /// How much stronger one half is than the other.
    pub lean: f64,
    /// Under and over where the Depth and the Presence leave the feedback out.
    pub depth_hz: f64,
    pub presence_hz: f64,
    /// How quickly it draws its supply down, and how quickly that comes back up, in seconds.
    pub gives: f64,
    pub recovers: f64,
    pub load: Load,
}

/// How a push-pull stage is set: each from 0 to 1.
#[derive(Clone, Copy)]
pub(super) struct Set {
    pub presence: f64,
    pub depth: f64,
    pub sag: f64,
}

/// The most of the feedback the Presence and the Depth leave out.
const LEAVES: f64 = 0.92;
/// How far the supply goes down at a full Sag: to 1 / (1 + this) of it under a steady full draw.
const SAGS: f64 = 1.6;

/// A push-pull stage's numbers at a rate and its settings.
#[derive(Clone, Copy)]
pub(super) struct Wired {
    stage: PushPull,
    resonance: Stage,
    coil: f64,
    depth_part: f64,
    presence_part: f64,
    depth: f64,
    presence: f64,
    sag: f64,
    gives: f64,
    recovers: f64,
    charges: f64,
    leaks: f64,
    /// What makes up for how much less steep it is where its halves meet.
    level: f64,
    /// How much of a sample of current comes out, how much of that is fed back, and how much of a
    /// sample of current is taken from itself.
    out: f64,
    back: f64,
    loops: f64,
}

impl PushPull {
    pub(super) fn at(&self, set: &Set, rate: f64) -> Wired {
        let resonance = Stage::new(warped(self.load.resonance, rate), 1.0 / self.load.q);
        let [coil, depth_part, presence_part] = [self.load.coil_hz, self.depth_hz, self.presence_hz].map(|hz| Pole::part(hz, rate));
        let (depth, presence) = (set.depth * LEAVES, set.presence * LEAVES);
        let out = 1.0 + self.load.peak * resonance.k * resonance.a2 + self.load.coil * (1.0 - coil);
        let back = 1.0 - depth * depth_part - presence * (1.0 - presence_part);
        Wired {
            stage: *self,
            resonance,
            coil,
            depth_part,
            presence_part,
            depth,
            presence,
            sag: set.sag * SAGS,
            gives: follow(self.gives, rate),
            recovers: follow(self.recovers, rate),
            charges: follow(0.002, rate),
            leaks: follow(0.03, rate),
            level: (1.0 + self.apart * self.apart).powf(1.5),
            out,
            back,
            loops: self.feedback * back * out,
        }
    }

    /// How loud a tone `loud` comes out where neither the loudspeaker nor the feedback's settings count,
    /// once the supply has given as far as it does.
    pub(super) fn loud(&self, loud: f64, set: &Set) -> f64 {
        let asked = loud * (1.0 + self.feedback);
        let plays = |into: f64, supply: f64| {
            let half = |u: f64| u / (1.0 + u * u).sqrt();
            (half(into + self.apart) + half(into - self.apart)) * 0.5 * (1.0 + self.apart * self.apart).powf(1.5) * supply
        };
        let mut supply = 1.0;
        let mut out = 0.0;
        for _ in 0..3 {
            let (mut least, mut most) = (0.0, asked);
            for _ in 0..20 {
                let into = (least + most) * 0.5;
                if into + self.feedback * plays(into, supply) > asked { most = into } else { least = into }
            }
            out = plays(most, supply);
            supply = 1.0 / (1.0 + set.sag * SAGS * out);
        }
        out
    }

    /// What it makes of a quiet tone at `hz`.
    pub(super) fn passes(&self, set: &Set, hz: f64) -> Complex64 {
        let to = |corner: f64| Complex64::new(1.0, hz / corner).inv();
        let s = Complex64::new(0.0, hz / self.load.resonance);
        let resonates = s / self.load.q / (s * s + s / self.load.q + 1.0);
        let load = 1.0 + resonates * self.load.peak + (1.0 - to(self.load.coil_hz)) * self.load.coil;
        let fed = 1.0 - to(self.depth_hz) * set.depth * LEAVES - (1.0 - to(self.presence_hz)) * set.presence * LEAVES;
        load * (1.0 + self.feedback) / (1.0 + load * fed * self.feedback)
    }
}

/// What a push-pull stage holds of what it has played.
#[derive(Clone, Copy)]
pub(super) struct PowerAmp {
    /// Where the sound was on each half's curve, and how long the line to it is (`half`); nowhere before
    /// the first.
    halves: Option<[(f64, f64); 2]>,
    /// What went into the tubes last.
    into: f64,
    resonance: Svf,
    coil: Pole,
    depth: Pole,
    presence: Pole,
    /// How much it draws, and the supply that leaves it, of 1.
    drawn: f64,
    pub(super) supply: f64,
    charge: f64,
}

impl Default for PowerAmp {
    fn default() -> Self {
        Self { halves: None, into: 0.0, resonance: Svf::default(), coil: Pole::default(), depth: Pole::default(), presence: Pole::default(), drawn: 0.0, supply: 1.0, charge: 0.0 }
    }
}

/// A half's curve, u / √(1 + u²), is the slope of the line it is the length of: so its average on the
/// way from one sample to the next, which is what keeps it from folding back, is no harder to find than
/// itself, and has nothing in it that rounds away over a short way. Gives that and how it moves with
/// where the way ends.
#[inline]
fn half(from: (f64, f64), u: f64) -> (f64, f64, f64) {
    let long = (1.0 + u * u).sqrt();
    let (up, along) = (u + from.0, long + from.1);
    let mean = up / along;
    (mean, (1.0 - mean * u / long) / along, long)
}

impl PowerAmp {
    /// `x` through it, a quiet sound as loud as it came; `driven` is raised to how far that pushed the
    /// tubes.
    #[inline]
    pub(super) fn run(&mut self, x: f64, w: &Wired, driven: &mut f64) -> f64 {
        let stage = &w.stage;
        // What comes out and is fed back this sample whatever the tubes play in it.
        let held = stage.load.peak * w.resonance.k * self.resonance.back(&w.resonance) - stage.load.coil * self.coil.back(w.coil);
        let fed = w.presence * self.presence.back(w.presence_part) - w.depth * self.depth.back(w.depth_part);
        let asked = x * (1.0 + stage.feedback) - stage.feedback * (w.back * held + fed);
        // The halves, as far apart as their grids' charge has them.
        let apart = stage.apart + stage.blocks * self.charge / (1.0 + self.charge);
        let weigh = [0.5 + stage.lean * 0.5, 0.5 - stage.lean * 0.5];
        let level = w.level * self.supply;
        let quiet = stage.lean * apart / (1.0 + apart * apart).sqrt();
        // What goes into the tubes is what is asked less what they themselves feed back, which only
        // rises with it: Newton's steps get there from where the last sample was.
        let from = self.halves.unwrap_or_else(|| [apart, -apart].map(|u| (u, (1.0 + u * u).sqrt())));
        let (mut into, mut current, mut lines) = (self.into, 0.0, [1.0; 2]);
        for _ in 0..12 {
            let [a, b] = [half(from[0], into + apart), half(from[1], into - apart)];
            current = (a.0 * weigh[0] + b.0 * weigh[1] - quiet) * level;
            lines = [a.2, b.2];
            let off = into + w.loops * current - asked;
            let step = off / (1.0 + w.loops * level * (a.1 * weigh[0] + b.1 * weigh[1]));
            if step.abs() < 1e-7 * (1.0 + into.abs()) {
                break;
            }
            into -= step;
        }
        self.halves = Some([(into + apart, lines[0]), (into - apart, lines[1])]);
        self.into = into;
        *driven = driven.max(into.abs());

        let [_, rings, _] = self.resonance.run(current, &w.resonance);
        let out = current + stage.load.peak * w.resonance.k * rings + stage.load.coil * (current - self.coil.run(current, w.coil));
        self.depth.run(out, w.depth_part);
        self.presence.run(out, w.presence_part);

        let draws = current.abs();
        self.drawn += (draws - self.drawn) * if draws > self.drawn { w.gives } else { w.recovers };
        self.supply = 1.0 / (1.0 + w.sag * self.drawn);
        self.charge += (into.abs() - POWER_GRID).clamp(0.0, 4.0) * w.charges - self.charge * w.leaks;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 192000.0;
    const STAGE: PushPull = PushPull { feedback: 1.5, apart: 0.4, blocks: 0.3, lean: 0.05, depth_hz: 160.0, presence_hz: 2500.0, gives: 0.012, recovers: 0.15, load: Load { resonance: 95.0, q: 1.4, peak: 0.9, coil_hz: 2600.0, coil: 1.1 } };
    const TUBE: Triode = Triode { low: 20.0, gain: 1.0, rest: 0.1, cathode: 0.6, cathode_hz: 100.0, charge: Some(0.004), high: 9000.0 };

    /// What a tone at `hz` comes out of `through` as: its size against how loud it went in.
    fn passes(hz: f64, level: f64, mut through: impl FnMut(f64) -> f64) -> f64 {
        let n = RATE as usize / 2;
        let (mut re, mut im) = (0.0, 0.0);
        for i in 0..n {
            let (sin, cos) = (TAU * hz * i as f64 / RATE).sin_cos();
            let y = through(sin * level);
            if i >= n / 2 {
                (re, im) = (re + y * sin, im + y * cos);
            }
        }
        re.hypot(im) * 4.0 / n as f64 / level
    }

    #[test]
    fn a_quiet_sound_gets_what_the_circuit_says() {
        for hz in [40.0, 95.0, 400.0, 2000.0, 8000.0] {
            let (tuned, mut valve) = (TUBE.at(RATE), Valve::default());
            let apart = 20.0 * (passes(hz, 1e-4, |x| valve.run(x, &tuned, &mut 0.0)) / TUBE.passes(hz).norm()).log10();
            assert!(apart.abs() < 0.2, "a triode at {hz} Hz: {apart:.2} dB off");
            for set in [Set { presence: 0.0, depth: 0.0, sag: 0.5 }, Set { presence: 1.0, depth: 1.0, sag: 0.5 }] {
                let (wired, mut power) = (STAGE.at(&set, RATE), PowerAmp::default());
                let apart = 20.0 * (passes(hz, 1e-4, |x| power.run(x, &wired, &mut 0.0)) / STAGE.passes(&set, hz).norm()).log10();
                assert!(apart.abs() < 0.3, "a power amp at {hz} Hz: {apart:.2} dB off");
            }
        }
    }

    #[test]
    fn the_presence_and_the_depth_let_the_loudspeaker_go() {
        let at = |presence: f64, depth: f64, hz: f64| 20.0 * STAGE.passes(&Set { presence, depth, sag: 0.0 }, hz).norm().log10();
        assert!(at(1.0, 0.0, 6000.0) > at(0.0, 0.0, 6000.0) + 5.0 && (at(1.0, 0.0, 90.0) - at(0.0, 0.0, 90.0)).abs() < 0.5);
        assert!(at(0.0, 1.0, 90.0) > at(0.0, 0.0, 90.0) + 4.0 && (at(0.0, 1.0, 6000.0) - at(0.0, 0.0, 6000.0)).abs() < 0.5);
    }

    #[test]
    fn a_grid_driven_hard_shuts_its_tube_until_its_charge_has_gone() {
        // A loud burst, then a quiet tone: after the burst that comes out softer than before, for as long
        // as the capacitor takes, and not where the grid takes no charge.
        let left = |charge: Option<f64>| {
            let tuned = Triode { charge, low: 5.0, ..TUBE }.at(RATE);
            // The tone is what one that hears it gives over one that hears nothing but the burst.
            let mut valves = [Valve::default(); 2];
            let mut heard = [0.0f64; 3];
            for i in 0..(RATE * 0.6) as usize {
                let t = i as f64 / RATE;
                let [with, without] = [0.01, 0.0].map(|quiet| (TAU * 500.0 * t).sin() * if (0.1..0.2).contains(&t) { 6.0 } else { quiet });
                let y = valves[0].run(with, &tuned, &mut 0.0) - valves[1].run(without, &tuned, &mut 0.0);
                for (k, from) in [0.09, 0.204, 0.59].into_iter().enumerate() {
                    if (from..from + 0.004).contains(&t) {
                        heard[k] += y * (TAU * 500.0 * t).sin();
                    }
                }
            }
            [heard[1] / heard[0], heard[2] / heard[0]].map(|v| 20.0 * v.abs().log10())
        };
        let ([soon, later], [plain, _]) = (left(Some(0.004)), left(None));
        assert!(soon < -6.0 && soon < plain - 3.0 && later > -1.0, "{soon:.1} dB at once, {later:.1} later; {plain:.1} with no charge");
    }

    #[test]
    fn the_loop_is_solved_however_hard_it_is_driven() {
        // A power amp driven into a wall stays there: its feedback can't have it swing past.
        let wired = STAGE.at(&Set { presence: 0.5, depth: 0.5, sag: 0.0 }, 44100.0);
        for level in [1.0, 10.0, 1000.0] {
            let mut power = PowerAmp::default();
            let most = (0..44100).map(|i| power.run((TAU * 3000.0 * i as f64 / 44100.0).sin() * level, &wired, &mut 0.0).abs()).fold(0.0, f64::max);
            assert!(most.is_finite() && most < 6.0, "{level} times: {most:.2}");
        }
    }
}
