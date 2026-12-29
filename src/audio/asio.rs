//! Playing and recording through an ASIO driver, and its own window, in which its buffer and, with one
//! such as ASIO4ALL or FL Studio ASIO that stands before other devices, the devices it uses are chosen.
//!
//! cpal lists the drivers, but its streams stay silent on one that fills the same half of its buffer
//! each time (FL Studio ASIO): it takes every call after the first for a repeated one. This one tells
//! those by when they come. It also opens the inputs along with the outputs, so a track that starts to
//! record doesn't stop the sound.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use asio_sys::{Asio, AsioDriverEvent, AsioMessageSelectors, AsioSampleType, AsioStream, BufferCallbackId, Driver, DriverEventCallbackId};

use super::input::{self, Feed, Reader};

unsafe extern "C" {
    /// The SDK's, which asio-sys links but doesn't bind.
    #[link_name = "ASIOControlPanel"]
    fn control_panel() -> std::ffi::c_long;
}

/// How a driver has its samples, all of them little-endian.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Format {
    I16,
    /// Three bytes.
    I24,
    /// In 32 bits, of which the lowest this many are used.
    I32(u32),
    F32,
    F64,
}

impl Format {
    fn of(kind: AsioSampleType) -> Result<Self, String> {
        Ok(match kind {
            AsioSampleType::ASIOSTInt16LSB => Self::I16,
            AsioSampleType::ASIOSTInt24LSB => Self::I24,
            AsioSampleType::ASIOSTInt32LSB => Self::I32(32),
            AsioSampleType::ASIOSTInt32LSB16 => Self::I32(16),
            AsioSampleType::ASIOSTInt32LSB18 => Self::I32(18),
            AsioSampleType::ASIOSTInt32LSB20 => Self::I32(20),
            AsioSampleType::ASIOSTInt32LSB24 => Self::I32(24),
            AsioSampleType::ASIOSTFloat32LSB => Self::F32,
            AsioSampleType::ASIOSTFloat64LSB => Self::F64,
            other => return Err(format!("Unsupported ASIO sample format {other:?}")),
        })
    }

    fn label(self) -> &'static str {
        match self {
            Self::I16 => "i16",
            Self::I24 => "i24",
            Self::I32(_) => "i32",
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }

    /// # Safety
    /// `at` holds more than `k` samples of this format.
    unsafe fn write(self, at: *mut u8, k: usize, v: f32) {
        let whole = |bits: u32| {
            let most = (1i64 << (bits - 1)) as f64;
            (v as f64 * most).round().clamp(-most, most - 1.0) as i32
        };
        unsafe {
            match self {
                Self::I16 => at.cast::<i16>().add(k).write_unaligned(whole(16) as i16),
                Self::I24 => at.cast::<[u8; 3]>().add(k).write({
                    let [a, b, c, _] = whole(24).to_le_bytes();
                    [a, b, c]
                }),
                Self::I32(bits) => at.cast::<i32>().add(k).write_unaligned(whole(bits)),
                Self::F32 => at.cast::<f32>().add(k).write_unaligned(v),
                Self::F64 => at.cast::<f64>().add(k).write_unaligned(v as f64),
            }
        }
    }

    /// # Safety
    /// As for `write`.
    unsafe fn read(self, at: *const u8, k: usize) -> f32 {
        let part = |v: i32, bits: u32| (v as f64 / (1i64 << (bits - 1)) as f64) as f32;
        unsafe {
            match self {
                Self::I16 => part(at.cast::<i16>().add(k).read_unaligned() as i32, 16),
                Self::I24 => {
                    let [a, b, c] = at.cast::<[u8; 3]>().add(k).read();
                    part(i32::from_le_bytes([0, a, b, c]) >> 8, 24)
                }
                Self::I32(bits) => part(at.cast::<i32>().add(k).read_unaligned(), bits),
                Self::F32 => at.cast::<f32>().add(k).read_unaligned(),
                Self::F64 => at.cast::<f64>().add(k).read_unaligned() as f32,
            }
        }
    }
}

