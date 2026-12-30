use std::collections::{BTreeSet, HashMap};

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, Ui, pos2, vec2};

use super::audio_editor::{AudioEditor, CONTROLS_W};
use super::axis::{self, TimeAxis};
use super::note_layers;
use super::piano_roll::PianoRoll;
use super::pitch_view::PitchView;
use super::time_tools::{self, TimeOp};
use super::{theme, widgets};
use crate::keymap::{self, Action};
use crate::model::note_ops::NoteLayer;
use crate::session::NoteLane;
use crate::media_cache::MediaCache;
use crate::model::note_ops::LayerResult;
use crate::model::{Clip, ClipContent, ClipKind, Note, Project, Uid, View};
use crate::multiplayer::{On, Spot};
use crate::session::{ClipView, Focus, Keyboard, Session, TimeSelection};

const GUTTER: f32 = 56.0;
const RULER_H: f32 = 20.0;
const STRIP_H: f32 = 18.0;
const TITLE_H: f32 = 18.0;
const COLLAPSED_H: f32 = 22.0;
const AUTOMATION_H: f32 = 46.0;
const SLOT_BITS: u32 = 20;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum LaneKey {
    Midi,
    Track(Uid),
}

/// How tall the strip of a sliced clip's slices is.
const SLICES_H: f32 = 16.0;

/// A stretch of song time where a clip plays its content shifted by `shift` (song = content + shift).
#[derive(Clone, Copy, Debug)]
pub struct Span {
    pub start: f64,
    pub end: f64,
    pub shift: f64,
}

/// Clip mode unrolls the clip into one endless span so its whole source stays visible; the timeline shows each looped repeat where it plays.
pub fn spans(clip: &Clip, unrolled: bool) -> Vec<Span> {
    if unrolled {
        return vec![Span { start: -1e9, end: 1e9, shift: clip.start - clip.offset }];
    }
    clip.pieces().iter().map(|p| Span { start: p.start, end: p.end, shift: p.start - p.content }).collect()
}

/// Where a looped clip plays its loop again, over `rect` across the song: a dashed line in its
/// colour (not to be taken for the playhead) down from a small rounded notch at the top, at the
/// start of each pass after the first.
pub fn paint_passes(painter: &egui::Painter, rect: Rect, clip: &Clip, axis: &TimeAxis, color: Color32) {
    if clip.active_loop().is_none() {
        return;
    }
    for piece in clip.pieces().iter().skip(1) {
        let x = axis.line(piece.start) + 0.5;
        if x < rect.left() || x > rect.right() {
            continue;
        }
        painter.extend(egui::Shape::dashed_line(&[pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0_f32, color.gamma_multiply(0.5)), 3.0, 4.0));
        let notch: Vec<egui::Pos2> = (0..=8)
            .map(|i| {
                let a = i as f32 / 8.0 * std::f32::consts::PI;
                pos2(x + 3.0 * a.cos(), rect.top() + 3.0 * a.sin())
            })
            .collect();
        painter.add(egui::Shape::convex_polygon(notch, color, Stroke::NONE));
    }
}

pub fn shade_outside(painter: &egui::Painter, rect: Rect, axis: &TimeAxis, mut covered: Vec<(f64, f64)>, color: Color32) {
    covered.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (view_a, view_b) = axis.visible(rect);
    let mut at = view_a;
    for (a, b) in covered.into_iter().chain([(view_b, view_b)]) {
        if a > at {
            painter.rect_filled(Rect::from_x_y_ranges(axis.x(at).max(rect.left())..=axis.x(a).min(rect.right()), rect.y_range()), 0.0, color);
        }
        at = at.max(b);
    }
}

#[derive(Clone)]
struct Source {
    track: Uid,
    pitches: Vec<u8>,
    origin: f64,
    start: f64,
    end: f64,
    color: Color32,
    name: String,
}

/// One editor for clip mode and timeline mode: a shared song-time axis with a merged MIDI lane and a lane per audio/video track.
#[derive(Default)]
pub struct ClipEditor {
    roll: PianoRoll,
    audio: AudioEditor,
    pitch: PitchView,
    /// What is shown: the clip on its own, or the tracks whose clips the timeline shows. A change
    /// of it starts afresh; clips coming and going on the same tracks keep the view.
    shown: Vec<Uid>,
    clips: Vec<Uid>,
    collapsed: BTreeSet<LaneKey>,
    rank: HashMap<u32, usize>,
    fitted: bool,
    pitch_fit: Option<f32>,
    target: Option<Uid>,
    seen_track: Option<Uid>,
    refit_pitch: bool,
    /// Whether the rows were folded last frame, to refit when that changes.
    folded: bool,
    time_anchor: Option<(f64, f32)>,
    /// The strip of the MIDI clips' slices.
    strip: super::slices::Strip,
    /// The editor's ids for a sliced clip's notes as heard, by clip, slice and note of the
    /// original, kept so the picked notes stay picked.
    heard_codes: HashMap<(Uid, u32, u32), u32>,
    /// Which pass of each looped clip is edited, by where it shows its content from: the one
    /// the pointer is over (every pass plays the same content), kept while a button is down.
    live_passes: HashMap<Uid, f64>,
    /// What is being done to notes, while its settings are open.
    edit: Option<note_layers::Edit>,
}

/// The clip whose sung notes the editor shows, on its own: an audio or video clip, where they are
/// asked for.
pub fn pitched(project: &Project, session: &Session) -> Option<Uid> {
    let id = session.selection.editor_clip.filter(|_| session.clip_view == ClipView::Pitch)?;
    matches!(project.clip(id)?.kind(), ClipKind::Audio | ClipKind::Video).then_some(id)
}

/// Where heard notes' editor ids start: past any note's own id.
const HEARD_CODES: u32 = 1 << (SLOT_BITS - 1);

/// Where `beat` of the song falls in a clip's content, as the editor shows it: from its origin in
/// the clip view, in its pass in the timeline. None outside the clip.
fn content_at(clip: &Clip, beat: f64, single: bool) -> Option<f64> {
    if single {
        let (a, b) = clip.visible_content();
        let c = beat - (clip.start - clip.offset);
        (c >= a - 1e-9 && c < b - 1e-9).then_some(c)
    } else {
        (beat >= clip.start - 1e-9 && beat < clip.end() - 1e-9).then(|| clip.content_at(beat - clip.start))
    }
}

/// The stretches of a clip's content the editor shows, each with where it starts in the song: its
/// whole visible content from its origin in the clip view, each pass in the timeline.
fn shown_spans(clip: &Clip, single: bool) -> Vec<(f64, f64, f64)> {
    if single {
        let (a, b) = clip.visible_content();
        vec![(a, b, clip.start - clip.offset + a)]
    } else {
        clip.pieces().iter().map(|p| (p.content, p.content + p.end - p.start, p.start)).collect()
    }
}

/// The clips of a track at their place in the song, a group's taking in its members'.
fn track_clips(project: &Project, track: Uid) -> Vec<Uid> {
    let Some(index) = project.track_index(track) else { return Vec::new() };
    let end = if project.tracks[index].group { project.block_end(index) } else { index + 1 };
    ordered(project, project.tracks[index..end].iter().flat_map(|t| t.clips.iter().map(|c| c.id)))
}

/// What the timeline mode shows: every clip of the tracks selected in the arranger.
pub fn timeline_clips(project: &Project, session: &Session) -> Vec<Uid> {
    ordered(project, session.selection.selected_tracks().into_iter().flat_map(|t| track_clips(project, t)))
}

fn ordered(project: &Project, ids: impl Iterator<Item = Uid>) -> Vec<Uid> {
    let mut placed: Vec<(usize, f64, Uid)> = ids.filter_map(|id| project.locate_clip(id).map(|(t, c)| (t, project.tracks[t].clips[c].start, id))).collect();
    placed.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    placed.dedup_by_key(|p| p.2);
    placed.into_iter().map(|p| p.2).collect()
}

fn vid(slot: usize, id: u32) -> u32 {
    ((slot as u32 + 1) << SLOT_BITS) | (id & ((1 << SLOT_BITS) - 1))
}

/// Merged notes need ids unique across clips; a lone clip keeps its own so the selection matches the clip.
fn note_code(single: bool, slot: usize, id: u32) -> u32 {
    if single { id } else { vid(slot, id) }
}

fn home(sources: &[Source], target: Option<Uid>, note: &Note) -> usize {
    let covers = |s: &Source| note.start >= s.start && note.start < s.end;
    if let Some(i) = sources.iter().position(|s| Some(s.track) == target && covers(s)) {
        return i;
    }
    let distance = |s: &Source| s.pitches.iter().map(|p| (*p as i32 - note.pitch as i32).abs()).min().unwrap_or(i32::MAX);
    sources
        .iter()
        .enumerate()
        .filter(|(_, s)| covers(s))
        .min_by_key(|(_, s)| distance(s))
        .map_or_else(|| nearest(sources, note.start), |(i, _)| i)
}

fn nearest(sources: &[Source], beat: f64) -> usize {
    sources
        .iter()
        .enumerate()
        .min_by(|a, b| {
            let d = |s: &Source| if beat < s.start { s.start - beat } else if beat >= s.end { beat - s.end } else { 0.0 };
            d(a.1).total_cmp(&d(b.1))
        })
        .map_or(0, |(i, _)| i)
}

#[allow(clippy::too_many_arguments)]
/// The rows a folded piano roll shows, top to bottom, and what the instrument calls them: the notes an
/// instrument on the track plays something of its own on (a drum machine's pads, the slices of a
/// Sampler's loop), else the scale's notes at the playhead, else none; and always the notes there are,
/// so none is hidden.
fn fold(project: &Project, track: Uid, notes: &[Note], playhead: f64, media: &mut MediaCache) -> (Vec<u8>, HashMap<u8, String>) {
    let advertised: Vec<(u8, String)> = project.track(track).map_or_else(Vec::new, |t| t.devices.iter().filter(|d| d.on()).filter_map(|d| d.played_notes().or_else(|| crate::audio::sampler::slice_notes(d.sampler.as_ref()?, media))).flatten().collect());
    let mut pitches: BTreeSet<u8> = notes.iter().map(|n| n.pitch).collect();
    if !advertised.is_empty() {
        pitches.extend(advertised.iter().map(|a| a.0));
    } else {
        let meters = project.meters();
        if let Some(scale) = meters[meters.partition_point(|m| m.start <= playhead + 1e-9).saturating_sub(1)].scale {
            pitches.extend((0..128u8).filter(|p| scale.contains(*p)));
        }
    }
    let labels = advertised.into_iter().collect();
    (pitches.into_iter().rev().collect(), labels)
}

/// What `track`'s Key Filters make of `notes` (song beats): by place among them, each note they
/// change and the pitch it sounds at in the scale where it starts, None for one they drop.
fn key_filtered<'a>(project: &Project, track: Uid, notes: impl Iterator<Item = &'a Note>) -> Vec<(usize, Option<u8>)> {
    let keys: Vec<usize> = project.track(track).map_or_else(Vec::new, |t| t.devices.iter().filter_map(|d| d.key_filter()).collect());
    if keys.is_empty() {
        return Vec::new();
    }
    let meters = project.meters();
    let mask = |beat: f64| meters[meters.partition_point(|m| m.start <= beat + 1e-9).saturating_sub(1)].scale.map_or(0, |s| s.mask());
    notes
        .enumerate()
        .filter_map(|(i, n)| {
            let to = crate::audio::note_fx::key_filtered(n.pitch, mask(n.start), &keys);
            (to != Some(n.pitch)).then_some((i, to))
        })
        .collect()
}

/// Which note of which clip a note in the editor is. A sliced clip's notes show as heard: each
/// with the slice it is heard through and how it was laid out, so an edit to it goes to the note of
/// the original it plays.
#[derive(Clone, Debug)]
struct Owner {
    slot: usize,
    note: u32,
    heard: Option<(u32, Note)>,
}

impl Owner {
    fn written(slot: usize, note: u32) -> Self {
        Self { slot, note, heard: None }
    }
}

/// Changes the original's note `id` as its heard copy changed from `before` to `after` through a
/// slice played `reversed`: moved, lengthened, re-pitched, and its curves over the stretch of it
/// heard, `heard` of the original (all of it, or a part a slice cuts out of it).
fn apply_heard(notes: &mut [Note], id: u32, reversed: bool, heard: (f64, f64), before: &Note, after: &Note) {
    let Some(o) = notes.iter_mut().find(|x| x.id == id) else { return };
    // Where the heard stretch is in the note, as it was before this edit moved it.
    let length = o.length.max(1e-9);
    let (from, to) = ((heard.0 - o.start) / length, (heard.1 - o.start) / length);
    let (moved, grown) = (after.start - before.start, after.length - before.length);
    // Backwards, a later start is an earlier end in the original, and a longer note starts sooner.
    o.start += if reversed { -(moved + grown) } else { moved };
    o.length = (o.length + grown).max(1e-3);
    o.pitch = after.pitch;
    o.velocity = after.velocity;
    o.pan = after.pan;
    for kind in crate::model::ExpressionKind::ALL {
        if after.curve(kind) != before.curve(kind) {
            *o.curve_mut(kind) = crate::model::write_curve_part(o.curve(kind), from, to, after.curve(kind), reversed, kind);
        }
    }
}

/// Writes the editor's notes back into their clips. A sliced clip's original changes only where a
/// note heard through it was edited, removed or added, so every slice playing that part follows.
/// `code` names a note new in a sliced clip as the editor will show it: from its slot, slice and id.
/// Returns the editor ids of the new notes as they are now.
#[allow(clippy::too_many_arguments)]
fn scatter(project: &mut Project, ids: &[Uid], sources: &[Source], owner: &HashMap<u32, Owner>, combined: &[Note], target: Option<Uid>, single: bool, code: &mut dyn FnMut(usize, u32, u32) -> u32) -> HashMap<u32, u32> {
    let mut sliced: Vec<Option<crate::model::Slices>> = ids.iter().map(|id| project.clip(*id).map(|c| c.content.slices().clone()).filter(|s| !s.is_empty())).collect();
    let mut per: Vec<Vec<Note>> = ids
        .iter()
        .zip(&sliced)
        .map(|(id, s)| match (s, project.clip(*id).map(|c| &c.content)) {
            (Some(_), Some(ClipContent::Midi(m))) => m.comped(),
            _ => Vec::new(),
        })
        .collect();
    let mut fresh = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (i, n) in combined.iter().enumerate() {
        match owner.get(&n.id) {
            Some(Owner { slot, note, heard: None }) => per[*slot].push(Note { id: *note, start: n.start - sources[*slot].origin, ..n.clone() }),
            Some(Owner { slot, note, heard: Some((slice, before)) }) => {
                seen.insert(n.id);
                let s = sliced[*slot].as_ref().and_then(|s| s.get(*slice)).copied();
                if n != before
                    && let Some(s) = s
                {
                    // The stretch of the original the slice plays as this part of the note, from
                    // where it is in the content (the editor shows it from the clip's origin).
                    let c = before.start - sources[*slot].origin;
                    let (a, b) = (s.play(c), s.play(c + before.length));
                    // The slice ends the note where it ends (or the clip does): lengthened past
                    // that, it is heard no longer, and the original isn't lengthened again each frame.
                    let shown = project.clip(ids[*slot]).map_or(f64::INFINITY, |c| c.visible_content().1);
                    let end = sources[*slot].origin + s.end().min(shown);
                    let lengthened = (n.start - before.start).abs() < 1e-9 && n.end() > end.max(before.end()) + 1e-9;
                    let n = if lengthened { &Note { length: end.max(before.end()) - n.start, ..n.clone() } } else { n };
                    apply_heard(&mut per[*slot], *note, s.reversed, (a.min(b), a.max(b)), before, n);
                }
            }
            None => fresh.push(i),
        }
    }
    // A heard note taken away takes its note of the original with it.
    for (v, o) in owner {
        if o.heard.is_some() && !seen.contains(v) {
            per[o.slot].retain(|x| x.id != o.note);
        }
    }
    let mut renames = HashMap::new();
    for i in fresh {
        let n = &combined[i];
        let slot = home(sources, target, n);
        let Some(clip) = project.clip(ids[slot]) else { continue };
        let ClipContent::Midi(m) = &clip.content else { continue };
        let taken: Vec<u32> = per[slot].iter().map(|x| x.id).collect();
        let c = n.start - sources[slot].origin;
        match &mut sliced[slot] {
            None => {
                let id = m.fresh_comped_id(c, &taken);
                per[slot].push(Note { id, start: c, ..n.clone() });
                renames.insert(n.id, note_code(single, slot, id));
            }
            // Into the material of the slice under it, so every slice playing that part has it.
            // Where none is, a new slice fills the gap there, with material of its own.
            Some(slices) => {
                let past = per[slot].iter().map(|x| x.end()).fold(m.material_end(), f64::max);
                let Some(home) = slices.home(c, clip.visible_content(), past) else { continue };
                let Some(slice) = slices.at(c).map(|s| s.id) else { continue };
                let note = home.source_note(Note { start: c, ..n.clone() });
                let id = m.fresh_comped_id(note.start, &taken);
                per[slot].push(Note { id, ..note });
                renames.insert(n.id, code(slot, slice, id));
            }
        }
    }
    for (slot, notes) in per.into_iter().enumerate() {
        if let Some(clip) = project.clip_mut(ids[slot])
            && let ClipContent::Midi(m) = &mut clip.content
        {
            if let Some(slices) = sliced[slot].take().filter(|s| *s != m.slices) {
                m.slices = slices;
            }
            if m.comped() != notes {
                m.set_comped(notes);
            }
        }
    }
    renames
}

