use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel, sync_channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, ColorImage, TextureHandle, TextureId, TextureOptions};

use std::sync::Arc;

use crate::audio::retune::Retuned;
use crate::audio::sample::{Loop, LoopAt, SampleMips};
use crate::audio_data::AudioBuffer;
use crate::model::sampler::Cuts;
use crate::model::{Melody, PitchEdits};
use crate::plugin::Waker;

const MAX_WIDTH: u32 = 960;
const THUMB_HEIGHT: u32 = 48;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Info {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration: f64,
    pub has_video: bool,
    pub has_audio: bool,
    pub alpha: bool,
}

pub struct Peaks {
    pub rate: f64,
    pub data: Vec<[f32; 2]>,
}

impl Peaks {
    pub fn range(&self, from: f64, to: f64) -> Option<[f32; 2]> {
        let a = ((from * self.rate).floor().max(0.0) as usize).min(self.data.len());
        let b = ((to * self.rate).ceil().max(0.0) as usize).min(self.data.len()).max(a + 1).min(self.data.len());
        self.data[a..b].iter().copied().reduce(|x, y| [x[0].min(y[0]), x[1].max(y[1])])
    }
}

/// Peaks per second at least; a short file gets more, so its picture has as much detail as a long one.
const PEAK_RATE: f64 = 100.0;
/// Peaks across a whole file at least.
const PEAK_COUNT: f64 = 4096.0;
/// Read at the usual rate, so a transient's peak is its own and not one smoothed away.
const PEAK_SAMPLE_RATE: u32 = 48000;

/// How many samples go into each peak for a file `duration` seconds long.
fn peak_bucket(duration: f64) -> usize {
    // A file whose length isn't known could be long: the plain rate.
    let rate = if duration > 0.0 { (PEAK_COUNT / duration).max(PEAK_RATE) } else { PEAK_RATE };
    ((PEAK_SAMPLE_RATE as f64 / rate).round() as usize).clamp(8, (PEAK_SAMPLE_RATE as f64 / PEAK_RATE) as usize)
}

