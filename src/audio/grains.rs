//! Grains: short pieces of a sound, each faded in and out, started one after another and heard over
//! one another. What a Granular oscillator of the Polysynth plays its sample with and the Freeze
//! hangs a moment of its input in the air with.
//!
//! Where each is taken from and how fast it is read is up to whoever starts it, as is what it is read
//! out of; a sample goes through so:
//!
//! ```ignore
//! let next = Grains::<24>::every(length, density, rate);
//! let (l, r) = grains.next(length, || Start { at, step, left, right, next }, |at, step, octaves| read(at, step));
//! ```

use std::f64::consts::TAU;

use super::sample::{self, SampleMips, read_frames};
use super::voices::{pan_gains, random};
use crate::audio_data::AudioBuffer;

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
    /// How many octaves up it reads (see `sample::octaves`), which is as it starts for as long as it lasts.
    octaves: f64,
    /// Where on its way round its window is, as a cosine and a sine, and how far that turns each sample:
    /// turned on rather than worked out anew, as a cosine takes about as long as reading the sound does.
    turned: [f64; 2],
    turn: [f64; 2],
}

impl Grain {
    /// A raised-cosine window, so grains fade in and out without clicks.
    fn window(&self) -> f64 {
        0.5 - 0.5 * self.turned[0]
    }

    /// On to the next sample.
    fn pass(&mut self) {
        let ([cos, sin], [by_cos, by_sin]) = (self.turned, self.turn);
        self.turned = [cos * by_cos - sin * by_sin, sin * by_cos + cos * by_sin];
        self.at += self.step;
        self.age += 1;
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
        let (gone, long) = (age as u32, length as u32);
        let turn = TAU / long as f64;
        let angle = |x: f64| [x.cos(), x.sin()];
        self.grains[self.next] = Grain { at: at + step * age, step, age: gone, length: long, left, right, octaves: sample::octaves(step), turned: angle(turn * gone as f64), turn: angle(turn) };
        self.next = (self.next + 1) % MOST;
    }