/// The two halves of each channel's buffer, in the driver's memory until its buffers are let go of.
struct Channels(Vec<[*mut u8; 2]>);

// SAFETY: only the driver's callback reads and writes there, and it is gone before the buffers are.
unsafe impl Send for Channels {}

impl Channels {
    fn of(stream: Option<&AsioStream>) -> Self {
        Self(stream.map(|s| s.buffer_infos.iter().map(|b| { b.buffers }.map(|p| p.cast())).collect()).unwrap_or_default())
    }
}

/// Tells calls that repeat the one before, which some drivers make, from new ones.
#[derive(Default)]
struct Repeats {
    last: Option<(i32, Instant)>,
    /// Whether it fills both halves, one after the other. One that only ever fills the same (FL Studio ASIO) asks
    /// for something new each time, also twice at once: it wakes every 10 ms, which may be more than a block.
    both: bool,
}

impl Repeats {
    /// Whether the call for half `index` at `now` asks for what the last one did, each being `block` long.
    fn again(&mut self, index: i32, now: Instant, block: Duration) -> bool {
        self.both |= self.last.is_some_and(|(i, _)| i != index);
        // A new one for the same half may come early, after a late one, but not straight away.
        let again = self.both && self.last.is_some_and(|(i, at)| i == index && now.saturating_duration_since(at) < block / 8);
        if !again {
            self.last = Some((index, now));
        }
        again
    }
}

/// What the engine hears of from the driver.
pub struct Signals {
    /// It asks to be opened again: its buffer, rate or devices were changed.
    pub reset: Arc<AtomicBool>,
    pub dropout: Box<dyn Fn() + Send + Sync>,
    pub waker: super::Waker,
}

/// The drivers installed, whether what they are for is connected or not: only loading one tells.
pub fn names() -> Vec<String> {
    Asio::new().driver_names()
}

/// A driver that is loaded, which nothing else may be meanwhile. Its window may close with it.
pub struct Loaded {
    driver: Driver,
    pub name: String,
    pub outs: u16,
    ins: usize,
    pub rate: u32,
}

impl Loaded {
    /// Loads the driver called `name`, or the first that loads.
    pub fn new(name: Option<&str>) -> Result<Self, String> {
        let load = |name: &str| {
            let failed = |e: asio_sys::AsioError| format!("{name}: {e}");
            let driver = Asio::new().load_driver(name).map_err(|e| format!("{name}: {e}"))?;
            let channels = driver.channels().map_err(failed)?;
            if channels.outs <= 0 {
                return Err(format!("{name} has no outputs"));
            }
            // Some don't know theirs before they play.
            let rate = driver.sample_rate().ok().filter(|r| *r >= 1.0).unwrap_or(48_000.0) as u32;
            Ok(Self { driver, name: name.into(), outs: channels.outs as u16, ins: (channels.ins.max(0) as usize).min(input::MOST_CHANNELS), rate })
        };
        match name {
            Some(name) if !names().iter().any(|n| n == name) => Err(format!("The ASIO driver \"{name}\" isn't installed")),
            Some(name) => load(name),
            None => names().iter().find_map(|n| load(n).ok()).ok_or_else(|| "No ASIO driver loads".into()),
        }
    }
}

/// What comes in through a driver that plays.
#[derive(Clone)]
pub struct Inputs {
    /// Where it goes, while a track takes from it.
    feed: Arc<Mutex<Option<Feed>>>,
    pub channels: u16,
    rate: u32,
}

impl Inputs {
    /// What comes in from now on, until what is given with it is dropped.
    pub fn listen(&self) -> Result<(Listening, Reader), String> {
        if self.channels == 0 {
            return Err("The ASIO driver has no inputs".into());
        }
        let (feed, reader) = input::ring(self.channels.into(), self.rate, self.rate);
        *self.feed.lock().map_err(|e| e.to_string())? = Some(feed);
        Ok((Listening(self.feed.clone()), reader))
    }
}