/// Splitting a time range in the editor cuts the clips on its tracks inside, where it starts and ends,
/// in every pass of a loop; the arranger splits the clips themselves. Says whether any cut was made.
fn cut_range(project: &mut Project, session: &Session, clips: &[Uid], time: TimeSelection, view: View) -> bool {
    time_tools::on_tracks(project, session, clips).into_iter().filter(|id| project.clip_mut(*id).is_some_and(|c| c.cut_time(time.start, time.end, view))).count() > 0
}

fn partition(project: &Project, clips: &[Uid]) -> (Vec<Uid>, Vec<Uid>) {
    let kind = |id: &Uid| project.clip(*id).map(|c| c.kind());
    let midi = clips.iter().copied().filter(|id| kind(id) == Some(ClipKind::Midi)).collect();
    let media = clips.iter().copied().filter(|id| kind(id).is_some_and(|k| k != ClipKind::Midi)).collect();
    (midi, media)
}

/// The lane's name in its gutter; with `folded` set it also collapses or expands the lane on click.
fn lane_title(ui: &mut Ui, row: Rect, title: &str, folded: Option<bool>, id: egui::Id) -> bool {
    let painter = ui.painter_at(row);
    let Some(folded) = folded else {
        painter.text(pos2(row.left() + 7.0, row.center().y), Align2::LEFT_CENTER, title, FontId::proportional(10.5), theme::text());
        return false;
    };
    let response = ui.interact(row, id, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::CollapsingHeader, ui.is_enabled(), title));
    widgets::fold_arrow(&painter, pos2(row.left() + 10.0, row.center().y), folded, response.hovered());
    painter.text(pos2(row.left() + 17.0, row.center().y), Align2::LEFT_CENTER, title, FontId::proportional(10.5), theme::text());
    response.on_hover_text(if folded { "Expand this lane" } else { "Collapse this lane to a small strip" }).clicked()
}

impl ClipEditor {
    /// Where `beat` is on the row of `pitch`, as last shown.
    #[cfg(test)]
    pub fn place(&self, pitch: u8, beat: f64) -> egui::Pos2 {
        pos2(self.roll.axis.x_written(beat), self.roll.y_at(self.roll.grid, pitch as f32))
    }

    #[cfg(test)]
    pub fn axis(&self) -> &TimeAxis {
        &self.roll.axis
    }

    fn fit(&mut self, project: &Project, clips: &[Uid], width: f32, single: bool) {
        let spans: Vec<(f64, f64)> = clips
            .iter()
            .filter_map(|id| project.clip(*id))
            .map(|c| match single {
                true => {
                    let (a, b) = c.visible_content();
                    (a + c.start - c.offset, b + c.start - c.offset)
                }
                false => (c.start, c.end()),
            })
            .collect();
        let a = spans.iter().map(|s| s.0).fold(f64::MAX, f64::min);
        let b = spans.iter().map(|s| s.1).fold(f64::MIN, f64::max);
        if a < b {
            // Edge to edge: the clips fill the lane's width.
            self.roll.axis.px_per_beat = (width / (b - a) as f32).clamp(TimeAxis::MIN_ZOOM, TimeAxis::MAX_ZOOM);
            self.roll.axis.scroll = a;
        }
    }

    /// The timeline mode: every clip of the tracks selected in the arranger, over the song's time
    /// as the arranger shows it, scrolled and zoomed with it (`follow`, the arranger's axis, and
    /// `across`, where on the screen its clips are).
    pub fn show_timeline(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session, media: &mut MediaCache, follow: &mut TimeAxis, across: Rect) {
        let tracks = session.selection.selected_tracks();
        let clips = timeline_clips(project, session);
        if clips.is_empty() {
            let full = ui.available_rect_before_wrap();
            ui.allocate_rect(full, Sense::hover());
            self.shown.clear();
            self.clips.clear();
            let text = match tracks.len() {
                0 => "Select tracks in the arranger to edit their clips here",
                1 => "This track has no clips yet",
                _ => "These tracks have no clips yet",
            };
            widgets::placeholder(ui.painter(), full, text);
            return;
        }
        self.show(ui, project, session, media, tracks, clips, false, Some((follow, across)));
    }

    pub fn show_clip(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session, media: &mut MediaCache, id: Uid) {
        self.show(ui, project, session, media, vec![id], vec![id], true, None);
    }

    /// `shown`: what the clips are of (see the field).
    #[allow(clippy::too_many_arguments)]
    fn show(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session, media: &mut MediaCache, shown: Vec<Uid>, clips: Vec<Uid>, single: bool, follow: Option<(&mut TimeAxis, Rect)>) {
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        if shown != self.shown {
            self.shown = shown;
            self.target = None;
            self.fitted = false;
            self.refit_pitch = true;
            self.audio.reset();
            self.pitch.reset();
        }
        // The merged notes' ids go by each clip's place among them, so they change with the clips.
        if clips != self.clips {
            self.clips = clips.clone();
            self.rank.clear();
            self.roll.selected.clear();
            session.selection.notes.clear();
            self.edit = None;
        }

        // Picked slices take their shortcuts first; they are only picked in clips shown here.
        if session.slices.as_ref().is_some_and(|(c, _)| !clips.contains(c)) {
            session.slices = None;
        }
        if let Some(done) = super::slices::keys(ui, project, session) {
            session.action_label = Some(done.into());
        }
        let pitched = pitched(project, session).filter(|_| single);
        if let Some(id) = pitched {
            session.slices = None;
            self.pitch.listen(project, media, id);
            self.pitch.keys(ui, project, session, id);
        }
        let (midi, _) = partition(project, &clips);
        let (delete, duplicate) = if single && midi.is_empty() { (Action::ClipDelete, Action::ClipDuplicate) } else { (Action::NoteDelete, Action::NoteDuplicate) };
        let view = if single { View::Alone } else { View::Song };
        if pitched.is_none() {
            time_tools::range_keys(ui, project, session, &clips, view);
        }
        // An audio, video or drawn clip open on its own, no time range in it: its duplicate goes
        // after it, as in the arranger.
        if single
            && pitched.is_none()
            && midi.is_empty()
            && session.selection.time.is_none()
            && session.slices.is_none()
            && session.focus.edits()
            && !ui.ctx().wants_keyboard_input()
            && ui.ctx().input_mut(|i| keymap::pressed(i, duplicate))
        {
            let made = project.duplicate_clips(&clips);
            if !made.is_empty() {
                session.selection.clips = made.into_iter().collect();
                session.action_label = Some("Duplicate Clip".into());
            }
        }
        let op = if pitched.is_none() { time_tools::time_op(ui, session, delete, duplicate) } else { None };
        if let Some(op) = op {
            match (op, session.selection.time) {
                // Splitting in the editor cuts the clips inside, at the selection's edges.
                (TimeOp::Split, Some(time)) => {
                    if cut_range(project, session, &clips, time, view) {
                        session.action_label = Some("Slice".into());
                    }
                }
                _ => time_tools::apply(project, session, &clips, op, view),
            }
        }
        let targets: Vec<Uid> = if single || session.selection.time.is_some() { clips.clone() } else { clips.iter().copied().filter(|c| session.selection.clips.contains(c)).collect() };
        if pitched.is_none() {
            time_tools::reverse(ui, project, session, &targets, view);
        }

        let (midi, media_clips) = partition(project, &clips);
        self.audio.focus = if single { media_clips.first().copied() } else { self.audio.focus.filter(|f| media_clips.contains(f)) };
        let mut groups: Vec<(Uid, Vec<Uid>)> = Vec::new();
        for id in &media_clips {
            let Some(track) = project.clip_track(*id).map(|t| t.id) else { continue };
            match groups.iter_mut().find(|g| g.0 == track) {
                Some(g) => g.1.push(*id),
                None => groups.push((track, vec![*id])),
            }
        }
        if let Some(from) = self.audio.move_from.filter(|t| !groups.iter().any(|g| g.0 == *t)) {
            groups.push((from, Vec::new()));
        }
        groups.sort_by_key(|g| project.track_index(g.0).unwrap_or(usize::MAX));
        let mut lanes: Vec<(LaneKey, Vec<Uid>)> = Vec::new();
        if !midi.is_empty() {
            lanes.push((LaneKey::Midi, midi));
        }
        lanes.extend(groups.into_iter().map(|(track, ids)| (LaneKey::Track(track), ids)));
        if lanes.is_empty() {
            return;
        }

        let analysis = if pitched.is_none() { self.audio.analyse(project, media) } else { None };
        // The clip's settings beside the lanes, a table sharing its edge with them.
        let left = if analysis.is_some() || pitched.is_some() { full.left() + CONTROLS_W } else { full.left() };
        if let Some(a) = &analysis {
            let panel = Rect::from_min_max(full.min, pos2(left, full.bottom()));
            if self.audio.controls(ui, panel, project, session, a, !single) {
                self.audio.focus = None;
            }
        }
        if let Some(id) = pitched {
            self.pitch.controls(ui, Rect::from_min_max(full.min, pos2(left, full.bottom())), project, session, id);
        }
        if left > full.left() {
            ui.painter().vline(left - 0.5, full.y_range(), Stroke::new(1.0_f32, theme::separator()));
        }
        let ruler = Rect::from_min_max(pos2(left + GUTTER, full.top()), pos2(full.right(), full.top() + RULER_H));
        // With automation lanes shown, the timeline editor shows them too for the tracks it edits.
        let mut automation: Vec<(usize, usize)> = Vec::new();
        if !single && session.show_automation {
            let mut seen: Vec<usize> = clips.iter().filter_map(|id| project.locate_clip(*id).map(|(t, _)| t)).collect();
            seen.sort_unstable();
            seen.dedup();
            for t in seen {
                let track = &project.tracks[t];
                if track.automation_open {
                    automation.extend((0..track.automation.len()).map(|l| (t, l)));
                }
            }
        }
        let automation_h = (automation.len() as f32 * AUTOMATION_H).min((full.height() - RULER_H) * 0.4);
        let body = Rect::from_min_max(pos2(left, ruler.bottom()), pos2(full.right(), full.bottom() - automation_h));
        let content = Rect::from_min_max(ruler.min, full.max);

        let collapsible = lanes.len() > 1;
        let folded: Vec<bool> = lanes.iter().map(|l| collapsible && self.collapsed.contains(&l.0)).collect();
        let weight = |k: &LaneKey| if *k == LaneKey::Midi { 3.0 } else { 2.0 };
        let fixed = folded.iter().filter(|f| **f).count() as f32 * COLLAPSED_H;
        let total: f32 = lanes.iter().zip(&folded).filter(|(_, f)| !**f).map(|(l, _)| weight(&l.0)).sum();
        let free = (body.height() - fixed).max(0.0);
        let mut y = body.top();
        let rects: Vec<Rect> = lanes
            .iter()
            .zip(&folded)
            .map(|(l, f)| {
                let h = if *f { COLLAPSED_H } else { free * weight(&l.0) / total.max(1.0) };
                let r = Rect::from_min_size(pos2(body.left(), y), vec2(body.width(), h));
                y += h;
                r
            })
            .collect();
        let rows: Vec<(Rect, Vec<Uid>)> = lanes
            .iter()
            .zip(&rects)
            .map(|((key, ids), r)| match key {
                LaneKey::Midi => (*r, ids.iter().filter_map(|id| project.clip_track(*id).map(|t| t.id)).collect()),
                LaneKey::Track(t) => (*r, vec![*t]),
            })
            .collect();
        let tracks_in = |top: f32, bottom: f32| -> BTreeSet<Uid> { rows.iter().filter(|(r, _)| r.bottom() > top - 0.5 && r.top() < bottom + 0.5).flat_map(|(_, t)| t.iter().copied()).collect() };
        let media_rows: Vec<(Rect, Uid)> = lanes
            .iter()
            .zip(&rects)
            .filter_map(|((key, _), r)| match key {
                LaneKey::Track(t) => Some((*r, *t)),
                LaneKey::Midi => None,
            })
            .collect();
        let lane_at = |y: f32| media_rows.iter().find(|(r, _)| y >= r.top() && y < r.bottom()).map(|(_, t)| *t);

        // Following the arranger, its time is the arranger's: docked under it each beat is where the
        // arranger has it across the screen, so they line up; in a window, or docked beside it, it
        // starts where the arranger does, wherever on the screen it is. On its own, it fits the
        // clips shown.
        let docked = ui.layer_id().order == egui::Order::Background;
        let mut follow = follow.map(|(arranger, across)| (arranger, docked && ruler.left() < across.right() && ruler.right() > across.left()));
        self.roll.axis.left = ruler.left();
        self.roll.axis.on_pixels(ui.ctx().pixels_per_point());
        // What is on the grid is drawn where it is heard, through the song's swing.
        self.roll.axis.swing(project.swing());
        match &mut follow {
            Some((arranger, under)) => {
                self.roll.axis.px_per_beat = arranger.px_per_beat;
                self.roll.axis.scroll = if *under { arranger.beat(self.roll.axis.left) } else { arranger.scroll };
            }
            // Not while the panel is too narrow to show the clips: that would zoom all the way out.
            None if !self.fitted && ruler.width() >= 64.0 => {
                self.fitted = true;
                self.fit(project, &clips, ruler.width(), single);
            }
            None => {}
        }
        if let Some(beat) = session.people.sought().and_then(|s| s.beat()) {
            self.roll.axis.reveal(ruler, beat);
        }
        let midi_rect = lanes.iter().zip(&rects).zip(&folded).find(|((l, _), f)| l.0 == LaneKey::Midi && !**f).map(|((_, r), _)| *r);
        // The sung notes are on rows as others are.
        let midi_rect = midi_rect.or(pitched.and(rects.first().map(|r| PitchView::parts(Rect::from_min_max(pos2(r.left() + GUTTER, r.top()), r.max)).0)));
        let in_midi = ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| midi_rect.is_some_and(|r| r.contains(p)));
        let mut dummy = 0.0;
        let zoomed = midi_rect.is_some_and(|r| axis::alt_zoom(ui, r, r.top() + if single { 0.0 } else { STRIP_H }, &mut self.roll.scroll_y, &mut self.roll.note_h, 4.0, 40.0));
        if zoomed {
            self.pitch_fit = None;
        } else {
            axis::wheel(ui, content, &mut self.roll.axis, if in_midi { &mut self.roll.scroll_y } else { &mut dummy });
        }
        axis::middle_pan(ui, body, &mut self.roll.axis, &mut self.roll.scroll_y, &mut self.roll.panning);
        // Scrolled or zoomed here, the arranger goes with it.
        if let Some((arranger, under)) = follow {
            arranger.px_per_beat = self.roll.axis.px_per_beat;
            arranger.scroll = if under { self.roll.axis.beat(arranger.left) } else { self.roll.axis.scroll };
        }
        if let (Some(id), Some(grid)) = (pitched, midi_rect) {
            self.pitch.fit(&mut self.roll, project, grid, id);
        }
        let view = self.roll.axis.clone();
        session.people.place_in_time(ui, On::Ruler, ruler, ruler, &view);

