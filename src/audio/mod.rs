pub mod dsp;
mod render;
mod snapshot;
pub mod stretch;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, HostId, SampleFormat, SizedSample};

use crate::model::{Project, Uid};
use crate::plugin::{PluginHost, Waker};
use render::Renderer;
use snapshot::Snapshot;

pub enum Command {
    Play,
    Pause,
    Seek { beat: f64, seq: u64 },
    Snapshot(Box<Snapshot>),
    Halt,
    Preview(rtrb::Consumer<f32>, f32),
    PreviewStop,
}

pub struct Meter {
    pub id: Uid,
    pub peak: [f32; 2],
}

#[derive(Default)]
pub struct Shared {
    playhead: AtomicU64,
    seq: AtomicU64,
    load: AtomicU32,
    xruns: AtomicU64,
    halted: std::sync::atomic::AtomicBool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BufferSize {
    Default,
    Fixed(u32),
}

impl BufferSize {
    pub const OPTIONS: [BufferSize; 7] = [
        BufferSize::Default,
        BufferSize::Fixed(64),
        BufferSize::Fixed(128),
        BufferSize::Fixed(256),
        BufferSize::Fixed(512),
        BufferSize::Fixed(1024),
        BufferSize::Fixed(2048),
    ];

    pub fn label(self) -> String {
        match self {
            BufferSize::Default => "Default".into(),
            BufferSize::Fixed(n) => format!("{n} samples"),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    pub host: Option<HostId>,
    pub device: Option<String>,
    pub buffer: BufferSize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            host: None,
            device: None,
            buffer: BufferSize::Default,
        }
    }
}

#[derive(Clone, Default)]
pub struct Status {
    pub host: String,
    pub device: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub format: String,
    pub buffer: Option<u32>,
}

struct Running {
    _stream: cpal::Stream,
    commands: rtrb::Producer<Command>,
    garbage: rtrb::Consumer<Box<Snapshot>>,
    meters: rtrb::Consumer<Meter>,
    sample_rate: f32,
}

pub struct AudioEngine {
    running: Option<Running>,
    shared: Arc<Shared>,
    stream_error: Arc<Mutex<Option<String>>>,
    known: HashSet<Uid>,
    regions: HashSet<snapshot::RegionKey>,
    synced: Option<(Project, bool, u64)>,
    seq: u64,
    pub settings: Settings,
    pub status: Option<Status>,
    pub error: Option<String>,
    pub meters: HashMap<Uid, [f32; 2]>,
    pub plugins: PluginHost,
}

pub fn host_name(id: HostId) -> &'static str {
    id.name()
}

pub fn available_hosts() -> Vec<HostId> {
    cpal::available_hosts()
}

pub fn output_devices(host: HostId) -> Vec<String> {
    cpal::host_from_id(host)
        .ok()
        .and_then(|h| h.output_devices().ok())
        .map(|devices| devices.map(|d| d.to_string()).collect())
        .unwrap_or_default()
}

