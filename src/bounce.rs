use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::audio::offline::{self, Offline};
use crate::audio::Snapshot;
use crate::media_cache::MediaCache;
use crate::model::{AudioSource, Clip, ClipContent, ClipKind, Device, DeviceKind, Flow, Monitor, ParamTarget, Project, Track, TrackInput, Uid};
use crate::plugin::{Apart, Plugins, Waker};
use crate::render::ClipRender;
use crate::session::Selection;

const RATE: u32 = 48000;
const PREROLL: f64 = 1024.0 / RATE as f64;
/// What is quieter than this, 90 dB under full scale, isn't heard at the end of a tail.
const AUDIBLE: f32 = 3e-5;
/// How long it is that quiet where a tail is over, in seconds: an echo may be yet to come.
const QUIET: f64 = 5.0;
/// How long the song plays before what is bounced after the effects, in seconds: what listens to other tracks is
/// by then as it is in the song.
const SETTLES: f64 = 4.0;
/// How long what was cut out of a sound fades in, in seconds, so it doesn't click.
const CLICKS: f64 = 64.0 / RATE as f64;
/// The longest tail there is, in seconds, and how long one that goes on fades there.
const LONGEST: f64 = 30.0;
const FADES: f64 = 1.0;

/// Which of a track's devices a bounce has in it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bounce {
    /// The note effects and the instrument: it takes the clips' place, before the effects.
    PreFx,
    /// All of them: it goes on a track of its own.
    PostFx,
}

