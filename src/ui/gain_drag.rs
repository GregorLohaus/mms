//! Dragging a clip's body up and down for how loud it is, or the slice of it under the pointer: in
//! the arranger, the audio editor and the strip of slices alike.

use std::collections::BTreeSet;

use eframe::egui::{self, CursorIcon};

use super::{theme, widgets};
use crate::model::{Project, Uid, gain};
use crate::session::Session;

/// How many dB a point up is.
const DB: f32 = 0.2;

pub struct GainDrag {
    /// Where on the screen it began.
    from: f32,
    /// What changes, all by as much: clips, or slices of one, each with how loud it was. The one
    /// taken hold of first.
    of: Vec<(Uid, Option<u32>, f32)>,
}

impl GainDrag {
    /// Takes hold of `clip` at `content` of it, the pointer at `y`: of the slice there, else of the
    /// clip; with it the others picked, where it is one of them. None where there is no gain to set.
    pub fn start(project: &Project, session: &Session, clip: Uid, content: f64, y: f32) -> Option<Self> {
        let c = project.clip(clip)?;
        let slices = c.content.slices();
        let several = session.selection.clips.len() > 1 && session.selection.clips.contains(&clip);
        let mut of = Vec::new();
        if several || slices.is_empty() {
            of.push((clip, None));
            of.extend(session.selection.clips.iter().filter(|id| several && **id != clip).map(|id| (*id, None)));
        } else {
            let slice = slices.at(content)?.id;
            of.push((clip, Some(slice)));
            let picked = session.slices.as_ref().filter(|(c, ids)| *c == clip && ids.contains(&slice)).map(|(_, ids)| ids.clone());
            of.extend(picked.unwrap_or_else(BTreeSet::new).into_iter().filter(|id| *id != slice).map(|id| (clip, Some(id))));
        }
        let of: Vec<_> = of.into_iter().filter_map(|(id, slice)| Some((id, slice, project.clip(id)?.gain_db(slice)?))).collect();
        (of.first()?.0 == clip).then_some(Self { from: y, of })
    }

    /// The pointer is at `y` now. Says what it did, and shows how loud what it holds is beside the
    /// pointer.
    pub fn drag(&self, ctx: &egui::Context, project: &mut Project, y: f32) -> &'static str {
        // By whole tenths, from how loud each was.
        let by = ((self.from - y) * DB * 10.0).round() / 10.0;
        for (id, slice, was) in &self.of {
            if let Some(c) = project.clip_mut(*id) {
                c.set_gain_db(*slice, was + by);
            }
        }
        let (id, slice, was) = self.of[0];
        let now = project.clip(id).and_then(|c| c.gain_db(slice)).unwrap_or(was);
        widgets::drag_label(ctx, &gain::told(gain::of_db(now)), theme::accent());
        ctx.set_cursor_icon(CursorIcon::ResizeVertical);
        if slice.is_some() { "Slice Gain" } else { "Clip Gain" }
    }
}
