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
                    let slices = c.content.slices_mut();
                    let by = if slices.get(*slice).is_some_and(|s| s.reversed) { -by } else { by };
                    slices.slip(*slice, was - by);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ClipKind;

    #[test]
    fn what_a_slice_plays_goes_the_way_it_is_dragged_forwards_or_backwards() {
        for reversed in [false, true] {
            let mut project = Project::demo();
            let mut clip = project.new_clip(ClipKind::Audio, 0.0, 8.0);
            let id = clip.id;
            clip.content.slices_mut().cut(2.0, (0.0, 8.0));
            let slice = clip.content.slices().at(1.0).unwrap().id;
            clip.content.slices_mut().slip(slice, 3.0);
            if reversed {
                clip.content.slices_mut().flip(slice);
            }
            project.tracks[0].clips.push(clip);
            let heard = |project: &Project| project.clip(id).unwrap().content.slices().get(slice).unwrap().content_of(4.0);
            let was = heard(&project);
            SlipDrag::start(&project, &Session::default(), id, Some(slice), 1.0).drag(&mut project, 0.5, &mut |_| None);
            assert!((heard(&project) - was - 0.5).abs() < 1e-9, "reversed {reversed}: {was} then {}", heard(&project));
        }
    }
}
