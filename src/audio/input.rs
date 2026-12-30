//! Sound coming in: an input device's channels, or the system's sound, carried from the thread
//! that hears it to the audio thread without either waiting on the other.
//!
//! What comes in goes into a ring. The audio thread reads it at the output's rate, resampling as it
//! goes: from the input's own rate, and a little faster or slower so the ring stays as full as it
//! should be, as an input and an output that aren't one device run on clocks of their own that
//! drift apart. Running dry it plays silence until the ring has filled again; finding the ring too
//! full (after the audio thread was held up) it skips ahead.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use super::dsp::SLICE;

/// The most channels an input device brings in that are taken.
pub const MOST_CHANNELS: usize = 32;

/// When something came in last, for how long ago what is read was heard.
#[derive(Default)]
pub struct Clock {
    /// Frames put into the ring since it was made.
    written: AtomicU64,
    /// When the last of them came, in nanoseconds since `epoch`.
    at: AtomicU64,
    /// How long before it came the device heard it, in nanoseconds, as its driver says.
    delay: AtomicU64,
    /// Frames that found the ring full and were lost.
    lost: AtomicU64,
    /// The most frames that came at once: how much the ring's fill swings as they come.
    chunk: AtomicU64,
    /// Whether anything but digital silence has come: what an input the system doesn't let mms
    /// hear brings, as does the system's sound with nothing playing.
    heard: AtomicBool,
}

/// Whether an input has brought only silence since it was opened, for the settings to say why.
pub struct Silence {
    clock: Arc<Clock>,
    since: Instant,
}

impl Silence {
    /// Only silence for the first few seconds it has been open, and on.
    pub fn only(&self) -> bool {
        self.since.elapsed().as_secs_f64() > 3.0 && !self.clock.heard.load(Ordering::Relaxed)
    }
}

