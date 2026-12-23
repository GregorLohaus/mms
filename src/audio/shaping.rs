//! Bending a sound along a curve without what that makes above what the output holds folding back:
//! the shaping the Distortion and the Saturator share, for any device that drives a sound. It runs at
//! up to four times the output's rate (as the Oversampling setting lets it), each curve averaged from
//! one sample to the next rather than read at each. Where on its curve a sound sits moves with how far
//! it swings, so a shape bends it the same way however hard it is driven, and what a lopsided one puts
//! it off its middle by is taken off again as it swings.
//!
//! ```ignore
//! let shape = Shape::along(&SOFT, db_to_gain(12.0), 0.2); // 12 dB louder, a little lopsided
//! shaper.run(&[shape; SLICE][..n], &mut sound, n, rate, ctx.oversample); // LATENCY samples late
//! ```
//!
//! A shape can have memory too: a magnetic loop after its curve (`Shape::looped`), or a transformer's
//! core before it (`Shape::cored`), which bends the lows. `Shape::cycle` is what an editor draws.

use std::f64::consts::{FRAC_PI_2, LN_2, TAU};

use super::dsp::SLICE;
use super::hysteresis::{Magnet, Magnetised};
use super::oversample::{self, Decimator, Interpolator};

/// A curve the sound is bent along, and the area under it from 0.
pub struct Curve {
    pub value: fn(f64) -> f64,
    pub area: fn(f64) -> f64,
}

pub const SOFT: Curve = Curve { value: f64::tanh, area: ln_cosh };
pub const HARD: Curve = Curve {
    value: |x| x.clamp(-1.0, 1.0),
    area: |x| if x.abs() <= 1.0 { x * x * 0.5 } else { x.abs() - 0.5 },
};
/// The halves of the wave bend differently, the lower one sooner and lower.
pub const TUBE: Curve = Curve {
    value: |x| if x >= 0.0 { x.tanh() } else { (x * 1.6).tanh() * 0.6 },
    area: |x| if x >= 0.0 { ln_cosh(x) } else { ln_cosh(x * 1.6) * (0.6 / 1.6) },
};
pub const FOLD: Curve = Curve {
    value: |x| (FRAC_PI_2 * x).sin(),
    area: |x| (1.0 - (FRAC_PI_2 * x).cos()) / FRAC_PI_2,
};
/// Crush's steps, one high and one wide.
const STEPS: Curve = Curve {
    value: f64::round,
    area: |x| x.round() * (x - x.round() * 0.5),
};
/// How a magnet takes to a field, its walls shaken loose: Langevin's coth x - 1/x, as steep as the
/// others at its middle. It nears its top slower than any of them, as 1/x.
pub const TAPE: Curve = Curve { value: |x| langevin(3.0 * x), area: |x| ln_sinhc(3.0 * x) / 3.0 };
/// A triode's: rounded where it runs out of current, and again, sooner and lower, where its grid
/// starts to draw some. As steep either side of its middle and as straight there, so quiet sounds pass
/// it whole.
pub const TRIODE: Curve = Curve {
    value: |x| if x >= 0.0 { x / (1.0 + x * x / 1.96).sqrt() } else { (x * 1.4).tanh() / 1.4 },
    area: |x| if x >= 0.0 { 1.96 * ((1.0 + x * x / 1.96).sqrt() - 1.0) } else { ln_cosh(x * 1.4) / 1.96 },
};

/// The area under tanh.
fn ln_cosh(x: f64) -> f64 {
    x.abs() + (-2.0 * x.abs()).exp().ln_1p() - LN_2
}

/// coth x - 1/x, by its series near 0, where the two are huge and next to the same.
fn langevin(x: f64) -> f64 {
    let xx = x * x;
    if xx < 0.01 { x * (1.0 / 3.0 - xx * (1.0 / 45.0 - xx * (2.0 / 945.0))) } else { 1.0 / x.tanh() - 1.0 / x }
}

