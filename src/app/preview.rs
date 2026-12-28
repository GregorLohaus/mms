//! Playing the file selected in the browser: stretched to the song's tempo as little as can be,
//! looped (a whole number of grid steps long) and started on the song's next beat. Its tempo is
//! found and the loop made in the background first.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::audio_data::AudioBuffer;
use crate::model::StretchMode;
use crate::session::{PreviewCommand, PreviewTake};

/// How many files played last are kept ready to be played again.
const RECENT: usize = 32;

/// What a loop is made from: the file, how it plays and the output's rate.
#[derive(Clone, PartialEq)]
struct Key {
    path: PathBuf,
    take: PreviewTake,
    rate: u32,
}

#[derive(Default)]
pub(super) struct Previewer {
    /// The file to play once its loop is made, and from where (beats of the loop; None starts it
    /// on the song's next beat).
    wanted: Option<(PathBuf, Option<f64>)>,
    /// A loop being made.
    making: Option<(Key, Receiver<AudioBuffer>)>,
    /// The last loop made. The engine plays the same buffer, so it never frees it.
    made: Option<(Key, Arc<AudioBuffer>)>,
    /// Loops made before, kept until the engine has let go of them.
    old: Vec<Arc<AudioBuffer>>,
    /// The files played last, the last at the end: those before them are let go of, for one can go
    /// through thousands.
    recent: VecDeque<PathBuf>,
}

impl super::App {
    /// How the previewed file plays, once its sound is decoded and its tempo looked for.
    fn preview_take(&mut self, path: &std::path::Path) -> Option<PreviewTake> {
        let buffer = self.video.audio(path);
        // A file without sound (a silent video) still loops, for its picture.
        let silent = buffer.is_none() && self.video.audio_error(path).is_some();
        let duration = match &buffer {
            Some(b) => b.duration(),
            None if silent => self.video.info(path)?.duration,
            None => return None,
        };
        let found = if silent { None } else { self.video.beat_grid(path)?.map(|g| g.bpm) };
        let found = crate::model::tempo_of(found, crate::model::named_tempo(path));
        Some(PreviewTake::new(found, duration, self.project.tempo, self.session.snap()))
    }

    fn keep_recent(&mut self, path: &std::path::Path) {
        let recent = &mut self.previewer.recent;
        recent.retain(|p| p != path);
        recent.push_back(path.to_path_buf());
        if recent.len() > RECENT
            && let Some(old) = recent.pop_front()
        {
            self.video.spare(&old);
        }
    }

    pub(super) fn sync_preview(&mut self) {
        self.previewer.old.retain(|b| Arc::strong_count(b) > 1);
        // Turned in the panel, the settings or by an agent, it is heard at once.
        self.audio.set_preview_volume(crate::config::settings().preview_volume);
        match self.session.preview_command.take() {
            Some(PreviewCommand::Play(path, from)) => {
                self.keep_recent(&path);
                self.previewer.wanted = Some((path, from));
            }
            Some(PreviewCommand::Stop) => {
                self.previewer.wanted = None;
                self.audio.preview_stop();
            }
            None => {}
        }
        let Some(path) = self.session.preview_file.as_ref().map(|p| p.path.clone()) else {
            self.previewer.wanted = None;
            return;
        };
        let take = self.preview_take(&path);
        let rate = self.audio.output_rate();
        if let Some(preview) = &mut self.session.preview_file {
            preview.take = take;
            if preview.playing
                && let (Some(take), Some(rate), Some(frame)) = (take, rate, self.audio.preview_frame())
                && self.previewer.wanted.is_none()
            {
                preview.at = Some(take.beat(frame, rate));
            }
        }
        let Some((wanted, from)) = self.previewer.wanted.clone() else { return };
        if wanted != path || !self.session.preview_file.as_ref().is_some_and(|p| p.playing) {
            self.previewer.wanted = None;
            return;
        }
        let (Some(take), Some(rate)) = (take, rate) else { return };
        let key = Key { path: path.clone(), take, rate };
        let frames = take.frames(rate);
        let buffer = match &self.previewer.made {
            Some((made, buffer)) if *made == key => buffer.clone(),
            _ => {
                if self.previewer.making.as_ref().is_none_or(|(making, _)| *making != key) {
                    let source = self.video.audio(&path);
                    let (tx, rx) = channel();
                    let waker = self.waker.clone();
                    std::thread::spawn(move || {
                        let buffer = match source {
                            // Stretched in the mode stretching sounds best in, unless it plays as it is.
                            Some(source) => {
                                let mode = if (take.speed - 1.0).abs() < 1e-4 { StretchMode::Off } else { StretchMode::Tonal };
                                crate::audio::stretch::render_loop(&source, rate, take.speed, frames, mode)
                            }
                            None => AudioBuffer::new(rate, Vec::new(), Vec::new()),
                        };
                        let _ = tx.send(buffer);
                        waker();
                    });
                    self.previewer.making = Some((key, rx));
                    return;
                }
                let Some((_, rx)) = &self.previewer.making else { return };
                match rx.try_recv() {
                    Ok(buffer) => {
                        let buffer = Arc::new(buffer);
                        let (key, _) = self.previewer.making.take().unwrap();
                        if let Some((_, old)) = self.previewer.made.replace((key, buffer.clone())) {
                            self.previewer.old.push(old);
                        }
                        buffer
                    }
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => {
                        self.previewer.making = None;
                        self.previewer.wanted = None;
                        return;
                    }
                }
            }
        };
        self.previewer.wanted = None;
        let start = from.map_or(0, |beat| (crate::model::beats_to_seconds(beat, take.tempo) * rate as f64).round() as usize);
        self.audio.preview_loop(buffer, frames, start, from.is_none());
        if let Some(preview) = &mut self.session.preview_file {
            preview.at = from;
        }
    }
}
