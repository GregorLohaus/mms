//! The Scope: Scope devices pass their sound on untouched, and the Scope panel draws it over a
//! window of the song's time (a beat, a bar...) that repeats with the song, so a part that repeats
//! stands still: each device's sound on its own, and those that are shown added up. The window is kept sample
//! by sample, so that the panel can look closer at a part of it, or at a band of it, with the song
//! stopped too.

use std::collections::HashMap;
use std::ops::Range;

use rtrb::Producer;

use super::dsp::{Biquad, Block, Context, Effect};
use super::oversample::hermite;
use super::snapshot::DelayLine;
use crate::audio_data::Band;
use crate::model::Uid;

/// The most stretches a window is kept in: a sample's worth each, up to some 87 s at 48 kHz.
pub const MOST: usize = 1 << 22;
/// The id the shown Scope devices' sounds added up are kept under (`Traces::add_up`).
pub const SUM: Uid = Uid(0);

/// A Scope device's processor: its sound goes on as it came.
pub struct Pass;

impl Effect for Pass {
    fn process(&mut self, _ctx: &Context, _params: &[f32], _buf: &mut Block) {}
}

/// A stretch of a window as it last sounded.
#[derive(Clone, Copy, Debug)]
pub struct Point {
    pub id: Uid,
    pub bucket: u32,
    pub x: f32,
}

/// Up to how many stretches a sample can be past the one before it and still follow on it: where the
/// song goes faster than the tempo the window was laid out for.
const SKIPS: usize = 8;

/// A device's sound on its way to the panel.
#[derive(Default)]
pub struct Gather {
    /// Holds it back to be as late as the mix, wherever the device is: so what sounds together is
    /// drawn, and added up, together.
    pub line: DelayLine,
    trail: Trail,
}

/// The sample of a sound that came last, and the stretch it is in.
#[derive(Clone, Copy, Default)]
struct Trail {
    last: Option<(usize, f32)>,
}

impl Trail {
    /// Sends `x` for stretch `bucket` of `buckets`, and a straight line to it for those skipped since
    /// the last.
    fn take(&mut self, id: Uid, x: f32, bucket: usize, buckets: usize, mut put: impl FnMut(Point)) {
        if let Some((last, from)) = self.last {
            let on = (bucket + buckets - last % buckets) % buckets;
            if on <= SKIPS {
                for k in 1..on {
                    put(Point { id, bucket: ((last + k) % buckets) as u32, x: from + (x - from) * k as f32 / on as f32 });
                }
            }
        }
        put(Point { id, bucket: bucket as u32, x });
        self.last = Some((bucket, x));
    }
}

/// The renderer's side: where the stretches go, the window in beats (0 while no panel shows it) and
/// how many stretches it is kept in.
#[derive(Default)]
pub struct Tap {
    tx: Option<Producer<Point>>,
    window: f64,
    buckets: usize,
    /// Whether a Scope device had a sound in this block, however quiet.
    fed: bool,
    /// How late the mix is, in samples: what comes now is of so much earlier in the song.
    late: u32,
    /// The loudest sample of the block's sounds so far, and for how many samples there was none before.
    loudest: f32,
    quiet: usize,
    /// How loud what the song played may still ring on, falling from the loudest there was; 0 once that
    /// has died away.
    ringing: f32,
}

/// Which of the `buckets` stretches of a window of `window` beats that repeats with the song `beat` is in.
fn stretch(beat: f64, window: f64, buckets: usize) -> usize {
    (((beat / window).rem_euclid(1.0) * buckets as f64) as usize).min(buckets - 1)
}

/// What is quieter than this is silence.
const SILENT: f32 = 1e-4;
/// How long nothing is heard, in seconds, until a sound is over: more than half a cycle of the lowest.
const OVER: f32 = 0.05;
/// In how long what may still ring on falls to half, in seconds: slower than most echoes do.
const HALVED: f32 = 0.3;

fn over(ctx: &Context) -> usize {
    (OVER * ctx.sample_rate) as usize
}

