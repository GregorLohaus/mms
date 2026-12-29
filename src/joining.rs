//! Joining what a time range plays (see `Project::join_range`), into a file where nothing else
//! makes one slice of it: slices of a sound that don't play on from each other are written as they
//! are heard, which goes on in the background, and joined when that is done, as one step.

use crate::bounce::Piece;
use crate::model::{Clip, ClipContent, ClipKind, MediaRef, Project, Uid};
use crate::session::Session;

/// Said where slices stay slices since their clip is a film, which isn't written anew.
const FILM: &str = "Joined, but a video's slices that don't play on from each other stay slices";

/// What is asked to be joined: the clips of `tracks` from `start` to `end`, or of a Clip Launcher
/// slot's clip what it plays then.
#[derive(Clone, PartialEq, Debug)]
pub struct Join {
    pub slot: Option<Uid>,
    pub start: f64,
    pub end: f64,
    pub tracks: Vec<Uid>,
}

/// A join waiting for the files of the clips it makes.
pub struct Pending {
    join: Join,
    tempo: f64,
    /// The clips made, each to play its file.
    clips: Vec<Clip>,
}

impl Join {
    /// All of a clip, if it is there.
    pub fn whole(project: &Project, clip: Uid) -> Option<Self> {
        let (c, track) = (project.clip(clip)?, project.clip_track(clip)?.id);
        Some(Self { slot: project.slot_of(clip).map(|_| clip), start: c.start, end: c.end(), tracks: vec![track] })
    }

    /// Joins them in `project`. Gives the clips made, and those of them that take a file to be one
    /// slice: made of one clip's own slices that don't play on from each other.
    fn make(&self, project: &mut Project) -> Result<(Vec<Uid>, Vec<Uid>), String> {
        let sliced: Vec<Uid> = match self.slot {
            Some(id) => project.clip(id).filter(|c| in_pieces(c)).and(project.clip_track(id)).map(|t| t.id).into_iter().collect(),
            None => {
                let tracks = project.tracks.iter().filter(|t| self.tracks.contains(&t.id));
                let one = |t: &&crate::model::Track| {
                    let mut there = t.clips.iter().filter(|c| !c.muted && c.start < self.end - 1e-9 && c.end() > self.start + 1e-9);
                    there.next().is_some_and(in_pieces) && there.next().is_none()
                };
                tracks.filter(one).map(|t| t.id).collect()
            }
        };
        let made = match self.slot {
            Some(id) => project.join_in_slot(id, self.start, self.end).map(|_| vec![id])?,
            None => project.join_range(self.start, self.end, &self.tracks)?,
        };
        let mut unwritten = Vec::new();
        for id in &made {
            let track = project.clip_track(*id).map(|t| t.id);
            let Some(clip) = project.clip_mut(*id).filter(|_| track.is_some_and(|t| sliced.contains(&t))) else { continue };
            clip.content.slices_mut().heal_all();
            if in_pieces(clip) {
                unwritten.push(*id);
            }
        }
        Ok((made, unwritten))
    }

    /// Joins them: gives the clips made, or None where a file is written first (see `Pending`),
    /// which `session` then asks for.
    pub fn ask(self, project: &mut Project, session: &mut Session) -> Result<Option<Vec<Uid>>, String> {
        let mut joined = project.clone();
        let (made, unwritten) = self.make(&mut joined)?;
        let kind = |id: &Uid| joined.clip(*id).map(Clip::kind);
        if unwritten.iter().any(|id| kind(id) == Some(ClipKind::Audio)) {
            session.join_request = Some(self);
            return Ok(None);
        }
        if !unwritten.is_empty() {
            session.status = Some((FILM.into(), std::time::Instant::now()));
        }
        *project = joined;
        Ok(Some(made))
    }

    /// What to write for it: the clips it makes that take a file, each as it is heard but for what
    /// stays the clip's own: its gain, its fades and, where it is on the grid, its swing.
    pub fn pieces(self, project: &Project) -> Result<(Pending, Vec<Piece>), String> {
        let mut joined = project.clone();
        let (_, unwritten) = self.make(&mut joined)?;
        let clips: Vec<Clip> = unwritten.iter().filter_map(|id| joined.clip(*id)).filter(|c| c.kind() == ClipKind::Audio).cloned().collect();
        let pieces = clips.iter().filter_map(|clip| {
            let mut bare = clip.clone();
            (bare.fade_in, bare.fade_out) = (0.0, 0.0);
            if let ClipContent::Audio(m) = &mut bare.content {
                m.gain = 1.0;
            }
            let mut piece = Piece::of_clip(&joined, joined.clip_track(clip.id)?.id, bare);
            if clip.on_grid() {
                piece.project.swing = 0.0;
                piece.project.sections.iter_mut().for_each(|s| s.swing = 0.0);
            }
            Some(piece)
        });
        let pieces = pieces.collect();
        Ok((Pending { join: self, tempo: project.tempo, clips }, pieces))
    }
}

/// Whether slices of `clip` don't play on from each other.
fn in_pieces(clip: &Clip) -> bool {
    let mut slices = clip.content.slices().clone();
    slices.heal_all();
    slices.len() > 1
}

impl Pending {
    /// Whether `clip` is one of those it joins, all of it or a part.
    pub fn joins(&self, project: &Project, clip: Uid) -> bool {
        let j = &self.join;
        let inside = |c: &Clip| c.start < j.end - 1e-9 && c.end() > j.start + 1e-9;
        j.slot == Some(clip) || project.clip(clip).is_some_and(inside) && project.clip_track(clip).is_some_and(|t| j.tracks.contains(&t.id))
    }

    /// Joins them, the clips that waited for a file playing theirs of `files`. Gives the clips made,
    /// or why not, changing nothing then: what they play was changed meanwhile.
    pub fn finish(self, project: &mut Project, files: &[crate::bounce::Written]) -> Result<Vec<Uid>, String> {
        let changed = "what was joined has changed meanwhile";
        let mut joined = project.clone();
        let (made, unwritten) = self.join.make(&mut joined)?;
        let waiting: Vec<Uid> = unwritten.into_iter().filter(|id| joined.clip(*id).is_some_and(|c| c.kind() == ClipKind::Audio)).collect();
        if waiting.len() != self.clips.len() || files.len() != self.clips.len() || project.tempo != self.tempo {
            return Err(changed.into());
        }
        for ((id, was), file) in waiting.into_iter().zip(&self.clips).zip(files) {
            let clip = joined.clip_mut(id).filter(|c| c.content == was.content && c.length == was.length).ok_or(changed)?;
            let on_grid = clip.on_grid();
            if let ClipContent::Audio(m) = &mut clip.content {
                let mut whole = MediaRef { gain: m.gain, stretch: m.stretch, tempo: on_grid.then_some(self.tempo), ..Default::default() };
                whole.set_path(file.path.clone());
                *m = whole;
            }
            clip.offset = 0.0;
        }
        *project = joined;
        Ok(made)
    }
}