fn epoch() -> Instant {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

pub(crate) fn nanos(at: Instant) -> u64 {
    at.saturating_duration_since(epoch()).as_nanos() as u64
}

pub(crate) fn instant(nanos: u64) -> Instant {
    epoch() + std::time::Duration::from_nanos(nanos)
}

/// The end the sound comes in at: an input stream's callback.
pub struct Feed {
    ring: rtrb::Producer<f32>,
    clock: Arc<Clock>,
    pub channels: usize,
}

impl Feed {
    /// Puts `frames` frames in, `sample(frame, channel)` each, heard `delay` before now.
    pub fn push(&mut self, frames: usize, delay: std::time::Duration, sample: impl Fn(usize, usize) -> f32) {
        let width = self.channels;
        let now = nanos(Instant::now());
        if self.ring.slots() < frames * width {
            self.clock.lost.fetch_add(frames as u64, Ordering::Relaxed);
            return;
        }
        if let Ok(mut chunk) = self.ring.write_chunk_uninit(frames * width) {
            let (a, b) = chunk.as_mut_slices();
            let mut loud = false;
            for (k, slot) in a.iter_mut().chain(b.iter_mut()).enumerate() {
                let v = sample(k / width, k % width);
                loud |= v != 0.0;
                slot.write(v);
            }
            unsafe { chunk.commit_all() };
            if loud && !self.clock.heard.load(Ordering::Relaxed) {
                self.clock.heard.store(true, Ordering::Relaxed);
            }
        }
        self.clock.delay.store(delay.as_nanos() as u64, Ordering::Relaxed);
        self.clock.at.store(now, Ordering::Relaxed);
        self.clock.chunk.fetch_max(frames as u64, Ordering::Relaxed);
        self.clock.written.fetch_add(frames as u64, Ordering::Release);
    }
}

/// The end the audio thread reads at: the output's rate, `channels` channels.
pub struct Reader {
    ring: rtrb::Consumer<f32>,
    clock: Arc<Clock>,
    pub channels: usize,
    /// The input's rate over the output's.
    step: f64,
    /// Frames taken out of the ring, not yet read past: interleaved, made room for once.
    held: Vec<f32>,
    /// Where it reads in `held`, in frames.
    at: f64,
    /// Frames taken out of the ring before `held`.
    taken: u64,
    /// How little it keeps in the ring and `held` at the least, in input frames, besides what
    /// comes at once; and how full they have been of late.
    margin: f64,
    fill: f64,
    /// Waiting for the ring to fill before it reads again.
    waiting: bool,
    out_rate: f64,
    in_rate: f64,
}

/// A ring from an input at `in_rate` with `channels` channels to an output at `out_rate`.
pub fn ring(channels: usize, in_rate: u32, out_rate: u32) -> (Feed, Reader) {
    let channels = channels.clamp(1, MOST_CHANNELS);
    // Two seconds, so a slow moment on either side loses nothing.
    let (tx, rx) = rtrb::RingBuffer::new(channels * in_rate as usize * 2);
    let clock = Arc::new(Clock::default());
    let feed = Feed { ring: tx, clock: clock.clone(), channels };
    let reader = Reader {
        ring: rx,
        clock,
        channels,
        step: in_rate as f64 / out_rate as f64,
        held: Vec::with_capacity(channels * 8192),
        at: 0.0,
        taken: 0,
        // A few milliseconds, and a slice to read.
        margin: in_rate as f64 * 0.004 + SLICE as f64 * 2.0,
        fill: 0.0,
        waiting: true,
        out_rate: out_rate as f64,
        in_rate: in_rate as f64,
    };
    (feed, reader)
}

impl Reader {
    /// What tells whether it brings only silence, from now on.
    pub fn silence(&self) -> Silence {
        Silence { clock: self.clock.clone(), since: Instant::now() }
    }

    /// Frames lost to a full ring since it was made.
    #[cfg(test)]
    pub fn lost(&self) -> u64 {
        self.clock.lost.load(Ordering::Relaxed)
    }

    fn take(&mut self) {
        let room = (self.held.capacity() - self.held.len()) / self.channels * self.channels;
        let n = (self.ring.slots() / self.channels * self.channels).min(room);
        if n == 0 {
            return;
        }
        if let Ok(chunk) = self.ring.read_chunk(n) {
            let (a, b) = chunk.as_slices();
            self.held.extend_from_slice(a);
            self.held.extend_from_slice(b);
            chunk.commit_all();
        }
    }

    fn held_frames(&self) -> usize {
        self.held.len() / self.channels
    }

    /// Drops the frames before `frame` of `held`.
    fn forget(&mut self, frames: usize) {
        let frames = frames.min(self.held_frames());
        self.held.drain(..frames * self.channels);
        self.taken += frames as u64;
        self.at -= frames as f64;
    }

    /// Reads `len` frames into `out` (a block per channel), and says how long ago, in output
    /// frames, the first of them was heard, as of `now`: None when nothing could be read.
    pub fn read(&mut self, len: usize, now: Instant, out: &mut [[f32; SLICE]]) -> Option<f64> {
        self.take();
        let available = self.held_frames() as f64 - self.at;
        self.fill += (available - self.fill) * 0.01;
        // What comes swings the fill by as much as comes at once: it is kept between the margin
        // and that much more, and only straying past that (the clocks drifting apart) changes how
        // fast it is read, so input and output on one clock are read sample for sample.
        let chunk = self.clock.chunk.load(Ordering::Relaxed) as f64;
        let (low, high) = (self.margin, self.margin + chunk);
        let center = (low + high) * 0.5;
        if self.waiting {
            if available < high {
                out.iter_mut().for_each(|o| o[..len].fill(0.0));
                return None;
            }
            // Starting: as full as it should be at the most, the rest skipped.
            self.waiting = false;
            let skip = (available - high).floor().max(0.0);
            self.at += skip;
            self.fill = center;
        } else if available > high * 4.0 + 4096.0 {
            // Held up: skips ahead rather than staying late.
            self.at += (available - high).floor();
            self.fill = center;
        }
        let band = chunk * 0.5 + SLICE as f64;
        let stray = if (self.fill - center).abs() > band { self.fill - center - band * (self.fill - center).signum() } else { 0.0 };
        let adjust = (stray * 2e-6).clamp(-0.002, 0.002);
        let step = self.step * (1.0 + adjust);
        let need = self.at + step * len as f64 + 2.0;
        if (self.held_frames() as f64) < need {
            self.waiting = true;
            out.iter_mut().for_each(|o| o[..len].fill(0.0));
            return None;
        }
        // How long ago the frame read first came in, as of `now`.
        let written = self.clock.written.load(Ordering::Acquire) as f64;
        let behind = written - (self.taken as f64 + self.at);
        let since = (nanos(now) as f64 - self.clock.at.load(Ordering::Relaxed) as f64) * 1e-9;
        let delay = self.clock.delay.load(Ordering::Relaxed) as f64 * 1e-9;
        let age = (behind / self.in_rate + since + delay) * self.out_rate;
        let width = self.channels;
        for i in 0..len {
            let p = self.at + i as f64 * step;
            let k = p.floor() as usize;
            let f = (p - k as f64) as f32;
            for (c, o) in out.iter_mut().enumerate().take(width) {
                let a = self.held[k * width + c];
                let b = self.held[(k + 1) * width + c];
                o[i] = a + (b - a) * f;
            }
        }
        self.at += step * len as f64;
        let done = self.at.floor() as usize;
        self.forget(done);
        Some(age)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_comes_in_is_read_at_the_output_rate_without_gaps() {
        let (mut feed, mut reader) = ring(2, 44100, 48000);
        let tone = |n: usize| (std::f64::consts::TAU * 441.0 * n as f64 / 44100.0).sin() as f32;
        let mut sent = 0;
        let mut got = Vec::new();
        let mut out = vec![[0f32; SLICE]; 2];
        // Input in buffers of 441 frames, output in slices, as two devices would.
        for _ in 0..400 {
            while (sent as f64) < (got.len() as f64 + 2048.0) * 44100.0 / 48000.0 {
                feed.push(441, std::time::Duration::ZERO, |f, c| if c == 0 { tone(sent + f) } else { 0.5 });
                sent += 441;
            }
            if reader.read(SLICE, Instant::now(), &mut out).is_some() {
                got.extend_from_slice(&out[0]);
            }
        }
        assert!(got.len() > 20000);
        // 441 Hz at 48 kHz: a crossing every 108.8 samples, and no step anywhere.
        let crossings = got.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f64;
        let hz = crossings * 48000.0 / got.len() as f64;
        assert!((hz - 441.0).abs() < 3.0, "{hz}");
        let worst = got.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(worst < 0.07, "a jump of {worst}");
        assert_eq!(reader.lost(), 0);
    }

    #[test]
    fn an_input_that_brings_only_digital_silence_says_so() {
        let (mut feed, reader) = ring(2, 48_000, 48_000);
        let mut silence = reader.silence();
        assert!(!silence.only(), "not straight away");
        silence.since = Instant::now() - std::time::Duration::from_secs(4);
        feed.push(512, std::time::Duration::ZERO, |_, _| 0.0);
        assert!(silence.only(), "a denied input, or nothing playing");
        // Anything else, even far below hearing, is something heard.
        feed.push(512, std::time::Duration::ZERO, |f, c| if f == 300 && c == 1 { 1e-9 } else { 0.0 });
        assert!(!silence.only());
        feed.push(512, std::time::Duration::ZERO, |_, _| 0.0);
        assert!(!silence.only(), "once heard, it stays so");
    }

    #[test]
    fn a_reader_says_how_long_ago_it_was_heard() {
        let (mut feed, mut reader) = ring(1, 48000, 48000);
        // Two buffers of 12 ms, heard 3 ms before they came: what is kept is the margin and a
        // buffer, the rest skipped.
        for _ in 0..2 {
            feed.push(576, std::time::Duration::from_millis(3), |_, _| 0.25);
        }
        let mut out = vec![[0f32; SLICE]; 1];
        let age = reader.read(SLICE, Instant::now(), &mut out).expect("full enough");
        let kept = 48000.0 * 0.004 + SLICE as f64 * 2.0 + 576.0;
        assert!((age - kept - 144.0).abs() < 30.0, "{age} frames");
        let mut later = vec![[0f32; SLICE]; 1];
        let next = reader.read(SLICE, Instant::now(), &mut later).expect("still full enough");
        assert!((age - next - SLICE as f64).abs() < 5.0, "read on sample for sample: {age} then {next}");
        assert_eq!(out[0][SLICE - 1], 0.25);
    }
}