impl Tap {
    pub fn connect(&mut self, tx: Producer<Point>) {
        self.tx = Some(tx);
    }

    /// Starts a block, with the window the panel shows (0 for none), how many stretches it keeps and
    /// how late the mix is.
    pub fn begin(&mut self, window: f64, buckets: usize, late: u32) {
        self.window = window;
        self.late = late;
        self.buckets = buckets.clamp(1, MOST);
        self.fed = false;
    }

    /// The stretch sample `i` of the block falls in: by the song's beat while it plays, else by the
    /// tempo from the renderer's frames, so a note played with the song stopped still draws.
    fn bucket(&self, ctx: &Context, i: usize) -> usize {
        let i = i as f64 - self.late as f64;
        let beat = if ctx.playing { ctx.beat + i * ctx.beats_per_sample } else { crate::model::seconds_to_beats((ctx.frame as f64 + i) / ctx.sample_rate as f64, ctx.tempo) };
        stretch(beat, self.window, self.buckets)
    }

    /// Whether the block goes out: with the song stopped, what was played stays to be looked at until
    /// something new sounds: louder than what may ring on.
    fn shows(&self, ctx: &Context) -> bool {
        ctx.playing || self.loudest > SILENT.max(self.ringing * 2.0) || (self.ringing == 0.0 && self.quiet < over(ctx))
    }

    /// Takes a Scope device's `block`.
    pub fn feed(&mut self, id: Uid, gather: &mut Gather, block: &Block, ctx: &Context) {
        if self.window <= 0.0 {
            return;
        }
        let mut block = block.clone();
        gather.line.process(&mut block, ctx.len);
        self.loudest = (0..ctx.len).fold(self.loudest, |most, i| most.max(block.l[i].abs()).max(block.r[i].abs()));
        let shows = self.shows(ctx);
        for i in 0..ctx.len {
            let x = (block.l[i] + block.r[i]) * 0.5;
            let bucket = self.bucket(ctx, i);
            if shows && let Some(tx) = &mut self.tx {
                gather.trail.take(id, x, bucket, self.buckets, |p| {
                    let _ = tx.push(p);
                });
            }
        }
        self.fed = true;
    }

    /// Ends the block: how loud it was tells whether the next goes out.
    pub fn finish(&mut self, ctx: &Context) {
        if self.window <= 0.0 || !self.fed {
            return;
        }
        let shows = self.shows(ctx);
        let loudest = std::mem::take(&mut self.loudest);
        self.quiet = if loudest > SILENT { 0 } else { self.quiet.saturating_add(ctx.len) };
        let rings = loudest.max(self.ringing * 0.5f32.powf(ctx.len as f32 / (HALVED * ctx.sample_rate)));
        let over = !ctx.playing && (shows || (rings <= SILENT && self.quiet >= over(ctx)));
        self.ringing = if over { 0.0 } else { rings };
    }
}

/// How many stretches go to one of those a trace is looked through by.
const SPAN: usize = 64;

/// A device's sound over the window as it last sounded, or a band of it. The window repeats, so what
/// is past its end is its start.
pub struct Trace {
    wave: Vec<f32>,
    /// The band of it that is drawn; nothing while that is all of it.
    band: Vec<f32>,
    /// The lowest and highest of what is drawn in each `SPAN` stretches.
    spans: Vec<[f32; 2]>,
    /// What came since it was last settled.
    fresh: Vec<Range<usize>>,
}

impl Trace {
    fn new(buckets: usize) -> Self {
        Self { wave: vec![0.0; buckets], band: Vec::new(), spans: vec![[0.0; 2]; buckets.div_ceil(SPAN)], fresh: Vec::new() }
    }

    fn take(&mut self, bucket: usize, x: f32) {
        self.wave[bucket] = x;
        match self.fresh.last_mut() {
            Some(run) if (run.start..=run.end).contains(&bucket) => run.end = run.end.max(bucket + 1),
            _ => self.fresh.push(bucket..bucket + 1),
        }
    }

