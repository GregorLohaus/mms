use std::collections::{HashMap, HashSet};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use crate::audio::heard::{Heard, Replay, Spool};
use crate::audio::offline::{self, Offline};
use crate::media_cache::{Info, MediaCache};
use crate::model::{ClipContent, ClipKind, PluginFormat, Project, Uid};
use crate::plugin::{Apart, Plugins, Waker};
use crate::compositor::{self, Compositor, Look, look, other::Matte};
use crate::ui::preview::ofx_steps;

pub const SAMPLE_RATE: f32 = 48000.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Mp4,
    /// ProRes 4444 with alpha: what no clip covers stays see-through.
    Mov,
    Wav,
    Mp3,
    Flac,
}

impl Format {
    pub const ALL: [Format; 5] = [Format::Mp4, Format::Mov, Format::Wav, Format::Mp3, Format::Flac];

    pub fn video(self) -> bool {
        matches!(self, Format::Mp4 | Format::Mov)
    }

    pub fn ext(self) -> &'static str {
        match self {
            Format::Mp4 => "mp4",
            Format::Mov => "mov",
            Format::Wav => "wav",
            Format::Mp3 => "mp3",
            Format::Flac => "flac",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Mp4 => "MP4 video",
            Format::Mov => "MOV video with transparency",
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
            Format::Mov => &["-c:a", "pcm_s24le"],
            Format::Wav => &["-c:a", "pcm_s24le"],
            Format::Mp3 => &["-c:a", "libmp3lame", "-b:a", "320k"],
            Format::Flac => &["-c:a", "flac"],
        }
    }
}

#[derive(Clone, Debug)]
pub struct Spec {
    pub path: PathBuf,
    /// The clip it is of alone, when only its track's picture is in it; None for the song.
    pub clip: Option<Uid>,
    pub format: Format,
    pub start: f64,
    pub end: f64,
    pub tail: f64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub crf: u32,
    pub sound: Option<PathBuf>,
}

pub struct Job {
    pub path: PathBuf,
    progress: Arc<AtomicU32>,
    stage: Arc<Mutex<String>>,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<PathBuf, String>>,
    handle: Option<JoinHandle<()>>,
    apart: Apart,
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
        self.apart.idle();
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

/// The files the clips that are heard play, their takes' too, each with the notes of it changed.
fn clip_files(project: &Project) -> impl Iterator<Item = (&Path, &crate::model::PitchEdits)> {
    let clips = project.tracks.iter().flat_map(|t| &t.clips).filter(|c| !c.muted);
    let media = clips.filter_map(|c| match &c.content {
        ClipContent::Audio(m) | ClipContent::Video(m) => Some(m),
        ClipContent::Midi(_) | ClipContent::Animation(_) => None,
    });
    media.flat_map(|m| m.files()).map(|(_, path, pitch)| (path, pitch))
}

fn media_paths(project: &Project) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = clip_files(project)
        .map(|(path, _)| path.to_path_buf())
        .chain(project.with_master().flat_map(|t| &t.devices).filter(|d| d.on()).filter(|d| !d.reads_samples()).flat_map(|d| d.samples.iter().flatten().filter(|m| !m.is_film()).filter_map(|m| m.path.clone())))
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

pub struct ClipRender {
    pub pending: Option<(Spec, Project)>,
    /// The plugins of what is pending, once they are being loaded for it.
    pub apart: Option<Apart>,
    pub job: Option<Job>,
    pub dir: PathBuf,
}

impl ClipRender {
    /// `clip`, a video one, as `project` shows and plays it, as large as its own file.
    pub fn film(project: Project, clip: &crate::model::Clip, path: PathBuf, media: &mut MediaCache) -> Self {
        let info = clip.file().and_then(|p| media.info_blocking(&p));
        let (w, h, fps) = info.map_or((1920, 1080, 30.0), |i| (i.width, i.height, i.fps));
        let spec = Spec {
            clip: Some(clip.id),
            format: Format::Mp4,
            start: clip.start,
            end: clip.end(),
            tail: 0.0,
            width: w.max(2) & !1,
            height: h.max(2) & !1,
            fps: fps.round().clamp(1.0, 120.0) as u32,
            crf: crate::config::settings().video_quality,
            sound: None,
            path,
        };
        let dir = spec.path.parent().map(Path::to_path_buf).unwrap_or_default();
        Self { pending: Some((spec, project)), apart: None, job: None, dir }
    }

