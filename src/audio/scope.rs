//! The Scope: Scope devices pass their sound on untouched, and the Scope panel draws it over a
//! window of the song's time (a beat, a bar...) that repeats with the song, so a part that repeats
//! stands still: each device's sound on its own, and all of them added up.

use rtrb::Producer;

use super::dsp::{Block, Context, Effect};
use crate::model::Uid;

/// The most stretches a window is drawn in: the widest plot's pixels (and a texture's widest).
pub const MOST: usize = 8192;
/// The id the sum of every Scope device's sound comes under.
pub const SUM: Uid = Uid(0);

/// A Scope device's processor: its sound goes on as it came.
pub struct Pass;

impl Effect for Pass {
    fn process(&mut self, _ctx: &Context, _params: &[f32], _buf: &mut Block) {}
}

/// A stretch of a window as it last sounded: its lowest and highest sample.
#[derive(Clone, Copy, Debug)]
pub struct Point {
    pub id: Uid,
    pub bucket: u16,
    pub lo: f32,
    pub hi: f32,
}

/// A device's sound being gathered into the stretch it is in.
#[derive(Clone, Copy, Default)]
pub struct Gather {
    bucket: Option<u16>,
    lo: f32,
    hi: f32,
}

impl Gather {
    /// Takes `x` in stretch `bucket`, sending the stretch before once it is done.
    fn take(&mut self, id: Uid, x: f32, bucket: u16, tx: &mut Producer<Point>) {
        match self.bucket {
            Some(b) if b == bucket => {
                self.lo = self.lo.min(x);
                self.hi = self.hi.max(x);
            }
            last => {
                if let Some(b) = last {
                    let _ = tx.push(Point { id, bucket: b, lo: self.lo, hi: self.hi });
                }
                *self = Gather { bucket: Some(bucket), lo: x, hi: x };
            }
        }
    }
}

/// The renderer's side: where the stretches go, the window in beats (0 while no panel shows it) and
/// how many stretches it is drawn in, and this block's sound of every Scope device added up.
#[derive(Default)]
pub struct Tap {
    tx: Option<Producer<Point>>,
    window: f64,
    buckets: usize,
    sum: Block,
    summed: bool,
    sum_gather: Gather,
}

impl Tap {
    pub fn connect(&mut self, tx: Producer<Point>) {
        self.tx = Some(tx);
    }

    /// Starts a block, with the window the panel shows (0 for none) and how many stretches it draws.
    pub fn begin(&mut self, window: f64, buckets: usize) {
        self.window = window;
        self.buckets = buckets.clamp(1, MOST);
        if self.summed {
            self.sum.clear();
            self.summed = false;
        }
    }

    /// The stretch sample `i` of the block falls in: by the song's beat while it plays, else by the
    /// tempo from the renderer's frames, so a note played with the song stopped still draws.
    fn bucket(&self, ctx: &Context, i: usize) -> u16 {
        let beat = if ctx.playing { ctx.beat + i as f64 * ctx.beats_per_sample } else { crate::model::seconds_to_beats((ctx.frame + i as u64) as f64 / ctx.sample_rate as f64, ctx.tempo) };
        (((beat / self.window).rem_euclid(1.0) * self.buckets as f64) as usize).min(self.buckets - 1) as u16
    }

    /// Takes a Scope device's `block`.
    pub fn feed(&mut self, id: Uid, gather: &mut Gather, block: &Block, ctx: &Context) {
        if self.window <= 0.0 {
            return;
        }
        for i in 0..ctx.len {
            let x = (block.l[i] + block.r[i]) * 0.5;
            self.sum.l[i] += x;
            let bucket = self.bucket(ctx, i);
            if let Some(tx) = &mut self.tx {
                gather.take(id, x, bucket, tx);
            }
        }
        self.summed = true;
    }

    /// Ends the block: the devices' sound added up goes out as `SUM`.
    pub fn finish(&mut self, ctx: &Context) {
        if self.window <= 0.0 || !self.summed {
            return;
        }
        for i in 0..ctx.len {
            let bucket = self.bucket(ctx, i);
            if let Some(tx) = &mut self.tx {
                self.sum_gather.take(SUM, self.sum.l[i], bucket, tx);
            }
        }
    }
}

/// What the panel draws: each device's stretches (and the sum's), lowest and highest, as they last
/// sounded, and the stretch that came last.
#[derive(Default)]
pub struct Traces {
    pub window: f64,
    /// How many stretches the window is drawn in.
    pub buckets: usize,
    pub lines: std::collections::HashMap<Uid, Vec<[f32; 2]>>,
    pub head: Option<u16>,
}

impl Traces {
    /// Starts over for a window of `window` beats in `buckets` stretches.
    pub fn set_window(&mut self, window: f64, buckets: usize) {
        if (window - self.window).abs() > 1e-9 || buckets != self.buckets {
            self.window = window;
            self.buckets = buckets;
            self.lines.clear();
            self.head = None;
        }
    }

    /// Takes a stretch; one past the stretches the window has now (sent before it changed) is left.
    pub fn take(&mut self, p: Point) {
        if p.bucket as usize >= self.buckets {
            return;
        }
        let line = self.lines.entry(p.id).or_insert_with(|| vec![[0.0; 2]; self.buckets]);
        line[p.bucket as usize] = [p.lo, p.hi];
        self.head = Some(p.bucket);
    }
}