    /// Everything in it is to be settled again.
    fn stale(&mut self) {
        self.fresh = std::iter::once(0..self.wave.len()).collect();
    }

    fn drawn(&self) -> &[f32] {
        if self.band.is_empty() { &self.wave } else { &self.band }
    }

    /// Brings what is drawn up to what came, `rate` stretches to a second.
    fn settle(&mut self, band: Band, rate: f64) {
        let n = self.wave.len();
        let edges = edges(band);
        self.band.resize(if edges.is_empty() { 0 } else { n }, 0.0);
        // What a sample changes of a band lies this far either side of it.
        let reach = edges.iter().map(|hz| settles(*hz, rate)).max().unwrap_or(0);
        for run in std::mem::take(&mut self.fresh) {
            let (start, count) = if run.len() + 2 * reach >= n { (0, n) } else { ((run.start + n - reach) % n, run.len() + 2 * reach) };
            if reach > 0 {
                let from = start as i64 - reach as i64;
                let sound: Vec<f64> = (0..(count + 2 * reach) as i64).map(|k| self.wave[(from + k).rem_euclid(n as i64) as usize] as f64).collect();
                for (k, x) in banded(sound, band, rate)[reach..reach + count].iter().enumerate() {
                    self.band[(start + k) % n] = *x as f32;
                }
            }
            let mut left = count;
            let mut at = start;
            while left > 0 {
                let end = ((at / SPAN + 1) * SPAN).min(n);
                let span = extremes(&self.drawn()[at / SPAN * SPAN..end]);
                self.spans[at / SPAN] = span;
                left = left.saturating_sub(end - at);
                at = end % n;
            }
        }
    }

    /// The wave at `at` stretches from the window's start, a smooth curve from sample to sample.
    fn at(&self, at: f64) -> f32 {
        let (x, n) = (self.drawn(), self.wave.len() as i64);
        let i = (at - 0.5).floor();
        let of = |k: i64| x[(i as i64 + k).rem_euclid(n) as usize] as f64;
        hermite(of(-1), of(0), of(1), of(2), at - 0.5 - i) as f32
    }

    /// The lowest and highest sample in `range`.
    fn within(&self, range: Range<usize>) -> [f32; 2] {
        let x = self.drawn();
        let (first, last) = (range.start.div_ceil(SPAN), range.end / SPAN);
        if first >= last {
            return extremes(&x[range]);
        }
        let ends = [extremes(&x[range.start..first * SPAN]), extremes(&x[last * SPAN..range.end])];
        self.spans[first..last].iter().chain(&ends).fold(NOTHING, |[lo, hi], [l, h]| [lo.min(*l), hi.max(*h)])
    }

    /// The part of it between two shares of the window in `count` columns: how low and how high the
    /// wave gets in each, from its one side to its other.
    pub fn columns(&self, [from, to]: [f64; 2], count: usize) -> Vec<[f32; 2]> {
        let n = self.wave.len();
        let side = |k: usize| (from + (to - from) * k as f64 / count as f64) * n as f64;
        let mut left = self.at(side(0));
        (0..count)
            .map(|k| {
                let right = self.at(side(k + 1));
                // The samples whose middles are in the column.
                let first = ((side(k) - 0.5).ceil().max(0.0) as usize).min(n);
                let last = ((side(k + 1) - 0.5).floor() + 1.0).max(0.0) as usize;
                let [lo, hi] = self.within(first..last.clamp(first, n));
                let column = [lo.min(left).min(right), hi.max(left).max(right)];
                left = right;
                column
            })
            .collect()
    }

    /// How far from silence it gets.
    pub fn peak(&self) -> f32 {
        self.spans.iter().flatten().fold(0.0, |most, x| most.max(x.abs()))
    }

    /// How far it swings, from its lowest to its highest.
    pub fn swing(&self) -> f32 {
        let [lo, hi] = self.spans.iter().fold([0f32; 2], |[lo, hi], [l, h]| [lo.min(*l), hi.max(*h)]);
        hi - lo
    }
}