/// The area under that: ln(sinh x / x).
fn ln_sinhc(x: f64) -> f64 {
    let (a, xx) = (x.abs(), x * x);
    if xx < 0.01 { xx * (1.0 / 6.0 - xx * (1.0 / 180.0 - xx / 2835.0)) } else { a + (-(-2.0 * a).exp()).ln_1p() - LN_2 - a.ln() }
}

/// A curve followed from one sample to the next: what comes out is its average over the way there (the
/// area under it, divided by how far that is) rather than its value at the end, so a corner or a jump
/// counts from where it is crossed, not from the next sample. What the curve makes near the shaping's
/// rate and its multiples, which would fold back lowest, is all but gone that way (Parker, Zavalishin
/// and Le Bivic, "Reducing the aliasing of nonlinear waveshaping using continuous-time convolution",
/// DAFx-16). It comes out half a sample late and duller at the top, which `Lift` makes up for.
#[derive(Clone, Copy, Default)]
struct Sweep {
    /// Where the last sample was, and the area under the curve there; none before the first.
    last: Option<(f64, f64)>,
}

impl Sweep {
    fn run(&mut self, curve: &Curve, x: f64) -> f64 {
        let area = (curve.area)(x);
        let (from, under) = self.last.replace((x, area)).unwrap_or((x, area));
        let way = x - from;
        // Over next to no way the difference of the areas is all rounding: the curve halfway.
        if way.abs() < 1e-5 { (curve.value)(from + way * 0.5) } else { (area - under) / way }
    }

    /// The same for a wave turned up below zero, `back` of it.
    fn rectify(&mut self, back: f64, x: f64) -> f64 {
        let (from, _) = self.last.replace((x, 0.0)).unwrap_or((x, 0.0));
        let up = |x: f64| if x >= 0.0 { x } else { -x * back };
        if from * x >= 0.0 { (up(from) + up(x)) * 0.5 } else { (up(x) * x - up(from) * from) / (2.0 * (x - from)) }
    }

    /// Where it was last.
    fn at(&self) -> Option<f64> {
        self.last.map(|(x, _)| x)
    }
}

/// How a shape goes about it.
#[derive(Clone, Copy)]
enum Way {
    /// Along its curve, the middle of the sound moving along it as far as the sound swings.
    Along,
    /// Along its curve with the middle where it is put: folds are as far apart wherever they are.
    Still,
    /// The lower half turned up, this much of it, then along its curve.
    Rectify { back: f64 },
    /// Along its curve, then to the nearest of this many levels each side of zero.
    Crush { steps: f64 },
    /// Along its curve as a magnet follows it.
    Looped(Magnet),
    /// What a transformer's core makes of the lows added first, then along its curve.
    Cored(Core),
}

/// A transformer's core. What the winding takes to magnetise it is lost to what comes out, and bent as
/// the core is: the core holds what the sound adds up to over time, so half the frequency fills it
/// twice as far, and only the lows bend.
#[derive(Clone, Copy)]
pub struct Core {
    /// How much of the way to the sound its field goes in a sample.
    pull: f64,
    /// How far the field is driven up the core's curve.
    drive: f64,
    magnet: Magnet,
}

impl Core {
    /// One whose field follows the sound up to `hz` and half as far an octave up, `drive` up its curve,
    /// for sound at `rate`.
    pub fn new(hz: f64, drive: f64, magnet: Magnet, rate: f64) -> Self {
        Self { pull: 1.0 - (-TAU * hz / rate).exp(), drive, magnet }
    }
}

/// How a sound is bent, at one setting of a device's knobs.
#[derive(Clone, Copy)]
pub struct Shape {
    way: Way,
    curve: &'static Curve,
    /// How much louder the sound goes in.
    pub drive: f64,
    /// Where on the curve silence sits: off its middle the halves of the wave bend differently, which
    /// makes even harmonics.
    rest: f64,
    /// What the curve makes of silence, taken off again.
    quiet: f64,
}

