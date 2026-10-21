use std::collections::HashMap;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use crate::audio::offline::{self, Offline};
use crate::media_cache::{Info, MediaCache};
use crate::model::{ClipContent, ClipKind, PluginFormat, Project, Uid};
use crate::plugin::{Instance, PluginHost, Waker};
use crate::ui::preview::{Look, look, ofx_stages};

pub const SAMPLE_RATE: f32 = 48000.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Mp4,
    Wav,
    Mp3,
    Flac,
}

impl Format {
    pub const ALL: [Format; 4] = [Format::Mp4, Format::Wav, Format::Mp3, Format::Flac];

    pub fn ext(self) -> &'static str {
        match self {
            Format::Mp4 => "mp4",
            Format::Wav => "wav",
            Format::Mp3 => "mp3",
            Format::Flac => "flac",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Mp4 => "MP4 video",
            Format::Wav => "WAV audio",
            Format::Mp3 => "MP3 audio",
            Format::Flac => "FLAC audio",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.ext().eq_ignore_ascii_case(key))
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        Self::from_key(path.extension()?.to_str()?)
    }

    fn audio_codec(self) -> &'static [&'static str] {
        match self {
            Format::Mp4 => &["-c:a", "aac", "-b:a", "320k"],
            Format::Wav => &["-c:a", "pcm_s24le"],
            Format::Mp3 => &["-c:a", "libmp3lame", "-b:a", "320k"],
            Format::Flac => &["-c:a", "flac"],
        }
    }
}

#[derive(Clone, Debug)]
pub struct Spec {
    pub path: PathBuf,
    pub format: Format,
    pub start: f64,
    pub end: f64,
    pub tail: f64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub crf: u32,
}

pub struct Job {
    pub path: PathBuf,
    progress: Arc<AtomicU32>,
    stage: Arc<Mutex<String>>,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<PathBuf, String>>,
    handle: Option<JoinHandle<()>>,
    _instances: Vec<Box<dyn Instance>>,
}

impl Job {
    pub fn progress(&self) -> f32 {
        self.progress.load(Ordering::Relaxed) as f32 / 1000.0
    }

