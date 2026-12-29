//! The file a clip is as a sample: what of its own is heard of it, its trims, slices, stretching,
//! fades, gain and changed notes in it, and past none of its track's devices. The file it plays
//! itself where that is all of it as it is, else one written in the background: a WAV, or for a
//! video clip a video, as samplers show the pictures of what they play.

use std::path::PathBuf;

use crate::bounce::{self, Piece};
use crate::media_cache::MediaCache;
use crate::model::{Clip, ClipKind, Project, Uid, seconds_per_beat};
use crate::plugin::{Plugins, Waker};
use crate::render::ClipRender;

pub struct Sample(State);

enum State {
    File(PathBuf),
    Sound(bounce::Job),
    Film(Box<ClipRender>),
}

/// Whether a clip can be a sample: it plays a file.
pub fn sounds(clip: &Clip) -> bool {
    matches!(clip.kind(), ClipKind::Audio | ClipKind::Video)
}

impl Sample {
    pub fn start(project: &Project, clip: Uid, media: &mut MediaCache) -> Result<Self, String> {
        let track = project.clip_track(clip).ok_or("the clip is gone")?.id;
        let clip = project.clip(clip).ok_or("the clip is gone")?;
        if !sounds(clip) {
            return Err(format!("{} plays no file to take as a sample", clip.name));
        }
        let file = clip.file().ok_or("the clip has no file")?;
        let info = media.info_blocking(&file).ok_or_else(|| format!("{} can't be read", file.display()))?;
        if clip.plays_all_of(info.duration, seconds_per_beat(project.tempo)) {
            return Ok(Self(State::File(file)));
        }
        let piece = Piece::of_clip(project, track, clip.clone());
        if clip.kind() == ClipKind::Audio {
            return Ok(Self(State::Sound(bounce::Job::new(vec![piece]))));
        }
        let path = bounce::new_file(&clip.name, "mp4")?;
        Ok(Self(State::Film(Box::new(ClipRender::film(piece.project, clip, path, media)))))
    }

    /// Goes on with it. Gives the file when it is there.
    pub fn poll(&mut self, plugins: &mut Plugins, media: &mut MediaCache, waker: &Waker) -> Option<Result<PathBuf, String>> {
        match &mut self.0 {
            State::File(path) => Some(Ok(path.clone())),
            State::Sound(job) => job.poll(plugins, media, waker).map(|files| files?.pop().map(|file| file.path).ok_or("nothing was written".into())),
            State::Film(render) => render.poll(plugins, media, waker),
        }
    }
}