impl Shape {
    /// Along `curve`, `drive` times louder, silence `rest` off its middle.
    pub fn along(curve: &'static Curve, drive: f64, rest: f64) -> Self {
        Self { way: Way::Along, curve, drive, rest, quiet: (curve.value)(rest) }
    }

    /// The same with its rest where it is however far the sound swings.
    pub fn still(curve: &'static Curve, drive: f64, rest: f64) -> Self {
        Self { way: Way::Still, ..Self::along(curve, drive, rest) }
    }

    /// The lower half of the wave turned up, `back` of it, then along `SOFT`.
    pub fn rectified(drive: f64, back: f64) -> Self {
        Self { way: Way::Rectify { back }, ..Self::along(&SOFT, drive, 0.0) }
    }

    /// Along `SOFT` and then to one of `steps` levels each side of zero.
    pub fn crushed(drive: f64, rest: f64, steps: f64) -> Self {
        Self { way: Way::Crush { steps }, quiet: (rest.tanh() * steps).round() / steps, ..Self::along(&SOFT, drive, rest) }
    }

    /// Along `curve` as `magnet` follows it: another way up than down.
    pub fn looped(curve: &'static Curve, drive: f64, magnet: Magnet) -> Self {
        Self { way: Way::Looped(magnet), ..Self::along(curve, drive, 0.0) }
    }

    /// Along `curve` with a transformer's core before it, silence `rest` off the curve's middle.
    pub fn cored(curve: &'static Curve, drive: f64, rest: f64, core: Core) -> Self {
        Self { way: Way::Cored(core), ..Self::along(curve, drive, rest) }
    }

    /// Where on the curve the middle of a sound swinging as far as `swing` sits. It moves with the
    /// sound once that is driven past the bend, as a tube's or a transistor's does: one that stayed
    /// put would be next to nothing against a sound driven hard, and the wave as good as even again.
    fn point(&self, swing: f64) -> f64 {
        match self.way {
            Way::Still => self.rest,
            // The middle of the turned up wave rather than its foot, or driven hard it would all be at
            // the top.
            Way::Rectify { .. } => -0.4 * (swing - 1.0).max(0.0),
            _ => self.rest * (swing * 0.5).max(1.0),
        }
    }

    /// How far off the middle a sound swinging as far as `swing` comes out: the average over a sine that
    /// far (at its four Chebyshev points). Taken off as the sound swings, a lopsided shape doesn't thump
    /// where a note starts and ends.
    fn offset(&self, swing: f64) -> f64 {
        if self.rest == 0.0 && !matches!(self.way, Way::Rectify { .. }) {
            return 0.0;
        }
        [-0.923880, -0.382683, 0.382683, 0.923880].into_iter().map(|x| self.at(x * swing, swing)).sum::<f64>() * 0.25
    }

    /// What it makes of `x`, `drive` times as loud as it came in, in a sound swinging as far as `swing`,
    /// with nothing before it.
    fn at(&self, x: f64, swing: f64) -> f64 {
        Bend::default().run(self, x, swing)
    }

    /// How many curves the sound goes along, each of which a `Lift` makes up for.
    fn curves(&self) -> usize {
        if matches!(self.way, Way::Rectify { .. } | Way::Crush { .. }) { 2 } else { 1 }
    }

    /// What it makes of a cycle of a sine `level` loud, once it has settled: `N` times round it, from
    /// where it starts rising from its middle, what goes in and what comes out, each on average since the
    /// last: a curve is one line, however steep.
    pub fn cycle<const N: usize>(&self, level: f64) -> [[f64; 2]; N] {
        let (mut bend, swing) = (Bend::default(), level * self.drive);
        let mut round = [[0.0; 2]; N];
        for _ in 0..3 {
            for (k, at) in round.iter_mut().enumerate() {
                let [from, x] = [k as f64 - 1.0, k as f64].map(|k| (TAU * k / N as f64).sin());
                *at = [(from + x) * 0.5 * level, bend.run(self, x * swing, swing)];
            }
        }
        // What stays in a magnet, and a lopsided shape's offset, don't reach the output.
        let middle = round.iter().map(|[_, y]| y).sum::<f64>() / N as f64;
        round.map(|[x, y]| [x, y - middle])
    }
}