impl Bounce {
    pub fn label(self) -> &'static str {
        match self {
            Bounce::PreFx => "Bounce in Place",
            Bounce::PostFx => "Bounce Post-FX",
        }
    }

    /// Whether `clip` can be bounced so.
    pub fn takes(self, clip: &Clip) -> bool {
        match clip.kind() {
            ClipKind::Midi => true,
            ClipKind::Video => !clip.muted,
            ClipKind::Audio => self == Bounce::PostFx && !clip.muted,
            ClipKind::Animation => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub track: Uid,
    pub clip: Uid,
    pub start: f64,
    pub end: f64,
}

pub fn targets(project: &Project, selection: &Selection, bounce: Bounce) -> Vec<Target> {
    let mut out = Vec::new();
    for track in project.tracks.iter().filter(|t| t.takes_clips()) {
        for c in track.clips.iter().filter(|c| bounce.takes(c)) {
            let (start, end) = match selection.time {
                Some(t) if selection.time_tracks.contains(&track.id) => (t.start.max(c.start), t.end.min(c.end())),
                Some(_) => continue,
                None if selection.clips.contains(&c.id) => (c.start, c.end()),
                None => continue,
            };
            if end - start > 1e-6 {
                out.push(Target { track: track.id, clip: c.id, start, end });
            }
        }
    }
    out
}

pub fn source(project: &Project, target: &Target) -> Project {
    let mut p = project.clone();
    p.tracks.retain(|t| t.id == target.track);
    bare(&mut p.master);
    if let Some(track) = p.tracks.first_mut() {
        let devices: Vec<Device> = track.devices.iter().filter(|d| matches!(d.kind, DeviceKind::NoteFx | DeviceKind::Instrument)).cloned().collect();
        let kept: HashSet<Uid> = devices.iter().map(|d| d.id).collect();
        let lanes = track.automation.iter().filter(|l| matches!(l.target, ParamTarget::Device { device, .. } if kept.contains(&device))).cloned().collect();
        bare(track);
        (track.devices, track.automation) = (devices, lanes);
        track.parent = None;
        track.solo = false;
        track.sends.clear();
        track.clips.retain(|c| c.id == target.clip);
        if let Some(clip) = track.clips.first_mut().filter(|c| c.kind() == ClipKind::Video) {
            let (fade_in, fade_out) = kept_fades(clip, target);
            clip.set_end_fades(fade_in.map(|_| 0.0), fade_out.map(|_| 0.0));
            track.devices.clear();
            track.automation.clear();
        }
    }
    p
}

fn kept_fades(clip: &Clip, target: &Target) -> (Option<f64>, Option<f64>) {
    let (fade_in, fade_out) = clip.end_fades();
    ((target.start <= clip.start + 1e-9).then_some(fade_in), (target.end >= clip.end() - 1e-9).then_some(fade_out))
}

/// Has a track let what it plays through as it is.
fn bare(track: &mut Track) {
    track.devices.clear();
    track.automation.clear();
    track.volume.value = track.volume.normalize(0.0);
    track.pan.value = track.pan.normalize(0.0);
    track.mute = false;
}

/// What comes out of the devices of the track `targets` are on, before its fader, with only those playing on it.
/// What its devices listen to on other tracks plays as in the song.
fn after_devices(project: &Project, track: Uid, targets: &[Target]) -> Project {
    let mut p = project.clone();
    bare(&mut p.master);
    p.slots.clear();
    // Heard is only a track that takes the sound of the other there.
    let ear = p.add_track("Bounce");
    for t in &mut p.tracks {
        (t.solo, t.arm) = (t.id == ear, false);
        if t.id == ear {
            (t.input, t.monitor) = (TrackInput::Source(AudioSource::Track(track)), Monitor::In);
        } else if t.id == track {
            // What it takes in goes on being heard where it is.
            (t.input, t.mute) = (TrackInput::None, false);
            t.clips = parts_of(t, targets);
        }
    }
    p.fit_routing();
    // The rest isn't played, nor its plugins loaded.
    let graph = p.graph();
    let mut needed: Vec<usize> = p.track_index(ear).into_iter().collect();
    let mut at = 0;
    while let Some(&to) = needed.get(at) {
        for e in graph.edges.iter().filter(|e| e.to == to && (e.firm || !matches!(e.flow, Flow::Send(_)))) {
            if !needed.contains(&e.from) {
                needed.push(e.from);
            }
        }
        at += 1;
    }
    let needed: HashSet<Uid> = needed.into_iter().filter_map(|i| p.tracks.get(i)).map(|t| t.id).collect();
    p.tracks.retain(|t| needed.contains(&t.id));
    for t in &mut p.tracks {
        t.parent = t.parent.filter(|group| needed.contains(group));
    }
    p.fit_routing();
    p
}

fn parts_of(track: &Track, targets: &[Target]) -> Vec<Clip> {
    targets.iter().filter_map(|target| {
        let clip = track.clips.iter().find(|c| c.id == target.clip)?;
        // A note that began before goes on into it. A sound would be heard before it.
        let from = if clip.kind() == ClipKind::Midi { clip.start } else { target.start };
        clip.trimmed(from, target.end)
    }).collect()
}

#[derive(Clone)]
struct Film {
    project: Project,
    clip: Uid,
    effects: bool,
}

impl Film {
    fn before(project: &Project, target: &Target) -> Self {
        Self { project: source(project, target), clip: target.clip, effects: false }
    }

    fn after(project: &Project, track: Uid, targets: &[Target]) -> Option<Self> {
        let own = project.track(track)?;
        let films = targets.iter().any(|t| own.clips.iter().any(|c| c.id == t.clip && c.kind() == ClipKind::Video));
        if !films && !own.plays_films() {
            return None;
        }
        let mut p = project.clone();
        p.slots.clear();
        for t in &mut p.tracks {
            (t.solo, t.arm) = (false, false);
            if t.id == track {
                t.input = TrackInput::None;
                t.clips = parts_of(t, targets);
            }
        }
        let mut around = Some(track);
        while let Some(t) = around.and_then(|id| p.track_mut(id)) {
            t.mute = false;
            around = t.parent;
        }
        let mut seen = HashSet::from([track]);
        let mut next = vec![track];
        while let Some(t) = next.pop().and_then(|id| p.track(id)) {
            next.extend(crate::render::sources_of(t).filter(|source| seen.insert(*source)));
        }
        let master = p.tracks.len();
        let to_master = p.tracks.iter().filter(|t| seen.contains(&t.id)).flat_map(|t| t.ears()).any(|(.., from)| from.is_some_and(|from| p.source_track(from) == Some(master)));
        if !to_master {
            bare(&mut p.master);
        }
        let heard = p.heard_tracks(|t| seen.contains(&t.id));
        p.tracks.retain(|t| seen.contains(&t.id) || heard.contains(&t.id));
        let left: HashSet<Uid> = p.tracks.iter().map(|t| t.id).collect();
        for t in &mut p.tracks {
            t.parent = t.parent.filter(|group| left.contains(group));
            if !heard.contains(&t.id) {
                t.devices.retain(|d| d.kind == DeviceKind::VideoFx);
            }
        }
        p.fit_routing();
        Some(Self { project: p, clip: targets.first()?.clip, effects: true })
    }

    fn render(&self, sound: &Written, name: &str, media: &mut MediaCache) -> Result<ClipRender, String> {
        let track = self.project.clip_track(self.clip).ok_or("the clip is gone")?;
        let mut clips: Vec<&Clip> = track.clips.iter().filter(|c| c.kind() == ClipKind::Video && c.start < sound.end - 1e-6 && c.end() > sound.start + 1e-6).collect();
        clips.sort_by(|a, b| a.start.total_cmp(&b.start));
        let files: Vec<crate::media_cache::Info> = clips.iter().filter_map(|c| media.info_blocking(&c.file()?)).filter(|i| i.has_video).collect();
        let fps = files.iter().map(|i| i.fps).fold(0.0, f64::max);
        let settings = &self.project.settings;
        let height = settings.render_height.clamp(144, 4320) & !1;
        let canvas = (((height as f64 * 16.0 / 9.0).round() as u32) & !1, height);
        let (size, fps) = match files.first() {
            Some(file) if !self.effects => ((file.width.max(2) & !1, file.height.max(2) & !1), fps),
            _ => (canvas, fps.max(settings.render_fps as f64)),
        };
        let slack = self.project.seconds_to_beats(0.5 / fps.max(1.0));
        let mut reached = sound.start;
        for c in &clips {
            if c.start <= reached + slack {
                reached = reached.max(c.end());
            }
        }
        let fills = |i: &crate::media_cache::Info| !i.alpha && (i.aspect() as f64 - size.0 as f64 / size.1 as f64).abs() < 0.005;
        let changed = track.devices.iter().any(|d| d.on() && d.kind == DeviceKind::VideoFx);
        let solid = files.len() == clips.len() && files.iter().all(fills) && !changed && reached >= sound.end - slack && clips.iter().all(|c| covers(c, slack));
        let format = if solid { crate::render::Format::Mp4 } else { crate::render::Format::Mov };
        let path = new_file(name, if solid { "mkv" } else { "mov" })?;
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let spec = crate::render::Spec {
            path,
            clip: Some(self.clip),
            format,
            start: sound.start,
            end: sound.end,
            tail: 0.0,
            width: size.0,
            height: size.1,
            fps: fps.round().clamp(1.0, 120.0) as u32,
            crf: crate::config::settings().video_quality,
            sound: Some(sound.path.clone()),
        };
        Ok(ClipRender { pending: Some((spec, self.project.clone())), apart: None, job: None, dir })
    }
}

fn covers(clip: &Clip, slack: f64) -> bool {
    let slices = clip.content.slices();
    let (a, b) = clip.visible_content();
    let faded = [clip.fades(), clip.end_fades()].iter().any(|f| f.0 > 1e-9 || f.1 > 1e-9) || slices.iter().any(|s| s.fade_in > 1e-9 || s.fade_out > 1e-9);
    let covered: f64 = slices.parts(a, b).iter().map(|(segment, _)| segment.end - segment.start).sum();
    !faded && covered >= b - a - slack
}

/// Writes what comes out of the note effect `device` from `start` to `end` into a new clip on its
/// track, over what is there, and turns off that device and the note effects before it, which are in the
/// notes now. Gives the clip.
pub fn note_clip(project: &mut Project, device: Uid, start: f64, end: f64) -> Result<Uid, String> {
    let notes = crate::audio::noted::notes(project, device, start, end);
    if notes.is_empty() {
        return Err("It plays no notes there".into());
    }
    let mut clip = project.new_clip(ClipKind::Midi, start, end - start);
    let track = project.track_of_device(device).map(|t| t.id).and_then(|id| project.track_mut(id)).ok_or("There is no such device")?;
    if let ClipContent::Midi(m) = &mut clip.content {
        notes.into_iter().for_each(|n| {
            m.add(n);
        });
    }
    let id = clip.id;
    track.clips.push(clip);
    let at = track.devices.iter().position(|d| d.id == device).unwrap_or(0);
    track.devices[..=at].iter_mut().filter(|d| d.kind == DeviceKind::NoteFx).for_each(|d| d.enabled = false);
    Ok(id)
}

/// What is written into one file: what `project` plays from `start` to `end`.
#[derive(Clone)]
pub struct Piece {
    pub project: Project,
    pub start: f64,
    pub end: f64,
    /// The parts of it to write, in order, each with its tail; whole and no longer than it is without any.
    pub parts: Vec<(f64, f64)>,
    /// How long it plays before it starts, in seconds.
    pub lead: f64,
    /// What the file is called, but for its ending.
    pub name: String,
    film: Option<Film>,
}

impl Piece {
    /// What `clip` plays, on its own, past no device: as if it were the only one on `track`.
    pub fn of_clip(project: &Project, track: Uid, clip: Clip) -> Self {
        let (start, end, name) = (clip.start, clip.end(), clip.name.clone());
        let mut project = source(project, &Target { track, clip: clip.id, start, end });
        if let Some(track) = project.tracks.first_mut() {
            track.devices.clear();
            track.automation.clear();
            track.clips = vec![Clip { muted: false, ..clip }];
        }
        Self { project, start, end, parts: Vec::new(), lead: PREROLL, name, film: None }
    }
}

/// A file that was written.
#[derive(Clone, PartialEq, Debug)]
pub struct Written {
    pub path: PathBuf,
    /// Which of the pieces it is of. One without parts is in one file.
    pub piece: usize,
    /// Where it plays, in beats of the song.
    pub start: f64,
    pub end: f64,
    /// Its tail went on without an end, and was cut.
    pub cut: bool,
}

/// Files being written, once what they play is decoded and its plugins are loaded.
pub struct Job {
    waiting: Vec<Piece>,
    rx: Option<Receiver<Result<Vec<Written>, String>>>,
    /// The plugins of each piece.
    apart: Vec<Apart>,
    films: Vec<Option<(Film, String)>>,
    written: Vec<Written>,
    film: Option<(usize, Box<ClipRender>)>,
    sounded: bool,
}

impl Job {
    pub fn new(pieces: Vec<Piece>) -> Self {
        let mut waiting = pieces;
        let films = waiting.iter_mut().map(|p| p.film.take().map(|film| (film, p.name.clone()))).collect();
        Self { waiting, rx: None, apart: Vec::new(), films, written: Vec::new(), film: None, sounded: false }
    }

    fn poll_films(&mut self, plugins: &mut Plugins, media: &mut MediaCache, waker: &Waker) -> Option<Result<Vec<Written>, String>> {
        loop {
            if let Some((n, render)) = &mut self.film {
                let path = match render.poll(plugins, media, waker)? {
                    Ok(path) => path,
                    Err(e) => return Some(Err(e)),
                };
                let sound = std::mem::replace(&mut self.written[*n].path, path);
                let _ = std::fs::remove_file(&sound);
                let _ = sound.parent().map(std::fs::remove_dir);
            }
            let from = self.film.take().map_or(0, |(n, _)| n + 1);
            let next = (from..self.written.len()).find_map(|n| Some((n, self.films.get(self.written[n].piece)?.as_ref()?)));
            let Some((n, (film, name))) = next else { return Some(Ok(std::mem::take(&mut self.written))) };
            match film.render(&self.written[n], name, media) {
                Ok(render) => self.film = Some((n, Box::new(render))),
                Err(e) => return Some(Err(e)),
            }
        }
    }

    /// Goes on with it. When it is done, gives the files, one for each piece in order.
    pub fn poll(&mut self, plugins: &mut Plugins, media: &mut MediaCache, waker: &Waker) -> Option<Result<Vec<Written>, String>> {
        // What a plugin is still to load may wait for its turn here.
        self.apart.iter_mut().for_each(Apart::idle);
        if self.sounded {
            return self.poll_films(plugins, media, waker);
        }
        if let Some(rx) = &self.rx {
            return match rx.try_recv() {
                Ok(Ok(done)) => {
                    (self.written, self.sounded) = (done, true);
                    self.poll_films(plugins, media, waker)
                }
                Ok(Err(e)) => Some(Err(e)),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err("it stopped unexpectedly".into())),
            };
        }
        // All asked for, so they decode at once.
        if self.waiting.iter().map(|p| crate::render::decoding(&p.project, media)).sum::<usize>() > 0 {
            return None;
        }
        if self.apart.is_empty() {
            self.apart = self.waiting.iter().map(|p| plugins.apart(&p.project, RATE as f32)).collect();
        }
        if self.apart.iter().any(|a| a.left() > 0) {
            return None;
        }
        match write(std::mem::take(&mut self.waiting), &mut self.apart, plugins, media, waker.clone()) {
            Ok(rx) => {
                self.rx = Some(rx);
                None
            }
            Err(e) => Some(Err(e)),
        }
    }
}

