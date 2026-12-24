//! Grains: short pieces of a sound, each faded in and out, started one after another and heard over
//! one another. What a Granular oscillator of the Polysynth plays its sample with and the Freeze
//! hangs a moment of its input in the air with.
//!
//! Where each is taken from and how fast it is read is up to whoever starts it, as is what it is read
//! out of; a sample goes through so:
//!
//! ```ignore
//! let next = Grains::<24>::every(length, density, rate);
//! let (l, r) = grains.next(length, || Start { at, step, left, right, next }, |at, step| read(at, step));
//! ```

use std::f64::consts::TAU;

/// A grain as it starts.
pub(super) struct Start {
    /// Where in the sound it begins, in its samples, and how far it moves each output sample; below
    /// 0 it is read backwards.
    pub(super) at: f64,
    pub(super) step: f64,
    pub(super) left: f64,
    pub(super) right: f64,
    /// How many output samples after it the next one starts.
    pub(super) next: f64,
}

#[derive(Clone, Copy, Default)]
struct Grain {
    /// Where in the sound it is, in its samples, and how far it moves each output sample.
    at: f64,
    step: f64,
    /// Output samples played and to play.
    age: u32,
    length: u32,
    left: f64,
    right: f64,
}

impl Grain {
    /// A raised-cosine window, so grains fade in and out without clicks.
    fn window(&self) -> f64 {
        0.5 - 0.5 * (TAU * self.age as f64 / self.length as f64).cos()
    }
}

/// Up to `MOST` grains sounding at once.
#[derive(Clone, Copy)]
pub(super) struct Grains<const MOST: usize> {
    grains: [Grain; MOST],
    /// Output samples until the next grain.
    wait: f64,
    next: usize,
}

impl<const MOST: usize> Default for Grains<MOST> {
    fn default() -> Self {
        Self { grains: [Grain::default(); MOST], wait: 0.0, next: 0 }
    }
}

impl<const MOST: usize> Grains<MOST> {
    /// How many output samples apart grains `length` of them long start, `density` a second at `rate`:
    /// no more overlap than there is room for, as one cut off halfway for the next clicked each time.
    pub(super) fn every(length: f64, density: f64, rate: f64) -> f64 {
        (rate / density.max(0.1)).max(length / MOST as f64)
    }

    /// Starts one `length` output samples long, `age` of them already gone by; 0 for one that starts now.
    pub(super) fn start(&mut self, start: Start, length: f64, age: f64) {
        let Start { at, step, left, right, .. } = start;
        self.grains[self.next] = Grain { at: at + step * age, step, age: age as u32, length: length as u32, left, right };
        self.next = (self.next + 1) % MOST;
    }

    /// One output sample of the grains. When the next is due it is what `start` says, `length` output
    /// samples long. `read` gives both sides of the sound at a place in it, moving so fast; none past
    /// its end, where a grain is over.
    pub(super) fn next(&mut self, length: f64, start: impl FnOnce() -> Start, read: impl Fn(f64, f64) -> Option<(f64, f64)>) -> (f64, f64) {
        self.wait -= 1.0;
        if self.wait <= 0.0 {
            let start = start();
            self.wait += start.next;
            self.start(start, length, 0.0);
        }
        let (mut l, mut r) = (0f64, 0f64);
        for g in self.grains.iter_mut().filter(|g| g.age < g.length) {
            let Some((sl, sr)) = read(g.at, g.step) else {
                g.age = g.length;
                continue;
            };
            let window = g.window();
            l += sl * window * g.left;
            r += sr * window * g.right;
            g.at += g.step;
            g.age += 1;
        }
        (l, r)
    }

    /// Those sounding, as a picture shows them, in `frames` samples of a sound from sample `from` on.
    pub(super) fn shown(&self, from: f64, frames: f64) -> impl Iterator<Item = ShownGrain> + '_ {
        let place = move |at: f64| ((at - from) / frames) as f32;
        self.grains.iter().filter(|g| g.age < g.length).map(move |g| ShownGrain {
            from: place(g.at - g.age as f64 * g.step),
            to: place(g.at + (g.length - g.age) as f64 * g.step),
            at: place(g.at),
            level: g.window() as f32,
        })
    }
}

/// The most grains a picture shows at once.
pub const SHOWN_GRAINS: usize = 64;

/// A grain as its picture shows it, in fractions of the sound it is taken from: the stretch it reads
/// over its life, where it is now, and how loud its window is there.
#[derive(Clone, Copy, Default, Debug)]
pub struct ShownGrain {
    pub from: f32,
    pub to: f32,
    pub at: f32,
    pub level: f32,
}

/// How many stretches the picture of a sound that is no file's has.
pub const WAVE: usize = 192;

/// What grains are doing, for their picture: those sounding, and where in the sound the next are
/// taken from.
#[derive(Clone, Copy, Debug)]
pub struct GrainView {
    pub grains: [ShownGrain; SHOWN_GRAINS],
    pub count: usize,
    pub scan: f32,
    /// How loud each stretch of what they are taken from is, when that is what was heard and no file.
    pub wave: Option<[f32; WAVE]>,
}

impl GrainView {
    /// One of as many of `grains` as it has room for.
    pub(super) fn of(grains: impl Iterator<Item = ShownGrain>, scan: f32) -> Self {
        let mut view = Self { grains: [ShownGrain::default(); SHOWN_GRAINS], count: 0, scan, wave: None };
        for grain in grains.take(SHOWN_GRAINS) {
            view.grains[view.count] = grain;
            view.count += 1;
        }
        view
    }
}