/// A shape at work on a sound, a sample after the other.
#[derive(Clone, Copy, Default)]
struct Bend {
    first: Sweep,
    second: Sweep,
    /// What its magnet holds, and a core's field.
    held: Magnetised,
    field: f64,
}

impl Bend {
    fn run(&mut self, shape: &Shape, x: f64, swing: f64) -> f64 {
        let point = shape.point(swing);
        match &shape.way {
            Way::Rectify { back } => {
                let foot = point.tanh();
                (self.second.run(&SOFT, self.first.rectify(*back, x) + point) - foot) / (1.0 - foot)
            }
            Way::Crush { steps } => self.second.run(&STEPS, self.first.run(&SOFT, x + point) * steps) / steps - shape.quiet,
            Way::Along | Way::Still => self.first.run(shape.curve, x + point) - shape.quiet,
            Way::Looped(magnet) => {
                let way = x - self.first.at().unwrap_or(x);
                let free = self.first.run(shape.curve, x);
                self.held.follow(magnet, free, way)
            }
            Way::Cored(core) => {
                self.field += (x - self.field) * core.pull;
                let field = self.field * core.drive;
                let from = self.second.at().unwrap_or(field);
                let free = self.second.run(&TAPE, field);
                // What the core lacks of a straight one, over the same way.
                let lost = self.held.follow(&core.magnet, free, field - from) - (from + field) * 0.5;
                self.first.run(shape.curve, x + lost / core.drive + point) - shape.quiet
            }
        }
    }
}

/// Gives back the top a `Sweep` takes away (at the output's rate, by how much faster the shaping
/// runs), flat within 0.3 dB up to 15 kHz at 48 kHz and any factor, and most of the half sample with it.
#[derive(Clone, Copy, Default)]
struct Lift(f64);

impl Lift {
    fn run(&mut self, x: f64, factor: usize) -> f64 {
        let c = match factor {
            1 => 0.7,
            2 => 0.106,
            _ => 0.024,
        };
        self.0 = (1.0 + c) * x - c * self.0;
        self.0
    }
}

/// How far a sound swings at each moment, without riding its waves: two chains of allpasses that turn
/// it to a quarter of a cycle apart (within 1° from 40 Hz up; O. Niemitalo's design), so a tone becomes
/// its sine and its cosine, and the length of the two is as far as it goes at any point of the wave.
#[derive(Clone, Copy, Default)]
pub struct Swing {
    chains: [[Allpass; 4]; 2],
    /// The first chain's last: it goes a sample later.
    held: f64,
    level: f64,
}

/// (a - z^-2) / (1 - a z^-2).
#[derive(Clone, Copy, Default)]
struct Allpass {
    x: [f64; 2],
    y: [f64; 2],
}

impl Swing {
    const TURNS: [[f64; 4]; 2] = [[0.479401, 0.876218, 0.976598, 0.997499], [0.161758, 0.733029, 0.945350, 0.990599]];

    pub fn run(&mut self, x: f64, rate: f64) -> f64 {
        let [a, b] = std::array::from_fn(|c| {
            self.chains[c].iter_mut().zip(Self::TURNS[c]).fold(x, |x, (s, a)| {
                let y = a * (x + s.y[1]) - s.x[1];
                (s.x, s.y) = ([x, s.x[0]], [y, s.y[0]]);
                y
            })
        });
        let level = std::mem::replace(&mut self.held, a).hypot(b);
        // Smoothed below 200 Hz, so it moves the curve's middle and isn't heard itself.
        self.level += (TAU * 200.0 / rate).min(1.0) * (level - self.level);
        self.level
    }
}