const NOTHING: [f32; 2] = [f32::INFINITY, f32::NEG_INFINITY];

fn extremes(x: &[f32]) -> [f32; 2] {
    x.iter().fold(NOTHING, |[lo, hi], x| [lo.min(*x), hi.max(*x)])
}

/// The frequencies `band` is cut at: the lows are all that is under theirs.
fn edges(band: Band) -> Vec<f64> {
    let (low, high) = band.range();
    match band {
        Band::Full => vec![],
        Band::Low => vec![high as f64],
        Band::Mid => vec![low as f64, high as f64],
        Band::High => vec![low as f64],
    }
}

/// How many stretches a lowpass at `hz` rings on for, until a millionth is left.
fn settles(hz: f64, rate: f64) -> usize {
    (1e6f64.ln() * std::f64::consts::SQRT_2 / (std::f64::consts::TAU * hz) * rate).ceil() as usize
}

/// `x` under `hz`, by 24 dB an octave. It goes through the filter forwards and then backwards, which
/// takes back the time it was held back by: nothing in it moves, whatever its frequency.
fn under(mut x: Vec<f64>, hz: f64, rate: f64) -> Vec<f64> {
    let filter = || {
        let mut filter = Biquad::default();
        filter.lowpass(hz, rate);
        filter
    };
    let (mut forth, mut back) = (filter(), filter());
    x.iter_mut().for_each(|x| *x = forth.run(*x, 0));
    x.iter_mut().rev().for_each(|x| *x = back.run(*x, 0));
    x
}

/// What `band` has of `x`. The lows, the mids and the highs add up to `x`.
fn banded(x: Vec<f64>, band: Band, rate: f64) -> Vec<f64> {
    let less = |a: Vec<f64>, b: Vec<f64>| a.into_iter().zip(b).map(|(a, b)| a - b).collect();
    match (band, edges(band)[..].first(), edges(band)[..].last()) {
        (Band::Low, _, Some(top)) => under(x, *top, rate),
        (Band::Mid, Some(bottom), Some(top)) => less(under(x.clone(), *top, rate), under(x, *bottom, rate)),
        (Band::High, Some(bottom), _) => less(x.clone(), under(x, *bottom, rate)),
        _ => x,
    }
}

/// What the panel draws: each device's sound over the window (and the sum's), as it last sounded, and
/// the stretch that came last.
#[derive(Default)]
pub struct Traces {
    pub window: f64,
    /// How many stretches the window is kept in.
    pub buckets: usize,
    pub lines: HashMap<Uid, Trace>,
    pub head: Option<usize>,
    band: Band,
    /// The devices whose sounds are added up.
    added: Vec<Uid>,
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
        let bucket = p.bucket as usize;
        if bucket >= self.buckets {
            return;
        }
        self.lines.entry(p.id).or_insert_with(|| Trace::new(self.buckets)).take(bucket, p.x);
        self.head = Some(bucket);
    }

    /// Has the sounds of `ids` added up, and no others: what is kept of them too, so that one left out
    /// is out of the sum at once, with the song stopped as well.
    pub fn add_up(&mut self, ids: impl IntoIterator<Item = Uid>) {
        let ids: Vec<Uid> = ids.into_iter().collect();
        if ids != self.added {
            self.added = ids;
            self.lines.remove(&SUM);
        }
    }

    /// Brings the sum up to what came of the sounds in it.
    fn sum(&mut self) {
        let mut sum = self.lines.remove(&SUM);
        let of: Vec<&Trace> = self.added.iter().filter_map(|id| self.lines.get(id)).collect();
        if !of.is_empty() {
            let new = sum.is_none();
            let sum = sum.get_or_insert_with(|| Trace::new(self.buckets));
            if new {
                sum.stale();
            } else {
                // The devices are heard at the same moments, so mostly these are the same.
                let mut fresh: Vec<Range<usize>> = of.iter().flat_map(|line| line.fresh.iter().cloned()).collect();
                fresh.sort_by_key(|run| run.start);
                for run in fresh {
                    match sum.fresh.last_mut() {
                        Some(last) if run.start <= last.end => last.end = last.end.max(run.end),
                        _ => sum.fresh.push(run),
                    }
                }
            }
            for run in sum.fresh.clone() {
                for k in run {
                    sum.wave[k] = of.iter().map(|line| line.wave[k]).sum();
                }
            }
        }
        if let Some(sum) = sum {
            self.lines.insert(SUM, sum);
        }
    }

    /// Has `band` of every sound ready to draw, the window `seconds` long.
    pub fn settle(&mut self, band: Band, seconds: f64) {
        self.sum();
        let changed = std::mem::replace(&mut self.band, band) != band;
        for line in self.lines.values_mut() {
            if changed {
                line.stale();
            }
            line.settle(band, self.buckets as f64 / seconds);
        }
    }
}