/// A driver that plays, and what it plays with.
pub struct Stream {
    driver: Driver,
    callback: BufferCallbackId,
    events: DriverEventCallbackId,
    pub inputs: Inputs,
    pub frames: u32,
    pub format: &'static str,
}

impl Stream {
    /// Plays `fill` on all outputs of `loaded` at its rate: it is given each block, its channels interleaved,
    /// and how many frames later it is heard. `frames` is the buffer asked for, as near as the driver has it.
    pub fn open(loaded: Loaded, frames: Option<u32>, signals: Signals, mut fill: impl FnMut(&mut [f32], u64) + Send + 'static) -> Result<Self, String> {
        let Loaded { driver, name, outs, ins, rate } = loaded;
        let outs = usize::from(outs);
        let failed = |e: asio_sys::AsioError| format!("{name}: {e}");
        if driver.sample_rate().is_ok_and(|r| (r - rate as f64).abs() >= 1.0) {
            driver.set_sample_rate(rate as f64).map_err(failed)?;
        }
        let range = driver.buffersize_range().map_err(failed)?;
        let frames = frames.map(|n| (n as i32).clamp(range.min, range.max.max(range.min)));
        let format = Format::of(driver.output_data_type().map_err(failed)?)?;
        let mut streams = driver.prepare_output_stream(None, outs, frames).map_err(failed)?;
        let mut in_format = format;
        if ins > 0 {
            in_format = Format::of(driver.input_data_type().map_err(failed)?)?;
            streams = driver.prepare_input_stream(streams.output, ins, frames).map_err(failed)?;
        }
        let frames = streams.output.as_ref().map_or(0, |o| o.buffer_size) as usize;
        let (inputs, outputs) = (Channels::of(streams.input.as_ref()), Channels::of(streams.output.as_ref()));
        let latency = driver.latencies().unwrap_or(asio_sys::Latencies { input: 0, output: 0 });
        let delay = Duration::from_secs_f64(latency.input.max(0) as f64 / rate as f64);
        let block = Duration::from_secs_f64(frames as f64 / rate as f64);

        let feed: Arc<Mutex<Option<Feed>>> = Arc::default();
        let started = Arc::new(AtomicBool::new(false));
        let late = Arc::new(AtomicU64::new(0));
        let events = {
            let (started, late) = (started.clone(), late.clone());
            driver.add_event_callback(move |event| {
                use AsioMessageSelectors::{kAsioOverload, kAsioResetRequest, kAsioResyncRequest, kAsioSelectorSupported};
                match event {
                    AsioDriverEvent::Message { selector: kAsioSelectorSupported, value } => return value == kAsioOverload as i32,
                    // Some ask for it while they start, meaning nothing by it.
                    AsioDriverEvent::Message { selector: kAsioResetRequest | kAsioResyncRequest, .. } | AsioDriverEvent::SampleRateChanged(_) if started.load(Ordering::Acquire) => {
                        signals.reset.store(true, Ordering::Relaxed);
                        (signals.waker)();
                    }
                    AsioDriverEvent::Message { selector: kAsioOverload, .. } => {
                        late.fetch_add(1, Ordering::Relaxed);
                    }
                    _ => return false,
                }
                true
            })
        };
        let callback = {
            let feed = feed.clone();
            let mut mixed = vec![0f32; frames * outs];
            let mut repeats = Repeats::default();
            driver.add_callback(move |info| {
                let now = Instant::now();
                let half = info.buffer_index as usize & 1;
                if repeats.again(info.buffer_index, now, block) {
                    return;
                }
                let (inputs, outputs) = (&inputs, &outputs);
                if let Ok(mut feed) = feed.try_lock()
                    && let Some(feed) = &mut *feed
                {
                    // SAFETY: each channel's half holds a block, which is the callback's for as long as it runs.
                    feed.push(frames, delay, |f, c| inputs.0.get(c).map_or(0.0, |b| unsafe { in_format.read(b[half], f) }));
                }
                fill(&mut mixed, latency.output.max(0) as u64);
                for (c, buffer) in outputs.0.iter().enumerate() {
                    for (f, frame) in mixed.chunks_exact(outs).enumerate() {
                        // SAFETY: as above.
                        unsafe { format.write(buffer[half], f, frame[c]) };
                    }
                }
                // Not every driver says when it ran dry. It plays one half while the other is filled, so one
                // that took longer to fill than it lasts came too late.
                if now.elapsed() > block || late.swap(0, Ordering::Relaxed) > 0 {
                    (signals.dropout)();
                }
            })
        };
        let stream = Self { driver, callback, events, inputs: Inputs { feed, channels: ins as u16, rate }, frames: frames as u32, format: format.label() };
        stream.driver.start().map_err(failed)?;
        started.store(true, Ordering::Release);
        Ok(stream)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.driver.remove_callback(self.callback);
        self.driver.remove_event_callback(self.events);
    }
}