/// What is under this, in Hz, is cut from what is shaped: what is left of an offset.
pub const LOWEST: f64 = 10.0;

/// How late what is shaped is, in samples: going up to the shaping's rate and back down again.
pub const LATENCY: usize = 2 * oversample::DELAY;

/// One side of the sound on its way through.
#[derive(Clone, Copy, Default)]
struct Side {
    bend: Bend,
    swing: Swing,
    /// How far it swung at the last block's end, and how far off the middle that came out.
    swung: f64,
    offset: f64,
    lifts: [Lift; 2],
    dc_in: f64,
    dc_out: f64,
}

/// Bends both sides of a sound, `LATENCY` samples late.
#[derive(Clone)]
pub struct Shaper {
    /// How many samples of a block the offset of a lopsided shape is found for at a time.
    stretch: usize,
    sides: [Side; 2],
    up: Interpolator,
    down: Decimator,
}

impl Shaper {
    /// One that finds how far off the middle a lopsided shape comes out every `stretch` samples of a
    /// block and goes there in between. At 1 it is the same however the blocks fall; a shape with steps
    /// wants more, as its offset has them too.
    pub fn new(stretch: usize) -> Self {
        Self { stretch, sides: Default::default(), up: Interpolator::default(), down: Decimator::default() }
    }

    /// How many times faster than the output it shapes when asked for `oversample`.
    pub fn factor(oversample: usize) -> usize {
        oversample.clamp(1, oversample::FASTEST)
    }

    /// Before another kind of shape than the last: what the last one's curves were at counts no more.
    pub fn restart(&mut self) {
        self.sides.iter_mut().for_each(|side| side.bend = Bend::default());
    }

    /// Bends the first `n` samples of `sound`, each by its own of `shapes`, as many times faster than
    /// `rate` as `oversample` asks. What a shape makes above what the output holds is filtered away
    /// coming back down, not folded back; what is left of an offset is cut (under `LOWEST`).
    pub fn run(&mut self, shapes: &[Shape], sound: &mut [[f64; SLICE]; 2], n: usize, rate: f64, oversample: usize) {
        let f = Self::factor(oversample);
        self.up.set(f);
        self.down.set(f);
        let dc = 1.0 - TAU * LOWEST / rate;
        let (mut swings, mut offsets) = ([[0f64; SLICE]; 2], [[0f64; SLICE]; 2]);
        for (c, sound) in sound.iter_mut().enumerate() {
            let side = &mut self.sides[c];
            for i in 0..n {
                sound[i] *= shapes[i].drive;
                swings[c][i] = side.swing.run(sound[i], rate);
            }
            for start in (0..n).step_by(self.stretch) {
                let end = (start + self.stretch).min(n);
                let from = std::mem::replace(&mut side.offset, shapes[end - 1].offset(swings[c][end - 1]));
                for (i, offset) in offsets[c][start..end].iter_mut().enumerate() {
                    *offset = from + (side.offset - from) * (i + 1) as f64 / (end - start) as f64;
                }
            }
        }
        let mut fast = [[0f64; SLICE * oversample::FASTEST]; 2];
        let [fast_l, fast_r] = &mut fast;
        self.up.run([&sound[0][..n], &sound[1][..n]], [&mut fast_l[..n * f], &mut fast_r[..n * f]]);
        for (c, fast) in [&mut fast_l[..n * f], &mut fast_r[..n * f]].into_iter().enumerate() {
            let side = &mut self.sides[c];
            for (i, period) in fast.chunks_mut(f).enumerate() {
                let from = std::mem::replace(&mut side.swung, swings[c][i]);
                for (p, x) in period.iter_mut().enumerate() {
                    *x = side.bend.run(&shapes[i], *x, from + (side.swung - from) * (p + 1) as f64 / f as f64);
                }
            }
        }
        let [l, r] = sound;
        l[..n].fill(0.0);
        r[..n].fill(0.0);
        self.down.run([&fast_l[..n * f], &fast_r[..n * f]], [&mut l[..n], &mut r[..n]]);
        for (c, sound) in sound.iter_mut().enumerate() {
            let side = &mut self.sides[c];
            for (i, x) in sound[..n].iter_mut().enumerate() {
                let shaped = side.lifts[..shapes[i].curves()].iter_mut().fold(*x, |x, lift| lift.run(x, f)) - offsets[c][i];
                *x = shaped - side.dc_in + dc * side.dc_out;
                side.dc_in = shaped;
                side.dc_out = *x;
            }
        }
    }
}