impl AudioEngine {
    pub fn new(waker: Waker) -> Self {
        let mut engine = Self {
            plugins: PluginHost::new(waker),
            running: None,
            shared: Arc::new(Shared::default()),
            stream_error: Arc::new(Mutex::new(None)),
            known: HashSet::new(),
            regions: HashSet::new(),
            synced: None,
            seq: 0,
            settings: Settings::default(),
            status: None,
            error: None,
            meters: HashMap::new(),
        };
        engine.restart();
        engine
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    pub fn load(&self) -> f32 {
        f32::from_bits(self.shared.load.load(Ordering::Relaxed))
    }

    pub fn xruns(&self) -> u64 {
        self.shared.xruns.load(Ordering::Relaxed)
    }

    fn halt(&mut self) {
        let Some(running) = &mut self.running else { return };
        self.shared.halted.store(false, Ordering::Release);
        if running.commands.push(Command::Halt).is_err() {
            return;
        }
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        while !self.shared.halted.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn stop(&mut self) {
        self.halt();
        self.running = None;
        self.status = None;
    }

    pub fn restart(&mut self) {
        self.halt();
        self.running = None;
        self.shared.xruns.store(0, Ordering::Relaxed);
        self.status = None;
        self.known.clear();
        self.regions.clear();
        self.synced = None;
        self.meters.clear();
        match self.open() {
            Ok(()) => self.error = None,
            Err(e) => self.error = Some(e),
        }
    }

    fn open(&mut self) -> Result<(), String> {
        let host = match self.settings.host {
            Some(id) => cpal::host_from_id(id).map_err(|e| e.to_string())?,
            None => cpal::default_host(),
        };
        let device = match &self.settings.device {
            Some(name) => host
                .output_devices()
                .map_err(|e| e.to_string())?
                .find(|d| d.to_string() == *name)
                .ok_or_else(|| format!("Output device \"{name}\" not found"))?,
            None => host
                .default_output_device()
                .ok_or("No default output device")?,
        };
        let supported = device.default_output_config().map_err(|e| e.to_string())?;
        let mut config = supported.config();
        if let BufferSize::Fixed(n) = self.settings.buffer {
            config.buffer_size = cpal::BufferSize::Fixed(n);
        }
        let format = supported.sample_format();

        let (commands_tx, commands_rx) = rtrb::RingBuffer::new(1024);
        let (garbage_tx, garbage_rx) = rtrb::RingBuffer::new(256);
        let (meters_tx, meters_rx) = rtrb::RingBuffer::new(4096);
        let renderer = Renderer::new(
            config.sample_rate as f32,
            config.channels as usize,
            commands_rx,
            garbage_tx,
            meters_tx,
            self.shared.clone(),
        );
        let stream = match format {
            SampleFormat::F32 => self.build::<f32>(&device, &config, renderer),
            SampleFormat::F64 => self.build::<f64>(&device, &config, renderer),
            SampleFormat::I16 => self.build::<i16>(&device, &config, renderer),
            SampleFormat::I32 => self.build::<i32>(&device, &config, renderer),
            SampleFormat::U16 => self.build::<u16>(&device, &config, renderer),
            other => return Err(format!("Unsupported sample format {other}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;

        self.status = Some(Status {
            host: host.id().name().to_string(),
            device: device.to_string(),
            sample_rate: config.sample_rate,
            channels: config.channels,
            format: format.to_string(),
            buffer: match config.buffer_size {
                cpal::BufferSize::Fixed(n) => Some(n),
                cpal::BufferSize::Default => None,
            },
        });
        self.running = Some(Running {
            _stream: stream,
            commands: commands_tx,
            garbage: garbage_rx,
            meters: meters_rx,
            sample_rate: config.sample_rate as f32,
        });
        Ok(())
    }

    fn build<T: SizedSample + FromSample<f32>>(
        &self,
        device: &cpal::Device,
        config: &cpal::StreamConfig,
        mut renderer: Renderer,
    ) -> Result<cpal::Stream, String> {
        let errors = self.stream_error.clone();
        let shared = self.shared.clone();
        device
            .build_output_stream::<T, _, _>(
                *config,
                move |data, _| renderer.process(data),
                move |err| {
                    if err.kind() == cpal::ErrorKind::Xrun {
                        shared.xruns.fetch_add(1, Ordering::Relaxed);
                    } else if let Ok(mut slot) = errors.try_lock() {
                        *slot = Some(err.to_string());
                    }
                },
                Some(Duration::from_secs(3)),
            )
            .map_err(|e| e.to_string())
    }

    fn send(&mut self, command: Command) -> bool {
        match &mut self.running {
            Some(r) => r.commands.push(command).is_ok(),
            None => false,
        }
    }

    pub fn preview_play(&mut self, path: &std::path::Path, start: f64, gain_db: f32) {
        let Some(running) = &self.running else { return };
        let rate = running.sample_rate as u32;
        let (mut tx, rx) = rtrb::RingBuffer::<f32>::new(rate as usize * 2);
        let child = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-ss", &format!("{start:.4}"), "-i"])
            .arg(path)
            .args(["-vn", "-ac", "2", "-ar", &rate.to_string(), "-f", "f32le", "-"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn();
        let Ok(mut child) = child else { return };
        let Some(mut out) = child.stdout.take() else { return };
        std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = [0u8; 4096];
            let mut carry: Vec<u8> = Vec::new();
            'outer: loop {
                let n = match out.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                carry.extend_from_slice(&buf[..n]);
                let whole = carry.len() - carry.len() % 4;
                for chunk in carry[..whole].chunks_exact(4) {
                    let v = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                    loop {
                        if tx.is_abandoned() {
                            break 'outer;
                        }
                        if tx.push(v).is_ok() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                carry.drain(..whole);
            }
            let _ = child.kill();
            let _ = child.wait();
        });
        self.send(Command::Preview(rx, dsp::db_to_gain(gain_db)));
    }

    pub fn preview_stop(&mut self) {
        self.send(Command::PreviewStop);
    }

    pub fn play(&mut self) {
        self.send(Command::Play);
    }

    pub fn pause(&mut self) {
        self.send(Command::Pause);
    }

    pub fn seek(&mut self, beat: f64) {
        self.seq += 1;
        let seq = self.seq;
        self.send(Command::Seek { beat, seq });
    }

    pub fn playhead(&self) -> Option<f64> {
        if self.running.is_none() || self.shared.seq.load(Ordering::Acquire) != self.seq {
            return None;
        }
        Some(f64::from_bits(self.shared.playhead.load(Ordering::Relaxed)))
    }

    pub fn sync(&mut self, project: &Project, looping: bool, media: &mut crate::media_cache::MediaCache) {
        let Some(running) = &mut self.running else { return };
        while let Ok(old) = running.garbage.pop() {
            drop(old);
        }
        while let Ok(meter) = running.meters.pop() {
            let entry = self.meters.entry(meter.id).or_insert([0.0; 2]);
            for (current, peak) in entry.iter_mut().zip(meter.peak) {
                *current = current.max(peak);
            }
        }
        if let Ok(mut slot) = self.stream_error.try_lock()
            && let Some(err) = slot.take()
        {
            self.error = Some(err);
        }
        media.set_rate(running.sample_rate as u32);
        let generation = media.generation();
        if self
            .synced
            .as_ref()
            .is_some_and(|(p, l, g)| p == project && *l == looping && *g == generation)
        {
            return;
        }
        let mut known = self.known.clone();
        let mut regions = self.regions.clone();
        self.plugins.retain(project);
        let snapshot = snapshot::build(
            project,
            looping,
            running.sample_rate,
            &mut known,
            Some(&mut self.plugins),
            Some(media),
            &mut regions,
        );
        if running.commands.push(Command::Snapshot(snapshot)).is_ok() {
            self.known = known;
            self.regions = regions;
            self.synced = Some((project.clone(), looping, media.generation()));
        }
    }

    pub fn decay_meters(&mut self, factor: f32) {
        for peak in self.meters.values_mut() {
            peak[0] *= factor;
            peak[1] *= factor;
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.halt();
        self.running = None;
    }
}
