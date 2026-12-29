use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::audio::offline::{self, Offline};
use crate::media_cache::MediaCache;
use crate::model::{Clip, ClipContent, ClipKind, DeviceKind, ParamTarget, Project, Uid};
use crate::plugin::{Apart, Plugins, Waker};
use crate::session::Selection;

const RATE: u32 = 48000;
const PREROLL: usize = 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub track: Uid,
    pub clip: Uid,
    pub start: f64,
    pub end: f64,
}

pub fn targets(project: &Project, selection: &Selection) -> Vec<Target> {
    let mut out = Vec::new();
    for track in project.tracks.iter().filter(|t| t.takes_clips()) {
        for c in track.clips.iter().filter(|c| c.kind() == ClipKind::Midi) {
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
    let master = &mut p.master;
    master.devices.clear();
    master.automation.clear();
    master.volume.value = master.volume.normalize(0.0);
    master.pan.value = master.pan.normalize(0.0);
    master.mute = false;
    if let Some(track) = p.tracks.first_mut() {
        track.parent = None;
        track.mute = false;
        track.solo = false;
        track.sends.clear();
        track.clips.retain(|c| c.id == target.clip);
        track.devices.retain(|d| matches!(d.kind, DeviceKind::NoteFx | DeviceKind::Instrument));
        let kept: HashSet<Uid> = track.devices.iter().map(|d| d.id).collect();
        track.automation.retain(|l| matches!(l.target, ParamTarget::Device { device, .. } if kept.contains(&device)));
        track.volume.value = track.volume.normalize(0.0);
        track.pan.value = track.pan.normalize(0.0);
    }
    p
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
pub struct Piece {
    pub project: Project,
    pub start: f64,
    pub end: f64,
    /// What the file is called, but for its ending.
    pub name: String,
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
        Self { project, start, end, name }
    }
}

/// Files being written, once what they play is decoded and its plugins are loaded.
pub struct Job {
    waiting: Vec<Piece>,
    rx: Option<Receiver<Result<Vec<PathBuf>, String>>>,
    /// The plugins of each piece.
    apart: Vec<Apart>,
}

impl Job {
    pub fn new(pieces: Vec<Piece>) -> Self {
        Self { waiting: pieces, rx: None, apart: Vec::new() }
    }

    /// Goes on with it. When it is done, gives the files, one for each piece in order.
    pub fn poll(&mut self, plugins: &mut Plugins, media: &mut MediaCache, waker: &Waker) -> Option<Result<Vec<PathBuf>, String>> {
        if let Some(rx) = &self.rx {
            return match rx.try_recv() {
                Ok(done) => Some(done),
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
fn write(pieces: Vec<Piece>, apart: &mut [Apart], plugins: &mut Plugins, media: &mut MediaCache, waker: Waker) -> Result<Receiver<Result<Vec<PathBuf>, String>>, String> {
    let mut work = Vec::new();
    for (Piece { project, start, end, name }, apart) in pieces.iter().zip(apart) {
        let snapshot = offline::prepare_with(apart, project, RATE as f32, plugins, media);
        let lead = (PREROLL as f64 / RATE as f64 / project.beats_to_seconds(1.0)).min(*start);
        let frames = (project.beats_to_seconds(end - start) * RATE as f64).round() as usize;
        let skip = (project.beats_to_seconds(lead) * RATE as f64).round() as usize;
        work.push((snapshot, start - lead, skip, frames, new_file(name, "wav")?));
    }
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name("bounce".into())
        .spawn(move || {
            let mut done = Vec::new();
            let mut result = Ok(());
            for (mut snapshot, from, skip, frames, path) in work {
                crate::audio::ready::wait(&mut snapshot, RATE as f32, from, &|| false);
                let mut engine = Offline::new(snapshot, RATE as f32, from);
                let total = skip + frames;
                let (mut left, mut right) = (Vec::with_capacity(total), Vec::with_capacity(total));
                let mut block = vec![0f32; 1024 * 2];
                while left.len() < total {
                    let n = (total - left.len()).min(1024);
                    engine.render(&mut block[..n * 2]);
                    for f in block[..n * 2].chunks_exact(2) {
                        left.push(f[0]);
                        right.push(f[1]);
                    }
                }
                if let Err(e) = crate::audio_data::write_wav(&path, RATE, &left[skip..], &right[skip..]) {
                    result = Err(format!("{}: {e}", path.display()));
                    break;
                }
                done.push(path);
            }
            let _ = tx.send(result.map(|_| done));
            waker();
        })
        .map_err(|e| e.to_string())?;
    Ok(rx)
}

/// What to write to bounce `targets` in place.
pub fn pieces(project: &Project, targets: &[Target]) -> Result<Vec<Piece>, String> {
    if targets.is_empty() {
        return Err("Select MIDI clips or a time range to bounce".into());
    }
    let name = |t: &Target| project.clip(t.clip).map_or(String::new(), |c| c.name.clone());
    Ok(targets.iter().map(|t| Piece { project: source(project, t), start: t.start, end: t.end, name: name(t) }).collect())
}

pub fn apply(project: &mut Project, results: &[(Target, PathBuf)]) -> Vec<Uid> {
    let mut made = Vec::new();
    for (target, path) in results {
        let Some(clip) = project.clip(target.clip).cloned() else { continue };
        let mut inside = target.clip;
        if target.start > clip.start + 1e-9
            && let Some(right) = project.split_clip(inside, target.start)
        {
            inside = right;
        }
        if target.end < clip.end() - 1e-9 {
            project.split_clip(inside, target.end);
        }
        project.remove_clips(&[inside]);
        let mut audio = project.new_clip(ClipKind::Audio, target.start, target.end - target.start);
        audio.name = format!("{} (Bounce)", clip.name);
        audio.color = clip.color;
        if let ClipContent::Audio(m) = &mut audio.content {
            m.set_path(path.clone());
        }
        made.push(audio.id);
        if let Some(track) = project.track_mut(target.track) {
            track.clips.push(audio);
        }
    }
    made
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
        let t = targets(&project, &selection);
        assert_eq!(t, vec![Target { track: chords.id, clip: first, start: 0.0, end: 32.0 }]);
        selection.time = Some(TimeSelection { start: 24.0, end: 40.0 });
        selection.time_tracks = [chords.id].into();
        let t: Vec<(f64, f64)> = targets(&project, &selection).iter().map(|t| (t.start, t.end)).collect();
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
        let mut job = Job::new(pieces(&project, &[target]).unwrap());
        let results = loop {
            if let Some(r) = job.poll(&mut plugins, &mut media, &waker) {
                break r.unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let decoded = crate::audio_data::decode(&results[0], RATE).unwrap();
        let expected = (project.beats_to_seconds(4.0) * RATE as f64).round() as usize;
        assert_eq!(decoded.len(), expected);
        let peak = decoded.left.iter().fold(0f32, |m, x| m.max(x.abs()));
        let head = decoded.left[..64].iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!(peak > 0.01, "silent bounce");
        assert!(head > 0.0, "start of the bounce was ramped to silence");
        std::fs::remove_file(&results[0]).unwrap();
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
}