/// Holds a sound back as long as its shaping takes, or longer, so the two can be mixed without
/// combing.
#[derive(Clone, Copy)]
pub struct Held<const N: usize> {
    frames: [[f64; 2]; N],
    at: usize,
}

impl<const N: usize> Default for Held<N> {
    fn default() -> Self {
        Self { frames: [[0.0; 2]; N], at: 0 }
    }
}

impl<const N: usize> Held<N> {
    /// Takes a frame in and gives back the one `N` before.
    pub fn pass(&mut self, frame: [f64; 2]) -> [f64; 2] {
        let out = std::mem::replace(&mut self.frames[self.at], frame);
        self.at = (self.at + 1) % N;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_curve_has_its_area_and_quiet_sounds_pass_the_gentle_ones_whole() {
        for (name, curve) in [("soft", &SOFT), ("hard", &HARD), ("tube", &TUBE), ("fold", &FOLD), ("steps", &STEPS), ("tape", &TAPE), ("triode", &TRIODE)] {
            assert!((curve.area)(0.0).abs() < 1e-12, "{name}'s starts at its middle");
            for k in -60..60 {
                // A little off the steps' edges.
                let (a, b) = (k as f64 * 0.1 + 0.013, k as f64 * 0.1 + 0.113);
                let within = (0..1000).map(|i| (curve.value)(a + (b - a) * (i as f64 + 0.5) / 1000.0)).sum::<f64>() / 1000.0 * (b - a);
                let area = (curve.area)(b) - (curve.area)(a);
                assert!((within - area).abs() < 1.1e-4, "{name} from {a:.3} to {b:.3}: {within} under it, {area} as it says");
            }
        }
        for (name, curve) in [("tape", &TAPE), ("triode", &TRIODE)] {
            for x in [-0.01, 0.01] {
                assert!(((curve.value)(x) / x - 1.0).abs() < 1e-3, "{name} at {x}: {}", (curve.value)(x));
            }
        }
    }

    #[test]
    fn a_loop_is_open_as_far_as_its_magnet_is_slow() {
        // How far apart it is on the way up and on the way down through the middle.
        let open = |free: f64| {
            let round = Shape::looped(&TAPE, 2.0, Magnet { width: 0.4, free }).cycle::<4096>(1.0);
            round[2048][1] - round[0][1]
        };
        assert!(open(1.0).abs() < 0.01, "all free, there is no loop: {}", open(1.0));
        assert!(open(0.5) > 0.3 && open(0.8) > 0.12 && open(0.5) > open(0.8), "{} and {}", open(0.5), open(0.8));
        // A core's is open for the lows alone.
        let cored = |hz: f64| {
            let round = Shape::cored(&SOFT, 1.0, 0.0, Core::new(40.0, 6.0, Magnet { width: 0.2, free: 0.5 }, hz * 256.0)).cycle::<256>(0.5);
            (round[128][1] - round[0][1]).abs()
        };
        assert!(cored(40.0) > 10.0 * cored(4000.0), "{} at 40 Hz, {} at 4 kHz", cored(40.0), cored(4000.0));
    }
}