/// Where the next file goes: in a folder of its own, so it is called what it is.
fn file_path(dir: &Path, name: &str) -> PathBuf {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let clean: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == ' ' { c } else { '_' }).collect();
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let name = Some(clean.trim()).filter(|n| !n.is_empty()).unwrap_or("Clip");
    dir.join(format!("{stamp:x}-{}", COUNT.fetch_add(1, Ordering::Relaxed))).join(format!("{name}.wav"))
}

/// The folder files made of clips are kept in.
pub fn folder() -> Result<PathBuf, String> {
    Ok(crate::media_store::store_dir().ok_or("No media folder")?.join("bounces"))
}

/// A path for a file made of a clip called `name`, in a folder that is there.
pub fn new_file(name: &str, ext: &str) -> Result<PathBuf, String> {
    let path = file_path(&folder()?, name).with_extension(ext);
    let dir = path.parent().unwrap_or(&path);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(path)
}

/// Writes `pieces`, each with those of the plugins in `apart` that were loaded for it.
fn write(pieces: Vec<Piece>, apart: &mut [Apart], plugins: &mut Plugins, media: &mut MediaCache, waker: Waker) -> Result<Receiver<Result<Vec<Written>, String>>, String> {
    let mut work = Vec::new();
    for (piece, apart) in pieces.into_iter().zip(apart) {
        let snapshot = offline::prepare_with(apart, &piece.project, RATE as f32, plugins, media);
        let paths = (0..piece.parts.len().max(1)).map(|_| new_file(&piece.name, "wav")).collect::<Result<Vec<_>, _>>()?;
        work.push((piece, snapshot, paths));
    }
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name("bounce".into())
        .spawn(move || {
            let mut done = Vec::new();
            let mut result = Ok(());
            'pieces: for (n, (piece, snapshot, paths)) in work.into_iter().enumerate() {
                for (sound, path) in render(&piece, snapshot).into_iter().zip(paths) {
                    if let Err(e) = crate::audio_data::write_wav(&path, RATE, &sound.left, &sound.right) {
                        result = Err(format!("{}: {e}", path.display()));
                        break 'pieces;
                    }
                    done.push(Written { path, piece: n, start: sound.start, end: sound.end, cut: sound.cut });
                }
            }
            let _ = tx.send(result.map(|_| done));
            waker();
        })
        .map_err(|e| e.to_string())?;
    Ok(rx)
}

/// What is to be written to a file (see `Written`).
struct Sound {
    left: Vec<f32>,
    right: Vec<f32>,
    start: f64,
    end: f64,
    cut: bool,
}

/// How many of these frames are over when nothing is heard any more.
fn heard(left: &[f32], right: &[f32]) -> usize {
    left.iter().zip(right).rposition(|(l, r)| l.abs().max(r.abs()) > AUDIBLE).map_or(0, |at| at + 1)
}