        let mut toggle = None;
        for (((key, ids), rect), folded) in lanes.iter().zip(&rects).zip(&folded) {
            let (rect, folded) = (*rect, *folded);
            let gutter = Rect::from_min_max(rect.min, pos2(rect.left() + GUTTER, rect.bottom()));
            let canvas = Rect::from_min_max(pos2(gutter.right(), rect.top()), rect.max);
            let title = match key {
                LaneKey::Midi => "MIDI".to_string(),
                LaneKey::Track(t) => project.track(*t).map_or(String::new(), |t| t.name.clone()),
            };
            match key {
                LaneKey::Midi if folded => {
                    ui.painter().rect_filled(gutter, 0.0, theme::panel());
                    self.midi_overview(ui, canvas, project, ids);
                }
                LaneKey::Midi => self.midi_lane(ui, rect, project, session, media, ids, &tracks_in, single),
                LaneKey::Track(track) if pitched.is_some() => {
                    session.people.place_in_time(ui, On::Clips(*track), canvas, canvas, &view);
                    self.pitch.lane(ui, canvas, project, session, ids[0], &self.roll);
                    PitchView::gutter(ui, gutter, project, session, &self.roll);
                }
                LaneKey::Track(track) => {
                    // A comped clip, alone, shows its takes under it.
                    let comped = if single && !folded { ids.first().map_or(0, |id| AudioEditor::take_count(project, *id)) } else { 0 };
                    let takes_h = super::takes_lane::height(comped, rect.height());
                    let canvas = Rect::from_min_max(canvas.min, pos2(canvas.right(), canvas.bottom() - takes_h));
                    let gutter = Rect::from_min_max(gutter.min, pos2(gutter.right(), gutter.bottom() - takes_h));
                    session.people.place_in_time(ui, On::Clips(*track), canvas, canvas, &view);
                    self.audio.lane(ui, canvas, project, session, media, *track, ids, &view, single, folded, analysis.as_ref(), &mut self.time_anchor, &tracks_in, &lane_at);
                    if takes_h > 0.0 {
                        let takes = Rect::from_min_max(pos2(rect.left(), canvas.bottom()), rect.max);
                        self.audio.takes_panel(ui, takes, project, session, media, ids[0], &view);
                    }
                    let painter = ui.painter_at(gutter);
                    painter.rect_filled(gutter, 0.0, theme::panel());
                    painter.rect_filled(Rect::from_min_size(gutter.min, vec2(3.0, gutter.height())), 0.0, project.track(*track).map_or(theme::accent(), |t| t.color));
                    if !folded && gutter.height() > 34.0 {
                        let text = format!("{} clip{}", ids.len(), if ids.len() == 1 { "" } else { "s" });
                        painter.with_clip_rect(gutter.shrink2(vec2(4.0, 0.0))).text(pos2(gutter.left() + 7.0, gutter.top() + TITLE_H + 6.0), Align2::LEFT_CENTER, text, FontId::proportional(9.5), theme::text_dim());
                    }
                }
            }
            let row = Rect::from_min_size(gutter.min, vec2(GUTTER, TITLE_H.min(rect.height())));
            if (collapsible || *key != LaneKey::Midi) && pitched.is_none() && lane_title(ui, row, &title, collapsible.then_some(folded), ui.id().with(("lane_title", *key))) {
                toggle = Some(*key);
            }
            ui.painter().line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0_f32, theme::separator()));
        }
        if let Some(key) = toggle
            && !self.collapsed.remove(&key)
        {
            self.collapsed.insert(key);
        }

        let time = axis::SongTime::of(project);
        if !automation.is_empty() {
            let lane_h = automation_h / automation.len() as f32;
            for (k, (t, l)) in automation.into_iter().enumerate() {
                let rect = Rect::from_min_size(pos2(left, body.bottom() + k as f32 * lane_h), vec2(full.right() - left, lane_h));
                let gutter = Rect::from_min_max(rect.min, pos2(rect.left() + GUTTER, rect.bottom()));
                let canvas = Rect::from_min_max(pos2(gutter.right(), rect.top()), rect.max);
                let track = &mut project.tracks[t];
                let (target, color, track_name) = (track.automation[l].target, track.color, track.name.clone());
                let Some(param) = track.param(target).cloned() else { continue };
                let label = track.param_label(target);
                let id = ui.id().with(("timeline_automation", track.id, l));
                session.people.place_in_time(ui, On::Lane(track.id, l), canvas, canvas, &view);
                let response = super::automation::lane_editor(ui, canvas, id, &mut track.automation[l].points, &param, &view, session.grid.snap(view.px_per_beat), color, &time.bars, session.tool != crate::session::Tool::Time, true);
                if response.is_pointer_button_down_on() {
                    session.focus = Focus::Editor;
                }
                axis::click_locate(ui, &response, &view, session);
                widgets::lane_name(ui, id.with("name"), gutter, Some(color), &param.name).on_hover_text(format!("{track_name} · {label}"));
                ui.painter().hline(canvas.x_range(), canvas.top() + 0.5, Stroke::new(1.0_f32, theme::separator()));
            }
        }
        let corner = Rect::from_min_max(pos2(left, full.top()), pos2(ruler.left(), ruler.bottom()));
        let painter = ui.painter_at(ruler);
        let unrolled = clips.first().filter(|_| single).and_then(|id| project.clip(*id)).map(|c| (c.id, c.start - c.offset, c.offset, c.length, c.loop_region));
        match unrolled {
            Some((id, shift, offset, length, mut region)) => {
                axis::draw_ruler(&painter, ruler, &view, &time.bars, region.is_none().then_some((offset + shift, offset + length + shift)), true);
                let dragged = axis::loop_bar(ui, ruler, &view.shifted(shift), &mut region, session.grid.snap(view.px_per_beat), ui.id().with(("clip_loop", id)));
                let hint = if region.is_some() { "Turn clip looping off" } else { "Loop the clip" };
                let steps = axis::loop_steps(ui, session, project);
                let toggled = widgets::corner(ui, "corner", corner, |ui| widgets::fill_segment_in(ui, region.is_some(), "Loop", theme::clip_loop())).on_hover_text(hint).clicked();
                if (dragged || toggled)
                    && let Some(c) = project.clip_mut(id)
                {
                    if toggled {
                        c.set_looping(region.is_none(), steps);
                    } else {
                        c.set_loop(region);
                    }
                    session.action_label = Some("Clip Loop".into());
                }
            }
            None => {
                axis::draw_ruler(&painter, ruler, &view, &time.bars, None, false);
                widgets::corner(ui, "corner", corner, |ui| widgets::note_cell(ui, format!("{} clips", clips.len())));
                let response = ui.interact(ruler, ui.id().with("timeline_ruler"), Sense::click_and_drag());
                widgets::name_area(&response, "Ruler");
                if (response.clicked() || response.dragged())
                    && let Some(pos) = response.interact_pointer_pos()
                {
                    let bypass = keymap::active(ui, Action::SnapBypass);
                    session.transport.locate(session.grid.snap(view.px_per_beat).apply(view.beat(pos.x), bypass).max(0.0));
                }
            }
        }
        let playhead = clips.first().filter(|_| single).map_or(session.transport.playhead, |id| session.playhead_in(project, *id));
        let at = match clips.first().filter(|_| single).and_then(|id| project.clip(*id)) {
            // Where the clip is written to now, drawn where that is heard.
            Some(c) => (playhead >= c.start && playhead <= c.end()).then(|| view.for_clip(c).heard(c.content_at(project.written_beat(c, playhead) - c.start) + c.start - c.offset)),
            None => Some(playhead),
        };
        if let Some(at) = at {
            axis::draw_playhead(&ui.painter_at(content), content, &view, at);
        }
    }

    fn midi_overview(&self, ui: &mut Ui, canvas: Rect, project: &Project, ids: &[Uid]) {
        let painter = ui.painter_at(canvas);
        painter.rect_filled(canvas, 0.0, theme::panel_dark());
        let axis = &self.roll.axis;
        let pitches = ids.iter().filter_map(|id| match project.clip(*id).map(|c| &c.content) {
            Some(ClipContent::Midi(m)) => Some(m.comped().into_iter().map(|n| n.pitch)),
            _ => None,
        });
        let (lo, hi) = pitches.flatten().fold((127u8, 0u8), |(lo, hi), p| (lo.min(p), hi.max(p)));
        let span = (hi.saturating_sub(lo) as f32).max(1.0);
        for id in ids {
            let Some(clip) = project.clip(*id) else { continue };
            let color = clip.tint(project.clip_track(*id).map_or(theme::accent(), |t| t.color));
            let laid = clip.laid_notes(&|_| true);
            for piece in clip.pieces() {
                let r = Rect::from_x_y_ranges(axis.x(piece.start)..=axis.x(piece.end), canvas.top() + 2.0..=canvas.bottom() - 2.0);
                if r.right() < canvas.left() || r.left() > canvas.right() {
                    continue;
                }
                painter.rect_filled(r, 0.0, color.gamma_multiply(0.3));
                for n in laid.iter().filter(|n| n.start >= piece.start && n.start < piece.end) {
                    let x0 = axis.x_written(n.start);
                    let x1 = axis.x_written(n.end()).max(x0 + 1.0);
                    let y = r.bottom() - 2.0 - n.pitch.saturating_sub(lo) as f32 / span * (r.height() - 4.0);
                    painter.line_segment([pos2(x0, y), pos2(x1, y)], Stroke::new(1.5_f32, color));
                }
            }
        }
    }

    /// The editor's id for note `note` of clip `clip`'s original heard through slice `slice`.
    fn heard_code(&mut self, clip: Uid, slice: u32, note: u32) -> u32 {
        let next = HEARD_CODES + self.heard_codes.len() as u32;
        *self.heard_codes.entry((clip, slice, note)).or_insert(next)
    }

    /// The slice tool on the notes with its shortcut held: a click cuts the clips there into slices
    /// (without it, the tool cuts notes, see the piano roll). The slices themselves are moved and
    /// shaped in their strip.
    #[allow(clippy::too_many_arguments)]
    fn slice_notes(&mut self, ui: &Ui, response: &egui::Response, project: &mut Project, session: &mut Session, ids: &[Uid], single: bool, bypass: bool) {
        if session.tool != crate::session::Tool::Slice || !keymap::active(ui, Action::SliceClip) {
            return;
        }
        if response.clicked_by(egui::PointerButton::Primary)
            && let Some(pos) = response.interact_pointer_pos()
        {
            let beat = session.grid.snap(self.roll.axis.px_per_beat).apply(self.roll.axis.beat(pos.x), bypass);
            let mut done = false;
            for id in ids {
                if let Some(clip) = project.clip_mut(*id)
                    && matches!(clip.content, ClipContent::Midi(_))
                    && let Some(c) = content_at(clip, beat, single)
                {
                    done |= clip.cut_slice(c);
                }
            }
            if done {
                session.action_label = Some("Slice".into());
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn midi_lane(&mut self, ui: &mut Ui, area: Rect, project: &mut Project, session: &mut Session, media: &mut MediaCache, all: &[Uid], tracks_in: &dyn Fn(f32, f32) -> BTreeSet<Uid>, single: bool) {
        let mut tracks: Vec<Uid> = Vec::new();
        for id in all {
            if let Some(t) = project.clip_track(*id).map(|t| t.id)
                && !tracks.contains(&t)
            {
                tracks.push(t);
            }
        }
        let Some(&first) = tracks.first() else { return };
        // One track's notes are edited at a time: the one picked in the strip, following the track
        // selected in the arranger. The other tracks' notes show faintly behind them.
        if session.selection.track != self.seen_track {
            self.seen_track = session.selection.track;
            if let Some(t) = session.selection.track.filter(|t| tracks.contains(t)) {
                self.target = Some(t);
            }
        }
        let target = self.target.filter(|t| tracks.contains(t)).or(session.selection.track.filter(|t| tracks.contains(t))).unwrap_or(first);
        if self.target != Some(target) {
            self.roll.selected.clear();
            self.rank.clear();
            session.selection.notes.clear();
            self.edit = None;
        }
        self.target = Some(target);
        let ids: Vec<Uid> = all.iter().copied().filter(|id| project.clip_track(*id).is_some_and(|t| t.id == target)).collect();
        let ids = &ids[..];
        let track_rows = tracks.len();
        let take_count = match project.clip(ids[0]).map(|c| &c.content) {
            Some(ClipContent::Midi(m)) if single => m.takes.len(),
            _ => 0,
        };
        let strip_h = if single { 0.0 } else { (track_rows as f32 * 11.0 + 2.0).clamp(STRIP_H, 36.0) };
        let strip = Rect::from_min_max(pos2(area.left() + GUTTER, area.top()), pos2(area.right(), area.top() + strip_h));
        let velocity = Rect::from_min_max(pos2(strip.left(), area.bottom() - (area.height() * 0.22).clamp(32.0, 80.0)), area.right_bottom());
        let takes_h = super::takes_lane::height(take_count, area.height());
        let takes = Rect::from_min_max(pos2(area.left(), velocity.top() - takes_h), pos2(area.right(), velocity.top()));
        // Each clip's layers, a band of rows each, in the order the clips are shown.
        let mut layered: Vec<(Uid, f32)> = Vec::new();
        for id in ids {
            if let Some(ClipContent::Midi(m)) = project.clip(*id).map(|c| &c.content)
                && session.show_layers
                && !m.layers.is_empty()
            {
                layered.push((*id, note_layers::rows(&m.layers) as f32 * note_layers::BAND_H + 1.0));
            }
        }
        // Sliced clips get a strip of their slices above the layers.
        let sliced_h = if ids.iter().any(|id| project.clip(*id).is_some_and(|c| !c.content.slices().is_empty())) { SLICES_H } else { 0.0 };
        let slices_row = Rect::from_min_max(pos2(strip.left(), strip.bottom()), pos2(area.right(), strip.bottom() + sliced_h));
        let bands_h: f32 = layered.iter().map(|l| l.1).sum();
        let bands = Rect::from_min_max(pos2(strip.left(), slices_row.bottom()), pos2(area.right(), slices_row.bottom() + bands_h));
        let grid = Rect::from_min_max(pos2(strip.left(), bands.bottom()), pos2(area.right(), takes.top() - 1.0));
        let keys = Rect::from_min_max(pos2(area.left(), grid.top()), pos2(grid.left(), grid.bottom()));

        let mut sources = Vec::new();
        let mut owner: HashMap<u32, Owner> = HashMap::new();
        let mut combined = Vec::new();
        let mut ghosts: Vec<(Color32, Note)> = Vec::new();
        let mut covered = Vec::new();
        for (slot, id) in ids.iter().enumerate() {
            let Some(clip) = project.clip(*id) else { continue };
            let ClipContent::Midi(m) = &clip.content else { continue };
            let passes = shown_spans(clip, single);
            let first = clip.start - clip.offset;
            if !ui.input(|i| i.pointer.any_down())
                && let Some(beat) = ui.input(|i| i.pointer.hover_pos()).filter(|p| area.contains(*p)).map(|p| self.roll.axis.beat(p.x))
                && let Some((a, _, start)) = passes.iter().find(|(a, b, start)| beat >= *start && beat < start + (b - a))
            {
                self.live_passes.insert(*id, start - a);
            }
            let origin = self.live_passes.get(id).copied().filter(|o| passes.iter().any(|(a, _, start)| (start - a - o).abs() < 1e-9)).unwrap_or(first);
            let color = clip.tint(project.clip_track(*id).map_or(theme::accent(), |t| t.color));
            let comped = m.comped();
            if m.slices.is_empty() {
                for n in &comped {
                    let v = note_code(single, slot, n.id);
                    owner.insert(v, Owner::written(slot, n.id));
                    combined.push(Note { id: v, start: n.start + origin, ..n.clone() });
                }
            } else {
                // A sliced clip's notes are edited as heard, each through the slice it plays in.
                let (a, b) = clip.visible_content();
                for (n, slice) in m.slices.heard_notes(&comped, a, b) {
                    let Some(slice) = slice else { continue };
                    let note = n.id;
                    let v = note_code(single, slot, self.heard_code(*id, slice, note));
                    let laid = Note { id: v, start: n.start + origin, ..n };
                    owner.insert(v, Owner { slot, note, heard: Some((slice, laid.clone())) });
                    combined.push(laid);
                }
            }
            // A looped clip's other passes show faintly, as they play.
            for (a, b, start) in passes {
                if (start - a - origin).abs() < 1e-9 {
                    continue;
                }
                let heard = if m.slices.is_empty() { std::borrow::Cow::Borrowed(&comped) } else { std::borrow::Cow::Owned(m.slices.notes(&comped, a, b)) };
                for n in heard.iter().filter(|n| n.start >= a - 1e-9 && n.start < b - 1e-9) {
                    ghosts.push((color, Note { start: start + n.start - a, length: n.length.min(b - n.start), ..n.clone() }));
                }
            }
            if single {
                let (a, b) = clip.visible_content();
                covered.push((a + origin, b + origin));
            } else {
                covered.push((clip.start, clip.end()));
            }
            let track = project.clip_track(*id).map_or(Uid(0), |t| t.id);
            sources.push(Source { track, pitches: comped.iter().map(|n| n.pitch).collect(), origin, start: clip.start, end: clip.end(), color, name: clip.name.clone() });
        }
        if sources.len() != ids.len() {
            return;
        }
        let mut strip_sources = Vec::new();
        let mut others: Vec<(Color32, Note)> = Vec::new();
        for id in all {
            let Some(clip) = project.clip(*id).filter(|c| c.kind() == ClipKind::Midi) else { continue };
            let Some(track) = project.clip_track(*id) else { continue };
            let color = clip.tint(track.color);
            if track.id != target {
                others.extend(clip.laid_notes(&|_| true).into_iter().map(|n| (color, n)));
            }
            strip_sources.push(Source { track: track.id, pitches: Vec::new(), origin: clip.start - clip.offset, start: clip.start, end: clip.end(), color, name: clip.name.clone() });
        }
        combined.sort_by_key(|n| self.rank.get(&n.id).copied().unwrap_or(usize::MAX));
        if std::mem::take(&mut self.roll.fold_toggle) {
            session.fold = !session.fold;
        }
        // Folded, the rows stay put while a button is down, so a note dragged off its pitch
        // doesn't take its row away from under the pointer.
        if !session.fold {
            self.roll.rows = None;
            self.roll.labels.clear();
        } else if !ui.input(|i| i.pointer.any_down()) || !self.folded {
            // With nothing to fold to (no notes, scale or named notes) every row shows.
            let (rows, labels) = fold(project, target, &combined, session.transport.playhead, media);
            let rows = (!rows.is_empty()).then_some(rows);
            if self.roll.rows != rows {
                self.refit_pitch = true;
            }
            self.roll.rows = rows;
            self.roll.labels = labels;
        }
        if self.folded != session.fold {
            self.folded = session.fold;
            self.refit_pitch = true;
        }
        let refit = self.refit_pitch || self.pitch_fit.is_some_and(|h| (h - grid.height()).abs() > 8.0);
        if refit && (!combined.is_empty() || self.roll.rows.is_some()) {
            self.refit_pitch = false;
            self.pitch_fit = Some(grid.height());
            // The rows the notes are on, from the top; with none, a stretch around C3.
            let rows: Vec<f32> = if combined.is_empty() { vec![self.roll.row_of(60.0)] } else { combined.iter().map(|n| self.roll.row_of(n.pitch as f32)).collect() };
            let top = rows.iter().copied().fold(f32::MAX, f32::min);
            let bottom = rows.iter().copied().fold(f32::MIN, f32::max);
            if self.roll.rows.is_some() {
                // Folded, every row if they fit, around the notes (or C3) if they don't.
                self.roll.note_h = (grid.height() / self.roll.row_count() as f32).clamp(9.0, 16.0);
                self.roll.scroll_y = ((top + bottom) / 2.0 + 0.5) * self.roll.note_h - grid.height() / 2.0;
            } else {
                let span = if combined.is_empty() { 24.0 } else { bottom - top + 3.0 };
                self.roll.note_h = (grid.height() / span).clamp(4.0, 16.0);
                self.roll.scroll_y = (top - 1.0) * self.roll.note_h - ((grid.height() - (bottom - top + 3.0) * self.roll.note_h) / 2.0).max(0.0);
            }
        }
        if let Some(Spot { on: On::Notes(track), y: pitch, .. }) = session.people.sought()
            && track == target
        {
            self.roll.reveal(grid, pitch);
        }
        self.roll.scroll_y = self.roll.scroll_y.clamp(0.0, (self.roll.row_count() as f32 * self.roll.note_h - grid.height()).max(0.0));
        self.roll.selected = combined.iter().enumerate().filter(|(_, n)| session.selection.notes.contains(&n.id)).map(|(i, _)| i).collect();

        let roll = &self.roll;
        session.people.place(ui, On::Notes(target), grid, grid, |p| (roll.axis.beat(p.x), roll.pitch_at(grid, p.y)), |x, y| pos2(roll.axis.x(x), roll.y_at(grid, y)));
        session.people.place_in_time(ui, On::Velocity(target), velocity, velocity, &roll.axis);

        let response = ui.interact(grid, ui.id().with("timeline_grid"), Sense::click_and_drag());
        widgets::name_area(&response, "Notes");
        if response.is_pointer_button_down_on() || response.clicked() {
            session.focus = Focus::Editor;
        }
        let bypass = keymap::active(ui, Action::SnapBypass);
        if !single {
            axis::click_locate(ui, &response, &self.roll.axis, session);
        } else if let (Some(b), Some(c)) = (axis::click_beat(ui, &response, &self.roll.axis, session), project.clip(ids[0])) {
            let beat = c.project_beat(b - sources[0].origin, session.playhead_in(project, ids[0]));
            session.locate_in(project, ids[0], beat);
        }
        let before = combined.clone();
        self.roll.time = note_layers::time_range(session, target);
        // Where a paste of a time goes too: at the time range, else the playhead, in the pass shown there. A
        // clip on its own that the playhead isn't in takes it from its beginning.
        self.roll.paste_at = match (self.roll.time, project.clip(ids[0])) {
            (Some((a, _)), _) => a,
            (None, Some(c)) if single => {
                let beat = session.playhead_in(project, ids[0]);
                sources[0].origin + content_at(c, beat, true).unwrap_or(c.visible_content().0)
            }
            _ => session.transport.playhead,
        };
        self.slice_notes(ui, &response, project, session, ids, single, bypass);
        // Editing expression has the clicks on the notes: the notes themselves hold still, the
        // curve shown is edited. E switches it, Escape leaves it.
        if session.focus.edits() && !ui.ctx().wants_keyboard_input() {
            let toggle = ui.input_mut(|i| keymap::pressed(i, Action::ExpressionEdit));
            let leave = session.expression_edit && ui.input_mut(|i| keymap::pressed(i, Action::NoteDeselect));
            if toggle || leave {
                session.expression_edit = toggle && !session.expression_edit;
            }
        }
        if session.expression_edit {
            session.show_expression = true;
        } else {
            self.roll.interact(ui, &response, grid, &mut combined, session, bypass);
        }
        // Working on the notes lets go of the slices.
        if response.is_pointer_button_down_on() {
            session.slices = None;
        }
        // Q and the like open the settings of what they do to notes; pressed again they do it, and so does
        // another, before its own. Or they ask for a layer.
        let mut layer = None;
        let mut left = None;
        if let Some(asked) = self.roll.asked.take() {
            let again = self.edit.as_ref().is_some_and(|e| !asked.layer && e.kind() == asked.kind);
            left = self.edit.take().map(|e| (e, note_layers::Done::Apply));
            if asked.layer {
                layer = Some(NoteLayer::new(Uid(0), asked.kind, asked.span.0, asked.span.1, asked.grid));
            } else if !again {
                let at = response.hover_pos().unwrap_or(grid.center());
                self.edit = Some(note_layers::Edit::open(ui.ctx(), asked, at, session));
            }
        }
        if left.is_none()
            && let Some(mut edit) = self.edit.take().filter(|e| e.stands(&combined))
        {
            match edit.show(&response, session) {
                Some(done) => left = Some((edit, done)),
                None => self.edit = Some(edit),
            }
        }
        match left {
            Some((edit, note_layers::Done::Apply)) => {
                let picked: BTreeSet<u32> = self.roll.selected.iter().filter_map(|i| combined.get(*i)).map(|n| n.id).collect();
                let picked = edit.apply(&mut combined, session).unwrap_or(picked);
                self.roll.selected = combined.iter().enumerate().filter(|(_, n)| picked.contains(&n.id)).map(|(i, _)| i).collect();
            }
            Some((edit, note_layers::Done::Layer)) => layer = Some(edit.layer()),
            Some((_, note_layers::Done::Cancel)) | None => {}
        }
        // A layer goes into the clip on the target track the range covers most, in its content.
        if let Some(layer) = layer {
            let overlap = |c: &crate::model::Clip| (layer.end.min(c.end()) - layer.start.max(c.start)).max(0.0);
            let clip = ids
                .iter()
                .filter_map(|id| project.clip(*id).filter(|c| c.kind() == crate::model::ClipKind::Midi && project.clip_track(*id).is_some_and(|t| t.id == target)))
                .max_by(|a, b| overlap(a).total_cmp(&overlap(b)))
                .map(|c| (c.id, c.start - c.offset));
            let id = project.new_id();
            if let Some((clip, origin)) = clip
                && let Some(c) = project.clip_mut(clip)
                && let ClipContent::Midi(m) = &mut c.content
            {
                session.show_layers = true;
                session.action_label = Some(format!("{} Layer", layer.kind.label()));
                m.layers.push(NoteLayer { id, start: layer.start - origin, end: layer.end - origin, ..layer });
            }
        }
        time_tools::time_drag(ui, &response, &self.roll.axis, session, 0.0, &mut self.time_anchor, tracks_in);
        let slot_of = |n: &Note| owner.get(&n.id).map_or_else(|| home(&sources, Some(target), n), |o| o.slot);

        let meters = project.meters();
        let time = axis::SongTime::of(project);
        let painter = ui.painter_at(grid);
        self.roll.paint_rows(&painter, grid, &meters, 0.0);
        axis::draw_grid(&painter, grid, &self.roll.axis, &time.bars, session.grid.snap(self.roll.axis.px_per_beat));
        shade_outside(&painter, grid, &self.roll.axis, covered, Color32::from_black_alpha(90));
        if !single {
            for s in &sources {
                for x in [self.roll.axis.x(s.start), self.roll.axis.x(s.end)] {
                    painter.line_segment([pos2(x, grid.top()), pos2(x, grid.bottom())], Stroke::new(1.0_f32, s.color.gamma_multiply(0.5)));
                }
            }
            // Where looped clips play their loop again.
            for (slot, id) in ids.iter().enumerate() {
                if let Some(clip) = project.clip(*id) {
                    paint_passes(&painter, grid, clip, &self.roll.axis, sources[slot].color);
                }
            }
        }
        for (color, n) in &others {
            let r = self.roll.note_rect(grid, n);
            if r.intersects(grid) {
                painter.rect_filled(r, 0.0, color.gamma_multiply(0.18));
            }
        }
        for (color, n) in &ghosts {
            let r = self.roll.note_rect(grid, n);
            if r.intersects(grid) {
                painter.rect_filled(r, 0.0, color.gamma_multiply(0.28));
            }
        }
        for (slot, id) in ids.iter().enumerate() {
            let Some(clip) = project.clip(*id) else { continue };
            for (a, b, start) in shown_spans(clip, single) {
                let x = |c: f64| self.roll.axis.x_written(start + c - a);
                super::slices::paint_segments(&painter, grid, clip.content.slices(), a, b, &x, sources[slot].color, None);
            }
        }
        let colors: Vec<Color32> = combined.iter().map(|n| sources[slot_of(n)].color).collect();
        self.roll.paint_notes(&painter, grid, &combined, &|i| colors.get(i).copied().unwrap_or(theme::accent()));
        if let Some(ghost) = self.roll.ghost()
            && !sources.is_empty()
        {
            self.roll.paint_ghost(&painter, grid, ghost, sources[home(&sources, Some(target), ghost)].color);
        }
        if session.show_expression
            && let Some(done) = self.roll.curves(ui, grid, &mut combined, session.expression, session.grid.snap(self.roll.axis.px_per_beat), session.expression_edit, &|i| colors.get(i).copied().unwrap_or(theme::accent()))
        {
            session.action_label = Some(done);
        }
        // What the layers make of the notes, only where the editor shows song time: a looped clip's
        // repeats are not drawn here.
        let mut results: Vec<(LayerResult, Color32)> = Vec::new();
        if session.show_layers {
            for (clip_id, _) in &layered {
                let Some(slot) = ids.iter().position(|id| id == clip_id) else { continue };
                let Some(clip) = project.clip(*clip_id) else { continue };
                let ClipContent::Midi(m) = &clip.content else { continue };
                let origin = sources[slot].origin;
                // Where the clip plays its content as written, not a looped repeat.
                let shown: Vec<(f64, f64)> = if single {
                    clip.pieces().iter().filter(|p| (p.start - p.content - origin).abs() < 1e-9).map(|p| (p.start, p.end)).collect()
                } else {
                    vec![(clip.start, clip.end())]
                };
                results.extend(
                    crate::model::note_ops::layer_results(m, clip.visible_content())
                        .into_iter()
                        .map(|r| LayerResult { note: Note { start: r.note.start + origin, ..r.note.clone() }, ..r })
                        .filter(|r| shown.iter().any(|(a, b)| r.note.start >= *a - 1e-9 && r.note.start < *b))
                        .map(|r| {
                            let color = note_layers::color(m.layers[r.layer].kind);
                            (r, color)
                        }),
                );
            }
        }
        // And what an edit being set would, in its place while that is so.
        if let Some(edit) = &self.edit {
            results = edit.results(&combined);
        }
        note_layers::paint_results(&painter, grid, &self.roll, &results, session.show_expression.then_some(session.expression));
        // What the track's Key Filters make of the notes, and of what the layers move.
        let played: Vec<(&Note, Color32)> = combined.iter().zip(colors.iter().copied()).chain(results.iter().filter(|r| r.0.moved).map(|(r, color)| (&r.note, *color))).collect();
        let filtered: Vec<(Note, Option<u8>, Color32)> = key_filtered(project, target, played.iter().map(|p| p.0)).into_iter().map(|(i, to)| (played[i].0.clone(), to, played[i].1)).collect();
        self.roll.paint_key_filtered(&painter, grid, &filtered);
        if session.selection.time_tracks.contains(&target) {
            time_tools::paint_band(&painter, grid, &self.roll.axis, session.selection.time, 0.0);
        }
        self.roll.paint_marquee(&painter, response.interact_pointer_pos().or(response.hover_pos()));

        if sliced_h > 0.0 {
            let lane_spans: Vec<(Uid, Vec<Span>, Color32)> = ids.iter().enumerate().filter_map(|(slot, id)| project.clip(*id).map(|c| (*id, spans(c, single), sources[slot].color))).collect();
            let lanes: Vec<super::slices::Lane> = lane_spans.iter().map(|(id, spans, color)| super::slices::Lane { id: *id, spans, color: *color }).collect();
            // Notes neither fade nor crossfade.
            if let Some(done) = self.strip.show(ui, slices_row, &self.roll.axis, project, session, &lanes, false, false) {
                session.action_label = Some(done.into());
            }
            let corner = Rect::from_min_max(pos2(area.left(), slices_row.top()), pos2(slices_row.left(), slices_row.bottom()));
            widgets::lane_name(ui, ui.id().with("slices"), corner, None, "Slices");
        }
        let mut top = bands.top();
        for (clip_id, height) in &layered {
            let band = Rect::from_min_max(pos2(bands.left(), top), pos2(bands.right(), top + height - 1.0));
            top += height;
            ui.painter().rect_filled(band, 0.0, theme::panel_dark());
            let track = project.clip_track(*clip_id).map_or(Uid(0), |t| t.id);
            let applied = match project.clip_mut(*clip_id) {
                Some(c) => {
                    let origin = c.start - c.offset;
                    match &mut c.content {
                        ClipContent::Midi(m) => note_layers::band(ui, band, band, &self.roll.axis, &mut m.layers, origin, track, session),
                        _ => None,
                    }
                }
                None => None,
            };
            if let Some(k) = applied {
                note_layers::apply(project, *clip_id, k, session);
            }
        }
        if bands_h > 0.0 {
            let corner = Rect::from_min_max(pos2(area.left(), bands.top()), pos2(bands.left(), bands.bottom()));
            widgets::lane_name(ui, ui.id().with("layers"), corner, None, "Layers");
        }
        if !single {
            self.target_strip(ui, strip, project, session, &strip_sources);
            ui.painter().rect_filled(Rect::from_min_max(area.min, pos2(strip.left(), strip.bottom())), 0.0, theme::panel());
        }

        let scale = meters[meters.partition_point(|m| m.start <= session.transport.playhead + 1e-9).saturating_sub(1)].scale;
        self.roll.keyboard(ui, keys, grid, scale);
        if let Some((pitch, velocity)) = self.roll.played(ui, keys, grid) {
            self.roll.paint_played(ui, keys, grid, pitch);
            session.key_play = Some((Keyboard::Track(target), pitch, velocity));
        }
        let color_of = |i: usize| colors.get(i).copied().unwrap_or(theme::accent());
        if let Some(done) = self.roll.value_lane(ui, velocity, session.note_lane, &mut combined, &color_of, &results) {
            session.action_label = Some(done.into());
        }
        let vcorner = Rect::from_min_max(pos2(area.left(), velocity.top()), pos2(velocity.left(), area.bottom()));
        lane_picker(ui, vcorner, session);

        let selected: BTreeSet<u32> = self.roll.selected.iter().filter_map(|i| combined.get(*i)).map(|n| n.id).collect();
        let renames = if combined != before {
            let mut code = |slot: usize, slice: u32, note: u32| note_code(single, slot, self.heard_code(ids[slot], slice, note));
            scatter(project, ids, &sources, &owner, &combined, Some(target), single, &mut code)
        } else {
            HashMap::new()
        };
        let renamed = |v: u32| renames.get(&v).copied().unwrap_or(v);
        self.roll.rename(renamed);
        self.rank = combined.iter().enumerate().map(|(i, n)| (renamed(n.id), i)).collect();
        session.selection.notes = selected.into_iter().map(renamed).collect();
        session.selection.merged_notes = !single;

        if take_count > 0
            && let Some(clip) = project.clip_mut(ids[0])
        {
            let range = (clip.offset, clip.offset + clip.length);
            let local = self.roll.axis.shifted(sources[0].origin);
            if let ClipContent::Midi(m) = &mut clip.content
                && self.roll.takes_panel(ui, takes, m, sources[0].color, session.grid.snap(self.roll.axis.px_per_beat), bypass, range, &local)
            {
                self.roll.selected.clear();
                session.selection.notes.clear();
                session.action_label = Some("Comp Takes".into());
            }
        }
    }

    /// One row per track above the notes; clicking a row edits that track's notes.
    fn target_strip(&mut self, ui: &mut Ui, strip: Rect, project: &Project, session: &mut Session, sources: &[Source]) {
        let painter = ui.painter_at(strip);
        painter.rect_filled(strip, 0.0, theme::panel_dark());
        let mut tracks: Vec<Uid> = Vec::new();
        for s in sources {
            if !tracks.contains(&s.track) {
                tracks.push(s.track);
            }
        }
        let row_h = (strip.height() - 2.0) / tracks.len() as f32;
        let row_at = |y: f32| (((y - strip.top() - 1.0) / row_h).floor().max(0.0) as usize).min(tracks.len() - 1);
        for (k, track) in tracks.iter().enumerate() {
            let top = strip.top() + 1.0 + k as f32 * row_h;
            let row = Rect::from_x_y_ranges(strip.x_range(), top..=top + (row_h - 1.0).max(1.0));
            let chosen = Some(*track) == self.target;
            if chosen {
                painter.rect_filled(row, 0.0, theme::select().gamma_multiply(0.08));
            }
            for s in sources.iter().filter(|s| s.track == *track) {
                let r = Rect::from_x_y_ranges(self.roll.axis.x(s.start)..=self.roll.axis.x(s.end), row.y_range());
                painter.rect_filled(r, 0.0, s.color.gamma_multiply(if chosen { 1.0 } else { 0.6 }));
                if chosen {
                    painter.rect_stroke(r, 0.0, Stroke::new(1.0_f32, theme::select()), egui::StrokeKind::Inside);
                }
                if row_h >= 11.0 {
                    painter.with_clip_rect(r.intersect(strip)).text(pos2(r.left() + 4.0, r.center().y), Align2::LEFT_CENTER, &s.name, FontId::proportional(9.5), theme::contrast_text(s.color));
                }
            }
        }
        let tags = ui.interact(strip, ui.id().with("timeline_tags"), Sense::click());
        widgets::name_area(&tags, "Clips");
        if tags.clicked()
            && let Some(pos) = tags.interact_pointer_pos()
        {
            let track = tracks[row_at(pos.y)];
            if self.target != Some(track) {
                self.target = Some(track);
                self.roll.selected.clear();
                self.rank.clear();
                session.selection.notes.clear();
            }
            // The arranger selects the track too, unless that would change which clips are shown
            // (a lone group shows its members').
            let chosen = session.selection.selected_tracks();
            if chosen.len() > 1 && chosen.contains(&track) {
                session.selection.track = Some(track);
                self.seen_track = Some(track);
            }
        }
        if let Some(pos) = tags.hover_pos() {
            let track = tracks[row_at(pos.y)];
            let name = project.track(track).map_or(String::new(), |t| t.name.clone());
            tags.on_hover_text(format!("{name} · click to edit this track's notes"));
        }
    }
}

#[cfg(test)]
mod fold_tests {
    use super::*;
    use crate::model::{Device, Scale};

    #[test]
    fn folding_shows_the_scale_the_notes_or_what_the_instrument_names() {
        let media = &mut MediaCache::new(std::sync::Arc::new(|| {}));
        let mut project = Project::empty();
        let track = project.add_track("Keys");
        assert!(fold(&project, track, &[], 0.0, media).0.is_empty(), "nothing to fold to");
        project.scale = Scale::parse("C minor");
        let (rows, labels) = fold(&project, track, &[], 0.0, media);
        let scale = project.scale.unwrap();
        assert_eq!(rows, (0..128u8).rev().filter(|p| scale.contains(*p)).collect::<Vec<_>>(), "no notes yet: the scale's notes, top to bottom");
        assert!(labels.is_empty());
        // E is not in C minor; a note on it gets its row anyway.
        let notes = [Note::new(64, 0.0, 1.0, 0.8), Note::new(60, 1.0, 1.0, 0.8)];
        let (rows, _) = fold(&project, track, &notes, 0.0, media);
        assert!(rows.contains(&64) && rows.contains(&60) && rows.contains(&63) && !rows.contains(&61));
        // A drum machine names its pads and patterns: those, and a stray note, and not the scale.
        let id = project.new_id();
        project.track_mut(track).unwrap().devices.push(Device::create("Drum Machine", id).unwrap());
        let (rows, labels) = fold(&project, track, &[Note::new(90, 0.0, 1.0, 0.8)], 0.0, media);
        let kit = crate::model::drum_machine::Kit::starter();
        let mut expected: Vec<u8> = kit.played_notes().iter().map(|n| n.0).chain([90]).collect();
        expected.sort_by(|a, b| b.cmp(a));
        assert_eq!(rows, expected);
        assert_eq!(labels.get(&36).map(String::as_str), Some("Kick"));
        assert_eq!(labels.get(&24).map(String::as_str), Some("Pattern 1"));
    }

    #[test]
    fn folding_shows_the_slices_of_a_loop() {
        use crate::model::sampler::Cuts;
        let media = &mut MediaCache::new(std::sync::Arc::new(|| {}));
        let mut project = Project::empty();
        let track = project.add_track("Loop");
        project.scale = Scale::parse("C minor");
        let id = project.new_id();
        project.track_mut(track).unwrap().devices.push(Device::create("Sampler", id).unwrap());
        // Four hits, half a second apart.
        let side: Vec<f32> = (0..96000).map(|i| (i % 24000) as f32 / 48000.0).map(|t| 0.5 * (-t * 30.0).exp() * (t * 3000.0).sin()).collect();
        media.insert_sample(std::path::Path::new("loop.wav"), crate::audio_data::AudioBuffer::bare(48000, side.clone(), side));
        let slicing = |project: &mut Project, change: &dyn Fn(&mut crate::model::sampler::Slicing)| change(&mut project.track_mut(track).unwrap().devices[0].sampler.as_mut().unwrap().slicing);
        let stray = [Note::new(90, 0.0, 1.0, 0.8)];
        assert!(fold(&project, track, &stray, 0.0, media).0.len() > 60, "playing zones it is any other instrument");
        project.track_mut(track).unwrap().devices[0].sampler.as_mut().unwrap().slice("loop.wav".into());
        slicing(&mut project, &|s| (s.cuts, s.parts) = (Cuts::Equal, 4));
        let (rows, labels) = fold(&project, track, &stray, 0.0, media);
        assert_eq!(rows, [90, 39, 38, 37, 36], "each slice, and a note where there is none");
        assert_eq!([36, 39, 90].map(|p| labels.get(&p).map(String::as_str)), [Some("Slice 1"), Some("Slice 4"), None]);
        slicing(&mut project, &|s| (s.parts, s.first) = (2, 60));
        assert_eq!(fold(&project, track, &[], 0.0, media).0, [61, 60], "as they are cut now");
        // Cut at the hits, once those are heard.
        slicing(&mut project, &|s| s.cuts = Cuts::Hits);
        for _ in 0..2000 {
            media.poll_audio();
            if fold(&project, track, &[], 0.0, media).0.len() < 10 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let of = project.track(track).unwrap().devices[0].sampler.as_ref().unwrap();
        let heard = crate::audio::sampler::cuts(&of.slicing, media).len();
        assert!((3..=5).contains(&heard), "{heard} slices");
        assert_eq!(fold(&project, track, &[], 0.0, media).0.len(), heard);
        project.track_mut(track).unwrap().devices[0].enabled = false;
        assert!(fold(&project, track, &[], 0.0, media).0.len() > 60, "switched off, the scale's");
    }

    #[test]
    fn the_editor_shows_where_the_key_filter_moves_notes_and_which_it_drops() {
        let mut project = Project::empty();
        let track = project.add_track("Keys");
        project.scale = Scale::parse("C major");
        // From bar 3 on, D major: C# is in it, F# too.
        project.add_section(8.0);
        let mut d = project.meter_at(8.0);
        d.scale = Scale::parse("D major");
        project.set_meter_at(8.0, d);
        let notes = [Note::new(60, 0.0, 1.0, 0.8), Note::new(61, 1.0, 1.0, 0.8), Note::new(66, 2.0, 1.0, 0.8), Note::new(61, 8.0, 1.0, 0.8), Note::new(60, 9.0, 1.0, 0.8)];
        assert!(key_filtered(&project, track, notes.iter()).is_empty(), "no Key Filter, nothing changes");
        let id = project.new_id();
        project.track_mut(track).unwrap().devices.push(Device::create("Key Filter", id).unwrap());
        // Nearest, a tie going down: C# to C, F# to F; in D major C goes to B.
        assert_eq!(key_filtered(&project, track, notes.iter()), vec![(1, Some(60)), (2, Some(65)), (4, Some(59))]);
        let filter = &mut project.track_mut(track).unwrap().devices[0];
        filter.params[0].value = filter.params[0].normalize(3.0);
        assert_eq!(key_filtered(&project, track, notes.iter()), vec![(1, None), (2, None), (4, None)], "Remove drops them");
        project.track_mut(track).unwrap().devices[0].enabled = false;
        assert!(key_filtered(&project, track, notes.iter()).is_empty(), "a Key Filter that is off changes nothing");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_curve_drawn_over_part_of_a_note_a_slice_plays_goes_into_that_part() {
        use crate::model::ExpressionKind;
        use crate::model::AutomationPoint;
        let pressure = |n: &Note, x: f64| crate::model::automation_value(n.curve(ExpressionKind::Pressure), x).unwrap_or(0.0);
        // A note four beats long; the slice plays its second half, from beat 2.
        let mut notes = vec![Note { id: 1, ..Note::new(60, 0.0, 4.0, 0.8) }];
        let before = Note { start: 6.0, length: 2.0, ..notes[0].clone() };
        let mut after = before.clone();
        after.pressure = vec![AutomationPoint::new(0.0, 1.0), AutomationPoint::new(1.0, 1.0)];
        apply_heard(&mut notes, 1, false, (2.0, 4.0), &before, &after);
        assert_eq!((notes[0].start, notes[0].length), (0.0, 4.0), "the note itself stays");
        assert!(pressure(&notes[0], 0.25).abs() < 1e-4 && (pressure(&notes[0], 0.75) - 1.0).abs() < 1e-4, "{:?}", notes[0].pressure);
    }

    fn source(project: &Project, id: Uid) -> Source {
        let clip = project.clip(id).unwrap();
        let ClipContent::Midi(m) = &clip.content else { unreachable!() };
        Source { track: project.clip_track(id).map_or(Uid(0), |t| t.id), pitches: m.notes.iter().map(|n| n.pitch).collect(), origin: clip.start - clip.offset, start: clip.start, end: clip.end(), color: Color32::WHITE, name: clip.name.clone() }
    }

    #[test]
    fn edits_in_song_time_land_in_each_clip() {
        let mut project = Project::empty();
        let track = project.add_track("A");
        let other = project.add_track("B");
        let mut low = project.new_clip(ClipKind::Midi, 8.0, 8.0);
        low.offset = 2.0;
        let high = project.new_clip(ClipKind::Midi, 8.0, 8.0);
        let ids = [low.id, high.id];
        if let ClipContent::Midi(m) = &mut low.content {
            m.add(Note::new(36, 3.0, 1.0, 0.8));
        }
        project.track_mut(track).unwrap().clips.push(low);
        let mut high = high;
        if let ClipContent::Midi(m) = &mut high.content {
            m.add(Note::new(72, 0.0, 1.0, 0.8));
        }
        project.track_mut(other).unwrap().clips.push(high);
        let sources: Vec<Source> = ids.iter().map(|id| source(&project, *id)).collect();
        let local = |p: &Project, id: Uid| match &p.clip(id).unwrap().content {
            ClipContent::Midi(m) => m.notes.clone(),
            _ => unreachable!(),
        };
        let first = local(&project, ids[0])[0].id;
        let mut owner = HashMap::new();
        owner.insert(vid(0, first), Owner::written(0, first));
        let mut combined = vec![Note { id: vid(0, first), ..Note::new(36, 11.0, 1.0, 0.8) }];
        combined.push(Note { id: 999, ..Note::new(71, 12.0, 0.5, 0.8) });
        combined.push(Note { id: 1000, ..Note::new(38, 13.0, 0.5, 0.8) });
        let renames = scatter(&mut project, &ids, &sources[..], &owner, &combined, None, false, &mut |_, _, n| n);
        let low_notes = local(&project, ids[0]);
        let high_notes = local(&project, ids[1]);
        assert_eq!(low_notes.iter().map(|n| (n.pitch, n.start)).collect::<Vec<_>>(), vec![(36, 5.0), (38, 7.0)]);
        assert_eq!(high_notes.iter().map(|n| (n.pitch, n.start)).collect::<Vec<_>>(), vec![(71, 4.0)]);
        assert_eq!(renames.len(), 2);
        let targeted = vec![Note { id: 5000, ..Note::new(37, 14.0, 0.5, 0.8) }];
        scatter(&mut project, &ids, &sources[..], &HashMap::new(), &targeted, Some(other), false, &mut |_, _, n| n);
        assert_eq!(local(&project, ids[1]).iter().map(|n| (n.pitch, n.start)).collect::<Vec<_>>(), vec![(37, 6.0)]);
    }

    #[test]
    fn notes_edited_as_heard_change_the_original_for_every_slice() {
        let mut project = Project::empty();
        let track = project.add_track("A");
        let mut clip = project.new_clip(ClipKind::Midi, 0.0, 8.0);
        let extent = clip.visible_content();
        if let ClipContent::Midi(m) = &mut clip.content {
            m.add(Note::new(60, 0.5, 0.5, 0.8));
            m.add(Note::new(64, 1.0, 1.0, 0.8));
            let rest = m.slices.cut(4.0, extent).unwrap();
            m.slices.remove(rest);
            let first = m.slices.at(0.0).unwrap().id;
            let copy = m.slices.duplicate(first, 4.0).unwrap();
            m.slices.flip(copy);
        }
        let id = clip.id;
        project.track_mut(track).unwrap().clips.push(clip);
        let sources = vec![source(&project, id)];
        let heard = |p: &Project| {
            let ClipContent::Midi(m) = &p.clip(id).unwrap().content else { unreachable!() };
            m.slices.heard_notes(&m.notes, 0.0, 8.0).into_iter().enumerate().map(|(k, (n, s))| (Note { id: 100 + k as u32, ..n.clone() }, Owner { slot: 0, note: n.id, heard: Some((s.unwrap(), Note { id: 100 + k as u32, ..n })) })).collect::<Vec<_>>()
        };
        let laid = heard(&project);
        // The copy plays the bar backwards: 64 is heard at 6 to 7, 60 at 7 to 7.5.
        let backwards: Vec<(u8, f64)> = laid.iter().filter(|l| l.0.start >= 4.0).map(|l| (l.0.pitch, l.0.start)).collect();
        assert_eq!(backwards, vec![(64, 2.0 + 4.0), (60, 7.0)]);
        let owner: HashMap<u32, Owner> = laid.iter().map(|l| (l.0.id, l.1.clone())).collect();
        // Raise the 60 heard in the copy, a quarter later and an eighth longer.
        let mut combined: Vec<Note> = laid.iter().map(|l| l.0.clone()).collect();
        let edited = combined.iter_mut().find(|n| n.pitch == 60 && n.start >= 4.0).unwrap();
        edited.pitch = 62;
        edited.start += 0.25;
        edited.length += 0.125;
        scatter(&mut project, &[id], &sources, &owner, &combined, None, true, &mut |_, _, n| n);
        let ClipContent::Midi(m) = &project.clip(id).unwrap().content else { unreachable!() };
        let note = m.notes.iter().find(|n| n.id == 1).unwrap();
        assert_eq!((note.pitch, note.start, note.length), (62, 0.125, 0.625), "backwards, later is sooner in the original");
        let both: Vec<(u8, f64)> = heard(&project).iter().filter(|l| l.0.pitch == 62).map(|l| (l.0.pitch, l.0.start)).collect();
        assert_eq!(both, vec![(62, 0.125), (62, 7.25)], "and both slices play it");
        // Taking a heard note away takes the original's.
        let laid = heard(&project);
        let owner: HashMap<u32, Owner> = laid.iter().map(|l| (l.0.id, l.1.clone())).collect();
        let combined: Vec<Note> = laid.iter().filter(|l| l.0.pitch != 64 || l.0.start >= 4.0).map(|l| l.0.clone()).collect();
        scatter(&mut project, &[id], &sources, &owner, &combined, None, true, &mut |_, _, n| n);
        let ClipContent::Midi(m) = &project.clip(id).unwrap().content else { unreachable!() };
        assert_eq!(m.notes.iter().map(|n| n.pitch).collect::<Vec<_>>(), vec![62]);
    }

    #[test]
    fn a_heard_note_lengthened_past_its_slice_stops_where_the_slice_does() {
        let mut project = Project::empty();
        let track = project.add_track("A");
        let mut clip = project.new_clip(ClipKind::Midi, 0.0, 8.0);
        let extent = clip.visible_content();
        if let ClipContent::Midi(m) = &mut clip.content {
            m.add(Note::new(60, 1.0, 0.5, 0.8));
            m.slices.cut(2.0, extent).unwrap();
        }
        let id = clip.id;
        project.track_mut(track).unwrap().clips.push(clip);
        let sources = vec![source(&project, id)];
        let original = |p: &Project| match &p.clip(id).unwrap().content {
            ClipContent::Midi(m) => (m.notes[0].start, m.notes[0].end()),
            _ => unreachable!(),
        };
        // Dragged to 3 frame after frame, each from what the editor showed the frame before.
        for _ in 0..5 {
            let ClipContent::Midi(m) = &project.clip(id).unwrap().content else { unreachable!() };
            let (n, slice) = m.slices.heard_notes(&m.notes, 0.0, 8.0).remove(0);
            let owner = HashMap::from([(100, Owner { slot: 0, note: n.id, heard: Some((slice.unwrap(), Note { id: 100, ..n.clone() })) })]);
            let combined = vec![Note { id: 100, length: 2.0, ..n }];
            scatter(&mut project, &[id], &sources, &owner, &combined, None, true, &mut |_, _, n| n);
        }
        assert_eq!(original(&project), (1.0, 2.0), "as far as its slice plays, once");
    }

    #[test]
    fn a_lone_clip_keeps_its_own_note_ids() {
        let mut project = Project::empty();
        let track = project.add_track("A");
        let mut clip = project.new_clip(ClipKind::Midi, 4.0, 8.0);
        clip.offset = 1.0;
        if let ClipContent::Midi(m) = &mut clip.content {
            m.add(Note::new(60, 2.0, 1.0, 0.8));
        }
        let id = clip.id;
        project.track_mut(track).unwrap().clips.push(clip);
        let sources = vec![source(&project, id)];
        let ClipContent::Midi(m) = &project.clip(id).unwrap().content else { unreachable!() };
        let note = m.notes[0].id;
        let owner = HashMap::from([(note, Owner::written(0, note))]);
        let combined = vec![Note { id: note, ..Note::new(62, 6.0, 1.0, 0.8) }, Note { id: 777, ..Note::new(64, 7.0, 1.0, 0.8) }];
        let renames = scatter(&mut project, &[id], &sources, &owner, &combined, None, true, &mut |_, _, n| n);
        let ClipContent::Midi(m) = &project.clip(id).unwrap().content else { unreachable!() };
        assert_eq!(m.notes.iter().map(|n| (n.id, n.pitch, n.start)).collect::<Vec<_>>()[0], (note, 62, 3.0));
        assert_eq!(renames.get(&777).copied(), m.notes.iter().find(|n| n.pitch == 64).map(|n| n.id));
    }

    #[test]
    fn spans_follow_loops_on_the_timeline_and_unroll_in_clip_mode() {
        let mut project = Project::empty();
        let mut clip = project.new_clip(ClipKind::Audio, 8.0, 6.0);
        clip.offset = 1.0;
        clip.loop_region = Some((1.0, 3.0));
        let looped: Vec<(f64, f64, f64)> = spans(&clip, false).iter().map(|s| (s.start, s.end, s.shift)).collect();
        assert_eq!(looped, vec![(8.0, 10.0, 7.0), (10.0, 12.0, 9.0), (12.0, 14.0, 11.0)]);
        let whole = spans(&clip, true);
        assert_eq!(whole.len(), 1);
        assert_eq!(whole[0].shift, 7.0);
        let axis = TimeAxis::at(0.0, 4.0, 10.0);
        assert_eq!(axis.shifted(7.0).x(3.0), axis.x(10.0));
    }

    #[test]
    fn backspace_deletes_the_picked_note_and_not_the_time_range_around_it() {
        let mut project = Project::empty();
        let track = project.add_track("Keys");
        let mut clip = project.new_clip(ClipKind::Midi, 0.0, 16.0);
        if let ClipContent::Midi(m) = &mut clip.content {
            for (pitch, start) in [(60, 0.0), (62, 4.0), (64, 8.0)] {
                m.add(Note::new(pitch, start, 1.0, 0.8));
            }
        }
        let id = clip.id;
        project.track_mut(track).unwrap().clips.push(clip);
        let pitches = |p: &Project| match &p.clip(id).unwrap().content {
            ClipContent::Midi(m) => m.notes.iter().map(|n| n.pitch).collect::<Vec<_>>(),
            _ => unreachable!(),
        };
        // The whole clip's time selected (in the arranger, say), then one note picked.
        let mut session = Session { focus: Focus::Editor, ..Default::default() };
        session.selection.track = Some(track);
        session.selection.time = Some(TimeSelection { start: 0.0, end: 16.0 });
        session.selection.time_tracks = [track].into();
        let (ctx, mut editor, mut media) = (egui::Context::default(), ClipEditor::default(), MediaCache::new(std::sync::Arc::new(|| {})));
        let mut frame = |project: &mut Project, session: &mut Session, keys: &[egui::Key]| {
            let events = keys.iter().map(|key| egui::Event::Key { key: *key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }).collect();
            let input = egui::RawInput { events, screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 600.0))), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.show_clip(ui, project, session, &mut media, id));
            });
        };
        frame(&mut project, &mut session, &[]);
        let picked = match &project.clip(id).unwrap().content {
            ClipContent::Midi(m) => m.notes.iter().find(|n| n.pitch == 62).unwrap().id,
            _ => unreachable!(),
        };
        session.selection.notes = [picked].into();
        frame(&mut project, &mut session, &[egui::Key::Backspace]);
        assert_eq!(pitches(&project), vec![60, 64], "only the picked note goes");
        assert_eq!(session.selection.time, Some(TimeSelection { start: 0.0, end: 16.0 }), "the range stays");
        // With no note picked, the range has Delete.
        session.selection.notes.clear();
        frame(&mut project, &mut session, &[egui::Key::Delete]);
        assert!(pitches(&project).is_empty());
    }

    #[test]
    fn picked_notes_lengthened_past_their_takes_stretch_are_heard_as_drawn() {
        use crate::model::{MidiData, Take};
        // Two takes comped: 3 from beat 8 to 12, 7 after it. Three notes of take 3 in its last beat.
        let mut project = Project::empty();
        let track = project.add_track("Keys");
        let mut clip = project.new_clip(ClipKind::Midi, 0.0, 32.0);
        let ClipContent::Midi(m) = &mut clip.content else { unreachable!() };
        let chord = [59, 64, 68].iter().enumerate().map(|(i, p)| Note { id: 42 + i as u32, ..Note::new(*p, 11.0, 1.0, 0.8) }).collect();
        m.takes.push(Take { id: 3, notes: chord });
        m.takes.push(Take { id: 7, notes: vec![Note { id: 1, ..Note::new(71, 14.0, 1.0, 0.8) }] });
        m.comp_range(7, 0.0, 32.0);
        m.comp_range(3, 8.0, 12.0);
        let id = clip.id;
        project.track_mut(track).unwrap().clips.push(clip);
        let midi = |p: &Project| match &p.clip(id).unwrap().content {
            ClipContent::Midi(m) => m.clone(),
            _ => unreachable!(),
        };
        let mut session = Session { focus: Focus::Editor, ..Default::default() };
        session.selection.track = Some(track);
        let (ctx, mut editor, mut media) = (egui::Context::default(), ClipEditor::default(), MediaCache::new(std::sync::Arc::new(|| {})));
        let mut frame = |project: &mut Project, session: &mut Session, editor: &mut ClipEditor, events: Vec<egui::Event>| {
            let input = egui::RawInput { events, screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 600.0))), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.show_clip(ui, project, session, &mut media, id));
            });
        };
        frame(&mut project, &mut session, &mut editor, Vec::new());
        session.selection.notes = (42..45).map(|n| MidiData::comped_id(3, n, 0)).collect();
        frame(&mut project, &mut session, &mut editor, Vec::new());
        // The middle one's end dragged a beat on, a little a frame.
        let r = editor.roll.note_rect(editor.roll.grid, &Note::new(64, 11.0, 1.0, 0.8));
        let at = pos2(r.right() - 2.0, r.center().y);
        let to = pos2(editor.roll.axis.x_written(13.0), at.y);
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut project, &mut session, &mut editor, vec![egui::Event::PointerMoved(at)]);
        frame(&mut project, &mut session, &mut editor, vec![button(at, true)]);
        for k in 1..=20 {
            frame(&mut project, &mut session, &mut editor, vec![egui::Event::PointerMoved(at + (to - at) * (k as f32 / 20.0))]);
        }
        frame(&mut project, &mut session, &mut editor, vec![button(to, false)]);
        frame(&mut project, &mut session, &mut editor, Vec::new());
        let m = midi(&project);
        let take = |t: u32| m.takes.iter().find(|x| x.id == t).unwrap().notes.iter().map(|n| (n.pitch, n.start, n.end())).collect::<Vec<_>>();
        assert_eq!(take(3), vec![(59, 11.0, 13.0), (64, 11.0, 13.0), (68, 11.0, 13.0)], "all three, once each, as far as they were dragged");
        assert_eq!(take(7), vec![(71, 14.0, 15.0)]);
        assert_eq!(m.take_at(12.5), 3, "take 3 plays as far as its notes now reach");
        assert_eq!(m.take_at(13.2), 7);
        let heard: Vec<(u8, f64, f64)> = m.comped().iter().filter(|n| n.start >= 11.0 && n.start < 12.0).map(|n| (n.pitch, n.start, n.end())).collect();
        assert_eq!(heard, take(3), "and are heard as they are drawn");
        assert_eq!(session.selection.notes.len(), 3, "still picked");
        assert_eq!(session.action_label.as_deref(), Some("Resize 3 Notes"), "the step is named for the notes, not the comp");
    }

    #[test]
    fn sung_notes_are_dragged_cut_joined_and_put_back_in_the_pitch_view() {
        use crate::audio::{dsp::midi_hz, measure};
        use egui::{Key, Modifiers, PointerButton};
        // Two notes, a little over A3 and under C#4, of 0.8 seconds each, in C major.
        let voice = |pitch: f64| measure::vowel(&measure::sung(48000.0, 0.8, |_| midi_hz(pitch), 1.0, 40).0, 48000.0);
        let side: Vec<f32> = [voice(57.3), vec![0.0; 9600], voice(60.8), vec![0.0; 9600]].concat().iter().map(|v| *v as f32).collect();
        let mut project = Project::empty();
        project.tempo = 120.0;
        project.scale = Some(crate::model::Scale { root: 0, kind: crate::model::ScaleKind::Major });
        let track = project.add_track("Voice");
        let mut clip = project.new_clip(ClipKind::Audio, 0.0, 4.0);
        let id = clip.id;
        let path = std::path::PathBuf::from("/virtual/voice.wav");
        let ClipContent::Audio(m) = &mut clip.content else { unreachable!() };
        m.set_path(path.clone());
        project.track_mut(track).unwrap().clips.push(clip);
        let mut media = MediaCache::new(std::sync::Arc::new(|| {}));
        media.insert_audio(&path, crate::audio_data::AudioBuffer::new(48000, side.clone(), side));
        let started = std::time::Instant::now();
        while media.melody(&path).is_none() {
            assert!(started.elapsed().as_secs() < 60);
            std::thread::sleep(std::time::Duration::from_millis(5));
            media.poll_audio();
        }
        let mut session = Session { focus: Focus::Editor, clip_view: ClipView::Pitch, ..Default::default() };
        session.selection.track = Some(track);
        session.selection.editor_clip = Some(id);
        let (ctx, mut editor) = (egui::Context::default(), ClipEditor::default());
        let mut frame = |project: &mut Project, session: &mut Session, editor: &mut ClipEditor, events: Vec<egui::Event>, modifiers: Modifiers| {
            let input = egui::RawInput { events, modifiers, screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 600.0))), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.show_clip(ui, project, session, &mut media, id));
            });
        };
        let none = Modifiers::NONE;
        (0..3).for_each(|_| frame(&mut project, &mut session, &mut editor, Vec::new(), none));
        let heard = |p: &Project| {
            let ClipContent::Audio(m) = &p.clip(id).unwrap().content else { unreachable!() };
            m.pitch.iter().map(|n| (n.out() * 100.0).round() / 100.0).collect::<Vec<_>>()
        };
        let mut press = |project: &mut Project, session: &mut Session, editor: &mut ClipEditor, beat: f64, pitch: f32, by: f32, modifiers: Modifiers| {
            let grid = editor.roll.grid;
            let at = pos2(editor.roll.axis.x_written(beat), editor.roll.y_at(grid, pitch));
            let to = at - vec2(0.0, by * editor.roll.note_h);
            let button = |pos, pressed| egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
            for events in [vec![egui::Event::PointerMoved(at)], vec![button(at, true)], vec![egui::Event::PointerMoved(at + 0.5 * (to - at))], vec![egui::Event::PointerMoved(to)], vec![button(to, false)], Vec::new()] {
                frame(project, session, editor, events, modifiers);
            }
        };
        // Up by about a semitone it goes to the scale's next note, and as far as dragged when freed.
        press(&mut project, &mut session, &mut editor, 0.8, 57.3, 1.2, none);
        assert_eq!(heard(&project), [59.0]);
        assert_eq!(session.action_label.take().as_deref(), Some("Move Pitch"));
        press(&mut project, &mut session, &mut editor, 0.8, 59.0, -0.5, Modifiers::ALT);
        assert!((heard(&project)[0] - 58.5).abs() < 0.03, "{:?}", heard(&project));
        // Cut by the slice tool, picked and joined again.
        session.tool = crate::session::Tool::Slice;
        press(&mut project, &mut session, &mut editor, 0.8, 58.5, 0.0, none);
        assert_eq!((heard(&project).len(), session.action_label.take().as_deref()), (2, Some("Split Sung Note")));
        session.tool = crate::session::Tool::Pointer;
        press(&mut project, &mut session, &mut editor, 0.4, 58.5, 0.0, none);
        press(&mut project, &mut session, &mut editor, 1.2, 58.5, 0.0, Modifiers::SHIFT);
        let mut key = |project: &mut Project, session: &mut Session, editor: &mut ClipEditor, key: Key, modifiers: Modifiers| {
            frame(project, session, editor, vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }], modifiers);
        };
        key(&mut project, &mut session, &mut editor, Key::J, Modifiers::COMMAND);
        assert_eq!((heard(&project).len(), session.action_label.take().as_deref()), (1, Some("Join Sung Notes")));
        // Put back, and all of them corrected: to the scale's nearest.
        key(&mut project, &mut session, &mut editor, Key::Delete, none);
        assert_eq!((heard(&project).len(), session.action_label.take().as_deref()), (0, Some("Reset Pitch")));
        key(&mut project, &mut session, &mut editor, Key::Escape, none);
        key(&mut project, &mut session, &mut editor, Key::Q, none);
        assert_eq!((heard(&project), session.action_label.take().as_deref()), (vec![57.0, 60.0], Some("Correct Pitch")));
        assert_eq!(project.clip(id).unwrap().length, 4.0);
    }

    fn drag_end(midi: crate::model::MidiData, picked: &[u32], grab: (u8, f64, f64), way: &[(f64, egui::Modifiers)]) -> (Vec<crate::model::MidiData>, Session) {
        drag_note(midi, picked, grab, 1.0, way)
    }

    /// Drags the note at `grab` (pitch, start, length), held `part` of the way through it (1 its end),
    /// through `way`, each a beat the pointer goes to with the modifiers held there, the notes
    /// `picked` selected. Gives the clip's notes after each, with the drag still on, and the session.
    fn drag_note(midi: crate::model::MidiData, picked: &[u32], grab: (u8, f64, f64), part: f32, way: &[(f64, egui::Modifiers)]) -> (Vec<crate::model::MidiData>, Session) {
        let mut project = Project::empty();
        let track = project.add_track("Keys");
        let mut clip = project.new_clip(ClipKind::Midi, 0.0, 32.0);
        clip.content = ClipContent::Midi(midi);
        let id = clip.id;
        project.track_mut(track).unwrap().clips.push(clip);
        let mut session = Session { focus: Focus::Editor, grid: crate::session::Grid::Fixed(0.25), ..Default::default() };
        session.selection.track = Some(track);
        let (ctx, mut editor, mut media) = (egui::Context::default(), ClipEditor::default(), MediaCache::new(std::sync::Arc::new(|| {})));
        let mut frame = |project: &mut Project, session: &mut Session, editor: &mut ClipEditor, events: Vec<egui::Event>, modifiers: egui::Modifiers| {
            let input = egui::RawInput { events, modifiers, screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 600.0))), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.show_clip(ui, project, session, &mut media, id));
            });
        };
        let none = egui::Modifiers::NONE;
        frame(&mut project, &mut session, &mut editor, Vec::new(), none);
        session.selection.notes = picked.iter().copied().collect();
        frame(&mut project, &mut session, &mut editor, Vec::new(), none);
        let r = editor.roll.note_rect(editor.roll.grid, &Note::new(grab.0, grab.1, grab.2, 0.8));
        let mut at = pos2(r.left() + (r.width() - 2.0) * part, r.center().y);
        let held = way[0].1;
        frame(&mut project, &mut session, &mut editor, vec![egui::Event::PointerMoved(at)], held);
        frame(&mut project, &mut session, &mut editor, vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: held }], held);
        let mut seen = Vec::new();
        for (beat, held) in way {
            let to = pos2(editor.roll.axis.x_written(*beat), at.y);
            for k in 1..=10 {
                frame(&mut project, &mut session, &mut editor, vec![egui::Event::PointerMoved(at + (to - at) * (k as f32 / 10.0))], *held);
            }
            at = to;
            let ClipContent::Midi(m) = &project.clip(id).unwrap().content else { unreachable!() };
            seen.push(m.clone());
        }
        (seen, session)
    }

    fn laid(notes: &[Note]) -> Vec<(u8, f64, f64)> {
        let mut all: Vec<_> = notes.iter().map(|n| (n.pitch, n.start, n.length)).collect();
        all.sort_by_key(|n| n.0);
        all
    }

    #[test]
    fn picked_notes_are_stretched_together_by_an_end_with_shift() {
        use egui::Modifiers;
        let mut m = crate::model::MidiData::default();
        let ids: Vec<u32> = [(60, 2.0, 1.0), (62, 3.0, 0.5), (64, 4.0, 2.0), (70, 5.0, 1.0)].map(|(p, s, l)| m.add(Note::new(p, s, l, 0.8))).to_vec();
        let (shift, none) = (Modifiers::SHIFT, Modifiers::NONE);
        // The last one's end from 6 to 10: twice as long from 2, the note not picked left where it is.
        let twice = vec![(60, 2.0, 2.0), (62, 4.0, 1.0), (64, 6.0, 4.0), (70, 5.0, 1.0)];
        let way = [(10.0, shift), (10.0, none), (4.0, shift), (1.0, shift), (10.0, shift)];
        let (seen, session) = drag_end(m.clone(), &ids[..3], (64, 4.0, 2.0), &way);
        assert_eq!(laid(&seen[0].notes), twice);
        assert_eq!(laid(&seen[1].notes), vec![(60, 2.0, 5.0), (62, 3.0, 4.5), (64, 4.0, 6.0), (70, 5.0, 1.0)], "let go of on the way, each is longer by as much from where it was");
        assert_eq!(laid(&seen[2].notes), vec![(60, 2.0, 0.5), (62, 2.5, 0.25), (64, 3.0, 1.0), (70, 5.0, 1.0)]);
        assert_eq!(laid(&seen[3].notes), vec![(60, 2.0, 0.0625), (62, 2.0625, 0.03125), (64, 2.125, 0.125), (70, 5.0, 1.0)], "no shorter than the shortest can be, all by as much");
        assert_eq!(laid(&seen[4].notes), twice, "and back, as nothing is lost on the way");
        assert_eq!(session.selection.notes, ids[..3].iter().copied().collect());
        assert_eq!(session.action_label.as_deref(), Some("Stretch 3 Notes"));
        // By an end in the middle, that one goes where the pointer is.
        let (seen, _) = drag_end(m.clone(), &ids[..3], (60, 2.0, 1.0), &[(4.0, shift)]);
        assert_eq!(laid(&seen[0].notes), twice);
        // A note not picked yet joins the others.
        let (seen, _) = drag_end(m, &ids[..2], (64, 4.0, 2.0), &[(10.0, shift)]);
        assert_eq!(laid(&seen[0].notes), twice);
    }

    #[test]
    fn a_note_dragged_out_of_its_takes_stretch_isnt_mistaken_for_another() {
        use crate::model::{MidiData, Take};
        let mut m = MidiData::default();
        m.takes.push(Take { id: 3, notes: vec![Note { id: 1, ..Note::new(60, 11.0, 1.0, 0.8) }] });
        m.takes.push(Take { id: 7, notes: vec![Note { id: 1, ..Note::new(71, 14.0, 1.0, 0.8) }] });
        m.comp_range(7, 0.0, 32.0);
        m.comp_range(3, 8.0, 12.0);
        let (seen, _) = drag_note(m, &[], (60, 11.0, 1.0), 0.5, &[(20.0, egui::Modifiers::NONE)]);
        assert_eq!(laid(&seen[0].takes[1].notes), vec![(71, 14.0, 1.0)]);
    }

    #[test]
    fn notes_stretched_past_where_their_take_plays_take_it_along() {
        use crate::model::{MidiData, Take};
        let mut m = MidiData::default();
        m.takes.push(Take { id: 3, notes: [(1, 60, 8.0), (2, 62, 9.0), (3, 64, 10.0)].map(|(id, p, s)| Note { id, ..Note::new(p, s, 1.0, 0.8) }).to_vec() });
        m.takes.push(Take { id: 7, notes: vec![Note { id: 1, ..Note::new(71, 14.0, 1.0, 0.8) }] });
        m.comp_range(7, 0.0, 32.0);
        m.comp_range(3, 8.0, 12.0);
        let picked: Vec<u32> = (1..4).map(|n| MidiData::comped_id(3, n, 0)).collect();
        // By the first one's end to 12, four times as long: the others start in take 7's stretch.
        let (seen, _) = drag_end(m, &picked, (60, 8.0, 1.0), &[(12.0, egui::Modifiers::SHIFT)]);
        let take = |t: u32| laid(&seen[0].takes.iter().find(|x| x.id == t).unwrap().notes);
        assert_eq!(take(7), vec![(71, 14.0, 1.0)], "take 7's note stays as it was");
        assert_eq!(take(3), vec![(60, 8.0, 4.0), (62, 12.0, 4.0), (64, 16.0, 4.0)]);
        assert_eq!(laid(&seen[0].comped()), take(3), "all heard as they are drawn, take 7 under them");
    }

    /// What a clip plays through its content, an eighth of a beat into each quarter of one: each
    /// moment of the file with its gain, the notes, or the frame shown.
    fn plays(project: &Project, id: Uid) -> Vec<Vec<String>> {
        let c = project.clip(id).unwrap();
        let notes = match &c.content {
            ClipContent::Midi(m) => m.played(0.0, 16.0),
            _ => Vec::new(),
        };
        (0..64)
            .map(|k| {
                let at = k as f64 * 0.25 + 0.125;
                match &c.content {
                    ClipContent::Midi(_) => {
                        let mut here: Vec<String> = notes.iter().filter(|n| n.start <= at && n.end() > at).map(|n| n.pitch.to_string()).collect();
                        here.sort();
                        here
                    }
                    ClipContent::Audio(m) | ClipContent::Video(m) => m.slices.sounding(at, c.visible_content()).iter().map(|(p, gain)| format!("{p:.3}x{gain:.3}")).collect(),
                    ClipContent::Animation(d) => d.shown(at).iter().flat_map(|s| s.iter()).map(|s| format!("{:.2}", s.points[0][0])).collect(),
                }
            })
            .collect()
    }

    /// The same of whichever clips are there, through the 16 beats of the song from beat 8.
    fn plays_there(project: &Project) -> Vec<Vec<String>> {
        let clips: Vec<(&Clip, Vec<Vec<String>>)> = project.tracks.iter().flat_map(|t| &t.clips).map(|c| (c, plays(project, c.id))).collect();
        (0..64)
            .map(|k| {
                let at = 8.0 + k as f64 * 0.25 + 0.125;
                let here = clips.iter().find(|(c, _)| c.start <= at && c.end() > at);
                here.map(|(c, plays)| plays[((at - (c.start - c.offset)) * 4.0) as usize].clone()).unwrap_or_default()
            })
            .collect()
    }

    /// A clip of 16 beats from beat 8 of the song, with something else in every beat, played by four
    /// slices: the first 4 beats, beats 8 to 12 backwards, beats 4 to 8, a beat of silence, the last 3.
    fn bordered(kind: ClipKind) -> (Project, Session, Uid) {
        use crate::model::{Slice, Slices, Stroke};
        let mut project = Project::empty();
        let track = project.add_track("Track");
        let mut clip = project.new_clip(kind, 8.0, 16.0);
        match &mut clip.content {
            ClipContent::Midi(m) => (0..16).for_each(|k| {
                m.add(Note::new(40 + k, k as f64, 1.0, 0.8));
            }),
            ClipContent::Animation(d) => (0..16).for_each(|k| d.add_stroke(k as f64, Stroke::plain([0, 0, 0, 255], 4.0, vec![[k as f32 / 16.0, 0.5]]))),
            ClipContent::Audio(m) | ClipContent::Video(m) => m.path = Some("/tone.wav".into()),
        }
        let slice = |id, start, length, source, reversed| Slice { id, start, length, source, reversed, fade_in: 0.0, fade_out: 0.0, crossfade: 0.0, gain: 1.0 };
        let list = vec![slice(1, 0.0, 4.0, 0.0, false), slice(2, 4.0, 4.0, 8.0, true), slice(3, 8.0, 4.0, 4.0, false), slice(4, 13.0, 3.0, 13.0, false)];
        *clip.content.slices_mut() = Slices::from_saved(list, (0.0, 16.0), Vec::new());
        let id = clip.id;
        project.track_mut(track).unwrap().clips.push(clip);
        let mut session = Session { focus: Focus::Editor, ..Default::default() };
        session.selection.track = Some(track);
        session.selection.time_tracks = [track].into();
        (project, session, id)
    }

    #[test]
    fn a_time_range_over_slice_borders_works_as_one_inside_a_slice() {
        use crate::history::History;
        use egui::{Event, Key, Modifiers};
        let (command, shift) = (Modifiers::COMMAND, Modifiers::COMMAND | Modifiers::SHIFT);
        let key = |key, modifiers| (Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }, modifiers);
        let cut = |m| (Event::Cut, m);
        let paste = |m| (Event::Paste("text".into()), m);
        let mut wrong = Vec::new();
        for (kind, single) in [ClipKind::Audio, ClipKind::Video, ClipKind::Midi, ClipKind::Animation].into_iter().flat_map(|k| [(k, true), (k, false)]) {
            // Over one border, over two, a whole slice, up to a border, from one, off the beat, and
            // over a gap.
            for (a, b) in [(3.0, 5.0), (7.0, 9.0), (3.0, 9.0), (4.0, 8.0), (6.0, 8.0), (8.0, 9.0), (2.5, 5.5), (7.25, 8.75), (11.5, 13.5), (0.0, 5.0), (12.0, 13.0)] {
                let borders = [4.0, 8.0, 12.5].iter().any(|at| a < *at && b > *at) && a < 12.0;
                let steps = |keys: &[(Option<f64>, (Event, Modifiers))]| {
                    let (mut project, mut session, id) = bordered(kind);
                    let (ctx, mut editor, mut media) = (egui::Context::default(), ClipEditor::default(), MediaCache::new(std::sync::Arc::new(|| {})));
                    let mut follow = TimeAxis::at(0.0, 0.0, 20.0);
                    session.selection.editor_clip = Some(id);
                    let mut frame = |project: &mut Project, session: &mut Session, press: Option<(Event, Modifiers)>| {
                        let (events, modifiers) = press.map_or((Vec::new(), Modifiers::NONE), |(e, m)| (vec![e], m));
                        let input = egui::RawInput { events, modifiers, screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 600.0))), ..Default::default() };
                        let _ = ctx.run(input, |ctx| {
                            egui::CentralPanel::default().show(ctx, |ui| {
                                if single {
                                    let open = session.selection.editor_clip.unwrap_or(id);
                                    editor.show_clip(ui, project, session, &mut media, open)
                                } else {
                                    editor.show_timeline(ui, project, session, &mut media, &mut follow, Rect::EVERYTHING)
                                }
                            });
                        });
                    };
                    session.selection.time = Some(TimeSelection { start: 8.0 + a, end: 8.0 + b });
                    frame(&mut project, &mut session, None);
                    let mut history = History::start(&project, &session.selection, "Start");
                    let mut states = vec![plays_there(&project)];
                    // A sound's slices that don't play on from each other wait for a file to be one.
                    let joins = keys.iter().any(|(_, (e, _))| matches!(e, Event::Key { key: Key::J, .. }));
                    let writes = joins && kind == ClipKind::Audio && borders;
                    let mut asked = false;
                    for (at, press) in keys {
                        if let Some(at) = at {
                            session.selection.time = Some(TimeSelection { start: 8.0 + at, end: 8.0 + at + b - a });
                        }
                        session.action_label = None;
                        frame(&mut project, &mut session, Some(press.clone()));
                        frame(&mut project, &mut session, None);
                        asked |= session.join_request.take().is_some();
                        history.commit(&mut project, &session.selection, false, session.action_label.take());
                        states.push(plays_there(&project));
                    }
                    let clips = project.tracks[0].clips.len();
                    let apart = project.tracks[0].clips.iter().all(|c| c.content.slices().windows(2).all(|w| w[0].end() <= w[1].start + 1e-9));
                    // Back to the start and on again, as it was.
                    let entries = history.entries().len();
                    history.jump(1, &mut project, &mut session.selection).unwrap();
                    let undone = plays_there(&project) == states[0];
                    history.jump(entries, &mut project, &mut session.selection).unwrap();
                    let redone = plays_there(&project) == *states.last().unwrap();
                    (states.pop().unwrap(), clips, apart && undone && redone && asked == writes)
                };
                let before = steps(&[]).0;
                let index = |c: f64| (c * 4.0).round() as usize;
                let (ia, ib) = (index(a), index(b));
                let n = ib - ia;
                // A file's clip can't be silent, so a gap in one stays one.
                let nothing = matches!(kind, ClipKind::Audio | ClipKind::Video) && before[ia..ib].iter().all(Vec::is_empty);
                let mut check = |name: &str, (after, clips, sound): (Vec<Vec<String>>, usize, bool), expected: Vec<Vec<String>>| {
                    // The range joined is a clip of its own, between what is left of the one it was in.
                    let sound = sound && clips == if name == "join" && !nothing && !(borders && kind == ClipKind::Audio) { 2 + usize::from(a > 0.0) } else { 1 };
                    let off: Vec<String> = (0..64).filter(|&k| after[k] != expected[k]).map(|k| format!("{}: {:?} not {:?}", k as f64 * 0.25, after[k], expected[k])).collect();
                    if !off.is_empty() || !sound {
                        wrong.push(format!("{kind:?} {} {a}..{b} {name}: {}{}", if single { "clip" } else { "timeline" }, if sound { "" } else { "not as many clips as there should be, overlapping slices or history; " }, off.join(", ")));
                    }
                };
                let silent: Vec<_> = before.iter().enumerate().map(|(k, v)| if k >= ia && k < ib { Vec::new() } else { v.clone() }).collect();
                // What the range plays, put at `at`.
                let put = |onto: &[Vec<String>], at: usize| {
                    let mut v = onto.to_vec();
                    for k in 0..n {
                        if at + k < 64 {
                            v[at + k] = before[ia + k].clone();
                        }
                    }
                    v
                };
                // Notes put there as written: those starting there give way whole, one held into it
                // from before stays, as in a clip that isn't sliced.
                let written = |onto: &[Vec<String>], at: usize| {
                    let v = put(onto, at);
                    if kind != ClipKind::Midi {
                        return v;
                    }
                    let end = (at + n).min(64);
                    let starts = |k: usize| (0..=k).rev().take_while(|&j| onto[j] == onto[k] && (j == k || (j + 1) % 4 != 0)).last().unwrap();
                    (0..64)
                        .map(|k| {
                            let from = starts(k);
                            let mut here = if k >= at && k < end { v[k].clone() } else { onto[k].clone() };
                            if from >= at && from < end && k >= end {
                                here.clear();
                            } else if from < at && k >= at && k < end {
                                here.extend(onto[k].clone());
                                here.sort();
                            }
                            here
                        })
                        .collect()
                };
                let mut mirrored = before.clone();
                mirrored[ia..ib].reverse();
                check("delete", steps(&[(None, key(Key::Backspace, Modifiers::NONE))]), silent.clone());
                check("cut", steps(&[(None, cut(command))]), silent.clone());
                check("cut sliced", steps(&[(None, cut(shift))]), silent.clone());
                check("split", steps(&[(None, key(Key::E, command))]), before.clone());
                check("duplicate", steps(&[(None, key(Key::D, command))]), written(&before, ib));
                check("duplicate sliced", steps(&[(None, key(Key::D, shift))]), put(&before, ib));
                check("join", steps(&[(None, key(Key::J, command))]), before.clone());
                check("reverse twice", steps(&[(None, key(Key::R, Modifiers::SHIFT)), (None, key(Key::R, Modifiers::SHIFT))]), before.clone());
                if kind != ClipKind::Audio && kind != ClipKind::Video && a.fract() == 0.0 && b.fract() == 0.0 {
                    check("reverse", steps(&[(None, key(Key::R, Modifiers::SHIFT))]), mirrored);
                }
                for (how, m) in [("written", command), ("sliced", shift)] {
                    for (which, c) in [("cut", command), ("cut sliced", shift)] {
                        check(&format!("{which}, pasted back {how}"), steps(&[(None, cut(c)), (None, paste(m))]), before.clone());
                        // Elsewhere, over the border at 8 where the range isn't there itself.
                        let at = if b <= 7.5 { 7.5 } else { 1.0 };
                        if at >= b || at + b - a <= a {
                            check(&format!("{which}, pasted {how} at {at}"), steps(&[(None, cut(c)), (Some(at), paste(m))]), if how == "written" { written(&silent, index(at)) } else { put(&silent, index(at)) });
                        }
                    }
                    let at = if b <= 7.5 { 7.5 } else { 1.0 };
                    check(&format!("copied, pasted {how} at {at}"), steps(&[(None, (Event::Copy, command)), (Some(at), paste(m))]), if how == "written" { written(&before, index(at)) } else { put(&before, index(at)) });
                }
            }
        }
        assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
    }

    /// A project whose track plays its content from beat 0 for 12: one clip looping its first 4
    /// beats, `cut` into slices in the middle or not, or three clips of 4, one after the other.
    fn song(kind: ClipKind, looped: bool, cut: bool) -> (Project, Session, Uid) {
        let (mut project, mut session, id) = bordered(kind);
        let track = session.selection.track.unwrap();
        let clip = project.clip_mut(id).unwrap();
        clip.start = 0.0;
        clip.content.slices_mut().clear();
        if looped {
            (clip.length, clip.loop_region) = (12.0, Some((0.0, 4.0)));
            assert!(!cut || clip.cut_slice(2.0));
        } else {
            clip.length = 4.0;
            for at in [4.0, 8.0] {
                let next = crate::model::Clip { id: project.new_id(), start: at, offset: at, ..project.clip(id).unwrap().clone() };
                project.track_mut(track).unwrap().clips.push(next);
            }
        }
        session.selection.time = None;
        (project, session, id)
    }

    /// Which beat of the content is heard in each beat of the song's first 24.
    fn heard_song(project: &Project) -> String {
        let beat = |k: usize| {
            let at = k as f64 + 0.125;
            let mut here = Vec::new();
            for c in project.tracks[0].clips.iter().filter(|c| at >= c.start && at < c.end()) {
                let x = c.content_at(at - c.start);
                match &c.content {
                    ClipContent::Midi(m) => here.extend(m.played(0.0, 64.0).iter().filter(|n| n.start <= x && n.end() > x).map(|n| (n.pitch - 40).to_string())),
                    ClipContent::Animation(d) => here.extend(d.shown(x).iter().flat_map(|s| s.iter()).map(|s| (s.points[0][0] * 16.0).round().to_string())),
                    _ => here.extend(c.content.slices().play(x).map(|p| p.floor().to_string())),
                }
            }
            if here.is_empty() { ".".to_string() } else { here.join("+") }
        };
        let beats: Vec<String> = (0..24).map(beat).collect();
        beats.join(" ").trim_end_matches(" .").to_string()
    }

    #[test]
    fn time_ranges_in_the_timeline_run_over_loops_and_clips() {
        use crate::history::History;
        use egui::{Event, Key, Modifiers};
        #[derive(Clone, Copy, Debug)]
        enum Do {
            Delete,
            Duplicate,
            Paste(f64),
            Reverse,
            Join,
        }
        // What is selected, what is done, what is then heard, and the range then selected.
        let loops = [
            // Every pass has it.
            ((5.0, 7.0), Do::Delete, "0 . . 3 0 . . 3 0 . . 3", (5.0, 7.0)),
            ((3.0, 5.0), Do::Delete, ". 1 2 . . 1 2 . . 1 2", (3.0, 5.0)),
            ((2.0, 7.0), Do::Delete, ".", (2.0, 7.0)),
            // Over the end of the loop, which gets longer: the copy is selected where it is heard.
            ((5.0, 7.0), Do::Duplicate, "0 1 2 1 2 0 1 2 1 2 0 1", (8.0, 10.0)),
            ((6.0, 8.0), Do::Duplicate, "0 1 2 3 2 3 0 1 2 3 2 3", (10.0, 12.0)),
            ((10.0, 12.0), Do::Duplicate, "0 1 2 3 2 3 0 1 2 3 2 3", (10.0, 12.0)),
            // Where one pass ends and the next begins: both parts.
            ((3.0, 5.0), Do::Duplicate, "0 3 0 3 0 3 0 3 0 3 0 3", (5.0, 7.0)),
            ((3.0, 5.0), Do::Paste(9.0), "0 3 0 3 0 3 0 3 0 3 0 3", (9.0, 11.0)),
            ((2.0, 7.0), Do::Paste(9.0), "0 2 3 0 1 2 0 2 3 0 1 2", (7.0, 12.0)),
            ((5.0, 7.0), Do::Reverse, "0 2 1 3 0 2 1 3 0 2 1 3", (5.0, 7.0)),
            // Over more than one pass: a clip of its own, in place, played backwards as a whole.
            ((2.0, 7.0), Do::Reverse, "0 1 2 1 0 3 2 3 0 1 2 3", (2.0, 7.0)),
            ((3.0, 5.0), Do::Reverse, "0 1 2 0 3 1 2 3 0 1 2 3", (3.0, 5.0)),
            // Joining changes nothing that is heard.
            ((5.0, 7.0), Do::Join, "0 1 2 3 0 1 2 3 0 1 2 3", (5.0, 7.0)),
            ((2.0, 11.0), Do::Join, "0 1 2 3 0 1 2 3 0 1 2 3", (2.0, 11.0)),
        ];
        let clips = [
            ((3.0, 5.0), Do::Delete, "0 1 2 . . 5 6 7 8 9 10 11", (3.0, 5.0)),
            ((3.0, 5.0), Do::Duplicate, "0 1 2 3 4 3 4 7 8 9 10 11", (5.0, 7.0)),
            ((2.0, 7.0), Do::Duplicate, "0 1 2 3 4 5 6 2 3 4 5 6", (7.0, 12.0)),
            ((6.0, 8.0), Do::Duplicate, "0 1 2 3 4 5 6 7 6 7 10 11", (8.0, 10.0)),
            ((2.0, 7.0), Do::Reverse, "0 1 6 5 4 3 2 7 8 9 10 11", (2.0, 7.0)),
            ((3.0, 9.0), Do::Join, "0 1 2 3 4 5 6 7 8 9 10 11", (3.0, 9.0)),
            ((1.0, 3.0), Do::Join, "0 1 2 3 4 5 6 7 8 9 10 11", (1.0, 3.0)),
            // Past the end of the last clip, which gets longer.
            ((10.0, 12.0), Do::Duplicate, "0 1 2 3 4 5 6 7 8 9 10 11 10 11", (12.0, 14.0)),
            ((2.0, 7.0), Do::Paste(9.0), "0 1 2 3 4 5 6 7 8 2 3 4 5 6", (9.0, 14.0)),
            // Where no clip is, as clips of its own.
            ((3.0, 5.0), Do::Paste(14.0), "0 1 2 3 4 5 6 7 8 9 10 11 . . 3 4", (14.0, 16.0)),
        ];
        let mut wrong = Vec::new();
        let cases = loops.iter().map(|c| (true, c)).chain(clips.iter().map(|c| (false, c)));
        for (looped, &((a, b), what, expected, selected)) in cases {
            for kind in ClipKind::ALL {
                for (sliced, cut) in [(false, false), (false, true), (true, false), (true, true)] {
                    let (mut project, mut session, _) = song(kind, looped, cut);
                    let modifiers = if sliced { Modifiers::COMMAND | Modifiers::SHIFT } else { Modifiers::COMMAND };
                    let key = |key, modifiers| (Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }, modifiers);
                    let keys = match what {
                        Do::Delete if sliced => vec![(None, (Event::Cut, modifiers))],
                        Do::Delete => vec![(None, key(Key::Backspace, Modifiers::NONE))],
                        Do::Duplicate => vec![(None, key(Key::D, modifiers))],
                        Do::Paste(at) => vec![(None, (Event::Copy, Modifiers::COMMAND)), (Some(at), (Event::Paste("text".into()), modifiers))],
                        Do::Reverse => vec![(None, key(Key::R, Modifiers::SHIFT))],
                        Do::Join => vec![(None, key(Key::J, Modifiers::COMMAND))],
                    };
                    let (ctx, mut editor, mut media) = (egui::Context::default(), ClipEditor::default(), MediaCache::new(std::sync::Arc::new(|| {})));
                    let mut follow = TimeAxis::at(0.0, 0.0, 20.0);
                    let mut frame = |project: &mut Project, session: &mut Session, press: Option<(Event, Modifiers)>| {
                        let (events, modifiers) = press.map_or((Vec::new(), Modifiers::NONE), |(e, m)| (vec![e], m));
                        let input = egui::RawInput { events, modifiers, screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 600.0))), ..Default::default() };
                        let _ = ctx.run(input, |ctx| {
                            egui::CentralPanel::default().show(ctx, |ui| editor.show_timeline(ui, project, session, &mut media, &mut follow, Rect::EVERYTHING));
                        });
                    };
                    session.selection.time = Some(TimeSelection { start: a, end: b });
                    frame(&mut project, &mut session, None);
                    let mut history = History::start(&project, &session.selection, "Start");
                    let before = heard_song(&project);
                    for (at, press) in keys {
                        if let Some(at) = at {
                            session.selection.time = Some(TimeSelection { start: at, end: at + 1.0 });
                        }
                        frame(&mut project, &mut session, Some(press));
                    }
                    let (after, time) = (heard_song(&project), session.selection.time.map(|t| (t.start, t.end)));
                    // Joined, or turned around over more than one clip or pass: one clip of just that time.
                    let whole = matches!(what, Do::Join) || matches!(what, Do::Reverse) && (a / 4.0).floor() != ((b - 0.5) / 4.0).floor();
                    let here = project.tracks.iter().flat_map(|t| &t.clips).filter(|c| c.start < b && c.end() > a).map(|c| (c.start, c.end())).collect::<Vec<_>>();
                    if whole && here != [(a, b)] {
                        wrong.push(format!("{kind:?} {a}..{b} {what:?}: clips {here:?}"));
                    }
                    history.commit(&mut project, &session.selection, false, session.action_label.take());
                    history.jump(1, &mut project, &mut session.selection).unwrap();
                    let undone = heard_song(&project) == before;
                    let last = history.entries().len();
                    history.jump(last, &mut project, &mut session.selection).unwrap();
                    if after != expected || time != Some(selected) || !undone || heard_song(&project) != after {
                        wrong.push(format!("{} {kind:?} {a}..{b} {what:?}{}: {after} selecting {time:?}, not {expected} selecting {selected:?}{}", if !looped { "clips" } else if cut { "cut loop" } else { "loop" }, if sliced { " sliced" } else { "" }, if undone { "" } else { ", not undone" }));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
    }

    #[test]
    fn a_range_joined_in_a_clip_open_on_its_own_is_a_clip_in_place_and_then_open() {
        use egui::{Event, Key, Modifiers};
        for kind in ClipKind::ALL {
            let (mut project, mut session, id) = bordered(kind);
            session.selection.editor_clip = Some(id);
            session.selection.time = Some(TimeSelection { start: 10.0, end: 18.0 });
            let before = plays(&project, id);
            let (ctx, mut editor, mut media) = (egui::Context::default(), ClipEditor::default(), MediaCache::new(std::sync::Arc::new(|| {})));
            for press in [false, true] {
                let modifiers = if press { Modifiers::COMMAND } else { Modifiers::NONE };
                let events = if press { vec![Event::Key { key: Key::J, physical_key: None, pressed: true, repeat: false, modifiers }] } else { Vec::new() };
                let input = egui::RawInput { events, modifiers, screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 600.0))), ..Default::default() };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| editor.show_clip(ui, &mut project, &mut session, &mut media, id));
                });
            }
            if kind == ClipKind::Audio {
                // Its slices don't play on from each other, so that waits for a file of them: see the
                // app's click tests.
                assert_eq!(session.join_request.map(|j| (j.start, j.end)), Some((10.0, 18.0)));
                continue;
            }
            let mut clips: Vec<(f64, f64)> = project.tracks.iter().flat_map(|t| &t.clips).map(|c| (c.start, c.end())).collect();
            clips.sort_by(|a, b| a.0.total_cmp(&b.0));
            assert_eq!(clips, vec![(8.0, 10.0), (10.0, 18.0), (18.0, 24.0)], "{kind:?}");
            let open = session.selection.editor_clip.expect("a clip is open");
            assert_eq!(project.clip(open).map(|c| c.start), Some(10.0), "{kind:?}: the joined one is open");
            assert_eq!(plays(&project, open)[..32], before[8..40], "{kind:?}: and plays what was there");
        }
    }
}

