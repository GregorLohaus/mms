//! Dragging what plays under a clip, or a slice of one, which stays where it is: another part of its
//! file, its notes or its drawings. In the arranger, the audio editor and the strip of slices alike.

use std::path::Path;

use crate::model::{Project, Uid};
use crate::session::Session;

pub struct SlipDrag {
    /// Where it began, in beats.
    from: f64,
    /// What slips, all by as much: clips, or slices of one, each with where what it plays started.
    of: Vec<(Uid, Option<u32>, f64)>,
}

impl SlipDrag {
    /// Takes hold of `clip`, or of its `slice`, at beat `from`; with it the others picked, where it
    /// is one of them.
    pub fn start(project: &Project, session: &Session, clip: Uid, slice: Option<u32>, from: f64) -> Self {
        let part = |id: Uid, slice: Option<u32>| {
            let c = project.clip(id)?;
            slice.map_or(Some(c.offset), |s| c.content.slices().get(s).map(|s| s.source)).map(|at| (id, slice, at))
        };
        let of = match slice {
            Some(slice) => {
                let picked = session.slices.as_ref().filter(|(c, ids)| *c == clip && ids.contains(&slice)).map(|(_, ids)| ids.iter().copied().collect());
                picked.unwrap_or_else(|| vec![slice]).into_iter().filter_map(|s| part(clip, Some(s))).collect()
            }
            None => {
                let picked = &session.selection.clips;
                let clips = if picked.contains(&clip) { picked.iter().copied().collect() } else { vec![clip] };
                clips.into_iter().filter_map(|id| part(id, None)).collect()
            }
        };
        Self { from, of }
    }

    pub fn from(&self) -> f64 {
        self.from
    }

    /// Whether it is slices that slip, not clips.
    pub fn of_slices(&self) -> bool {
        self.of.iter().any(|o| o.1.is_some())
    }

    /// What they play lies `by` beats later than when it began; each stops where what it can play
    /// does. `seconds` says how long a file is.
    pub fn drag(&self, project: &mut Project, by: f64, seconds: &mut dyn FnMut(&Path) -> Option<f64>) -> &'static str {
        let spb = project.seconds_per_beat();
        for (id, slice, was) in &self.of {
            let Some(c) = project.clip_mut(*id) else { continue };
            match slice {
                Some(slice) => {
                    c.content.slices_mut().slip(*slice, was - by);
                }
                None => {
                    let end = c.file().and_then(|f| seconds(&f));
                    c.slip(was - by, end, spb);
                }
            }
        }
        if self.of_slices() { "Slip Slice" } else { "Slip Clip" }
    }
}