/// What goes into a device and what comes out of it over a window that repeats with the song, for its
/// editor to draw behind what repeats with it: each where it is heard, however late the device is.
#[derive(Default)]
pub struct Round {
    traces: Traces,
    trails: [Trail; 2],
}

impl Round {
    /// Its input and its output are kept under these.
    const SIDES: [Uid; 2] = [Uid(1), Uid(2)];

    /// Keeps `window` beats, `seconds` long at `rate`, starting over if it was another.
    pub fn show(&mut self, window: f64, seconds: f64, rate: f64) {
        self.traces.set_window(window, ((seconds * rate).round() as usize).clamp(1, MOST));
        self.traces.settle(Band::Full, seconds);
    }

    /// Takes a sample of each, `at` their beats as written.
    pub fn take(&mut self, at: [f64; 2], sides: [[f32; 2]; 2]) {
        let Traces { window, buckets, .. } = self.traces;
        if window <= 0.0 {
            return;
        }
        for (k, [l, r]) in sides.into_iter().enumerate() {
            self.trails[k].take(Self::SIDES[k], (l + r) * 0.5, stretch(at[k], window, buckets), buckets, |p| self.traces.take(p));
        }
    }

    /// The input and the output, once anything was heard.
    pub fn sides(&self) -> Option<[&Trace; 2]> {
        let [input, output] = Self::SIDES.map(|id| self.traces.lines.get(&id));
        Some([input?, output?])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48000.0;

    fn traces(sounds: &[(Uid, &dyn Fn(usize) -> f32)], buckets: usize) -> Traces {
        let mut traces = Traces::default();
        traces.set_window(1.0, buckets);
        for (id, sound) in sounds {
            for k in 0..buckets {
                traces.take(Point { id: *id, bucket: k as u32, x: sound(k) });
            }
        }
        traces
    }

    fn tone(hz: f64) -> impl Fn(usize) -> f32 {
        move |k| (std::f64::consts::TAU * hz * k as f64 / RATE).sin() as f32
    }

    /// A device left out is out of the sum at once, with nothing new coming in, and back in it so too;
    /// what comes later is added up of those that are in it alone.
    #[test]
    fn the_sum_is_of_the_sounds_shown() {
        let (a, b) = (Uid(1), Uid(2));
        let mut traces = traces(&[(a, &|_| 0.25), (b, &|_| 0.5)], 1000);
        let sum = |traces: &mut Traces, ids: &[Uid]| {
            traces.add_up(ids.iter().copied());
            traces.settle(Band::Full, 1.0);
            traces.lines.get(&SUM).map(|line| line.within(0..1000))
        };
        assert_eq!(sum(&mut traces, &[a, b]), Some([0.75; 2]));
        assert_eq!(sum(&mut traces, &[b]), Some([0.5; 2]));
        assert_eq!(sum(&mut traces, &[]), None);
        for k in 400..500 {
            traces.take(Point { id: a, bucket: k, x: 0.0 });
        }
        assert_eq!(sum(&mut traces, &[b]), Some([0.5; 2]));
        assert_eq!(sum(&mut traces, &[a, b]), Some([0.5, 0.75]));
        for k in 0..400 {
            traces.take(Point { id: b, bucket: k, x: -0.25 });
        }
        assert_eq!(sum(&mut traces, &[a, b]), Some([0.0, 0.75]));
    }

    /// The lows come at the same moment as in the whole sound, whatever their frequency, where a
    /// filter that only looks back would hold them back by milliseconds.
    #[test]
    fn a_band_is_not_moved_in_time() {
        let n = 48000;
        for (band, tones) in [(Band::Low, &[20.0, 40.0, 60.0, 100.0, 150.0][..]), (Band::Mid, &[150.0, 400.0, 1500.0]), (Band::High, &[3000.0, 8000.0])] {
            for hz in tones {
                let mut traces = traces(&[(Uid(1), &tone(*hz))], n);
                traces.settle(band, n as f64 / RATE);
                let line = &traces.lines[&Uid(1)];
                // How much of it is in step with the tone, and how much a quarter of a turn off it.
                let turn = |k: usize| std::f64::consts::TAU * hz * k as f64 / RATE;
                let (with, off) = line.drawn().iter().enumerate().fold((0.0, 0.0), |(with, off), (k, x)| (with + *x as f64 * turn(k).sin(), off + *x as f64 * turn(k).cos()));
                let late = off.atan2(with) / std::f64::consts::TAU / hz * RATE;
                assert!(late.abs() < 0.01, "{band:?}: {hz} Hz is moved by {late} samples");
                let level = with / (n as f64 / 2.0);
                assert!(level > 0.49 && level < 1.001, "{band:?}: {hz} Hz stays: {level}");
            }
        }
    }

    #[test]
    fn a_click_stays_where_it_is_in_the_lows_and_across_the_windows_end() {
        let n = 24000;
        for at in [12000, 3, n - 2] {
            let mut traces = traces(&[(Uid(1), &|k| if k == at { 1.0 } else { 0.0 })], n);
            traces.settle(Band::Low, n as f64 / RATE);
            let low = traces.lines[&Uid(1)].drawn();
            let highest = (0..n).max_by(|a, b| low[*a].total_cmp(&low[*b])).unwrap();
            assert_eq!(highest, at);
            for d in 1..2000 {
                let (before, after) = (low[(at + n - d) % n], low[(at + d) % n]);
                assert!((before - after).abs() < 1e-7, "the same either side, {d} from it: {before} {after}");
            }
        }
    }

    #[test]
    fn the_bands_add_up_and_the_sums_band_is_that_of_its_layers() {
        let n = 9600;
        let (one, two) = (|k: usize| tone(55.0)(k) * 0.5 + tone(3000.0)(k) * 0.2, |k: usize| tone(55.0)(k + 200) * 0.4 + tone(700.0)(k) * 0.3);
        let mut traces = traces(&[(Uid(1), &one), (Uid(2), &two), (SUM, &|k| one(k) + two(k))], n);
        let mut all = vec![0.0; n];
        for band in [Band::Low, Band::Mid, Band::High] {
            traces.settle(band, n as f64 / RATE);
            let of = |id| traces.lines[&id].drawn();
            for (k, all) in all.iter_mut().enumerate() {
                assert!((of(Uid(1))[k] + of(Uid(2))[k] - of(SUM)[k]).abs() < 1e-5, "{band:?}");
                *all += of(SUM)[k];
            }
        }
        traces.settle(Band::Full, n as f64 / RATE);
        assert!(traces.lines[&SUM].drawn().iter().zip(&all).all(|(x, all)| (x - all).abs() < 1e-5));
    }

    /// Sound that comes bit by bit ends up as if it had come at once.
    #[test]
    fn what_comes_a_block_at_a_time_is_filtered_as_the_whole() {
        let n = 24000;
        let sound = |k: usize| ((k * 7919) % 1000) as f32 / 500.0 - 1.0;
        for band in Band::ALL {
            let mut whole = traces(&[(Uid(1), &sound)], n);
            whole.settle(band, n as f64 / RATE);
            let mut bits = Traces::default();
            bits.set_window(1.0, n);
            for k in 0..n {
                let bucket = (k + 23000) % n;
                bits.take(Point { id: Uid(1), bucket: bucket as u32, x: sound(bucket) });
                if k % 777 == 0 || k == n - 1 {
                    bits.settle(band, n as f64 / RATE);
                }
            }
            let (whole, bits) = (&whole.lines[&Uid(1)], &bits.lines[&Uid(1)]);
            assert!(whole.drawn().iter().zip(bits.drawn()).all(|(a, b)| (a - b).abs() < 2e-5), "{band:?}");
            assert!(whole.spans.iter().flatten().zip(bits.spans.iter().flatten()).all(|(a, b)| (a - b).abs() < 2e-5), "{band:?}");
        }
    }

    #[test]
    fn columns_hold_every_peak_from_afar_and_follow_the_wave_close_up() {
        let n = 48000;
        let mut traces = traces(&[(Uid(1), &|k| if k == 30001 { 1.0 } else { 0.1 * tone(50.0)(k) })], n);
        traces.settle(Band::Full, 1.0);
        let line = &traces.lines[&Uid(1)];
        let far = line.columns([0.0, 1.0], 700);
        let highest = (0..700).max_by(|a, b| far[*a][1].total_cmp(&far[*b][1])).unwrap();
        assert_eq!((highest, far[highest][1]), (30001 * 700 / n, 1.0));
        // A cycle of the 50 Hz over more columns than it has samples.
        let near = line.columns([0.1, 0.12], 2000);
        for (k, [lo, hi]) in near.iter().enumerate() {
            let wanted = 0.1 * (std::f32::consts::TAU * ((k as f32 + 0.5) * 0.48 - 0.5) / 960.0).sin();
            assert!(hi - lo < 0.0005 && ((lo + hi) / 2.0 - wanted).abs() < 0.0002, "no steps at {k}: {lo} {hi}, {wanted}");
        }
    }

    #[test]
    fn a_window_with_more_stretches_than_samples_has_no_holes() {
        let (mut tx, mut rx) = rtrb::RingBuffer::new(4096);
        let (mut trail, mut traces) = (Trail::default(), Traces::default());
        traces.set_window(1.0, 1000);
        for k in 0..700 {
            trail.take(Uid(1), 1.0, (k * 3 / 2) % 1000, 1000, |p| tx.push(p).unwrap());
        }
        while let Ok(p) = rx.pop() {
            traces.take(p);
        }
        assert!(traces.lines[&Uid(1)].wave.iter().all(|x| *x == 1.0));
    }

    /// An editor has what goes in and what comes out later at the same place, round after round.
    #[test]
    fn a_round_has_both_sides_of_a_device_where_they_are_heard() {
        let (beat, late) = (24000.0, 3000.0);
        let mut round = Round::default();
        round.take([0.0; 2], [[1.0; 2]; 2]);
        assert!(round.sides().is_none(), "nothing is kept before it is asked for");
        round.show(0.5, 0.25, RATE);
        // A hit half way through each half beat, halved by a device `late` samples late.
        let hit = |k: f64, level: f32| if (6000.0..6100.0).contains(&k.rem_euclid(12000.0)) { [level; 2] } else { [0.0; 2] };
        for k in 0..60000 {
            let k = k as f64;
            round.take([k / beat, (k - late) / beat], [hit(k, 0.8), hit(k - late, 0.4)]);
        }
        round.show(0.5, 0.25, RATE);
        let [input, output] = round.sides().unwrap();
        assert_eq!((input.peak(), output.peak()), (0.8, 0.4));
        for (side, level) in [(input, 0.8), (output, 0.4)] {
            // A sample either way is rounding.
            assert!(side.wave[..5998].iter().chain(&side.wave[6102..]).all(|x| *x == 0.0) && side.wave[6002..6098].iter().all(|x| *x == level));
        }
        round.show(1.0, 0.5, RATE);
        assert!(round.sides().is_none(), "another length starts over");
    }
}
