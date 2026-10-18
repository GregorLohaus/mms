use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::model::{AudioExport, ClipContent, Project, Uid};

pub struct Job {
    pub dir: PathBuf,
    pub name: String,
    rx: Receiver<Result<PathBuf, String>>,
}

impl Job {
    pub fn poll(&self) -> Option<Result<PathBuf, String>> {
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(format!("export of {} failed", self.name))),
        }
    }
}

pub enum Export {
    Done(PathBuf),
    Pending(Job),
}

fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c == '/' || c == '\0' || c.is_control() { '_' } else { c })
        .collect();
    let trimmed = cleaned.trim().trim_start_matches('.');
    if trimmed.is_empty() { "clip".into() } else { trimmed.into() }
}

pub fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let stem = sanitize(stem);
    let mut path = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem} {n}.{ext}"));
        n += 1;
    }
    path
}

pub fn export_clip(project: &Project, clip: Uid, dir: &Path) -> Result<Export, String> {
    let clip = project.clip(clip).ok_or("clip no longer exists")?;
    if !dir.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    match &clip.content {
        ClipContent::Midi(midi) => {
            let notes: Vec<_> = midi
                .notes
                .iter()
                .filter_map(|n| {
                    let start = n.start - clip.offset;
                    if start < 0.0 || start >= clip.length {
                        return None;
                    }
                    let mut n = n.clone();
                    n.start = start;
                    n.length = n.length.min(clip.length - start);
                    Some(n)
                })
                .collect();
            let bytes = crate::midi_file::write(&notes, project.tempo, project.beats_per_bar, clip.length);
            let path = unique_path(dir, &clip.name, "mid");
            std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(Export::Done(path))
        }
        ClipContent::Audio(media) | ClipContent::Video(media) => {
            let source = media.path.clone().ok_or("clip has no media to export")?;
            let video = matches!(clip.content, ClipContent::Video(_));
            let start = project.beats_to_seconds(clip.offset.max(0.0));
            let length = project.beats_to_seconds(clip.length);
            let settings = &project.settings;
            let ext = if video { "mp4" } else { settings.audio_export.key() };
            let path = unique_path(dir, &clip.name, ext);
            let mut cmd = Command::new("ffmpeg");
            cmd.args(["-v", "error", "-nostdin", "-y", "-ss", &format!("{start:.4}"), "-i"])
                .arg(&source)
                .args(["-t", &format!("{length:.4}")]);
            if video {
                cmd.args([
                    "-c:v",
                    "libx264",
                    "-preset",
                    "veryfast",
                    "-crf",
                    &settings.video_quality.to_string(),
                    "-pix_fmt",
                    "yuv420p",
                    "-c:a",
                    "aac",
                    "-b:a",
                    "192k",
                ]);
            } else {
                cmd.arg("-vn");
                match settings.audio_export {
                    AudioExport::Wav => cmd.args(["-c:a", "pcm_s16le"]),
                    AudioExport::Flac => cmd.args(["-c:a", "flac"]),
                };
            }
            cmd.arg(&path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
            let (tx, rx) = channel();
            let target = path.clone();
            std::thread::spawn(move || {
                let result = match cmd.output() {
                    Ok(out) if out.status.success() => Ok(target),
                    Ok(out) => {
                        let _ = std::fs::remove_file(&target);
                        Err(String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("ffmpeg failed").to_string())
                    }
                    Err(e) => Err(format!("ffmpeg: {e}")),
                };
                let _ = tx.send(result);
            });
            Ok(Export::Pending(Job {
                dir: dir.to_path_buf(),
                name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                rx,
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ClipKind, Note};

    #[test]
    fn midi_clip_exports_visible_window() {
        let dir = std::env::temp_dir().join(format!("mms-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut project = Project::empty();
        let t = project.add_track("A");
        let mut clip = project.new_clip(ClipKind::Midi, 8.0, 2.0);
        clip.offset = 1.0;
        clip.name = "My/Clip".into();
        if let ClipContent::Midi(m) = &mut clip.content {
            m.add(Note::new(60, 0.0, 1.0, 0.8));
            m.add(Note::new(62, 1.5, 4.0, 0.8));
            m.add(Note::new(64, 2.5, 0.5, 0.8));
        }
        let id = clip.id;
        project.track_mut(t).unwrap().clips.push(clip);
        let Export::Done(path) = export_clip(&project, id, &dir).unwrap() else { panic!("expected sync export") };
        assert_eq!(path.file_name().unwrap(), "My_Clip.mid");
        let back = crate::midi_file::read(&std::fs::read(&path).unwrap()).unwrap();
        let summary: Vec<(u8, f64, f64)> = back.notes.iter().map(|n| (n.pitch, n.start, n.length)).collect();
        assert_eq!(summary, vec![(62, 0.5, 1.5), (64, 1.5, 0.5)]);
        assert_eq!(back.length, 2.0);
        let again = export_clip(&project, id, &dir).unwrap();
        assert!(matches!(again, Export::Done(p) if p.file_name().unwrap() == "My_Clip 2.mid"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
