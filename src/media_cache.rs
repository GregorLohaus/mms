use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError, channel, sync_channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, ColorImage, TextureHandle, TextureId, TextureOptions};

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

const PEAK_RATE: u32 = 100;
const PEAK_SAMPLE_RATE: u32 = 8000;

fn extract_peaks(path: &Path) -> Option<Peaks> {
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-vn", "-ac", "1", "-ar", &PEAK_SAMPLE_RATE.to_string(), "-f", "f32le", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let bucket = (PEAK_SAMPLE_RATE / PEAK_RATE) as usize;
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
        rate: PEAK_RATE as f64,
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
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=codec_type,width,height,r_frame_rate:format=duration", "-of", "default=nw=1"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("ffprobe: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut info = Info {
        width: 0,
        height: 0,
        fps: 30.0,
        duration: 0.0,
        has_video: false,
        has_audio: false,
    };
    let mut video = false;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        match key {
            "codec_type" => {
                video = value == "video";
                info.has_video |= video;
                info.has_audio |= value == "audio";
            }
            "width" if video && info.width == 0 => info.width = value.parse().unwrap_or(0),
            "height" if video && info.height == 0 => info.height = value.parse().unwrap_or(0),
            "r_frame_rate" if video => {
                if let Some((n, d)) = value.split_once('/')
                    && let (Ok(n), Ok(d)) = (n.parse::<f64>(), d.parse::<f64>())
                    && d > 0.0
                    && n > 0.0
                {
                    info.fps = (n / d).clamp(1.0, 60.0);
                }
            }
            "duration" => info.duration = value.parse().unwrap_or(info.duration),
            _ => {}
        }
    }
    Ok(info)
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
    fn spawn(path: &Path, info: &Info, start: f64, waker: Waker) -> Option<Self> {
        let (w, h) = info.decode_size();
        let mut child = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-ss", &format!("{start:.4}"), "-i"])
            .arg(path)
            .args([
                "-an",
                "-vf",
                &format!("scale={w}:{h},fps={}", info.fps),
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-",
            ])
            .stdin(Stdio::null())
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

    fn pull(&mut self, time: f64) -> Option<Vec<u8>> {
        let mut latest = None;
        loop {
            let next = self.start + self.received as f64 / self.fps;
            if self.current.is_some() && next > time + 0.5 / self.fps {
                break;
            }
            match self.rx.try_recv() {
                Ok(buf) => {
                    self.received += 1;
                    self.current = Some(next);
                    latest = Some(buf);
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

const MAX_STREAMS: usize = 4;

struct Decoder {
    stream: Stream,
    texture: Option<TextureHandle>,
    used: Instant,
}

impl Decoder {
    fn accepts(&self, time: f64) -> bool {
        let s = &self.stream;
        let fps = s.fps;
        let current = s.current.unwrap_or(s.start);
        time >= s.start - 1e-6 && time + 0.5 / fps >= current && time <= current + 1.5 && !(s.ended && time > current + 1.0 / fps)
    }
}

struct Thumbs {
    interval: f64,
    textures: Vec<TextureHandle>,
}

struct Source {
    info: Option<Result<Info, String>>,
    probe: Option<Receiver<Result<Info, String>>>,
    decoders: Vec<Decoder>,
    thumbs: Option<Thumbs>,
    thumb_rx: Option<Receiver<(f64, Vec<ColorImage>)>>,
    peaks: Option<Option<std::sync::Arc<Peaks>>>,
    peaks_rx: Option<Receiver<Option<Peaks>>>,
    used: Instant,
}

pub struct MediaCache {
    sources: HashMap<PathBuf, Source>,
    waker: Waker,
}

fn extract_thumbs(path: PathBuf, info: Info) -> (f64, Vec<ColorImage>) {
    let count = (info.duration / 1.0).clamp(1.0, 120.0).round();
    let interval = (info.duration / count).max(0.04);
    let th = THUMB_HEIGHT;
    let tw = ((th as f32 * info.aspect()).round() as u32).max(2) & !1;
    let Ok(mut child) = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(&path)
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
        .stdin(Stdio::null())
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
            waker,
        }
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

    pub fn frame(&mut self, ctx: &egui::Context, path: &Path, time: f64) -> Option<(TextureId, f32)> {
        let waker = self.waker.clone();
        let source = self.source(path);
        let info = source.info.clone()?.ok()?;
        if !info.has_video {
            return None;
        }
        let fps = info.fps;
        let time = time.clamp(0.0, (info.duration - 1.0 / fps).max(0.0));
        let now = Instant::now();
        let index = match source.decoders.iter().position(|d| d.accepts(time)) {
            Some(i) => i,
            None => {
                let stream = Stream::spawn(path, &info, time, waker)?;
                let decoder = Decoder {
                    stream,
                    texture: None,
                    used: now,
                };
                if source.decoders.len() < MAX_STREAMS {
                    source.decoders.push(decoder);
                    source.decoders.len() - 1
                } else {
                    let (i, _) = source.decoders.iter().enumerate().min_by_key(|(_, d)| d.used)?;
                    let texture = source.decoders[i].texture.take();
                    source.decoders[i] = Decoder { texture, ..decoder };
                    i
                }
            }
        };
        let decoder = &mut source.decoders[index];
        decoder.used = now;
        if let Some(buf) = decoder.stream.pull(time) {
            let (w, h) = info.decode_size();
            let image = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &buf);
            match &mut decoder.texture {
                Some(t) => t.set(image, TextureOptions::LINEAR),
                None => {
                    decoder.texture = Some(ctx.load_texture(format!("video:{}:{index}", path.display()), image, TextureOptions::LINEAR))
                }
            }
        }
        decoder.texture.as_ref().map(|t| (t.id(), info.aspect()))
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
            std::thread::spawn(move || {
                let _ = tx.send(extract_peaks(&p));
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

    pub fn collect(&mut self) {
        let now = Instant::now();
        for source in self.sources.values_mut() {
            source.decoders.retain(|d| now.duration_since(d.used) < Duration::from_secs(3));
        }
    }
}