fn extract_peaks(path: &Path, duration: f64) -> Option<Peaks> {
    let mut command = crate::platform::command("ffmpeg");
    command.args(["-v", "error", "-nostdin"]);
    crate::ffmpeg::input(&mut command, path).ok()?;
    let mut child = command
        .args(["-vn", "-ac", "1", "-ar", &PEAK_SAMPLE_RATE.to_string(), "-f", "f32le", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let bucket = peak_bucket(duration);
    let mut data = Vec::new();
    let mut buf = vec![0u8; bucket * 4];
    loop {
        let mut filled = 0;
        while filled < buf.len() {
            match out.read(&mut buf[filled..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => filled += n,
            }
        }
        if filled < 4 {
            break;
        }
        let mut peak = [0f32, 0f32];
        for chunk in buf[..filled - filled % 4].chunks_exact(4) {
            let v = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            peak[0] = peak[0].min(v);
            peak[1] = peak[1].max(v);
        }
        data.push(peak);
        if filled < buf.len() {
            break;
        }
    }
    let _ = child.wait();
    (!data.is_empty()).then_some(Peaks {
        rate: PEAK_SAMPLE_RATE as f64 / bucket as f64,
        data,
    })
}

impl Info {
    pub fn aspect(&self) -> f32 {
        if self.height == 0 {
            16.0 / 9.0
        } else {
            self.width as f32 / self.height as f32
        }
    }

    fn decode_size(&self) -> (u32, u32) {
        let w = self.width.clamp(2, MAX_WIDTH) & !1;
        let h = ((w as f64 / self.aspect() as f64).round() as u32).max(2) & !1;
        (w, h)
    }
}

pub fn probe(path: &Path) -> Result<Info, String> {
    let mut command = crate::platform::command("ffprobe");
    command.args(["-v", "error", "-show_entries", "stream=codec_type,width,height,r_frame_rate,pix_fmt:stream_disposition=attached_pic:format=duration", "-of", "default=nw=1"]);
    crate::ffmpeg::input(&mut command, path)?;
    let output = command.output().map_err(|e| format!("ffprobe: {e}"))?;
    if !output.status.success() {
        // ffprobe calls a file that it was given open "fd:".
        return Err(String::from_utf8_lossy(&output.stderr).trim().replace("fd::", &format!("{}:", path.display())));
    }
    Ok(probed(&String::from_utf8_lossy(&output.stdout)))
}

/// What ffprobe said of a file. A picture that comes with the sound, as the cover of an album in a FLAC or an
/// MP3, is no video.
fn probed(text: &str) -> Info {
    let mut info = Info {
        width: 0,
        height: 0,
        fps: 30.0,
        duration: 0.0,
        has_video: false,
        has_audio: false,
        alpha: false,
    };
    let mut streams: Vec<Vec<(&str, &str)>> = Vec::new();
    for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
        match key {
            "codec_type" => streams.push(vec![(key, value)]),
            "duration" => info.duration = value.parse().unwrap_or(info.duration),
            _ => streams.last_mut().into_iter().for_each(|s| s.push((key, value))),
        }
    }
    for stream in streams {
        let said = |name: &str| stream.iter().find(|(key, _)| *key == name).map(|(_, value)| *value);
        match said("codec_type") {
            Some("audio") => info.has_audio = true,
            Some("video") if said("DISPOSITION:attached_pic") != Some("1") => {
                if !info.has_video {
                    info.width = said("width").and_then(|w| w.parse().ok()).unwrap_or(0);
                    info.height = said("height").and_then(|h| h.parse().ok()).unwrap_or(0);
                    info.alpha = said("pix_fmt").is_some_and(|f| ["yuva", "rgba", "argb", "bgra", "abgr", "gbrap", "ya", "pal8"].iter().any(|a| f.starts_with(a)));
                }
                info.has_video = true;
                if let Some((n, d)) = said("r_frame_rate").and_then(|r| r.split_once('/'))
                    && let (Ok(n), Ok(d)) = (n.parse::<f64>(), d.parse::<f64>())
                    && d > 0.0
                    && n > 0.0
                {
                    info.fps = (n / d).clamp(1.0, 60.0);
                }
            }
            _ => {}
        }
    }
    info
}

struct Stream {
    child: Child,
    rx: Receiver<Vec<u8>>,
    start: f64,
    fps: f64,
    received: u64,
    current: Option<f64>,
    ended: bool,
}

impl Stream {
    /// Decodes from `start` on, as far as `end` if there is one.
    fn spawn(path: &Path, info: &Info, start: f64, end: Option<f64>, waker: Waker) -> Option<Self> {
        let (w, h) = info.decode_size();
        let mut command = crate::platform::command("ffmpeg");
        command.args(["-v", "error", "-nostdin", "-ss", &format!("{start:.4}")]);
        crate::ffmpeg::input(&mut command, path).ok()?;
        let mut child = command
            .args([
                "-an",
                "-vf",
                &format!("scale={w}:{h},fps={}", info.fps),
            ])
            .args(end.into_iter().flat_map(|end| ["-frames:v".to_string(), (((end - start) * info.fps).round() as u64 + 1).to_string()]))
            .args([
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut stdout = child.stdout.take()?;
        let (tx, rx) = sync_channel(3);
        let size = (w * h * 4) as usize;
        std::thread::spawn(move || {
            loop {
                let mut buf = vec![0u8; size];
                if stdout.read_exact(&mut buf).is_err() || tx.send(buf).is_err() {
                    break;
                }
                waker();
            }
        });
        Some(Self {
            child,
            rx,
            start,
            fps: info.fps,
            received: 0,
            current: None,
            ended: false,
        })
    }

    fn pull(&mut self, time: f64) -> Vec<(f64, Vec<u8>)> {
        self.pull_keeping(time, 2)
    }

    fn pull_keeping(&mut self, time: f64, keep: usize) -> Vec<(f64, Vec<u8>)> {
        let mut latest: Vec<(f64, Vec<u8>)> = Vec::new();
        loop {
            let next = self.start + self.received as f64 / self.fps;
            if self.current.is_some_and(|c| c >= time - 1e-6) {
                break;
            }
            match self.rx.try_recv() {
                Ok(buf) => {
                    self.received += 1;
                    self.current = Some(next);
                    latest.push((next, buf));
                    if latest.len() > keep {
                        latest.remove(0);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.ended = true;
                    break;
                }
            }
        }
        latest
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

const MAX_STREAMS: usize = 6;
const REVERSE_WINDOW: f64 = 1.0;
/// How much of a film played as a sample is kept from where it starts, in seconds: what shows until a
/// decoder started as it is struck gives what comes after.
const OPENING: f64 = 0.25;
/// How many bytes of pictures those are at most, and how many are read at a time.
const OPENINGS: usize = 512 << 20;
const OPENING_AT_ONCE: usize = 2;

type Decoded = (f64, Arc<Vec<u8>>);

struct Screen {
    older: TextureHandle,
    newer: TextureHandle,
    times: (f64, f64),
}

struct Decoder {
    id: usize,
    stream: Stream,
    frames: std::collections::VecDeque<Decoded>,
    reverse_end: Option<f64>,
    screen: Option<Screen>,
    used: Instant,
}

impl Decoder {
    fn spawn(source: &mut Source, path: &Path, info: &Info, start: f64, reverse_end: Option<f64>, now: Instant, waker: Waker) -> Option<Self> {
        let stream = Stream::spawn(path, info, start, reverse_end, waker)?;
        source.spawned += 1;
        Some(Self { id: source.spawned, stream, frames: std::collections::VecDeque::new(), reverse_end, screen: None, used: now })
    }

    fn lowest(&self) -> f64 {
        match self.reverse_end {
            Some(_) => self.stream.start,
            None => self.frames.front().map_or(self.stream.start, |f| f.0),
        }
    }

    fn covers(&self, time: f64) -> bool {
        self.reverse_end.is_some_and(|end| time >= self.stream.start - 1e-6 && time < end + 1.0 / self.stream.fps - 1e-6)
    }

    fn accepts(&self, time: f64) -> bool {
        if self.reverse_end.is_some() {
            return false;
        }
        let s = &self.stream;
        let fps = s.fps;
        let current = s.current.unwrap_or(s.start);
        let oldest = self.frames.front().map_or(current, |f| f.0);
        time >= s.start - 1e-6 && time + 0.5 / fps >= oldest && time <= current + 1.5 && !(s.ended && time > current + 1.0 / fps)
    }

    fn reached(&self, time: f64) -> bool {
        let target = self.reverse_end.map_or(time, |end| time.min(end));
        self.stream.ended || self.stream.current.is_some_and(|c| c >= target - 0.5 / self.stream.fps)
    }

    fn show(&mut self, ctx: &egui::Context, path: &Path, info: &Info, time: f64, older: Decoded, newer: Decoded) -> Frame {
        let (w, h) = info.decode_size();
        let image = |p: &Arc<Vec<u8>>| ColorImage::from_rgba_unmultiplied([w as usize, h as usize], p);
        let times = (older.0, newer.0);
        match &mut self.screen {
            Some(screen) => {
                if (screen.times.0 - times.0).abs() > 1e-9 {
                    screen.older.set(image(&older.1), TextureOptions::LINEAR);
                }
                if (screen.times.1 - times.1).abs() > 1e-9 {
                    screen.newer.set(image(&newer.1), TextureOptions::LINEAR);
                }
                screen.times = times;
            }
            None => {
                let name = |k: u8| format!("video:{}:{}:{k}", path.display(), self.id);
                self.screen = Some(Screen {
                    older: ctx.load_texture(name(0), image(&older.1), TextureOptions::LINEAR),
                    newer: ctx.load_texture(name(1), image(&newer.1), TextureOptions::LINEAR),
                    times,
                });
            }
        }
        let screen = self.screen.as_ref().expect("screen was just set");
        let mix = if newer.0 > older.0 + 1e-9 { ((time - older.0) / (newer.0 - older.0)).clamp(0.0, 1.0) as f32 } else { 1.0 };
        Frame {
            older: screen.older.id(),
            newer: screen.newer.id(),
            mix,
            aspect: info.aspect(),
            pixels: if mix >= 0.5 { newer.1.clone() } else { older.1.clone() },
            older_pixels: older.1,
            newer_pixels: newer.1,
            size: [w as usize, h as usize],
            fps: info.fps,
            decoder: self.id,
        }
    }

    fn fill(&mut self) {
        if let Some(end) = self.reverse_end {
            for (t, buf) in self.stream.pull_keeping(end, usize::MAX) {
                self.frames.push_back((t, Arc::new(buf)));
            }
        }
    }

    fn frame(&mut self, ctx: &egui::Context, path: &Path, info: &Info, time: f64, live: bool, now: Instant) -> Option<Frame> {
        self.used = now;
        let fps = info.fps;
        match self.reverse_end {
            Some(_) => {
                self.fill();
                if !self.reached(time) {
                    return None;
                }
                let lo = self.frames.iter().rposition(|f| f.0 <= time + 1e-6)?;
                let older = self.frames[lo].clone();
                let newer = self.frames.get(lo + 1).filter(|f| f.0 <= time + 1.0 / fps + 1e-6).cloned().unwrap_or_else(|| older.clone());
                Some(self.show(ctx, path, info, time, older, newer))
            }
            None => {
                for (t, buf) in self.stream.pull(time) {
                    self.frames.push_back((t, Arc::new(buf)));
                    while self.frames.len() > 2 {
                        self.frames.pop_front();
                    }
                }
                if !live && !self.reached(time) {
                    return None;
                }
                let newer = self.frames.back()?.clone();
                let older = self.frames.iter().rev().nth(1).cloned().unwrap_or_else(|| newer.clone());
                Some(self.show(ctx, path, info, time, older, newer))
            }
        }
    }
}

#[derive(Clone)]
pub struct Frame {
    pub older: TextureId,
    pub newer: TextureId,
    pub mix: f32,
    pub aspect: f32,
    pub pixels: Arc<Vec<u8>>,
    pub older_pixels: Arc<Vec<u8>>,
    pub newer_pixels: Arc<Vec<u8>>,
    pub size: [usize; 2],
    pub fps: f64,
    decoder: usize,
}

impl Frame {
    pub fn nearest(&self) -> TextureId {
        if self.mix >= 0.5 { self.newer } else { self.older }
    }
}

pub enum Flow {
    Ready(PathBuf),
    Rendering(f32),
    Failed(String),
}

struct FlowJob {
    progress: Arc<std::sync::atomic::AtomicU32>,
    rx: Receiver<Result<PathBuf, String>>,
}

fn flow_cache_path(path: &Path, info: &Info) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let meta = std::fs::metadata(path).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    meta.len().hash(&mut h);
    meta.modified().ok().hash(&mut h);
    let base = crate::platform::cache_dir()?;
    let (w, _) = info.decode_size();
    Some(base.join("flow").join(format!("{:016x}-{w}.mp4", h.finish())))
}

fn render_flow(source: PathBuf, target: PathBuf, info: Info, progress: Arc<std::sync::atomic::AtomicU32>) -> Result<PathBuf, String> {
    use std::io::BufRead;
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = target.with_extension("tmp.mp4");
    let (w, h) = info.decode_size();
    let fps = (info.fps * 4.0).min(240.0);
    let mut command = crate::platform::command("ffmpeg");
    command.args(["-v", "error", "-nostdin", "-y"]);
    crate::ffmpeg::input(&mut command, &source)?;
    let mut child = command
        .args([
            "-an",
            "-vf",
            &format!("scale={w}:{h},minterpolate=fps={fps}:mi_mode=mci:mc_mode=aobmc:me_mode=bidir:vsbmc=1"),
        ])
        .args(crate::ffmpeg::h264(16, "veryfast", crate::ffmpeg::Picture { width: w, height: h, fps }))
        .args(["-progress", "pipe:1", "-nostats"])
        .arg(&tmp)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if let Some(out) = child.stdout.take() {
        for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.parse::<f64>().ok()) {
                let p = (us / 1e6 / info.duration.max(1e-3)).clamp(0.0, 1.0) as f32;
                progress.store(p.to_bits(), std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        let _ = std::fs::remove_file(&tmp);
        return Err(String::from_utf8_lossy(&output.stderr).lines().last().unwrap_or("optical flow failed").to_string());
    }
    std::fs::rename(&tmp, &target).map_err(|e| e.to_string())?;
    Ok(target)
}

struct Thumbs {
    interval: f64,
    textures: Vec<TextureHandle>,
}

struct Source {
    info: Option<Result<Info, String>>,
    probe: Option<Receiver<Result<Info, String>>>,
    decoders: Vec<Decoder>,
    /// The first moments from each place a sampler starts it at, and when each was last asked for,
    /// in cleanings (`MediaCache::collect`).
    openings: Vec<(Decoder, u64)>,
    spawned: usize,
    last: Option<(Frame, TextureHandle, TextureHandle)>,
    thumbs: Option<Thumbs>,
    thumb_rx: Option<Receiver<(f64, Vec<ColorImage>)>>,
    peaks: Option<Option<std::sync::Arc<Peaks>>>,
    peaks_rx: Option<Receiver<Option<Peaks>>>,
    used: Instant,
}

struct AudioEntry {
    buffer: Option<Result<Arc<AudioBuffer>, String>>,
    rx: Option<Receiver<Result<AudioBuffer, String>>>,
    reversed: Option<Arc<AudioBuffer>>,
    transients: Option<Arc<Vec<f64>>>,
    transients_rx: Option<Receiver<Vec<f64>>>,
    curves: Option<Arc<crate::audio_data::OnsetCurves>>,
    curves_rx: Option<Receiver<crate::audio_data::OnsetCurves>>,
    voice: Option<Arc<crate::syllables::Voice>>,
    voice_rx: Option<Receiver<crate::syllables::Voice>>,
    grid: Option<Option<Arc<crate::audio_data::BeatGrid>>>,
    grid_rx: Option<Receiver<Option<crate::audio_data::BeatGrid>>>,
    melody: Option<Arc<Melody>>,
    melody_rx: Option<Receiver<Melody>>,
    /// The file with other notes, as clips have it: those made last, and one being made.
    retuned: Vec<RetunedEntry>,
    retuned_rx: Option<Receiver<Retuned>>,
    /// The notes of the one made last.
    last: PitchEdits,
}

impl AudioEntry {
    fn new(buffer: Option<Result<Arc<AudioBuffer>, String>>, rx: Option<Receiver<Result<AudioBuffer, String>>>) -> Self {
        Self {
            buffer,
            rx,
            reversed: None,
            transients: None,
            transients_rx: None,
            curves: None,
            curves_rx: None,
            voice: None,
            voice_rx: None,
            grid: None,
            grid_rx: None,
            melody: None,
            melody_rx: None,
            retuned: Vec::new(),
            retuned_rx: None,
            last: PitchEdits::default(),
        }
    }
}

struct RetunedEntry {
    of: Arc<Retuned>,
    reversed: Option<Arc<AudioBuffer>>,
    asked: Instant,
}

impl RetunedEntry {
    /// Whether a clip plays it, or is about to.
    fn played(&self) -> bool {
        self.asked.elapsed() < ABOUT || Arc::strong_count(&self.of.buffer) > 1 || self.reversed.as_ref().is_some_and(|r| Arc::strong_count(r) > 1)
    }
}

fn reversed(buffer: &AudioBuffer) -> AudioBuffer {
    let turned = |v: &[f32]| v.iter().rev().copied().collect::<Vec<f32>>();
    AudioBuffer::bare(buffer.rate, turned(&buffer.left), turned(&buffer.right))
}

/// A file as an instrument plays it: at its own rate (see `audio_file`), what is made of it with it.
struct SampleEntry {
    /// With its halvings once they were asked for and are made.
    sample: Option<Result<Arc<SampleMips>, String>>,
    halved: Asked,
    curves: Option<Arc<crate::audio_data::OnsetCurves>>,
    curves_asked: bool,
    voice: Option<Arc<crate::syllables::Voice>>,
    voice_asked: bool,
    /// Where it was last cut, at what and how sensitively.
    cuts: Option<((Cuts, f32), Arc<Vec<f64>>)>,
    asked: Instant,
}

impl SampleEntry {
    fn new() -> Self {
        Self { sample: None, halved: Asked::No, curves: None, curves_asked: false, voice: None, voice_asked: false, cuts: None, asked: Instant::now() }
    }
}

/// A loop laid out of a sample; None inside where it has no room for one.
struct LoopEntry {
    made: Option<Option<Arc<Loop>>>,
    asked: Instant,
}

#[derive(PartialEq)]
enum Asked {
    No,
    Yes,
    Done,
}

/// What was made of a sample off the main thread.
enum Made {
    Sample(PathBuf, Result<AudioBuffer, String>),
    Halved(PathBuf, SampleMips),
    Curves(PathBuf, crate::audio_data::OnsetCurves),
    Voice(PathBuf, crate::syllables::Voice),
    Loop((PathBuf, LoopAt), Option<Loop>),
}

/// A few threads for what is made of samples, as an instrument can bring hundreds at once: each
/// takes the next of what waits. They end once the cache is gone.
struct Workers {
    jobs: Sender<Box<dyn FnOnce() -> Made + Send>>,
    made: Receiver<Made>,
    /// How many aren't back yet.
    waiting: usize,
}

impl Workers {
    fn new(waker: Waker) -> Self {
        let (jobs, next) = channel::<Box<dyn FnOnce() -> Made + Send>>();
        let next = Arc::new(std::sync::Mutex::new(next));
        let (done, made) = channel();
        let count = std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(1, 6);
        for _ in 0..count {
            let (next, done, waker) = (next.clone(), done.clone(), waker.clone());
            std::thread::spawn(move || {
                loop {
                    let job = next.lock().unwrap_or_else(|e| e.into_inner()).recv();
                    let Ok(job) = job else { break };
                    if done.send(job()).is_err() {
                        break;
                    }
                    waker();
                }
            });
        }
        Self { jobs, made, waiting: 0 }
    }

    fn give(&mut self, job: impl FnOnce() -> Made + Send + 'static) {
        self.waiting += 1;
        let _ = self.jobs.send(Box::new(job));
    }
}

/// While a set of samples loads, what plays them is told of those that came this often at most.
const NEWS: Duration = Duration::from_millis(150);
/// How long a sample nothing plays any more is kept, for what is taken back or put in again.
const SPARED: Duration = Duration::from_secs(60);
/// How long a file with other notes is kept for the clip that asked for it to play it.
const ABOUT: Duration = Duration::from_millis(500);

pub struct MediaCache {
    sources: HashMap<PathBuf, Source>,
    waker: Waker,
    audio: HashMap<PathBuf, AudioEntry>,
    rate: u32,
    generation: u64,
    samples: HashMap<PathBuf, SampleEntry>,
    loops: HashMap<(PathBuf, LoopAt), LoopEntry>,
    workers: Option<Workers>,
    /// Samples came that nothing was told of yet, and when it last was.
    news: bool,
    told: Instant,
    /// How often it was cleaned.
    cleaned: u64,
    flows: HashMap<PathBuf, Result<Result<PathBuf, String>, FlowJob>>,
    pub ofx: crate::ofx::Rack,
    /// The GPU compositor the preview draws with; None until the app hands over its GPU device.
    pub screen: Option<crate::compositor::Screen>,
    /// What the Audio modulators and Visualizers hear, for the picture that moves with it.
    pub heard: crate::audio::standing::Listening,
    pub captures: crate::screen::Captures,
    /// The tracks whose masks are being given other tracks' pictures right now, so one masked by a
    /// track it masks itself ends there.
    pub matting: Vec<crate::model::Uid>,
    live: bool,
}

fn extract_thumbs(path: PathBuf, info: Info) -> (f64, Vec<ColorImage>) {
    let count = (info.duration / 1.0).clamp(1.0, 120.0).round();
    let interval = (info.duration / count).max(0.04);
    let th = THUMB_HEIGHT;
    let tw = ((th as f32 * info.aspect()).round() as u32).max(2) & !1;
    let mut command = crate::platform::command("ffmpeg");
    command.args(["-v", "error", "-nostdin"]);
    if crate::ffmpeg::input(&mut command, &path).is_err() {
        return (interval, Vec::new());
    }
    let Ok(mut child) = command
        .args([
            "-an",
            "-vf",
            &format!("fps=1/{interval:.4},scale={tw}:{th}"),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return (interval, Vec::new());
    };
    let mut images = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let mut buf = vec![0u8; (tw * th * 4) as usize];
        while out.read_exact(&mut buf).is_ok() {
            images.push(ColorImage::from_rgba_unmultiplied([tw as usize, th as usize], &buf));
        }
    }
    let _ = child.wait();
    (interval, images)
}

impl MediaCache {
    pub fn new(waker: Waker) -> Self {
        Self {
            sources: HashMap::new(),
            ofx: crate::ofx::Rack::new(waker.clone()),
            screen: None,
            matting: Vec::new(),
            waker,
            audio: HashMap::new(),
            rate: 48000,
            generation: 0,
            samples: HashMap::new(),
            loops: HashMap::new(),
            workers: None,
            news: false,
            told: Instant::now(),
            cleaned: 0,
            flows: HashMap::new(),
            heard: Default::default(),
            captures: Default::default(),
            live: false,
        }
    }

    /// Has the app draw again, for what is worked out beside it.
    pub fn waker(&self) -> Waker {
        self.waker.clone()
    }

    fn source(&mut self, path: &Path) -> &mut Source {
        let waker = self.waker.clone();
        let source = self.sources.entry(path.to_path_buf()).or_insert_with(|| {
            let (tx, rx) = channel();
            let p = path.to_path_buf();
            std::thread::spawn(move || {
                let _ = tx.send(probe(&p));
                waker();
            });
            Source {
                info: None,
                probe: Some(rx),
                decoders: Vec::new(),
                openings: Vec::new(),
                spawned: 0,
                last: None,
                thumbs: None,
                thumb_rx: None,
                peaks: None,
                peaks_rx: None,
                used: Instant::now(),
            }
        });
        source.used = Instant::now();
        if let Some(rx) = &source.probe
            && let Ok(info) = rx.try_recv()
        {
            source.info = Some(info);
            source.probe = None;
        }
        source
    }

    pub fn info(&mut self, path: &Path) -> Option<Info> {
        self.source(path).info.clone()?.ok()
    }

    pub fn error(&mut self, path: &Path) -> Option<String> {
        self.source(path).info.clone()?.err()
    }

    pub fn info_blocking(&mut self, path: &Path) -> Option<Info> {
        let source = self.source(path);
        if source.info.is_none() {
            source.info = Some(probe(path));
            source.probe = None;
        }
        source.info.clone()?.ok()
    }

    pub fn flow(&mut self, path: &Path) -> Flow {
        if let Some(Err(job)) = self.flows.get(path) {
            match job.rx.try_recv() {
                Ok(result) => {
                    self.flows.insert(path.to_path_buf(), Ok(result));
                }
                Err(_) => {
                    return Flow::Rendering(f32::from_bits(job.progress.load(std::sync::atomic::Ordering::Relaxed)));
                }
            }
        }
        match self.flows.get(path) {
            Some(Ok(Ok(p))) => return Flow::Ready(p.clone()),
            Some(Ok(Err(e))) => return Flow::Failed(e.clone()),
            _ => {}
        }
        let Some(info) = self.info(path) else { return Flow::Rendering(0.0) };
        if !info.has_video {
            return Flow::Failed("no video stream".into());
        }
        let Some(target) = flow_cache_path(path, &info) else {
            return Flow::Failed("no cache directory".into());
        };
        if target.is_file() {
            self.flows.insert(path.to_path_buf(), Ok(Ok(target.clone())));
            return Flow::Ready(target);
        }
        let progress = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (tx, rx) = channel();
        let (source, waker, p) = (path.to_path_buf(), self.waker.clone(), progress.clone());
        std::thread::spawn(move || {
            let _ = tx.send(render_flow(source, target, info, p));
            waker();
        });
        self.flows.insert(path.to_path_buf(), Err(FlowJob { progress, rx }));
        Flow::Rendering(0.0)
    }

    pub fn set_live(&mut self, live: bool) {
        self.live = live;
    }

    pub fn live(&self) -> bool {
        self.live
    }

    pub fn frame(&mut self, ctx: &egui::Context, path: &Path, time: f64) -> Option<Frame> {
        self.frame_toward(ctx, path, time, false)
    }

    pub fn frame_toward(&mut self, ctx: &egui::Context, path: &Path, time: f64, reversed: bool) -> Option<Frame> {
        self.frame_beside(ctx, path, time, reversed, None)
    }

    pub fn frame_beside(&mut self, ctx: &egui::Context, path: &Path, time: f64, reversed: bool, other: Option<&Frame>) -> Option<Frame> {
        let taken = other.map(|f| f.decoder);
        let waker = self.waker.clone();
        let live = self.live;
        let source = self.source(path);
        let info = source.info.clone()?.ok()?;
        if !info.has_video {
            return None;
        }
        let fps = info.fps;
        let time = time.clamp(0.0, (info.duration - 1.0 / fps).max(0.0));
        let now = Instant::now();
        let align = |t: f64| ((t * fps) + 1e-6).floor() / fps;
        let found = source.decoders.iter().position(|d| d.covers(time)).or_else(|| if reversed { None } else { Self::closest(source, time, taken) });
        let index = match found {
            Some(i) => i,
            None => {
                let backwards = reversed || source.decoders.iter().filter(|d| d.screen.is_some() && Some(d.id) != taken).any(|d| {
                    let lo = d.lowest();
                    time < lo - 0.5 / fps && lo - time < REVERSE_WINDOW + 0.5
                });
                if backwards {
                    let end = align(time);
                    Self::add_decoder(source, path, &info, align((end - REVERSE_WINDOW).max(0.0)), Some(end), now, waker.clone())?
                } else {
                    Self::add_decoder(source, path, &info, align(time), None, now, waker.clone())?
                }
            }
        };
        let shown = source.decoders[index].frame(ctx, path, &info, time, live, now);
        for d in source.decoders.iter_mut() {
            d.fill();
        }
        if source.decoders[index].reverse_end.is_some() {
            let start = source.decoders[index].stream.start;
            let end = start - 1.0 / fps;
            if start > 1e-6 && !source.decoders.iter().any(|d| d.covers(end)) {
                Self::add_decoder(source, path, &info, align((end - REVERSE_WINDOW).max(0.0)), Some(end), now - Duration::from_millis(1), waker);
            }
        }
        match shown {
            Some(frame) => {
                if let Some(screen) = &source.decoders[index].screen {
                    source.last = Some((frame.clone(), screen.older.clone(), screen.newer.clone()));
                }
                Some(frame)
            }
            None => source.last.as_ref().map(|l| l.0.clone()),
        }
    }

    /// Keeps the first pictures of the film at `path` from `start` on ready, for as long as this is
    /// asked for before each cleaning.
    pub fn stand_by(&mut self, path: &Path, start: f64) {
        let waker = self.waker.clone();
        let cleaned = self.cleaned;
        let Some(info) = self.info(path).filter(|i| i.has_video) else { return };
        let last = (info.duration - 1.0 / info.fps).max(0.0);
        let align = |t: f64| ((t.clamp(0.0, last) * info.fps) + 1e-6).floor() / info.fps;
        let (start, end) = (align(start), align(start + OPENING));
        let source = self.source(path);
        if let Some((opening, asked)) = source.openings.iter_mut().find(|(d, _)| (d.stream.start - start).abs() < 1e-6) {
            opening.fill();
            *asked = cleaned;
            return;
        }
        let openings = || self.sources.values().flat_map(|s| s.openings.iter().map(move |(d, _)| (s, d)));
        let bytes = |info: &Info| {
            let (w, h) = info.decode_size();
            (w * h * 4) as usize * ((OPENING * info.fps) as usize + 1)
        };
        let kept: usize = openings().filter_map(|(s, _)| Some(bytes(s.info.as_ref()?.as_ref().ok()?))).sum();
        let reading = openings().filter(|(_, d)| d.reverse_end.is_some_and(|end| !d.reached(end))).count();
        if kept + bytes(&info) > OPENINGS || reading >= OPENING_AT_ONCE {
            return;
        }
        let source = self.source(path);
        if let Some(opening) = Decoder::spawn(source, path, &info, start, Some(end), Instant::now(), waker) {
            source.openings.push((opening, cleaned));
        }
    }

    /// The picture at `time` of a film played as a sample, which may be struck again any moment.
    pub fn film_frame(&mut self, ctx: &egui::Context, path: &Path, time: f64) -> Option<Frame> {
        let live = self.live;
        let source = self.source(path);
        if let Some(Ok(info)) = source.info.clone()
            && let Some((opening, _)) = source.openings.iter_mut().find(|(d, _)| d.covers(time))
            && let Some(frame) = opening.frame(ctx, path, &info, time, live, Instant::now())
        {
            let after = opening.reverse_end.map_or(time, |end| end + 1.0 / info.fps);
            if live && after < info.duration - 0.5 / info.fps {
                self.prefetch(path, after, false);
            }
            return Some(frame);
        }
        self.frame(ctx, path, time)
    }

    /// What an instrument plays of `media`: a film at its own rate, a long silence if it has no sound.
    pub fn played(&mut self, media: &crate::model::MediaRef) -> Option<Arc<AudioBuffer>> {
        let path = media.path.as_deref()?;
        if media.is_film() { self.sample(path).map(|s| s.buffer().clone()) } else { self.audio(path) }
    }

    /// Why it can't be played.
    pub fn played_error(&mut self, media: &crate::model::MediaRef) -> Option<String> {
        let path = media.path.as_deref()?;
        if media.is_film() { self.sample_error(path) } else { self.audio_error(path) }
    }

    fn closest(source: &Source, time: f64, taken: Option<usize>) -> Option<usize> {
        source
            .decoders
            .iter()
            .enumerate()
            .filter(|(_, d)| Some(d.id) != taken && d.accepts(time))
            .min_by(|a, b| {
                let gap = |d: &Decoder| (time - d.stream.current.unwrap_or(d.stream.start)).abs();
                gap(a.1).total_cmp(&gap(b.1))
            })
            .map(|(i, _)| i)
    }

    pub fn prefetch(&mut self, path: &Path, time: f64, reversed: bool) {
        let waker = self.waker.clone();
        let source = self.source(path);
        let Some(Ok(info)) = source.info.clone() else { return };
        if !info.has_video {
            return;
        }
        let fps = info.fps;
        let time = time.clamp(0.0, (info.duration - 1.0 / fps).max(0.0));
        let align = |t: f64| ((t * fps) + 1e-6).floor() / fps;
        let ready = source.decoders.iter().any(|d| {
            d.covers(time) || (!reversed && d.accepts(time) && (time - d.stream.current.unwrap_or(d.stream.start)).abs() < 0.1)
        });
        if ready {
            return;
        }
        let now = Instant::now();
        if reversed {
            let end = align(time);
            Self::add_decoder(source, path, &info, align((end - REVERSE_WINDOW).max(0.0)), Some(end), now, waker);
        } else {
            Self::add_decoder(source, path, &info, align(time), None, now, waker);
        }
    }

    fn add_decoder(source: &mut Source, path: &Path, info: &Info, start: f64, reverse_end: Option<f64>, now: Instant, waker: Waker) -> Option<usize> {
        let decoder = Decoder::spawn(source, path, info, start, reverse_end, now, waker)?;
        if source.decoders.len() < MAX_STREAMS {
            source.decoders.push(decoder);
            return Some(source.decoders.len() - 1);
        }
        let (i, _) = source.decoders.iter().enumerate().min_by_key(|(_, d)| d.used)?;
        source.decoders[i] = decoder;
        Some(i)
    }

    pub fn thumbnails(&mut self, ctx: &egui::Context, path: &Path) -> Option<(Vec<TextureId>, f64, f32)> {
        let waker = self.waker.clone();
        let source = self.source(path);
        let info = source.info.clone()?.ok()?;
        if !info.has_video {
            return None;
        }
        if source.thumbs.is_none() && source.thumb_rx.is_none() {
            let (tx, rx) = channel();
            let p = path.to_path_buf();
            std::thread::spawn(move || {
                let _ = tx.send(extract_thumbs(p, info));
                waker();
            });
            source.thumb_rx = Some(rx);
        }
        if let Some(rx) = &source.thumb_rx
            && let Ok((interval, images)) = rx.try_recv()
        {
            let textures = images
                .into_iter()
                .enumerate()
                .map(|(i, img)| ctx.load_texture(format!("thumb:{}:{i}", path.display()), img, TextureOptions::LINEAR))
                .collect();
            source.thumbs = Some(Thumbs { interval, textures });
            source.thumb_rx = None;
        }
        let thumbs = source.thumbs.as_ref()?;
        Some((thumbs.textures.iter().map(|t| t.id()).collect(), thumbs.interval, info.aspect()))
    }

    pub fn peaks(&mut self, path: &Path) -> Option<std::sync::Arc<Peaks>> {
        let waker = self.waker.clone();
        let source = self.source(path);
        let info = source.info.clone()?.ok()?;
        if !info.has_audio {
            return None;
        }
        if source.peaks.is_none() && source.peaks_rx.is_none() {
            let (tx, rx) = channel();
            let p = path.to_path_buf();
            let duration = info.duration;
            std::thread::spawn(move || {
                let _ = tx.send(extract_peaks(&p, duration));
                waker();
            });
            source.peaks_rx = Some(rx);
        }
        if let Some(rx) = &source.peaks_rx
            && let Ok(peaks) = rx.try_recv()
        {
            source.peaks = Some(peaks.map(std::sync::Arc::new));
            source.peaks_rx = None;
        }
        source.peaks.clone().flatten()
    }

    pub fn set_rate(&mut self, rate: u32) {
        if rate != self.rate && rate > 0 {
            self.rate = rate;
            self.audio.clear();
            self.generation += 1;
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn poll_audio(&mut self) {
        let mut done = false;
        for entry in self.audio.values_mut() {
            if let Some(rx) = &entry.rx
                && let Ok(result) = rx.try_recv()
            {
                entry.buffer = Some(result.map(Arc::new));
                entry.reversed = None;
                entry.rx = None;
                done = true;
            }
            if let Some(rx) = &entry.transients_rx
                && let Ok(t) = rx.try_recv()
            {
                entry.transients = Some(Arc::new(t));
                entry.transients_rx = None;
                done = true;
            }
            if let Some(rx) = &entry.voice_rx
                && let Ok(voice) = rx.try_recv()
            {
                entry.voice = Some(Arc::new(voice));
                entry.voice_rx = None;
                done = true;
            }
            if let Some(rx) = &entry.curves_rx
                && let Ok(c) = rx.try_recv()
            {
                entry.curves = Some(Arc::new(c));
                entry.curves_rx = None;
                done = true;
            }
            if let Some(rx) = &entry.grid_rx
                && let Ok(g) = rx.try_recv()
            {
                entry.grid = Some(g.map(Arc::new));
                entry.grid_rx = None;
                done = true;
            }
            if let Some(rx) = &entry.melody_rx
                && let Ok(melody) = rx.try_recv()
            {
                entry.melody = Some(Arc::new(melody));
                entry.melody_rx = None;
                done = true;
            }
            if let Some(rx) = &entry.retuned_rx {
                match rx.try_recv() {
                    Ok(made) => {
                        // Those no clip plays any more go; the last stays for what is taken back.
                        entry.retuned.retain(|r| r.played() || r.of.edits == entry.last);
                        entry.last = made.edits.clone();
                        entry.retuned.push(RetunedEntry { of: Arc::new(made), reversed: None, asked: Instant::now() });
                        entry.retuned_rx = None;
                        done = true;
                    }
                    Err(TryRecvError::Disconnected) => entry.retuned_rx = None,
                    Err(TryRecvError::Empty) => {}
                }
            }
        }
        self.poll_samples();
        if self.news && (self.told.elapsed() > NEWS || self.workers.as_ref().is_none_or(|w| w.waiting == 0)) {
            (self.news, self.told, done) = (false, Instant::now(), true);
        }
        if done {
            self.generation += 1;
        }
    }

    fn poll_samples(&mut self) {
        let Some(workers) = &mut self.workers else { return };
        while let Ok(made) = workers.made.try_recv() {
            workers.waiting -= 1;
            self.news = true;
            // What was forgotten while it was made is not wanted any more.
            match made {
                Made::Sample(path, sample) => {
                    if let Some(entry) = self.samples.get_mut(&path) {
                        entry.sample = Some(sample.map(|b| Arc::new(SampleMips::whole(&Arc::new(b)))));
                    }
                }
                Made::Halved(path, mips) => {
                    if let Some(entry) = self.samples.get_mut(&path) {
                        (entry.sample, entry.halved) = (Some(Ok(Arc::new(mips))), Asked::Done);
                    }
                }
                Made::Curves(path, curves) => {
                    if let Some(entry) = self.samples.get_mut(&path) {
                        entry.curves = Some(Arc::new(curves));
                    }
                }
                Made::Voice(path, voice) => {
                    if let Some(entry) = self.samples.get_mut(&path) {
                        entry.voice = Some(Arc::new(voice));
                    }
                }
                Made::Loop(key, made) => {
                    if let Some(entry) = self.loops.get_mut(&key) {
                        entry.made = Some(made.map(Arc::new));
                    }
                }
            }
        }
    }

    fn give(&mut self, job: impl FnOnce() -> Made + Send + 'static) {
        let waker = self.waker.clone();
        self.workers.get_or_insert_with(|| Workers::new(waker)).give(job);
    }

    /// The file at `path` as an instrument plays it, at its own rate; None until it is read, which
    /// asking for it starts, or when it can't be (`sample_error`).
    pub fn sample(&mut self, path: &Path) -> Option<Arc<SampleMips>> {
        if !self.samples.contains_key(path) {
            self.samples.insert(path.to_path_buf(), SampleEntry::new());
            let path = path.to_path_buf();
            self.give(move || {
                let read = crate::audio_file::read(&path);
                Made::Sample(path, read)
            });
        }
        let entry = self.samples.get_mut(path)?;
        entry.asked = Instant::now();
        entry.sample.clone()?.ok()
    }

    pub fn sample_error(&self, path: &Path) -> Option<String> {
        self.samples.get(path)?.sample.clone()?.err()
    }

    /// `sample` with its halvings, for playing it much higher than it was recorded.
    pub fn halved(&mut self, path: &Path) -> Option<Arc<SampleMips>> {
        let sample = self.sample(path)?;
        let entry = self.samples.get_mut(path)?;
        if entry.halved == Asked::Done {
            return Some(sample);
        }
        if entry.halved == Asked::No {
            entry.halved = Asked::Yes;
            let (path, buffer) = (path.to_path_buf(), sample.buffer().clone());
            self.give(move || Made::Halved(path, SampleMips::build(&buffer)));
        }
        None
    }

    /// The loop of the sample at `path` laid out to be played (none inside, where it has no room for
    /// it); None until that is made. Of one sample they are made one at a time, so one being dragged
    /// is made where it was last.
    pub fn looped(&mut self, path: &Path, at: LoopAt) -> Option<Option<Arc<Loop>>> {
        let sample = self.sample(path)?;
        let key = (path.to_path_buf(), at);
        if let Some(entry) = self.loops.get_mut(&key) {
            entry.asked = Instant::now();
            return entry.made.clone();
        }
        if self.loops.iter().any(|((p, _), entry)| p == path && entry.made.is_none()) {
            return None;
        }
        self.loops.insert(key.clone(), LoopEntry { made: None, asked: Instant::now() });
        let buffer = sample.buffer().clone();
        self.give(move || Made::Loop(key, Loop::build(&buffer, at)));
        None
    }

    /// Where to cut the sample at `path` before each hit, or each syllable sung, in seconds, those as faint
    /// as `sensitivity` (0 to 1) has them; None until it has been listened to.
    pub fn cuts(&mut self, path: &Path, at: Cuts, sensitivity: f32) -> Option<Arc<Vec<f64>>> {
        let sample = self.sample(path)?;
        let entry = self.samples.get_mut(path)?;
        let sung = at == Cuts::Syllables;
        let asked = if sung { &mut entry.voice_asked } else { &mut entry.curves_asked };
        if !std::mem::replace(asked, true) {
            let (path, buffer) = (path.to_path_buf(), sample.buffer().clone());
            self.give(move || if sung { Made::Voice(path, crate::syllables::listen(&buffer)) } else { Made::Curves(path, crate::audio_data::onset_curves(&buffer)) });
            return None;
        }
        if entry.cuts.as_ref().is_none_or(|(of, _)| *of != (at, sensitivity)) {
            let cuts = if sung {
                entry.voice.as_ref()?.cuts(sensitivity, crate::syllables::MIN_GAP)
            } else {
                let hits = crate::audio_data::pick_onsets(entry.curves.as_ref()?, sample.buffer(), crate::audio_data::Band::Full, sensitivity, 0.03);
                hits.into_iter().map(|at| crate::audio_data::before_onset(sample.buffer(), at)).collect()
            };
            entry.cuts = Some(((at, sensitivity), Arc::new(cuts)));
        }
        entry.cuts.as_ref().map(|(_, cuts)| cuts.clone())
    }

    /// Puts `buffer` in as the sample of `path`, as if read from there.
    #[cfg(test)]
    pub fn insert_sample(&mut self, path: &Path, buffer: AudioBuffer) {
        let sample = Some(Ok(Arc::new(SampleMips::build(&Arc::new(buffer)))));
        self.samples.insert(path.to_path_buf(), SampleEntry { sample, halved: Asked::Done, ..SampleEntry::new() });
        self.generation += 1;
    }

    fn audio_entry(&mut self, path: &Path) -> &mut AudioEntry {
        let rate = self.rate;
        let waker = self.waker.clone();
        self.audio.entry(path.to_path_buf()).or_insert_with(|| {
            let (tx, rx) = channel();
            let p = path.to_path_buf();
            std::thread::spawn(move || {
                let _ = tx.send(crate::audio_data::decode(&p, rate));
                waker();
            });
            AudioEntry::new(None, Some(rx))
        })
    }

    pub fn audio(&mut self, path: &Path) -> Option<Arc<AudioBuffer>> {
        self.audio_entry(path).buffer.clone()?.ok()
    }

    pub fn audio_reversed(&mut self, path: &Path) -> Option<Arc<AudioBuffer>> {
        let buffer = self.audio(path)?;
        let entry = self.audio_entry(path);
        if entry.reversed.is_none() {
            entry.reversed = Some(Arc::new(reversed(&buffer)));
        }
        entry.reversed.clone()
    }

    pub fn audio_error(&mut self, path: &Path) -> Option<String> {
        self.audio_entry(path).buffer.clone()?.err()
    }

    pub fn onset_curves(&mut self, path: &Path) -> Option<Arc<crate::audio_data::OnsetCurves>> {
        let waker = self.waker.clone();
        let buffer = self.audio(path)?;
        let entry = self.audio_entry(path);
        if entry.curves.is_none() && entry.curves_rx.is_none() {
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let _ = tx.send(crate::audio_data::onset_curves(&buffer));
                waker();
            });
            entry.curves_rx = Some(rx);
        }
        entry.curves.clone()
    }

    /// The voice in the file at `path`, to pick its syllables from; None until it has been listened to.
    pub fn voice(&mut self, path: &Path) -> Option<Arc<crate::syllables::Voice>> {
        let waker = self.waker.clone();
        let buffer = self.audio(path)?;
        let entry = self.audio_entry(path);
        if entry.voice.is_none() && entry.voice_rx.is_none() {
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let _ = tx.send(crate::syllables::listen(&buffer));
                waker();
            });
            entry.voice_rx = Some(rx);
        }
        entry.voice.clone()
    }

    pub fn transients(&mut self, path: &Path) -> Option<Arc<Vec<f64>>> {
        let waker = self.waker.clone();
        let buffer = self.audio(path)?;
        let entry = self.audio_entry(path);
        if entry.transients.is_none() && entry.transients_rx.is_none() {
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let _ = tx.send(crate::audio_data::transients(&buffer));
                waker();
            });
            entry.transients_rx = Some(rx);
        }
        entry.transients.clone()
    }

    /// What is sung or played in the file at `path`, one note at a time; None until it has been
    /// listened to, which asking for it starts.
    pub fn melody(&mut self, path: &Path) -> Option<Arc<Melody>> {
        let waker = self.waker.clone();
        let buffer = self.audio(path)?;
        let entry = self.audio_entry(path);
        if entry.melody.is_none() && entry.melody_rx.is_none() {
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let _ = tx.send(crate::audio::melody::find(&buffer));
                waker();
            });
            entry.melody_rx = Some(rx);
        }
        entry.melody.clone()
    }

    /// The file at `path` with the notes of `edits`, as a clip plays it: the very file where they
    /// change nothing. Until it is made, which asking for it starts, that of those made whose notes
    /// are nearest. One is made at a time, so the notes being dragged are made where they were last.
    pub fn retuned(&mut self, path: &Path, edits: &PitchEdits) -> Option<Arc<AudioBuffer>> {
        match self.retune(path, edits) {
            Some(i) => Some(self.audio_entry(path).retuned[i].of.buffer.clone()),
            None => self.audio(path),
        }
    }

    pub fn retuned_reversed(&mut self, path: &Path, edits: &PitchEdits) -> Option<Arc<AudioBuffer>> {
        match self.retune(path, edits) {
            Some(i) => {
                let entry = &mut self.audio_entry(path).retuned[i];
                Some(entry.reversed.get_or_insert_with(|| Arc::new(reversed(&entry.of.buffer))).clone())
            }
            None => self.audio_reversed(path),
        }
    }

    /// Whether the file at `path` with the notes of `edits` is still being made.
    pub fn retuning(&mut self, path: &Path, edits: &PitchEdits) -> bool {
        if edits.silent() || self.audio(path).is_none() {
            return false;
        }
        self.retune(path, edits).is_none_or(|i| self.audio_entry(path).retuned[i].of.edits != *edits)
    }

    /// Which of those made is nearest to `edits`, none for the file itself; has it made if it isn't.
    fn retune(&mut self, path: &Path, edits: &PitchEdits) -> Option<usize> {
        if edits.silent() {
            return None;
        }
        let (source, melody) = (self.audio(path)?, self.melody(path));
        let waker = self.waker.clone();
        let entry = self.audio_entry(path);
        if let Some(i) = entry.retuned.iter().position(|r| r.of.edits == *edits) {
            entry.retuned[i].asked = Instant::now();
            return Some(i);
        }
        let far = |i: &usize| entry.retuned[*i].of.edits.from(edits);
        let nearest = (0..entry.retuned.len()).min_by(|a, b| far(a).total_cmp(&far(b)));
        if let Some(melody) = melody
            && entry.retuned_rx.is_none()
        {
            let (tx, rx) = channel();
            let (edits, before) = (edits.clone(), nearest.map(|i| entry.retuned[i].of.clone()));
            std::thread::spawn(move || {
                let made = crate::audio::retune::render(&source, &melody, &edits, before.as_deref());
                // Let go of here, where it takes no one's time.
                drop((source, before));
                let _ = tx.send(made);
                waker();
            });
            entry.retuned_rx = Some(rx);
        }
        nearest.filter(|i| far(i) <= PitchEdits::default().from(edits))
    }

    pub fn beat_grid(&mut self, path: &Path) -> Option<Option<Arc<crate::audio_data::BeatGrid>>> {
        let waker = self.waker.clone();
        if self.audio_error(path).is_some() {
            return Some(None);
        }
        let buffer = self.audio(path)?;
        let entry = self.audio_entry(path);
        if let Some(rx) = &entry.grid_rx
            && let Ok(g) = rx.try_recv()
        {
            entry.grid = Some(g.map(Arc::new));
            entry.grid_rx = None;
        }
        if entry.grid.is_none() && entry.grid_rx.is_none() {
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let _ = tx.send(crate::audio_data::beat_grid(&buffer));
                waker();
            });
            entry.grid_rx = Some(rx);
        }
        entry.grid.clone()
    }

    /// Puts `buffer` in as the audio of `path`, until it is forgotten: a recording being written,
    /// drawn from its outline.
    pub fn insert_audio(&mut self, path: &Path, buffer: AudioBuffer) {
        self.audio.insert(path.to_path_buf(), AudioEntry::new(Some(Ok(Arc::new(buffer))), None));
        self.generation += 1;
    }

    /// Lets go of the sound at `path` unless something plays it: it was only listened to in passing.
    pub fn spare(&mut self, path: &Path) {
        let unused = |entry: &mut AudioEntry| entry.retuned.is_empty() && entry.buffer.as_ref().is_none_or(|b| b.as_ref().is_ok_and(|b| Arc::strong_count(b) == 1));
        if self.audio.get_mut(path).is_some_and(unused) {
            self.audio.remove(path);
        }
    }

    /// Lets go of what is known of the audio at `path`, so it is read from its file again.
    pub fn forget(&mut self, path: &Path) {
        self.audio.remove(path);
        self.sources.remove(path);
        self.samples.remove(path);
        self.loops.retain(|(p, _), _| p != path);
        self.generation += 1;
    }

    pub fn collect(&mut self) {
        let now = Instant::now();
        self.cleaned += 1;
        for source in self.sources.values_mut() {
            source.openings.retain(|(_, asked)| asked + 2 >= self.cleaned);
            source.decoders.retain(|d| now.duration_since(d.used) < Duration::from_secs(3));
        }
        if self.samples.is_empty() {
            return;
        }
        crate::audio::sampler::let_go();
        let played = |sample: &Arc<SampleMips>| Arc::strong_count(sample) > 1 || Arc::strong_count(sample.buffer()) > 1;
        self.loops.retain(|_, entry| now.duration_since(entry.asked) < Duration::from_secs(5) || entry.made.as_ref().is_none_or(|made| made.as_ref().is_some_and(|m| Arc::strong_count(m) > 1)));
        self.samples.retain(|_, entry| now.duration_since(entry.asked) < SPARED || entry.sample.as_ref().is_none_or(|s| s.as_ref().is_ok_and(played)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_files_get_finer_peaks() {
        assert_eq!(peak_bucket(300.0), 480, "a song: 100 peaks a second");
        assert_eq!(peak_bucket(2.0), 23, "a one-shot: about 2000 a second, 4096 across it");
        assert_eq!(peak_bucket(0.05), 8, "never finer than 8 samples a peak");
        assert_eq!(peak_bucket(0.0), 480, "an unknown length gets the plain rate");
    }

    #[test]
    fn the_cover_of_an_album_is_no_video() {
        let flac = "codec_type=audio\nr_frame_rate=0/0\nDISPOSITION:attached_pic=0\ncodec_type=video\nwidth=1280\nheight=1280\nr_frame_rate=90000/1\nDISPOSITION:attached_pic=1\nduration=188.089909\n";
        let info = probed(flac);
        assert!(info.has_audio && !info.has_video && info.width == 0, "{info:?}");
        assert!((info.duration - 188.089909).abs() < 1e-9);
        let film = "codec_type=video\nwidth=320\nheight=240\nr_frame_rate=25/1\nDISPOSITION:attached_pic=0\ncodec_type=audio\nr_frame_rate=0/0\nDISPOSITION:attached_pic=0\nduration=2.0\n";
        let info = probed(film);
        assert!(info.has_video && info.has_audio && (info.width, info.height) == (320, 240) && info.fps == 25.0, "{info:?}");
    }

    fn clip(dir: &Path, name: &str, fps: u32, seconds: f32) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(name);
        let ok = crate::platform::command("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", &format!("testsrc2=duration={seconds}:size=160x90:rate={fps}")])
            .args(crate::ffmpeg::h264(20, "veryfast", crate::ffmpeg::Picture { width: 160, height: 90, fps: fps as f64 }))
            .arg(&path)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        path
    }

    fn wait<T>(mut f: impl FnMut() -> Option<T>) -> T {
        for _ in 0..600 {
            if let Some(v) = f() {
                return v;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out")
    }

    #[test]
    #[ignore]
    fn blend_returns_bracketing_frames() {
        let dir = std::env::temp_dir().join(format!("mms-frames-{}", std::process::id()));
        let path = clip(&dir, "ten.mp4", 10, 2.0);
        let ctx = egui::Context::default();
        let mut cache = MediaCache::new(std::sync::Arc::new(|| {}));
        wait(|| cache.info(&path));
        let frame = wait(|| cache.frame(&ctx, &path, 0.25).filter(|f| f.older != f.newer));
        assert!((frame.mix - 0.5).abs() < 0.05, "mix {}", frame.mix);
        let exact = wait(|| cache.frame(&ctx, &path, 0.3));
        assert!(exact.mix > 0.95, "mix {}", exact.mix);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[ignore]
    fn stepping_backwards_plays_the_right_frames_from_a_few_streams() {
        let dir = std::env::temp_dir().join(format!("mms-reverse-{}", std::process::id()));
        let path = clip(&dir, "ten.mp4", 10, 3.0);
        let ctx = egui::Context::default();
        let times: Vec<f64> = (5..=25).rev().map(|k| k as f64 / 10.0).collect();
        let expected: Vec<Arc<Vec<u8>>> = times
            .iter()
            .map(|t| {
                let mut fresh = MediaCache::new(std::sync::Arc::new(|| {}));
                wait(|| fresh.info(&path));
                wait(|| fresh.frame(&ctx, &path, *t).filter(|f| f.mix > 0.95)).pixels
            })
            .collect();
        let mut cache = MediaCache::new(std::sync::Arc::new(|| {}));
        wait(|| cache.info(&path));
        for (t, want) in times.iter().zip(&expected) {
            wait(|| cache.frame(&ctx, &path, *t).filter(|f| f.pixels == *want));
        }
        let spawned = cache.sources.get(&path).unwrap().spawned;
        assert!(spawned <= 7, "spawned {spawned} streams for 2 seconds backwards");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn reference(path: &Path, ctx: &egui::Context, count: usize) -> Vec<Arc<Vec<u8>>> {
        (0..count)
            .map(|k| {
                let mut fresh = MediaCache::new(std::sync::Arc::new(|| {}));
                wait(|| fresh.info(path));
                wait(|| fresh.frame(ctx, path, k as f64 / 10.0)).pixels
            })
            .collect()
    }

    #[test]
    #[ignore]
    fn reverse_playback_never_jumps_forward() {
        let dir = std::env::temp_dir().join(format!("mms-reverse-play-{}", std::process::id()));
        let path = clip(&dir, "ten.mp4", 10, 4.0);
        let ctx = egui::Context::default();
        let frames = reference(&path, &ctx, 40);
        let index_of = |p: &Arc<Vec<u8>>| frames.iter().position(|f| f == p);
        for hinted in [false, true] {
            let mut cache = MediaCache::new(std::sync::Arc::new(|| {}));
            cache.set_live(true);
            wait(|| cache.info(&path));
            wait(|| cache.frame(&ctx, &path, 3.9).filter(|f| index_of(&f.pixels) == Some(39)));
            let mut previous = 39;
            let (mut exact, mut total, mut lag) = (0, 0, 0usize);
            let started = Instant::now();
            loop {
                let t = 3.9 - started.elapsed().as_secs_f64();
                if t < 0.2 {
                    break;
                }
                if let Some(f) = cache.frame_toward(&ctx, &path, t, hinted) {
                    let k = index_of(&f.pixels).expect("a real frame");
                    assert!(k <= previous, "jumped forward from frame {previous} to {k} at {t:.2}");
                    let want = ((t * 10.0) + 1e-6).floor() as usize;
                    if t < 3.5 {
                        total += 1;
                        if k == want || k == want + 1 {
                            exact += 1;
                        }
                        lag = lag.max(k.saturating_sub(want + 1));
                    }
                    previous = k;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            assert!(previous <= 3, "stalled at frame {previous}");
            assert!(exact * 20 > total * 19 && lag <= 1, "hinted={hinted}: only {exact} of {total} exact, lagged up to {lag} frames");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn play_across_reversed_part(prefetch: bool) -> usize {
        let dir = std::env::temp_dir().join(format!("mms-boundary-{}-{prefetch}", std::process::id()));
        let path = clip(&dir, "ten.mp4", 10, 4.0);
        let ctx = egui::Context::default();
        let frames = reference(&path, &ctx, 40);
        let index_of = |p: &Arc<Vec<u8>>| frames.iter().position(|f| f == p);
        let mut model = crate::model::Clip::new(crate::model::Uid(1), "v".into(), crate::model::ClipKind::Video, 0.0, 3.5);
        if let crate::model::ClipContent::Video(m) = &mut model.content {
            m.slices.reverse(1.0, 2.5, (0.0, 8.0));
        }
        let crate::model::ClipContent::Video(m) = model.content.clone() else { unreachable!() };
        let mut cache = MediaCache::new(std::sync::Arc::new(|| {}));
        cache.set_live(true);
        wait(|| cache.info(&path));
        wait(|| cache.frame(&ctx, &path, 0.0).filter(|f| index_of(&f.pixels) == Some(0)));
        let started = Instant::now();
        let mut late = 0;
        loop {
            let t = started.elapsed().as_secs_f64();
            if t > 3.3 {
                break;
            }
            let c = model.content_at(t);
            let (source, reversed) = (m.source_at(m.slices.play(c).unwrap(), 1.0), m.slices.reversed_at(c));
            if prefetch && let Some((next, reversed)) = model.next_start(t, 1.0) {
                cache.prefetch(&path, m.source_at(next, 1.0), reversed);
            }
            if let Some(f) = cache.frame_toward(&ctx, &path, source, reversed) {
                let k = index_of(&f.pixels).expect("a real frame") as i64;
                let want = ((source * 10.0) + 1e-6).floor() as i64;
                if (k - want).abs() > 1 {
                    late += 1;
                }
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        std::fs::remove_dir_all(&dir).unwrap();
        late
    }

    #[test]
    #[ignore]
    fn entering_and_leaving_a_reversed_part_does_not_stall() {
        let without = play_across_reversed_part(false);
        let with = play_across_reversed_part(true);
        eprintln!("late frames without prefetch {without}, with prefetch {with}");
        assert!(with <= 1, "{with} late frames with prefetch");
    }

    #[test]
    #[ignore]
    fn a_crossfade_between_slices_takes_no_more_than_a_stream_for_each() {
        let dir = std::env::temp_dir().join(format!("mms-crossfade-{}", std::process::id()));
        let path = clip(&dir, "thirty.mp4", 30, 8.0);
        let ctx = egui::Context::default();
        for (from, most) in [(5.0, 2), (2.6, 2)] {
            let mut model = crate::model::Clip::new(crate::model::Uid(1), "v".into(), crate::model::ClipKind::Video, 0.0, 4.0);
            let slices = model.content.slices_mut();
            let second = slices.cut(2.0, (0.0, 8.0)).unwrap();
            let first = slices.at(0.0).unwrap().id;
            let rest = slices.cut(4.0, (0.0, 8.0)).unwrap();
            slices.remove(rest);
            slices.slip(second, from);
            assert_eq!(slices.get(second).unwrap().source, from);
            assert!(slices.crossfade(first, second, 1.0).is_some());
            let crate::model::ClipContent::Video(m) = model.content.clone() else { unreachable!() };
            let mut cache = MediaCache::new(std::sync::Arc::new(|| {}));
            cache.set_live(true);
            wait(|| cache.info(&path));
            wait(|| cache.frame(&ctx, &path, 0.0));
            let started = Instant::now();
            let mut missed = 0;
            loop {
                let t = started.elapsed().as_secs_f64();
                if t > 3.0 {
                    break;
                }
                if let Some((next, reversed)) = model.next_start(t, 1.0) {
                    cache.prefetch(&path, m.source_at(next, 1.0), reversed);
                }
                let mut shown = None;
                for v in m.slices.voices(model.content_at(t)) {
                    let frame = cache.frame_beside(&ctx, &path, v.source, v.reversed, shown.as_ref());
                    let late = frame.as_ref().is_none_or(|f| f.decoder == shown.as_ref().map_or(0, |s: &Frame| s.decoder));
                    missed += usize::from(late);
                    shown = frame;
                }
                std::thread::sleep(Duration::from_millis(12));
            }
            let spawned = cache.sources.get(&path).unwrap().spawned;
            assert!(spawned <= most, "from {from}: {spawned} streams for one crossfade");
            assert_eq!(missed, 0, "from {from}: each has a picture of its own");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[ignore]
    fn paused_seeks_never_show_frames_in_between() {
        let dir = std::env::temp_dir().join(format!("mms-seek-{}", std::process::id()));
        let path = clip(&dir, "ten.mp4", 10, 4.0);
        let ctx = egui::Context::default();
        let frames = reference(&path, &ctx, 40);
        let index_of = |p: &Arc<Vec<u8>>| frames.iter().position(|f| f == p);
        let mut cache = MediaCache::new(std::sync::Arc::new(|| {}));
        wait(|| cache.info(&path));
        wait(|| cache.frame(&ctx, &path, 1.0).filter(|f| index_of(&f.pixels) == Some(10)));
        for _ in 0..400 {
            let k = cache.frame(&ctx, &path, 2.2).and_then(|f| index_of(&f.pixels));
            assert!(matches!(k, Some(10) | Some(22)), "showed frame {k:?} while seeking from 10 to 22");
            if k == Some(22) {
                std::fs::remove_dir_all(&dir).unwrap();
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("never reached the target frame");
    }

    #[test]
    #[ignore]
    fn optical_flow_renders_four_times_the_frames() {
        let dir = std::env::temp_dir().join(format!("mms-flow-{}", std::process::id()));
        let path = clip(&dir, "flow.mp4", 10, 1.0);
        let cache_dir = dir.join("cache");
        unsafe { std::env::set_var("XDG_CACHE_HOME", &cache_dir) };
        let mut cache = MediaCache::new(std::sync::Arc::new(|| {}));
        wait(|| cache.info(&path));
        let flow = wait(|| match cache.flow(&path) {
            Flow::Ready(p) => Some(p),
            Flow::Failed(e) => panic!("{e}"),
            Flow::Rendering(_) => None,
        });
        assert!(flow.starts_with(&cache_dir));
        let info = probe(&flow).unwrap();
        assert!((info.fps - 40.0).abs() < 0.5, "{}", info.fps);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