/// The corner beside the lane under the notes: which of the notes' values the lane shows, and which
/// expression curve is drawn over the notes (or none), each a cell opening the list of them.
fn lane_picker(ui: &mut Ui, corner: Rect, session: &mut Session) {
    let painter = ui.painter();
    painter.rect_filled(corner, 0.0, theme::panel());
    painter.hline(corner.x_range(), corner.top() + 0.5, Stroke::new(1.0_f32, theme::separator()));
    let cell = Rect::from_min_size(corner.min, vec2(corner.width(), theme::ROW_H));
    let lane = &mut session.note_lane;
    widgets::Dropdown::new("note_lane")
        .show_in(ui, cell, lane.label(), |ui| {
            for choice in NoteLane::ALL {
                widgets::menu_value(ui, lane, choice, choice.label());
            }
        })
        .on_hover_text("What the lane shows: each note's velocity, or its pan");
    let cell = cell.translate(vec2(0.0, theme::ROW_H));
    if cell.bottom() > corner.bottom() + 1.0 {
        return;
    }
    let shown = session.show_expression;
    let label = if shown { session.expression.label() } else { "No curves" };
    let tip = format!("The expression curve drawn over the notes, its points edited there. {}", keymap::hint(Action::ToggleExpression));
    widgets::Dropdown::new("curve_picker")
        .show_in(ui, cell, label, |ui| {
            for kind in crate::model::ExpressionKind::ALL {
                if widgets::menu_choice(ui, shown && session.expression == kind, kind.label()).clicked() {
                    session.expression = kind;
                    session.show_expression = true;
                }
            }
            ui.separator();
            if widgets::menu_choice(ui, !shown, "Hide Curves").clicked() {
                session.show_expression = !shown;
                session.expression_edit &= session.show_expression;
            }
        })
        .on_hover_text(tip);
}
