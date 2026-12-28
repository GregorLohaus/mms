//! Clips of the arranger dropped where files are taken, as samples: what each plays becomes a file
//! in the background (see `clip_sample`), which the place it was dropped on then gets as if that
//! had been dropped there (`widgets::file_drop`, `files_drop`).

use std::path::PathBuf;

use eframe::egui::{Color32, Context, Id, Response};

use super::widgets;
use crate::model::Uid;
use crate::session::ClipDrag;

/// For how many frames the files wait for where they were dropped, which may have gone.
const KEPT: u64 = 3;

#[derive(Clone, Default)]
struct Drops {
    asked: Vec<(Id, Vec<Uid>)>,
    made: Vec<(Id, Vec<PathBuf>, u64)>,
}

fn drops<T>(ctx: &Context, with: impl FnOnce(&mut Drops) -> T) -> T {
    ctx.data_mut(|d| with(d.get_temp_mut_or_default(Id::new("clip_drops"))))
}

/// The files made of the clips dropped on `area` before, once they are there; takes those dropped
/// on it now.
pub fn files(area: &Response, color: Color32) -> Vec<PathBuf> {
    let sounds = area.dnd_hover_payload::<ClipDrag>().is_some_and(|c| !c.sounding.is_empty());
    if sounds && let Some(clips) = widgets::dropped::<ClipDrag>(area, color) {
        drops(&area.ctx, |d| d.asked.push((area.id, clips.sounding.clone())));
        area.ctx.request_repaint();
    }
    drops(&area.ctx, |d| d.made.iter().position(|m| m.0 == area.id).map(|i| d.made.remove(i).1)).unwrap_or_default()
}

/// What was dropped since this was last asked: where, and the clips.
pub fn asked(ctx: &Context) -> Vec<(Id, Vec<Uid>)> {
    drops(ctx, |d| std::mem::take(&mut d.asked))
}

/// Hands `files` to where their clips were dropped.
pub fn give(ctx: &Context, to: Id, files: Vec<PathBuf>) {
    let now = ctx.cumulative_frame_nr();
    drops(ctx, |d| d.made.push((to, files, now)));
    ctx.request_repaint();
}

/// Whether files were left untaken: where they were dropped isn't shown any more.
pub fn untaken(ctx: &Context) -> bool {
    let now = ctx.cumulative_frame_nr();
    drops(ctx, |d| {
        let before = d.made.len();
        d.made.retain(|m| now < m.2 + KEPT);
        if !d.made.is_empty() {
            ctx.request_repaint();
        }
        d.made.len() < before
    })
}