/// Plays `piece`, which `snapshot` was made of. What of it is still heard as its next part starts goes on into that.
fn render(piece: &Piece, mut snapshot: Box<Snapshot>) -> Vec<Sound> {
    let Piece { project, start, end, parts, lead, .. } = piece;
    let (start, end) = (*start, *end);
    let frames_of = |beats: f64| (project.beats_to_seconds(beats) * RATE as f64).round() as usize;
    let lead = project.seconds_to_beats(*lead).min(start);
    let (skip, frames) = (frames_of(lead), frames_of(end - start));
    crate::audio::ready::wait(&mut snapshot, RATE as f32, start - lead, &|| false);
    let mut engine = Offline::new(snapshot, RATE as f32, start - lead).unclipped();
    let (mut left, mut right) = (Vec::with_capacity(skip + frames), Vec::with_capacity(skip + frames));
    let mut block = [0f32; 1024 * 2];
    let mut play = |left: &mut Vec<f32>, right: &mut Vec<f32>, n: usize| {
        engine.render(&mut block[..n * 2]);
        for f in block[..n * 2].chunks_exact(2) {
            left.push(f[0]);
            right.push(f[1]);
        }
    };
    while left.len() < skip + frames {
        let n = (skip + frames - left.len()).min(1024);
        play(&mut left, &mut right, n);
    }
    left.drain(..skip);
    right.drain(..skip);
    if parts.is_empty() {
        return vec![Sound { left, right, start, end, cut: false }];
    }
    let (quiet, longest) = ((QUIET * RATE as f64) as usize, frames + (LONGEST * RATE as f64) as usize);
    let mut last = heard(&left, &right).max(frames);
    while left.len() < (last + quiet).min(longest) {
        let from = left.len();
        play(&mut left, &mut right, (longest - from).min(1024));
        match heard(&left[from..], &right[from..]) {
            0 => {}
            here => last = last.max(from + here),
        }
    }
    let endless = last + quiet > longest && last > longest - (RATE / 10) as usize;
    if endless {
        let fades = (FADES * RATE as f64) as usize;
        for (i, (l, r)) in left[longest - fades..].iter_mut().zip(&mut right[longest - fades..]).enumerate() {
            let gain = 1.0 - i as f32 / fades as f32;
            (*l, *r) = (*l * gain, *r * gain);
        }
    }
    let mut sounds: Vec<Sound> = Vec::new();
    let mut from = 0;
    for (i, (_, to)) in parts.iter().enumerate() {
        let next = parts.get(i + 1).map(|(next, _)| frames_of(next - start));
        let until = next.unwrap_or(left.len());
        let over = (from + heard(&left[from..until], &right[from..until])).max(frames_of(to - start));
        // A clip's end fades for a moment, which isn't to be heard.
        if next.is_some() && over + 64 >= until {
            continue;
        }
        let over = if over > frames_of(to - start) { (over + 64).min(left.len()) } else { over };
        let beats = |frame: usize| start + project.seconds_to_beats(frame as f64 / RATE as f64);
        let end = if over > frames_of(to - start) { beats(over) } else { *to };
        let first = parts.iter().map(|p| p.0).find(|p| frames_of(p - start) == from).unwrap_or(start);
        sounds.push(Sound { left: left[from..over].to_vec(), right: right[from..over].to_vec(), start: first, end, cut: endless && next.is_none() });
        from = until;
    }
    sounds
}

/// What to write to bounce `targets`: before the effects a file for each, after them one for each track, as what
/// is before in the effects goes on in what comes after.
pub fn pieces(project: &Project, targets: &[Target], bounce: Bounce) -> Result<Vec<Piece>, String> {
    if targets.is_empty() {
        return Err(match bounce {
            Bounce::PreFx => "Select MIDI or video clips or a time range to bounce",
            Bounce::PostFx => "Select MIDI, audio or video clips or a time range to bounce",
        }.into());
    }
    let name = |t: &Target| project.clip(t.clip).map_or(String::new(), |c| c.name.clone());
    Ok(match bounce {
        Bounce::PreFx => targets.iter().map(|t| {
            let film = project.clip(t.clip).filter(|c| c.kind() == ClipKind::Video).map(|_| Film::before(project, t));
            Piece { project: source(project, t), start: t.start, end: t.end, parts: Vec::new(), lead: PREROLL, name: name(t), film }
        }).collect(),
        Bounce::PostFx => {
            let of_track = by_track(targets);
            of_track.into_iter().map(|targets| {
                let parts: Vec<(f64, f64)> = runs(&targets).into_iter().map(|run| (run.start, run.end)).collect();
                // Notes that began before are given as it starts to play: not longer before than they need.
                let inside = targets.iter().any(|t| project.clip(t.clip).is_some_and(|c| c.kind() == ClipKind::Midi && c.start < parts[0].0 - 1e-9));
                let lead = if inside { PREROLL } else { SETTLES };
                Piece { project: after_devices(project, targets[0].track, &targets), lead, start: parts[0].0, end: parts[parts.len() - 1].1, parts, name: name(&targets[0]), film: Film::after(project, targets[0].track, &targets) }
            }).collect()
        }
    })
}

/// `targets` track by track, each track's in the order they play.
fn by_track(targets: &[Target]) -> Vec<Vec<Target>> {
    let mut sorted: Vec<Vec<Target>> = Vec::new();
    for target in targets {
        match sorted.iter_mut().find(|t| t[0].track == target.track) {
            Some(track) => track.push(target.clone()),
            None => sorted.push(vec![target.clone()]),
        }
    }
    sorted.iter_mut().for_each(|t| t.sort_by(|a, b| a.start.total_cmp(&b.start)));
    sorted
}

/// Those of one track's targets that play on into each other as one, called by the first of them.
fn runs(targets: &[Target]) -> Vec<Target> {
    let mut runs: Vec<Target> = Vec::new();
    for target in targets {
        match runs.last_mut().filter(|run| target.start <= run.end + 1e-6) {
            Some(run) => run.end = run.end.max(target.end),
            None => runs.push(target.clone()),
        }
    }
    runs
}

/// Cuts what `target` is of its clip out of that, as a clip of its own. Gives that.
fn cut_out(project: &mut Project, target: &Target) -> Option<Uid> {
    let clip = project.clip(target.clip)?;
    let (start, end) = (clip.start, clip.end());
    let mut inside = target.clip;
    if target.start > start + 1e-9
        && let Some(right) = project.split_clip(inside, target.start)
    {
        inside = right;
    }
    if target.end < end - 1e-9 {
        project.split_clip(inside, target.end);
    }
    Some(inside)
}

/// A clip that plays the file at `path`, bounced of the clip `of`.
fn bounced(project: &mut Project, of: &Clip, path: &Path, start: f64, end: f64) -> Clip {
    let kind = ClipKind::from_path(path).unwrap_or(ClipKind::Audio);
    let mut audio = project.new_clip(kind, start, end - start);
    audio.name = marked(&of.name);
    audio.color = of.color;
    if let ClipContent::Audio(m) | ClipContent::Video(m) = &mut audio.content {
        m.set_path(path.to_path_buf());
    }
    // Where it goes on in the middle of a note that would click.
    if start > of.start + 1e-9 && kind == ClipKind::Audio {
        audio.fade_in = project.seconds_to_beats(CLICKS).min(end - start);
    }
    audio
}

pub fn counted(clips: usize) -> String {
    format!("{clips} clip{}", if clips == 1 { "" } else { "s" })
}

fn marked(name: &str) -> String {
    format!("{name} (Bounce)")
}

/// Puts what was written before the effects in the place of what it was made of. Gives the clips made.
pub fn apply(project: &mut Project, results: &[(Target, PathBuf)]) -> Vec<Uid> {
    let mut made = Vec::new();
    for (target, path) in results {
        let Some(clip) = project.clip(target.clip).cloned() else { continue };
        let Some(inside) = cut_out(project, target) else { continue };
        project.remove_clips(&[inside]);
        let mut audio = bounced(project, &clip, path, target.start, target.end);
        if audio.kind() == ClipKind::Video {
            let (fade_in, fade_out) = kept_fades(&clip, target);
            audio.set_end_fades(fade_in, fade_out);
        }
        made.push(audio.id);
        if let Some(track) = project.track_mut(target.track) {
            track.clips.push(audio);
        }
    }
    made
}

