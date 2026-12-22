use std::path::{Path, PathBuf};
use std::process::Stdio;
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
            let mut notes = Vec::new();
            for piece in clip.pieces() {
                let span = piece.end - piece.start;
                for n in &midi.notes {
                    let rel = n.start - piece.content;
                    if rel < 0.0 || rel >= span {
                        continue;
                    }
                    let mut n = n.clone();
                    n.start = piece.start - clip.start + rel;
                    n.length = n.length.min(span - rel);
                    notes.push(n);
                }
            }
            let bytes = crate::midi_file::write(&notes, project.tempo, project.beats_per_bar, clip.length);
            let path = unique_path(dir, &clip.name, "mid");
            std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(Export::Done(path))
        }
        ClipContent::Animation(_) => Err("an animation clip has no file of its own; render the song to take its picture out".into()),
        ClipContent::Audio(media) | ClipContent::Video(media) => {
            let source = media.path.clone().ok_or("clip has no media to export")?;
            let video = matches!(clip.content, ClipContent::Video(_));
            let start = project.beats_to_seconds(clip.offset.max(0.0));
            let length = project.beats_to_seconds(clip.length);
            let settings = crate::config::settings();
            let ext = if video { "mp4" } else { settings.audio_export.key() };
            let path = unique_path(dir, &clip.name, ext);
            let pieces = clip.pieces();
            let output = crate::ffmpeg::Output::new(&path)?;
            let info = if video { Some(crate::media_cache::probe(&source)?) } else { None };
            let mut cmd = crate::platform::command("ffmpeg");
            cmd.args(["-v", "error", "-nostdin", "-y"]);
            if pieces.len() > 1 {
                let audio = info.is_none_or(|i| i.has_audio);
                let mut graph = String::new();
                let mut inputs = String::new();
                for (i, p) in pieces.iter().enumerate() {
                    let from = project.beats_to_seconds(p.content.max(0.0));
                    let span = project.beats_to_seconds(p.end - p.start);
                    if video {
                        graph.push_str(&format!("[0:v]trim=start={from:.4}:duration={span:.4},setpts=PTS-STARTPTS[v{i}];"));
                        inputs.push_str(&format!("[v{i}]"));
                    }
                    if audio {
                        graph.push_str(&format!("[0:a]atrim=start={from:.4}:duration={span:.4},asetpts=PTS-STARTPTS[a{i}];"));
                        inputs.push_str(&format!("[a{i}]"));
                    }
                }
                let (v, a) = (video as u8, audio as u8);
                graph.push_str(&format!("{inputs}concat=n={}:v={v}:a={a}", pieces.len()));
                if video {
                    graph.push_str("[vout]");
                }
                if audio {
                    graph.push_str("[aout]");
                }
                crate::ffmpeg::input(&mut cmd, &source)?;
                cmd.args(["-filter_complex", &graph]);
                if video {
                    cmd.args(["-map", "[vout]"]);
                }
                if audio {
                    cmd.args(["-map", "[aout]"]);
                }
            } else {
                cmd.args(["-ss", &format!("{start:.4}")]);
                crate::ffmpeg::input(&mut cmd, &source)?;
                cmd.args(["-t", &format!("{length:.4}")]);
            }
            if let Some(info) = info {
                let picture = crate::ffmpeg::Picture { width: info.width, height: info.height, fps: info.fps };
                cmd.args(crate::ffmpeg::h264(settings.video_quality, "veryfast", picture)).args(["-c:a", "aac", "-b:a", "192k"]);
            } else {
                cmd.arg("-vn");
                match settings.audio_export {
                    AudioExport::Wav => cmd.args(["-c:a", "pcm_s16le"]),
                    AudioExport::Flac => cmd.args(["-c:a", "flac"]),
                };
            }
            cmd.arg(output.path()).stdout(Stdio::null()).stderr(Stdio::piped());
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let result = match cmd.output() {
                    Ok(out) if out.status.success() => output.finish(),
                    Ok(out) => Err(String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("ffmpeg failed").to_string()),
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
    fn video_clip_exports_its_pieces() {
        let dir = std::env::temp_dir().join(format!("mms-export-video-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("source.mp4");
        let picture = crate::ffmpeg::Picture { width: 160, height: 90, fps: 10.0 };
        let made = crate::platform::command("ffmpeg")
            .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", "testsrc2=duration=2:size=160x90:rate=10"])
            .args(crate::ffmpeg::h264(20, "veryfast", picture))
            .arg(&source)
            .status()
            .unwrap();
        assert!(made.success());
        let mut project = Project::empty();
        project.tempo = 60.0;
        let track = project.add_track("V");
        let mut clip = project.media_clip(&source, 0.0, 1.0).unwrap();
        clip.length = 1.0;
        let id = clip.id;
        project.track_mut(track).unwrap().clips.push(clip);
        for (length, loop_region) in [(1.0, None), (1.5, Some((0.0, 0.5)))] {
            let clip = project.clip_mut(id).unwrap();
            (clip.length, clip.loop_region) = (length, loop_region);
            let Export::Pending(job) = export_clip(&project, id, &dir).unwrap() else { panic!("expected a job") };
            let path = loop {
                if let Some(result) = job.poll() {
                    break result.unwrap();
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            };
            let info = crate::media_cache::probe(&path).unwrap();
            assert!(info.has_video && !info.has_audio && (info.duration - length).abs() < 0.11, "{info:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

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
        if let Some(c) = project.clip_mut(id) {
            c.offset = 0.0;
            c.length = 3.0;
            c.loop_region = Some((0.0, 1.0));
        }
        let Export::Done(looped) = export_clip(&project, id, &dir).unwrap() else { panic!() };
        let back = crate::midi_file::read(&std::fs::read(&looped).unwrap()).unwrap();
        let summary: Vec<(u8, f64, f64)> = back.notes.iter().map(|n| (n.pitch, n.start, n.length)).collect();
        assert_eq!(summary, vec![(60, 0.0, 1.0), (60, 1.0, 1.0), (60, 2.0, 1.0)]);
        if let Some(c) = project.clip_mut(id) {
            c.offset = 1.0;
            c.length = 2.0;
            c.loop_region = None;
        }
        let again = export_clip(&project, id, &dir).unwrap();
        assert!(matches!(again, Export::Done(p) if p.file_name().unwrap() == "My_Clip 3.mid"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