pub struct Listening(Arc<Mutex<Option<Feed>>>);

impl Drop for Listening {
    fn drop(&mut self) {
        if let Ok(mut feed) = self.0.lock() {
            *feed = None;
        }
    }
}

/// Opens the window of the driver that is loaded.
pub fn show_panel() -> Result<(), String> {
    // SAFETY: takes nothing, and answers that there is none where no driver is loaded.
    match unsafe { control_panel() } {
        // ASE_OK, and ASE_SUCCESS, with which some answer.
        0 | 0x3f4847a0 => Ok(()),
        _ => Err("This ASIO driver has no window of its own".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_come_back_from_every_format() {
        for (format, near) in [(Format::I16, 1e-4), (Format::I24, 1e-6), (Format::I32(32), 1e-7), (Format::I32(18), 1e-5), (Format::I32(24), 1e-6), (Format::F32, 0.0), (Format::F64, 0.0)] {
            let mut memory = [0u8; 64];
            let values = [0.0, 0.5, -0.25, -1.0, 0.123, 0.999];
            for (k, v) in values.iter().enumerate() {
                unsafe { format.write(memory.as_mut_ptr(), k, *v) };
            }
            for (k, v) in values.iter().enumerate() {
                let back = unsafe { format.read(memory.as_ptr(), k) };
                assert!((back - v).abs() <= near, "{format:?}: {v} came back as {back}");
            }
            // Too loud stays at the loudest rather than turning over.
            unsafe { format.write(memory.as_mut_ptr(), 0, 1.0) };
            assert!(unsafe { format.read(memory.as_ptr(), 0) } > 0.99, "{format:?}");
        }
    }

    #[test]
    fn a_driver_that_fills_one_half_only_is_heard() {
        let (start, block) = (Instant::now(), Duration::from_millis(10));
        let mut repeats = Repeats::default();
        // FL Studio ASIO: the same half each time.
        assert!((0..20).all(|k| !repeats.again(0, start + block * k, block)));
        // With blocks shorter than the 10 ms it sleeps for, it asks for two at once.
        let mut repeats = Repeats::default();
        let short = Duration::from_micros(5805);
        for k in 0..20 {
            let at = start + Duration::from_millis(10) * k;
            assert!(!repeats.again(0, at, short));
            assert!(!repeats.again(0, at + Duration::from_micros(50), short), "the {k}th was taken for a repeated one");
        }
        // Focusrite's: each half asked for twice in a row, which shows once it has asked for both.
        let mut repeats = Repeats::default();
        for k in 0..20 {
            let at = start + block * k;
            assert!(!repeats.again(k as i32 % 2, at, block));
            assert_eq!(repeats.again(k as i32 % 2, at + Duration::from_micros(50), block), k > 0);
        }
    }
}