/// Puts what was written after the effects, the files of each track of `targets`, on a new track below each: with
/// its fader, sends and place, and no devices, as those are in it. What it was made of is muted. Gives the clips
/// made, and what isn't as it was.
pub fn apply_after(project: &mut Project, targets: &[Target], files: &[Written]) -> (Vec<Uid>, Vec<String>) {
    let (mut made, mut said) = (Vec::new(), Vec::new());
    for (n, targets) in by_track(targets).iter().enumerate() {
        let Some(track) = project.track(targets[0].track).cloned() else { continue };
        let files: Vec<(&Written, Clip)> = files.iter().filter(|f| f.piece == n).filter_map(|file| {
            let of = targets.iter().find(|t| (t.start - file.start).abs() < 1e-6)?;
            Some((file, project.clip(of.clip)?.clone()))
        }).collect();
        if files.is_empty() {
            continue;
        }
        for target in targets {
            if let Some(inside) = cut_out(project, target)
                && let Some(clip) = project.clip_mut(inside)
            {
                clip.muted = true;
            }
        }
        let Some(new) = project.add_track_beside(track.id, true) else { continue };
        let clips: Vec<Clip> = files.iter().map(|(file, of)| bounced(project, of, &file.path, file.start, file.end)).collect();
        made.extend(clips.iter().map(|c| c.id));
        let faders = |target: ParamTarget| matches!(target, ParamTarget::Volume | ParamTarget::Pan | ParamTarget::Send(_));
        if let Some(t) = project.track_mut(new) {
            t.name = marked(&track.name);
            (t.color, t.height, t.clips) = (track.color, track.height, clips);
            (t.volume, t.pan, t.invert) = (track.volume.clone(), track.pan.clone(), track.invert);
            (t.mute, t.solo, t.sends) = (track.mute, track.solo, track.sends.clone());
            t.automation = track.automation.iter().filter(|l| faders(l.target)).cloned().collect();
        }
        if track.devices.iter().flat_map(|d| &d.modulators).any(|m| m.targets.iter().any(|t| faders(t.target))) {
            said.push(format!("the modulators on {} don't move the new track's fader", track.name));
        }
        if takes_in(&track) {
            said.push(format!("what {} takes in isn't in it", track.name));
        }
        if files.iter().any(|(file, _)| file.cut) {
            said.push(format!("the tail of {} went on for more than {LONGEST:.0} s and fades there", track.name));
        }
        said.extend(listen_on(project, track.id, new));
        project.fit_routing();
    }
    (made, said)
}

/// Whether what comes into `track` beside its clips is heard.
fn takes_in(track: &Track) -> bool {
    track.input != TrackInput::None && !track.input.is_video() && track.monitor == Monitor::In
}