    /// Goes on with it, once what it plays is decoded and its plugins are loaded. Gives the file when it is done.
    pub fn poll(&mut self, plugins: &mut Plugins, media: &mut MediaCache, waker: &Waker) -> Option<Result<PathBuf, String>> {
        if let Some((spec, project)) = self.pending.take() {
            if decoding(&project, media) > 0 {
                self.pending = Some((spec, project));
                return None;
            }
            let apart = self.apart.take().unwrap_or_else(|| plugins.apart(&project, SAMPLE_RATE));
            if apart.left() > 0 {
                (self.pending, self.apart) = (Some((spec, project)), Some(apart));
                return None;
            }
            match start(spec, &project, apart, plugins, media, waker.clone()) {
                Ok(started) => self.job = Some(started),
                Err(e) => return Some(Err(e)),
            }
        }
        self.job.as_mut().map_or(Some(Err("nothing to render".into())), Job::poll)
    }
}

/// `project` with only `clip` in it, to be seen and heard, and beside it the tracks whose sound its
/// track follows or draws, not heard themselves: in a group with its fader down, so that what they
/// send to a return followed still gets there.
pub fn clip_project(project: &Project, clip: Uid) -> Project {
    let mut only = project.clone();
    let own = project.clip_track(clip).map(|t| t.id);
    let followed = project.heard_tracks(|t| Some(t.id) == own);
    let quiet = only.add_group("Followed", None);
    let mut around = HashSet::new();
    let mut at = own;
    while let Some(id) = at.filter(|id| around.insert(*id)) {
        at = project.track(id).and_then(|t| t.parent);
    }
    for track in &mut only.tracks {
        let beside = followed.contains(&track.id) && Some(track.id) != own;
        track.clips.retain(|c| c.id == clip || beside);
        track.solo = false;
        if Some(track.id) == own {
            track.mute = false;
        } else if beside && !around.contains(&track.id) && track.parent.is_none_or(|p| around.contains(&p) || !followed.contains(&p)) {
            track.parent = Some(quiet);
        } else if track.id == quiet {
            track.volume.value = 0.0;
        }
    }
    only
}

pub fn clip_has_effects(project: &Project, clip: Uid) -> bool {
    let Some(track) = project.clip_track(clip) else { return false };
    let video = project.clip(clip).is_some_and(|c| c.kind() == ClipKind::Video);
    video && track.devices.iter().any(|d| d.on() && d.kind == crate::model::DeviceKind::VideoFx)
}

pub fn decoding(project: &Project, media: &mut MediaCache) -> usize {
    let samplers = project.tracks.iter().flat_map(|t| &t.devices).filter(|d| d.on()).filter_map(|d| d.sampler.as_ref()).map(|s| crate::audio::sampler::waiting(s, media)).sum::<usize>();
    let scripts = project.tracks.iter().flat_map(|t| &t.devices).filter(|d| d.on()).filter_map(|d| Some((d.script.as_ref()?.said(), &d.samples)));
    let scripts = scripts.map(|(said, samples)| said.as_ref().as_ref().ok().and_then(|s| s.instrument()).map_or(0, |plan| crate::audio::sampler::script_waiting(plan, samples, media))).sum::<usize>();
    let films: Vec<&crate::model::MediaRef> = project.with_master().flat_map(|t| &t.devices).filter(|d| d.on() && !d.reads_samples()).flat_map(|d| d.films()).collect();
    let films = films.into_iter().filter(|f| media.played(f).is_none() && media.played_error(f).is_none()).count();
    let notes = clip_files(project).filter(|(path, pitch)| media.retuning(path, pitch)).count();
    samplers + scripts + films + notes + media_paths(project).iter().filter(|p| media.audio(p).is_none() && media.audio_error(p).is_none()).count()
}

/// How many exports were started, to tell apart what each writes meanwhile.
static COUNT: AtomicU32 = AtomicU32::new(0);

/// Renders `project` as `spec` says, with the plugins in `apart`, loaded for it.
pub fn start(spec: Spec, project: &Project, mut apart: Apart, plugins: &mut Plugins, media: &mut MediaCache, waker: Waker) -> Result<Job, String> {
    if spec.end <= spec.start {
        return Err("Nothing to render".into());
    }
    let snapshot = offline::prepare_with(&mut apart, project, SAMPLE_RATE, plugins, media);
    let progress = Arc::new(AtomicU32::new(0));
    let stage = Arc::new(Mutex::new("Rendering audio".to_string()));
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel();
    let project = project.clone();
    let worker = Worker { spec: spec.clone(), progress: progress.clone(), stage: stage.clone(), cancel: cancel.clone() };
    let handle = std::thread::Builder::new()
        .name("render".into())
        .spawn(move || {
            let audio = std::env::temp_dir().join(format!("mms-render-{}-{}.f32", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
            let result = crate::ffmpeg::Output::new(&worker.spec.path).and_then(|output| {
                worker.run(&project, snapshot, &audio, output.path())?;
                output.finish()
            });
            let _ = std::fs::remove_file(&audio);
            let _ = std::fs::remove_file(heard_beside(&audio));
            let _ = tx.send(result);
            waker();
        })
        .map_err(|e| e.to_string())?;
    Ok(Job { path: spec.path, progress, stage, cancel, rx, handle: Some(handle), apart })
}

/// Where the audio pass writes what the picture follows and draws of the sound, beside the sound itself.
fn heard_beside(audio: &Path) -> PathBuf {
    audio.with_extension("heard")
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

    fn run(&self, project: &Project, snapshot: Box<crate::audio::Snapshot>, audio: &Path, output: &Path) -> Result<(), String> {
        let video = self.spec.format.video();
        let share = if video { 0.15 } else { 0.9 };
        // How late the mix came out of the engine, whose frames what was heard is by.
        let latency = snapshot.latency as u64;
        let heard = video && snapshot.telling() > 0;
        if self.spec.sound.is_none() || heard {
            self.render_audio(project, snapshot, audio, heard, share)?;
        }
        if video {
            self.render_video(project, audio, heard.then_some(latency), output)?;
        } else {
            self.set("Encoding", share);
            let child = crate::platform::command("ffmpeg")
                .args(["-v", "error", "-nostdin", "-y", "-f", "f32le", "-ar", &SAMPLE_RATE.to_string(), "-ac", "2", "-i"])
                .arg(audio)
                .args(self.spec.format.audio_codec())
                .arg(output)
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
        Ok(())
    }

    /// Renders the sound into `path`, and with `heard` what the picture needs of it beside it.
    fn render_audio(&self, project: &Project, mut snapshot: Box<crate::audio::Snapshot>, path: &Path, heard: bool, share: f64) -> Result<(), String> {
        if crate::audio::ready::needed(&snapshot) {
            self.set("Waiting for plugins", 0.0);
            crate::audio::ready::wait(&mut snapshot, SAMPLE_RATE, self.spec.start, &|| self.cancelled().is_err());
            self.cancelled()?;
        }
        let frames = (self.seconds(project) * SAMPLE_RATE as f64).ceil() as usize;
        let telling = snapshot.telling();
        let mut engine = Offline::new(snapshot, SAMPLE_RATE, self.spec.start);
        let mut file = BufWriter::new(std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?);
        let beside = heard_beside(path);
        let mut spool = match heard {
            true => {
                engine.keep_heard(telling);
                Some(Spool(BufWriter::new(std::fs::File::create(&beside).map_err(|e| format!("{}: {e}", beside.display()))?)))
            }
            false => None,
        };
        let mut block = vec![0f32; 1024 * 2];
        let mut done = 0;
        while done < frames {
            self.cancelled()?;
            let n = (frames - done).min(1024);
            engine.render_heard(&mut block[..n * 2], spool.as_mut()).map_err(|e| format!("{}: {e}", beside.display()))?;
            let bytes: Vec<u8> = block[..n * 2].iter().flat_map(|s| s.to_le_bytes()).collect();
            file.write_all(&bytes).map_err(|e| e.to_string())?;
            done += n;
            if done % (1024 * 32) < 1024 {
                self.set("Rendering audio", share * done as f64 / frames as f64);
            }
        }
        if let Some(spool) = &mut spool {
            spool.0.flush().map_err(|e| e.to_string())?;
        }
        file.flush().map_err(|e| e.to_string())
    }

    /// Renders the picture, with the sound. `heard` is how late the audio pass's mix was where it
    /// wrote down what the picture needs of it, None where it needs nothing.
    fn render_video(&self, project: &Project, audio: &Path, heard: Option<u64>, output: &Path) -> Result<(), String> {
        let mut project = project.clone();
        let mut replay = match heard {
            Some(latency) => {
                let path = heard_beside(audio);
                let file = std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                Some((latency, Replay::new(BufReader::new(file), SAMPLE_RATE as f64)))
            }
            None => None,
        };
        let silence = Heard::default();
        let spec = &self.spec;
        let (w, h) = (spec.width as usize & !1, spec.height as usize & !1);
        let fps = spec.fps.max(1) as f64;
        let frames = (self.seconds(&project) * fps).ceil() as usize;
        let mut child = crate::platform::command("ffmpeg")
            .args(["-v", "error", "-nostdin", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{w}x{h}"), "-r", &spec.fps.to_string(), "-i", "-"])
            .args(if spec.sound.is_some() { Vec::new() } else { vec!["-f".to_string(), "f32le".into(), "-ar".into(), SAMPLE_RATE.to_string(), "-ac".into(), "2".into()] })
            .arg("-i")
            .arg(spec.sound.as_deref().unwrap_or(audio))
            .args(["-map", "0:v", "-map", "1:a"])
            .args(match spec.format {
                Format::Mov => vec!["-c:v".to_string(), "prores_ks".into(), "-profile:v".into(), "4444".into(), "-pix_fmt".into(), "yuva444p10le".into()],
                _ => crate::ffmpeg::h264(spec.crf, "medium", crate::ffmpeg::Picture { width: w as u32, height: h as u32, fps }),
            })
            .args(match spec.sound {
                Some(_) => &["-c:a", "pcm_f32le"],
                None => spec.format.audio_codec(),
            })
            .args(if spec.sound.is_some() { &[][..] } else { &["-shortest", "-movflags", "+faststart"] })
            .arg(output)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("ffmpeg: {e}"))?;
        let mut stdin = child.stdin.take().ok_or("ffmpeg has no input")?;
        let mut sources: Sources = HashMap::new();
        let ofx_devices: Vec<Uid> = project
            .tracks
            .iter()
            .flat_map(|t| &t.devices)
            .filter(|d| d.plugin.as_ref().is_some_and(|p| p.format == PluginFormat::Ofx))
            .map(|d| d.id)
            .collect();
        let mut compositor = match compositor::Gpu::headless() {
            Ok(gpu) => Compositor::new(gpu),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let spb = project.seconds_per_beat();
        let shown = |track: &crate::model::Track| spec.clip.is_none_or(|clip| track.clips.iter().any(|c| c.id == clip));
        let audible: Vec<bool> = project.audible().into_iter().zip(&project.tracks).map(|(audible, track)| audible && shown(track)).collect();
        let mut failure = None;
        for i in 0..frames {
            if let Err(e) = self.cancelled() {
                failure = Some(e);
                break;
            }
            let beat = spec.start + i as f64 / fps / spb;
            // Everything that follows the sound goes where it is at this picture's moment.
            let heard = match &mut replay {
                Some((latency, replay)) => {
                    if let Err(e) = replay.advance(*latency + (i as f64 / fps * SAMPLE_RATE as f64).round() as u64) {
                        failure = Some(format!("What the picture follows: {e}"));
                        break;
                    }
                    replay.heard.place(project.beats_to_seconds(beat));
                    project.hear(replay.heard.followed());
                    &replay.heard
                }
                None => &silence,
            };
            let mut layers: HashMap<Uid, Layer> = HashMap::new();
            for index in layer_order(&project, &audible) {
                let track = &project.tracks[index];
                match track_layer(track, &project, beat, spb, [w, h], heard, &mut sources, &layers) {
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
            if failure.is_some() {
                break;
            }
            // The master's effects are the whole song's, not a clip's on its own.
            let finish = spec.clip.is_none().then(|| finish(&project, beat, [w, h], heard, &layers));
            let scene = compositor::Scene {
                finish,
                size: [w as u32, h as u32],
                camera: compositor::Camera::default(),
                layers: project.tracks.iter().zip(&audible).rev().filter(|(_, audible)| **audible).filter_map(|(track, _)| layers.get(&track.id).map(|l| l.scene_layer(track.id))).collect(),
            };
            let canvas = match if spec.format == Format::Mov { compositor.read_clear(&scene) } else { compositor.read(&scene) } {
                Ok(canvas) => canvas,
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            };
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

impl Layer {
    fn scene_layer(&self, track: Uid) -> compositor::Layer {
        let size = [self.size[0] as u32, self.size[1] as u32];
        compositor::Layer {
            image: compositor::Image::raw(track.0, self.pixels.clone(), size),
            blend: None,
            aspect: size[0] as f32 / size[1].max(1) as f32,
            effects: self.look.effects.clone(),
            opacity: self.look.opacity,
        }
    }
}

/// What the master's effects do to the song's picture at `beat`, given the tracks' `layers`.
fn finish(project: &Project, beat: f64, canvas: [usize; 2], heard: &Heard, layers: &HashMap<Uid, Layer>) -> Look {
    let mut finish = look::finish(&project.master, beat, heard);
    look::give_mattes(&mut finish.effects, |source| layers.get(&source).map(|l| Matte { layers: vec![l.scene_layer(source)], canvas: canvas.map(|c| c as u32) }));
    finish
}

pub(crate) fn sources_of(track: &crate::model::Track) -> impl Iterator<Item = Uid> + '_ {
    track.devices.iter().filter(|d| d.on()).flat_map(|d| crate::ofx::stage_inputs(d).into_iter().map(|i| i.1))
}

fn layer_order(project: &Project, audible: &[bool]) -> Vec<usize> {
    let index = |id: Uid| project.tracks.iter().position(|t| t.id == id);
    let mut wanted: Vec<bool> = audible.to_vec();
    // The master's effects take in tracks too.
    for source in sources_of(&project.master).filter_map(index) {
        wanted[source] = true;
    }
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

/// The files' decoders: one for each on a track, and a second for the slice a crossfade turns to.
type Sources = HashMap<(PathBuf, Uid, bool), Option<Source>>;

#[allow(clippy::too_many_arguments)]
fn track_layer(track: &crate::model::Track, project: &Project, beat: f64, spb: f64, canvas: [usize; 2], heard: &Heard, sources: &mut Sources, layers: &HashMap<Uid, Layer>) -> Result<Option<Layer>, String> {
    let mut stages = ofx_steps(track, beat, heard);
    // The tracks its effects take in come before it, with effects of their own.
    let matte = |source: Uid| (source != track.id).then(|| layers.get(&source)).flatten().map(|l| Matte { layers: vec![l.scene_layer(source)], canvas: canvas.map(|c| c as u32) });
    for step in &mut stages {
        look::give_mattes(step.effects_mut(), matte);
    }
    let images: Vec<crate::ofx::Image> = stages
        .iter()
        .flat_map(|s| s.inputs())
        .filter_map(|(_, id)| layers.get(id).map(|l| (*id, l.pixels.clone(), l.size)))
        .collect();
    let mut look = look(track, beat, heard);
    look::give_mattes(&mut look.effects, matte);
    let clip = track.clips.iter().find(|c| !c.muted && c.kind().is_picture() && beat >= c.start && beat < c.end());
    let mut film = |path: &Path, at: f64, partner: bool| -> Option<([usize; 2], f64, Vec<u8>)> {
        let source = sources.entry((path.to_path_buf(), track.id, partner)).or_insert_with(|| Source::open(path, canvas[0], canvas[1]).ok()).as_mut()?;
        let (size, fps) = (source.size(), source.info.fps);
        Some((size, fps, source.frame(at)?.to_vec()))
    };
    let Some(clip) = clip else {
        if let Some((path, at)) = crate::films::showing(track, heard).and_then(|(media, at)| Some((media.path.clone()?, at))) {
            let Some((size, fps, pixels)) = film(&path, at, false) else { return Ok(None) };
            let pixels = if stages.is_empty() { pixels } else { crate::ofx::render_frame(Arc::new(pixels), size, (at * fps).floor(), fps, &stages, images, Some(path))? };
            return Ok(Some(Layer { pixels: Arc::new(pixels), size, look }));
        }
        if !crate::ui::preview::generates(track) {
            return Ok(None);
        }
        let fps = crate::ui::preview::GENERATOR_FPS;
        let time = (project.beats_to_seconds(beat) * fps).floor();
        let nothing = Arc::new(vec![0u8; canvas[0] * canvas[1] * 4]);
        let pixels = if stages.is_empty() { nothing } else { Arc::new(crate::ofx::render_frame(nothing, canvas, time, fps, &stages, images, None)?) };
        return Ok(Some(Layer { pixels, size: canvas, look }));
    };
    if clip.kind() == ClipKind::Animation {
        // A drawn frame, at the canvas's size, through the track's plugins if it has any.
        let Some(strokes) = crate::ui::preview::drawn_frame(clip, project.written_beat(clip, beat)) else { return Ok(None) };
        let pixels = crate::compositor::rasterize(&strokes, [canvas[0] as u32, canvas[1] as u32])?;
        let pixels = if stages.is_empty() {
            pixels
        } else {
            let fps = crate::ui::preview::GENERATOR_FPS;
            let time = (project.beats_to_seconds(clip.content_at(project.written_beat(clip, beat) - clip.start).max(0.0)) * fps).floor();
            Arc::new(crate::ofx::render_frame(pixels, canvas, time, fps, &stages, images, None)?)
        };
        look.opacity *= clip.fade_gain(beat);
        return Ok(Some(Layer { pixels, size: canvas, look }));
    }
    let ClipContent::Video(media) = &clip.content else { return Ok(None) };
    let Some(path) = media.path.clone() else { return Ok(None) };
    // Where two slices crossfade, both their frames, mixed by how far the crossfade has gone.
    let voices = media.slices.voices(clip.content_at(project.written_beat(clip, beat) - clip.start));
    let Some(first) = voices.first() else { return Ok(None) };
    let local = media.source_at(first.source, spb).max(0.0);
    let Some((size, src_fps, mut pixels)) = film(&path, local, false) else { return Ok(None) };
    if let Some(next) = voices.get(1)
        && let Some((_, _, other)) = film(&path, media.source_at(next.source, spb).max(0.0), true)
        && other.len() == pixels.len()
    {
        let k = next.weight;
        for (a, b) in pixels.iter_mut().zip(&other) {
            *a = (*a as f32 * (1.0 - k) + *b as f32 * k).round() as u8;
        }
    }
    let pixels = if stages.is_empty() {
        pixels
    } else {
        crate::ofx::render_frame(Arc::new(pixels), size, (local * src_fps).floor(), src_fps, &stages, images, Some(path.clone()))?
    };
    look.opacity *= clip.fade_gain(beat);
    Ok(Some(Layer { pixels: Arc::new(pixels), size, look }))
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
        self.start = start;
        self.read = 0;
        self.time = None;
        let mut command = crate::platform::command("ffmpeg");
        command.args(["-v", "error", "-nostdin", "-ss", &format!("{start:.6}")]);
        if crate::ffmpeg::input(&mut command, &self.path).is_err() {
            return;
        }
        let spawned = command
            .args(["-an", "-vf", &format!("scale={}:{}:flags=bicubic,fps={fps}", self.size.0, self.size.1), "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = spawned
            && let Some(out) = child.stdout.take()
        {
            self.child = Some((child, out));
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Device;

    fn render(project: &Project, format: Format, dir: &Path) -> PathBuf {
        let mut plugins = Plugins::new(Arc::new(|| {}));
        let mut media = MediaCache::new(Arc::new(|| {}));
        for _ in 0..200 {
            media.poll_audio();
            if decoding(project, &mut media) == 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let spec = Spec {
            clip: None,
            path: dir.join(format!("song.{}", format.ext())),
            format,
            start: 0.0,
            end: 4.0,
            tail: 0.5,
            width: 320,
            height: 180,
            fps: 10,
            crf: 30,
            sound: None,
        };
        let apart = plugins.apart(project, SAMPLE_RATE);
        let mut job = start(spec, project, apart, &mut plugins, &mut media, Arc::new(|| {})).unwrap();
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

    /// A clip of `notes` beats' notes on a new device called `device`.
    fn played(project: &mut Project, name: &str, device: &str, pitch: u8, notes: &[f64]) -> Uid {
        let track = project.add_track(name);
        let id = project.new_id();
        let mut clip = project.new_clip(ClipKind::Midi, 0.0, 4.0);
        if let ClipContent::Midi(m) = &mut clip.content {
            for b in notes {
                m.add(crate::model::Note::new(pitch, *b, 0.25, 1.0));
            }
        }
        let t = project.track_mut(track).unwrap();
        t.devices.push(Device::create(device, id).unwrap());
        t.clips.push(clip);
        track
    }

    #[test]
    fn a_video_moves_and_draws_with_the_sound_it_is_exported_with() {
        use crate::model::{AudioSource, visualizer as v};
        if crate::compositor::Gpu::headless().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("mms-render-heard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut project = Project::empty();
        project.tempo = 120.0;
        // Muted, and still seen: a disc as big as the kick is loud, on a track without any clip.
        let kick = played(&mut project, "Kick", "Kick Synth", 36, &[1.0, 3.0]);
        project.track_mut(kick).unwrap().mute = true;
        let picture = project.add_track("Picture");
        let mut visualizer = Device::create("Visualizer", project.new_id()).unwrap();
        visualizer.sidechain = Some(AudioSource::Track(kick));
        for (index, value) in [(v::MODE, v::PULSE as f32), (v::WIDTH, 100.0), (v::HEIGHT, 100.0), (v::SMOOTH, 30.0), (v::RINGS, 0.0), (v::GLOW, 0.0)] {
            visualizer.params[index].value = visualizer.params[index].normalize(value);
        }
        project.track_mut(picture).unwrap().devices.push(visualizer);
        let mov = render(&project, Format::Mov, &dir);
        let raw = crate::platform::command("ffmpeg").args(["-v", "error", "-i"]).arg(&mov).args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"]).output().unwrap().stdout;
        let lit: Vec<usize> = raw.chunks(320 * 180 * 3).map(|frame| frame.chunks(3).filter(|p| p.iter().any(|v| *v > 40)).count()).collect();
        // At 10 pictures a second, a beat is five: the kicks are at the fifth and the fifteenth.
        assert_eq!(lit.len(), 25, "{lit:?}");
        for hit in [5, 15] {
            assert!(lit[hit + 1] > 2 * lit[hit - 1] && lit[hit + 1] > lit[hit + 4], "at {hit}: {lit:?}");
        }
        // Other tests may be exporting too just now, which clear theirs away in their turn.
        let left = || std::fs::read_dir(std::env::temp_dir()).unwrap().flatten().any(|f| f.file_name().to_string_lossy().ends_with(".heard") && f.file_name().to_string_lossy().contains(&format!("-{}-", std::process::id())));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while left() {
            assert!(std::time::Instant::now() < until, "what was heard is cleared away");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_film_on_a_pad_is_exported_as_it_is_played() {
        use crate::films::tests::{drums, film, playing};
        if crate::compositor::Gpu::headless().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("mms-render-films-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("film.mp4");
        film(&path, 50, 20);
        let mut project = Project::empty();
        project.tempo = 120.0;
        let (device, notes) = drums(&mut project, &[(&path, 0.0)]);
        // At 0.5 s, and again at 1 s.
        playing(&mut project, device, &[(notes[0], 1.0, 0.25), (notes[0], 2.0, 0.25)]);
        let song = render(&project, Format::Mp4, &dir);
        let raw = crate::platform::command("ffmpeg").args(["-v", "error", "-i"]).arg(&song).args(["-an", "-f", "rawvideo", "-pix_fmt", "rgba", "-"]).output().unwrap().stdout;
        let grey: Vec<i32> = raw.chunks_exact(320 * 180 * 4).map(|p| p[(90 * 320 + 160) * 4] as i32).collect();
        let expected = |k: usize| match k {
            0..5 => 0,
            5..10 => 50 + (k as i32 - 5) * 10,
            _ => 50 + (k as i32 - 10) * 10,
        };
        for (k, grey) in grey.iter().enumerate().take(24) {
            // A picture may fall on either side of where the film goes on to its next.
            assert!((grey - expected(k)).abs() <= 14, "picture {k}: {grey}, not {}", expected(k));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_clip_on_its_own_still_follows_the_track_it_did() {
        use crate::model::{AudioSource, Modulator};
        let mut project = Project::empty();
        let (kick, bass) = (played(&mut project, "Kick", "Kick Synth", 36, &[1.0]), played(&mut project, "Bass", "Polysynth", 40, &[0.0]));
        let picture = project.add_track("Picture");
        let mut transform = Device::create("Transform", project.new_id()).unwrap();
        transform.add_modulator(Modulator::audio(Some(AudioSource::Track(kick)), Vec::new()));
        let clip = project.new_clip(ClipKind::Animation, 0.0, 4.0);
        let id = clip.id;
        let t = project.track_mut(picture).unwrap();
        t.devices.push(transform);
        t.clips.push(clip);
        let only = clip_project(&project, id);
        let clips = |track: Uid| only.track(track).unwrap().clips.len();
        assert_eq!([clips(kick), clips(bass), clips(picture)], [1, 0, 1]);
        let around = |track: Uid| only.track(only.track(track).unwrap().parent?);
        assert_eq!(around(kick).unwrap().volume.value, 0.0, "heard by the picture alone");
        assert!(around(picture).is_none() && around(bass).is_none());
        assert_eq!(only.track(picture).unwrap().volume, project.track(picture).unwrap().volume);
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

        let mov = render(&project, Format::Mov, &dir);
        let info = probe_streams(&mov);
        assert!(info.contains("codec_name=prores") && info.contains("codec_name=pcm_s24le"), "{info}");

        let mp4 = render(&project, Format::Mp4, &dir);
        let info = probe_streams(&mp4);
        assert!(info.contains("codec_name=h264") && info.contains("width=320") && info.contains("codec_name=aac"), "{info}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod reverse_tests {
    use super::*;

    const CANVAS: [usize; 2] = [320, 180];

    /// A track with one stroke drawn on it.
    fn drawn(project: &mut Project, name: &str, color: [u8; 4], size: f32, points: Vec<[f32; 2]>) -> Uid {
        let track = project.add_track(name);
        let mut clip = project.new_clip(ClipKind::Animation, 0.0, 4.0);
        let ClipContent::Animation(d) = &mut clip.content else { unreachable!() };
        d.add_stroke(0.0, crate::model::Stroke::plain(color, size, points));
        project.track_mut(track).unwrap().clips.push(clip);
        track
    }

    /// `picture`, the one track to be seen, as an export has it at `beat`, which is as the preview does.
    fn both(compositor: &mut Compositor, project: &Project, picture: Uid, beat: f64) -> Vec<u8> {
        let size = CANVAS.map(|s| s as u32);
        let mut layers: HashMap<Uid, Layer> = HashMap::new();
        for index in layer_order(project, &project.audible()) {
            let track = &project.tracks[index];
            if let Some(layer) = track_layer(track, project, beat, project.seconds_per_beat(), CANVAS, &Heard::default(), &mut HashMap::new(), &layers).unwrap() {
                layers.insert(track.id, layer);
            }
        }
        let scene = |layers: Vec<compositor::Layer>| compositor::Scene { size, camera: compositor::Camera::default(), layers, finish: None };
        let exported = compositor.read(&scene(vec![layers[&picture].scene_layer(picture)])).unwrap();
        let mut media = MediaCache::new(Arc::new(|| {}));
        let mut shown = Vec::new();
        let _ = eframe::egui::Context::default().run(Default::default(), |ctx| {
            eframe::egui::CentralPanel::default().show(ctx, |ui| shown = crate::ui::preview::backdrop(ui, project, beat, Uid(9999), &mut media, size));
        });
        let previewed = compositor.read(&scene(shown)).unwrap();
        let worst = exported.iter().zip(&previewed).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 2, "{worst} of 255 apart");
        exported
    }

    #[test]
    fn the_masters_effects_are_on_the_whole_picture_in_the_preview_and_the_export() {
        use crate::model::Device;
        let Ok(gpu) = compositor::Gpu::headless() else { return };
        let mut compositor = Compositor::new(gpu);
        let mut project = Project::empty();
        // One on the left, one on the right, and the master's Transform makes both half as large.
        drawn(&mut project, "Left", [255, 0, 0, 255], 300.0, vec![[0.1, 0.5]]);
        drawn(&mut project, "Right", [0, 255, 0, 255], 300.0, vec![[0.9, 0.5]]);
        let size = CANVAS.map(|s| s as u32);
        let mut picture = |project: &Project| {
            let mut layers: HashMap<Uid, Layer> = HashMap::new();
            for track in &project.tracks {
                let layer = track_layer(track, project, 1.0, project.seconds_per_beat(), CANVAS, &Heard::default(), &mut HashMap::new(), &layers).unwrap().unwrap();
                layers.insert(track.id, layer);
            }
            let scene = |layers, finish| compositor::Scene { size, camera: compositor::Camera::default(), layers, finish: Some(finish) };
            let exported = compositor.read(&scene(project.tracks.iter().map(|t| layers[&t.id].scene_layer(t.id)).collect(), finish(project, 1.0, CANVAS, &Heard::default(), &layers))).unwrap();
            let mut media = MediaCache::new(Arc::new(|| {}));
            let mut shown = None;
            let _ = eframe::egui::Context::default().run(Default::default(), |ctx| {
                eframe::egui::CentralPanel::default().show(ctx, |ui| {
                    shown = Some((crate::ui::preview::backdrop(ui, project, 1.0, Uid(9999), &mut media, size), crate::ui::preview::finish(ui, project, 1.0, &mut media, size)));
                });
            });
            let (layers, finish) = shown.unwrap();
            let previewed = compositor.read(&scene(layers, finish)).unwrap();
            let worst = exported.iter().zip(&previewed).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(worst <= 2, "{worst} of 255 apart");
            exported
        };
        let at = |pixels: &[u8], x: f32| {
            let i = (CANVAS[1] / 2 * CANVAS[0] + (x * CANVAS[0] as f32) as usize) * 4;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        };
        let plain = picture(&project);
        assert_eq!([at(&plain, 0.1), at(&plain, 0.5), at(&plain, 0.9)], [[255, 0, 0], [0; 3], [0, 255, 0]]);
        let mut device = Device::create("Transform", project.new_id()).unwrap();
        let scale = device.params.iter_mut().find(|p| p.name == "Scale").unwrap();
        scale.value = scale.normalize(50.0);
        project.master.devices.push(device);
        let half = picture(&project);
        assert_eq!([at(&half, 0.1), at(&half, 0.3), at(&half, 0.7), at(&half, 0.9)], [[0; 3], [255, 0, 0], [0, 255, 0], [0; 3]]);
        project.master.devices[0].enabled = false;
        assert_eq!(picture(&project), plain, "off, it does nothing");
    }

    #[test]
    fn a_displace_is_the_same_in_the_preview_and_the_export_and_by_a_muted_track() {
        use crate::model::{AutomationPoint, Device, ParamTarget, displace};
        let Ok(gpu) = compositor::Gpu::headless() else { return };
        let mut compositor = Compositor::new(gpu);
        let mut project = Project::empty();
        let picture = drawn(&mut project, "Picture", [255, 200, 40, 255], 300.0, vec![[0.1, 0.5], [0.9, 0.5]]);
        // White under the right half, a little out of its way.
        let map = drawn(&mut project, "Map", [255; 4], 1080.0, vec![[0.9, 0.5], [1.0, 0.5]]);
        project.track_mut(map).unwrap().mute = true;
        let device = project.new_id();
        let mut d = Device::create("Displace", device).unwrap();
        d.inputs[0].source = Some(map);
        let speed = d.params[displace::SPEED].clone();
        project.track_mut(picture).unwrap().devices = vec![d];
        // By noise whose Speed is automated.
        let lane = project.track_mut(picture).unwrap().ensure_lane(ParamTarget::Device { device, param: displace::SPEED });
        project.track_mut(picture).unwrap().automation[lane].points = vec![AutomationPoint::new(0.0, speed.normalize(0.0)), AutomationPoint::new(4.0, speed.normalize(3.0))];
        let noises = [0.5, 3.5].map(|beat| both(&mut compositor, &project, picture, beat));
        assert_ne!(noises[0], noises[1]);
        // And by the other track: up where that is white, and not where it shows nothing.
        let params = &mut project.track_mut(picture).unwrap().devices[0].params;
        for (param, value) in [(displace::SOURCE, displace::TRACK as f32), (displace::AMOUNT_X, 0.0), (displace::AMOUNT_Y, 200.0)] {
            params[param].value = params[param].normalize(value);
        }
        let moved = both(&mut compositor, &project, picture, 1.0);
        // The stroke's top, from the top: 390 lines down, a sixth of that many pixels.
        let top = |x: usize| (0..180).find(|y| moved[(y * CANVAS[0] + x) * 4] > 127).unwrap_or(180);
        assert!(top(80).abs_diff(65) <= 1 && top(270).abs_diff(65 - 33) <= 1, "{} and {}", top(80), top(270));
    }

    #[test]
    fn a_muted_tracks_picture_masks_the_same_in_the_preview_and_the_export() {
        use crate::model::{Device, ParamTarget, mask};
        let Ok(gpu) = compositor::Gpu::headless() else { return };
        let mut compositor = Compositor::new(gpu);
        let mut project = Project::empty();
        let picture = drawn(&mut project, "Picture", [255, 200, 40, 255], 1080.0, vec![[0.0, 0.5], [1.0, 0.5]]);
        let shape = drawn(&mut project, "Shape", [255; 4], 300.0, vec![[0.3, 0.5], [0.5, 0.5]]);
        let (blur, first, second) = (project.new_id(), project.new_id(), project.new_id());
        let mask_of = |id: Uid, shape: usize| {
            let mut d = Device::create("Mask", id).unwrap();
            d.params[mask::SHAPE].value = d.params[mask::SHAPE].normalize(shape as f32);
            d
        };
        let t = project.track_mut(shape).unwrap();
        t.mute = true;
        // The mask is what the track shows with its own effects, a mask of its own among them.
        t.devices = vec![Device::create("Blur", blur).unwrap(), mask_of(second, mask::LINE)];
        t.devices[0].params[0].value = 0.3;
        let mut masked = mask_of(first, mask::TRACK);
        masked.inputs[0].source = Some(shape);
        project.track_mut(picture).unwrap().devices = vec![masked];

        let canvas = CANVAS;
        let scene = |layers: Vec<compositor::Layer>| compositor::Scene { size: canvas.map(|s| s as u32), camera: compositor::Camera::default(), layers, finish: None };
        let exported = both(&mut compositor, &project, picture, 1.0);
        let red = |x: usize, y: usize| exported[(y * canvas[0] + x) * 4];
        assert!(red(130, 90) > 250, "kept where the other track's stroke is");
        assert_eq!((red(130, 10), red(200, 90)), (0, 0), "and not above it, nor right of that track's own mask, though the stroke goes on there");
        // Nothing of it stays where the other track shows nothing.
        let target = ParamTarget::Device { device: first, param: mask::SHAPE };
        assert!(project.track(picture).unwrap().automatable(target));
        project.track_mut(shape).unwrap().clips.clear();
        let alone = track_layer(project.track(picture).unwrap(), &project, 1.0, project.seconds_per_beat(), canvas, &Heard::default(), &mut HashMap::new(), &HashMap::new()).unwrap().unwrap();
        assert!(compositor.read(&scene(vec![alone.scene_layer(picture)])).unwrap().chunks(4).all(|p| p[..3] == [0, 0, 0]));
    }

    #[test]
    #[ignore]
    fn export_reads_frames_backwards_from_a_cache() {
        let dir = std::env::temp_dir().join(format!("mms-export-reverse-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ten.mp4");
        assert!(crate::platform::command("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=duration=3:size=160x90:rate=10"]).args(crate::ffmpeg::h264(20, "medium", crate::ffmpeg::Picture { width: 160, height: 90, fps: 10.0 })).arg(&path).status().unwrap().success());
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