    pub fn stage(&self) -> String {
        self.stage.lock().unwrap().clone()
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn poll(&mut self) -> Option<Result<PathBuf, String>> {
        match self.rx.try_recv() {
            Ok(result) => {
                if let Some(handle) = self.handle.take() {
                    let _ = handle.join();
                }
                Some(result)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("render stopped unexpectedly".into())),
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn media_paths(project: &Project) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = project
        .tracks
        .iter()
        .flat_map(|t| &t.clips)
        .filter(|c| !c.muted)
        .filter_map(|c| match &c.content {
            ClipContent::Audio(m) | ClipContent::Video(m) => m.path.clone(),
            ClipContent::Midi(_) => None,
        })
        .chain(project.tracks.iter().flat_map(|t| &t.devices).filter(|d| d.enabled).flat_map(|d| d.samples.iter().flatten().filter_map(|m| m.path.clone())))
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

pub struct ClipRender {
    pub pending: Option<(Spec, Project)>,
    pub job: Option<Job>,
    pub dir: PathBuf,
}

pub fn clip_project(project: &Project, clip: Uid) -> Project {
    let mut only = project.clone();
    for track in &mut only.tracks {
        track.clips.retain(|c| c.id == clip);
        track.solo = false;
        if !track.clips.is_empty() {
            track.mute = false;
        }
    }
    only
}

pub fn clip_has_effects(project: &Project, clip: Uid) -> bool {
    let Some(track) = project.clip_track(clip) else { return false };
    let video = project.clip(clip).is_some_and(|c| c.kind() == ClipKind::Video);
    video && track.devices.iter().any(|d| d.enabled && d.kind == crate::model::DeviceKind::VideoFx)
}

pub fn decoding(project: &Project, media: &mut MediaCache) -> usize {
    media_paths(project).iter().filter(|p| media.audio(p).is_none() && media.audio_error(p).is_none()).count()
}

pub fn start(spec: Spec, project: &Project, plugins: &mut PluginHost, media: &mut MediaCache, waker: Waker) -> Result<Job, String> {
    if spec.end <= spec.start {
        return Err("Nothing to render".into());
    }
    let (snapshot, instances) = offline::prepare(project, SAMPLE_RATE, plugins, media);
    let progress = Arc::new(AtomicU32::new(0));
    let stage = Arc::new(Mutex::new("Rendering audio".to_string()));
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel();
    let project = project.clone();
    let worker = Worker { spec: spec.clone(), progress: progress.clone(), stage: stage.clone(), cancel: cancel.clone() };
    let handle = std::thread::Builder::new()
        .name("render".into())
        .spawn(move || {
            let audio = std::env::temp_dir().join(format!("mms-render-{}-{}.f32", std::process::id(), Uid(project.next_id()).0));
            let result = worker.run(&project, snapshot, &audio);
            let _ = std::fs::remove_file(&audio);
            if result.is_err() {
                let _ = std::fs::remove_file(&worker.spec.path);
            }
            let _ = tx.send(result);
            waker();
        })
        .map_err(|e| e.to_string())?;
    Ok(Job { path: spec.path, progress, stage, cancel, rx, handle: Some(handle), _instances: instances })
}

struct Worker {
    spec: Spec,
    progress: Arc<AtomicU32>,
    stage: Arc<Mutex<String>>,
    cancel: Arc<AtomicBool>,
}

fn ffmpeg_error(child: Child) -> String {
    match child.wait_with_output() {
        Ok(out) if out.status.success() => String::new(),
        Ok(out) => String::from_utf8_lossy(&out.stderr).lines().rfind(|l| !l.trim().is_empty()).unwrap_or("ffmpeg failed").to_string(),
        Err(e) => format!("ffmpeg: {e}"),
    }
}

impl Worker {
    fn set(&self, stage: &str, progress: f64) {
        *self.stage.lock().unwrap() = stage.to_string();
        self.progress.store((progress.clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed);
    }

    fn cancelled(&self) -> Result<(), String> {
        if self.cancel.load(Ordering::Relaxed) { Err("Render cancelled".into()) } else { Ok(()) }
    }

    fn seconds(&self, project: &Project) -> f64 {
        project.beats_to_seconds(self.spec.end - self.spec.start) + self.spec.tail
    }

    fn run(&self, project: &Project, snapshot: Box<crate::audio::Snapshot>, audio: &Path) -> Result<PathBuf, String> {
        let video = self.spec.format == Format::Mp4;
        let share = if video { 0.15 } else { 0.9 };
        self.render_audio(project, snapshot, audio, share)?;
        if video {
            self.render_video(project, audio)?;
        } else {
            self.set("Encoding", share);
            let child = crate::platform::command("ffmpeg")
                .args(["-v", "error", "-nostdin", "-y", "-f", "f32le", "-ar", &SAMPLE_RATE.to_string(), "-ac", "2", "-i"])
                .arg(audio)
                .args(self.spec.format.audio_codec())
                .arg(&self.spec.path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("ffmpeg: {e}"))?;
            let error = ffmpeg_error(child);
            if !error.is_empty() {
                return Err(error);
            }
        }
        self.set("Done", 1.0);
        Ok(self.spec.path.clone())
    }

    fn render_audio(&self, project: &Project, snapshot: Box<crate::audio::Snapshot>, path: &Path, share: f64) -> Result<(), String> {
        let frames = (self.seconds(project) * SAMPLE_RATE as f64).ceil() as usize;
        let mut engine = Offline::new(snapshot, SAMPLE_RATE, self.spec.start);
        let mut file = BufWriter::new(std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?);
        let mut block = vec![0f32; 1024 * 2];
        let mut done = 0;
        while done < frames {
            self.cancelled()?;
            let n = (frames - done).min(1024);
            engine.render(&mut block[..n * 2]);
            let bytes: Vec<u8> = block[..n * 2].iter().flat_map(|s| s.to_le_bytes()).collect();
            file.write_all(&bytes).map_err(|e| e.to_string())?;
            done += n;
            if done % (1024 * 32) < 1024 {
                self.set("Rendering audio", share * done as f64 / frames as f64);
            }
        }
        file.flush().map_err(|e| e.to_string())
    }

    fn render_video(&self, project: &Project, audio: &Path) -> Result<(), String> {
        let spec = &self.spec;
        let (w, h) = (spec.width as usize & !1, spec.height as usize & !1);
        let fps = spec.fps.max(1) as f64;
        let frames = (self.seconds(project) * fps).ceil() as usize;
        let mut child = crate::platform::command("ffmpeg")
            .args(["-v", "error", "-nostdin", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{w}x{h}"), "-r", &spec.fps.to_string(), "-i", "-"])
            .args(["-f", "f32le", "-ar", &SAMPLE_RATE.to_string(), "-ac", "2", "-i"])
            .arg(audio)
            .args(["-map", "0:v", "-map", "1:a", "-c:v", "libx264", "-preset", "medium", "-crf", &spec.crf.to_string(), "-pix_fmt", "yuv420p"])
            .args(Format::Mp4.audio_codec())
            .args(["-shortest", "-movflags", "+faststart"])
            .arg(&spec.path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("ffmpeg: {e}"))?;
        let mut stdin = child.stdin.take().ok_or("ffmpeg has no input")?;
        let mut sources: HashMap<PathBuf, Option<Source>> = HashMap::new();
        let ofx_devices: Vec<Uid> = project
            .tracks
            .iter()
            .flat_map(|t| &t.devices)
            .filter(|d| d.plugin.as_ref().is_some_and(|p| p.format == PluginFormat::Ofx))
            .map(|d| d.id)
            .collect();
        let mut canvas = vec![0u8; w * h * 4];
        let spb = 60.0 / project.tempo;
        let audible = project.audible();
        let mut failure = None;
        for i in 0..frames {
            if let Err(e) = self.cancelled() {
                failure = Some(e);
                break;
            }
            let beat = spec.start + i as f64 / fps / spb;
            for px in canvas.chunks_exact_mut(4) {
                px.copy_from_slice(&[0, 0, 0, 255]);
            }
            let mut layers: HashMap<Uid, Layer> = HashMap::new();
            for index in layer_order(project, &audible) {
                let track = &project.tracks[index];
                match track_layer(track, project, beat, spb, [w, h], &mut sources, &layers) {
                    Ok(Some(layer)) => {
                        layers.insert(track.id, layer);
                    }
                    Ok(None) => {}
                    Err(e) => {
                        failure = Some(format!("{}: {e}", track.name));
                        break;
                    }
                }
            }
            for (track, audible) in project.tracks.iter().zip(&audible).rev() {
                if !audible {
                    continue;
                }
                if let Some(layer) = layers.get(&track.id) {
                    let graded = grade(&layer.pixels, layer.size[0], layer.size[1], &layer.look);
                    composite(&mut canvas, w, h, graded.as_deref().unwrap_or(&layer.pixels), layer.size[0], layer.size[1], &layer.look);
                }
            }
            if failure.is_some() {
                break;
            }
            if stdin.write_all(&canvas).is_err() {
                break;
            }
            if i % 4 == 0 {
                self.set(&format!("Rendering video {}/{frames}", i + 1), 0.15 + 0.85 * i as f64 / frames as f64);
            }
        }
        drop(stdin);
        crate::ofx::release_export(ofx_devices);
        if let Some(failure) = failure {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failure);
        }
        self.set("Finishing", 0.99);
        let error = ffmpeg_error(child);
        if error.is_empty() { Ok(()) } else { Err(error) }
    }
}

struct Layer {
    pixels: Arc<Vec<u8>>,
    size: [usize; 2],
    look: Look,
}

fn sources_of(track: &crate::model::Track) -> impl Iterator<Item = Uid> + '_ {
    track.devices.iter().filter(|d| d.enabled).flat_map(|d| crate::ofx::stage_inputs(d).into_iter().map(|i| i.1))
}

fn layer_order(project: &Project, audible: &[bool]) -> Vec<usize> {
    let index = |id: Uid| project.tracks.iter().position(|t| t.id == id);
    let mut wanted: Vec<bool> = audible.to_vec();
    let mut stack: Vec<usize> = (0..project.tracks.len()).filter(|i| wanted[*i]).collect();
    while let Some(i) = stack.pop() {
        for source in sources_of(&project.tracks[i]).filter_map(index) {
            if !wanted[source] {
                wanted[source] = true;
                stack.push(source);
            }
        }
    }
    let mut order = Vec::new();
    let mut placed = vec![false; project.tracks.len()];
    for _ in 0..project.tracks.len() {
        for i in 0..project.tracks.len() {
            if !wanted[i] || placed[i] {
                continue;
            }
            let ready = sources_of(&project.tracks[i]).filter_map(index).all(|s| placed[s] || s == i);
            if ready {
                placed[i] = true;
                order.push(i);
            }
        }
    }
    order.extend((0..project.tracks.len()).filter(|i| wanted[*i] && !placed[*i]));
    order
}

fn track_layer(track: &crate::model::Track, project: &Project, beat: f64, spb: f64, canvas: [usize; 2], sources: &mut HashMap<PathBuf, Option<Source>>, layers: &HashMap<Uid, Layer>) -> Result<Option<Layer>, String> {
    let stages = ofx_stages(track, beat);
    let images: Vec<crate::ofx::Image> = stages
        .iter()
        .flat_map(|s| &s.inputs)
        .filter_map(|(_, id)| layers.get(id).map(|l| (*id, l.pixels.clone(), l.size)))
        .collect();
    let mut look = look(track, beat);
    let clip = track.clips.iter().find(|c| !c.muted && c.kind() == ClipKind::Video && beat >= c.start && beat < c.end());
    let Some(clip) = clip else {
        if !crate::ui::preview::generates(track) {
            return Ok(None);
        }
        let fps = crate::ui::preview::GENERATOR_FPS;
        let time = (project.beats_to_seconds(beat) * fps).floor();
        let pixels = crate::ofx::render_frame(Arc::new(vec![0u8; canvas[0] * canvas[1] * 4]), canvas, time, fps, &stages, images, None)?;
        return Ok(Some(Layer { pixels: Arc::new(pixels), size: canvas, look }));
    };
    let ClipContent::Video(media) = &clip.content else { return Ok(None) };
    let Some(path) = media.path.clone() else { return Ok(None) };
    let (w, h) = (canvas[0], canvas[1]);
    let source = sources.entry(path.clone()).or_insert_with(|| Source::open(&path, w, h).ok());
    let Some(source) = source.as_mut() else { return Ok(None) };
    let local = media.source_of(clip.content_at(beat - clip.start), spb).max(0.0);
    let (size, src_fps) = (source.size, source.info.fps);
    let Some(pixels) = source.frame(local) else { return Ok(None) };
    let pixels = if stages.is_empty() {
        pixels.to_vec()
    } else {
        crate::ofx::render_frame(Arc::new(pixels.to_vec()), [size.0, size.1], (local * src_fps).floor(), src_fps, &stages, images, Some(path.clone()))?
    };
    look.opacity *= clip.fade_gain(beat);
    Ok(Some(Layer { pixels: Arc::new(pixels), size: [size.0, size.1], look }))
}

pub(crate) struct Source {
    path: PathBuf,
    pub(crate) info: Info,
    size: (usize, usize),
    child: Option<(Child, ChildStdout)>,
    start: f64,
    read: usize,
    frame: Vec<u8>,
    time: Option<f64>,
    behind: Vec<(f64, Vec<u8>)>,
}

impl Source {
    pub(crate) fn open(path: &Path, w: usize, h: usize) -> Result<Self, String> {
        let info = crate::media_cache::probe(path)?;
        if !info.has_video || info.width == 0 || info.height == 0 {
            return Err("no video".into());
        }
        let aspect = info.width as f64 / info.height as f64;
        let (fw, fh) = if aspect >= w as f64 / h as f64 { (w as f64, w as f64 / aspect) } else { (h as f64 * aspect, h as f64) };
        let size = ((fw.round() as usize).max(2) & !1, (fh.round() as usize).max(2) & !1);
        Ok(Self { path: path.to_path_buf(), info, size, child: None, start: 0.0, read: 0, frame: vec![0; size.0 * size.1 * 4], time: None, behind: Vec::new() })
    }

    fn spawn(&mut self, time: f64) {
        if let Some((mut child, _)) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let fps = self.info.fps.max(1.0);
        let start = ((time * fps) + 1e-6).floor() / fps;
        let spawned = crate::platform::command("ffmpeg")
            .args(["-v", "error", "-nostdin", "-ss", &format!("{start:.6}"), "-i"])
            .arg(&self.path)
            .args(["-an", "-vf", &format!("scale={}:{}:flags=bicubic,fps={fps}", self.size.0, self.size.1), "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = spawned
            && let Some(out) = child.stdout.take()
        {
            self.child = Some((child, out));
        }
        self.start = start;
        self.read = 0;
        self.time = None;
    }

    pub(crate) fn size(&self) -> [usize; 2] {
        [self.size.0, self.size.1]
    }

    pub(crate) fn frame(&mut self, time: f64) -> Option<&[u8]> {
        let fps = self.info.fps.max(1.0);
        let time = time.clamp(0.0, (self.info.duration - 1.0 / fps).max(0.0));
        let ahead = self.start + self.read as f64 / fps;
        let behind = self.time.is_some_and(|t| time < t - 0.5 / fps) || time < self.start - 1e-6;
        if behind {
            let pick = |cache: &[(f64, Vec<u8>)]| cache.iter().rposition(|(t, _)| *t <= time + 0.5 / fps && *t > time - 0.5 / fps);
            if pick(&self.behind).is_none() {
                self.behind.clear();
                self.spawn((time - 0.5).max(0.0));
                loop {
                    let next = self.start + self.read as f64 / fps;
                    if next > time + 0.5 / fps {
                        break;
                    }
                    let (_, out) = self.child.as_mut()?;
                    if out.read_exact(&mut self.frame).is_err() {
                        break;
                    }
                    self.behind.push((next, self.frame.clone()));
                    self.time = Some(next);
                    self.read += 1;
                }
            }
            return pick(&self.behind).map(|i| &self.behind[i].1[..]);
        }
        if self.child.is_none() || time > ahead + 2.0 {
            self.spawn(time);
        }
        loop {
            let next = self.start + self.read as f64 / fps;
            if self.time.is_some() && next > time + 0.5 / fps {
                break;
            }
            let (_, out) = self.child.as_mut()?;
            if out.read_exact(&mut self.frame).is_err() {
                break;
            }
            self.time = Some(next);
            self.read += 1;
        }
        self.time.map(|_| &self.frame[..])
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        if let Some((mut child, _)) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn sample(src: &[u8], sw: usize, sh: usize, x: f32, y: f32) -> [f32; 4] {
    let x = (x - 0.5).clamp(0.0, sw as f32 - 1.0);
    let y = (y - 0.5).clamp(0.0, sh as f32 - 1.0);
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(sw - 1), (y0 + 1).min(sh - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let at = |x: usize, y: usize, c: usize| src[(y * sw + x) * 4 + c] as f32;
    let mut out = [0.0; 4];
    for (c, o) in out.iter_mut().enumerate() {
        let top = at(x0, y0, c) * (1.0 - fx) + at(x1, y0, c) * fx;
        let bottom = at(x0, y1, c) * (1.0 - fx) + at(x1, y1, c) * fx;
        *o = top * (1.0 - fy) + bottom * fy;
    }
    out
}

fn box_blur(px: &mut [u8], w: usize, h: usize, r: usize) {
    let mut tmp = vec![0u8; px.len()];
    let span = (2 * r + 1) as u32;
    for y in 0..h {
        let row = &px[y * w * 4..(y + 1) * w * 4];
        let out = &mut tmp[y * w * 4..(y + 1) * w * 4];
        for c in 0..4 {
            let at = |x: isize| row[x.clamp(0, w as isize - 1) as usize * 4 + c] as u32;
            let mut sum: u32 = (-(r as isize)..=r as isize).map(at).sum();
            for x in 0..w {
                out[x * 4 + c] = (sum / span) as u8;
                sum += at(x as isize + r as isize + 1);
                sum -= at(x as isize - r as isize);
            }
        }
    }
    let mut sums = vec![0u32; w * 4];
    let row = |y: isize| y.clamp(0, h as isize - 1) as usize * w * 4;
    for dy in -(r as isize)..=r as isize {
        let base = row(dy);
        for (s, v) in sums.iter_mut().zip(&tmp[base..base + w * 4]) {
            *s += *v as u32;
        }
    }
    for y in 0..h {
        let out = &mut px[y * w * 4..(y + 1) * w * 4];
        for (o, s) in out.iter_mut().zip(&sums) {
            *o = (*s / span) as u8;
        }
        let (add, sub) = (row(y as isize + r as isize + 1), row(y as isize - r as isize));
        for i in 0..w * 4 {
            sums[i] = sums[i] + tmp[add + i] as u32 - tmp[sub + i] as u32;
        }
    }
}

pub fn threads() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get()).saturating_sub(2).clamp(1, 16)
}

pub fn grade(src: &[u8], w: usize, h: usize, look: &Look) -> Option<Vec<u8>> {
    if !look.graded() || w == 0 || h == 0 || src.len() < w * h * 4 {
        return None;
    }
    let mut out = src[..w * h * 4].to_vec();
    let radius = (look.blur * h as f32 / 1080.0).round() as usize;
    if radius > 0 {
        box_blur(&mut out, w, h, radius);
        box_blur(&mut out, w, h, radius);
    }
    let (s, c) = look.hue.to_radians().sin_cos();
    let hue = [
        [0.213 + 0.787 * c - 0.213 * s, 0.715 - 0.715 * c - 0.715 * s, 0.072 - 0.072 * c + 0.928 * s],
        [0.213 - 0.213 * c + 0.143 * s, 0.715 + 0.285 * c + 0.140 * s, 0.072 - 0.072 * c - 0.283 * s],
        [0.213 - 0.213 * c - 0.787 * s, 0.715 - 0.715 * c + 0.715 * s, 0.072 + 0.928 * c + 0.072 * s],
    ];
    let rotate = look.hue.abs() > 0.05;
    let (bright, contrast, sat) = (look.brightness.clamp(-1.0, 1.0), 1.0 + look.contrast.clamp(-1.0, 1.0), look.saturation.max(0.0));
    let threads = threads();
    let rows = h.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for chunk in out.chunks_mut(rows * w * 4) {
            scope.spawn(move || {
                for p in chunk.chunks_exact_mut(4) {
                    let mut v = [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0];
                    if rotate {
                        v = [0, 1, 2].map(|i| hue[i][0] * v[0] + hue[i][1] * v[1] + hue[i][2] * v[2]);
                    }
                    let luma = 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2];
                    for x in &mut v {
                        *x = luma + (*x - luma) * sat;
                        *x = (*x - 0.5) * contrast + 0.5;
                        *x = if bright < 0.0 { *x * (1.0 + bright) } else { *x + (1.0 - *x) * bright };
                    }
                    for i in 0..3 {
                        p[i] = (v[i].clamp(0.0, 1.0) * 255.0).round() as u8;
                    }
                }
            });
        }
    });
    Some(out)
}

pub fn composite(canvas: &mut [u8], w: usize, h: usize, src: &[u8], sw: usize, sh: usize, look: &Look) {
    if look.opacity <= 0.001 || sw == 0 || sh == 0 {
        return;
    }
    let alpha = look.opacity.clamp(0.0, 1.0);
    let half = (sw as f32 * 0.5 * look.scale, sh as f32 * 0.5 * look.scale);
    if half.0 < 0.5 || half.1 < 0.5 {
        return;
    }
    let center = (w as f32 * 0.5 + look.x * w as f32 * 0.5, h as f32 * 0.5 - look.y * h as f32 * 0.5);
    let (sin, cos) = look.rotation.sin_cos();
    let extent = (half.0 * cos.abs() + half.1 * sin.abs(), half.0 * sin.abs() + half.1 * cos.abs());
    let x0 = (center.0 - extent.0).floor().max(0.0) as usize;
    let x1 = ((center.0 + extent.0).ceil().max(0.0) as usize).min(w);
    let y0 = (center.1 - extent.1).floor().max(0.0) as usize;
    let y1 = ((center.1 + extent.1).ceil().max(0.0) as usize).min(h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let plain = look.rotation == 0.0 && (look.scale - 1.0).abs() < 1e-6;
    let threads = threads();
    let rows = (y1 - y0).div_ceil(threads);
    std::thread::scope(|s| {
        for (band, chunk) in canvas[y0 * w * 4..y1 * w * 4].chunks_mut(rows * w * 4).enumerate() {
            s.spawn(move || {
                for (r, line) in chunk.chunks_mut(w * 4).enumerate() {
                    let y = y0 + band * rows + r;
                    for x in x0..x1 {
                        let (px, py) = (x as f32 + 0.5 - center.0, y as f32 + 0.5 - center.1);
                        let (u, v) = (px * cos + py * sin, -px * sin + py * cos);
                        let (sx, sy) = ((u / half.0 + 1.0) * 0.5 * sw as f32, (v / half.1 + 1.0) * 0.5 * sh as f32);
                        if sx < 0.0 || sy < 0.0 || sx >= sw as f32 || sy >= sh as f32 {
                            continue;
                        }
                        let color = if plain {
                            let i = (sy as usize * sw + sx as usize) * 4;
                            [src[i] as f32, src[i + 1] as f32, src[i + 2] as f32, src[i + 3] as f32]
                        } else {
                            sample(src, sw, sh, sx, sy)
                        };
                        let dst = &mut line[x * 4..x * 4 + 3];
                        let alpha = alpha * color[3] / 255.0;
                        for c in 0..3 {
                            let out = dst[c] as f32 * (1.0 - alpha) + color[c] * alpha;
                            dst[c] = out.clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Device;

    #[test]
    fn composite_fits_scales_and_fades_layers() {
        let (w, h) = (8, 4);
        let mut canvas = vec![0u8; w * h * 4];
        let src: Vec<u8> = (0..16).flat_map(|_| [200u8, 200, 200, 255]).collect();
        let full = Look { x: 0.0, y: 0.0, scale: 1.0, rotation: 0.0, opacity: 1.0, brightness: 0.0, saturation: 1.0, contrast: 0.0, hue: 0.0, blur: 0.0 };
        composite(&mut canvas, w, h, &src, 4, 4, &full);
        let px = |c: &[u8], x: usize, y: usize| c[(y * w + x) * 4];
        assert_eq!((px(&canvas, 0, 0), px(&canvas, 2, 0), px(&canvas, 5, 3), px(&canvas, 6, 3)), (0, 200, 200, 0));
        let clear: Vec<u8> = (0..16).flat_map(|_| [200u8, 200, 200, 0]).collect();
        let mut untouched = vec![0u8; w * h * 4];
        composite(&mut untouched, w, h, &clear, 4, 4, &full);
        assert!(untouched.iter().all(|v| *v == 0));
        let mut faded = vec![0u8; w * h * 4];
        composite(&mut faded, w, h, &src, 4, 4, &Look { opacity: 0.5, ..full });
        assert_eq!(px(&faded, 3, 1), 100);
        let mut small = vec![0u8; w * h * 4];
        composite(&mut small, w, h, &src, 4, 4, &Look { scale: 0.5, ..full });
        assert_eq!((px(&small, 2, 0), px(&small, 3, 1), px(&small, 4, 2)), (0, 200, 200));
    }

    #[test]
    fn grading_matches_the_color_and_blur_devices() {
        let neutral = Look { x: 0.0, y: 0.0, scale: 1.0, rotation: 0.0, opacity: 1.0, brightness: 0.0, saturation: 1.0, contrast: 0.0, hue: 0.0, blur: 0.0 };
        let red = [220u8, 30, 30, 255].repeat(4);
        assert!(grade(&red, 2, 2, &neutral).is_none());
        let turned = grade(&red, 2, 2, &Look { hue: 180.0, ..neutral }).unwrap();
        assert!(turned[0] < turned[1] && turned[0] < turned[2], "{:?}", &turned[..3]);
        let gray = grade(&red, 2, 2, &Look { saturation: 0.0, ..neutral }).unwrap();
        assert!(gray[0].abs_diff(gray[1]) <= 1 && gray[1].abs_diff(gray[2]) <= 1);
        let flat = grade(&red, 2, 2, &Look { contrast: -1.0, ..neutral }).unwrap();
        assert!(flat[..3].iter().all(|v| v.abs_diff(128) <= 1));
        let dark = grade(&red, 2, 2, &Look { brightness: -0.5, ..neutral }).unwrap();
        assert_eq!(dark[0], 110);
        let (w, h) = (21, 1080);
        let mut dot = vec![0u8; w * h * 4];
        dot[(540 * w + 10) * 4] = 255;
        let soft = grade(&dot, w, h, &Look { blur: 2.0, ..neutral }).unwrap();
        let at = |x: usize, y: usize| soft[(y * w + x) * 4];
        assert!(at(10, 540) < 255 && at(10, 540) > 0 && at(11, 540) > 0 && at(10, 541) > 0 && at(0, 0) == 0);
    }

    fn render(project: &Project, format: Format, dir: &Path) -> PathBuf {
        let mut plugins = PluginHost::new(Arc::new(|| {}));
        let mut media = MediaCache::new(Arc::new(|| {}));
        for _ in 0..200 {
            if decoding(project, &mut media) == 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let spec = Spec {
            path: dir.join(format!("song.{}", format.ext())),
            format,
            start: 0.0,
            end: 4.0,
            tail: 0.5,
            width: 320,
            height: 180,
            fps: 10,
            crf: 30,
        };
        let mut job = start(spec, project, &mut plugins, &mut media, Arc::new(|| {})).unwrap();
        loop {
            if let Some(result) = job.poll() {
                return result.unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    fn probe_streams(path: &Path) -> String {
        let out = crate::platform::command("ffprobe")
            .args(["-v", "error", "-show_entries", "stream=codec_name,width,height,sample_rate:format=duration", "-of", "default=nw=1"])
            .arg(path)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn renders_audio_and_video_files() {
        let dir = std::env::temp_dir().join(format!("mms-render-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut project = Project::empty();
        project.tempo = 120.0;
        let keys = project.add_track("Keys");
        let id = project.new_id();
        project.track_mut(keys).unwrap().devices.push(Device::create("Polysynth", id).unwrap());
        let mut clip = project.new_clip(ClipKind::Midi, 0.0, 4.0);
        if let ClipContent::Midi(m) = &mut clip.content {
            m.add(crate::model::Note::new(60, 0.0, 2.0, 0.9));
        }
        project.track_mut(keys).unwrap().clips.push(clip);

        let wav = render(&project, Format::Wav, &dir);
        let info = probe_streams(&wav);
        assert!(info.contains("codec_name=pcm_s24le") && info.contains("sample_rate=48000"), "{info}");
        let duration: f64 = info.lines().find_map(|l| l.strip_prefix("duration=")).unwrap().parse().unwrap();
        assert!((duration - 2.5).abs() < 0.05, "{duration}");
        let pcm = crate::platform::command("ffmpeg").args(["-v", "error", "-i"]).arg(&wav).args(["-f", "f32le", "-ac", "1", "-"]).output().unwrap().stdout;
        let samples: Vec<f32> = pcm.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        let rms = |s: &[f32]| (s.iter().map(|x| x * x).sum::<f32>() / s.len().max(1) as f32).sqrt();
        assert!(rms(&samples[4800..43200]) > 0.01, "silent render");

        let mp3 = render(&project, Format::Mp3, &dir);
        assert!(probe_streams(&mp3).contains("codec_name=mp3"));

        let mp4 = render(&project, Format::Mp4, &dir);
        let info = probe_streams(&mp4);
        assert!(info.contains("codec_name=h264") && info.contains("width=320") && info.contains("codec_name=aac"), "{info}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod reverse_tests {
    use super::*;

    #[test]
    #[ignore]
    fn export_reads_frames_backwards_from_a_cache() {
        let dir = std::env::temp_dir().join(format!("mms-export-reverse-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ten.mp4");
        assert!(crate::platform::command("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=duration=3:size=160x90:rate=10", "-pix_fmt", "yuv420p"]).arg(&path).status().unwrap().success());
        let mut source = Source::open(&path, 160, 90).unwrap();
        for k in (5..=25).rev() {
            let t = k as f64 / 10.0;
            let got = source.frame(t).unwrap().to_vec();
            let mut fresh = Source::open(&path, 160, 90).unwrap();
            assert_eq!(got, fresh.frame(t).unwrap().to_vec(), "frame at {t}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