    /// One output sample of the grains. When the next is due it is what `start` says, `length` output
    /// samples long. `read` gives both sides of the sound at a place in it, moving so fast, which is so
    /// many octaves up (see `sample::octaves`); none past its end, where a grain is over.
    pub(super) fn next(&mut self, length: f64, start: impl FnOnce() -> Start, read: impl Fn(f64, f64, f64) -> Option<(f64, f64)>) -> (f64, f64) {
        self.wait -= 1.0;
        if self.wait <= 0.0 {
            let start = start();
            self.wait += start.next;
            self.start(start, length, 0.0);
        }
        let (mut l, mut r) = (0f64, 0f64);
        for g in self.grains.iter_mut().filter(|g| g.age < g.length) {
            let Some((sl, sr)) = read(g.at, g.step, g.octaves) else {
                g.age = g.length;
                continue;
            };
            let window = g.window();
            l += sl * window * g.left;
            r += sr * window * g.right;
            g.pass();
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

/// The most grains sounding at once per voice (and oscillator): no more start in one's length.
pub const GRAINS: usize = 24;

/// The grains one voice plays of a sample, and where in the sample they are taken from.
#[derive(Clone, Copy, Default)]
pub(super) struct Granulator {
    pub(super) grains: Grains<GRAINS>,
    /// Where the next grain starts, as a fraction of the stretch they are of; moved by Scan.
    pub(super) scan: f64,
    pub(super) started: bool,
    /// From which frame to which of the sample they are taken, and how many that has.
    within: [f64; 2],
    frames: usize,
}

/// How they are: `size` in milliseconds, `density` a second, `spray` to either side in parts of the
/// stretch they are of, `scan` seconds of it a second, `jitter` in cents, and `width` how far apart
/// from left to right those spread out are, 1 for all the way.
#[derive(Clone, Copy)]
pub(super) struct GrainSettings {
    pub(super) size: f64,
    pub(super) density: f64,
    pub(super) spray: f64,
    pub(super) scan: f64,
    pub(super) jitter: f64,
    pub(super) width: f64,
}

impl Granulator {
    /// Where in the whole sample the next grain starts, as a fraction of it.
    pub(super) fn at(&self) -> f64 {
        (self.within[0] + self.scan * (self.within[1] - self.within[0])) / self.frames.max(1) as f64
    }

    /// Those sounding, in fractions of the whole sample.
    pub(super) fn shown(&self) -> impl Iterator<Item = ShownGrain> + '_ {
        self.grains.shown(0.0, self.frames.max(1) as f64)
    }

    /// One output sample of the grains of a sample `buffer`, of its frames `within`. `ratio` is the pitch as a playback
    /// rate of the sample, `position` where grains come from (0 to 1), `spread` how many unison
    /// voices to spread them over, with `detune` semitones between them.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn next(&mut self, buffer: &AudioBuffer, mips: Option<&SampleMips>, within: [f64; 2], settings: GrainSettings, ratio: f64, position: f64, spread: usize, detune: f64, sr: f64, seed: &mut u32) -> (f64, f64) {
        let frames = buffer.left.len();
        if frames < 2 {
            return (0.0, 0.0);
        }
        (self.within, self.frames) = (within, frames);
        let whole = (within[1] - within[0]).max(1.0);
        if !self.started {
            self.started = true;
            self.scan = position;
        }
        let seconds = whole / buffer.rate as f64;
        self.scan += settings.scan / seconds / sr;
        if !(0.0..1.0).contains(&self.scan) {
            self.scan = self.scan.rem_euclid(1.0);
        }
        let length = (settings.size / 1000.0 * sr).max(16.0);
        let every = Grains::<GRAINS>::every(length, settings.density, sr);
        let start = || {
            let start = (self.scan + (random(seed) * 2.0 - 1.0) * settings.spray).rem_euclid(1.0);
            let unison = if spread > 1 { (random(seed) * spread as f64) as usize % spread } else { 0 };
            let place = if spread > 1 { unison as f64 / (spread - 1) as f64 * 2.0 - 1.0 } else { 0.0 };
            let cents = (random(seed) * 2.0 - 1.0) * settings.jitter + place * detune * 100.0;
            let (left, right) = pan_gains(place * settings.width);
            let step = ratio * 2f64.powf(cents / 1200.0) * buffer.rate as f64 / sr;
            // Back from the end by as much as it reads, where there is room: cut off there it clicks,
            // and what comes after may be another sound.
            let reads = step * length.floor();
            let at = (within[0] + start * (whole - 1.0)).min(within[1] - 2.0 - reads.max(0.0)).max(within[0] - reads.min(0.0));
            Start { at, step, left, right, next: every }
        };
        let read = |at: f64, _: f64, octaves: f64| {
            (at >= 0.0 && at as usize + 1 < frames).then(|| match mips {
                Some(m) => m.read_up(sample::quick(), at, octaves),
                None => read_frames(sample::quick(), [&buffer.left, &buffer.right], at),
            })
        };
        let (l, r) = self.grains.next(length, start, read);
        // As many grains overlap as start in one grain's length; keep the level steady.
        let norm = 1.0 / (length / every).max(1.0).sqrt();
        (l * norm, r * norm)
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
    /// The Sampler's zone that the last note plays, where they are of one.
    pub of: u32,
}

impl GrainView {
    /// One of as many of `grains` as it has room for.
    pub(super) fn of(grains: impl Iterator<Item = ShownGrain>, scan: f32) -> Self {
        let mut view = Self { grains: [ShownGrain::default(); SHOWN_GRAINS], count: 0, scan, wave: None, of: 0 };
        for grain in grains.take(SHOWN_GRAINS) {
            view.grains[view.count] = grain;
            view.count += 1;
        }
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_turned_on_is_the_cosine_it_stands_for_to_its_end() {
        // The longest there is: half a second at four times 192 kHz.
        let mut grains = Grains::<1>::default();
        grains.start(Start { at: 0.0, step: 1.0, left: 1.0, right: 1.0, next: 1e9 }, 384_000.0, 1000.0);
        let mut grain = grains.grains[0];
        while grain.age < grain.length {
            let window = 0.5 - 0.5 * (TAU * grain.age as f64 / grain.length as f64).cos();
            assert!((grain.window() - window).abs() < 1e-9, "at {}: {} for {window}", grain.age, grain.window());
            grain.pass();
        }
    }
}