/// Has what listens to all the track `from` plays listen to `to`, where that plays all of it now. Says which tracks
/// hear less than before.
fn listen_on(project: &mut Project, from: Uid, to: Uid) -> Option<String> {
    let plays = |c: &Clip| !c.muted && matches!(c.kind(), ClipKind::Midi | ClipKind::Audio | ClipKind::Video);
    let index = project.track_index(from)?;
    let track = &project.tracks[index];
    let moved = !track.clips.iter().any(plays) && !takes_in(track);
    let of = |project: &Project, source: AudioSource| project.source_track(source) == Some(index);
    let mut less = Vec::new();
    let now = |source: AudioSource| match source {
        AudioSource::Track(_) if moved => Some(AudioSource::Track(to)),
        AudioSource::Fader(_) if moved => Some(AudioSource::Fader(to)),
        _ => None,
    };
    let there = project.clone();
    for t in project.tracks.iter_mut().chain(std::iter::once(&mut project.master)).filter(|t| t.id != from) {
        let mut misses = false;
        let mut follow = |source: &mut AudioSource| {
            if of(&there, *source) {
                match now(*source) {
                    Some(new) => *source = new,
                    None => misses = true,
                }
            }
        };
        if let TrackInput::Source(source) = &mut t.input {
            follow(source);
        }
        t.devices.iter_mut().flat_map(Device::listens_to_mut).flatten().for_each(&mut follow);
        if misses {
            less.push(t.name.clone());
        }
    }
    (!less.is_empty()).then(|| format!("{} still listen{} to {}, where what was bounced is muted", less.join(", "), if less.len() == 1 { "s" } else { "" }, there.tracks[index].name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::TimeSelection;

    #[test]
    fn targets_follow_the_time_selection_or_the_clip_selection() {
        let project = Project::demo();
        let chords = project.tracks.iter().find(|t| t.name == "Chords").unwrap();
        let first = chords.clips[0].id;
        let mut selection = Selection::default();
        selection.clips.insert(first);
        let t = targets(&project, &selection, Bounce::PreFx);
        assert_eq!(t, vec![Target { track: chords.id, clip: first, start: 0.0, end: 32.0 }]);
        selection.time = Some(TimeSelection { start: 24.0, end: 40.0 });
        selection.time_tracks = [chords.id].into();
        let t: Vec<(f64, f64)> = targets(&project, &selection, Bounce::PreFx).iter().map(|t| (t.start, t.end)).collect();
        assert_eq!(t, vec![(24.0, 32.0), (32.0, 40.0)]);
    }

    #[test]
    fn source_keeps_only_the_instrument_path() {
        let project = Project::demo();
        let bass = project.tracks.iter().find(|t| t.name == "Bass").unwrap();
        let target = Target { track: bass.id, clip: bass.clips[0].id, start: 32.0, end: 48.0 };
        let p = source(&project, &target);
        assert_eq!(p.tracks.len(), 1);
        assert!(p.tracks[0].devices.iter().all(|d| matches!(d.kind, DeviceKind::NoteFx | DeviceKind::Instrument)));
        assert_eq!(p.tracks[0].clips.len(), 1);
        assert!(p.master.devices.is_empty() && p.tracks[0].parent.is_none());
    }

    #[test]
    fn bouncing_renders_the_synth_into_a_wav() {
        let project = Project::demo();
        let chords = project.tracks.iter().find(|t| t.name == "Chords").unwrap();
        let target = Target { track: chords.id, clip: chords.clips[0].id, start: 0.0, end: 4.0 };
        let mut plugins = Plugins::new(std::sync::Arc::new(|| {}));
        let mut media = MediaCache::new(std::sync::Arc::new(|| {}));
        let waker: Waker = std::sync::Arc::new(|| {});
        let mut job = Job::new(pieces(&project, &[target], Bounce::PreFx).unwrap());
        let results = loop {
            if let Some(r) = job.poll(&mut plugins, &mut media, &waker) {
                break r.unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let decoded = crate::audio_data::decode(&results[0].path, RATE).unwrap();
        let expected = (project.beats_to_seconds(4.0) * RATE as f64).round() as usize;
        assert_eq!(decoded.len(), expected);
        let peak = decoded.left.iter().fold(0f32, |m, x| m.max(x.abs()));
        let head = decoded.left[..64].iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!(peak > 0.01, "silent bounce");
        assert!(head > 0.0, "start of the bounce was ramped to silence");
        std::fs::remove_file(&results[0].path).unwrap();
    }

    #[test]
    fn applying_replaces_the_midi_span_with_audio() {
        let mut project = Project::demo();
        let index = project.tracks.iter().position(|t| t.name == "Chords").unwrap();
        let (track, clip) = (project.tracks[index].id, project.tracks[index].clips[0].id);
        let target = Target { track, clip, start: 8.0, end: 16.0 };
        let made = apply(&mut project, &[(target, PathBuf::from("/tmp/x.wav"))]);
        let spans: Vec<(ClipKind, f64, f64)> = project.tracks[index].clips.iter().filter(|c| c.end() <= 32.0).map(|c| (c.kind(), c.start, c.end())).collect();
        assert!(spans.contains(&(ClipKind::Midi, 0.0, 8.0)) && spans.contains(&(ClipKind::Midi, 16.0, 32.0)) && spans.contains(&(ClipKind::Audio, 8.0, 16.0)));
        assert_eq!(made.len(), 1);
    }

    const HZ: f32 = RATE as f32;

    fn nothing() -> Waker {
        std::sync::Arc::new(|| {})
    }

    /// Writes `pieces` as mms does.
    fn written(pieces: Vec<Piece>) -> Vec<Written> {
        let (mut plugins, mut media) = (Plugins::new(nothing()), MediaCache::new(nothing()));
        let mut job = Job::new(pieces);
        loop {
            media.poll_audio();
            if let Some(done) = job.poll(&mut plugins, &mut media, &nothing()) {
                return done.unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// What `project` plays from its start for `seconds`, the left side.
    fn played(project: &Project, seconds: f64) -> Vec<f32> {
        let (mut plugins, mut media) = (Plugins::new(nothing()), MediaCache::new(nothing()));
        while crate::render::decoding(project, &mut media) > 0 {
            media.poll_audio();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let (snapshot, _apart) = offline::prepare(project, HZ, &mut plugins, &mut media);
        let mut out = vec![0.0; (seconds * HZ as f64) as usize * 2];
        Offline::new(snapshot, HZ, 0.0).render(&mut out);
        out.chunks_exact(2).map(|f| f[0]).collect()
    }

    /// How loud `b` is where it isn't `a`, in dB.
    fn apart(a: &[f32], b: &[f32]) -> f32 {
        20.0 * a.iter().zip(b).fold(1e-9f32, |most, (a, b)| most.max((a - b).abs())).log10()
    }

    /// Selects `clips`, or what is in `time` on `tracks`, and bounces it after the effects.
    fn after(project: &mut Project, clips: &[Uid], time: Option<(f64, f64)>, tracks: &[Uid]) -> (Vec<Uid>, Vec<String>) {
        let mut selection = Selection::default();
        selection.clips = clips.iter().copied().collect();
        selection.time = time.map(|(start, end)| TimeSelection { start, end });
        selection.time_tracks = tracks.iter().copied().collect();
        let targets = targets(project, &selection, Bounce::PostFx);
        let files = written(pieces(project, &targets, Bounce::PostFx).unwrap());
        apply_after(project, &targets, &files)
    }

    fn device(project: &mut Project, track: Uid, name: &str, set: &[(&str, f32)]) -> Uid {
        let id = project.new_id();
        let mut device = Device::create(name, id).unwrap();
        for (name, to) in set {
            let param = device.params.iter_mut().find(|p| p.name == *name).unwrap_or_else(|| panic!("no {name}"));
            param.value = param.normalize(*to);
        }
        project.track_mut(track).unwrap().insert_device(device);
        id
    }

    /// Notes of `pitch` at `beats`, half a beat long, in a clip `length` beats long at `start`.
    fn notes(project: &mut Project, track: Uid, (start, length): (f64, f64), pitch: u8, beats: &[f64]) -> Uid {
        let mut clip = project.new_clip(ClipKind::Midi, start, length);
        if let ClipContent::Midi(m) = &mut clip.content {
            beats.iter().for_each(|at| _ = m.add(crate::model::Note::new(pitch, *at, 0.5, 0.9)));
        }
        let id = clip.id;
        project.track_mut(track).unwrap().clips.push(clip);
        id
    }

    /// A file of beeps, one a beat, eight beats long at 120.
    fn beeps(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("mms-bounce-{}-{name}.wav", std::process::id()));
        let x: Vec<f32> = (0..RATE * 4).map(|i| {
            let t = (i % (RATE / 2)) as f32 / HZ;
            (t * 330.0 * std::f32::consts::TAU).sin() * 0.4 * (-t * 12.0).exp()
        }).collect();
        crate::audio_data::write_wav(&path, RATE, &x, &x).unwrap();
        path
    }

    /// A kick, and beeps that go through a Limiter, which is late, a Compressor the kick keys and a Delay, with
    /// their faders moved, sent to a Reverb.
    fn song(name: &str) -> (Project, [Uid; 4]) {
        let mut p = Project::empty();
        p.tempo = 120.0;
        let (kick, voice) = (p.add_track("Kick"), p.add_track("Voice"));
        let hall = p.add_return(Some("Hall".into()));
        device(&mut p, hall, "Reverb", &[("Mix", 100.0)]);
        device(&mut p, kick, "Kick Synth", &[]);
        notes(&mut p, kick, (0.0, 16.0), 36, &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0]);
        device(&mut p, voice, "Limiter", &[]);
        let ducked = device(&mut p, voice, "Compressor", &[("Threshold", -40.0), ("Ratio", 8.0)]);
        p.set_key(ducked, Some(AudioSource::Track(kick))).unwrap();
        device(&mut p, voice, "Delay", &[("Feedback", 50.0), ("Mix", 40.0)]);
        let mut clip = p.new_clip(ClipKind::Audio, 1.0, 6.5);
        if let ClipContent::Audio(m) = &mut clip.content {
            m.set_path(beeps(name));
        }
        let id = clip.id;
        let t = p.track_mut(voice).unwrap();
        t.clips.push(clip);
        t.volume.value = t.volume.normalize(-3.0);
        t.pan.value = t.pan.normalize(-20.0);
        t.invert = true;
        let lane = t.ensure_lane(ParamTarget::Volume);
        let (loud, soft) = (t.volume.normalize(0.0), t.volume.normalize(-9.0));
        t.automation[lane].points = vec![crate::model::AutomationPoint::new(0.0, loud), crate::model::AutomationPoint::new(12.0, soft)];
        let send = t.send_mut(hall).unwrap();
        send.amount.value = send.amount.normalize(-6.0);
        p.fit_routing();
        (p, [kick, voice, hall, id])
    }

    #[test]
    fn bounced_after_its_effects_a_song_sounds_the_same() {
        let (mut p, [kick, voice, _, clip]) = song("same");
        let before = played(&p, 12.0);
        assert!(before.iter().any(|x| x.abs() > 0.2));
        let (made, said) = after(&mut p, &[clip], None, &[]);
        assert_eq!((made.len(), said), (1, vec![]));
        let names: Vec<&str> = p.tracks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Kick", "Voice", "Voice (Bounce)", "Hall"]);
        assert!(p.clip(clip).unwrap().muted && p.clip_track(made[0]).unwrap().devices.is_empty());
        let bounce = p.clip(made[0]).unwrap();
        assert!(bounce.start == 1.0 && bounce.end() > 8.5 && bounce.end() < 40.0, "with its echoes: {} to {}", bounce.start, bounce.end());
        let apart = apart(&before, &played(&p, 12.0));
        assert!(apart < -70.0, "{apart} dB apart");
        // As it was heard, whether the track it is keyed by is or not.
        p.track_mut(kick).unwrap().mute = true;
        assert!(p.track(voice).unwrap().clips.len() == 1);
    }

    fn film(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("mms-bounced-{}-{name}.mov", std::process::id()));
        let heard = path.with_extension("wav");
        let sine: Vec<f32> = (0..2 * RATE as usize).map(|i| (std::f32::consts::TAU * 300.0 * i as f32 / RATE as f32).sin() * 0.125).collect();
        crate::audio_data::write_wav(&heard, RATE, &sine, &sine).unwrap();
        let ok = crate::platform::command("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=duration=2:size=160x90:rate=10", "-i"])
            .arg(&heard)
            .args(["-c:v", "prores_ks", "-c:a", "pcm_s16le"])
            .arg(&path)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        path
    }

    fn filmed(name: &str) -> (Project, Uid, Uid) {
        let mut p = Project::empty();
        p.settings.render_height = 144;
        p.settings.render_fps = 10;
        let track = p.add_track("Film");
        let mut clip = p.media_clip(&film(name), 1.0, 3.0).unwrap();
        assert!(clip.content.slices_mut().cut(1.0, (0.0, 4.0)).is_some());
        let id = clip.id;
        p.track_mut(track).unwrap().clips.push(clip);
        (p, track, id)
    }

    fn corner(path: &Path) -> Vec<u8> {
        let out = crate::platform::command("ffmpeg").args(["-v", "error", "-i"]).arg(path).args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgba", "-"]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        out.stdout[..4].to_vec()
    }

    #[test]
    fn a_film_bounced_in_place_is_a_film_with_its_sound_and_fades() {
        let (mut p, track, id) = filmed("place");
        p.clip_mut(id).unwrap().set_end_fades(Some(0.5), None);
        device(&mut p, track, "Chroma Key", &[]);
        let before = played(&p, 2.0);
        let mut selection = Selection::default();
        selection.clips.insert(id);
        let targets = targets(&p, &selection, Bounce::PreFx);
        let files = written(pieces(&p, &targets, Bounce::PreFx).unwrap());
        let done: Vec<_> = targets.into_iter().zip(files.into_iter().map(|f| f.path)).collect();
        let made = apply(&mut p, &done);
        let clip = p.clip(made[0]).unwrap();
        assert_eq!((clip.kind(), clip.start, clip.length, clip.end_fades()), (ClipKind::Video, 1.0, 3.0, (0.5, 0.0)));
        assert!(p.clip(id).is_none() && clip.content.slices().is_empty() && p.track(track).unwrap().devices.len() == 1);
        let info = crate::media_cache::probe(&clip.file().unwrap()).unwrap();
        assert!((info.width, info.height, info.alpha, info.has_audio) == (160, 90, false, true) && (info.duration - 1.5).abs() < 0.11, "{info:?}");
        let now = played(&p, 2.0);
        let ends = 2 * RATE as usize - 64;
        let apart = apart(&before[..ends], &now[..ends]);
        assert!(apart < -60.0, "{apart} dB apart");
    }

    #[test]
    fn a_film_bounced_after_its_effects_has_those_in_it() {
        let (mut p, track, id) = filmed("after");
        device(&mut p, track, "Transform", &[("Scale", 50.0)]);
        let gain = device(&mut p, track, "Utility", &[("Gain", -6.0)]);
        assert!(p.track(track).unwrap().devices.iter().any(|d| d.id == gain));
        let before = played(&p, 2.0);
        let (made, _) = after(&mut p, &[id], None, &[]);
        let clip = p.clip(made[0]).unwrap();
        assert!(clip.kind() == ClipKind::Video && clip.start == 1.0 && p.clip(id).unwrap().muted);
        assert!(p.clip_track(made[0]).unwrap().devices.is_empty());
        let file = clip.file().unwrap();
        let info = crate::media_cache::probe(&file).unwrap();
        assert!((info.width, info.height, info.alpha, info.has_audio) == (256, 144, true, true), "{info:?}");
        assert_eq!(corner(&file)[3], 0, "what the picture leaves free is see-through");
        let now = played(&p, 2.0);
        let ends = 2 * RATE as usize - 64;
        let apart = apart(&before[..ends], &now[..ends]);
        assert!(apart < -60.0, "{apart} dB apart");
    }

    #[test]
    fn a_range_is_cut_out_and_clips_apart_stay_apart() {
        let (mut p, [_, voice, _, clip]) = song("range");
        let (made, _) = after(&mut p, &[], Some((2.0, 4.0)), &[voice]);
        let of = |p: &Project, id: Uid| p.track(id).unwrap().clips.iter().map(|c| (c.start, c.end(), c.muted)).collect::<Vec<_>>();
        assert_eq!(of(&p, voice), [(1.0, 2.0, false), (2.0, 4.0, true), (4.0, 7.5, false)]);
        let bounce = p.clip(made[0]).unwrap();
        assert!(bounce.start == 2.0 && bounce.end() > 5.0);

        // Two clips on one track, far from one another, and a third right after the first; what is muted isn't taken.
        let (mut p, [_, voice, _, _]) = song("runs");
        let first = p.clip(clip).unwrap().trimmed(1.0, 2.0).unwrap();
        let second = Clip { id: p.new_id(), start: 2.0, ..first.clone() };
        let far = Clip { id: p.new_id(), start: 60.0, ..first.clone() };
        let off = Clip { id: p.new_id(), start: 30.0, muted: true, ..first.clone() };
        let ids = [first.id, second.id, far.id, off.id];
        p.track_mut(voice).unwrap().clips = vec![first, second, far, off];
        let before = played(&p, 34.0);
        let (made, _) = after(&mut p, &ids, None, &[]);
        let made: Vec<(f64, f64)> = made.iter().map(|id| p.clip(*id).unwrap()).map(|c| (c.start, c.offset)).collect();
        assert_eq!(made, [(1.0, 0.0), (60.0, 0.0)]);
        let clips = of(&p, p.tracks[2].id);
        assert!(clips[0].1 < 40.0, "nothing is where it is silent: {clips:?}");
        let apart = apart(&before, &played(&p, 34.0));
        assert!(apart < -70.0, "{apart} dB apart");
    }

    #[test]
    fn notes_bounced_after_the_effects_sound_the_same() {
        let mut p = Project::empty();
        p.tempo = 120.0;
        let track = p.add_track("Kick");
        device(&mut p, track, "Quantize", &[]);
        device(&mut p, track, "Kick Synth", &[]);
        device(&mut p, track, "EQ", &[("Band 1 Gain", 6.0)]);
        device(&mut p, track, "Reverb", &[]);
        let clip = notes(&mut p, track, (0.0, 4.0), 36, &[0.03, 0.98, 2.02, 3.01]);
        let before = played(&p, 6.0);
        let (made, _) = after(&mut p, &[clip], None, &[]);
        assert!(p.clip(made[0]).unwrap().end() > 5.0, "with its reverb");
        let apart = apart(&before, &played(&p, 6.0));
        assert!(apart < -70.0, "{apart} dB apart");
    }

    #[test]
    fn what_listened_to_all_a_track_plays_listens_to_its_bounce() {
        let (mut p, [kick, voice, ..]) = song("listen");
        // With what is late in the song its slices start elsewhere, and a note may be a sample from where it was.
        p.track_mut(voice).unwrap().devices.retain(|d| d.name != "Limiter");
        let clip = p.track(kick).unwrap().clips[0].id;
        let before = played(&p, 6.0);
        let mut part = p.clone();
        let (_, said) = after(&mut p, &[clip], None, &[]);
        assert!(said.is_empty(), "{said:?}");
        let key = |p: &Project| p.track(voice).unwrap().devices.iter().find_map(|d| d.sidechain).unwrap();
        assert_eq!(key(&p), AudioSource::Track(p.tracks[1].id));
        let apart = apart(&before, &played(&p, 6.0));
        assert!(apart < -70.0, "{apart} dB apart");
        // Where the track still plays some of it, that is said.
        let (_, said) = after(&mut part, &[], Some((0.0, 4.0)), &[kick]);
        assert_eq!((key(&part), said), (AudioSource::Track(kick), vec!["Voice still listens to Kick, where what was bounced is muted".to_string()]));
    }

    #[test]
    fn a_tail_without_an_end_is_cut_and_only_what_is_needed_is_played() {
        let (mut p, [_, voice, _, clip]) = song("tail");
        p.track_mut(voice).unwrap().devices.clear();
        device(&mut p, voice, "Freeze", &[]);
        let targets = [Target { track: voice, clip, start: 1.0, end: 7.5 }];
        assert_eq!(after_devices(&p, voice, &targets).tracks.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Voice", "Bounce"]);
        let piece = pieces(&p, &targets, Bounce::PostFx).unwrap().remove(0);
        let mut endless = piece.clone();
        let hum = endless.project.tracks[0].id;
        endless.project.track_mut(hum).unwrap().devices.clear();
        device(&mut endless.project, hum, "Polysynth", &[]);
        let mut held = endless.project.new_clip(ClipKind::Midi, 0.0, 400.0);
        if let ClipContent::Midi(m) = &mut held.content {
            m.add(crate::model::Note::new(60, 0.0, 400.0, 0.9));
        }
        endless.project.track_mut(hum).unwrap().clips = vec![held];
        let done = written(vec![endless]).remove(0);
        assert!(done.cut && (done.end - 7.5 - LONGEST * 2.0).abs() < 0.01, "{done:?}");
        let sound = crate::audio_data::decode(&done.path, RATE).unwrap();
        assert!(sound.left[sound.len() - 10..].iter().all(|x| x.abs() < 1e-3));
    }

    /// Clicks as a note begins, `LATE` samples after, once it is loaded.
    struct Clicks {
        loaded: std::time::Instant,
        due: std::collections::VecDeque<u64>,
        at: u64,
    }

    const LATE: u32 = 110;

    impl crate::audio::dsp::PluginProcessor for Clicks {
        fn process(&mut self, ctx: &crate::audio::dsp::Context, notes: &[crate::audio::dsp::NoteOn], _: &[f32], buf: &mut crate::audio::dsp::Block, _: Option<&crate::audio::dsp::Block>) {
            if std::time::Instant::now() >= self.loaded {
                self.due.extend(notes.iter().filter(|n| !n.is_off()).map(|n| self.at + ctx.sample_at(n.beat) as u64 + LATE as u64));
            }
            for i in 0..ctx.len {
                if self.due.front().is_some_and(|due| *due <= self.at + i as u64) {
                    self.due.pop_front();
                    (buf.l[i], buf.r[i]) = (1.0, 1.0);
                }
            }
            self.at += ctx.len as u64;
        }
        fn release_all(&mut self) {}
        fn stop(&mut self) {}
    }

    /// When each click falls in what `project` plays at `rate`, in seconds, by `play`.
    fn clicks(project: &Project, id: Uid, rate: f32, play: impl FnOnce(Box<Snapshot>) -> Vec<f32>) -> Vec<f64> {
        let (mut plugins, mut media) = (Plugins::new(nothing()), MediaCache::new(nothing()));
        crate::plugin::fake::late(plugins.here(), id, LATE);
        let (mut snapshot, _apart) = offline::prepare(project, rate, &mut plugins, &mut media);
        assert_eq!(snapshot.latency, LATE);
        let slot = snapshot.tracks.iter_mut().flat_map(|t| &mut t.devices).find(|s| s.id == id).unwrap();
        let clicks = Clicks { loaded: std::time::Instant::now() + std::time::Duration::from_millis(600), due: Default::default(), at: 0 };
        slot.processor = Some(crate::audio::dsp::Processor::Plugin(Box::new(clicks)));
        (slot.enabled, slot.plays) = (true, true);
        play(snapshot).iter().enumerate().filter(|(_, x)| x.abs() > 0.5).map(|(i, _)| i as f64 / rate as f64).collect()
    }

    /// As in the report: Quantize before a plugin that is 110 samples late and still loads its sound when it says
    /// it is loaded, in a song played at 44.1 kHz.
    #[test]
    fn a_bounce_has_every_note_the_song_does_where_it_does() {
        let mut p = Project::empty();
        p.tempo = 120.0;
        let track = p.add_track("Kick");
        device(&mut p, track, "Quantize", &[("Grid", 2.0), ("Forgiveness", 0.0)]);
        let id = p.new_id();
        let mut plugin = Device::create("Polysynth", id).unwrap();
        plugin.plugin = Some(crate::model::PluginRef { format: crate::model::PluginFormat::Vst3, id: "clicks".into(), path: "/nowhere".into(), state: None });
        p.track_mut(track).unwrap().insert_device(plugin);
        // The first a little before the beat, as played: from where it is in the clip it goes back to its start.
        let clip = notes(&mut p, track, (0.0, 16.0), 36, &[0.07, 0.94, 2.03, 2.96, 4.05, 4.9, 6.1, 7.02]);
        p.clip_mut(clip).unwrap().loop_region = Some((0.0, 8.0));
        let whole: fn(&mut Clip) = |_| {};
        let moved: fn(&mut Clip) = |c| (c.start, c.offset, c.length) = (4.0, 2.0, 12.0);
        for change in [whole, moved] {
            let mut p = p.clone();
            change(p.clip_mut(clip).unwrap());
            let song = clicks(&p, id, 44100.0, |mut snapshot| {
                crate::audio::ready::wait(&mut snapshot, 44100.0, 0.0, &|| false);
                let mut out = vec![0.0; 44100 * 2 * 9];
                Offline::new(snapshot, 44100.0, 0.0).render(&mut out);
                out.chunks_exact(2).map(|f| f[0]).collect()
            });
            let (start, end) = (p.clip(clip).unwrap().start, p.clip(clip).unwrap().end());
            assert_eq!(song.len(), (end - start) as usize, "one a beat: {song:?}");
            for (from, to) in [(start, end), (start, start + 8.0), (start + 3.0, start + 9.0)] {
                let piece = pieces(&p, &[Target { track, clip, start: from, end: to }], Bounce::PreFx).unwrap().remove(0);
                let bounce = clicks(&piece.project, id, HZ, |snapshot| render(&piece, snapshot).remove(0).left);
                let there: Vec<f64> = song.iter().map(|t| t - from / 2.0).filter(|t| *t > -1e-3 && *t < (to - from) / 2.0 - 1e-3).collect();
                assert_eq!(bounce.len(), there.len(), "from {from} to {to}: {bounce:?} for {there:?}");
                assert!(bounce.iter().zip(&there).all(|(a, b)| (a - b).abs() < 5e-5), "from {from} to {to}: {bounce:?} for {there:?}");
            }
        }
    }
}
