use std::path::PathBuf;

use crate::media_cache::MediaCache;
use crate::model::{ClipContent, ClipKind, Project, Uid};

/// Asks for a file of `kind`, under `title`.
pub fn pick(kind: ClipKind, title: &str) -> Option<PathBuf> {
    crate::platform::file_dialog()
        .set_title(title)
        .add_filter(format!("{} files", kind.label()), kind.extensions())
        .add_filter("All files", &["*"])
        .pick_file()
        .inspect(|path| crate::sandbox::keep(path))
}

/// What a Drum Machine or a Sampler takes as a sample: audio, or a film.
fn samples() -> impl Iterator<Item = &'static str> {
    [ClipKind::Audio, ClipKind::Video].into_iter().flat_map(ClipKind::extensions).copied()
}

/// Asks for one sample for a Drum Machine or a Sampler, under `title`.
pub fn pick_sample(title: &str) -> Option<PathBuf> {
    let kinds: Vec<&str> = samples().collect();
    crate::platform::file_dialog().set_title(title).add_filter("Audio and video files", &kinds).add_filter("All files", &["*"]).pick_file().inspect(|path| crate::sandbox::keep(path))
}

/// Asks for samples for a Sampler, or an SFZ instrument.
pub fn pick_samples() -> Vec<PathBuf> {
    let kinds: Vec<&str> = samples().chain(["sfz"]).collect();
    crate::platform::file_dialog().set_title("Add samples").add_filter("Audio, video and SFZ instruments", &kinds).add_filter("All files", &["*"]).pick_files().unwrap_or_default()
}

/// Asks for a folder, under `title`.
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    crate::platform::file_dialog().set_title(title).pick_folder()
}

pub fn import_file(
    project: &mut Project,
    media: &mut MediaCache,
    track: Option<usize>,
    beat: f64,
    path: &std::path::Path,
) -> Result<Uid, String> {
    let stem = path
        .file_stem()
        .map_or("Clip".to_string(), |s| s.to_string_lossy().into_owned());
    let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    let midi = ClipKind::Midi.extensions().contains(&ext.as_str());
    if !midi && ClipKind::from_path(path).is_none() {
        return Err(format!("{} is not an audio, video or MIDI file", path.display()));
    }
    let index = project.track_for_clip(track, &stem);
    if midi {
        let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let imported = crate::midi_file::read(&data)?;
        let bar = project.beats_per_bar as f64;
        let length = ((imported.length / bar).ceil() * bar).max(bar);
        let mut clip = project.new_clip(ClipKind::Midi, beat, length);
        clip.name = stem;
        if let ClipContent::Midi(m) = &mut clip.content {
            m.notes = imported.notes;
        }
        let id = clip.id;
        project.tracks[index].clips.push(clip);
        return Ok(id);
    }
    let clip = project
        .media_clip(path, beat, project.beats_per_bar as f64 * 4.0)
        .ok_or("unsupported media")?;
    let id = clip.id;
    project.tracks[index].clips.push(clip);
    fit_length(project, id, media);
    Ok(id)
}

pub fn fit_length(project: &mut Project, clip_id: Uid, video: &mut MediaCache) {
    let tempo = project.tempo;
    let Some(clip) = project.clip_mut(clip_id) else { return };
    let (ClipContent::Audio(media) | ClipContent::Video(media)) = &clip.content else { return };
    let Some(info) = media.path.as_deref().and_then(|p| video.info_blocking(p)) else { return };
    if info.duration > 0.0 {
        clip.length = (crate::model::seconds_to_beats(info.duration, tempo) - clip.offset.max(0.0)).max(1.0 / 32.0);
    }
}

/// Has the tempo of an imported audio or video clip found, to stretch it to the song's.
pub fn queue_auto_stretch(project: &Project, session: &mut crate::session::Session, id: Uid) {
    if crate::config::settings().auto_stretch && project.clip(id).is_some_and(|c| matches!(c.kind(), ClipKind::Audio | ClipKind::Video)) {
        session.auto_stretch.push(id);
    }
}
